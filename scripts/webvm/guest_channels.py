#!/usr/bin/env python3
"""Host-side P2 channel clients for PTY and local Web proxy protocols."""

from __future__ import annotations

import json
import select
import socket
import struct
import time

HEADER = struct.Struct(">4sBBHI")
MAX_PAYLOAD = 4000
PTY_MAGIC = b"NXP1"
WEB_MAGIC = b"NXW1"

PTY_ATTACH = 1
PTY_INPUT = 2
PTY_RESIZE = 3
PTY_DETACH = 4
PTY_RESTART = 5
PTY_READY = 0x81
PTY_OUTPUT = 0x82
PTY_EXIT = 0x83
PTY_ERROR = 0x84

WEB_OPEN = 1
WEB_REQUEST = 2
WEB_END = 3
WEB_CANCEL = 4
WEB_RESPONSE = 0x81
WEB_CLOSE = 0x82
WEB_ERROR = 0x83


class ChannelError(RuntimeError):
    pass


def encode_frame(magic: bytes, frame_type: int, stream: int = 0, payload: bytes = b"", status: int = 0) -> bytes:
    if len(payload) > MAX_PAYLOAD:
        raise ValueError("payload too large")
    return HEADER.pack(magic, frame_type, status, stream, len(payload)) + payload


class FrameSocket:
    def __init__(self, sock: socket.socket):
        self.sock = sock
        self.buffer = bytearray()
        self.frames: list[tuple[bytes, int, int, int, bytes]] = []

    @classmethod
    def connect(cls, path: str, deadline: float = 15.0) -> "FrameSocket":
        end = time.monotonic() + deadline
        while True:
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                sock.connect(path)
                return cls(sock)
            except OSError:
                sock.close()
                if time.monotonic() >= end:
                    raise TimeoutError(f"channel socket did not appear: {path}")
                time.sleep(0.05)

    def close(self) -> None:
        self.sock.close()

    def send(self, magic: bytes, frame_type: int, stream: int = 0, payload: bytes = b"", status: int = 0) -> None:
        self.sock.sendall(encode_frame(magic, frame_type, stream, payload, status))

    def _extract(self) -> None:
        while len(self.buffer) >= HEADER.size:
            magic, frame_type, status, stream, length = HEADER.unpack_from(self.buffer)
            if magic not in (PTY_MAGIC, WEB_MAGIC):
                raise ChannelError("invalid channel frame magic")
            if length > MAX_PAYLOAD:
                raise ChannelError("oversized channel frame")
            if len(self.buffer) < HEADER.size + length:
                return
            payload = bytes(self.buffer[HEADER.size:HEADER.size + length])
            del self.buffer[:HEADER.size + length]
            self.frames.append((magic, frame_type, stream, status, payload))

    def read_frame(self, timeout: float = 10.0, wanted: set[tuple[bytes, int]] | None = None):
        deadline = time.monotonic() + timeout
        while True:
            for index, frame in enumerate(self.frames):
                magic, frame_type, _stream, _status, _payload = frame
                if wanted is None or (magic, frame_type) in wanted:
                    return self.frames.pop(index)
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("timed out waiting for channel frame")
            ready, _, _ = select.select([self.sock], [], [], remaining)
            if not ready:
                raise TimeoutError("timed out waiting for channel frame")
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ChannelError("channel socket closed")
            self.buffer.extend(chunk)
            self._extract()


