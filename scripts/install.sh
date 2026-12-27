#!/bin/sh
set -eu

if [ -t 1 ]; then
    printf '\033[38;2;57;255;136m%s\033[0m%s\n' \
        '██    ' '    ████████     ██      ██   ████████' \
        '  ██  ' '    ██      ██     ██  ██           ██' \
        '    ██' '    ██      ██       ██       ████████' \
        '  ██  ' '    ██      ██     ██  ██     ██    ██' \
        '██    ' '    ██      ██   ██      ██   ████████'
    printf '\n'
fi

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo_dir=$(CDPATH= cd -- "$script_dir/.." && pwd)
destination=${1:-"${HOME:?HOME must be set}/.local/bin"}
case "$destination" in /*) ;; *) destination="./$destination" ;; esac
command -v cargo >/dev/null 2>&1 || { echo "cargo is required to build nxa" >&2; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo "python3 is required by nxa-config" >&2; exit 1; }
printf 'Building nxa (release, container and session task support enabled)...\n'
(cd "$repo_dir" && cargo build --release --locked --no-default-features --target-dir "$repo_dir/target" \
    -p nxa-tui -p nxa-server -p nxa-headless \
    --features nxa-server/container,nxa-headless/container,nxa-server/session-tasks-internal,nxa-headless/session-tasks-internal,nxa-tui/session-tasks-internal --bins)
mkdir -p "$destination"
destination=$(CDPATH= cd -P -- "$destination" && pwd -P)
libexec="${destination%/*}/libexec"
private="$libexec/nxa"
for path in "$libexec" "$private" "$destination/nxa" \
    "$private/nxa-tui" "$private/nxa-server" "$private/nxa-headless" "$private/nxa-config"; do
    if [ -L "$path" ]; then
        printf 'Refusing symbolic-link destination: %s\n' "$path" >&2
        exit 1
    fi
done
for path in "$destination/nxa" "$private/nxa-tui" "$private/nxa-server" \
    "$private/nxa-headless" "$private/nxa-config"; do
    if [ -e "$path" ] && [ ! -f "$path" ]; then
        printf 'Refusing non-file destination: %s\n' "$path" >&2
        exit 1
    fi
done
mkdir -p "$private"
for binary in nxa-tui nxa-server nxa-headless; do
    install -m 755 "$repo_dir/target/release/$binary" "$private/$binary"
done
install -m 755 "$script_dir/config.sh" "$private/nxa-config"
install -m 755 "$script_dir/nxa" "$destination/nxa"
printf 'Installed nxa to %s\n' "$destination"
printf 'Ensure %s is in your PATH.\n' "$destination"
printf 'Start the TUI with: nxa\n'
if [ -f "$script_dir/setup.sh" ]; then
    printf 'Running project setup scripts...\n'
    sh "$script_dir/setup.sh"
fi
