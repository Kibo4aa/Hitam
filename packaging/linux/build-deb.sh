#!/usr/bin/env bash
# Membangun paket .deb (Ubuntu, Debian, Linux Mint, dan turunannya).
#
# Prasyarat build: Rust, pkg-config, libssl-dev.
# libmpv tidak ikut dipaket: diambil dari distro lewat dependensi.
set -euo pipefail
cd "$(dirname "$0")/../.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ARCH=$(dpkg --print-architecture)
ROOT=dist/deb-root

cargo build --release

rm -rf "$ROOT"
install -Dm755 target/release/hitam "$ROOT/usr/bin/hitam"
install -Dm644 packaging/linux/hitam.desktop "$ROOT/usr/share/applications/hitam.desktop"
install -Dm644 assets/hitam.png "$ROOT/usr/share/icons/hicolor/256x256/apps/hitam.png"
install -Dm644 LICENSE "$ROOT/usr/share/doc/hitam/copyright"

mkdir -p "$ROOT/DEBIAN"
cat > "$ROOT/DEBIAN/control" <<CONTROL
Package: hitam
Version: $VERSION
Architecture: $ARCH
Maintainer: Kibo4aa
Homepage: https://github.com/Kibo4aa/Hitam
Section: video
Priority: optional
Depends: libc6, libssl3 | libssl1.1, libmpv2 | libmpv1, libgl1, libegl1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-egl1, libx11-6, libxcursor1, libxi6, libxrandr2
Recommends: ffmpeg, xdg-desktop-portal
Description: Pemutar video dan penampil gambar ringan
 Memutar video dan audio lewat libmpv, membuka serta mengedit gambar
 (crop, putar, balik), dan memotong video tanpa encode ulang dengan FFmpeg.
CONTROL

DEB="dist/hitam_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "$ROOT" "$DEB"
echo "Selesai: $DEB"
