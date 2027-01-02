#!/bin/bash
# Lance tous les tests en parallèle. À faire avant d'envoyer sur main : l'action GitHub ne les relance pas.
set -euo pipefail
cd "$(dirname "$0")"
[ -d relais/node_modules ] || (cd relais && pnpm install --frozen-lockfile)

# Le second passage essaie la barre de fenêtre de Windows et de Linux, absente sur Mac.
appli() { cd appli && cargo test --locked && cargo test --locked --features barre-integree --test echelles; }
relais() { cd relais && node --test; }
audit() { cd relais && pnpm audit --prod; }

parties=(appli relais audit)
journaux=$(mktemp -d)
processus=()
# Chaque partie a son groupe de processus : Ctrl+C arrête aussi ce qu'elle a lancé.
set -m
for partie in "${parties[@]}"; do
  "$partie" > "$journaux/$partie" 2>&1 &
  processus+=($!)
done
nettoyer() {
  for groupe in "${processus[@]}"; do kill -- "-$groupe" 2> /dev/null || true; done
  rm -rf "$journaux"
}
trap nettoyer EXIT

echo "Tests en cours : ${parties[*]}"
echec=0
for i in "${!parties[@]}"; do
  if wait "${processus[$i]}"; then
    echo "Réussi : ${parties[$i]}"
  else
    echec=1
    echo "ÉCHEC : ${parties[$i]}"
    cat "$journaux/${parties[$i]}"
  fi
done
exit "$echec"
