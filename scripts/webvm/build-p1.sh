#!/bin/bash
# Build the reproducible P1 i686 guest image and nxa package in the pinned
# Linux builder. Requires Docker; generated files stay under dist/webvm.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT="$ROOT/dist/webvm"
CACHE="$OUT/cache"
IMAGE=nxa-webvm-builder:p1

while [ $# -gt 0 ]; do
    case "$1" in
        --out) OUT=$2; shift 2 ;;
        --cache) CACHE=$2; shift 2 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done
mkdir -p "$OUT" "$CACHE"

docker build --platform linux/amd64 -t "$IMAGE" -f "$ROOT/packaging/webvm/builder.Dockerfile" "$ROOT/packaging/webvm" >/dev/null
docker run --rm --platform linux/amd64 \
    -v "$ROOT":/src:ro \
    -v "$OUT":/out \
    -v "$CACHE":/cache \
    -w /src \
    -e RUSTUP_TOOLCHAIN=1.99.0 \
    "$IMAGE" bash /src/scripts/webvm/build-p1-inner.sh /src /out /cache
python3 -B - "$OUT/manifest.json" <<'PY'
import json, sys
from pathlib import Path
manifest = json.loads(Path(sys.argv[1]).read_text())
print(json.dumps({
    "manifest": sys.argv[1],
    "guestBuildId": manifest["guestBuildId"],
    "nxaVersion": manifest["nxaVersion"],
    "baseBytes": manifest["image"]["baseBytes"],
    "kernel": manifest["image"]["kernel"],
    "rootfs": manifest["image"]["rootfs"],
    "package": manifest["package"],
}, indent=2))
PY
