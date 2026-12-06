#!/bin/sh
# Construit freeoptical_<version>_amd64.deb à la racine du dépôt.
# Le binaire doit marcher avec la glibc 2.35 (Ubuntu 22.04) : compilé tel quel sur
# une machine récente, il exigerait la glibc de celle-ci et ne se lancerait pas sur
# les distributions plus anciennes (« GLIBC_2.43 not found » sur Debian 13, 0.16.0).
# Trois façons de compiler, choisies dans cet ordre (ou imposées par
# FREEOPTICAL_CONSTRUCTION=zig|docker|local) :
#   zig    : cargo-zigbuild + zig installés (cargo install cargo-zigbuild) ;
#   docker : Docker installé, compilation dans packaging/Dockerfile (Ubuntu 22.04) ;
#   local  : cargo build normal, valable seulement si la machine a une glibc <= 2.35.
set -eu
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
DEB="freeoptical_${VERSION}_amd64.deb"
ROOT=target/deb/freeoptical

# Plus haute glibc acceptée : celle d'Ubuntu 22.04.
GLIBC_MAX=2.35

MODE=${FREEOPTICAL_CONSTRUCTION:-}
if [ -z "$MODE" ]; then
    if command -v cargo-zigbuild >/dev/null && command -v zig >/dev/null; then
        MODE=zig
    elif command -v docker >/dev/null && docker info >/dev/null 2>&1; then
        MODE=docker
    else
        MODE=local
    fi
fi
echo "Compilation : $MODE"

case "$MODE" in
zig)
    cargo zigbuild --release --locked --target "x86_64-unknown-linux-gnu.$GLIBC_MAX"
    BIN=target/x86_64-unknown-linux-gnu/release/freeoptical
    ;;
docker)
    IMAGE=freeoptical-construction
    docker build -q -t "$IMAGE" packaging/ >/dev/null
    mkdir -p "$HOME/.cargo/registry"
    docker run --rm --user "$(id -u):$(id -g)" \
        -v "$PWD:/projet" -w /projet \
        -v "$HOME/.cargo/registry:/cargo/registry" \
        -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=target/ubuntu2204 \
        -e PATH=/opt/rust/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
        "$IMAGE" /opt/rust/bin/cargo build --release --locked
    BIN=target/ubuntu2204/release/freeoptical
    ;;
local)
    cargo build --release --locked
    BIN=target/release/freeoptical
    ;;
*)
    echo "FREEOPTICAL_CONSTRUCTION inconnu : $MODE (zig, docker ou local)" >&2
    exit 1
    ;;
esac

# Version de glibc vraiment exigée (symboles faibles exclus : facultatifs au lancement).
GLIBC_REQUISE=$(objdump -T "$BIN" | awk '$2 != "w"' | grep -o 'GLIBC_[0-9.]*' \
    | sed 's/GLIBC_//' | sort -Vu | tail -1)
if [ "$(printf '%s\n%s\n' "$GLIBC_REQUISE" "$GLIBC_MAX" | sort -V | tail -1)" != "$GLIBC_MAX" ]; then
    echo "Le binaire exige la glibc $GLIBC_REQUISE (maximum accepté : $GLIBC_MAX) :" >&2
    echo "il ne se lancerait pas sur les distributions plus anciennes. Installer" >&2
    echo "cargo-zigbuild + zig, ou Docker, puis relancer ce script." >&2
    exit 1
fi

rm -rf "$ROOT"
install -Dm755 "$BIN" "$ROOT/usr/bin/freeoptical"
strip "$ROOT/usr/bin/freeoptical" 2>/dev/null || true
install -Dm644 packaging/freeoptical.desktop "$ROOT/usr/share/applications/freeoptical.desktop"
for taille in 48 64 128 256 512; do
    install -Dm644 "assets/icons/freeoptical-$taille.png" \
        "$ROOT/usr/share/icons/hicolor/${taille}x${taille}/apps/freeoptical.png"
done
install -Dm644 README.md "$ROOT/usr/share/doc/freeoptical/README.md"
install -Dm644 README.en.md "$ROOT/usr/share/doc/freeoptical/README.en.md"
install -Dm644 README.de.md "$ROOT/usr/share/doc/freeoptical/README.de.md"
install -Dm644 LICENSE-MIT "$ROOT/usr/share/doc/freeoptical/LICENSE-MIT"
install -Dm644 LICENSE-APACHE "$ROOT/usr/share/doc/freeoptical/LICENSE-APACHE"
cat > "$ROOT/usr/share/doc/freeoptical/copyright" <<COPYRIGHT
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: freeoptical
Source: https://github.com/jbandrivet/freeoptical

Files: *
Copyright: 2026 Jean-Baptiste Andrivet
License: MIT or Apache-2.0
 Voir /usr/share/doc/freeoptical/LICENSE-MIT et
 /usr/share/common-licenses/Apache-2.0.
COPYRIGHT

mkdir -p "$ROOT/DEBIAN"
cat > "$ROOT/DEBIAN/control" <<CONTROL
Package: freeoptical
Version: $VERSION
Section: science
Priority: optional
Architecture: amd64
Installed-Size: $(du -sk "$ROOT/usr" | cut -f1)
Depends: libc6 (>= $GLIBC_REQUISE)
Maintainer: Jean-Baptiste Andrivet <jeanbaptisteandrivet@gmail.com>
Homepage: https://github.com/jbandrivet/freeoptical
Description: Logiciel open-source de conception et de simulation optique séquentielle
 FreeOptical est un logiciel de conception optique séquentielle développé en Rust.
 Il permet de concevoir tout système optique surface par surface et intègre un
 moteur de lancer de rayons 3D exact (Snell-Descartes, surfaces sphériques,
 coniques et asphériques, miroirs, spot diagram, aberration sphérique,
 optimisation Damped Least Squares), une interface graphique et une interface
 terminal en français (freeoptical --tui) ainsi qu'un serveur Model Context
 Protocol (MCP) natif (freeoptical --mcp).
CONTROL

dpkg-deb --root-owner-group -b "$ROOT" "$DEB"
echo "$DEB"
