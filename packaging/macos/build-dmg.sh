#!/usr/bin/env bash
# Membangun Hitam.app + .dmg untuk Mac Apple Silicon (arm64), lengkap dengan libmpv di dalamnya.
#
# Prasyarat: Xcode Command Line Tools, Rust, dan
#   brew install meson ninja pkgconf ffmpeg libass libplacebo little-cms2 dylibbundler
#
# libmpv dibangun sendiri karena versi Homebrew menarik VapourSynth + Python,
# yang tidak bisa dibundel dengan rapi.
set -euo pipefail
cd "$(dirname "$0")/../.."

MPV_VERSION=0.42.0
MPV_SHA256=bcfebbfa2b65a6d88dc97ea18117831072373e38b5785a2afb874ed4df5070dd

TARGET=aarch64-apple-darwin
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
BREW=$(brew --prefix)
APP=dist/Hitam.app
FRAMEWORKS="$APP/Contents/Frameworks"
WORK="$PWD/target/mpv-macos"

# ---- libmpv
if [ ! -f "$WORK/build/libmpv.2.dylib" ]; then
  mkdir -p "$WORK"
  curl -fL --retry 3 -o "$WORK/mpv.tar.gz" \
    "https://github.com/mpv-player/mpv/archive/refs/tags/v$MPV_VERSION.tar.gz"
  echo "$MPV_SHA256  $WORK/mpv.tar.gz" | shasum -a 256 -c -
  rm -rf "$WORK/src" "$WORK/build"
  mkdir -p "$WORK/src"
  tar -xzf "$WORK/mpv.tar.gz" -C "$WORK/src" --strip-components=1
  meson setup "$WORK/build" "$WORK/src" --buildtype=release \
    -Dlibmpv=true -Dcplayer=false -Dbuild-date=false \
    -Dvapoursynth=disabled -Djavascript=disabled -Dlua=disabled \
    -Dlibbluray=disabled -Dlibarchive=disabled -Dmanpage-build=disabled
  meson compile -C "$WORK/build"
fi

# ---- aplikasi
cargo build --release --target "$TARGET"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$FRAMEWORKS" "$APP/Contents/Resources"
cp "target/$TARGET/release/hitam" "$APP/Contents/MacOS/hitam"
sed "s/__VERSION__/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"

ICONSET="$(mktemp -d)/hitam.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256; do
  sips -z $s $s assets/hitam.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/hitam.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/hitam.icns"

# ---- salin libmpv beserta semua dependensinya ke dalam aplikasi
cp -L "$WORK/build/libmpv.2.dylib" "$FRAMEWORKS/libmpv.2.dylib"
chmod u+w "$FRAMEWORKS/libmpv.2.dylib"
install_name_tool -id @loader_path/libmpv.2.dylib "$FRAMEWORKS/libmpv.2.dylib"
# Bila ada pustaka yang tidak ketemu, dylibbundler bertanya; "quit" membuatnya berhenti
# (tanpa jawaban ia berputar selamanya).
dylibbundler -of -b -x "$FRAMEWORKS/libmpv.2.dylib" -d "$FRAMEWORKS" -p @loader_path/ \
  -s "$BREW/lib" <<< "quit"

# Semua dependensi sudah memakai @loader_path; rpath sisa (termasuk yang ganda,
# yang ditolak macOS) dibuang.
for lib in "$FRAMEWORKS"/*.dylib; do
  otool -l "$lib" | awk '/cmd LC_RPATH/ { getline; getline; print $2 }' | while read -r rpath; do
    install_name_tool -delete_rpath "$rpath" "$lib" 2>/dev/null || true
  done
done

# Tidak boleh ada dependensi yang masih menunjuk ke luar aplikasi
if otool -L "$FRAMEWORKS"/*.dylib | grep -E "^[[:space:]]+($BREW|/usr/local|@rpath)"; then
  echo "Masih ada dependensi di luar aplikasi (lihat di atas)." >&2
  exit 1
fi

# Tanda tangan ad-hoc: wajib di Apple Silicon setelah file diubah
for lib in "$FRAMEWORKS"/*.dylib; do
  codesign --force --sign - "$lib"
done
codesign --force --sign - "$APP"

# Pastikan libmpv yang dimuat memang yang ada di dalam aplikasi
LOADED=$("$APP/Contents/MacOS/hitam" --check-libmpv)
echo "libmpv dimuat dari: $LOADED"
case "$LOADED" in
  *Hitam.app/*) ;;
  *) echo "libmpv di dalam aplikasi gagal dimuat." >&2; exit 1 ;;
esac

# ---- .dmg
STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
DMG="dist/Hitam-$VERSION-macos-arm64.dmg"
rm -f "$DMG"
hdiutil create -volname Hitam -srcfolder "$STAGE" -format UDZO "$DMG"
echo "Selesai: $DMG"
