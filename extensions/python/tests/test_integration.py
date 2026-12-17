from __future__ import annotations

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import tempfile
import threading
import unittest
from unittest.mock import patch

from nxa_sdk import Launch, with_session

REPO = Path(__file__).resolve().parents[3]
DEFAULT_BINARY = REPO / "target" / "debug" / "nxa"


class ProviderFixture:
    def __init__(self) -> None:
        self.requests: list[str] = []
        fixture = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, _format: str, *args: object) -> None:
                return

            def do_POST(self) -> None:
                self.assert_path()
                length = int(self.headers.get("Content-Length", "0") or "0")
                body = self.rfile.read(length).decode("utf-8")
                fixture.requests.append(body)
                event = {
                    "choices": [
                        {
                            "index": 0,
                            "delta": {"content": '["unit"]'},
                            "finish_reason": "stop",
                        }
                    ]
                }
                output = (
                    f"data: {json.dumps(event, separators=(',', ':'))}\n\n"
                    "data: [DONE]\n\n"
                ).encode()
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Content-Length", str(len(output)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(output)
                self.close_connection = True

            def assert_path(self) -> None:
                if self.path != "/v1/chat/completions":
                    self.send_error(404)

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.port = self.httpd.server_address[1]

    def __enter__(self) -> ProviderFixture:
        self.thread.start()
        return self

    def __exit__(self, *_args: object) -> None:
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=5)


class PythonIntegrationTests(unittest.TestCase):
    @unittest.skipIf(os.name == "nt", "POSIX shebang/process integration fixture")
    def test_real_binary_read_only_session_over_stdio(self) -> None:
        binary = Path(os.environ.get("NXA_TEST_BINARY", str(DEFAULT_BINARY))).resolve()
        if not binary.is_file():
            self.skipTest(f"integrated binary not built: {binary}")
        with ProviderFixture() as provider, tempfile.TemporaryDirectory() as temp:
            temp_path = Path(temp)
            config = temp_path / "config.json"
            config.write_text(
                json.dumps(
                    {
                        "revision": 2,
                        "providers": [
                            {
                                "id": "mock",
                                "display_name": "Mock",
                                "adapter": "direct",
                                "protocol": "chat_completions",
                                "endpoint": f"http://127.0.0.1:{provider.port}/v1",
                                "credential": {"env": "NXA_FIXTURE_KEY"},
                                "default_model": "test-model",
                            }
                        ],
                        "models": [
                            {
                                "id": "local",
                                "provider": "mock",
                                "name": "test-model",
                            }
                        ],
                        "favourites": [],
                        "recent": [],
                    }
                )
            )
            workspace = temp_path / "workspace"
            workspace.mkdir()
            launch = Launch(
                binary=str(binary),
                config=str(config),
                model="local",
                root=os.path.realpath(workspace),
            )
            observations = []
            with patch.dict(
                os.environ,
                {"NXA_FIXTURE_KEY": "synthetic-fixture-key", "HOME": str(temp_path)},
                clear=False,
            ):
                result = with_session(
                    launch,
                    lambda session: session.run(
                        "request-one",
                        "Return a JSON array.",
                        observations.append,
                        timeout=20,
                    ),
                    timeout=20,
                )
            self.assertEqual(result.outcome, "completed")
            self.assertEqual(result.text, '["unit"]')
            self.assertIsNone(result.tokens)
            self.assertEqual(observations[0].type, "run-started")
            self.assertEqual(observations[-1].type, "run-finished")
            self.assertEqual(len(provider.requests), 1)
            self.assertNotIn("synthetic-fixture-key", json.dumps(result.__dict__))


if __name__ == "__main__":
    unittest.main()
