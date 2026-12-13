#!/usr/bin/env python3
"""Replace the 1024px PNG payload in an ICNS with the source icon.

iconutil re-encodes the 512@2x icon into a larger RGBA PNG even when the source
is a palette PNG. The source is pixel-identical, so substituting its bytes is
lossless and keeps the packaged App under the DMG budget.
"""

import argparse
import struct
import sys
from pathlib import Path


ICNS_MAGIC = b"icns"
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
TARGET_TYPE = b"ic10"
TARGET_SIZE = 1024


class Error(ValueError):
    pass


def png_size(payload):
    if len(payload) < 24 or payload[:8] != PNG_MAGIC or payload[12:16] != b"IHDR":
        raise Error("source is not a PNG")
    return struct.unpack(">II", payload[16:24])


def optimize(icns, icon):
    if len(icns) < 8 or icns[:4] != ICNS_MAGIC:
        raise Error("input is not an ICNS file")
    if struct.unpack(">I", icns[4:8])[0] != len(icns):
        raise Error("ICNS length header is inconsistent")
    if png_size(icon) != (TARGET_SIZE, TARGET_SIZE):
        raise Error("source icon must be 1024x1024")

    output = bytearray(ICNS_MAGIC + b"\0\0\0\0")
    offset = 8
    replaced = 0
    while offset < len(icns):
        if offset + 8 > len(icns):
            raise Error("truncated ICNS element")
        kind = icns[offset:offset + 4]
        length = struct.unpack(">I", icns[offset + 4:offset + 8])[0]
        if length < 8 or offset + length > len(icns):
            raise Error("invalid ICNS element length")
        payload = icns[offset + 8:offset + length]
        if kind == TARGET_TYPE:
            replaced += 1
            if replaced > 1:
                raise Error("duplicate 1024px icon element")
            payload = icon
        output.extend(kind)
        output.extend(struct.pack(">I", len(payload) + 8))
        output.extend(payload)
        offset += length
    if replaced != 1:
        raise Error("missing 1024px icon element")
    if len(output) > 0xFFFFFFFF:
        raise Error("optimized ICNS is too large")
    struct.pack_into(">I", output, 4, len(output))
    return bytes(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("icns", type=Path, help="ICNS file to rewrite in place")
    parser.add_argument("icon", type=Path, help="1024x1024 source PNG")
    args = parser.parse_args()
    temporary = args.icns.with_name(args.icns.name + ".tmp")
    try:
        optimized = optimize(args.icns.read_bytes(), args.icon.read_bytes())
        temporary.write_bytes(optimized)
        temporary.replace(args.icns)
    except (OSError, Error) as error:
        temporary.unlink(missing_ok=True)
        print(f"optimize-macos-icns: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
