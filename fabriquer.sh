#!/bin/bash
# Compile aparte et range le dossier à copier sur la clé dans sortie/APARTE.
# Usage : ./fabriquer.sh [mac] [windows] [linux]   (tout par défaut)
# linux-x64 ou linux-arm64 compile pour un seul processeur : l'action GitHub en confie un à chaque machine.
set -euo pipefail
cd "$(dirname "$0")/appli"
sortie="../sortie/APARTE"
cible="${CARGO_TARGET_DIR:-target}"
systemes="${*:-mac windows linux}"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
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

cible_linux() {
  case $1 in
    x64) echo x86_64-unknown-linux-gnu ;;
    arm64) echo aarch64-unknown-linux-gnu ;;
  esac
}

for systeme in $systemes; do
  case $systeme in
    mac)
      export MACOSX_DEPLOYMENT_TARGET=11.0
      cargo build --release --bin aparte --target aarch64-apple-darwin --target x86_64-apple-darwin
      appli="$sortie/aparte.app/Contents"
      rm -rf "$sortie/aparte.app"
      mkdir -p "$appli/MacOS" "$appli/Resources"
      lipo -create -output "$appli/MacOS/aparte" "$cible"/{aarch64,x86_64}-apple-darwin/release/aparte
      cp ressources/Info.plist "$appli/"
      for champ in CFBundleShortVersionString CFBundleVersion; do
        plutil -replace "$champ" -string "$version" "$appli/Info.plist"
      done
      cp ressources/aparte.icns "$appli/Resources/"
      # « runtime » : un autre programme ne peut ni glisser son code dans l'appli au lancement, ni lire sa mémoire.
      codesign --force --options runtime --sign - "$sortie/aparte.app"
      ;;
    windows)
      cargo build --release --bin aparte --target x86_64-pc-windows-gnu
      cp "$cible/x86_64-pc-windows-gnu/release/aparte.exe" "$sortie/aparte.exe"
      garder_en_memoire "$sortie/aparte.exe"
      ;;
    linux | linux-x64 | linux-arm64)
      processeurs=(x64 arm64)
      [ "$systeme" = linux ] || processeurs=("${systeme#linux-}")
      cibles=()
      for processeur in "${processeurs[@]}"; do cibles+=(--target "$(cible_linux "$processeur").2.28"); done
      cargo zigbuild --release --bin aparte "${cibles[@]}"
      for processeur in "${processeurs[@]}"; do
        cp "$cible/$(cible_linux "$processeur")/release/aparte" "$sortie/aparte-linux-$processeur"
      done
      cp ressources/lancer-linux.sh "$sortie/aparte-linux.sh"
      chmod +x "$sortie"/aparte-linux*
      ;;
    *) echo "Système inconnu : $systeme" >&2; exit 1 ;;
  esac
done
du -sh "$sortie"/*
