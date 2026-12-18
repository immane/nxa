"""Offline/private-child stdio v1 adapter for the Python SDK."""
from __future__ import annotations

from collections import deque
from dataclasses import dataclass
import json
import os
import subprocess
import threading
import time
from typing import Any, BinaryIO, Callable, Iterator, TypeVar

from .protocol import (
    MAX_FRAME_BYTES,
    MAX_INPUT_BYTES,
    ControlError,
    Frame,
    Observation,
    RunResult,
    accepted,
    check,
    collect,
    confirm,
    identifier,
    object_value,
    ready,
)
from .validate import parse_json_strict

T = TypeVar("T")


@dataclass(frozen=True)
class Launch:
    binary: str
    config: str
    model: str
    root: str


def _read_chunk(stream: BinaryIO) -> bytes:
    read1 = getattr(stream, "read1", None)
    if callable(read1):
        return read1(4096)
    return stream.read(4096)


def frames(stream: BinaryIO) -> Iterator[Frame]:
    """Yield bounded v1 JSON-line frames from a binary stream."""
    buffer = bytearray()
    while True:
        chunk = _read_chunk(stream)
        if not chunk:
            break
        start = 0
        while start < len(chunk):
            lf = chunk.find(b"\n", start)
            end = len(chunk) if lf < 0 else lf
            if len(buffer) + (end - start) >= MAX_FRAME_BYTES:
                raise ControlError("limit")
            buffer.extend(chunk[start:end])
            if lf < 0:
                break
            raw = bytes(buffer)
            buffer.clear()
            try:
                frame = object_value(parse_json_strict(raw.decode("utf-8", errors="strict")))
            except (UnicodeDecodeError, ValueError):
                raise ControlError("protocol") from None
            version = frame.get("v")
            if type(version) is not int or version != 1:
                raise ControlError("protocol")
            yield frame
            start = lf + 1
    if buffer:
        raise ControlError("protocol")


_EOF = object()
MAX_PENDING_FRAMES = 64
MAX_PENDING_BYTES = 4 * 1024 * 1024


@dataclass(frozen=True)
class _Failure:
    error: ControlError


def _frame_size(frame: Frame) -> int:
    return len(json.dumps(frame, separators=(",", ":"), ensure_ascii=False).encode("utf-8"))


class _FrameStream:
    """Read frames on a daemon thread so waits can observe stop events/timeouts."""

    def __init__(self, stream: BinaryIO, stopped: Callable[[], bool]):
        self._condition = threading.Condition()
        self._items: deque[tuple[Any, int]] = deque()
        self._bytes = 0
        self._stopped = stopped
        self._thread = threading.Thread(target=self._run, args=(stream,), daemon=True)
        self._thread.start()

    def _put(self, item: Any, size: int = 0) -> bool:
        with self._condition:
            while (
                len(self._items) >= MAX_PENDING_FRAMES
                or self._bytes + size > MAX_PENDING_BYTES
            ):
                if self._stopped():
                    return False
                self._condition.wait(timeout=0.05)
            if self._stopped():
                return False
            self._items.append((item, size))
            self._bytes += size
            self._condition.notify_all()
            return True

    def _run(self, stream: BinaryIO) -> None:
        try:
            for frame in frames(stream):
                if self._stopped():
                    return
                if not self._put(frame, _frame_size(frame)):
                    return
            self._put(_EOF)
        except ControlError as error:
            self._put(_Failure(error))
        except BaseException:
            self._put(_Failure(ControlError("interrupted")))

    def next_frame(self, timeout: float | None = None) -> Frame:
        deadline = None if timeout is None else time.monotonic() + max(timeout, 0.0)
        with self._condition:
            while not self._items:
                if self._stopped():
                    raise ControlError("interrupted")
                if deadline is None:
                    wait = 0.05
                else:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise ControlError("interrupted")
                    wait = min(0.05, remaining)
                self._condition.wait(timeout=wait)
            if self._stopped():
                raise ControlError("interrupted")
            item, size = self._items.popleft()
            self._bytes -= size
            self._condition.notify_all()
        if item is _EOF:
            raise ControlError("interrupted")
        if isinstance(item, _Failure):
            raise item.error
        return item

    def close(self) -> None:
        with self._condition:
            self._condition.notify_all()
        self._thread.join(timeout=1.0)


