import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import net from "node:net";
import { setTimeout as pause } from "node:timers/promises";
import WebSocket from "ws";
import { creerRelais } from "./serveur.js";

const SALON = "a".repeat(64);
const AUTRE_SALON = "b".repeat(64);
const TAILLE_IMAGE = 950 * 1024;
const TAILLE_MORCEAU = 39 * 1024;
const TRAMES_PAR_SECONDE_APPLI = 30;
let relais, base;

async function demarrer(options) {
  const nouveau = creerRelais({ derriereProxy: true, delaiFermeture: 200, ...options });
  nouveau.http.listen(0, "127.0.0.1");
  await once(nouveau.http, "listening");
  return nouveau;
}

before(async () => {
  relais = await demarrer();
  base = `ws://127.0.0.1:${relais.http.address().port}`;
});
after(() => relais.fermer());

const venantDe = (adresse) => ({ headers: { "X-Forwarded-For": adresse } });
const salonNumero = (n) => n.toString(16).padStart(64, "0");
const prisesOuvertes = (serveur) => new Promise((ok) => serveur.http.getConnections((_, nombre) => ok(nombre)));

async function jusqua(condition, delai = 1500) {
  const limite = Date.now() + delai;
  while (!(await condition())) {
    if (Date.now() > limite) return false;
    await pause(20);
  }
  return true;
}

async function entrer(salon = SALON, options = {}) {
  const prise = new WebSocket(`${base}/salon/${salon}`, options);
  const file = [];
  const attentes = [];
  prise.on("message", (donnees, binaire) => {
    const recu = binaire ? donnees : JSON.parse(donnees);
    attentes.length ? attentes.shift()(recu) : file.push(recu);
  });
  prise.suivant = () => (file.length ? Promise.resolve(file.shift()) : new Promise((ok) => attentes.push(ok)));
  prise.file = file;
  prise.presents = (await prise.suivant()).presents;
  return prise;
}

const statutRefus = (chemin, options) =>
  new Promise((ok) => {
    const prise = new WebSocket(base + chemin, options);
    prise.on("unexpected-response", (_, reponse) => ok(reponse.statusCode));
    prise.on("open", () => {
      ok(101);
      prise.terminate();
    });
    prise.on("error", () => {});
  });

test("une trame arrive au bon membre, signée par le relais, et pas aux autres", async () => {
  const a = await entrer();
  const b = await entrer();
  const { id: idB } = await a.suivant();
  const c = await entrer();
  assert.equal(b.presents.length, 1);
  assert.equal(c.presents.length, 2);

  a.send(Buffer.concat([Buffer.from(idB, "hex"), Buffer.from("secret")]));
  await b.suivant();
  const recu = await b.suivant();
  assert.equal(recu.subarray(0, 8).toString("hex"), b.presents[0]);
  assert.equal(recu.subarray(8).toString(), "secret");
  assert.equal(c.file.length, 0);

  b.close();
  await a.suivant();
  assert.deepEqual(await a.suivant(), { type: "depart", id: idB });
  a.close();
  c.close();
});

test("deux salons ne se voient pas", async () => {
  const a = await entrer(SALON);
  const b = await entrer(AUTRE_SALON);
  assert.deepEqual(b.presents, []);
  a.close();
  b.close();
});

test("le salon disparaît quand il est vide", async () => {
  const a = await entrer("c".repeat(64));
  a.close();
  await once(a, "close");
  await new Promise((ok) => setTimeout(ok, 50));
  assert.equal(relais.salons.has("c".repeat(64)), false);
});

test("mauvais chemin, page web et salon plein sont refusés", async () => {
  assert.equal(await statutRefus("/salon/court"), 404);
  assert.equal(await statutRefus(`/salon/${SALON}`, { origin: "https://exemple.fr" }), 403);
  const plein = "d".repeat(64);
  const membres = [];
  for (let i = 0; i < 12; i++) membres.push(await entrer(plein));
  assert.equal(await statutRefus(`/salon/${plein}`), 409);
  membres.forEach((m) => m.close());
});

