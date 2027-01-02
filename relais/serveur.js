// Relais aparte : fait passer des trames chiffrées entre les membres d'un salon.
// Il ne peut rien déchiffrer, n'enregistre rien et n'écrit aucun journal de connexion.

import { createServer } from "node:http";
import { randomBytes } from "node:crypto";
import { isIPv6, SocketAddress } from "node:net";
import { pathToFileURL } from "node:url";
import { WebSocketServer } from "ws";

const CHEMIN_SALON = /^\/salon\/([0-9a-f]{64})$/;
const TAILLE_ID = 8;
const TAILLE_MAX_TRAME = 40 * 1024;
// L'appli envoie chaque trame d'un seul tenant. Sans ces bornes, des miettes de quelques octets remplissaient la mémoire sans être comptées.
const FRAGMENTS_MAX = 4;
const MIETTES_MAX = 256;
const MEMBRES_MAX = 12;
const CONNEXIONS_MAX = 4000;
// Une connexion par discussion, et l'appli en garde 30 au plus : de quoi loger trois personnes derrière la même box.
const CONNEXIONS_MAX_PAR_IP = 90;
const CONNEXIONS_MAX_PAR_RESEAU = 600;
// Nouvelles connexions : une rafale de deux fois la limite, puis de quoi la refaire en 30 s.
const RAFALE = 2;
const DELAI_RECHARGE_S = 30;
const TRAMES_PAR_SECONDE = 40;
const RESERVE_TRAMES = 200;
const RETARD_MAX_OCTETS = 1024 * 1024;
const RETARD_MAX_TRAMES = 2000;
// Tous ensemble, des membres qui ne lisent plus rempliraient la mémoire : au-delà, seuls les moins en retard restent.
const ATTENTE_MAX_OCTETS = 128 * 1024 * 1024;
const RETARD_MAX_SATURE_OCTETS = 64 * 1024;
const INTERVALLE_PING_MS = 25_000;
const DELAI_REQUETE_MS = 10_000;
const DELAI_FERMETURE_MS = 2000;
const IPV4_DANS_IPV6 = /^::ffff:([\d.]+)$/;

// Une box IPv6 reçoit un /64 entier, souvent un /56 ou un /48 : compter adresse par adresse ne limiterait rien.
function limitesDe(adresse) {
  if (!isIPv6(adresse)) return [[adresse, CONNEXIONS_MAX_PAR_IP]];
  const abregee = new SocketAddress({ address: adresse, family: "ipv6" }).address;
  const ipv4 = IPV4_DANS_IPV6.exec(abregee)?.[1];
  if (ipv4) return [[ipv4, CONNEXIONS_MAX_PAR_IP]];

  const [debut, fin = []] = abregee.split("::").map((cote) => (cote ? cote.split(":") : []));
  const groupes = [...debut, ...Array(8 - debut.length - fin.length).fill("0"), ...fin];
  return [
    [`${groupes.slice(0, 4).join(":")}::/64`, CONNEXIONS_MAX_PAR_IP],
    [`${groupes.slice(0, 3).join(":")}::/48`, CONNEXIONS_MAX_PAR_RESEAU],
  ];
}

