#!/usr/bin/env bash
# Builds Hitam.app + .dmg for Apple Silicon Macs (arm64), with libmpv bundled.
#
# Requirements: Xcode Command Line Tools, Rust, and
#   brew install meson ninja pkgconf ffmpeg libass libplacebo little-cms2 dylibbundler
#
# libmpv is built from source because Homebrew's build pulls in VapourSynth + Python,
# which can't be bundled cleanly.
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

# ---- app
cargo build --release --target "$TARGET"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$FRAMEWORKS" "$APP/Contents/Resources"
cp "target/$TARGET/release/hitam" "$APP/Contents/MacOS/hitam"
sed "s/__VERSION__/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"

ICONSET="$(mktemp -d)/hitam.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256; do
  sips -z $s $s assets/hitam-macos.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/hitam-macos.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/hitam.icns"

# ---- copy libmpv and all its dependencies into the app
cp -L "$WORK/build/libmpv.2.dylib" "$FRAMEWORKS/libmpv.2.dylib"
chmod u+w "$FRAMEWORKS/libmpv.2.dylib"
install_name_tool -id @loader_path/libmpv.2.dylib "$FRAMEWORKS/libmpv.2.dylib"
# If a library can't be found, dylibbundler asks; "quit" makes it stop
# (with no answer it loops forever).
dylibbundler -of -b -x "$FRAMEWORKS/libmpv.2.dylib" -d "$FRAMEWORKS" -p @loader_path/ \
  -s "$BREW/lib" <<< "quit"

# Every dependency uses @loader_path now; drop leftover rpaths (including duplicates,
# which macOS rejects).
for lib in "$FRAMEWORKS"/*.dylib; do
  otool -l "$lib" | awk '/cmd LC_RPATH/ { getline; getline; print $2 }' | while read -r rpath; do
    install_name_tool -delete_rpath "$rpath" "$lib" 2>/dev/null || true
  done
done

# No dependency may still point outside the app
if otool -L "$FRAMEWORKS"/*.dylib | grep -E "^[[:space:]]+($BREW|/usr/local|@rpath)"; then
  echo "Some dependencies still point outside the app (see above)." >&2
  exit 1
fi

# Ad-hoc signing: required on Apple Silicon after files change
for lib in "$FRAMEWORKS"/*.dylib; do
  codesign --force --sign - "$lib"
done
codesign --force --sign - "$APP"

# Make sure the libmpv that loads is the bundled one
LOADED=$("$APP/Contents/MacOS/hitam" --check-libmpv)
echo "libmpv loaded from: $LOADED"
case "$LOADED" in
  *Hitam.app/*) ;;
  *) echo "The bundled libmpv failed to load." >&2; exit 1 ;;
esac

# ---- .dmg
STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
DMG="dist/Hitam-$VERSION-macos-arm64.dmg"
rm -f "$DMG"
hdiutil create -volname Hitam -srcfolder "$STAGE" -format UDZO "$DMG"
echo "Done: $DMG"