test("trop de trames, texte ou trame vide : déconnexion", async () => {
  const bavard = await entrer("e".repeat(64));
  for (let i = 0; i < 260; i++) bavard.send(Buffer.alloc(20));
  assert.equal((await once(bavard, "close"))[0], 1008);
  const texte = await entrer("e".repeat(64));
  texte.send("bonjour");
  assert.equal((await once(texte, "close"))[0], 1008);
});

test("une connexion refusée est détruite même si le client ne ferme jamais", async () => {
  assert.ok(await jusqua(async () => (await prisesOuvertes(relais)) === 0));
  const obstinees = ["/nulle-part", `/salon/${SALON}`].map((chemin) => {
    const prise = net.connect({ port: relais.http.address().port, host: "127.0.0.1", allowHalfOpen: true });
    prise.on("error", () => {});
    prise.recu = "";
    prise.on("data", (morceau) => (prise.recu += morceau));
    prise.write(`GET ${chemin} HTTP/1.1\r\nHost: x\r\nOrigin: https://exemple.fr\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n`);
    return prise;
  });
  assert.ok(await jusqua(() => obstinees.every((prise) => prise.recu)));
  assert.ok(await jusqua(async () => (await prisesOuvertes(relais)) === 0));
  assert.match(obstinees[0].recu, /^HTTP\/1\.1 404 /);
  assert.match(obstinees[1].recu, /^HTTP\/1\.1 403 /);
  obstinees.forEach((prise) => prise.destroy());
});

test("un /64 IPv6 compte comme une seule adresse, quelle que soit son écriture", async () => {
  const ecritures = (i) => [`2001:db8::${i}`, `2001:0DB8:0000:0000:${i}::1`, `2001:db8:0:0:0:${i}:0:1`][i % 3];
  const membres = [];
  for (let i = 1; i <= 90; i++) membres.push(await entrer(salonNumero(i), venantDe(ecritures(i))));
  assert.equal(await statutRefus(`/salon/${salonNumero(99)}`, venantDe("2001:db8::ffff:1")), 429);
  membres.push(await entrer(salonNumero(99), venantDe("2001:db8:0:1::1")));

  for (let i = 1; i <= 90; i++) membres.push(await entrer(salonNumero(i), venantDe(i % 2 ? "192.0.2.1" : "::ffff:c000:201")));
  assert.equal(await statutRefus(`/salon/${salonNumero(99)}`, venantDe("192.0.2.1")), 429);
  membres.push(await entrer(salonNumero(99), venantDe("192.0.2.2")));
  membres.forEach((m) => m.terminate());
});

test("un /48 IPv6 ne peut pas prendre toutes les places", async () => {
  const membres = [];
  for (let i = 0; i < 600; i++) membres.push(await entrer(salonNumero(i), venantDe(`2001:db8:5:${Math.floor(i / 90)}::1`)));
  assert.equal(await statutRefus(`/salon/${salonNumero(999)}`, venantDe("2001:db8:5:ffff::1")), 429);
  membres.push(await entrer(salonNumero(999), venantDe("2001:db8:6::1")));
  membres.forEach((m) => m.terminate());
});

test("se reconnecter sans cesse finit par être refusé, sans gêner les autres", async () => {
  const pirate = venantDe("203.0.113.77");
  const statuts = [];
  for (let n = 0; n < 210; n++) statuts.push(await statutRefus(`/salon/${salonNumero(900)}`, pirate));
  const admises = statuts.filter((statut) => statut === 101).length;
  assert.ok(admises >= 175 && admises <= 205, `${admises} connexions admises sur 210`);
  assert.equal(statuts.at(-1), 429);
  assert.equal(await statutRefus(`/salon/${salonNumero(901)}`, venantDe("203.0.113.78")), 101);
  await pause(700);
  assert.equal(await statutRefus(`/salon/${salonNumero(900)}`, pirate), 101, "la place revient avec le temps");
});

