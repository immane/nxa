from __future__ import annotations

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import threading
import unittest
from typing import Any, Callable, Iterable

from nxa_sdk import HttpClient, HttpControlError, sse

INSTALLATION = "a" * 64
GRANT = "b" * 64
DISCOVERY = {
    "protocol": {"min": 1, "max": 1},
    "features": [
        "session.create",
        "run.submit",
        "run.cancel",
        "run.snapshot",
        "run.observe",
        "queue.add",
        "run.steer",
        "session.restore",
    ],
    "models": ["m"],
    "read_only": True,
    "limits": {"max_sessions": 1, "max_runs": 2, "accepted_runs": 0},
    "epoch": 1,
}


class SseResponse:
    def __init__(self, chunks: Iterable[bytes], status: int = 200):
        self.chunks = chunks
        self.status = status


class FakeServer:
    def __init__(self, handler: Callable[[str, str, dict[str, str], bytes], Any]):
        self.requests: list[dict[str, Any]] = []
        self.handler = handler
        app = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, _format: str, *args: object) -> None:
                return

            def do_GET(self) -> None:
                self._dispatch("GET")

            def do_POST(self) -> None:
                self._dispatch("POST")

            def _dispatch(self, method: str) -> None:
                length = int(self.headers.get("Content-Length", "0") or "0")
                body = self.rfile.read(length) if length else b""
                headers = {key.lower(): value for key, value in self.headers.items()}
                app.requests.append(
                    {"method": method, "path": self.path, "headers": headers, "body": body}
                )
                result = app.handler(method, self.path, headers, body)
                if isinstance(result, SseResponse):
                    self.send_response(result.status)
                    self.send_header("Content-Type", "text/event-stream")
                    self.send_header("Connection", "close")
                    self.end_headers()
                    for chunk in result.chunks:
                        self.wfile.write(chunk)
                        self.wfile.flush()
                    self.close_connection = True
                    return
                if isinstance(result, tuple) and len(result) == 2:
                    status, payload = result
                else:
                    status, payload = 200, result
                raw = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(raw)
                self.close_connection = True

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.base_url = f"http://127.0.0.1:{self.httpd.server_address[1]}/"

    def __enter__(self) -> FakeServer:
        self.thread.start()
        return self

    def __exit__(self, *_args: object) -> None:
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=5)


def projected(cursor: int, kind: str = "usage.updated", terminal: bool = False) -> dict[str, Any]:
    details: dict[str, dict[str, Any]] = {
        "run.started": {"request": "request-one"},
        "usage.updated": {
            "input": 1,
            "output": 1,
            "cache_read": None,
            "cache_write": None,
            "finality": "final",
        },
        "context.reduced": {
            "method": "truncate",
            "removed_items": 0,
            "retained_items": 1,
            "item_limit": 1,
            "retained_bytes": 1,
            "byte_limit": 1,
        },
        "approval.required": {"pending": True},
        "run.finished": {
            "outcome": "completed",
            "persistence": "ephemeral",
            "error": None,
        },
    }
    return {
        "epoch": 1,
        "session": "session-one",
        "run": "run-1",
        "cursor": cursor,
        "source_sequence": cursor,
        "kind": kind,
        "terminal": terminal,
        "detail": dict(details[kind]),
    }


