#!/bin/sh
# Run every idempotent setup module in scripts/setup.d in lexical order.
#
# New setup scripts are picked up automatically: add an executable or
# non-executable .sh/.py file with a numeric prefix (for example
# 20-something.py). Modules run with no arguments, must be safe to rerun,
# and should skip gracefully when an optional host prerequisite is missing.
# The first failing module stops the run with a non-zero exit status.
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
setup_dir="$script_dir/setup.d"

if [ "${1:-}" = "--list" ]; then
    [ "$#" -eq 1 ] || { printf 'usage: %s [--list]\n' "$0" >&2; exit 2; }
    if [ -d "$setup_dir" ]; then
        for file in "$setup_dir"/*; do
            [ -f "$file" ] || continue
            case "${file##*/}" in
                .*|_*) continue ;;
            esac
            case "$file" in
                *.sh|*.py) printf '%s\n' "${file##*/}" ;;
            esac
        done
    fi
    exit 0
fi
if [ "$#" -ne 0 ]; then
    printf 'usage: %s [--list]\n' "$0" >&2
    exit 2
fi
if [ ! -d "$setup_dir" ]; then
    exit 0
fi

found=0
for file in "$setup_dir"/*; do
    [ -f "$file" ] || continue
    case "${file##*/}" in
        .*|_*) continue ;;
    esac
    case "$file" in
        *.sh|*.py) ;;
        *) continue ;;
    esac
    found=1
    printf '==> setup: %s\n' "${file##*/}"
    case "$file" in
        *.sh)
            if [ -x "$file" ]; then "$file"; else sh "$file"; fi
            ;;
        *.py)
            if [ -x "$file" ]; then "$file"; else python3 "$file"; fi
            ;;
    esac
done
if [ "$found" -eq 0 ]; then
    printf '==> setup: no setup scripts found\n'
fi