test("les réseaux partis sont oubliés", async () => {
  const serveur = await demarrer({ intervallePing: 30 });
  const prise = new WebSocket(`ws://127.0.0.1:${serveur.http.address().port}/salon/${SALON}`, venantDe("203.0.113.90"));
  await once(prise, "open");
  const compte = serveur.reseaux.get("203.0.113.90");
  assert.equal(compte.ouvertes, 1);
  prise.close();
  assert.ok(await jusqua(() => compte.ouvertes === 0));
  compte.vu -= 31_000;
  assert.ok(await jusqua(() => serveur.reseaux.size === 0));
  await serveur.fermer();
});

test("un client exclu n'est plus relayé pendant la fermeture", async () => {
  const a = await entrer(salonNumero(1));
  const b = await entrer(salonNumero(1));
  const trame = Buffer.concat([Buffer.from((await a.suivant()).id, "hex"), Buffer.from("trop tard")]);
  // Sans réponse à la fermeture, comme un client malveillant.
  a._receiver.removeAllListeners("conclude");
  a.send("texte interdit");
  a.send(trame);
  await pause(50);
  a.send(trame);
  assert.equal((await b.suivant()).type, "depart");
  assert.equal(b.file.length, 0);
  b.close();
});

test("les pings et les pongs comptent dans le débit", { timeout: 5000 }, async () => {
  for (const genre of ["ping", "pong"]) {
    const bavard = await entrer(salonNumero(2));
    const fermeture = once(bavard, "close");
    for (let i = 0; i < 260; i++) {
      if (bavard.readyState === WebSocket.OPEN) bavard[genre]();
      if (i % 20 === 0) await pause(5);
    }
    assert.equal((await fermeture)[0], 1008);
  }
});

test("un membre qui ne lit plus est déconnecté, même si seules des annonces l'attendent", async () => {
  const sourd = await entrer(salonNumero(3));
  // Retient les envois côté relais, comme un client dont les tampons sont pleins.
  [...relais.salons.get(salonNumero(3)).values()][0]._socket.cork();
  // Une adresse par passage : une seule serait vite refusée.
  for (let i = 0; i < 1100; i++) (await entrer(salonNumero(3), venantDe(`10.9.${i >> 8}.${i & 255}`))).terminate();
  assert.ok(await jusqua(() => sourd.readyState === WebSocket.CLOSED));
});

test("quand la mémoire est pleine, les plus en retard partent et les autres restent", async () => {
  const plein = await demarrer({ attenteMax: 2 * 1024 * 1024 });
  const adresse = `ws://127.0.0.1:${plein.http.address().port}/salon/`;
  const ouvrir = async (salon) => {
    const prise = new WebSocket(adresse + salonNumero(salon));
    prise.on("error", () => {});
    const [bienvenue] = await once(prise, "message");
    return Object.assign(prise, { presents: JSON.parse(bienvenue).presents });
  };
  const couples = [];
  for (let salon = 0; salon < 8; salon++) {
    const lecteur = await ouvrir(salon);
    const ecrivain = await ouvrir(salon);
    lecteur.pause();
    couples.push({ lecteur, ecrivain, id: Buffer.from(ecrivain.presents[0], "hex") });
  }
  const sain = await ouvrir(99);
  const ami = await ouvrir(99);
  let recus = 0;
  sain.on("message", (_, binaire) => (recus += binaire));
  let pire = 0;
  for (let tour = 0; tour < 60; tour++) {
    for (const { ecrivain, id } of couples) ecrivain.send(Buffer.concat([id, randomBytes(39 * 1024)]));
    ami.send(Buffer.concat([Buffer.from(ami.presents[0], "hex"), randomBytes(1000)]));
    await pause(15);
    pire = Math.max(pire, plein.attente);
  }
  const complet = (salon) => plein.salons.get(salonNumero(salon)).size === 2;
  const lu = await jusqua(() => recus === 60 && complet(99));
  const coupes = couples.filter((_, salon) => !complet(salon)).length;
  for (const prise of [sain, ami, ...couples.map(({ ecrivain }) => ecrivain)]) prise.terminate();
  const oublie = await jusqua(() => plein.attente === 0);
  await plein.fermer();
  assert.ok(pire > 1024 * 1024 && pire < 3 * 1024 * 1024, `${pire} octets en attente au pire`);
  assert.ok(lu, `${recus} messages reçus par celui qui lit`);
  assert.ok(coupes > 0, "personne n'est parti");
  assert.ok(oublie, "le compte ne revient pas à zéro");
});

