#!/bin/sh
set -eu

if [ -n "${NXA_WEBVM_BINARY:-}" ]; then
    test -f "$NXA_WEBVM_BINARY"
    install -D -m 0755 "$NXA_WEBVM_BINARY" "$TARGET_DIR/usr/bin/nxa"
fi
