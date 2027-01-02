#!/bin/sh
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
FEATURES=session-tasks-internal
VARIANT=full
EXPLICIT_VARIANT=0
MEASUREMENT=
usage() {
  printf '%s\n' 'Usage: scripts/package-macos-dmg.sh [OPTIONS] [OUT]' \
    '       scripts/package-macos-dmg.sh --variant core-minimal [OPTIONS] OUT' \
    '  --variant full|core-minimal  Select compile-time surface variant (default full).' \
    '  --measurement-no-container OUT  Write a compatibility copy under measurement-no-container.' \
    '  --measurement-companion OUT     Build the Container companion measurement.' \
    '  Builds an arm64 DMG; requires Python 3, esbuild 0.28.2 and xz with ARM64 BCJ.'
}
case "${1-}" in
  # Retain the former opt-in spelling for local build callers.
  --five-surface) shift ;;
esac
while [ "$#" -gt 0 ]; do
  case "$1" in
    --variant)
      [ "$#" -ge 2 ] || { usage >&2; exit 2; }
      VARIANT=$2
      EXPLICIT_VARIANT=1
      shift 2
      ;;
    --measurement-no-container)
      MEASUREMENT=measurement-no-container
      shift
      ;;
    --measurement-companion)
      MEASUREMENT=measurement-companion
      FEATURES=container-companion,session-tasks-internal
      shift
      ;;
    --help)
      usage
      exit 0
      ;;
    -*) usage >&2; exit 2 ;;
    *) break ;;
  esac
done
case "$VARIANT" in
  full|core-minimal) ;;
  *) echo "Unknown package variant: $VARIANT" >&2; usage >&2; exit 2 ;;
esac
if [ "$#" -gt 1 ] || { [ "$#" -eq 1 ] && [ "${1#-}" != "$1" ]; }; then
  usage >&2
  exit 2
fi
if [ -n "$MEASUREMENT" ] && [ "$#" -ne 1 ]; then
  usage >&2
  exit 2
fi
OUT=${1:-"$ROOT/dist"}
BUILD="$ROOT/target/package-macos13"
if [ -n "$MEASUREMENT" ]; then
  OUT="$OUT/$MEASUREMENT"
  BUILD="$BUILD-$MEASUREMENT"
fi
if [ "$EXPLICIT_VARIANT" -eq 1 ]; then
  OUT="$OUT/$VARIANT"
fi
if [ "$VARIANT" = core-minimal ]; then
  BUILD="$BUILD-core-minimal"
fi
DMG="$OUT/nxa-macos-arm64.dmg"
APP="$OUT/nxa.app"
TARGET=aarch64-apple-darwin
PROFILE=release-package
APP_ICON="$ROOT/docs/icons/nxa-icon-1024.png"
VERSION=$(awk -F '"' '/^version = / { print $2; exit }' "$ROOT/crates/nxa-tui/Cargo.toml" | sed 's/-.*//')
MACOS_SDK=$(xcrun --sdk macosx --show-sdk-path)
IDENTITY=${NXA_CODESIGN_IDENTITY:--}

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
if [ "$VARIANT" = full ]; then
  NXA_ESBUILD=${NXA_ESBUILD:-esbuild}
  if [ "$("$NXA_ESBUILD" --version)" != 0.28.2 ]; then
    echo 'Set NXA_ESBUILD to the esbuild 0.28.2 executable for Web asset minification.' >&2
    exit 1
  fi
  export NXA_ESBUILD
fi
if ! xz --arm64 --lzma2 </dev/null >/dev/null; then
  echo 'An xz build with ARM64 BCJ support is required.' >&2
  exit 1
fi
# Repeated ARM64 instruction sequences compress better in ULMO than the
# smaller executable produced by outlining. Let LLVM encode frames using
# Rust's panic personality in Mach-O compact unwind too; unrepresentable
# frames still fall back to DWARF. Basic register allocation grew the raw
# executable but reduced the compressed image. Size-aware block placement
# reduced both. Recheck these settings on LLVM updates.
# Match the launcher and Info.plist. Targeting macOS 13 also reduces the
# compressed size of the bundled multicall executable.
# Measurement options select only the output layout or an explicit Container
# companion feature set; keep every other input matched.
if [ "$VARIANT" = core-minimal ]; then
  set -- --no-default-features
  PACKAGE_FEATURES=$FEATURES
else
  set --
  PACKAGE_FEATURES="tui,web,app,$FEATURES"
fi
MACOSX_DEPLOYMENT_TARGET=13.0 CARGO_PROFILE_RELEASE_PACKAGE_OPT_LEVEL=z \
  cargo rustc --profile "$PROFILE" --locked \
  --target "$TARGET" --target-dir "$BUILD" -p nxa-cli \
  "$@" --features "$PACKAGE_FEATURES" --bin nxa \
  -- -C llvm-args=--enable-machine-outliner=never \
     -C llvm-args=--emit-compact-unwind-non-canonical=true \
     -C llvm-args=--enable-misched=false \
     -C llvm-args=--regalloc=basic \
     -C llvm-args=--apply-ext-tsp-for-size \
     -C llvm-args=--inline-threshold=5
printf 'variant=%s\nfeatures=%s\nsigning=%s\n' "$VARIANT" "$PACKAGE_FEATURES" \
  "${IDENTITY:--}" > "$OUT/package-variant.txt"

mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$ROOT/packaging/macos/Info.plist" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
install -m 755 "$BUILD/$TARGET/$PROFILE/nxa" "$APP/Contents/Resources/nxa"
install -m 755 "$ROOT/scripts/config.sh" "$APP/Contents/Resources/nxa-config-multicall"
if [ "$VARIANT" = core-minimal ]; then
  # The minimal variant ships no desktop AppKit/WebKit surface. Its bundle
  # trampoline only forwards argv to the multicall payload.
  CLANG=${CLANG:-$(xcrun --sdk macosx --find clang)}
  "$CLANG" -isysroot "$MACOS_SDK" -target arm64-apple-macos13.0 \
    -mmacosx-version-min=13.0 -O2 \
    "$ROOT/packaging/macos/NXA/minimal.c" -o "$APP/Contents/MacOS/nxa"
else
  SWIFTC=${SWIFTC:-$(xcrun --sdk macosx --find swiftc)}
  # Pass the SDK to the Clang link step too. Otherwise the launcher can record
  # the deployment target as its SDK, changing WKWebView's native scrollbars.
  "$SWIFTC" -sdk "$MACOS_SDK" -target arm64-apple-macos13.0 \
    -Xclang-linker -isysroot -Xclang-linker "$MACOS_SDK" \
    -parse-as-library -framework AppKit -framework Security -framework WebKit \
    -Osize -D NXA_MULTICALL "$ROOT/packaging/macos/NXA/main.swift" -o "$APP/Contents/MacOS/nxa"
fi
# The launcher is re-signed by the packaging step; dropping its local symbols
# keeps the bundle small.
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
codesign --force --sign "$IDENTITY" --pagesize 16384 "$APP/Contents/Resources/nxa"
codesign --force --sign "$IDENTITY" --pagesize 16384 "$APP"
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
