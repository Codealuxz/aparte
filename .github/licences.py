"""Réunit les licences des bibliothèques intégrées à l'appli, pour les systèmes publiés.

Usage : licences.py <fichier de sortie>
"""
import json
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

CIBLES = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-pc-windows-gnu",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
]
NOMS = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "OFL", "UFL")
EXTENSIONS = ("", ".txt", ".md", ".mit", ".apache", ".apache2")
PROFONDEUR_MAX = 3
MANIFESTE = Path(__file__).resolve().parent.parent / "appli" / "Cargo.toml"


def integrees(cible):
    """Les paquets liés dans le programme, sans ceux qui ne servent qu'à compiler ou à tester."""
    commande = ["cargo", "metadata", "--locked", "--quiet", "--format-version", "1", "--filter-platform", cible]
    donnees = json.loads(subprocess.check_output([*commande, "--manifest-path", str(MANIFESTE)]))
    paquets = {p["id"]: p for p in donnees["packages"]}
    noeuds = {n["id"]: n for n in donnees["resolve"]["nodes"]}
    racine = donnees["resolve"]["root"]
    vus, pile = set(), [racine]
    while pile:
        paquet = pile.pop()
        if paquet not in vus:
            vus.add(paquet)
            pile += [d["pkg"] for d in noeuds[paquet]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return paquets[racine]["version"], {i: paquets[i] for i in vus - {racine}}


def fichiers_de_licence(dossier):
    for fichier in sorted(dossier.rglob("*")):
        proche = len(fichier.relative_to(dossier).parts) <= PROFONDEUR_MAX
        if proche and fichier.is_file() and fichier.name.upper().startswith(NOMS) and fichier.suffix.lower() in EXTENSIONS:
            yield fichier


paquets = {}
for cible in CIBLES:
    version, trouves = integrees(cible)
    paquets |= trouves

textes, sans_fichier = defaultdict(set), []
for paquet in paquets.values():
    nom = f"- {paquet['name']} {paquet['version']} ({paquet['license']}) {paquet['repository'] or ''}".rstrip()
    licences = list(fichiers_de_licence(Path(paquet["manifest_path"]).parent))
    if not licences:
        sans_fichier.append(nom)
    for licence in licences:
        textes[licence.read_text(errors="replace").replace("\r\n", "\n").strip()].add(nom)

blocs = [
    f"aparte {version} : licences des bibliothèques intégrées\n\n"
    "Le code d'aparte est sous licence MIT. Il contient les bibliothèques suivantes.",
    "Sans fichier de licence dans leur paquet, sous la licence indiquée :\n" + "\n".join(sorted(sans_fichier)),
]
for texte, noms in sorted(textes.items(), key=lambda bloc: min(bloc[1]).lower()):
    blocs.append("=" * 78 + "\n" + "\n".join(sorted(noms)) + "\n" + "-" * 78 + "\n" + texte)
Path(sys.argv[1]).write_text("\n\n".join(blocs) + "\n")
print(f"{len(paquets)} bibliothèques, {len(textes)} textes de licence")
