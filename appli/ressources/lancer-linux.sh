#!/bin/sh
# Lance la version qui correspond au processeur.
dossier=$(dirname "$(readlink -f "$0")")
case $(uname -m) in
  x86_64) binaire="$dossier/aparte-linux-x64"; chargeur=/lib64/ld-linux-x86-64.so.2 ;;
  aarch64 | arm64) binaire="$dossier/aparte-linux-arm64"; chargeur=/lib/ld-linux-aarch64.so.1 ;;
  *) echo "Processeur non pris en charge : $(uname -m)" >&2; exit 1 ;;
esac
[ -x "$binaire" ] && exec "$binaire" "$@"
# Une clé en FAT32 est souvent montée sans droit d'exécution : le chargeur du système prend le relais.
APARTE_EXECUTABLE="$binaire" exec "$chargeur" "$binaire" "$@"
