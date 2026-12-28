#!/usr/bin/env bash
# Exercise the development sandbox with and without shared networking.
set -euo pipefail
bwrap --version
root=$(mktemp -d /tmp/nxa-bwrap-probe.XXXXXX)
trap 'rm -rf "$root"' EXIT
bwrap --ro-bind / / --die-with-parent --new-session --unshare-all \
  --proc /proc --dev /dev --share-net \
  --bind /tmp /tmp --bind "$root" "$root" --chdir "$root" -- \
  /bin/sh -c 'printf probe > marker && test "$(cat marker)" = probe'
bwrap --ro-bind / / --die-with-parent --new-session --unshare-all \
  --proc /proc --dev /dev \
  --bind /tmp /tmp --bind "$root" "$root" --chdir "$root" -- \
  /usr/bin/true
