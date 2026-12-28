#!/bin/sh
set -eu

[ "$#" -eq 1 ] || { echo "Usage: $0 DMG" >&2; exit 2; }
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/private/var/folders}/nxa-dmg-smoke.XXXXXX")
mount="$work/mount"
mounted=0
cleanup() {
  if [ "$mounted" -eq 1 ]; then
    hdiutil detach "$mount" >/dev/null || return
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
mkdir "$mount" "$work/install with spaces"
test "$(wc -c < "$1")" -lt 1474560
hdiutil verify "$1"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$1"
mounted=1
test "$(readlink "$mount/Applications")" = /Applications
codesign --verify --deep --strict "$mount/nxa.app"
cp -R "$mount/nxa.app" "$work/install with spaces/"
hdiutil detach "$mount"
mounted=0
app="$work/install with spaces/nxa.app"
codesign --verify --deep --strict "$app"
nxa="$app/Contents/Resources/nxa"
python3 -B "$ROOT/scripts/check-unix-sessions.py" "$nxa"
python3 -B "$ROOT/scripts/check-release-cli.py" "$nxa"
python3 -B "$ROOT/crates/nxa-tui/tests/input_pressure.py" "$nxa" --multicall
python3 -B "$ROOT/crates/nxa-tui/tests/stage3_parity.py" "$nxa" --multicall
python3 -B "$ROOT/crates/nxa-tui/tests/core_workflow.py" "$nxa" --multicall
