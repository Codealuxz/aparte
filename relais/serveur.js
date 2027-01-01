// Relais aparte : fait passer des trames chiffrées entre les membres d'un salon.
// Il ne peut rien déchiffrer, n'enregistre rien et n'écrit aucun journal de connexion.

import { createServer } from "node:http";
import { randomBytes } from "node:crypto";
import { pathToFileURL } from "node:url";
import { WebSocketServer } from "ws";

const CHEMIN_SALON = /^\/salon\/([0-9a-f]{64})$/;
const TAILLE_ID = 8;
const TAILLE_MAX_TRAME = 40 * 1024;
const MEMBRES_MAX = 12;
const CONNEXIONS_MAX = 2000;
const CONNEXIONS_MAX_PAR_IP = 30;
const TRAMES_PAR_SECONDE = 40;
const RESERVE_TRAMES = 200;
const RETARD_MAX_OCTETS = 1024 * 1024;
const INTERVALLE_PING_MS = 25_000;

export function creerRelais({ derriereProxy = false, intervallePing = INTERVALLE_PING_MS } = {}) {
  const salons = new Map();
  const connexionsParIp = new Map();

  const http = createServer((requete, reponse) => {
    const vivant = requete.url === "/sante";
    reponse.writeHead(vivant ? 200 : 404, { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "no-store" });
    reponse.end(vivant ? "ok" : "");
  });
  const ws = new WebSocketServer({ noServer: true, maxPayload: TAILLE_MAX_TRAME, perMessageDeflate: false });

  // Traefik ajoute l'adresse réelle en dernier : les précédentes viennent du client et peuvent mentir.
  const adresseDe = (requete) =>
    (derriereProxy && requete.headers["x-forwarded-for"]?.split(",").at(-1)?.trim()) || requete.socket.remoteAddress;

  const refuser = (socket, statut) => socket.end(`HTTP/1.1 ${statut}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`);

  http.on("upgrade", (requete, socket, tete) => {
    socket.on("error", () => socket.destroy());
    const salon = CHEMIN_SALON.exec(requete.url ?? "")?.[1];
    if (!salon) return refuser(socket, "404 Not Found");
    // L'appli n'est pas un navigateur : une page web qui tenterait de se connecter est refusée.
    if (requete.headers.origin) return refuser(socket, "403 Forbidden");

    const ip = adresseDe(requete);
    if (ws.clients.size >= CONNEXIONS_MAX || (connexionsParIp.get(ip) ?? 0) >= CONNEXIONS_MAX_PAR_IP) {
      return refuser(socket, "429 Too Many Requests");
    }
    if ((salons.get(salon)?.size ?? 0) >= MEMBRES_MAX) return refuser(socket, "409 Conflict");
    ws.handleUpgrade(requete, socket, tete, (client) => accueillir(client, salon, ip));
  });

  function accueillir(client, nomSalon, ip) {
    const id = randomBytes(TAILLE_ID);
    const idTexte = id.toString("hex");
    const membres = salons.get(nomSalon) ?? new Map();
    const annoncer = (message) => {
      const texte = JSON.stringify(message);
      for (const [autre, prise] of membres) if (autre !== idTexte) prise.send(texte);
    };

    client.send(JSON.stringify({ type: "bienvenue", presents: [...membres.keys()] }));
    salons.set(nomSalon, membres.set(idTexte, client));
    connexionsParIp.set(ip, (connexionsParIp.get(ip) ?? 0) + 1);
    annoncer({ type: "arrivee", id: idTexte });

    let reserve = RESERVE_TRAMES;
    let dernierPassage = Date.now();
    client.vivant = true;
    client.on("pong", () => (client.vivant = true));
    client.on("error", () => client.terminate());

    client.on("message", (trame, binaire) => {
      const maintenant = Date.now();
      reserve = Math.min(RESERVE_TRAMES, reserve + ((maintenant - dernierPassage) / 1000) * TRAMES_PAR_SECONDE);
      dernierPassage = maintenant;
      if (!binaire || trame.length <= TAILLE_ID || --reserve < 0) return client.close(1008);

      const destinataire = membres.get(trame.subarray(0, TAILLE_ID).toString("hex"));
      if (!destinataire || destinataire === client) return;
      if (destinataire.bufferedAmount > RETARD_MAX_OCTETS) return destinataire.terminate();
      destinataire.send(Buffer.concat([id, trame.subarray(TAILLE_ID)]));
    });

    client.on("close", () => {
      membres.delete(idTexte);
      if (membres.size === 0) salons.delete(nomSalon);
      const restantes = connexionsParIp.get(ip) - 1;
      if (restantes > 0) connexionsParIp.set(ip, restantes);
      else connexionsParIp.delete(ip);
      annoncer({ type: "depart", id: idTexte });
    });
  }

  const battement = setInterval(() => {
    for (const client of ws.clients) {
      if (!client.vivant) client.terminate();
      client.vivant = false;
      if (client.readyState === client.OPEN) client.ping();
    }
  }, intervallePing);

  return {
    http,
    salons,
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
