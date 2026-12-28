#!/bin/sh
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
FEATURES=container,session-tasks-internal
BUILD="$ROOT/target/package-macos13"
OUT_SUFFIX=
case "${1-}" in
  # Retain the former opt-in spelling for local build callers.
  --five-surface) shift ;;
  --measurement-no-container|--measurement-companion)
    variant=${1#--}
    shift
    if [ "$#" -ne 1 ] || [ -z "$1" ] || [ "${1#-}" != "$1" ]; then
      echo "Usage: $0 --$variant OUT" >&2
      exit 2
    fi
    FEATURES=session-tasks-internal
    if [ "$variant" = measurement-companion ]; then
      FEATURES=container-companion,session-tasks-internal
    fi
    BUILD="$BUILD-$variant"
    OUT_SUFFIX=/$variant
    ;;
esac
if [ "$#" -gt 1 ] || { [ "$#" -eq 1 ] && [ "${1#-}" != "$1" ]; }; then
  printf '%s\n' 'Usage: scripts/package-macos-dmg.sh [OUT]' \
    '       scripts/package-macos-dmg.sh --measurement-no-container OUT' \
    '       scripts/package-macos-dmg.sh --measurement-companion OUT' \
    '  Builds the integrated arm64 DMG; requires Python 3, esbuild 0.28.2 and xz with ARM64 BCJ.' \
    '  Measurement builds require OUT and write under OUT/measurement-<variant>.'
  [ "$#" -eq 1 ] && [ "$1" = "--help" ] && exit 0
  exit 2
fi
OUT=${1:-"$ROOT/dist"}$OUT_SUFFIX
DMG="$OUT/nxa-macos-arm64.dmg"
APP="$OUT/nxa.app"
TARGET=aarch64-apple-darwin
PROFILE=release-package
APP_ICON="$ROOT/docs/icons/nxa-icon-1024.png"
VERSION=$(awk -F '"' '/^version = / { print $2; exit }' "$ROOT/crates/nxa-tui/Cargo.toml" | sed 's/-.*//')
SWIFTC=${SWIFTC:-$(xcrun --sdk macosx --find swiftc)}
MACOS_SDK=$(xcrun --sdk macosx --show-sdk-path)

case "$(uname -m)" in
  arm64) ;;
  *) echo "This first macOS package script targets Apple Silicon (arm64)." >&2; exit 2 ;;
esac

mkdir -p "$OUT"
if [ -e "$APP" ] || [ -L "$APP" ] || [ -e "$DMG" ] || [ -L "$DMG" ]; then
  echo "Refusing to overwrite an existing app or DMG in $OUT." >&2
  exit 2
fi

command -v python3 >/dev/null
NXA_ESBUILD=${NXA_ESBUILD:-esbuild}
if [ "$("$NXA_ESBUILD" --version)" != 0.28.2 ]; then
  echo 'Set NXA_ESBUILD to the esbuild 0.28.2 executable for Web asset minification.' >&2
  exit 1
fi
export NXA_ESBUILD
if ! xz --arm64 --lzma2 </dev/null >/dev/null; then
  echo 'An xz build with ARM64 BCJ support is required.' >&2
  exit 1
fi
# Repeated ARM64 instruction sequences compress better in ULMO than the
# smaller executable produced by outlining. Scope this to the final LTO link.
# Match the launcher and Info.plist. Targeting macOS 13 also reduces the
# compressed size of the bundled multicall executable.
# The measurement variant changes only FEATURES; keep every other input matched.
MACOSX_DEPLOYMENT_TARGET=13.0 CARGO_PROFILE_RELEASE_PACKAGE_OPT_LEVEL=z \
  cargo rustc --profile "$PROFILE" --locked \
  --target "$TARGET" --target-dir "$BUILD" -p nxa-cli --features "$FEATURES" --bin nxa \
  -- -C llvm-args=--enable-machine-outliner=never

mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$ROOT/packaging/macos/Info.plist" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
install -m 755 "$BUILD/$TARGET/$PROFILE/nxa" "$APP/Contents/Resources/nxa"
install -m 755 "$ROOT/scripts/config.sh" "$APP/Contents/Resources/nxa-config-multicall"
# Pass the SDK to the Clang link step too. Otherwise the launcher can record
# the deployment target as its SDK, changing WKWebView's native scrollbars.
"$SWIFTC" -sdk "$MACOS_SDK" -target arm64-apple-macos13.0 \
  -Xclang-linker -isysroot -Xclang-linker "$MACOS_SDK" \
  -parse-as-library -framework AppKit -framework Security -framework WebKit \
  -Osize -D NXA_MULTICALL "$ROOT/packaging/macos/NXA/main.swift" -o "$APP/Contents/MacOS/nxa"
# The launcher is re-signed by the packaging step; dropping its local symbols
# keeps the bundle small without affecting the AppKit/WebKit entry points.
strip -x "$APP/Contents/MacOS/nxa"
expected_sdk=$(xcrun --sdk macosx --show-sdk-version | cut -d. -f1,2)
linked_sdk=$(xcrun vtool -show-build "$APP/Contents/MacOS/nxa" | awk '$1 == "sdk" {print $2}' | cut -d. -f1,2)
if [ -z "$linked_sdk" ] || [ "$linked_sdk" != "$expected_sdk" ]; then
  echo "Launcher SDK mismatch: expected $expected_sdk, found ${linked_sdk:-unknown}." >&2
  exit 1
fi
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
# iconutil inflates the 512@2x PNG; substitute the pixel-identical source so
# the bundled icon keeps the 1024px representation without the extra bytes.
python3 "$ROOT/scripts/optimize-macos-icns.py" "$APP/Contents/Resources/nxa.icns" "$APP_ICON"
# Re-sign the multicall binary with the 16 KiB code-signature pages used by
# arm64 macOS; older codesign defaults to 4 KiB pages and adds thousands of
# hashes.
codesign --force --sign - --pagesize 16384 "$APP/Contents/Resources/nxa"
codesign --force --sign - --pagesize 16384 "$APP"
codesign --verify --deep --strict "$APP"

mkdir "$STAGING/disk"
cp -R "$APP" "$STAGING/disk/"
ln -s /Applications "$STAGING/disk/Applications"
# HFS+ compresses smaller than APFS for this bundle. ULMO requires macOS
# 10.15 or later; the app targets macOS 13.
hdiutil create -volname "nxa" -srcfolder "$STAGING/disk" -fs HFS+ -format ULMO "$STAGING/stock.dmg"
python3 "$ROOT/scripts/repack-macos-dmg.py" "$STAGING/stock.dmg" "$STAGING/package.dmg" \
  --multicall "$APP/Contents/Resources/nxa"
BYTES=$(wc -c < "$STAGING/package.dmg")
if [ "$BYTES" -ge 1474560 ]; then
  echo "DMG exceeds the floppy budget: $BYTES bytes (must be < 1474560)." >&2
  exit 1
fi
if [ "$BYTES" -ge 1450000 ]; then
  echo "::warning::DMG has only $((1474560 - BYTES - 1)) bytes of headroom."
fi
hdiutil verify "$STAGING/package.dmg"
mv "$STAGING/package.dmg" "$DMG"
echo "Created $DMG ($BYTES bytes)"
