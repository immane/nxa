#!/bin/sh
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../../.." && pwd)
NAME=nxa-container-backend
BUILD="$ROOT/target/package-backend"

usage() {
  cat <<'EOF'
Usage: extensions/apps/container/package-backend.sh OUT

Build the local first-party nxa-container-backend companion into the explicit
output directory OUT as a native macOS or Linux tar.gz archive and SHA-256
sidecar. The archive is never overwritten. Requires python3, rustc and cargo;
macOS also requires codesign. This script does not upload or publish anything.
EOF
}

if [ "$#" -eq 1 ] && { [ "$1" = "-h" ] || [ "$1" = "--help" ]; }; then
  usage
  exit 0
fi
if [ "$#" -ne 1 ] || [ -z "$1" ] || [ "${1#-}" != "$1" ]; then
  usage >&2
  exit 2
fi
OUT=$1

if [ -L "$OUT" ] || { [ -e "$OUT" ] && [ ! -d "$OUT" ]; }; then
  echo "Output path must be a directory, not a file or symlink: $OUT" >&2
  exit 2
fi

command -v python3 >/dev/null 2>&1 || { echo "python3 is required." >&2; exit 1; }
command -v rustc >/dev/null 2>&1 || { echo "rustc is required." >&2; exit 1; }
command -v cargo >/dev/null 2>&1 || { echo "cargo is required." >&2; exit 1; }

TARGET=$(rustc -vV | sed -n 's/^host: //p')
if [ -z "$TARGET" ]; then
  echo "Could not determine the native Rust host target from rustc -vV." >&2
  exit 1
fi
ARCH=${TARGET%%-*}
case "$ARCH" in
  aarch64|x86_64) ;;
  *) echo "Unsupported native target architecture: $TARGET" >&2; exit 2 ;;
esac
case "$TARGET" in
  *-apple-darwin)
    SYSTEM=Darwin
    PROFILE=release-package
    case "$ARCH" in
      aarch64) EXPECTED_MACHINE=arm64 ;;
      x86_64) EXPECTED_MACHINE=x86_64 ;;
    esac
    ;;
  *-linux-*)
    SYSTEM=Linux
    PROFILE=release-linux-package
    EXPECTED_MACHINE=$ARCH
    ;;
  *)
    echo "Only native macOS and Linux builds are supported; found $TARGET." >&2
    exit 2
    ;;
esac

HOST_SYSTEM=$(uname -s)
HOST_MACHINE=$(uname -m)
if [ "$HOST_SYSTEM" != "$SYSTEM" ] || [ "$HOST_MACHINE" != "$EXPECTED_MACHINE" ]; then
  echo "Rust target $TARGET does not match this native host ($HOST_SYSTEM/$HOST_MACHINE); cross-compilation is not supported." >&2
  exit 2
fi
MACHINE=$HOST_MACHINE

if [ "$SYSTEM" = Darwin ]; then
  command -v codesign >/dev/null 2>&1 || { echo "codesign is required on macOS." >&2; exit 1; }
fi

VERSION=$(awk -F '"' '/^version = / { print $2; exit }' "$ROOT/crates/nxa-container/Cargo.toml")
if [ -z "$VERSION" ]; then
  echo "Could not read the nxa-container package version." >&2
  exit 1
fi

BASENAME="$NAME-$VERSION-$TARGET"
ARCHIVE="$OUT/$BASENAME.tar.gz"
SIDECAR="$ARCHIVE.sha256"
if [ -e "$ARCHIVE" ] || [ -L "$ARCHIVE" ] || [ -e "$SIDECAR" ] || [ -L "$SIDECAR" ]; then
  echo "Refusing to overwrite an existing backend archive or checksum in $OUT." >&2
  exit 2
fi

cargo build --profile "$PROFILE" --locked --offline --no-default-features \
  --target "$TARGET" --target-dir "$BUILD" \
  -p nxa-container --features companion-server --bin "$NAME"

BIN="$BUILD/$TARGET/$PROFILE/$NAME"
if [ -L "$BIN" ] || [ ! -f "$BIN" ]; then
  echo "Expected built executable is missing or not a regular file: $BIN" >&2
  exit 1
fi

if [ "$SYSTEM" = Darwin ]; then
  codesign --force --sign - "$BIN"
  codesign --verify --strict "$BIN"
fi

mkdir -p "$OUT"
python3 - "$ROOT/LICENSE" "$BIN" "$ARCHIVE" "$VERSION" "$TARGET" "$SYSTEM" "$MACHINE" "$PROFILE" <<'PY'
import gzip
import hashlib
import io
import json
from pathlib import Path
import sys
import tarfile

identity = "nxa-container-backend"
license_path = Path(sys.argv[1])
binary_path = Path(sys.argv[2])
archive = Path(sys.argv[3])
version, target, system, machine, profile = sys.argv[4:9]
sidecar = archive.with_name(archive.name + ".sha256")

if archive.exists() or archive.is_symlink() or sidecar.exists() or sidecar.is_symlink():
    print(f"Refusing to overwrite an existing backend archive or checksum: {archive}", file=sys.stderr)
    raise SystemExit(2)

name = archive.name[:-len(".tar.gz")]
files = {
    "bin/nxa-container-backend": (binary_path.read_bytes(), 0o755),
    "LICENSE": (license_path.read_bytes(), 0o644),
}
manifest = {
    "schema": "nxa.container-backend/1",
    "identity": identity,
    "version": version,
    "target": target,
    "system": system,
    "machine": machine,
    "build": {
        "crate": "nxa-container",
        "binary": "nxa-container-backend",
        "profile": profile,
        "features": ["companion-server"],
        "default_features": False,
        "locked": True,
        "offline": True,
    },
    "files": {
        path: {
            "bytes": len(data),
            "sha256": hashlib.sha256(data).hexdigest(),
            "mode": format(mode, "04o"),
        }
        for path, (data, mode) in files.items()
    },
}
files["manifest.json"] = ((json.dumps(manifest, indent=2) + "\n").encode(), 0o644)

# Fixed gzip/tar metadata makes packaging identical for identical inputs; it
# does not claim that compiler output or macOS ad hoc signing is reproducible.
with archive.open("xb") as raw:
    with gzip.GzipFile(fileobj=raw, mode="wb", filename="", mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w") as tar:
            for path, (data, mode) in sorted(files.items()):
                entry = tarfile.TarInfo(f"{name}/{path}")
                entry.size = len(data)
                entry.mode = mode
                entry.mtime = 0
                entry.uid = 0
                entry.gid = 0
                entry.uname = ""
                entry.gname = ""
                tar.addfile(entry, io.BytesIO(data))

digest = hashlib.sha256(archive.read_bytes()).hexdigest()
with sidecar.open("x") as handle:
    handle.write(f"{digest}  {archive.name}\n")
PY

BYTES=$(wc -c < "$ARCHIVE" | tr -d ' ')
printf '%s (%s bytes)\n' "$ARCHIVE" "$BYTES"
