#!/usr/bin/env python3
"""Linux Unrestricted VM acceptance using disposable fixtures.

Verifies, without sandbox helpers, that explicit Unrestricted mode: reads and
writes outside the project, runs native commands with inherited non-secret
environment, reaches loopback networking without approval, keeps the operator
bearer out of native child environments, and terminates a running tool process
group on cancellation. Uses only the Python standard library and a loopback
provider fixture.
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


def tool_turn(calls, step):
    return model_turn(
        {
            "role": "assistant",
            "tool_calls": [
                {
                    "id": f"call-{step}-{index}",
                    "type": "function",
                    "function": {"name": name, "arguments": json.dumps(args)},
                }
                for index, (name, args) in enumerate(calls)
            ],
        },
        "tool_calls",
    )


def last_user(payload):
    messages = payload.get("messages", [])
    for message in reversed(messages):
        if message.get("role") == "user":
            content = message.get("content", "")
            return content if isinstance(content, str) else json.dumps(content)
    return ""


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
            state["requests"].append(json.dumps(payload, sort_keys=True))
            prompt = last_user(payload)
            results = tool_text(payload)
            marker = state["cancel_marker"]
            if prompt == "cancel-check":
                if not results:
                    answer = tool_turn(
                        [("host_exec", {"argv": ["/usr/bin/python3", "-c",
                            f"import time; time.sleep(60)  # {marker}"]})],
                        90,
                    )
                else:
                    answer = model_turn({"role": "assistant", "content": "cancel observed"}, "stop")
            elif prompt == "unrestricted-vm-check":
                net_code = (
                    "import socket; s=socket.create_connection(('127.0.0.1',%d),3); "
                    "s.sendall(b'ping'); print(s.recv(64).decode())" % state["net_port"]
                )
                phase = state.setdefault("vm_phase", 0)
                state["vm_phase"] = phase + 1
                if phase == 0:
                    answer = tool_turn(
                        [
                            ("host_write", {"path": state["outside"], "content": "outside-written"}),
                            ("host_exec", {"argv": ["/usr/bin/env"]}),
                            ("host_exec", {"argv": ["/usr/bin/python3", "-c", net_code]}),
                        ],
                        91,
                    )
                elif phase == 1:
                    answer = tool_turn(
                        [("host_read", {"path": state["outside"]})],
                        92,
                    )
                else:
                    require("outside-written" in results,
                            "outside read did not return the written file")
                    require("NXA_UNRESTRICTED_INHERITED=inherited-marker" in results,
                            "native command did not inherit the benign environment")
                    require("TEST_OPERATOR" not in results,
                            "native child inherited the operator bearer variable name")
                    require("NET_OK" in results, "native command did not reach loopback networking")
                    answer = model_turn({"role": "assistant", "content": "unrestricted check done"}, "stop")
            else:
                raise AssertionError(f"unexpected prompt {prompt!r}")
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


def provider_fixture(state):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.state = state
    state["endpoint"] = f"http://127.0.0.1:{server.server_port}/v1"
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    return server, worker


def network_fixture(state):
    listener = socket.socket()
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", 0))
    listener.listen(1)
    state["net_port"] = listener.getsockname()[1]
    state["net_hits"] = 0

    def serve():
        try:
            connection, _ = listener.accept()
            with connection:
                data = connection.recv(16)
                if data == b"ping":
                    state["net_hits"] += 1
                    connection.sendall(b"NET_OK")
        except OSError:
            pass

    worker = threading.Thread(target=serve, daemon=True)
    worker.start()
    return listener, worker


def stream_events(port, token, path, expected=200, on_event=None):
    with socket.create_connection(("127.0.0.1", port), timeout=30) as sock:
        request = (
            f"GET {path} HTTP/1.1\r\n"
            f"Host: 127.0.0.1:{port}\r\n"
            f"Authorization: Bearer {token}\r\n"
            "Connection: close\r\n\r\n"
        )
        sock.sendall(request.encode())
        reader = sock.makefile("rb")
        status_line = reader.readline()
        status = int(status_line.split()[1])
        headers = []
        while True:
            line = reader.readline()
            if line in (b"\r\n", b"\n", b""):
                break
            headers.append(line)
        require(status == expected, (status, status_line, headers))
        events = []
        raw = []
        for line in reader:
            raw.append(line[:200])
            if line.startswith(b"data:"):
                event = json.loads(line[5:])
                events.append(event)
                if on_event is not None:
                    on_event(event)
                if event.get("terminal") is True:
                    break
        require(events, ("empty SSE stream", raw[:20]))
        require(events[-1].get("terminal") is True, events)
        return events


def request(port, token, method, path, body=None, *, stream=False, expected=200):
    if stream:
        return stream_events(port, token, path, expected)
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


def wait_ready(port, token, server, stem):
    deadline = time.monotonic() + 15
    while True:
        try:
            request(port, token, "GET", "/health", expected=200)
            return
        except (ConnectionRefusedError, OSError, http.client.HTTPException):
            require(server.poll() is None and time.monotonic() < deadline,
                    Path(stem).read_text(errors="replace")[-2000:])
            time.sleep(0.05)


def marker_processes(marker):
    found = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            cmdline = (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode("utf-8", "replace")
        except OSError:
            continue
        if marker in cmdline:
            found.append((entry.name, cmdline))
    return found


def run(binary):
    with tempfile.TemporaryDirectory(prefix="nxa-linux-unrestricted-") as directory:
        root = Path(directory).resolve(strict=True)
        os.chmod(root, 0o700)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        outside_dir = root / "outside"
        outside_dir.mkdir(mode=0o700)
        outside = outside_dir / "outside.txt"
        home = root / "home"
        home.mkdir(mode=0o700)
        config = root / "config.json"
        state = {
            "requests": [],
            "errors": [],
            "outside": str(outside),
            "cancel_marker": f"NXA_UNRESTRICTED_CANCEL_{os.getpid()}_{secrets.token_hex(6)}",
        }
        provider, provider_worker = provider_fixture(state)
        listener, network_worker = network_fixture(state)
        server = None
        stderr = root / "server.stderr"
        try:
            config.write_text(json.dumps({
                "revision": 2,
                "providers": [{
                    "id": "fixture",
                    "display_name": "Loopback Fixture",
                    "adapter": "direct",
                    "protocol": "chat_completions",
                    "endpoint": state["endpoint"],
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
                "NXA_UNRESTRICTED_INHERITED": "inherited-marker",
                "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            }
            log = stderr.open("wb")
            server = subprocess.Popen(
                [
                    str(binary),
                    "server",
                    "--port", str(port),
                    "--auth-token-env", "TEST_OPERATOR",
                    "--tools", "real",
                    "--permission-mode", "unrestricted",
                    "--tools-root", str(workspace),
                    "--network", "enabled",
                    "--session-store", str(root / "sessions"),
                ],
                cwd=workspace,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=log,
            )
            log.close()
            wait_ready(port, token, server, str(stderr))
            session = request(port, token, "POST", "/sessions",
                              {"provider": "fixture", "model": "fixture-model", "project": "default"},
                              expected=201)
            require(session.get("execution") == {"backend": "local", "permission_mode": "unrestricted"},
                    session)
            sid = session["session"]
            run_id = request(port, token, "POST", f"/sessions/{sid}/runs",
                             {"input": "unrestricted-vm-check"}, expected=201)["run"]
            try:
                events = request(port, token, "GET", f"/sessions/{sid}/runs/{run_id}/events",
                                 stream=True)
            except Exception:
                print("provider errors:", state["errors"], file=sys.stderr)
                print(stderr.read_text(errors="replace")[-3000:], file=sys.stderr)
                raise
            require(events, ("no events", state["errors"], stderr.read_text(errors="replace")[-3000:]))
            require(not any(event.get("kind") == "approval-required" for event in events),
                    "Unrestricted native tools requested approval")
            require(events[-1].get("kind") == "run-finished"
                    and events[-1].get("detail", {}).get("outcome") == "completed", events[-1])
            finished = [event for event in events if event.get("kind") == "tool-finished"]
            require(len(finished) == 4 and all(
                event.get("detail", {}).get("outcome", {}).get("status") == "Succeeded"
                for event in finished), finished)
            require(outside.is_file() and outside.read_text() == "outside-written",
                    "outside write/read did not reach the disposable fixture")
            require(state["net_hits"] == 1, state["net_hits"])
            require(not state["errors"], state["errors"])
            require(not any("TEST_OPERATOR" in item for item in state["requests"]),
                    "operator bearer variable reached the provider request")

            # Cancellation must stop a native process group and leave no marker.
            cancel_run = request(port, token, "POST", f"/sessions/{sid}/runs",
                                 {"input": "cancel-check"}, expected=201)["run"]
            cancelled = False

            def cancel_on_start(event):
                nonlocal cancelled
                if event.get("kind") == "tool-started" and not cancelled:
                    reply = request(port, token, "POST",
                                    f"/sessions/{sid}/runs/{cancel_run}/cancel", {})
                    require(reply.get("run") == cancel_run, reply)
                    cancelled = True

            cancel_events = stream_events(
                port, token, f"/sessions/{sid}/runs/{cancel_run}/events",
                on_event=cancel_on_start,
            )
            require(cancelled, cancel_events)
            require(cancel_events[-1].get("kind") == "run-finished", cancel_events[-1])
            require(cancel_events[-1].get("detail", {}).get("outcome") == "cancelled",
                    cancel_events[-1])
            deadline = time.monotonic() + 5
            while marker_processes(state["cancel_marker"]):
                require(time.monotonic() < deadline, marker_processes(state["cancel_marker"]))
                time.sleep(0.05)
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
            provider_worker.join(timeout=5)
            listener.close()
            network_worker.join(timeout=2)
    print("Linux Unrestricted VM acceptance: PASS")


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        raise SystemExit("usage: python3 -B scripts/check-linux-unrestricted.py /path/to/nxa")
    run(Path(sys.argv[1]).resolve(strict=True))
