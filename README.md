# aparte

Un chat chiffré de bout en bout qui tient sur une clé USB, pour Mac, Windows et Linux.

Tu branches la clé, tu tapes ton code, tu parles. Rien à installer, pas de compte, pas de numéro de téléphone, et aucun message gardé.

![Écran d'accueil d'aparte, avec le code d'accès en cours de saisie](captures/code.png)

## Ce que ça fait

- **Messages et images** jusqu'à 12 personnes par salon, toutes connectées en même temps.
- **Rien sur le disque** : la conversation n'existe qu'en mémoire. Seuls ton identité, tes contacts et tes réglages sont gardés, chiffrés, sur la clé.
- **Brûler** efface la conversation chez tout le monde et dit qui ne l'a pas encore confirmé.
- **Retirer la clé** ferme l'appli. Elle se verrouille aussi seule après 10 minutes sans activité.
- **Des images sans traces** : elles sont refaites avant l'envoi, sans position, date ni modèle d'appareil.
- **Messages brouillés** dès que tu passes sur une autre fenêtre.

![Un message en train de se déchiffrer dans la conversation](captures/discussion.png)

## Utiliser

Télécharge [`aparte-cle.zip`](https://github.com/Codealuxz/aparte/releases/latest/download/aparte-cle.zip) dans la [dernière version](https://github.com/Codealuxz/aparte/releases/latest), ou [compile-la toi-même](#compiler). Décompresse-le, puis copie le contenu du dossier `APARTE` sur une clé au format exFAT.

| Système | Lancer |
|---|---|
| Mac | `aparte.app` |
| Windows | `aparte.exe` |
| Linux | `sh aparte-linux.sh` |

L'appli n'est pas signée par un éditeur reconnu, donc le système la bloque au premier lancement. Sur Mac, va dans Réglages Système, Confidentialité et sécurité, puis « Ouvrir quand même ». Sur Windows, clique sur « Informations complémentaires », puis « Exécuter quand même ».

1. **Prépare ta clé.** Au premier lancement, choisis un pseudo et un code. Le code ne se récupère pas.
2. **Invite quelqu'un.** Clique sur « Inviter » et donne le texte en main propre ou par Signal : celui qui l'a peut entrer dans le salon.
3. **Vérifie que c'est bien lui.** Clique sur son pseudo et compare son adresse avec celle qu'il t'a donnée par un autre moyen.

Chaque personne a besoin de sa propre clé. Ne copie jamais ton fichier `coffre.aparte` sur celle d'un autre : c'est ton identité.

![La fiche d'un membre dont l'adresse est vérifiée](captures/adresse.png)

## Comment ça protège

- **Le coffre** (`coffre.aparte`) est chiffré avec XChaCha20-Poly1305. La clé vient de ton code, passé dans Argon2id pour ralentir les essais. Un code facile à deviner est refusé.
- **Les échanges** passent par une session Noise `XXpsk0` entre chaque paire de membres, avec des clés jetables. Un coffre volé plus tard ne permet pas de lire les conversations d'avant.
- **Les identités** sont des adresses `aparte1...` tirées de la clé publique de chacun. Si quelqu'un prend le nom d'un contact connu, même avec des lettres qui se ressemblent, l'appli prévient.
- **Le relais** fait passer des trames chiffrées. Il ne peut rien déchiffrer et n'enregistre rien.

## Ce que ça ne protège pas

**Aucun audit indépendant n'a été fait. Ne confie pas ta sécurité physique à ce projet.**

- Un ordinateur piégé voit tout : ce que tu tapes et ce qui s'affiche.
- Le système garde ses traces : clé branchée, appli lancée.
- Quelqu'un peut photographier l'écran. L'appli demande au système de bloquer les captures, mais un Mac récent peut passer outre et la plupart des Linux l'ignorent.
- Une clé laissée sans surveillance peut revenir avec une fausse appli qui vole le code.
- Le relais voit les adresses IP, les heures, la taille et le rythme des échanges, et l'identifiant du salon.
- On n'exclut pas un membre : il faut changer de salon et réinviter les autres.
- Une invitation copiée reste dans le presse-papiers si tu retires la clé dans la minute.

Les versions Windows et Linux démarrent sur les machines de GitHub à chaque envoi, mais personne ne les a encore utilisées au quotidien.

## Compiler

Il faut Rust 1.96 ou plus récent. La version Mac se compile sur un Mac.

```
./fabriquer.sh mac
./fabriquer.sh windows
./fabriquer.sh linux
```

Sans argument, le script construit les trois. Tout arrive dans `sortie/APARTE`.

À chaque envoi sur `main`, GitHub lance les tests, compile les trois versions, puis vérifie que chacune démarre sur son système.

| Pour | Cibles Rust | Outils |
|---|---|---|
| Mac | `aarch64-apple-darwin`, `x86_64-apple-darwin` | outils en ligne de commande Xcode |
| Windows | `x86_64-pc-windows-gnu` | mingw-w64, Python 3 |
| Linux | `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | Zig, cargo-zigbuild |

Les tests ont besoin de Node 24 et de pnpm, car ils lancent un vrai relais :

```
cd relais && pnpm install && node --test
cd ../appli && cargo test
```

## Héberger son relais

Par défaut, l'appli passe par `wss://aparte.codealuxz.fr`, prêté sans garantie de disponibilité. Pour utiliser le tien :

```
docker build -t aparte-relais relais
docker run -p 127.0.0.1:8787:8787 aparte-relais
```

Place devant un reverse proxy avec un certificat : hors du réseau local, l'appli n'accepte que `wss://`. Le proxy doit ajouter l'adresse du client à la fin de `X-Forwarded-For`. Indique ensuite l'adresse du relais en préparant ta clé, ou en créant un nouveau salon dans les réglages.

Sans proxy devant, ajoute `-e DERRIERE_PROXY=0`. Sinon, n'importe qui peut mentir sur son adresse IP et contourner les limites.

## Signaler une faille

Passe par un [signalement privé](https://github.com/Codealuxz/aparte/security/advisories/new), jamais par un ticket public.

## Licence

Le code est sous licence [MIT](LICENSE).

Deux éléments n'en font pas partie et gardent tous droits réservés. Remplace-les si tu redistribues le projet :

- la police Luxz Mono, dans `appli/ressources/polices/`
- les icônes Trame, dans `appli/ressources/icones/`
