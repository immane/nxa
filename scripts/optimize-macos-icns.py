#!/usr/bin/env python3
"""Shrink the macOS ICNS payloads without changing their rendered pixels.

iconutil re-encodes every icon size as 8-bit RGBA PNG even when the source
palette uses fewer than 256 colors. Replace the 1024px payload with the source
PNG and losslessly re-encode the remaining RGBA PNGs as indexed PNGs. Keeping
the packaged App under the DMG budget depends on this transformation.
"""

import argparse
import struct
import sys
import zlib
from pathlib import Path


ICNS_MAGIC = b"icns"
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
TARGET_TYPE = b"ic10"
TARGET_SIZE = 1024
RGBA_COLOR_TYPE = 6
INDEXED_COLOR_TYPE = 3
MAX_PALETTE_ENTRIES = 256


class Error(ValueError):
    pass


def png_size(payload):
    if len(payload) < 24 or payload[:8] != PNG_MAGIC or payload[12:16] != b"IHDR":
        raise Error("source is not a PNG")
    return struct.unpack(">II", payload[16:24])


def png_chunks(payload):
    if len(payload) < 8 or payload[:8] != PNG_MAGIC:
        raise Error("not a PNG")
    offset = 8
    chunks = []
    while offset + 12 <= len(payload):
        length = struct.unpack_from(">I", payload, offset)[0]
        end = offset + 12 + length
        if end > len(payload):
            raise Error("truncated PNG chunk")
        kind = payload[offset + 4:offset + 8]
        data = payload[offset + 8:offset + 8 + length]
        crc = zlib.crc32(kind)
        crc = zlib.crc32(data, crc) & 0xFFFFFFFF
        if crc != struct.unpack_from(">I", payload, offset + 8 + length)[0]:
            raise Error("invalid PNG chunk checksum")
        chunks.append((kind, data))
        offset = end
        if kind == b"IEND":
            return chunks
    raise Error("missing PNG end chunk")


def paeth(left, above, upper_left):
    estimate = left + above - upper_left
    left_distance = abs(estimate - left)
    above_distance = abs(estimate - above)
    upper_left_distance = abs(estimate - upper_left)
    if left_distance <= above_distance and left_distance <= upper_left_distance:
        return left
    if above_distance <= upper_left_distance:
        return above
    return upper_left


def unfilter_scanlines(data, width, height, bytes_per_pixel):
    stride = width * bytes_per_pixel
    if len(data) != height * (stride + 1):
        raise Error("invalid PNG scanline length")
    output = bytearray()
    previous = bytearray(stride)
    offset = 0
    for _ in range(height):
        filter_type = data[offset]
        offset += 1
        row = bytearray(data[offset:offset + stride])
        offset += stride
        if filter_type == 1:
            for index in range(bytes_per_pixel, stride):
                row[index] = (row[index] + row[index - bytes_per_pixel]) & 0xFF
        elif filter_type == 2:
            for index in range(stride):
                row[index] = (row[index] + previous[index]) & 0xFF
        elif filter_type == 3:
            for index in range(stride):
                left = row[index - bytes_per_pixel] if index >= bytes_per_pixel else 0
                row[index] = (row[index] + ((left + previous[index]) >> 1)) & 0xFF
        elif filter_type == 4:
            for index in range(stride):
                left = row[index - bytes_per_pixel] if index >= bytes_per_pixel else 0
                above = previous[index]
                upper_left = (
                    previous[index - bytes_per_pixel]
                    if index >= bytes_per_pixel
                    else 0
                )
                row[index] = (row[index] + paeth(left, above, upper_left)) & 0xFF
        elif filter_type != 0:
            raise Error("unsupported PNG scanline filter")
        output.extend(row)
        previous = row
    return output