class HttpClientTests(unittest.TestCase):
    def test_constructor_validation_and_discovery_gate(self) -> None:
        for base_url, grant, installation in [
            ("https://127.0.0.1:8471/", GRANT, INSTALLATION),
            ("http://example.com:8471/", GRANT, INSTALLATION),
            ("http://127.0.0.1:8471/", "A" * 64, INSTALLATION),
            ("http://127.0.0.1:8471/", GRANT, "a" * 63),
        ]:
            with self.assertRaises(HttpControlError) as caught:
                HttpClient(base_url, grant, installation)
            self.assertEqual(caught.exception.code, "invalid")
        client = HttpClient("http://127.0.0.1:8471", GRANT, INSTALLATION)
        with self.assertRaises(HttpControlError) as caught:
            client.create_session({"provider": "mock", "model": "m"}, "create-1")
        self.assertEqual(caught.exception.code, "unsupported")

    def test_headers_operations_and_capability_gating(self) -> None:
        seen: list[dict[str, Any]] = []

        def handler(method: str, path: str, headers: dict[str, str], body: bytes) -> Any:
            seen.append({"method": method, "path": path, "headers": headers, "body": body})
            if method == "GET" and path == "/extensions/v1/capabilities":
                return DISCOVERY
            if method == "POST" and path == "/extensions/v1/sessions":
                self.assertEqual(json.loads(body), {"provider": "mock", "model": "m"})
                return 201, {"session": "session-one"}
            if method == "POST" and path == "/extensions/v1/sessions/session-one/runs":
                payload = json.loads(body)
                if payload.get("delivery") == "queue":
                    self.assertEqual(
                        payload,
                        {
                            "input": "queued",
                            "delivery": "queue",
                            "submission_id": "queue-1",
                        },
                    )
                    return 202, {"reply": "queued", "id": "queue-1"}
                if payload.get("delivery") == "steer":
                    self.assertEqual(
                        payload,
                        {
                            "input": "adjust",
                            "delivery": "steer",
                            "submission_id": "steer-1",
                            "run": "run-1",
                        },
                    )
                    return 202, {"reply": "steering", "id": "steer-1"}
                self.assertEqual(payload, {"input": "hello", "profile": "extension"})
                return 201, {"reply": "accepted", "run": "run-1"}
            if method == "GET" and path == "/extensions/v1/sessions/session-one/snapshot?run=run-1":
                return {
                    "run": "run-1",
                    "lifecycle": "finalized",
                    "outcome": "completed",
                    "last_sequence": 4,
                    "content_truncated": False,
                    "pending_approvals": [],
                    "known_outcomes": [],
                }
            if method == "POST" and path == "/extensions/v1/sessions/session-one/runs/run-1/cancel":
                self.assertEqual(json.loads(body), {})
                return {"reply": "accepted", "run": "run-1"}
            if method == "POST" and path == "/extensions/v1/sessions/saved-one/restore":
                self.assertEqual(json.loads(body), {"provider": "mock", "model": "m"})
                return {"session": "saved-one", "restored": True}
            return 404, {"error": "unknown"}

        with FakeServer(handler) as server:
            client = HttpClient(server.base_url, GRANT, INSTALLATION)
            self.assertEqual(client.discover(), DISCOVERY)
            self.assertEqual(
                client.create_session({"provider": "mock", "model": "m"}, "create-1"),
                {"session": "session-one"},
            )
            self.assertEqual(
                client.submit(
                    "session-one", {"input": "hello", "profile": "extension"}, "submit-1"
                ),
                {"reply": "accepted", "run": "run-1"},
            )
            snapshot = client.snapshot("session-one", "run-1")
            self.assertEqual(snapshot["session"], "session-one")
            self.assertEqual(snapshot["outcome"], "completed")
            client.cancel("session-one", "run-1", "cancel-1")
            self.assertEqual(
                client.queue(
                    "session-one", {"input": "queued"}, "queue-1", "queue-op-1"
                ),
                {"reply": "queued", "id": "queue-1"},
            )
            self.assertEqual(
                client.steer(
                    "session-one", "run-1", {"input": "adjust"}, "steer-1", "steer-op-1"
                ),
                {"reply": "steering", "id": "steer-1"},
            )
            self.assertEqual(
                client.restore("saved-one", {"provider": "mock", "model": "m"}, "restore-1"),
                {"session": "saved-one", "restored": True},
            )
        self.assertEqual(
            [(request["method"], request["path"]) for request in server.requests],
            [
                ("GET", "/extensions/v1/capabilities"),
                ("POST", "/extensions/v1/sessions"),
                ("POST", "/extensions/v1/sessions/session-one/runs"),
                ("GET", "/extensions/v1/sessions/session-one/snapshot?run=run-1"),
                ("POST", "/extensions/v1/sessions/session-one/runs/run-1/cancel"),
                ("POST", "/extensions/v1/sessions/session-one/runs"),
                ("POST", "/extensions/v1/sessions/session-one/runs"),
                ("POST", "/extensions/v1/sessions/saved-one/restore"),
            ],
        )
        for request in server.requests:
            self.assertEqual(request["headers"].get("x-nxa-grant"), GRANT)
            self.assertEqual(request["headers"].get("x-nxa-installation"), INSTALLATION)
            self.assertNotIn("authorization", request["headers"])
        operations = [
            request["headers"].get("x-nxa-operation")
            for request in server.requests
            if request["method"] == "POST"
        ]
        self.assertEqual(
            operations,
            [
                "create-1",
                "submit-1",
                "cancel-1",
                "queue-op-1",
                "steer-op-1",
                "restore-1",
            ],
        )

    def test_status_mapping_never_leaks_response_body(self) -> None:
        def handler(_method: str, _path: str, _headers: dict[str, str], _body: bytes) -> Any:
            return 403, {"error": "secret-body"}

        with FakeServer(handler) as server:
            client = HttpClient(
                server.base_url,
                GRANT,
                INSTALLATION,
                capabilities=DISCOVERY,
            )
            with self.assertRaises(HttpControlError) as caught:
                client.create_session({"provider": "mock", "model": "m"}, "create-1")
            self.assertEqual(caught.exception.code, "forbidden")
            self.assertEqual(caught.exception.status, 403)
            self.assertNotIn("secret-body", str(caught.exception))
            self.assertNotIn("secret-body", repr(caught.exception.args))
            with self.assertRaises(HttpControlError) as caught:
                client.submit("session-one", {"input": "hi", "mode": "auto"}, "submit-1")
            self.assertEqual(caught.exception.code, "invalid")
        self.assertEqual(len(server.requests), 1)

        def redirect(_method: str, _path: str, _headers: dict[str, str], _body: bytes) -> Any:
            return 302, {"location": "/elsewhere"}

        with FakeServer(redirect) as server:
            client = HttpClient(
                server.base_url,
                GRANT,
                INSTALLATION,
                capabilities=DISCOVERY,
            )
            with self.assertRaises(HttpControlError) as caught:
                client.snapshot("session-one", "run-1")
            self.assertEqual(caught.exception.code, "protocol")
            self.assertEqual(caught.exception.status, 302)

    def test_sse_parser_handles_split_coalesced_and_rejects_bad_input(self) -> None:
        self.assertEqual(list(sse([b'data: {"a":1}\n\n'])), [{"a": 1}])
        self.assertEqual(
            list(sse([b'data: {"a":', b'1}\r\n\r\ndata: {"b":2}\n\n'])),
            [{"a": 1}, {"b": 2}],
        )
        with self.assertRaises(HttpControlError) as caught:
            list(sse([b"data: nope\n\n"]))
        self.assertEqual(caught.exception.code, "protocol")
        with self.assertRaises(HttpControlError) as caught:
            list(sse([b"data: " + b"x" * 200 + b"\n\n"], 100))
        self.assertEqual(caught.exception.code, "limit")
        with self.assertRaises(HttpControlError) as caught:
            list(sse([b'data: {"a":1}']))
        self.assertEqual(caught.exception.code, "protocol")
        with self.assertRaises(HttpControlError) as caught:
            list(sse([b"data: \xff\n\n"]))
        self.assertEqual(caught.exception.code, "protocol")

    def test_sse_byte_limit_does_not_depend_on_chunk_boundaries(self) -> None:
        for block in (b'data: {"a":1}', b'data: {"a":\r\ndata: 1}'):
            expected = [{"a": 1}]
            for ending in (b"\n\n", b"\n\r\n", b"\r\n\n", b"\r\n\r\n"):
                frame = block + ending
                for split in range(1, len(frame)):
                    self.assertEqual(
                        list(sse([frame[:split], frame[split:]], len(block))),
                        expected,
                    )
                    with self.assertRaises(HttpControlError) as caught:
                        list(sse([frame[:split], frame[split:]], len(block) - 1))
                    self.assertEqual(caught.exception.code, "limit")
        oversized = b'data: {"a":10}\n\n'
        for split in range(1, len(oversized)):
            with self.assertRaises(HttpControlError) as caught:
                list(sse([oversized[:split], oversized[split:]], len(oversized) - 3))
            self.assertEqual(caught.exception.code, "limit")

    def test_observe_delivers_small_events_before_the_stream_closes(self) -> None:
        started = projected(0, "run.started")
        finished = projected(1, "run.finished", terminal=True)
        notified = threading.Event()
        stalled: list[bool] = []

        def handler(method: str, path: str, _headers: dict[str, str], _body: bytes) -> Any:
            if method == "GET" and path == "/extensions/v1/sessions/session-one/runs/run-1/events":
                def chunks() -> Iterable[bytes]:
                    yield ("data: " + json.dumps(started) + "\n\n").encode()
                    if not notified.wait(timeout=2):
                        stalled.append(True)
                    yield ("data: " + json.dumps(finished) + "\n\n").encode()

                return SseResponse(chunks())
            return 404, {"error": "unknown"}

        with FakeServer(handler) as server:
            client = HttpClient(
                server.base_url,
                GRANT,
                INSTALLATION,
                capabilities=DISCOVERY,
            )
            seen: list[str] = []

            def observe(event: dict[str, Any]) -> None:
                seen.append(event["kind"])
                if event["kind"] == "run.started":
                    notified.set()

            terminal = client.observe("session-one", "run-1", observe)
        self.assertEqual(stalled, [])
        self.assertEqual(seen, ["run.started", "run.finished"])
        self.assertTrue(terminal["terminal"])

    def test_observe_callback_mutation_cannot_change_lifecycle_or_result(self) -> None:
        started = projected(0, "run.started")
        finished = projected(1, "run.finished", terminal=True)

        def handler(method: str, path: str, _headers: dict[str, str], _body: bytes) -> Any:
            if method == "GET" and path == "/extensions/v1/sessions/session-one/runs/run-1/events":
                return SseResponse(
                    [("data: " + json.dumps(event) + "\n\n").encode() for event in [started, finished]]
                )
            return 404, {"error": "unknown"}

        with FakeServer(handler) as server:
            client = HttpClient(server.base_url, GRANT, INSTALLATION, capabilities=DISCOVERY)
            received: list[dict[str, Any]] = []

            def tamper(event: dict[str, Any]) -> None:
                received.append(event)
                event["kind"] = "run.finished"
                event["terminal"] = True
                event["detail"]["outcome"] = "unknown"

            terminal = client.observe("session-one", "run-1", tamper)

        self.assertEqual(len(received), 2, "callback tampering stopped observation early")
        self.assertIsNot(terminal, received[-1])
        self.assertEqual(terminal["kind"], "run.finished")
        self.assertEqual(terminal["terminal"], True)
        self.assertEqual(terminal["detail"]["outcome"], "completed")

    def test_response_targets_epochs_sequences_and_terminal_details_fail_closed(self) -> None:
        started = projected(0, "run.started")
        finished = projected(1, "run.finished", terminal=True)
        current_events: list[dict[str, Any]] = []
        current_snapshot: dict[str, Any] = {
            "run": "run-1",
            "lifecycle": "finalized",
            "outcome": "completed",
            "last_sequence": 1,
            "content_truncated": False,
            "pending_approvals": [],
            "known_outcomes": [],
        }

        def handler(method: str, path: str, _headers: dict[str, str], _body: bytes) -> Any:
            if method == "GET" and path == "/extensions/v1/sessions/session-one/runs/run-1/events":
                return SseResponse(
                    [("data: " + json.dumps(event) + "\n\n").encode() for event in current_events]
                )
            if method == "GET" and path == "/extensions/v1/sessions/session-one/snapshot?run=run-1":
                return current_snapshot
            return 404, {"error": "unknown"}

        with FakeServer(handler) as server:
            client = HttpClient(
                server.base_url,
                GRANT,
                INSTALLATION,
                capabilities=DISCOVERY,
            )
            for events in [
                [{**started, "epoch": 2}, {**finished, "epoch": 2}],
                [{**started, "source_sequence": 1}, finished],
                [finished],
                [projected(0, "usage.updated"), finished],
                [started, projected(1, "run.started"), projected(2, "run.finished", terminal=True)],
                [started, {**finished, "source_sequence": 0}],
                [{**started, "detail": {}}, finished],
                [
                    started,
                    {
                        **finished,
                        "detail": {
                            "outcome": "unknown",
                            "persistence": "ephemeral",
                            "error": None,
                        },
                    },
                ],
            ]:
                current_events = events
                with self.assertRaises(HttpControlError) as caught:
                    client.observe("session-one", "run-1")
                self.assertEqual(caught.exception.code, "protocol")
            for snapshot in [
                {**current_snapshot, "run": "run-2"},
                {**current_snapshot, "session": "session-two"},
            ]:
                current_snapshot = snapshot
                with self.assertRaises(HttpControlError) as caught:
                    client.snapshot("session-one", "run-1")
                self.assertEqual(caught.exception.code, "protocol")

            current_events = [started, {**finished, "epoch": 1, "source_sequence": 4}]
            seen: list[int] = []
            terminal = client.observe("session-one", "run-1", lambda event: seen.append(event["cursor"]))
            self.assertTrue(terminal["terminal"])
            self.assertEqual(seen, [0, 1])
            current_snapshot = {**current_snapshot, "session": "session-one", "run": "run-1"}
            self.assertEqual(client.snapshot("session-one", "run-1")["run"], "run-1")

    def test_observe_validates_cursors_frames_and_requires_terminal(self) -> None:
        events = [
            projected(0, "run.started"),
            projected(1, "usage.updated"),
            projected(2, "run.finished", terminal=True),
        ]
        chunks = [
            ("data: " + json.dumps(event) + "\n\n").encode()
            for event in events
        ]

        def handler(method: str, path: str, _headers: dict[str, str], _body: bytes) -> Any:
            if method == "GET" and path == "/extensions/v1/sessions/session-one/runs/run-1/events":
                return SseResponse([chunks[0][:20], chunks[0][20:], chunks[1] + chunks[2]])
            return 404, {"error": "unknown"}

        with FakeServer(handler) as server:
            client = HttpClient(
                server.base_url,
                GRANT,
                INSTALLATION,
                capabilities=DISCOVERY,
            )
            seen: list[dict[str, Any]] = []
            terminal = client.observe("session-one", "run-1", seen.append)
            self.assertEqual(terminal["kind"], "run.finished")
            self.assertEqual([event["cursor"] for event in seen], [0, 1, 2])

        def broken(_method: str, _path: str, _headers: dict[str, str], _body: bytes) -> Any:
            return SseResponse(
                [("data: " + json.dumps(projected(0, "run.started")) + "\n\n").encode()]
            )

        with FakeServer(broken) as server:
            client = HttpClient(
                server.base_url,
                GRANT,
                INSTALLATION,
                capabilities=DISCOVERY,
            )
            with self.assertRaises(HttpControlError) as caught:
                client.observe("session-one", "run-1")
            self.assertEqual(caught.exception.code, "protocol")

        without_observe = {**DISCOVERY, "features": ["session.create"]}
        with FakeServer(lambda *_: self.fail("request must not be sent")) as server:
            client = HttpClient(
                server.base_url,
                GRANT,
                INSTALLATION,
                capabilities=without_observe,
            )
            with self.assertRaises(HttpControlError) as caught:
                client.observe("session-one", "run-1")
            self.assertEqual(caught.exception.code, "unsupported")


if __name__ == "__main__":
    unittest.main()
