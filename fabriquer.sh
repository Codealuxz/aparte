#!/bin/bash
# Compile aparte et range le dossier à copier sur la clé dans sortie/APARTE.
# Usage : ./fabriquer.sh [mac] [windows] [linux]   (tout par défaut)
set -euo pipefail
cd "$(dirname "$0")/appli"
sortie="../sortie/APARTE"
cible="${CARGO_TARGET_DIR:-target}"
systemes="${*:-mac windows linux}"
mkdir -p "$sortie"

# Sans ça, le programme contient les chemins de cet ordinateur, donc le nom de sa session.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=."
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$HOME=."

# Windows recopie alors le programme en mémoire : il peut encore se fermer une fois la clé retirée.
garder_en_memoire() {
  python3 -I - "$1" <<'PYTHON'
import struct, sys
REMOVABLE_RUN_FROM_SWAP = 0x0400
with open(sys.argv[1], "r+b") as exe:
    exe.seek(0x3C)
    entete = struct.unpack("<I", exe.read(4))[0]
    exe.seek(entete)
    assert exe.read(4) == b"PE\0\0", "en-tête Windows introuvable"
    exe.seek(entete + 22)
    options = struct.unpack("<H", exe.read(2))[0]
    exe.seek(entete + 22)
    exe.write(struct.pack("<H", options | REMOVABLE_RUN_FROM_SWAP))
PYTHON
}

for systeme in $systemes; do
  case $systeme in
    mac)
      export MACOSX_DEPLOYMENT_TARGET=11.0
      cargo build --release --bin aparte --target aarch64-apple-darwin
      cargo build --release --bin aparte --target x86_64-apple-darwin
      appli="$sortie/aparte.app/Contents"
      rm -rf "$sortie/aparte.app"
      mkdir -p "$appli/MacOS" "$appli/Resources"
      lipo -create -output "$appli/MacOS/aparte" "$cible"/{aarch64,x86_64}-apple-darwin/release/aparte
      cp ressources/Info.plist "$appli/"
      cp ressources/aparte.icns "$appli/Resources/"
      codesign --force --sign - "$sortie/aparte.app"
      ;;
    windows)
      cargo build --release --bin aparte --target x86_64-pc-windows-gnu
      cp "$cible/x86_64-pc-windows-gnu/release/aparte.exe" "$sortie/aparte.exe"
      garder_en_memoire "$sortie/aparte.exe"
      ;;
    linux)
      cargo zigbuild --release --bin aparte --target x86_64-unknown-linux-gnu.2.28
      cargo zigbuild --release --bin aparte --target aarch64-unknown-linux-gnu.2.28
      cp "$cible/x86_64-unknown-linux-gnu/release/aparte" "$sortie/aparte-linux-x64"
      cp "$cible/aarch64-unknown-linux-gnu/release/aparte" "$sortie/aparte-linux-arm64"
      cp ressources/lancer-linux.sh "$sortie/aparte-linux.sh"
      chmod +x "$sortie"/aparte-linux*
      ;;
    *) echo "Système inconnu : $systeme" >&2; exit 1 ;;
  esac
done
du -sh "$sortie"/*
