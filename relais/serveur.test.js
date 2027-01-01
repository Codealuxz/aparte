import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import WebSocket from "ws";
import { creerRelais } from "./serveur.js";

const SALON = "a".repeat(64);
const AUTRE_SALON = "b".repeat(64);
let relais, base;

before(async () => {
  relais = creerRelais();
  relais.http.listen(0, "127.0.0.1");
  await once(relais.http, "listening");
  base = `ws://127.0.0.1:${relais.http.address().port}`;
});
after(() => relais.fermer());

async function entrer(salon = SALON) {
  const prise = new WebSocket(`${base}/salon/${salon}`);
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