def decode_png_rgba(payload):
    chunks = png_chunks(payload)
    if not chunks or chunks[0][0] != b"IHDR" or len(chunks[0][1]) != 13:
        raise Error("invalid PNG header")
    width, height, depth, color_type, compression, filtering, interlace = struct.unpack(
        ">IIBBBBB", chunks[0][1]
    )
    if (
        depth != 8
        or color_type not in (RGBA_COLOR_TYPE, INDEXED_COLOR_TYPE)
        or compression != 0
        or filtering != 0
        or interlace != 0
    ):
        raise Error("unsupported PNG format")
    compressed = b"".join(data for kind, data in chunks if kind == b"IDAT")
    try:
        scanlines = zlib.decompress(compressed)
    except zlib.error as error:
        raise Error("invalid PNG image data") from error
    bytes_per_pixel = 4 if color_type == RGBA_COLOR_TYPE else 1
    pixels = unfilter_scanlines(scanlines, width, height, bytes_per_pixel)
    if color_type == RGBA_COLOR_TYPE:
        return width, height, bytes(pixels)
    palette = next((data for kind, data in chunks if kind == b"PLTE"), None)
    transparency = next((data for kind, data in chunks if kind == b"tRNS"), b"")
    if not palette or len(palette) % 3 != 0 or len(palette) > MAX_PALETTE_ENTRIES * 3:
        raise Error("invalid PNG palette")
    entries = len(palette) // 3
    if any(index >= entries for index in pixels):
        raise Error("PNG pixel index is outside its palette")
    rgba = bytearray()
    for index in pixels:
        rgba.extend(palette[index * 3:index * 3 + 3])
        rgba.append(transparency[index] if index < len(transparency) else 255)
    return width, height, bytes(rgba)


def png_chunk(kind, data):
    checksum = zlib.crc32(kind)
    checksum = zlib.crc32(data, checksum) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", checksum)


def filtered_row(row, previous, filter_type):
    output = bytearray(len(row))
    for index, value in enumerate(row):
        left = row[index - 1] if index else 0
        above = previous[index]
        upper_left = previous[index - 1] if index else 0
        if filter_type == 0:
            predicted = 0
        elif filter_type == 1:
            predicted = left
        elif filter_type == 2:
            predicted = above
        elif filter_type == 3:
            predicted = (left + above) >> 1
        else:
            predicted = paeth(left, above, upper_left)
        output[index] = (value - predicted) & 0xFF
    return output


def encode_indexed(width, height, rgba):
    colors = {}
    palette = bytearray()
    transparency = []
    indices = bytearray(width * height)
    for pixel in range(width * height):
        color = rgba[pixel * 4:pixel * 4 + 4]
        index = colors.get(color)
        if index is None:
            index = len(colors)
            if index >= MAX_PALETTE_ENTRIES:
                return None
            colors[color] = index
            palette.extend(color[:3])
            transparency.append(color[3])
        indices[pixel] = index
    scanlines = bytearray()
    previous = bytearray(width)
    for row_index in range(height):
        row = indices[row_index * width:(row_index + 1) * width]
        best = None
        best_score = None
        for filter_type in range(5):
            filtered = filtered_row(row, previous, filter_type)
            score = sum(min(value, 256 - value) for value in filtered)
            if best_score is None or score < best_score:
                best = bytes([filter_type]) + bytes(filtered)
                best_score = score
        scanlines.extend(best)
        previous = row
    output = bytearray(PNG_MAGIC)
    output.extend(png_chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, INDEXED_COLOR_TYPE, 0, 0, 0)))
    output.extend(png_chunk(b"PLTE", bytes(palette)))
    if any(alpha != 255 for alpha in transparency):
        output.extend(png_chunk(b"tRNS", bytes(transparency)))
    # Flat palette regions can compress better without per-row predictors.
    plain = b"".join(b"\0" + indices[i:i + width] for i in range(0, len(indices), width))
    compressed = min(zlib.compress(scanlines, 9), zlib.compress(plain, 9), key=len)
    output.extend(png_chunk(b"IDAT", compressed))
    output.extend(png_chunk(b"IEND", b""))
    return bytes(output)


def optimize_png(payload):
    if len(payload) < 29 or payload[:8] != PNG_MAGIC or payload[25] != RGBA_COLOR_TYPE:
        return payload
    try:
        width, height, rgba = decode_png_rgba(payload)
        optimized = encode_indexed(width, height, rgba)
    except (Error, struct.error):
        return payload
    if optimized is None or len(optimized) >= len(payload):
        return payload
    return optimized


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
    cache = {}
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
        elif payload.startswith(PNG_MAGIC):
            if payload not in cache:
                cache[payload] = optimize_png(payload)
            payload = cache[payload]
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