export function creerRelais({
  derriereProxy = false,
  intervallePing = INTERVALLE_PING_MS,
  delaiRequete = DELAI_REQUETE_MS,
  delaiFermeture = DELAI_FERMETURE_MS,
  attenteMax = ATTENTE_MAX_OCTETS,
} = {}) {
  const salons = new Map();
  const reseaux = new Map();
  let attente = 0;

  // Node laisse 60 s pour finir les en-têtes, et ces prises ne sont pas encore comptées dans CONNEXIONS_MAX.
  const delais = { headersTimeout: delaiRequete, requestTimeout: delaiRequete, connectionsCheckingInterval: delaiRequete / 2 };
  const http = createServer(delais, (requete, reponse) => {
    const vivant = requete.url === "/sante";
    reponse.writeHead(vivant ? 200 : 404, { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "no-store" });
    reponse.end(vivant ? "ok" : "");
  });
  const ws = new WebSocketServer({
    noServer: true,
    maxPayload: TAILLE_MAX_TRAME,
    maxFragments: FRAGMENTS_MAX,
    maxBufferedChunks: MIETTES_MAX,
    perMessageDeflate: false,
    closeTimeout: delaiFermeture,
  });

  // Traefik ajoute l'adresse réelle en dernier : les précédentes viennent du client et peuvent mentir.
  const adresseDe = (requete) =>
    (derriereProxy && requete.headers["x-forwarded-for"]?.split(",").at(-1)?.trim()) || requete.socket.remoteAddress;

  // Ouvrir et fermer sans cesse ne dépasse jamais le nombre de connexions, mais coûte deux trames par tour à chaque présent.
  const compteDe = (reseau, max) => {
    const maintenant = Date.now();
    const compte = reseaux.get(reseau) ?? { ouvertes: 0, reserve: max * RAFALE, vu: maintenant };
    const recharge = ((maintenant - compte.vu) / 1000) * ((max * RAFALE) / DELAI_RECHARGE_S);
    compte.reserve = Math.min(max * RAFALE, compte.reserve + recharge);
    compte.vu = maintenant;
    return { reseau, compte, libre: compte.ouvertes < max && compte.reserve >= 1 };
  };

  // Sans destroy, la prise attend que le client ferme son côté, hors de toute limite.
  const refuser = (socket, statut) => {
    socket.once("finish", () => socket.destroy());
    socket.end(`HTTP/1.1 ${statut}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`);
  };

  // Les petites trames coûtent bien plus de mémoire que leurs octets : on les compte aussi.
  function envoyer(prise, donnees) {
    const retardMax = attente > attenteMax ? RETARD_MAX_SATURE_OCTETS : RETARD_MAX_OCTETS;
    if (prise.bufferedAmount > retardMax || prise.enAttente >= RETARD_MAX_TRAMES) return prise.terminate();
    prise.enAttente++;
    attente += donnees.length;
    prise.send(donnees, () => {
      prise.enAttente--;
      attente -= donnees.length;
    });
  }

  http.on("upgrade", (requete, socket, tete) => {
    socket.on("error", () => socket.destroy());
    const salon = CHEMIN_SALON.exec(requete.url ?? "")?.[1];
    if (!salon) return refuser(socket, "404 Not Found");
    // L'appli n'est pas un navigateur : une page web qui tenterait de se connecter est refusée.
    if (requete.headers.origin) return refuser(socket, "403 Forbidden");

    const comptes = limitesDe(adresseDe(requete)).map(([reseau, max]) => compteDe(reseau, max));
    if (ws.clients.size >= CONNEXIONS_MAX || comptes.some(({ libre }) => !libre)) {
      return refuser(socket, "429 Too Many Requests");
    }
    if ((salons.get(salon)?.size ?? 0) >= MEMBRES_MAX) return refuser(socket, "409 Conflict");
    ws.handleUpgrade(requete, socket, tete, (client) => accueillir(client, salon, comptes));
  });

  function accueillir(client, nomSalon, comptes) {
    const id = randomBytes(TAILLE_ID);
    const idTexte = id.toString("hex");
    const membres = salons.get(nomSalon) ?? new Map();
    const annoncer = (message) => {
      const texte = JSON.stringify(message);
      for (const [autre, prise] of membres) if (autre !== idTexte) envoyer(prise, texte);
    };

    client.enAttente = 0;
    envoyer(client, JSON.stringify({ type: "bienvenue", presents: [...membres.keys()] }));
    salons.set(nomSalon, membres.set(idTexte, client));
    for (const { reseau, compte } of comptes) {
      compte.ouvertes++;
      compte.reserve--;
      reseaux.set(reseau, compte);
    }
    annoncer({ type: "arrivee", id: idTexte });

    let reserve = RESERVE_TRAMES;
    let dernierPassage = Date.now();
    client.vivant = true;

    // Sans pause, un client exclu serait encore lu et relayé pendant tout le délai de fermeture.
    const exclure = () => {
      client.close(1008);
      client.pause();
    };
    const admettre = () => {
      if (client.readyState !== client.OPEN) return false;
      const maintenant = Date.now();
      reserve = Math.min(RESERVE_TRAMES, reserve + ((maintenant - dernierPassage) / 1000) * TRAMES_PAR_SECONDE);
      dernierPassage = maintenant;
      if (--reserve >= 0) return true;
      exclure();
      return false;
    };

    client.on("error", () => client.terminate());
    client.on("ping", admettre);
    client.on("pong", () => {
      if (admettre()) client.vivant = true;
    });

    client.on("message", (trame, binaire) => {
      if (!admettre()) return;
      if (!binaire || trame.length <= TAILLE_ID) return exclure();

      const destinataire = membres.get(trame.subarray(0, TAILLE_ID).toString("hex"));
      if (!destinataire || destinataire === client) return;
      envoyer(destinataire, Buffer.concat([id, trame.subarray(TAILLE_ID)]));
    });

    client.on("close", () => {
      membres.delete(idTexte);
      if (membres.size === 0) salons.delete(nomSalon);
      for (const { compte } of comptes) compte.ouvertes--;
      annoncer({ type: "depart", id: idTexte });
    });
  }

  const battement = setInterval(() => {
    for (const [reseau, compte] of reseaux) {
      if (compte.ouvertes === 0 && Date.now() - compte.vu > DELAI_RECHARGE_S * 1000) reseaux.delete(reseau);
    }
    for (const client of ws.clients) {
      if (!client.vivant) client.terminate();
      client.vivant = false;
      if (client.readyState === client.OPEN) client.ping();
    }
  }, intervallePing);

  return {
    http,
    salons,
    reseaux,
    get attente() {
      return attente;
    },
    fermer() {
      clearInterval(battement);
      for (const client of ws.clients) client.terminate();
      return new Promise((fini) => http.close(fini));
    },
  };
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const port = Number(process.env.PORT ?? 8787);
  const relais = creerRelais({ derriereProxy: process.env.DERRIERE_PROXY === "1" });
  relais.http.listen(port, process.env.HOTE ?? "0.0.0.0", () => console.log(`Relais aparte à l'écoute sur le port ${port}`));
  for (const signal of ["SIGTERM", "SIGINT"]) process.once(signal, () => relais.fermer().then(() => process.exit(0)));
}
