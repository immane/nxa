from __future__ import annotations

import io
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

from nxa_sdk import (
    stdio as stdio_sdk,
    ControlError,
    Launch,
    Observation,
    RunResult,
    collect,
    confirm,
    frames,
    ready,
    with_session,
)

TESTS = Path(__file__).resolve().parent
FAKE_CHILD = TESTS / "fake_stdio_child.py"


class Chunks:
    def __init__(self, chunks: list[bytes]):
        self.chunks = list(chunks)

    def read1(self, _size: int) -> bytes:
        return self.chunks.pop(0) if self.chunks else b""


class StdioProtocolTests(unittest.TestCase):
    def test_frames_handles_split_utf8_and_bounds(self) -> None:
        line = b'{"v":1,"text":"hello \xe4\xb8\x96\xe7\x95\x8c"}\n'
        chunks = [line[:18], line[18:22], line[22:]]
        self.assertEqual(
            list(frames(Chunks(chunks))),
            [{"v": 1, "text": "hello 世界"}],
        )
        with self.assertRaises(ControlError) as caught:
            list(frames(io.BytesIO(b'{"v":1}')))
        self.assertEqual(caught.exception.code, "protocol")
        with self.assertRaises(ControlError) as caught:
            list(frames(io.BytesIO(b'{"v":2}\n')))
        self.assertEqual(caught.exception.code, "protocol")
        with self.assertRaises(ControlError) as caught:
            list(frames(io.BytesIO(b"x" * 1_048_576 + b"\n")))
        self.assertEqual(caught.exception.code, "limit")
        with self.assertRaises(ControlError) as caught:
            list(frames(io.BytesIO(b'{"v":1,"x":1,"x":2}\n')))
        self.assertEqual(caught.exception.code, "protocol")

    def test_frame_stream_bounds_pending_bytes_and_stops_when_blocked(self) -> None:
        line = (
            json.dumps(
                {"v": 1, "kind": "event", "payload": {"text": "x" * 200_000}},
                separators=(",", ":"),
            )
            + "\n"
        ).encode()

        class Endless:
            def read1(self, _size: int) -> bytes:
                return line

        stopped = threading.Event()
        stream = stdio_sdk._FrameStream(Endless(), stopped.is_set)
        try:
            deadline = time.monotonic() + 2.0
            frame_size = len(line) - 1
            while time.monotonic() < deadline:
                with stream._condition:
                    if stream._bytes > stdio_sdk.MAX_PENDING_BYTES - frame_size:
                        break
                time.sleep(0.005)
            with stream._condition:
                self.assertGreater(stream._bytes, 0)
                self.assertLessEqual(stream._bytes, stdio_sdk.MAX_PENDING_BYTES)
                self.assertLess(
                    len(stream._items),
                    stdio_sdk.MAX_PENDING_FRAMES,
                    "byte bound must stop the reader before the frame count bound",
                )
            frame = stream.next_frame(timeout=1.0)
            self.assertEqual(frame["payload"]["text"], "x" * 200_000)
            stopped.set()
            stream.close()
            self.assertFalse(stream._thread.is_alive())
        finally:
            stopped.set()
            stream.close()

    def test_ready_and_confirm_fail_closed(self) -> None:
        frame = {
            "v": 1,
            "kind": "ready",
            "protocol": 1,
            "workspace": {"root": "/work", "execution": "local"},
            "capabilities": ["sessions", "submit", "cancel", "snapshot"],
            "limits": {"max_frame_bytes": 1_048_576},
        }
        with self.assertRaises(ControlError) as caught:
            ready(frame, "/work")
        self.assertEqual(caught.exception.code, "unsupported")
        frame["capabilities"].append("submit-read-only")
        ready(frame, "/work")
        with self.assertRaises(ControlError) as caught:
            ready(frame, "/other")
        self.assertEqual(caught.exception.code, "protocol")
        result = RunResult("r1", "completed", "answer", 5, 6)
        snapshot = {
            "v": 1,
            "kind": "reply",
            "id": "snapshot",
            "reply": "accepted",
            "result": {
                "session": "s1",
                "run": "r1",
                "lifecycle": "finalized",
                "outcome": "completed",
                "last_sequence": 6,
                "content_truncated": False,
                "pending_approvals": [],
                "known_outcomes": [],
            },
        }
        confirm(snapshot, "s1", result)
        snapshot["result"]["content_truncated"] = True  # type: ignore[index]
        with self.assertRaises(ControlError) as caught:
            confirm(snapshot, "s1", result)
        self.assertEqual(caught.exception.code, "protocol")

    def test_collect_bounds_and_rejects_unknown_events(self) -> None:
        frames_in: list[dict] = [
            {
                "v": 1,
                "kind": "event",
                "session": "s1",
                "run": "r1",
                "seq": 0,
                "payload": {"type": "run-started", "request": "q1"},
            }
        ]

        def broken() -> dict:
            if frames_in:
                return frames_in.pop(0)
            return {
                "v": 1,
                "kind": "event",
                "session": "s1",
                "run": "r1",
                "seq": 1,
                "payload": {"type": "approval-required"},
            }

        seen: list[Observation] = []
        with self.assertRaises(ControlError) as caught:
            collect(broken, "s1", "m", "q1", seen.append)
        self.assertEqual(caught.exception.code, "unsupported")
        self.assertEqual(seen, [])

    @unittest.skipIf(os.name == "nt", "executable fake child wrapper uses a POSIX shebang")
    def test_with_session_runs_and_cleans_up(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            temp_path = Path(temp)
            wrapper = temp_path / "fake-nxa"
            wrapper.write_text(
                f"#!{sys.executable}\n"
                "import runpy\n"
                f"runpy.run_path({str(FAKE_CHILD)!r}, run_name='__main__')\n"
            )
            wrapper.chmod(0o755)
            state = temp_path / "state.txt"
            launch = Launch(
                binary=str(wrapper),
                config=str(temp_path / "config.json"),
                model="events-first",
                root=str(temp_path / "workspace"),
            )
            observations: list[Observation] = []
            with patch.dict(os.environ, {"FAKE_CHILD_STATE": str(state)}, clear=False):
                def use(session):
                    return session.run(
                        "request-1",
                        "hello",
                        observations.append,
                        timeout=5,
                    )

                result = with_session(launch, use, timeout=5)
            self.assertEqual(result.run, "r1")
            self.assertEqual(result.outcome, "completed")
            self.assertEqual(result.text, "hello 世界")
            self.assertEqual(result.tokens, 5)
            self.assertEqual(result.seq, 6)
            self.assertEqual(
                [event.type for event in observations],
                [
                    "run-started",
                    "context-reduced",
                    "usage",
                    "run-finished",
                ],
            )
            self.assertEqual(state.read_text(), "closed")

    @unittest.skipIf(os.name == "nt", "executable fake child wrapper uses a POSIX shebang")
    def test_with_session_fails_closed_and_reaps_child(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            temp_path = Path(temp)
            wrapper = temp_path / "fake-nxa"
            wrapper.write_text(
                f"#!{sys.executable}\n"
                "import runpy\n"
                f"runpy.run_path({str(FAKE_CHILD)!r}, run_name='__main__')\n"
            )
            wrapper.chmod(0o755)
            state = temp_path / "state.txt"

            def launch(model: str) -> Launch:
                return Launch(
                    binary=str(wrapper),
                    config=str(temp_path / "config.json"),
                    model=model,
                    root=str(temp_path / "workspace"),
                )

            with patch.dict(
                os.environ,
                {"FAKE_CHILD_STATE": str(state), "FAKE_CHILD_MODE": "old"},
                clear=False,
            ):
                with self.assertRaises(ControlError) as caught:
                    with_session(launch("m"), lambda _session: None, timeout=5)
                self.assertEqual(caught.exception.code, "unsupported")
            self.assertEqual(state.read_text(), "closed")

            with patch.dict(os.environ, {"FAKE_CHILD_STATE": str(state)}, clear=False):
                with self.assertRaises(ControlError) as caught:
                    with_session(
                        launch("helpers"),
                        lambda _session: None,
                        timeout=5,
                    )
                self.assertEqual(caught.exception.code, "protocol")
            self.assertEqual(state.read_text(), "closed")

            with patch.dict(os.environ, {"FAKE_CHILD_STATE": str(state)}, clear=False):
                with self.assertRaises(ControlError) as caught:
                    with_session(
                        launch("bad-snapshot"),
                        lambda session: session.run("request-2", "hello", timeout=5),
                        timeout=5,
                    )
                self.assertEqual(caught.exception.code, "protocol")
            self.assertEqual(state.read_text(), "closed")

            with patch.dict(os.environ, {"FAKE_CHILD_STATE": str(state)}, clear=False):
                with self.assertRaises(ControlError) as caught:
                    with_session(
                        launch("reject"),
                        lambda session: session.run("request-3", "hello", timeout=5),
                        timeout=5,
                    )
                self.assertEqual(caught.exception.code, "rejected")
            self.assertEqual(state.read_text(), "closed")


if __name__ == "__main__":
    unittest.main()
