#!/usr/bin/env python3
"""Losslessly repack the single-segment HFS+/ULMO image made by our packager."""

import argparse
from itertools import groupby
import plistlib
import struct
import subprocess
from pathlib import Path


SECTOR = 512
FOOTER = 512
HEADER = 204
RUN = struct.Struct(">IIQQQQ")
XZ = 0x80000008
END = 0xFFFFFFFF
ZERO = (0, 2)
# Keep each ULMO run within the 4 MiB limit accepted by older hdiutil versions.
MAX_RUN_SECTORS = 4 * 1024 * 1024 // SECTOR
# Limit this packager to small local release images, not arbitrary disk dumps.
MAX_DISK_SECTORS = 64 * 1024 * 1024 // SECTOR


def require(condition, message):
    if not condition:
        raise ValueError(message)


def xz(data, *arguments):
    return subprocess.run(
        ["xz", "--stdout", *arguments], input=data, stdout=subprocess.PIPE,
        check=True, timeout=60,
    ).stdout


def load(source):
    require(len(source) >= FOOTER, "truncated UDIF footer")
    footer = source[-FOOTER:]
    require(struct.unpack_from(">4sII", footer) == (b"koly", 4, FOOTER), "unsupported UDIF footer")
    running, offset, size, resource, resource_size = struct.unpack_from(">5Q", footer, 16)
    xml_offset, xml_size = struct.unpack_from(">2Q", footer, 216)
    sectors = struct.unpack_from(">Q", footer, 492)[0]
    require(
        (running, offset, resource, resource_size) == (0, 0, 0, 0)
        and size == xml_offset and xml_offset + xml_size == len(source) - FOOTER
        and struct.unpack_from(">I", footer, 80)[0] == 0 and 0 < sectors <= MAX_DISK_SECTORS,
        "expected a small unsigned, single-segment UDIF without a data-fork checksum",
    )
    # Signing, if ever enabled, must happen after this transformation.
    require(not any(footer[232:352]), "unexpected signed or extended UDIF footer")
    metadata = plistlib.loads(source[xml_offset:xml_offset + xml_size])
    return footer, metadata, source[:size], sectors


def partitions(metadata, fork, total_sectors):
    cursor = 0
    for item in metadata["resource-fork"]["blkx"]:
        table = item["Data"]
        require(len(table) >= HEADER and struct.unpack_from(">4sI", table) == (b"mish", 1),
                "unsupported UDIF block table")
        first, sectors, offset = struct.unpack_from(">3Q", table, 8)
        count = struct.unpack_from(">I", table, 200)[0]
        require(first == cursor and sectors <= total_sectors - cursor and offset == 0
                and len(table) == HEADER + RUN.size * count and count > 0,
                "invalid UDIF block table bounds")
        runs = list(RUN.iter_unpack(table[HEADER:]))
        relative = 0
        for i, (kind, _, start, length, offset, packed) in enumerate(runs):
            require(start == relative and length <= sectors - relative, "invalid UDIF run bounds")
            if kind == END:
                require(i == count - 1 and length == packed == 0 and relative == sectors,
                        "invalid UDIF run terminator")
            elif kind == XZ:
                require(0 < length <= MAX_RUN_SECTORS and 0 < packed <= len(fork) - offset,
                        "invalid ULMO run")
            else:
                require(kind in ZERO and packed == 0, "unexpected UDIF run type")
            relative += length
        require(runs[-1][0] == END, "missing UDIF run terminator")
        yield item, table[:HEADER], runs
        cursor += sectors
    require(cursor == total_sectors, "incomplete UDIF logical disk")


def decode(run, fork):
    _, _, _, sectors, offset, size = run
    data = xz(fork[offset:offset + size], "--decompress", "--memlimit-decompress=16MiB")
    require(len(data) == sectors * SECTOR, "ULMO run decoded to the wrong length")
    return data


