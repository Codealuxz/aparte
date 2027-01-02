#!/bin/bash
# Publie la version écrite dans appli/Cargo.toml, sauf si elle l'est déjà.
# Usage : publier.sh <dossier des fichiers à joindre>
#         publier.sh   répond seulement nouvelle=true ou nouvelle=false
# ESSAI=true prépare un brouillon que personne d'autre ne voit, sans rien publier.
set -euo pipefail
fichiers=${1:+$(cd "$1" && pwd)}
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' appli/Cargo.toml | head -1)
if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "::error::numéro de version illisible dans appli/Cargo.toml : « $version »" >&2
  exit 1
fi

etiquette="v$version"
titre="aparte $version"
options=(--latest)
nouvelle=true
if [ "${ESSAI:-}" = true ]; then
  etiquette="essai-${GITHUB_RUN_ID:-local}"
  titre="Essai de publication ($version)"
  options=(--draft)
else
  # Une panne de GitHub arrête le script ici, au lieu de passer pour une version absente.
  # Un brouillon laissé par une publication coupée ne compte pas comme publié.
  publiees=$(gh release list --exclude-drafts --limit 1000 --json tagName --jq '.[].tagName')
  if grep -qxF "$etiquette" <<< "$publiees"; then nouvelle=false; fi
fi

if [ -z "$fichiers" ]; then
  echo "nouvelle=$nouvelle"
  exit 0
elif [ "$nouvelle" = false ]; then
  echo "La version $version est déjà publiée : rien à faire."
  exit 0
fi

precedente=$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || true)
changements=$(git log --no-merges --format='- %s' "${precedente:+$precedente..}HEAD" | grep -vF '[skip ci]' || true)

notes=$(mktemp)
cat > "$notes" <<NOTES
Chat chiffré de bout en bout sur clé USB, pour Mac, Windows et Linux.

## Nouveautés

${changements:-- Pas de changement visible.}

## Installer

1. Télécharge \`aparte-cle.zip\` ci-dessous et décompresse-le.
2. Copie le contenu du dossier \`APARTE\` sur une clé USB au format exFAT.
3. Lance \`aparte.app\` sur Mac, \`aparte.exe\` sur Windows, ou \`sh aparte-linux.sh\` sur Linux.

Pour mettre à jour une clé, remplace ses fichiers mais garde ton \`coffre.aparte\`.

L'appli n'est pas signée par un éditeur reconnu, donc le système la bloque au premier lancement :

- **Mac** : ouvre Réglages Système, Confidentialité et sécurité, puis « Ouvrir quand même ».
- **Windows** : clique sur « Informations complémentaires », puis « Exécuter quand même ».

## Limites

Aucun audit indépendant n'a été fait : ne confie pas ta sécurité physique à ce projet.

Ces fichiers viennent de [ce passage de l'action Compiler](https://github.com/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID), qui les a compilés puis a démarré l'appli sur Mac, Windows et Linux. Le zip contient \`SHA256SUMS\` pour vérifier chaque fichier.
NOTES

gh release create "$etiquette" "$fichiers/aparte-cle.zip" "$fichiers/LICENCES-BIBLIOTHEQUES.txt" \
  --target "$GITHUB_SHA" --title "$titre" --notes-file "$notes" "${options[@]}"