class PtyChannel:
    def __init__(self, path: str | None = None, channel: FrameSocket | None = None):
        self.channel = channel or FrameSocket.connect(path or "")
        self.output = bytearray()
        self.exit_code: int | None = None

    def close(self) -> None:
        self.channel.close()

    def _handle(self, frame) -> tuple[bytes, int, bytes]:
        magic, frame_type, _stream, _status, payload = frame
        if magic != PTY_MAGIC:
            raise ChannelError("unexpected frame magic in PTY channel")
        if frame_type == PTY_OUTPUT:
            self.output.extend(payload)
        elif frame_type == PTY_EXIT:
            self.exit_code = struct.unpack(">I", payload)[0] if len(payload) == 4 else -1
        elif frame_type == PTY_ERROR:
            raise ChannelError(f"PTY error: {payload.decode('utf-8', 'replace')}")
        return magic, frame_type, payload

    def attach(self) -> tuple[int, int]:
        self.channel.send(PTY_MAGIC, PTY_ATTACH)
        while True:
            frame = self.channel.read_frame(
                10, {(PTY_MAGIC, PTY_READY), (PTY_MAGIC, PTY_OUTPUT), (PTY_MAGIC, PTY_ERROR)}
            )
            if frame[1] == PTY_OUTPUT:
                self.output.extend(frame[4])
                continue
            if frame[1] == PTY_ERROR:
                raise ChannelError(f"PTY error: {frame[4].decode('utf-8', 'replace')}")
            if len(frame[4]) != 4:
                raise ChannelError("malformed PTY ready frame")
            return struct.unpack(">HH", frame[4])

    def restart(self) -> tuple[int, int]:
        self.exit_code = None
        self.channel.send(PTY_MAGIC, PTY_RESTART)
        while True:
            frame = self.channel.read_frame(
                10, {(PTY_MAGIC, PTY_READY), (PTY_MAGIC, PTY_OUTPUT), (PTY_MAGIC, PTY_ERROR)}
            )
            if frame[1] == PTY_OUTPUT:
                self.output.extend(frame[4])
                continue
            if frame[1] == PTY_ERROR:
                raise ChannelError(f"PTY error: {frame[4].decode('utf-8', 'replace')}")
            if len(frame[4]) != 4:
                raise ChannelError("malformed PTY ready frame")
            return struct.unpack(">HH", frame[4])

    def detach(self) -> None:
        self.channel.send(PTY_MAGIC, PTY_DETACH)

    def resize(self, rows: int, cols: int) -> None:
        self.channel.send(PTY_MAGIC, PTY_RESIZE, payload=struct.pack(">HH", rows, cols))

    def send(self, data: bytes) -> None:
        for offset in range(0, len(data), MAX_PAYLOAD):
            self.channel.send(PTY_MAGIC, PTY_INPUT, payload=data[offset:offset + MAX_PAYLOAD])

    def line(self, text: str) -> None:
        self.send(text.encode() + b"\r")

    def read_available(self, timeout: float = 0.2) -> bytes:
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            try:
                frame = self.channel.read_frame(
                    max(0.01, end - time.monotonic()),
                    {(PTY_MAGIC, PTY_OUTPUT), (PTY_MAGIC, PTY_EXIT), (PTY_MAGIC, PTY_ERROR)},
                )
            except TimeoutError:
                break
            _magic, frame_type, payload = self._handle(frame)
            if frame_type == PTY_EXIT:
                break
        data = bytes(self.output)
        self.output.clear()
        return data

    def wait_for(self, needle: bytes, timeout: float = 10.0) -> bytes:
        collected = bytearray()
        deadline = time.monotonic() + timeout
        while True:
            collected.extend(self.read_available(0.1))
            if needle in collected:
                return bytes(collected)
            if self.exit_code is not None:
                raise ChannelError(f"PTY exited ({self.exit_code}) before {needle!r}: {bytes(collected[-800:])!r}")
            if time.monotonic() >= deadline:
                raise TimeoutError(f"PTY output missing {needle!r}: {bytes(collected[-1600:])!r}")

    def wait_exit(self, timeout: float = 10.0) -> int:
        deadline = time.monotonic() + timeout
        while self.exit_code is None:
            self.read_available(0.1)
            if self.exit_code is not None:
                return self.exit_code
            if time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for PTY exit")
        return self.exit_code