def data_boundaries(raw, binary):
    """Locate data in the signed arm64 Mach-O, never in the Swift launcher."""
    if not binary:
        return []
    base = raw.find(binary)
    if base < 0 or base % SECTOR:
        # Fragmented files cannot be mapped by adding a single base offset.
        return []
    require(struct.unpack_from("<II", binary) == (0xFEEDFACF, 0x0100000C),
            "expected a thin arm64 multicall executable")
    count, size = struct.unpack_from("<II", binary, 16)
    pos = 32
    end = pos + size
    require(end <= len(binary), "truncated Mach-O load commands")
    offsets = {}
    for _ in range(count):
        command, length = struct.unpack_from("<II", binary, pos)
        require(8 <= length <= end - pos, "invalid Mach-O load command")
        if command == 0x19:  # LC_SEGMENT_64 followed by section_64 records
            require(length >= 72, "truncated Mach-O segment")
            sections = struct.unpack_from("<I", binary, pos + 64)[0]
            require(length == 72 + sections * 80, "invalid Mach-O section table")
            for section in range(pos + 72, pos + length, 80):
                name, segment, _, _, offset = struct.unpack_from("<16s16sQQI", binary, section)
                offsets[segment.rstrip(b"\0"), name.rstrip(b"\0")] = offset
        pos += length
    require(pos == end, "inconsistent Mach-O load commands")
    keys = [(b"__TEXT", b"__gcc_except_tab"), (b"__TEXT", b"__const"),
            (b"__TEXT", b"__unwind_info"), (b"__DATA_CONST", b"__got")]
    # Keep the code-only strategy on other linker layouts.
    cuts = [base + offsets.get(key, 0) for key in keys]
    cuts = [(cut + SECTOR // 2 - 1) // SECTOR * SECTOR for cut in cuts]
    bounds = [base, *cuts, base + len(binary)]
    return cuts if all(a < b for a, b in zip(bounds, bounds[1:])) else []


def compress(raw, code):
    if code:
        # ARM64 BCJ and four-byte literal contexts suit instructions.
        filters = ["--arm64"]
        modes = ["lc=2,lp=2" + tuning
                 for tuning in ("", ",nice=128", ",nice=64", ",nice=40",
                                ",mf=bt3", ",mf=bt2", ",mf=bt2,nice=128")]
    else:
        # Avoid rewriting data as branches. Try byte-oriented contexts for
        # strings and tables, and aligned contexts for unwind records.
        filters = []
        modes = ["lc=1,lp=0,pb=0,mf=bt3", "lc=2,lp=0,pb=0",
                 "lc=0,lp=2,pb=3,nice=40", "lc=0,lp=2,pb=3,nice=40,mf=bt2",
                 "lc=1,lp=0,pb=3,nice=40"]
    packed = min(
        (xz(raw, "--threads=1", "--check=none", *filters,
            "--lzma2=preset=9e,dict=8MiB," + mode) for mode in modes),
        key=len,
    )
    require(xz(packed, "--decompress", "--memlimit-decompress=16MiB") == raw,
            "recompressed ULMO run differs from the source")
    return packed


def repack(source, multicall=None):
    footer, metadata, fork, sectors = load(source)
    output = bytearray()
    hfs_partitions = replaced = 0
    for item, original_header, runs in partitions(metadata, fork, sectors):
        header = bytearray(original_header)
        hfs = "(Apple_HFS :" in item["Name"]
        hfs_partitions += hfs
        encoded_runs = []
        # A short final XZ run can contain the end of the signed executable.
        # Apply the size threshold to contiguous groups so data_boundaries
        # can match the entire file, without crossing any zero runs.
        for compressed, segment in groupby(runs, lambda r: hfs and r[0] == XZ):
            group = list(segment)
            if not compressed or not any(run[3] >= 512 for run in group):
                for kind, tag, first, length, offset, size in group:
                    new_offset = len(output) if kind != END else offset
                    encoded_runs.append((kind, tag, first, length, new_offset, size))
                    if size:
                        output.extend(fork[offset:offset + size])
                continue

            replaced += len(group)
            raw = b"".join(decode(run, fork) for run in group)
            cuts = data_boundaries(raw, multicall)
            start = 0
            for end in [*cuts, len(raw)]:
                while start < end:
                    block = raw[start:min(end, start + MAX_RUN_SECTORS * SECTOR)]
                    packed = compress(block, code=not cuts or start < cuts[0])
                    first = group[0][2] + start // SECTOR
                    length = len(block) // SECTOR
                    encoded_runs.append((XZ, group[0][1], first, length, len(output), len(packed)))
                    output.extend(packed)
                    buffer = struct.unpack_from(">I", header, 32)[0]
                    struct.pack_into(">I", header, 32, max(buffer, length * 3 // 2 + 2))
                    start += len(block)
        struct.pack_into(">I", header, 200, len(encoded_runs))
        item["Data"] = bytes(header) + b"".join(RUN.pack(*run) for run in encoded_runs)

    require(hfs_partitions == 1 and replaced > 0, "no HFS+ payload runs to repack")
    # Preserve the original partition and master CRCs: they cover logical
    # sectors, not the compressed bytes. The caller also runs hdiutil verify.
    # Remove indentation and base64 line breaks only if the plist round trips.
    xml = plistlib.dumps(metadata, sort_keys=False)
    compact = b"".join(line.strip() for line in xml.splitlines())
    if plistlib.loads(compact) == metadata:
        xml = compact
    footer = bytearray(footer)
    struct.pack_into(">Q", footer, 32, len(output))
    struct.pack_into(">2Q", footer, 216, len(output), len(xml))
    return bytes(output) + xml + bytes(footer)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--multicall", type=Path, help="signed arm64 executable in the image")
    args = parser.parse_args()
    try:
        with args.source.open("rb") as source:
            original = source.read(MAX_DISK_SECTORS * SECTOR + 1)
        require(len(original) <= MAX_DISK_SECTORS * SECTOR, "input image is too large")
        packed = repack(original, args.multicall.read_bytes() if args.multicall else None)
        with args.destination.open("xb") as destination:
            destination.write(packed)
    except (OSError, KeyError, ValueError, struct.error, subprocess.SubprocessError) as error:
        parser.exit(1, f"DMG repack failed: {error}\n")
    print(f"Repacked ULMO: {len(original):,} -> {len(packed):,} bytes")


if __name__ == "__main__":
    main()
