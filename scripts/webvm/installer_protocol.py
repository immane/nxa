#!/usr/bin/env python3
"""Host side of the nxa WebVM private installer protocol (protocol v1).

The wire format is binary and deliberately small: 12-byte header followed by a
bounded payload. Only a trusted host console adapter speaks this protocol to
the guest installer on /dev/hvc0.
"""

from __future__ import annotations

import hashlib
import socket
import struct
import time
from typing import Callable

MAGIC = b"NXI1"
HEADER = struct.Struct(">4sBBHI")
PROTOCOL_VERSION = 1
MAX_CHUNK_BYTES = 4000
MAX_PAYLOAD_BYTES = 65536
MAX_PACKAGE_BYTES = 16 * 1024 * 1024

READY = 1
BEGIN = 2
DATA = 3
COMMIT = 4
ACK = 5
ERROR = 6
INSTALLED = 7

ERR_INVALID = 1
ERR_TOO_LARGE = 2
ERR_BUILD_ID = 3
ERR_DIGEST = 4
ERR_IO = 5
ERR_TIMEOUT = 6
ERR_PROTOCOL = 7


class InstallerError(RuntimeError):
    pass


def encode_frame(frame_type: int, payload: bytes = b"", status: int = 0) -> bytes:
    if len(payload) > MAX_PAYLOAD_BYTES:
        raise ValueError("payload too large")
    return HEADER.pack(MAGIC, frame_type, status, 0, len(payload)) + payload


class Decoder:
    def __init__(self) -> None:
        self.buffer = bytearray()

    def feed(self, data: bytes) -> list[tuple[int, int, bytes]]:
        self.buffer.extend(data)
        frames: list[tuple[int, int, bytes]] = []
        while len(self.buffer) >= HEADER.size:
            magic, frame_type, status, reserved, length = HEADER.unpack_from(self.buffer)
            if magic != MAGIC or reserved != 0 or length > MAX_PAYLOAD_BYTES:
                raise InstallerError("invalid installer frame header")
            if len(self.buffer) < HEADER.size + length:
                break
            payload = bytes(self.buffer[HEADER.size:HEADER.size + length])
            del self.buffer[:HEADER.size + length]
            frames.append((frame_type, status, payload))
        return frames


def parse_ready(payload: bytes) -> dict:
    if len(payload) < 10:
        raise InstallerError("short ready frame")
    version, max_chunk, max_package, id_len = struct.unpack_from(">HHIH", payload)
    if len(payload) != 10 + id_len or id_len == 0:
        raise InstallerError("malformed ready frame")
    build_id = payload[10:].decode("ascii", "strict")
    if version != PROTOCOL_VERSION:
        raise InstallerError(f"unsupported installer protocol {version}")
    return {
        "version": version,
        "maxChunk": max_chunk,
        "maxPackage": max_package,
        "buildId": build_id,
    }


def begin_payload(build_id: str, package: bytes, digest: bytes | None = None) -> bytes:
    encoded_id = build_id.encode("ascii")
    if not encoded_id or len(encoded_id) > 63:
        raise ValueError("invalid build id")
    if digest is None:
        digest = hashlib.sha256(package).digest()
    if len(digest) != 32:
        raise ValueError("invalid digest")
    return struct.pack(">HHI", PROTOCOL_VERSION, 0, len(package)) + digest + struct.pack(">H", len(encoded_id)) + encoded_id


def parse_error(status: int, payload: bytes) -> InstallerError:
    code = {
        ERR_INVALID: "invalid",
        ERR_TOO_LARGE: "too_large",
        ERR_BUILD_ID: "build_id",
        ERR_DIGEST: "digest",
        ERR_IO: "io",
        ERR_TIMEOUT: "timeout",
        ERR_PROTOCOL: "protocol",
    }.get(status, f"code_{status}")
    return InstallerError(f"{code}: {payload.decode('utf-8', 'replace')}")


def install_stream(
    send: Callable[[bytes], None],
    read_frame: Callable[[float], tuple[int, int, bytes]],
    package: bytes,
    expected_build_id: str,
    digest: bytes | None = None,
    timeout: float = 20.0,
) -> dict:
    """Drive handshake and stop-and-wait transfer over abstract send/read."""
    started = time.monotonic()
    remaining = lambda: max(0.1, timeout - (time.monotonic() - started))

    frame_type, status, payload = read_frame(remaining())
    if frame_type != READY or status != 0:
        raise InstallerError(f"expected ready, received type {frame_type} status {status}")
    ready = parse_ready(payload)
    if ready["buildId"] != expected_build_id:
        raise InstallerError(f"guest build id mismatch: {ready['buildId']} != {expected_build_id}")
    if ready["maxChunk"] <= 0 or ready["maxChunk"] > MAX_CHUNK_BYTES:
        raise InstallerError("guest requested an invalid chunk size")
    if len(package) == 0 or len(package) > min(ready["maxPackage"], MAX_PACKAGE_BYTES):
        raise InstallerError("package exceeds the guest limit")

    send(encode_frame(BEGIN, begin_payload(expected_build_id, package, digest)))
    frame_type, status, payload = read_frame(remaining())
    if frame_type == ERROR:
        raise parse_error(status, payload)
    if frame_type != ACK or status != 0 or len(payload) != 4 or struct.unpack(">I", payload)[0] != 0:
        raise InstallerError("expected initial ack")

    sent = 0
    chunk_size = min(ready["maxChunk"], MAX_CHUNK_BYTES)
    while sent < len(package):
        chunk = package[sent:sent + chunk_size]
        send(encode_frame(DATA, chunk))
        sent += len(chunk)
        frame_type, status, payload = read_frame(remaining())
        if frame_type == ERROR:
            raise parse_error(status, payload)
        if frame_type != ACK or status != 0 or len(payload) != 4 or struct.unpack(">I", payload)[0] != sent:
            raise InstallerError(f"unexpected ack after {sent} bytes")

    send(encode_frame(COMMIT))
    frame_type, status, payload = read_frame(remaining())
    if frame_type == ERROR:
        raise parse_error(status, payload)
    if frame_type != INSTALLED or status != 0 or len(payload) != 36:
        raise InstallerError(f"unexpected final frame {frame_type} status {status}")
    installed_size = struct.unpack_from(">I", payload)[0]
    installed_digest = payload[4:36]
    expected_digest = hashlib.sha256(package).digest() if digest is None else digest
    if installed_size != len(package) or installed_digest != expected_digest:
        raise InstallerError("installed package metadata mismatch")
    return {"bytes": installed_size, "sha256": installed_digest.hex(), "ready": ready}


def install_socket(
    sock: socket.socket,
    package: bytes,
    build_id: str,
    timeout: float = 20.0,
    digest: bytes | None = None,
) -> dict:
    decoder = Decoder()
    pending: list[tuple[int, int, bytes]] = []

    def next_frame(wait: float) -> tuple[int, int, bytes]:
        if pending:
            return pending.pop(0)
        deadline = time.monotonic() + wait
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise InstallerError("installer timed out")
            sock.settimeout(remaining)
            chunk = sock.recv(65536)
            if not chunk:
                raise InstallerError("installer channel closed")
            pending.extend(decoder.feed(chunk))
            if pending:
                return pending.pop(0)

    return install_stream(sock.sendall, next_frame, package, build_id, digest=digest, timeout=timeout)