class Session:
    """One owned, read-only stdio session."""

    def __init__(
        self,
        session_id: str,
        model: str,
        send: Callable[[Frame], None],
        next_frame: Callable[[float | None], Frame],
        stop: Callable[[], None],
        active_run: list[str | None],
    ):
        self.id = session_id
        self._model = model
        self._send = send
        self._next_frame = next_frame
        self._stop = stop
        self._active_run = active_run
        self._busy = False

    def run(
        self,
        request: str,
        input_text: str,
        observe: Callable[[Observation], None] | None = None,
        *,
        timeout: float | None = None,
    ) -> RunResult:
        check(
            not self._busy
            and identifier(request) is not None
            and isinstance(input_text, str)
            and len(input_text) > 0
            and len(input_text.encode("utf-8")) <= MAX_INPUT_BYTES
        )
        self._busy = True
        deadline = None if timeout is None else time.monotonic() + timeout

        def receive() -> Frame:
            if deadline is None:
                return self._next_frame(None)
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise ControlError("interrupted")
            return self._next_frame(remaining)

        def wrapped_observe(event: Observation) -> None:
            if event.type == "run-started":
                self._active_run[0] = event.run
            elif event.type == "run-finished":
                self._active_run[0] = None
            if observe is not None:
                observe(event)

        try:
            self._send(
                {
                    "kind": "request",
                    "id": request,
                    "op": "submit",
                    "request": request,
                    "session": self.id,
                    "profile": "plan",
                    "read_only": True,
                    "input": input_text,
                }
            )
            result = collect(receive, self.id, self._model, request, wrapped_observe)
            self._send(
                {
                    "kind": "request",
                    "id": "snapshot",
                    "op": "snapshot",
                    "request": "snapshot",
                    "run": result.run,
                }
            )
            confirm(receive(), self.id, result)
            return result
        except BaseException:
            self._stop()
            raise
        finally:
            self._busy = False


def _encode_line(payload: Frame) -> bytes:
    line = json.dumps({"v": 1, **payload}, separators=(",", ":"), ensure_ascii=False)
    data = (line + "\n").encode("utf-8")
    if len(data) > MAX_FRAME_BYTES:
        raise ControlError("limit")
    return data


def _write_bytes(child: subprocess.Popen[bytes], data: bytes) -> None:
    if child.stdin is None:
        raise ControlError("interrupted")
    try:
        view = memoryview(data)
        while view:
            written = child.stdin.write(view)
            if written is None or written <= 0:
                raise OSError("short write")
            view = view[written:]
    except (BrokenPipeError, OSError, ValueError):
        raise ControlError("interrupted") from None


def with_session(
    launch: Launch,
    use: Callable[[Session], T],
    *,
    timeout: float | None = None,
    stop_event: threading.Event | None = None,
) -> T:
    """Activate one private stdio child and borrow one read-only session.

    The caller owns authorization and any activation deadline. `timeout` bounds
    individual blocking receives; `stop_event` can request interruption.
    """
    check(
        isinstance(launch.binary, str)
        and isinstance(launch.config, str)
        and isinstance(launch.root, str)
        and isinstance(launch.model, str)
        and all(os.path.isabs(path) for path in (launch.binary, launch.config, launch.root))
        and len(launch.model) > 0
    )
    internal_stop = threading.Event()

    def stopped() -> bool:
        return internal_stop.is_set() or (stop_event is not None and stop_event.is_set())

    if stopped():
        raise ControlError("interrupted")
    try:
        child = subprocess.Popen(
            [
                launch.binary,
                "headless",
                "--stdio",
                "--config",
                launch.config,
                "--tools-root",
                launch.root,
                "--strict-tools",
                "--network",
                "disabled",
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            bufsize=0,
        )
    except OSError:
        raise ControlError("interrupted") from None

    assert child.stdout is not None
    stream = _FrameStream(child.stdout, stopped)
    closing = False
    active_run: list[str | None] = [None]

    def stop() -> None:
        nonlocal closing
        if closing:
            return
        closing = True
        internal_stop.set()
        if active_run[0] is not None:
            try:
                _write_bytes(
                    child,
                    _encode_line(
                        {
                            "kind": "request",
                            "id": "stop",
                            "op": "cancel",
                            "request": "stop",
                            "run": active_run[0],
                        }
                    ),
                )
            except ControlError:
                pass
        if child.stdin is not None:
            try:
                child.stdin.close()
            except OSError:
                pass
        try:
            child.wait(timeout=5.0)
        except subprocess.TimeoutExpired:
            child.kill()
            try:
                child.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                pass
        if child.stdout is not None:
            try:
                child.stdout.close()
            except OSError:
                pass
        stream.close()

    def send(fields: Frame) -> None:
        if closing or stopped():
            raise ControlError("interrupted")
        try:
            _write_bytes(child, _encode_line(fields))
        except ControlError:
            stop()
            raise

    def next_frame(wait: float | None) -> Frame:
        if closing or stopped():
            raise ControlError("interrupted")
        try:
            frame = stream.next_frame(wait if wait is not None else timeout)
        except ControlError:
            if closing or stopped():
                raise ControlError("interrupted") from None
            raise
        if closing or stopped():
            raise ControlError("interrupted")
        return frame

    try:
        send(
            {
                "kind": "hello",
                "protocol": {"min": 1, "max": 1},
                "client": "nxa-sdk-python/1",
            }
        )
        ready(next_frame(None), launch.root)
        send({"kind": "request", "id": "create", "op": "session.create", "model": launch.model})
        created = accepted(next_frame(None), "create", launch.model)
        check(created.get("helpers") is False)
        session_id = identifier(created.get("session"))
        session = Session(session_id, launch.model, send, next_frame, stop, active_run)
        return use(session)
    finally:
        stop()
