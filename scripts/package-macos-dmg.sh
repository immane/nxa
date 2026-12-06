#!/bin/sh
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
FIVE_SURFACE=0
if [ "${1-}" = "--five-surface" ]; then
  FIVE_SURFACE=1
  shift
fi
if [ "$#" -gt 1 ] || [ "${1-}" = "--help" ]; then
  printf '%s\n' 'Usage: scripts/package-macos-dmg.sh [--five-surface] [OUT]' \
    '  --five-surface  Build a local multicall candidate (not a release artifact).'
  [ "$#" -le 1 ] && exit 0
  exit 2
fi
if [ "$FIVE_SURFACE" -eq 1 ]; then
  OUT=${1:-"$ROOT/dist/five-surface-candidate"}
  DMG="$OUT/nxa-five-surface-arm64.dmg"
else
  OUT=${1:-"$ROOT/dist"}
  DMG="$OUT/nxa-macos-arm64.dmg"
fi
APP="$OUT/nxa.app"
TARGET=aarch64-apple-darwin
PROFILE=release-package
BUILD="$ROOT/target/macos-app/$TARGET/$PROFILE"
APP_ICON="$ROOT/docs/icons/nxa-icon-1024.png"
VERSION=$(awk -F '"' '/^version = / { print $2; exit }' "$ROOT/crates/nxa-tui/Cargo.toml" | sed 's/-.*//')
SWIFTC=${SWIFTC:-$(xcrun --sdk macosx --find swiftc)}
MACOS_SDK=$(xcrun --sdk macosx --show-sdk-path)

case "$(uname -m)" in
  arm64) ;;
  *) echo "This first macOS package script targets Apple Silicon (arm64)." >&2; exit 2 ;;
esac

mkdir -p "$OUT"
if [ -e "$APP" ] || [ -e "$DMG" ]; then
  echo "Refusing to overwrite an existing app or DMG in $OUT." >&2
  exit 2
fi

if [ "$FIVE_SURFACE" -eq 1 ]; then
  CARGO_PROFILE_RELEASE_PACKAGE_OPT_LEVEL=z cargo build --profile "$PROFILE" --locked \
    --target "$TARGET" --target-dir "$ROOT/target/stage4-implementation" \
    -p nxa-cli --features container --bins
  BACKEND="$ROOT/target/stage4-implementation/$TARGET/$PROFILE/nxa"
  BACKEND_NAME=nxa
  set -- -Osize -D NXA_MULTICALL
else
  cargo build --profile "$PROFILE" --locked --target "$TARGET" --target-dir "$ROOT/target/macos-app" \
    -p nxa-server --features nxa-server/container --bins
  BACKEND="$BUILD/nxa-server"
  BACKEND_NAME=nxa-server
  set -- -O
fi

mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$ROOT/packaging/macos/Info.plist" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
install -m 755 "$BACKEND" "$APP/Contents/Resources/$BACKEND_NAME"
if [ "$FIVE_SURFACE" -eq 1 ]; then
  install -m 755 "$ROOT/scripts/config.sh" "$APP/Contents/Resources/nxa-config-multicall"
fi
"$SWIFTC" -sdk "$MACOS_SDK" -target arm64-apple-macos13.0 -parse-as-library -framework AppKit -framework Security -framework WebKit \
  "$@" "$ROOT/packaging/macos/NXA/main.swift" -o "$APP/Contents/MacOS/nxa"
# The launcher is re-signed by the packaging step; dropping its local symbols
# keeps the bundle small without affecting the AppKit/WebKit entry points.
strip -x "$APP/Contents/MacOS/nxa"
chmod 755 "$APP/Contents/MacOS/nxa"

STAGING=$(mktemp -d "${TMPDIR:-/private/var/folders}/nxa-dmg.XXXXXX")
trap 'rm -rf "$STAGING"' EXIT HUP INT TERM
ICONSET="$STAGING/nxa.iconset"
mkdir "$ICONSET"
for SIZE in 16 32 128 256 512; do
  DOUBLE=$((SIZE * 2))
  sips -z "$SIZE" "$SIZE" "$APP_ICON" --out "$ICONSET/icon_${SIZE}x${SIZE}.png" >/dev/null
  sips -z "$DOUBLE" "$DOUBLE" "$APP_ICON" --out "$ICONSET/icon_${SIZE}x${SIZE}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/nxa.icns"
codesign --force --sign - "$APP"
codesign --verify --deep --strict "$APP"

mkdir "$STAGING/disk"
cp -R "$APP" "$STAGING/disk/"
ln -s /Applications "$STAGING/disk/Applications"
# HFS+ compresses smaller than APFS for this bundle. ULMO requires macOS
# 10.15 or later; the app targets macOS 13.
hdiutil create -volname "nxa" -srcfolder "$STAGING/disk" -fs HFS+ -format ULMO "$STAGING/package.dmg"
BYTES=$(wc -c < "$STAGING/package.dmg")
if [ "$BYTES" -ge 1474560 ]; then
  echo "DMG exceeds the floppy budget: $BYTES bytes (must be < 1474560)." >&2
  # Preserve an oversized candidate for measurement, never as the release DMG.
  if [ "$FIVE_SURFACE" -eq 0 ]; then exit 1; fi
fi
mv "$STAGING/package.dmg" "$DMG"
echo "Created $DMG ($BYTES bytes)"
