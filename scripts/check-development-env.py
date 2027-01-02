#!/usr/bin/env python3
"""Verify Development sandbox tools do not inherit the server environment.

Runs a disposable loopback provider that invokes host_exec /usr/bin/env under
explicit Development mode and asserts the operator bearer variable and a benign
server marker are absent from the sandboxed command's environment.
"""

import http.client
import http.server
import json
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time


def require(condition, detail):
    if not condition:
        raise AssertionError(detail)


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def model_turn(message, finish):
    return {
        "choices": [{"index": 0, "message": message, "finish_reason": finish}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1},
    }


def tool_text(payload):
    messages = payload.get("messages", [])
    last_user = max(
        (index for index, message in enumerate(messages) if message.get("role") == "user"),
        default=-1,
    )
    return "\n".join(
        str(message.get("content", ""))
        for message in messages[last_user + 1:]
        if message.get("role") == "tool"
    )


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        state = self.server.state
        try:
            require(self.path == "/v1/chat/completions", self.path)
            length = int(self.headers.get("Content-Length", "0"))
            payload = json.loads(self.rfile.read(length))
            results = tool_text(payload)
            if not results:
                answer = model_turn(
                    {
                        "role": "assistant",
                        "tool_calls": [{
                            "id": "call-env",
                            "type": "function",
                            "function": {"name": "host_exec",
                                         "arguments": json.dumps({"argv": ["/usr/bin/env"]})},
                        }],
                    },
                    "tool_calls",
                )
            else:
                require("PATH=" in results,
                        "Development sandbox command did not return real env output")
                require("TEST_OPERATOR" not in results,
                        "Development sandbox inherited the operator bearer variable")
                require("NXA_DEVELOPMENT_MARKER" not in results,
                        "Development sandbox inherited a server environment marker")
                state["checked"] = True
                answer = model_turn({"role": "assistant", "content": "done"}, "stop")
            data = json.dumps(answer).encode()
        except Exception as error:
            state["errors"].append(f"{type(error).__name__}: {error}")
            self.send_error(500, "loopback fixture failure")
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        try:
            self.wfile.write(data)
        except OSError:
            pass


def request(port, token, method, path, body=None, expected=200):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
    try:
        headers = {"Authorization": "Bearer " + token, "Content-Type": "application/json"}
        connection.request(method, path, None if body is None else json.dumps(body), headers)
        response = connection.getresponse()
        data = json.loads(response.read())
        require(response.status == expected, (response.status, data))
        return data
    finally:
        connection.close()


def stream_events(port, token, path, expected=200):
    with socket.create_connection(("127.0.0.1", port), timeout=30) as sock:
        sock.sendall((
            f"GET {path} HTTP/1.1\r\n"
            f"Host: 127.0.0.1:{port}\r\n"
            f"Authorization: Bearer {token}\r\n"
            "Connection: close\r\n\r\n"
        ).encode())
        reader = sock.makefile("rb")
        status = int(reader.readline().split()[1])
        while reader.readline() not in (b"\r\n", b"\n", b""):
            pass
        require(status == expected, status)
        events = []
        for line in reader:
            if line.startswith(b"data:"):
                event = json.loads(line[5:])
                events.append(event)
                if event.get("terminal") is True:
                    break
        require(events and events[-1].get("terminal") is True, events)
        return events


def run(binary):
    with tempfile.TemporaryDirectory(prefix="nxa-development-env-") as directory:
        root = Path(directory).resolve(strict=True)
        os.chmod(root, 0o700)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        home = root / "home"
        home.mkdir(mode=0o700)
        state = {"errors": [], "checked": False}
        provider = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        provider.state = state
        worker = threading.Thread(target=provider.serve_forever, daemon=True)
        worker.start()
        server = None
        stderr = root / "server.stderr"
        try:
            config = root / "config.json"
            config.write_text(json.dumps({
                "revision": 2,
                "providers": [{
                    "id": "fixture",
                    "display_name": "Loopback Fixture",
                    "adapter": "direct",
                    "protocol": "chat_completions",
                    "endpoint": f"http://127.0.0.1:{provider.server_port}/v1",
                    "credential": {"env": "TEST_PROVIDER_KEY"},
                    "default_model": "fixture-model",
                }],
                "models": [{"id": "fixture-model", "provider": "fixture", "name": "fixture-model"}],
                "favourites": [],
                "recent": [],
            }))
            token = secrets.token_hex(32)
            port = free_port()
            env = {
                "HOME": str(home),
                "XDG_CONFIG_HOME": str(home / "config"),
                "XDG_STATE_HOME": str(home / "state"),
                "XDG_DATA_HOME": str(home / "data"),
                "XDG_CACHE_HOME": str(home / "cache"),
                "NXA_CONFIG": str(config),
                "TEST_OPERATOR": token,
                "TEST_PROVIDER_KEY": "fixture",
                "NXA_DEVELOPMENT_MARKER": "must-not-leak",
                "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
            }
            log = stderr.open("wb")
            server = subprocess.Popen(
                [
                    str(binary),
                    "server",
                    "--port", str(port),
                    "--auth-token-env", "TEST_OPERATOR",
                    "--tools", "real",
                    "--permission-mode", "development",
                    "--tools-root", str(workspace),
                    "--network", "disabled",
                    "--session-store", str(root / "sessions"),
                ],
                cwd=workspace,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=log,
            )
            log.close()
            deadline = time.monotonic() + 15
            while True:
                try:
                    request(port, token, "GET", "/health")
                    break
                except (ConnectionRefusedError, OSError, http.client.HTTPException):
                    require(server.poll() is None and time.monotonic() < deadline,
                            stderr.read_text(errors="replace")[-2000:])
                    time.sleep(0.05)
            session = request(port, token, "POST", "/sessions",
                              {"provider": "fixture", "model": "fixture-model", "project": "default"},
                              expected=201)
            require(session.get("execution") == {"backend": "local", "permission_mode": "development"},
                    session)
            sid = session["session"]
            run_id = request(port, token, "POST", f"/sessions/{sid}/runs",
                             {"input": "development-env-check"}, expected=201)["run"]
            events = stream_events(port, token, f"/sessions/{sid}/runs/{run_id}/events")
            require(events[-1].get("kind") == "run-finished"
                    and events[-1].get("detail", {}).get("outcome") == "completed",
                    events[-1])
            finished = [event for event in events if event.get("kind") == "tool-finished"]
            require(len(finished) == 1 and finished[0].get("detail", {})
                    .get("outcome", {}).get("status") == "Succeeded", finished)
            require(not state["errors"] and state["checked"], state)
        finally:
            if server is not None:
                server.terminate()
                try:
                    server.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()
            provider.shutdown()
            provider.server_close()
            worker.join(timeout=5)
    print("Development sandbox environment isolation: PASS")


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        raise SystemExit("usage: python3 -B scripts/check-development-env.py /path/to/nxa")
    run(Path(sys.argv[1]).resolve(strict=True))