test("un message envoyé en miettes est coupé, une trame ordinaire découpée par le réseau passe", async () => {
  const [a, b] = [await entrer(salonNumero(5), venantDe("203.0.113.92")), await entrer(salonNumero(5), venantDe("203.0.113.93"))];
  const [idB] = b.presents.length ? [Buffer.from((await a.suivant()).id, "hex")] : [];
  a.send(idB, { fin: false });
  for (let i = 0; i < 8; i++) a.send(Buffer.alloc(1), { fin: i === 7 });
  assert.ok(await jusqua(() => a.readyState === WebSocket.CLOSED), "des fragments sans fin");

  const lent = await entrer(salonNumero(5), venantDe("203.0.113.94"));
  lent._socket.setNoDelay(true);
  lent._socket.write(Buffer.from([0x82, 0xfe, 0x9c, 0x40, 0, 0, 0, 0]));
  for (let i = 0; i < 1000 && lent.readyState === WebSocket.OPEN; i++) {
    lent._socket.write(Buffer.alloc(1));
    await pause(1);
  }
  assert.ok(await jusqua(() => lent.readyState === WebSocket.CLOSED), "une trame octet par octet");

  const normal = await entrer(salonNumero(5), venantDe("203.0.113.95"));
  const trame = Buffer.concat([Buffer.from([0x82, 0xfe, 0x9c, 0x40, 0, 0, 0, 0]), idB, randomBytes(40_000 - 8)]);
  normal._socket.setNoDelay(true);
  for (let debut = 0; debut < trame.length; debut += 1200) {
    normal._socket.write(trame.subarray(debut, debut + 1200));
    await pause(1);
  }
  assert.ok(await jusqua(() => b.file.some((recu) => Buffer.isBuffer(recu) && recu.subarray(8).equals(trame.subarray(16)))));
  for (const prise of [normal, b]) prise.close();
});

test("une requête jamais finie est coupée", async () => {
  const presse = await demarrer({ delaiRequete: 200 });
  const lentes = ["", "GET /sante HTTP/1.1\r\nX-Lent: "].map((debut) => {
    const prise = net.connect(presse.http.address().port, "127.0.0.1");
    prise.on("error", () => {});
    prise.write(debut);
    return prise.resume();
  });
  await Promise.all(lentes.map((prise) => once(prise, "connect")));
  const coupees = await jusqua(() => lentes.every((prise) => prise.closed));
  lentes.forEach((prise) => prise.destroy());
  await presse.fermer();
  assert.ok(coupees);
});

test("une image de 950 Ko en morceaux de 39 Ko à 30 trames par seconde passe sans coupure", async () => {
  const a = await entrer(salonNumero(4), venantDe("203.0.113.91"));
  const b = await entrer(salonNumero(4), venantDe("203.0.113.91"));
  const idB = Buffer.from((await a.suivant()).id, "hex");
  const image = randomBytes(TAILLE_IMAGE);
  for (let debut = 0; debut < image.length; debut += TAILLE_MORCEAU) {
    a.send(Buffer.concat([idB, image.subarray(debut, debut + TAILLE_MORCEAU)]));
    await pause(1000 / TRAMES_PAR_SECONDE_APPLI);
  }
  const morceaux = [];
  for (let i = 0; i < Math.ceil(TAILLE_IMAGE / TAILLE_MORCEAU); i++) morceaux.push((await b.suivant()).subarray(8));
  assert.ok(Buffer.concat(morceaux).equals(image));
  assert.equal(a.readyState, WebSocket.OPEN);
  assert.equal(b.readyState, WebSocket.OPEN);
  a.close();
  b.close();
});