class WebChannel:
    def __init__(self, path: str | None = None, channel: FrameSocket | None = None):
        self.channel = channel or FrameSocket.connect(path or "")
        self.next_stream = 1
        self.streams: dict[int, bytearray] = {}
        self.closed: dict[int, int] = {}
        self.errors: dict[int, bytes] = {}

    def close(self) -> None:
        self.channel.close()

    def open_request(self, raw_request: bytes, port: int | None = None) -> int:
        if port is not None and (isinstance(port, bool) or not isinstance(port, int) or not 1 <= port <= 65535):
            raise ValueError("guest port must be an integer between 1 and 65535")
        stream = self.next_stream
        self.next_stream = (self.next_stream + 1) & 0xFFFF or 1
        self.streams[stream] = bytearray()
        open_payload = struct.pack(">H", port) if port is not None else b""
        self.channel.send(WEB_MAGIC, WEB_OPEN, stream=stream, payload=open_payload)
        for offset in range(0, len(raw_request), MAX_PAYLOAD):
            self.channel.send(WEB_MAGIC, WEB_REQUEST, stream=stream, payload=raw_request[offset:offset + MAX_PAYLOAD])
        self.channel.send(WEB_MAGIC, WEB_END, stream=stream)
        return stream

    def cancel(self, stream: int) -> None:
        self.channel.send(WEB_MAGIC, WEB_CANCEL, stream=stream)

    def _pump(self, timeout: float) -> None:
        magic, frame_type, stream, status, payload = self.channel.read_frame(
            timeout, {(WEB_MAGIC, WEB_RESPONSE), (WEB_MAGIC, WEB_CLOSE), (WEB_MAGIC, WEB_ERROR)}
        )
        if frame_type == WEB_RESPONSE:
            self.streams.setdefault(stream, bytearray()).extend(payload)
        elif frame_type == WEB_CLOSE:
            self.closed[stream] = status
        elif frame_type == WEB_ERROR:
            self.errors[stream] = payload
            self.closed[stream] = 1

    def read_stream(self, stream: int, timeout: float = 10.0) -> bytes:
        """Wait for new bytes on stream, or return b'' once the stream closes."""
        deadline = time.monotonic() + timeout
        while True:
            data = self.streams.get(stream)
            if data:
                chunk = bytes(data)
                data.clear()
                return chunk
            if stream in self.closed:
                if stream in self.errors:
                    raise ChannelError(f"web channel error: {self.errors[stream].decode('utf-8', 'replace')}")
                return b""
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("timed out waiting for web stream")
            self._pump(remaining)

    def collect_stream(self, stream: int, timeout: float = 15.0) -> bytes:
        data = bytearray()
        deadline = time.monotonic() + timeout
        while True:
            chunk = self.read_stream(stream, max(0.1, deadline - time.monotonic()))
            if not chunk:
                return bytes(data)
            data.extend(chunk)

    def request(self, method: str, path: str, body: bytes = b"", headers: dict[str, str] | None = None,
                timeout: float = 15.0, port: int | None = None) -> tuple[int, bytes]:
        stream = self.open_stream(method, path, body, headers, port)
        raw = self.collect_stream(stream, timeout)
        head, _, response_body = raw.partition(b"\r\n\r\n")
        status_line = head.split(b"\r\n", 1)[0].decode("ascii", "replace")
        parts = status_line.split()
        status_code = int(parts[1]) if len(parts) > 1 and parts[1].isdigit() else 0
        return status_code, response_body

    def open_stream(self, method: str, path: str, body: bytes = b"", headers: dict[str, str] | None = None,
                    port: int | None = None) -> int:
        lines = [f"{method} {path} HTTP/1.1"]
        if headers:
            lines.extend(f"{name}: {value}" for name, value in headers.items())
        if body:
            lines.append(f"Content-Length: {len(body)}")
        raw = ("\r\n".join(lines) + "\r\n\r\n").encode() + body
        return self.open_request(raw, port=port)

    def stream(self, method: str, path: str, body: bytes = b"", headers: dict[str, str] | None = None,
               port: int | None = None) -> "HttpStream":
        return HttpStream(self, self.open_stream(method, path, body, headers, port))


class HttpStream:
    def __init__(self, web: WebChannel, stream: int):
        self.web = web
        self.stream = stream
        self.header = bytearray()
        self.body = bytearray()
        self.headers_done = False
        self.closed = False
        self.sse_buffer = bytearray()
        self.headers: dict[str, str] = {}
        self.status_code = 0

    def _parse_headers(self) -> None:
        raw = bytes(self.header)
        head, _, _ = raw.partition(b"\r\n\r\n")
        lines = head.split(b"\r\n")
        if lines:
            parts = lines[0].decode("ascii", "replace").split()
            if len(parts) > 1 and parts[1].isdigit():
                self.status_code = int(parts[1])
        for line in lines[1:]:
            name, separator, value = line.partition(b":")
            if separator:
                self.headers[name.decode("ascii", "replace").strip().lower()] = value.decode("ascii", "replace").strip()

    def _read_more(self, timeout: float) -> bool:
        chunk = self.web.read_stream(self.stream, timeout)
        if not chunk:
            self.closed = True
            return False
        if not self.headers_done:
            self.header.extend(chunk)
            marker = self.header.find(b"\r\n\r\n")
            if marker < 0:
                return True
            self.body.extend(self.header[marker + 4:])
            self.headers_done = True
            self._parse_headers()
        else:
            self.body.extend(chunk)
        return True

    def status(self, timeout: float = 10.0) -> int:
        deadline = time.monotonic() + timeout
        while not self.headers_done and not self.closed:
            self._read_more(max(0.1, deadline - time.monotonic()))
        if not self.headers_done:
            raise ChannelError("web stream closed before HTTP headers")
        return self.status_code

    def read_all(self, timeout: float = 15.0) -> bytes:
        deadline = time.monotonic() + timeout
        data = bytearray()
        while True:
            if self.body:
                data.extend(self.body)
                self.body.clear()
            if self.closed:
                return bytes(data)
            self._read_more(max(0.1, deadline - time.monotonic()))

    def read_sse_event(self, timeout: float = 15.0):
        deadline = time.monotonic() + timeout
        while True:
            while b"\n\n" in self.sse_buffer:
                end = self.sse_buffer.index(b"\n\n") + 2
                frame = bytes(self.sse_buffer[:end])
                del self.sse_buffer[:end]
                for line in frame.splitlines():
                    if line.startswith(b"data: "):
                        payload = line[6:]
                        if payload == b"[DONE]":
                            return None
                        return json.loads(payload)
            if self.body:
                self.sse_buffer.extend(self.body)
                self.body.clear()
                continue
            if self.closed:
                return None
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("timed out waiting for SSE event")
            self._read_more(remaining)
