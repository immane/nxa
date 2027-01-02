#!/usr/bin/env python3
"""Host-side driver for the independent reference peer.

Uses only the Python standard library. Installs the standalone role executable
from ``reference_host.py`` and deterministic fixtures from ``fixtures/``,
starts the dedicated Unix server with a disposable project, and verifies the
representative runtime and operator scenarios. No package manager, production
registry, private NXA crate, or live service is used.
"""

import hashlib
import http.client
import http.server
import json
import os
from pathlib import Path
import re
import secrets
import select
import subprocess
import sys
import tempfile
import threading
import time
import traceback

ROOT = Path(__file__).resolve().parent
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import launcher  # noqa: E402
PEER_SOURCE = ROOT / "reference_host.py"
FIXTURE_DIR = ROOT / "fixtures"
ID_PATTERN = re.compile(r"^[A-Za-z0-9_-]{1,64}$")
INSTALLATION_PATTERN = re.compile(r"^[0-9a-f]{64}$")
DIGEST_PATTERN = re.compile(r"^[0-9a-f]{64}$")


class HostError(Exception):
    pass


def fail(message):
    raise HostError(message)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            fail("duplicate JSON key in fixture")
        result[key] = value
    return result


def load_json(path):
    try:
        return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)
    except OSError:
        fail("fixture unavailable")
    except (TypeError, ValueError):
        fail("invalid fixture JSON")


def keys(value, required, allowed, label):
    if not isinstance(value, dict):
        fail(label + " must be an object")
    missing = set(required) - set(value)
    extra = set(value) - set(allowed)
    if missing or extra:
        fail(label + " has an invalid shape")


def load_fixture(name):
    fixture = load_json(FIXTURE_DIR / (name + ".json"))
    keys(fixture, ["v", "name", "provider", "model", "bindings"], ["v", "name", "provider", "model", "bindings", "forbid_env"], "fixture")
    if fixture["v"] != 1 or not isinstance(fixture["name"], str):
        fail("unsupported fixture")
    for name in ("provider", "model"):
        value = fixture[name]
        if not isinstance(value, str) or not ID_PATTERN.fullmatch(value):
            fail("fixture " + name + " is invalid")
    forbid_env = fixture.get("forbid_env", [])
    if not isinstance(forbid_env, list) or any(not isinstance(item, str) for item in forbid_env):
        fail("fixture forbid_env is invalid")
    bindings = fixture["bindings"]
    if not isinstance(bindings, list) or not (1 <= len(bindings) <= 5):
        fail("fixture bindings are invalid")
    for binding in bindings:
        keys(
            binding,
            ["role", "principal", "installation", "epoch", "capabilities"],
            [
                "role",
                "principal",
                "installation",
                "epoch",
                "capabilities",
                "optional",
                "ports",
                "behavior",
                "expect_execution",
                "forbid_body",
            ],
            "fixture binding",
        )
        if not isinstance(binding["role"], str) or not ID_PATTERN.fullmatch(binding["principal"]):
            fail("fixture binding identity is invalid")
        if not isinstance(binding["installation"], str) or not INSTALLATION_PATTERN.fullmatch(binding["installation"]):
            fail("fixture installation is invalid")
        if not isinstance(binding["epoch"], int) or isinstance(binding["epoch"], bool) or not (1 <= binding["epoch"] <= 9_007_199_254_740_991):
            fail("fixture epoch is invalid")
        capabilities = binding["capabilities"]
        if not isinstance(capabilities, list) or not capabilities or any(not isinstance(item, str) for item in capabilities):
            fail("fixture capabilities are invalid")
    return fixture


def verify_binary(binary, digest):
    if digest is None:
        return
    if not DIGEST_PATTERN.fullmatch(digest):
        fail("expected digest must be 64 lowercase hex digits")
    try:
        actual = hashlib.sha256(binary.read_bytes()).hexdigest()
    except OSError:
        fail("candidate binary unavailable")
    if actual != digest:
        fail("candidate binary digest mismatch")


def install_binding(root, fixture, binding, index, source_text=None):
    directory = root / "peers" / ("%02d-%s" % (index, binding["principal"]))
    directory.mkdir(mode=0o700, parents=True, exist_ok=False)
    directory.chmod(0o700)
    if any(character.isspace() for character in sys.executable):
        fail("reference interpreter path cannot be represented in a shebang")
    source = PEER_SOURCE.read_text(encoding="utf-8") if source_text is None else source_text
    _, separator, remainder = source.partition("\n")
    if not separator or not source.startswith("#!"):
        fail("reference peer source is invalid")
    peer = directory / "peer"
    peer.write_text("#!%s -I\n%s" % (sys.executable, remainder), encoding="utf-8")
    peer.chmod(0o700)
    traces = root / "traces"
    traces.mkdir(mode=0o700, parents=True, exist_ok=True)
    traces.chmod(0o700)
    trace = traces / ("%02d-%s.jsonl" % (index, binding["principal"]))
    trace.write_text("", encoding="utf-8")
    trace.chmod(0o600)
    expected = {
        "principal": binding["principal"],
        "installation": binding["installation"],
        "epoch": binding["epoch"],
        "project": "default",
        "model": fixture["model"],
    }
    if "expect_execution" in binding:
        expected["execution"] = binding["expect_execution"]
    config = {
        "v": 1,
        "role": binding["role"],
        "capabilities": binding["capabilities"],
        "optional": binding.get("optional", []),
        "expected": expected,
        "behavior": binding.get("behavior", {}),
        "trace": str(trace),
        "forbid_env": fixture.get("forbid_env", []),
    }
    if "forbid_body" in binding:
        config["forbid_body"] = binding["forbid_body"]
    config_path = directory / "reference-host.json"
    config_path.write_text(json.dumps(config, ensure_ascii=False, sort_keys=True), encoding="utf-8")
    config_path.chmod(0o600)
    launch = {
        "principal": binding["principal"],
        "installation": binding["installation"],
        "epoch": binding["epoch"],
        "executable": str(peer),
        "capabilities": list(binding["capabilities"]),
    }
    if "ports" in binding:
        launch["ports"] = binding["ports"]
    return launch, trace


class TraceLog:
    def __init__(self, path):
        self.path = path

    def events(self):
        try:
            text = self.path.read_text(encoding="utf-8")
        except OSError:
            fail("reference host trace unavailable")
        result = []
        for line in text.splitlines():
            if not line:
                continue
            try:
                item = json.loads(line, object_pairs_hook=unique_object)
            except (HostError, TypeError, ValueError):
                fail("reference host trace is malformed")
            if not isinstance(item, dict):
                fail("reference host trace is malformed")
            if item.get("event") == "error":
                fail("reference host error: %s" % item.get("message", "unknown"))
            result.append(item)
        return result

    def wait(self, predicate, timeout=20.0, label="reference host trace"):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            events = self.events()
            if predicate(events):
                return events
            time.sleep(0.01)
        fail(label + " did not complete in time")


def check_trace_isolation(events, fixture):
    startup = [event for event in events if event.get("event") == "startup"]
    if not startup:
        fail("reference host did not record startup isolation")
    event = startup[0]
    if event.get("cwd") != "/":
        fail("reference host working directory was not /")
    environment = set(event.get("environment", []))
    for name in fixture.get("forbid_env", []):
        if name in environment:
            fail("reference host inherited a forbidden environment variable")
    if not any(event.get("event") == "ready" for event in events):
        fail("reference host did not record a ready negotiation")
    role = startup[0].get("role")
    if role != "controller" and not any(event.get("event") == "listening" for event in events):
        fail("reference host did not record callback readiness")


class Server:
    def __init__(
        self,
        binary,
        root,
        fixture,
        server_args,
        digest=None,
        env_extra=None,
        refuse_without_auth=False,
        bundle_root=None,
    ):
        self.binary = binary
        self.root = root
        self.fixture = fixture
        self.token = secrets.token_hex(32)
        self.traces = {}
        bundled = launcher.discover(bundle_root) if bundle_root is not None else None
        if bundle_root is not None:
            peer_mode = bundled is not None
            if peer_mode and fixture is None:
                fail("a fixture is required when a bundled host is installed")
            if not peer_mode and fixture is not None:
                fail("the explicit bundle has no installed reference host")
        else:
            peer_mode = fixture is not None
            bundled = None
        self.bundle = bundled
        self.peer_mode = peer_mode
        if peer_mode:
            source_text = bundled.text if bundled is not None else None
            bindings = []
            for index, binding in enumerate(fixture["bindings"], 1):
                launch, trace = install_binding(root, fixture, binding, index, source_text)
                bindings.append(launch)
                self.traces[binding["principal"]] = TraceLog(trace)
            self.spec = {
                "provider": fixture["provider"],
                "model": fixture["model"],
                "bindings": bindings,
            }
        else:
            self.spec = None
        env = {
            "HOME": str(root),
            "TEST_OPERATOR": self.token,
            "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
        }
        if env_extra:
            env.update(env_extra)
        self.env = env
        if peer_mode:
            base = [
                str(binary),
                "server",
                "--peer-runtime",
                json.dumps(self.spec, separators=(",", ":")),
                "--port",
                "0",
                *server_args,
            ]
        else:
            base = [str(binary), "server", "--port", "0", *server_args]
        if refuse_without_auth:
            verify_binary(binary, digest)
            refusal = subprocess.run(base, cwd=root, env=env, capture_output=True, timeout=15)
            if refusal.returncode == 0:
                fail("dedicated peer startup accepted a missing authentication option")
        self.args = [*base, "--auth-token-env", "TEST_OPERATOR"]
        verify_binary(binary, digest)
        self.process = subprocess.Popen(
            self.args,
            cwd=root,
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            bufsize=0,
        )
        self.stderr_seen = b""
        self.port = self._wait_for_port()
        self._log_lock = threading.Lock()
        self._log_data = bytearray(self.stderr_seen)
        self._log_stream = self.process.stderr
        self._log_thread = threading.Thread(target=self._drain_stderr, daemon=True)
        self._log_thread.start()

    def _drain_stderr(self):
        stream = self._log_stream
        if stream is None:
            return
        try:
            while True:
                chunk = stream.read(4096)
                if not chunk:
                    break
                with self._log_lock:
                    self._log_data.extend(chunk)
                    if len(self._log_data) > 262144:
                        del self._log_data[:-262144]
        except (OSError, ValueError):
            pass

    def logs(self):
        thread = getattr(self, "_log_thread", None)
        if thread is not None:
            thread.join(timeout=0.01)
        with self._log_lock:
            return bytes(self._log_data).decode("utf-8", "replace")

    def decision_lines(self, reason):
        pattern = re.compile(
            r"\bevent=peer\.decision\b[^\n]*\boutcome=denied\b[^\n]*\breason="
            + re.escape(reason)
            + r"(?=\s|$)"
        )
        return [line for line in self.logs().splitlines() if pattern.search(line)]

    def wait_decision(self, reason, minimum=1, timeout=5.0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            lines = self.decision_lines(reason)
            if len(lines) >= minimum:
                return lines
            time.sleep(0.01)
        fail("dedicated server did not record denial reason " + reason)

    def _wait_for_port(self):
        deadline = time.monotonic() + 20.0
        data = bytearray()
        match = None
        while time.monotonic() < deadline:
            ready, _, _ = select.select([self.process.stderr], [], [], max(0.0, deadline - time.monotonic()))
            if not ready:
                break
            chunk = os.read(self.process.stderr.fileno(), 4096)
            if not chunk:
                break
            data.extend(chunk)
            self.stderr_seen = bytes(data)
            found = re.search(rb"127\.0\.0\.1:(\d+)(?=[ )\r\n])", data)
            if found:
                match = found
                break
        if match is None:
            self.close()
            fail("dedicated server did not report its loopback port")
        return int(match.group(1))

    def request(self, method, path, body=None, expected=200, auth=True):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=15)
        headers = {"Authorization": "Bearer " + self.token} if auth else {}
        data = None if body is None else json.dumps(body)
        if data is not None:
            headers["Content-Type"] = "application/json"
        conn.request(method, path, data, headers)
        response = conn.getresponse()
        raw = response.read()
        status = response.status
        conn.close()
        try:
            parsed = json.loads(raw) if raw else {}
        except ValueError:
            parsed = None
        if status != expected:
            fail("operator request %s %s returned %d" % (method, path, status))
        return parsed

    def post(self, path, body, expected=200, auth=True):
        return self.request("POST", path, body, expected, auth)

    def raw_status(self, method, path, auth=True):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=15)
        headers = {"Authorization": "Bearer " + self.token} if auth else {}
        conn.request(method, path, headers=headers)
        response = conn.getresponse()
        response.read()
        status = response.status
        conn.close()
        return status

    def open_events(self, session, run):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=15)
        conn.request(
            "GET",
            "/sessions/%s/runs/%s/events" % (session, run),
            headers={"Authorization": "Bearer " + self.token},
        )
        response = conn.getresponse()
        if response.status != 200:
            response.read()
            conn.close()
            fail("event stream request failed")
        return conn, response

    def close(self):
        process = getattr(self, "process", None)
        if process is None:
            return
        try:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
            thread = getattr(self, "_log_thread", None)
            if thread is not None:
                thread.join(timeout=2.0)
            try:
                if process.stderr is not None:
                    process.stderr.close()
            except OSError:
                pass
            if process.returncode not in (0, -15):
                sys.stderr.write("reference host: dedicated server exited abnormally\n")
        finally:
            self.process = None


def parse_sse(raw, label="run", expected_run=None):
    try:
        text = raw.decode("utf-8")
    except UnicodeError:
        fail(label + " SSE is not UTF-8")
    events = []
    frame_id = None
    data = None
    expected = 0
    for line in text.splitlines():
        if line == "":
            if frame_id is None and data is None:
                continue
            if frame_id is None or data is None:
                fail(label + " SSE frame is incomplete")
            try:
                event = json.loads(data, object_pairs_hook=unique_object)
            except (HostError, TypeError, ValueError):
                fail(label + " SSE data is malformed")
            if not isinstance(event, dict) or set(event) != {"seq", "run", "kind", "terminal", "detail"}:
                fail(label + " SSE event shape is invalid")
            if (
                not isinstance(event["seq"], int)
                or isinstance(event["seq"], bool)
                or event["seq"] != frame_id
                or frame_id != expected
                or not isinstance(event["run"], str)
                or not event["run"]
                or (expected_run is not None and event["run"] != expected_run)
                or not isinstance(event["kind"], str)
                or not event["kind"]
                or not isinstance(event["terminal"], bool)
                or not isinstance(event["detail"], dict)
            ):
                fail(label + " SSE event values are invalid")
            events.append(event)
            expected += 1
            frame_id = None
            data = None
            continue
        if line.startswith(":"):
            continue
        if line.startswith("id: "):
            if frame_id is not None or data is not None:
                fail(label + " SSE frame ordering is invalid")
            value = line[4:]
            if not value.isdigit():
                fail(label + " SSE id is invalid")
            frame_id = int(value)
        elif line.startswith("data: "):
            if data is not None or frame_id is None:
                fail(label + " SSE frame ordering is invalid")
            data = line[6:]
        else:
            fail(label + " SSE line is invalid")
    if frame_id is not None or data is not None:
        fail(label + " SSE frame is incomplete")
    if not events:
        fail(label + " SSE contained no events")
    terminals = [event for event in events if event["terminal"]]
    if len(terminals) != 1 or terminals[0] is not events[-1]:
        fail(label + " SSE terminal event is invalid")
    if events[-1]["kind"] != "run-finished":
        fail(label + " SSE terminal kind is invalid")
    return events


def completed_sse(raw, label="run", expected_run=None):
    events = parse_sse(raw, label, expected_run)
    if any(event["kind"] == "approval-required" for event in events):
        fail(label + " emitted an approval prompt")
    terminal = events[-1]["detail"]
    if "error" not in terminal or terminal.get("outcome") != "completed" or terminal["error"] is not None:
        fail(label + " did not complete")
    return events


class MockProvider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        request = json.loads(self.rfile.read(length))
        if request.get("model") != "mock-model":
            self.send_error(400)
            return
        self.server.requests.append(request)
        data = json.dumps(
            {
                "choices": [{"message": {"role": "assistant", "content": "private answer"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 2, "completion_tokens": 2},
            }
        ).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class ScriptedProvider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        try:
            request = json.loads(self.rfile.read(length))
        except (TypeError, ValueError):
            self.send_error(400)
            return
        with self.server.lock:
            self.server.requests.append(request)
            index = len(self.server.requests)
            try:
                result = self.server.respond(request, index)
            except Exception as error:  # pragma: no cover - surfaced by scenario
                self.server.error = error
                result = (500, {"error": "scripted provider failure"})
        if isinstance(result, tuple):
            status, payload = result
        else:
            status, payload = 200, result
        data = json.dumps(payload).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def start_scripted_provider(respond):
    provider = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ScriptedProvider)
    provider.requests = []
    provider.lock = threading.Lock()
    provider.respond = respond
    provider.error = None
    thread = threading.Thread(target=provider.serve_forever, daemon=True)
    thread.start()
    return provider


def stop_provider(provider):
    try:
        provider.shutdown()
        provider.server_close()
    finally:
        if getattr(provider, "error", None) is not None:
            raise getattr(provider, "error")


def chat_final(text):
    return {
        "choices": [{"message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 2, "completion_tokens": 2},
    }


def chat_tool_calls(calls):
    return {
        "choices": [
            {
                "message": {
                    "role": "assistant",
                    "tool_calls": [
                        {
                            "id": "call-%d" % index,
                            "type": "function",
                            "function": {"name": name, "arguments": json.dumps(arguments)},
                        }
                        for index, (name, arguments) in enumerate(calls, 1)
                    ],
                },
                "finish_reason": "tool_calls",
            }
        ],
        "usage": {"prompt_tokens": 2, "completion_tokens": 2},
    }


def chat_last_role(request):
    messages = request.get("messages")
    if not isinstance(messages, list) or not messages:
        return None, ""
    last = messages[-1]
    if not isinstance(last, dict):
        return None, ""
    content = last.get("content")
    if not isinstance(content, str):
        content = ""
    return last.get("role"), content


def chat_request_mentions(request, needle):
    return needle in json.dumps(request, ensure_ascii=False, sort_keys=True)


def write_loopback_config(root, port, provider_id="mock", default_model="mock-model", models=(("m", "mock-model"),)):
    config = root / "config.json"
    config.write_text(
        json.dumps(
            {
                "revision": 2,
                "favourites": [],
                "recent": [],
                "providers": [{
                    "id": provider_id,
                    "display_name": "Loopback",
                    "adapter": "direct",
                    "protocol": "chat_completions",
                    "endpoint": "http://127.0.0.1:%d/v1" % port,
                    "credential": {"env": "TEST_PROVIDER"},
                    "default_model": default_model,
                }],
                "models": [
                    {"id": model_id, "provider": provider_id, "name": model_name}
                    for model_id, model_name in models
                ],
            }
        ),
        encoding="utf-8",
    )
    return config


class SseReader:
    def __init__(self, response, label, expected_run):
        self.response = response
        self.label = label
        self.expected_run = expected_run
        self.expected = 0

    def next(self):
        frame_id = None
        data = None
        while True:
            raw = self.response.readline()
            if not raw:
                fail(self.label + " SSE closed before a terminal event")
            try:
                line = raw.decode("utf-8").rstrip("\r\n")
            except UnicodeError:
                fail(self.label + " SSE is not UTF-8")
            if line == "":
                if frame_id is None and data is None:
                    continue
                if frame_id is None or data is None:
                    fail(self.label + " SSE frame is incomplete")
                try:
                    event = json.loads(data, object_pairs_hook=unique_object)
                except (HostError, TypeError, ValueError):
                    fail(self.label + " SSE data is malformed")
                if not isinstance(event, dict) or set(event) != {"seq", "run", "kind", "terminal", "detail"}:
                    fail(self.label + " SSE event shape is invalid")
                if (
                    not isinstance(event["seq"], int)
                    or isinstance(event["seq"], bool)
                    or event["seq"] != frame_id
                    or event["seq"] != self.expected
                    or event["run"] != self.expected_run
                    or not isinstance(event["kind"], str)
                    or not event["kind"]
                    or not isinstance(event["terminal"], bool)
                    or not isinstance(event["detail"], dict)
                ):
                    fail(self.label + " SSE event values are invalid")
                self.expected += 1
                return event
            if line.startswith(":"):
                continue
            if line.startswith("id: "):
                if frame_id is not None or data is not None:
                    fail(self.label + " SSE frame ordering is invalid")
                value = line[4:]
                if not value.isdigit():
                    fail(self.label + " SSE id is invalid")
                frame_id = int(value)
            elif line.startswith("data: "):
                if data is not None or frame_id is None:
                    fail(self.label + " SSE frame ordering is invalid")
                data = line[6:]
            else:
                fail(self.label + " SSE line is invalid")


def stream_run(server, session, run, on_event=None, label="run"):
    conn, response = server.open_events(session, run)
    try:
        reader = SseReader(response, label, run)
        events = []
        while True:
            event = reader.next()
            events.append(event)
            if event["terminal"]:
                break
            if on_event is not None:
                on_event(event)
        if events[-1]["kind"] != "run-finished":
            fail(label + " SSE terminal kind is invalid")
        return events
    finally:
        conn.close()


def approve_event(server, session, run, event):
    detail = event.get("detail", {})
    approval = detail.get("approval")
    call = detail.get("call")
    if not isinstance(approval, str) or not isinstance(call, str):
        fail("approval event identity is invalid")
    server.post(
        "/sessions/%s/runs/%s/approve" % (session, run),
        {"approval": approval, "call": call},
        expected=200,
    )


def tool_finished_outcomes(events):
    return [
        event["detail"].get("outcome", {})
        for event in events
        if event["kind"] == "tool-finished"
    ]


def run_memory_rag(binary, digest):
    fixture = load_fixture("memory-rag")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            if session.get("execution") != {"backend": "external", "backend_id": "memory-backend", "permission_mode": None}:
                fail("memory session execution report mismatch")
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "memory request"}, expected=201)
            run = accepted.get("run")
            events = stream_run(server, sid, run, label="memory run")
            if any(event["kind"] == "approval-required" for event in events):
                fail("memory run emitted an approval prompt")
            if events[-1]["detail"].get("outcome") != "completed":
                fail("memory run did not complete")
            provider = server.traces["memory-provider"]
            provider_events = provider.wait(
                lambda items: len(
                    [event for event in items if event.get("event") == "callback" and event.get("action") == "open"]
                ) == 2,
                timeout=10.0,
                label="memory provider",
            )
            check_trace_isolation(provider_events, fixture)
            if [
                event.get("stream")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "close"
            ] != ["stream-1", "stream-2"]:
                fail("memory provider close sequence mismatch")
            tools_events = server.traces["memory-tools"].events()
            check_trace_isolation(tools_events, fixture)
            if [
                event.get("action")
                for event in tools_events
                if event.get("event") == "callback"
            ] != ["open", "pull", "close"]:
                fail("memory tool callback sequence mismatch")
            advisor = server.traces["memory-advisor"]
            advisor_events = advisor.wait(
                lambda items: len(
                    [event for event in items if event.get("event") == "callback" and event.get("op") == "context.read.v1"]
                ) >= 2,
                timeout=5.0,
                label="memory composition",
            )
            check_trace_isolation(advisor_events, fixture)
            callbacks = [event for event in advisor_events if event.get("event") == "callback"]
            ops = [event.get("op") for event in callbacks]
            for expected in ("context.read.v1", "context.contribute.v1", "skill.contribute.v1", "review.result.v1"):
                if expected not in ops:
                    fail("memory composition callback missing " + expected)
            if ops.count("context.read.v1") != 2:
                fail("memory context read sequence count mismatch")
            if ops.count("context.contribute.v1") != 1 or ops.count("skill.contribute.v1") != 1:
                fail("memory context contribution should load once per run")
            approval_events = server.traces["memory-approval"].events()
            check_trace_isolation(approval_events, fixture)
            decisions = [
                event
                for event in approval_events
                if event.get("event") == "callback" and event.get("action") == "decide"
            ]
            if len(decisions) != 1 or decisions[0].get("decision") != "allow":
                fail("memory approval callback count or decision mismatch")
        finally:
            server.close()


def run_review(binary, digest):
    for fixture_name, expected_action, expected_outcome in [
        ("review-suggest", "suggest", "completed"),
        ("review-deny", "deny", "refused"),
    ]:
        fixture = load_fixture(fixture_name)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve(strict=True)
            workspace = root / "project"
            workspace.mkdir(mode=0o700)
            provider = http.server.ThreadingHTTPServer(("127.0.0.1", 0), MockProvider)
            provider.requests = []
            thread = threading.Thread(target=provider.serve_forever, daemon=True)
            thread.start()
            try:
                config = write_loopback_config(root, provider.server_port)
                server = Server(
                    binary,
                    root,
                    fixture,
                    [
                        "--config", str(config),
                        "--tools", "real",
                        "--strict-tools",
                        "--tools-root", str(workspace),
                        "--session-store", str(root / "sessions"),
                    ],
                    digest=digest,
                    env_extra={"TEST_PROVIDER": secrets.token_hex(32)},
                )
                try:
                    session = server.post(
                        "/sessions",
                        {"project": "default", "provider": "mock", "model": "m"},
                        expected=201,
                    )
                    sid = session.get("session")
                    accepted = server.post("/sessions/%s/runs" % sid, {"input": "review request"}, expected=201)
                    run = accepted.get("run")
                    events = stream_run(server, sid, run, label=fixture_name + " run")
                    if any(event["kind"] == "approval-required" for event in events):
                        fail(fixture_name + " emitted an approval prompt")
                    outcome = events[-1]["detail"].get("outcome")
                    if outcome != expected_outcome:
                        fail(fixture_name + " terminal outcome mismatch")
                    if len(provider.requests) != 1:
                        fail(fixture_name + " loopback provider request count mismatch")
                    advisor = server.traces["review-suggest-peer" if fixture_name == "review-suggest" else "review-deny-peer"]
                    advisor_events = advisor.events()
                    check_trace_isolation(advisor_events, fixture)
                    actions = [
                        event.get("action")
                        for event in advisor_events
                        if event.get("event") == "callback"
                    ]
                    if expected_action not in actions:
                        fail(fixture_name + " did not invoke expected review action")
                finally:
                    server.close()
            finally:
                provider.shutdown()
                provider.server_close()


def run_external_profile(binary, digest):
    fixture = load_fixture("profile-external")
    for mode in ("strict", "development"):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve(strict=True)
            workspace = root / "project"
            workspace.mkdir(mode=0o700)
            seed = workspace / "seed.txt"
            seed.write_text("seed-content\n", encoding="utf-8")
            server = Server(
                binary,
                root,
                fixture,
                [
                    "--tools", "real",
                    "--permission-mode", mode,
                    "--tools-root", str(workspace),
                ],
                digest=digest,
            )
            try:
                controller = server.traces["profile-controller"]
                controller_events = controller.wait(
                    lambda events: any(event.get("event") == "complete" for event in events),
                    timeout=25.0,
                    label="profile controller",
                )
                check_trace_isolation(controller_events, fixture)
                summary = [event for event in controller_events if event.get("event") == "observations"]
                if not summary:
                    fail("profile controller did not record observation summary")
                if (
                    summary[-1].get("tool_finished") != 5
                    or summary[-1].get("approval_required") != 0
                    or summary[-1].get("terminal") != "completed"
                ):
                    fail("external profile observation summary mismatch")
                provider = server.traces["profile-provider"]
                provider_events = provider.wait(
                    lambda events: len(
                        [event for event in events if event.get("event") == "callback" and event.get("action") == "open"]
                    ) == 2,
                    timeout=10.0,
                    label="profile provider",
                )
                check_trace_isolation(provider_events, fixture)
                if [
                    event.get("stream")
                    for event in provider_events
                    if event.get("event") == "callback" and event.get("action") == "close"
                ] != ["stream-1", "stream-2"]:
                    fail("external profile provider close sequence mismatch")
                advisor = server.traces["profile-advisor"]
                advisor_events = advisor.events()
                check_trace_isolation(advisor_events, fixture)
                callbacks = [event.get("op") for event in advisor_events if event.get("event") == "callback"]
                if "profile.constraints.v1" not in callbacks or "skill.contribute.v1" not in callbacks:
                    fail("external profile callbacks missing")
                if not any(event.get("op") == "review.result.v1" for event in advisor_events):
                    fail("external profile review callback missing")
                if seed.read_text(encoding="utf-8") != "seed-content\n":
                    fail("external profile modified seed file")
                for name in ("written.txt", "exec-marker"):
                    if (workspace / name).exists():
                        fail("external profile executed a denied " + name)
            finally:
                server.close()

    unrestricted = load_fixture("profile-external")
    unrestricted["bindings"][0]["behavior"]["expect_create_refused"] = True
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            unrestricted,
            [
                "--tools", "real",
                "--permission-mode", "unrestricted",
                "--tools-root", str(workspace),
            ],
            digest=digest,
        )
        try:
            controller = server.traces["profile-controller"]
            controller_events = controller.wait(
                lambda events: any(event.get("event") == "complete" for event in events),
                timeout=15.0,
                label="unrestricted profile controller",
            )
            check_trace_isolation(controller_events, unrestricted)
            calls = [event for event in controller_events if event.get("event") == "call"]
            if not any(event.get("tag") == "create-refused" and event.get("status") in (400, 403) for event in calls):
                fail("unrestricted scoped profile session was not refused")
            if any(event.get("event") in ("session", "run") for event in controller_events):
                fail("unrestricted scoped profile session unexpectedly continued")
            provider = server.traces["profile-provider"]
            provider_events = provider.events()
            check_trace_isolation(provider_events, unrestricted)
            if any(event.get("event") == "callback" for event in provider_events):
                fail("unrestricted scoped profile started a provider callback")
        finally:
            server.close()

    delegate_fixture = load_fixture("profile-delegate")
    for mode in ("strict", "development"):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve(strict=True)
            workspace = root / "project"
            workspace.mkdir(mode=0o700)
            (workspace / "seed.txt").write_text("seed-content\n", encoding="utf-8")
            def respond(_request, index):
                if index == 1:
                    return chat_tool_calls([
                        ("delegate_start", {"role": "explore", "task": "PROFILE_DELEGATE_TASK", "delivery": "await"}),
                    ])
                return chat_final("delegate denied")
            provider = start_scripted_provider(respond)
            try:
                config = write_loopback_config(root, provider.server_port)
                server = Server(
                    binary,
                    root,
                    delegate_fixture,
                    [
                        "--config", str(config),
                        "--tools", "real",
                        "--permission-mode", mode,
                        "--tools-root", str(workspace),
                        "--session-store", str(root / "sessions"),
                    ],
                    digest=digest,
                    env_extra={"TEST_PROVIDER": secrets.token_hex(32)},
                )
                try:
                    controller = server.traces["profile-delegate-controller"]
                    controller_events = controller.wait(
                        lambda events: any(event.get("event") == "complete" for event in events),
                        timeout=20.0,
                        label="profile delegate controller",
                    )
                    check_trace_isolation(controller_events, delegate_fixture)
                    summary = [event for event in controller_events if event.get("event") == "observations"]
                    if not summary or summary[-1].get("tool_finished") != 1 or summary[-1].get("approval_required") != 0:
                        fail("external delegate denial summary mismatch")
                    if len(provider.requests) != 2:
                        fail("external profile delegated work started a child model request")
                    tools = provider.requests[0].get("tools")
                    if not isinstance(tools, list):
                        fail("external profile delegate provider tools are invalid")
                    names = [entry.get("function", {}).get("name") for entry in tools if isinstance(entry, dict)]
                    if "delegate_start" in names or "host_read" not in names:
                        fail("external profile did not narrow delegated tools")
                finally:
                    server.close()
            finally:
                stop_provider(provider)


def run_builtin_parity(binary, digest):
    for mode in ("strict", "development", "unrestricted"):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve(strict=True)
            workspace = root / "project"
            workspace.mkdir(mode=0o700)
            tool_calls_by_input = {
                "normal": [("host_write", {"path": "normal-%s.txt" % mode, "content": "normal"})],
                "normal2": [("host_write", {"path": "normal2-%s.txt" % mode, "content": "normal2"})],
                "readonly": [
                    ("host_write", {"path": "readonly-%s.txt" % mode, "content": "denied"}),
                    ("host_exec", {"argv": ["/bin/sh", "-c", "echo denied > readonly-exec-%s" % mode]}),
                ],
            }
            state = {"parent": 0, "child": 0}
            def respond(request, _index):
                model = request.get("model")
                if model == "child":
                    state["child"] += 1
                    if state["child"] == 1:
                        return chat_tool_calls([
                            ("host_write", {"path": "child-write-%s.txt" % mode, "content": "denied"}),
                            ("host_exec", {"argv": ["/bin/sh", "-c", "echo denied > child-exec-%s" % mode]}),
                        ])
                    return chat_final("child read-only done")
                if model == "parent":
                    state["parent"] += 1
                    if state["parent"] == 1:
                        return chat_tool_calls([
                            ("delegate_start", {
                                "role": "explore",
                                "task": "delegated read-only task",
                                "model": "child",
                                "delivery": "await",
                            }),
                        ])
                    if state["parent"] == 2:
                        job = None
                        for message in request.get("messages", []):
                            if not isinstance(message, dict) or message.get("role") != "tool":
                                continue
                            try:
                                value = json.loads(message.get("content", "{}"))
                            except (TypeError, ValueError):
                                continue
                            if isinstance(value, dict) and isinstance(value.get("job_id"), str):
                                job = value["job_id"]
                        if job is not None:
                            return chat_tool_calls([("delegate_await", {"job_id": job})])
                    return chat_final("parent delegated done")
                role, content = chat_last_role(request)
                if role == "user" and content in tool_calls_by_input:
                    return chat_tool_calls(tool_calls_by_input[content])
                return chat_final("done")
            provider = start_scripted_provider(respond)
            try:
                config = write_loopback_config(
                    root,
                    provider.server_port,
                    models=(
                        ("m", "mock-model"),
                        ("parent", "parent"),
                        ("child", "child"),
                    ),
                )
                base = root / "base.json"
                base.write_text(
                    json.dumps({
                        "revision": 1,
                        "profiles": {
                            "server": {"server": {"exploration_models": ["child"]}},
                        },
                    }),
                    encoding="utf-8",
                )
                server = Server(
                    binary,
                    root,
                    None,
                    [
                        "--config", str(config),
                        "--base-config", str(base),
                        "--tools", "real",
                        "--permission-mode", mode,
                        "--tools-root", str(workspace),
                        "--session-store", str(root / "sessions"),
                    ],
                    digest=digest,
                    env_extra={"TEST_PROVIDER": secrets.token_hex(32)},
                )
                try:
                    session = server.post(
                        "/sessions",
                        {"project": "default", "provider": "mock", "model": "m"},
                        expected=201,
                    )
                    if session.get("execution") != {"backend": "local", "permission_mode": mode}:
                        fail("built-in parity execution report mismatch for " + mode)
                    sid = session.get("session")

                    def run_input(text, expected_approvals, expected_outcome, read_only=False):
                        body = {"input": text}
                        if read_only:
                            body["mode"] = "read_only"
                        accepted = server.post("/sessions/%s/runs" % sid, body, expected=201)
                        run = accepted.get("run")
                        approvals = []
                        def on_event(event):
                            if event["kind"] == "approval-required":
                                approvals.append(event)
                                approve_event(server, sid, run, event)
                        events = stream_run(server, sid, run, on_event, "built-in " + text)
                        if len(approvals) != expected_approvals:
                            fail("built-in parity approval count mismatch for %s/%s" % (mode, text))
                        if events[-1]["detail"].get("outcome") != expected_outcome:
                            fail("built-in parity terminal outcome mismatch for %s/%s" % (mode, text))
                        return events

                    normal_events = run_input("normal", 1 if mode == "strict" else 0, "completed")
                    normal_outcomes = tool_finished_outcomes(normal_events)
                    if len(normal_outcomes) != 1 or normal_outcomes[0].get("status") != "Succeeded":
                        fail("built-in Normal write was not accepted for " + mode)
                    if not (workspace / ("normal-%s.txt" % mode)).is_file():
                        fail("built-in Normal write did not create the file for " + mode)

                    readonly_events = run_input("readonly", 0, "completed", read_only=True)
                    if any(event["kind"] == "approval-required" for event in readonly_events):
                        fail("built-in ReadOnly emitted an approval prompt for " + mode)
                    if any(event["kind"] == "tool-started" for event in readonly_events):
                        fail("built-in ReadOnly started a denied tool for " + mode)
                    denied = tool_finished_outcomes(readonly_events)
                    if len(denied) != 2 or any(
                        outcome.get("status") != "Denied"
                        or outcome.get("effect") != "NotStarted"
                        or outcome.get("evidence") != "HostObserved"
                        for outcome in denied
                    ):
                        fail("built-in ReadOnly did not deny write and exec for " + mode)
                    if (workspace / ("readonly-%s.txt" % mode)).exists() or (workspace / ("readonly-exec-%s" % mode)).exists():
                        fail("built-in ReadOnly modified the workspace for " + mode)

                    normal2_events = run_input("normal2", 1 if mode == "strict" else 0, "completed")
                    if not (workspace / ("normal2-%s.txt" % mode)).is_file():
                        fail("built-in Normal did not resume after ReadOnly for " + mode)
                    outcomes = tool_finished_outcomes(normal2_events)
                    if len(outcomes) != 1 or outcomes[0].get("status") != "Succeeded":
                        fail("built-in Normal resume write mismatch for " + mode)

                    delegated = server.post(
                        "/sessions",
                        {"project": "default", "provider": "mock", "model": "parent"},
                        expected=201,
                    )
                    delegated_sid = delegated.get("session")
                    accepted = server.post(
                        "/sessions/%s/runs" % delegated_sid,
                        {"input": "delegated", "mode": "read_only"},
                        expected=201,
                    )
                    delegated_events = stream_run(
                        server,
                        delegated_sid,
                        accepted.get("run"),
                        label="built-in delegated " + mode,
                    )
                    if any(event["kind"] == "approval-required" for event in delegated_events):
                        fail("built-in ReadOnly delegation emitted an approval prompt for " + mode)
                    if delegated_events[-1]["detail"].get("outcome") != "completed":
                        fail("built-in ReadOnly delegation did not complete for " + mode)
                    if state["parent"] != 3 or state["child"] != 2:
                        fail("built-in ReadOnly delegated provider turns mismatch for " + mode)
                    child_requests = [request for request in provider.requests if request.get("model") == "child"]
                    if len(child_requests) != 2:
                        fail("built-in ReadOnly delegation child request count mismatch for " + mode)
                    for request in child_requests:
                        tools = request.get("tools")
                        if not isinstance(tools, list):
                            fail("built-in ReadOnly child tools are invalid for " + mode)
                        names = [entry.get("function", {}).get("name") for entry in tools if isinstance(entry, dict)]
                        if "host_write" in names or "host_exec" in names:
                            fail("built-in ReadOnly child advertised a mutation tool for " + mode)
                    child_results = [
                        message
                        for message in child_requests[1].get("messages", [])
                        if isinstance(message, dict) and message.get("role") == "tool"
                    ]
                    if len(child_results) != 2 or any(
                        result.get("content") != "unknown tool" for result in child_results
                    ):
                        fail("built-in ReadOnly child did not record both denied calls for " + mode)
                    for name in ("child-write-%s.txt" % mode, "child-exec-%s" % mode):
                        if (workspace / name).exists():
                            fail("built-in ReadOnly child executed " + name)
                finally:
                    server.close()
            finally:
                stop_provider(provider)


def run_supervisor(binary, digest):
    fixture = load_fixture("supervisor")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            controller = server.traces["supervisor-peer"]
            observed = {}
            before_terminal = {}
            errors = []

            def observed_before(controller_events, predicate):
                return not any(predicate(event) for event in controller_events)

            def watch_operator():
                deadline = time.monotonic() + 20.0
                seen = set()
                while time.monotonic() < deadline and len(seen) < 3:
                    try:
                        events = controller.events()
                    except Exception as error:
                        errors.append(error)
                        return
                    if any(event.get("event") == "error" for event in events):
                        errors.append(HostError("controller trace error"))
                        return
                    for event in events:
                        if event.get("event") != "run" or event.get("index") not in (1, 2, 3):
                            continue
                        index = event["index"]
                        if index in seen:
                            continue
                        seen.add(index)
                        conn, response = server.open_events(event["session"], event["run"])
                        try:
                            fresh = controller.events()
                            before = observed_before(
                                fresh,
                                lambda item: item.get("event") == "run_result" and item.get("index") == index,
                            )
                            if index == 3:
                                before = before and observed_before(
                                    fresh,
                                    lambda item: item.get("event") == "cancel_requested"
                                    and item.get("run") == event["run"],
                                ) and observed_before(
                                    fresh,
                                    lambda item: item.get("event") == "call" and item.get("tag") == "cancel",
                                )
                            reader = SseReader(response, "operator observe %d" % index, event["run"])
                            run_events = []
                            while True:
                                observed_event = reader.next()
                                run_events.append(observed_event)
                                if observed_event["terminal"]:
                                    break
                            if run_events[-1]["kind"] != "run-finished":
                                fail("operator observe %d terminal kind mismatch" % index)
                            observed[index] = run_events
                            before_terminal[index] = before
                        except Exception as error:
                            errors.append(error)
                        finally:
                            conn.close()
                        if errors:
                            return
                    if len(seen) < 3:
                        if any(item.get("event") == "complete" for item in events):
                            break
                        time.sleep(0.01)

            watcher = threading.Thread(target=watch_operator, daemon=True)
            watcher.start()
            controller_events = controller.wait(
                lambda events: any(event.get("event") == "complete" for event in events),
                timeout=30.0,
                label="supervisor controller",
            )
            watcher.join(timeout=10.0)
            if errors:
                raise errors[0]
            check_trace_isolation(controller_events, fixture)
            results = [
                event.get("outcome")
                for event in controller_events
                if event.get("event") == "run_result"
            ]
            if results != ["completed", "completed", "cancelled"]:
                fail("supervisor run outcome sequence mismatch")
            calls = [event for event in controller_events if event.get("event") == "call"]
            for tag in ("cancel", "cancel-receipt", "snapshot-slow"):
                if not any(event.get("tag") == tag and event.get("status") == 200 for event in calls):
                    fail("supervisor reconciliation call missing " + tag)
            if set(observed) != {1, 2, 3} or set(before_terminal) != {1, 2, 3}:
                fail("operator observer did not observe alongside supervisor")
            if not all(before_terminal.values()):
                fail("operator observation started after controller terminal or cancel")
            if observed[1][-1]["detail"].get("outcome") != "completed" or observed[2][-1]["detail"].get("outcome") != "completed":
                fail("operator completed run outcome mismatch")
            if observed[3][-1]["detail"].get("outcome") != "cancelled":
                fail("operator cancelled run outcome mismatch")
            provider = server.traces["supervisor-provider"]
            provider_events = provider.wait(
                lambda events: len(
                    [event for event in events if event.get("event") == "callback" and event.get("action") == "close"]
                ) == 3,
                timeout=10.0,
                label="supervisor provider",
            )
            check_trace_isolation(provider_events, fixture)
            if [
                event.get("turn")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "open"
            ] != [1, 2, 3]:
                fail("supervisor provider turn sequence mismatch")
            if [
                event.get("stream")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "close"
            ] != ["stream-1", "stream-2", "stream-3"]:
                fail("supervisor provider close sequence mismatch")
        finally:
            server.close()


def run_multi_agent(binary, digest):
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        state = {"child": 0, "parent": 0}
        def respond(request, _index):
            model = request.get("model")
            if model == "child":
                state["child"] += 1
                return chat_final("child-complete")
            state["parent"] += 1
            if state["parent"] == 1:
                return chat_tool_calls([
                    ("delegate_start", {"role": "explore", "task": "child task", "model": "child", "delivery": "queue"}),
                    ("delegate_start", {"role": "explore", "task": "second child task", "model": "child", "delivery": "queue"}),
                ])
            if state["parent"] == 2:
                return chat_tool_calls([
                    ("delegate_start", {"role": "explore", "task": "third child task", "model": "child", "delivery": "queue"}),
                ])
            return chat_final("multi-agent done")
        provider = start_scripted_provider(respond)
        try:
            config = write_loopback_config(
                root,
                provider.server_port,
                default_model="parent",
                models=(("parent", "parent"), ("child", "child")),
            )
            base = root / "base.json"
            base.write_text(
                json.dumps({
                    "revision": 1,
                    "profiles": {
                        "server": {
                            "runtime": {"max_tool_calls_per_run": 2},
                            "server": {"exploration_models": ["child"]},
                        }
                    },
                }),
                encoding="utf-8",
            )
            server = Server(
                binary,
                root,
                None,
                [
                    "--config", str(config),
                    "--base-config", str(base),
                    "--tools", "real",
                    "--permission-mode", "development",
                    "--tools-root", str(workspace),
                    "--session-store", str(root / "sessions"),
                ],
                digest=digest,
                env_extra={"TEST_PROVIDER": secrets.token_hex(32)},
            )
            try:
                session = server.post(
                    "/sessions",
                    {"project": "default", "provider": "mock", "model": "parent"},
                    expected=201,
                )
                sid = session.get("session")
                accepted = server.post("/sessions/%s/runs" % sid, {"input": "multi-agent request"}, expected=201)
                run = accepted.get("run")
                events = stream_run(server, sid, run, label="multi-agent run")
                if events[-1]["detail"].get("outcome") != "limit-reached":
                    fail("multi-agent run did not enforce its tool-call bound")
                error = events[-1]["detail"].get("error")
                if not isinstance(error, dict) or error.get("category") != "ResourceLimit":
                    fail("multi-agent bound error mismatch")
                if state["parent"] != 2:
                    fail("multi-agent parent turns mismatch")
                if state["child"] != 2:
                    fail("child bound did not limit delegated children to two")
                outcomes = tool_finished_outcomes(events)
                if len(outcomes) != 2 or any(outcome.get("status") != "Succeeded" for outcome in outcomes):
                    fail("multi-agent admitted child outcomes mismatch")
                if any(event["kind"] == "approval-required" for event in events):
                    fail("multi-agent delegation emitted an approval prompt")
            finally:
                server.close()
        finally:
            stop_provider(provider)


def run_dynamic_tool(binary, digest):
    fixture = load_fixture("tools-revoked")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "revoke tool"}, expected=201)
            run = accepted.get("run")
            provider = server.traces["revoked-tools-provider"]
            revoked = {"done": False}
            def on_event(event):
                if event["kind"] != "tool-finished" or revoked["done"]:
                    return
                outcome = event["detail"].get("outcome", {})
                if outcome.get("status") != "Succeeded":
                    return
                provider.wait(
                    lambda items: len(
                        [item for item in items if item.get("event") == "callback" and item.get("action") == "open"]
                    ) == 2,
                    timeout=5.0,
                    label="revoked tool provider turn 2",
                )
                server.post(
                    "/peer/operator/revoke",
                    {"principal": "revoked-tools-peer", "installation": "d3" * 32},
                    expected=200,
                )
                revoked["done"] = True
            events = stream_run(server, sid, run, on_event, "dynamic tool revocation")
            if not revoked["done"]:
                fail("dynamic tool revocation was not exercised")
            if events[-1]["detail"].get("outcome") != "completed":
                fail("dynamic tool revocation run did not complete")
            outcomes = tool_finished_outcomes(events)
            if len(outcomes) != 2:
                fail("dynamic tool revocation outcome count mismatch")
            first, second = outcomes
            if first.get("status") != "Succeeded":
                fail("dynamic tool first call did not succeed")
            if (
                second.get("status") != "Denied"
                or second.get("effect") != "NotStarted"
                or second.get("evidence") != "HostObserved"
            ):
                fail("dynamic tool remained callable after revocation")
            tools_events = server.traces["revoked-tools-peer"].events()
            check_trace_isolation(tools_events, fixture)
            actions = [
                event.get("action")
                for event in tools_events
                if event.get("event") == "callback"
            ]
            if actions != ["open", "pull", "close"]:
                fail("revoked dynamic tool received stale callbacks")
            provider_events = provider.wait(
                lambda items: len(
                    [item for item in items if item.get("event") == "callback" and item.get("action") == "close"]
                ) == 3,
                timeout=5.0,
                label="dynamic tool provider",
            )
            check_trace_isolation(provider_events, fixture)
            if [
                event.get("turn")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "open"
            ] != [1, 2, 3]:
                fail("dynamic tool provider turn sequence mismatch")
        finally:
            server.close()


def run_provider_execution(binary, digest):
    fail_fixture = load_fixture("provider-fail")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fail_fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post("/sessions", {"project": "default", "provider": "broker", "model": "m"}, expected=201)
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "fail"}, expected=201)
            events = stream_run(server, sid, accepted.get("run"), label="provider fail")
            if events[-1]["detail"].get("outcome") != "failed":
                fail("custom provider failure did not fail the run")
            error = events[-1]["detail"].get("error")
            if not isinstance(error, dict) or "PROVIDER_FAILURE_MARKER" not in error.get("message", ""):
                fail("custom provider failure detail mismatch")
            provider = server.traces["failing-provider"]
            trace = provider.wait(
                lambda items: any(item.get("event") == "callback" and item.get("action") == "close" for item in items),
                timeout=5.0,
                label="failing provider",
            )
            check_trace_isolation(trace, fail_fixture)
            actions = [item.get("action") for item in trace if item.get("event") == "callback"]
            if (
                not actions
                or actions.count("open") < 1
                or actions.count("close") != actions.count("open")
                or actions.count("pull") < actions.count("open")
                or actions[-1] != "close"
            ):
                fail("failing provider cleanup sequence mismatch")
            closed = [
                item.get("stream")
                for item in trace
                if item.get("event") == "callback" and item.get("action") == "close"
            ]
            if len(set(closed)) != len(closed):
                fail("failing provider closed a stream more than once")
        finally:
            server.close()

    cancel_fixture = load_fixture("provider-cancel")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            cancel_fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post("/sessions", {"project": "default", "provider": "broker", "model": "m"}, expected=201)
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "cancel provider"}, expected=201)
            run = accepted.get("run")
            provider = server.traces["cancelled-provider"]
            cancelled = {"done": False}
            def on_event(_event):
                if cancelled["done"]:
                    return
                provider.wait(
                    lambda items: any(item.get("event") == "callback" and item.get("action") == "open" for item in items)
                    and any(
                        item.get("event") == "callback"
                        and item.get("action") == "pull"
                        and item.get("pending") is True
                        for item in items
                    ),
                    timeout=5.0,
                    label="provider cancel pending pull",
                )
                server.post("/sessions/%s/runs/%s/cancel" % (sid, run), {}, expected=200)
                cancelled["done"] = True
            events = stream_run(server, sid, run, on_event, "provider cancel")
            if not cancelled["done"]:
                fail("custom provider cancellation was not exercised")
            if events[-1]["detail"].get("outcome") != "cancelled":
                fail("custom provider cancellation did not cancel the run")
            provider_trace = provider.wait(
                lambda items: any(item.get("event") == "callback" and item.get("action") == "close" for item in items),
                timeout=5.0,
                label="cancelled provider",
            )
            check_trace_isolation(provider_trace, cancel_fixture)
            actions = [item.get("action") for item in provider_trace if item.get("event") == "callback"]
            if actions.count("open") != 1 or actions.count("close") != 1 or actions[-1] != "close":
                fail("cancelled provider cleanup sequence mismatch")
            if any(item.get("action") == "open" and item.get("turn") != 1 for item in provider_trace if item.get("event") == "callback"):
                fail("cancelled provider opened another stream")
        finally:
            server.close()

    remote_fixture = load_fixture("remote-cancel")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            remote_fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post("/sessions", {"project": "default", "provider": "broker", "model": "m"}, expected=201)
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "cancel remote"}, expected=201)
            run = accepted.get("run")
            backend = server.traces["remote-cancel-tools"]
            cancelled = {"done": False}
            def on_event(event):
                if event["kind"] != "tool-started" or cancelled["done"]:
                    return
                backend.wait(
                    lambda items: any(item.get("event") == "callback" and item.get("action") == "open" for item in items)
                    and any(
                        item.get("event") == "callback"
                        and item.get("action") == "pull"
                        and item.get("pending") is True
                        for item in items
                    ),
                    timeout=5.0,
                    label="remote backend pending pull",
                )
                server.post("/sessions/%s/runs/%s/cancel" % (sid, run), {}, expected=200)
                cancelled["done"] = True
            events = stream_run(server, sid, run, on_event, "remote cancel")
            if not cancelled["done"]:
                fail("remote backend cancellation was not exercised")
            if events[-1]["detail"].get("outcome") != "cancelled":
                fail("remote backend cancellation did not cancel the run")
            backend_trace = backend.wait(
                lambda items: any(item.get("event") == "callback" and item.get("action") == "close" for item in items),
                timeout=5.0,
                label="remote backend close",
            )
            check_trace_isolation(backend_trace, remote_fixture)
            actions = [item.get("action") for item in backend_trace if item.get("event") == "callback"]
            if actions.count("open") != 1 or actions.count("close") != 1 or actions[-1] != "close":
                fail("remote backend cleanup sequence mismatch")
            provider = server.traces["remote-cancel-provider"]
            provider_trace = provider.events()
            check_trace_isolation(provider_trace, remote_fixture)
            if [item.get("turn") for item in provider_trace if item.get("event") == "callback" and item.get("action") == "open"] != [1]:
                fail("remote backend cancellation started an extra provider turn")
        finally:
            server.close()


def run_independent_client(binary, digest):
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        def respond(request, _index):
            role, content = chat_last_role(request)
            if role == "user" and content in ("approve", "steer", "cancel"):
                return chat_tool_calls([
                    ("host_write", {"path": content + ".txt", "content": "from-" + content}),
                ])
            return chat_final("client done")
        provider = start_scripted_provider(respond)
        try:
            config = write_loopback_config(root, provider.server_port)
            server = Server(
                binary,
                root,
                None,
                [
                    "--config", str(config),
                    "--tools", "real",
                    "--permission-mode", "strict",
                    "--tools-root", str(workspace),
                    "--session-store", str(root / "sessions"),
                ],
                digest=digest,
                env_extra={"TEST_PROVIDER": secrets.token_hex(32)},
            )
            try:
                if server.raw_status("GET", "/health", auth=False) != 200:
                    fail("independent client health check failed")
                if server.raw_status("GET", "/sessions", auth=False) != 401:
                    fail("independent client allowed unauthenticated session listing")
                listing = server.request("GET", "/sessions", expected=200)
                if not isinstance(listing.get("sessions"), list):
                    fail("independent client session listing is invalid")
                created = server.post(
                    "/sessions",
                    {"project": "default", "provider": "mock", "model": "m"},
                    expected=201,
                )
                sid = created.get("session")
                if created.get("execution") != {"backend": "local", "permission_mode": "strict"}:
                    fail("independent client execution report mismatch")

                approved = {"seen": False}
                accepted = server.post("/sessions/%s/runs" % sid, {"input": "approve"}, expected=201)
                run = accepted.get("run")
                def approve_flow(event):
                    if event["kind"] != "approval-required" or approved["seen"]:
                        return
                    snapshot = server.request(
                        "GET",
                        "/sessions/%s/snapshot?run=%s" % (sid, run),
                        expected=200,
                    )
                    approval = event["detail"].get("approval")
                    if approval not in snapshot.get("pending_approvals", []):
                        fail("independent client snapshot omitted the pending approval")
                    approve_event(server, sid, run, event)
                    approved["seen"] = True
                events = stream_run(server, sid, run, approve_flow, "independent approve")
                if not approved["seen"] or len(
                    [event for event in events if event["kind"] == "approval-required"]
                ) != 1:
                    fail("independent client approval flow mismatch")
                if events[-1]["detail"].get("outcome") != "completed":
                    fail("independent client approval run did not complete")
                outcomes = tool_finished_outcomes(events)
                if len(outcomes) != 1 or outcomes[0].get("status") != "Succeeded":
                    fail("independent client approved tool did not execute")
                if (workspace / "approve.txt").read_text(encoding="utf-8") != "from-approve":
                    fail("independent client approved write content mismatch")

                steered = {"seen": False, "before": len(provider.requests)}
                accepted = server.post("/sessions/%s/runs" % sid, {"input": "steer"}, expected=201)
                run = accepted.get("run")
                def steer_flow(event):
                    if event["kind"] != "approval-required" or steered["seen"]:
                        return
                    steer_body = {
                        "input": "independent steer follow-up",
                        "delivery": "steer",
                        "run": run,
                        "submission_id": "client-steer",
                    }
                    reply = server.post(
                        "/sessions/%s/runs" % sid,
                        steer_body,
                        expected=202,
                    )
                    if reply.get("reply") != "steering":
                        fail("independent client steering reply mismatch")
                    replay = server.post(
                        "/sessions/%s/runs" % sid,
                        steer_body,
                        expected=202,
                    )
                    if replay != reply:
                        fail("independent client steering replay changed its reply")
                    approve_event(server, sid, run, event)
                    steered["seen"] = True
                events = stream_run(server, sid, run, steer_flow, "independent steer")
                if not steered["seen"]:
                    fail("independent client steering was not exercised")
                steered_events = [
                    event for event in events
                    if event["kind"] == "user-steered"
                ]
                if len(steered_events) != 1 or steered_events[0]["detail"].get("text") != "independent steer follow-up":
                    fail("independent client steering delivery mismatch")
                if events[-1]["detail"].get("outcome") != "completed":
                    fail("independent client steering run did not complete")
                if len(provider.requests) <= steered["before"] or not any(
                    "independent steer follow-up" in json.dumps(request)
                    for request in provider.requests[steered["before"]:]
                ):
                    fail("independent client steering did not reach the provider")

                cancelled = {"seen": False}
                accepted = server.post("/sessions/%s/runs" % sid, {"input": "cancel"}, expected=201)
                run = accepted.get("run")
                def cancel_flow(event):
                    if event["kind"] != "approval-required" or cancelled["seen"]:
                        return
                    reply = server.post(
                        "/sessions/%s/runs/%s/cancel" % (sid, run),
                        {},
                        expected=200,
                    )
                    if reply.get("run") != run:
                        fail("independent client cancel reply mismatch")
                    cancelled["seen"] = True
                events = stream_run(server, sid, run, cancel_flow, "independent cancel")
                if not cancelled["seen"]:
                    fail("independent client cancellation was not exercised")
                if events[-1]["detail"].get("outcome") != "cancelled":
                    fail("independent client cancel run did not cancel")
                if any(event["kind"] == "tool-started" for event in events):
                    fail("independent client cancelled run started a tool")
                if (workspace / "cancel.txt").exists():
                    fail("independent client cancelled run modified the workspace")
            finally:
                server.close()
        finally:
            stop_provider(provider)


def run_plugin_v2(binary, digest):
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        config_home = root / "config"
        (config_home / "nxa").mkdir(mode=0o700, parents=True)
        def respond(request, _index):
            role, content = chat_last_role(request)
            if role == "user" and content in ("plugin-call", "plugin-revoke", "plugin-stale"):
                return chat_tool_calls([
                    ("plugin_echo_echo", {"text": "hello"}),
                ])
            return chat_final("plugin done")
        provider = start_scripted_provider(respond)
        try:
            config = write_loopback_config(root, provider.server_port)
            server = Server(
                binary,
                root,
                None,
                [
                    "--config", str(config),
                    "--tools", "real",
                    "--permission-mode", "strict",
                    "--tools-root", str(workspace),
                    "--session-store", str(root / "sessions"),
                ],
                digest=digest,
                env_extra={
                    "TEST_PROVIDER": secrets.token_hex(32),
                    "XDG_CONFIG_HOME": str(config_home),
                },
            )
            try:
                if server.request("GET", "/plugins", expected=200).get("items") != []:
                    fail("plugin v2 catalog was not initially empty")
                manifest = {
                    "version": 2,
                    "id": "echo",
                    "tools": [{
                        "name": "echo",
                        "description": "Echo structured text",
                        "input_schema": {
                            "type": "object",
                            "properties": {"text": {"type": "string"}},
                            "required": ["text"],
                            "additionalProperties": False,
                        },
                        "exec": {"argv": ["/bin/cat"], "input": "json-stdin"},
                    }],
                }
                inventory = server.post("/plugins", {"action": "import", "manifest": manifest}, expected=200)
                if len(inventory.get("items", [])) != 1 or inventory["items"][0].get("enabled") is not False:
                    fail("plugin v2 import did not stay disabled")
                inventory = server.post("/plugins", {"action": "enable", "id": "echo"}, expected=200)
                if inventory["items"][0].get("enabled") is not True:
                    fail("plugin v2 enable failed")
                created = server.post(
                    "/sessions",
                    {"project": "default", "provider": "mock", "model": "m"},
                    expected=201,
                )
                old_sid = created.get("session")

                approved = {"seen": False}
                accepted = server.post("/sessions/%s/runs" % old_sid, {"input": "plugin-call"}, expected=201)
                run = accepted.get("run")
                def approve_flow(event):
                    if event["kind"] == "approval-required" and not approved["seen"]:
                        approve_event(server, old_sid, run, event)
                        approved["seen"] = True
                events = stream_run(server, old_sid, run, approve_flow, "plugin invoke")
                if not approved["seen"] or events[-1]["detail"].get("outcome") != "completed":
                    fail("plugin v2 approved invocation did not complete")
                outcomes = tool_finished_outcomes(events)
                if len(outcomes) != 1 or outcomes[0].get("status") != "Succeeded" or "hello" not in outcomes[0].get("content", ""):
                    fail("plugin v2 invocation result mismatch")

                revoked = {"seen": False}
                accepted = server.post("/sessions/%s/runs" % old_sid, {"input": "plugin-revoke"}, expected=201)
                run = accepted.get("run")
                def revoke_flow(event):
                    if event["kind"] == "approval-required" and not revoked["seen"]:
                        inventory = server.post("/plugins", {"action": "disable", "id": "echo"}, expected=200)
                        if inventory["items"][0].get("enabled") is not False:
                            fail("plugin v2 disable failed")
                        revoked["seen"] = True
                events = stream_run(server, old_sid, run, revoke_flow, "plugin revoke")
                if not revoked["seen"]:
                    fail("plugin v2 revocation was not exercised")
                if any(event["kind"] == "tool-started" for event in events):
                    fail("revoked plugin v2 tool was dispatched")
                denied = tool_finished_outcomes(events)
                if len(denied) != 1 or (
                    denied[0].get("status") != "Denied"
                    or denied[0].get("effect") != "NotStarted"
                    or denied[0].get("evidence") != "HostObserved"
                ):
                    fail("revoked plugin v2 tool was not denied before execution")
                if events[-1]["detail"].get("outcome") != "completed":
                    fail("plugin v2 revocation run did not complete")

                if server.post("/plugins", {"action": "remove", "id": "echo"}, expected=200).get("items") != []:
                    fail("plugin v2 removal failed")
                new_sid = server.post(
                    "/sessions",
                    {"project": "default", "provider": "mock", "model": "m"},
                    expected=201,
                ).get("session")
                for sid in (old_sid, new_sid):
                    before = len(provider.requests)
                    accepted = server.post("/sessions/%s/runs" % sid, {"input": "plugin-stale"}, expected=201)
                    events = stream_run(server, sid, accepted.get("run"), label="plugin stale")
                    if any(event["kind"] == "approval-required" for event in events):
                        fail("removed plugin v2 requested approval")
                    if any(event["kind"] == "tool-started" for event in events):
                        fail("removed plugin v2 tool was dispatched")
                    denied = tool_finished_outcomes(events)
                    if len(denied) != 1 or denied[0].get("status") != "Denied" or denied[0].get("effect") != "NotStarted":
                        fail("removed plugin v2 tool was not denied")
                    if not any(
                        "plugin-stale" in json.dumps(item)
                        for item in provider.requests[before:]
                    ):
                        fail("plugin stale run did not reach provider")
                    if sid == new_sid:
                        for request in provider.requests[before:]:
                            tools = request.get("tools")
                            if isinstance(tools, list):
                                names = [entry.get("function", {}).get("name") for entry in tools if isinstance(entry, dict)]
                                if "plugin_echo_echo" in names:
                                    fail("removed plugin v2 tool remained advertised to a new session")
            finally:
                server.close()
        finally:
            stop_provider(provider)


def run_limits(binary, digest):
    fixture = load_fixture("limits")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            [
                "--tools",
                "real",
                "--strict-tools",
                "--tools-root",
                str(workspace),
                "--session-store",
                str(root / "sessions"),
            ],
            digest=digest,
            refuse_without_auth=True,
        )
        try:
            peer = server.traces["limit-peer"]
            events = peer.wait(
                lambda items: any(event.get("event") == "ready" for event in items),
                timeout=10.0,
                label="limits peer",
            )
            check_trace_isolation(events, fixture)
            binding = fixture["bindings"][0]
            if len(binding["capabilities"]) != 15 or len(binding["optional"]) != 32:
                fail("limits fixture does not exercise both offered capability bounds")
            ready = next(event for event in events if event.get("event") == "ready")
            granted = set(ready.get("granted", []))
            supported = set(ready.get("supported", []))
            required = set(binding["capabilities"])
            if granted != required or supported != required:
                fail("limits fixture granted or supported capability set mismatch")
            if granted.intersection(binding["optional"]):
                fail("limits fixture granted an unrequested optional capability")
            if server.process.poll() is not None:
                fail("dedicated server exited while negotiating the largest controller offer")
        finally:
            server.close()


def run_runtime(binary, digest):
    fixture = load_fixture("runtime")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        provider = http.server.ThreadingHTTPServer(("127.0.0.1", 0), MockProvider)
        provider.requests = []
        thread = threading.Thread(target=provider.serve_forever, daemon=True)
        thread.start()
        try:
            config = root / "config.json"
            config.write_text(
                json.dumps(
                    {
                        "revision": 2,
                        "favourites": [],
                        "recent": [],
                        "providers": [{
                            "id": "mock",
                            "display_name": "Mock",
                            "adapter": "direct",
                            "protocol": "chat_completions",
                            "endpoint": "http://127.0.0.1:%d/v1" % provider.server_port,
                            "credential": {"env": "TEST_PROVIDER"},
                            "default_model": "mock-model",
                        }],
                        "models": [{"id": "m", "provider": "mock", "name": "mock-model"}],
                    }
                ),
                encoding="utf-8",
            )
            env_extra = {"TEST_PROVIDER": secrets.token_hex(32)}
            server_args = [
                "--config", str(config),
                "--tools", "real",
                "--strict-tools",
                "--tools-root", str(workspace),
                "--session-store", str(root / "sessions"),
            ]
            server = Server(
                binary,
                root,
                fixture,
                server_args,
                digest=digest,
                env_extra=env_extra,
                refuse_without_auth=True,
            )
            try:
                controller = server.traces["client"]
                controller.wait(lambda events: any(event.get("event") == "complete" for event in events), timeout=25.0, label="controller")
                controller_events = controller.events()
                check_trace_isolation(controller_events, fixture)
                advisor = server.traces["advisor"]
                advisor_events = advisor.wait(
                    lambda events: {"profile.constraints.v1", "context.contribute.v1", "context.read.v1", "skill.contribute.v1", "review.result.v1"}.issubset(
                        {event.get("op") for event in events if event.get("event") == "callback"}
                    ),
                    timeout=5.0,
                    label="composition",
                )
                check_trace_isolation(advisor_events, fixture)
                if len(provider.requests) != 1:
                    fail("loopback provider request count mismatch")
                for path, expected in [("/health", 200), ("/extensions/v1/sessions", 404), ("/sessions", 401)]:
                    actual = server.raw_status("GET", path, auth=False)
                    if actual != expected:
                        fail("dedicated server route isolation mismatch")
            finally:
                server.close()
        finally:
            provider.shutdown()
            provider.server_close()


def run_tracked(binary, digest, fixture_name):
    fixture = load_fixture(fixture_name)
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            if session.get("execution") != {"backend": "external", "backend_id": "private", "permission_mode": None}:
                fail("tracked session execution report mismatch")
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "write"}, expected=201)
            run = accepted.get("run")
            conn, response = server.open_events(sid, run)
            try:
                completed_sse(response.read(), "tracked run", run)
            finally:
                conn.close()
            provider_events = server.traces["provider-peer"].events()
            check_trace_isolation(provider_events, fixture)
            if not any(event.get("action") == "open" for event in provider_events if event.get("event") == "callback"):
                fail("provider callback did not run")
            approval_events = server.traces["approval-peer"].events()
            check_trace_isolation(approval_events, fixture)
            decision = [event for event in approval_events if event.get("event") == "callback" and event.get("decision")]
            expected_decision = "deny" if fixture_name == "tracked-deny" else "allow"
            if not decision or decision[0].get("decision") != expected_decision:
                fail("approval callback disposition mismatch")
            backend = server.traces["backend-peer"]
            backend_events = backend.events()
            check_trace_isolation(backend_events, fixture)
            actions = [event.get("action") for event in backend_events if event.get("event") == "callback"]
            if fixture_name == "tracked-deny":
                if "plan" in actions or "capture" in actions or "apply" in actions:
                    fail("denied write reached the backend")
                return
            if "plan" not in actions or "capture" not in actions:
                fail("tracked write did not capture")
            if fixture_name == "tracked-bad-ack":
                if "apply" in actions:
                    fail("invalid capture acknowledgement reached apply")
                if (workspace / "note").exists():
                    fail("tracked write created a workspace file")
                return
            apply_events = [event for event in backend_events if event.get("event") == "callback" and event.get("action") == "apply"]
            if len(apply_events) != 1:
                fail("tracked write did not apply once")
            applied = apply_events[0]
            if applied.get("session") != sid or applied.get("run") != run or applied.get("file") != "note" or applied.get("conflict"):
                fail("apply callback evidence mismatch")
            restore = {
                "session": sid,
                "run": run,
                "call": applied.get("call"),
                "file": "note",
                "checkpoint": applied.get("checkpoint"),
            }
            path = "/peer/operator/restore"
            server.post(path, restore, expected=401, auth=False)
            server.post(path, dict(restore, file="other"), expected=403)
            server.post(path, restore, expected=409)
            server.post(path, restore, expected=200)
            server.post(path, restore, expected=409)
            if (workspace / "note").exists():
                fail("operator restore modified the workspace")
            restores = [
                event
                for event in backend.events()
                if event.get("event") == "callback" and event.get("action") == "restore"
            ]
            if len(restores) < 2 or restores[0].get("conflict") is not True or restores[1].get("conflict") is not False:
                fail("operator restore conflict sequence mismatch")
        finally:
            server.close()


def run_approval_mixed(binary, digest):
    fixture = load_fixture("approval-allow-deny")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "write twice"}, expected=201)
            run = accepted.get("run")
            conn, response = server.open_events(sid, run)
            try:
                sse_events = completed_sse(response.read(), "approval allow/deny run", run)
            finally:
                conn.close()
            started = [event["detail"] for event in sse_events if event["kind"] == "tool-started"]
            finished = [event["detail"] for event in sse_events if event["kind"] == "tool-finished"]
            if len(started) != 1 or started[0].get("tool") != "host_write":
                fail("allowed write did not start exactly once")
            if len(finished) != 2:
                fail("approval allow/deny run did not report two tool outcomes")
            first_outcome = finished[0].get("outcome", {})
            second_outcome = finished[1].get("outcome", {})
            if (
                first_outcome.get("status") != "Succeeded"
                or first_outcome.get("effect") != "KnownApplied"
                or second_outcome.get("status") != "Denied"
                or second_outcome.get("effect") != "NotStarted"
                or second_outcome.get("evidence") != "HostObserved"
            ):
                fail("approval allow/deny tool outcomes mismatch")
            if started[0].get("call") != finished[0].get("call") or finished[0].get("call") == finished[1].get("call"):
                fail("approval tool call correlation mismatch")
            provider = server.traces["provider-peer"]
            provider_events = provider.wait(
                lambda items: len(
                    [event for event in items if event.get("event") == "callback" and event.get("action") == "open"]
                ) == 3,
                timeout=5.0,
                label="provider",
            )
            check_trace_isolation(provider_events, fixture)
            opens = [
                event.get("turn")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "open"
            ]
            closes = [
                event.get("stream")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "close"
            ]
            if opens != [1, 2, 3] or closes != ["stream-1", "stream-2", "stream-3"]:
                fail("provider turn or close sequence mismatch")
            approval_events = server.traces["approval-peer"].events()
            check_trace_isolation(approval_events, fixture)
            approval_callbacks = [event for event in approval_events if event.get("event") == "callback"]
            if [
                (event.get("action"), event.get("decision")) for event in approval_callbacks
            ] != [("decide", "allow"), ("decide", "deny")]:
                fail("approval allow/deny decision sequence mismatch")
            if any(event.get("event") in ("cancel", "disconnect") for event in approval_events):
                fail("approval allow/deny run observed an unexpected transport fault")
            backend = server.traces["backend-peer"]
            backend_events = backend.wait(
                lambda items: len([event for event in items if event.get("event") == "callback"]) == 3,
                timeout=5.0,
                label="backend",
            )
            check_trace_isolation(backend_events, fixture)
            callbacks = [event for event in backend_events if event.get("event") == "callback"]
            if [event.get("action") for event in callbacks] != ["plan", "capture", "apply"]:
                fail("allowed write did not execute exactly once")
            if any(
                event.get("file") != "first" or event.get("session") != sid or event.get("run") != run
                for event in callbacks
            ):
                fail("approval write binding mismatch")
            if len({event.get("call") for event in callbacks}) != 1 or callbacks[0].get("call") != finished[0].get("call"):
                fail("backend callback call correlation mismatch")
            if callbacks[1].get("checkpoint") != callbacks[2].get("checkpoint"):
                fail("backend checkpoint correlation mismatch")
            if callbacks[2].get("conflict") is not False:
                fail("allowed write reported a conflict")
            if (workspace / "first").exists() or (workspace / "second").exists():
                fail("approval writes modified the workspace")
        finally:
            server.close()


def run_approval_failure(binary, digest, fixture_name):
    fixture = load_fixture(fixture_name)
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "write once"}, expected=201)
            run = accepted.get("run")
            conn, response = server.open_events(sid, run)
            try:
                sse_events = completed_sse(response.read(), "approval failure run", run)
            finally:
                conn.close()
            if any(event["kind"] == "tool-started" for event in sse_events):
                fail("failed approval started tool execution")
            finished = [event["detail"] for event in sse_events if event["kind"] == "tool-finished"]
            if len(finished) != 1:
                fail("failed approval did not report one denied tool outcome")
            outcome = finished[0].get("outcome", {})
            if (
                outcome.get("status") != "Denied"
                or outcome.get("effect") != "NotStarted"
                or outcome.get("evidence") != "HostObserved"
            ):
                fail("failed approval tool outcome was not denied before execution")
            provider = server.traces["provider-peer"]
            provider_events = provider.wait(
                lambda items: len(
                    [event for event in items if event.get("event") == "callback" and event.get("action") == "open"]
                ) == 2,
                timeout=5.0,
                label="provider",
            )
            check_trace_isolation(provider_events, fixture)
            opens = [
                event.get("turn")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "open"
            ]
            closes = [
                event.get("stream")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "close"
            ]
            if opens != [1, 2] or closes != ["stream-1", "stream-2"]:
                fail("provider retried or failed to close after approval denial")
            expected = {
                "approval-timeout": {"action": "timeout", "mode": "timeout", "cancel": True, "disconnect": False},
                "approval-malformed": {"action": "malformed", "mode": "malformed", "cancel": False, "disconnect": False},
                "approval-disconnect": {"action": "disconnect", "mode": "disconnect", "cancel": False, "disconnect": True},
            }[fixture_name]
            approval = server.traces["approval-peer"]

            def expected_trace(events):
                callbacks = [event for event in events if event.get("event") == "callback"]
                if len(callbacks) != 1:
                    return False
                if callbacks[0].get("action") != expected["action"] or callbacks[0].get("mode") != expected["mode"]:
                    return False
                if expected["cancel"]:
                    cancels = [event for event in events if event.get("event") == "cancel"]
                    return len(cancels) == 1 and cancels[0].get("id") == callbacks[0].get("id")
                return True

            approval_events = approval.wait(expected_trace, timeout=5.0, label="approval")
            check_trace_isolation(approval_events, fixture)
            callbacks = [event for event in approval_events if event.get("event") == "callback"]
            if len(callbacks) != 1:
                fail("failed approval retried or changed its callback count")
            cancels = [event for event in approval_events if event.get("event") == "cancel"]
            if expected["cancel"]:
                if len(cancels) != 1 or cancels[0].get("id") != callbacks[0].get("id"):
                    fail("approval timeout was not paired with one cancellation")
            elif cancels:
                fail("approval failure observed an unexpected cancellation")
            disconnects = [event for event in approval_events if event.get("event") == "disconnect"]
            if expected["disconnect"]:
                if len(disconnects) != 1 or disconnects[0].get("id") != callbacks[0].get("id"):
                    fail("approval disconnect was not recorded once")
            elif disconnects:
                fail("approval failure observed an unexpected disconnect")
            backend_events = server.traces["backend-peer"].events()
            check_trace_isolation(backend_events, fixture)
            if any(event.get("event") == "callback" for event in backend_events):
                fail("failed approval reached external execution")
            if (workspace / "note").exists():
                fail("failed approval modified the workspace")
            server.wait_decision(
                {
                    "approval-timeout": "expired",
                    "approval-malformed": "malformed-reply",
                    "approval-disconnect": "disconnected",
                }[fixture_name],
                timeout=5.0,
            )
        finally:
            server.close()


def run_approval_revoked(binary, digest):
    fixture = load_fixture("approval-revoked")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "write once"}, expected=201)
            run = accepted.get("run")
            conn, response = server.open_events(sid, run)
            try:
                approval = server.traces["approval-peer"]
                approval_events = approval.wait(
                    lambda items: len(
                        [
                            event
                            for event in items
                            if event.get("event") == "callback" and event.get("action") == "timeout"
                        ]
                    )
                    == 1,
                    timeout=4.0,
                    label="approval callback",
                )
                target = {
                    "principal": "approval-peer",
                    "installation": "2222222222222222222222222222222222222222222222222222222222222222",
                }
                path = "/peer/operator/revoke"
                server.post(path, target, expected=401, auth=False)
                server.post(
                    path,
                    dict(target, installation="0" * 64),
                    expected=403,
                )
                if server.post(path, target, expected=200) != {"revoked": True}:
                    fail("approval revocation receipt mismatch")
                server.post(path, target, expected=409)
                sse_events = completed_sse(response.read(), "approval revoked run", run)
            finally:
                conn.close()
            if any(event["kind"] == "tool-started" for event in sse_events):
                fail("revoked approval started tool execution")
            finished = [event["detail"] for event in sse_events if event["kind"] == "tool-finished"]
            if len(finished) != 1:
                fail("revoked approval did not report one denied tool outcome")
            outcome = finished[0].get("outcome", {})
            if (
                outcome.get("status") != "Denied"
                or outcome.get("effect") != "NotStarted"
                or outcome.get("evidence") != "HostObserved"
            ):
                fail("revoked approval tool outcome was not denied before execution")
            if (workspace / "note").exists():
                fail("revoked approval modified the workspace")
            server.wait_decision("provider-revoked", timeout=5.0)

            def denied_after_revocation(target_session, label):
                before = len(server.decision_lines("not-delegated"))
                accepted = server.post(
                    "/sessions/%s/runs" % target_session,
                    {"input": "write again"},
                    expected=201,
                )
                next_run = accepted.get("run")
                conn, response = server.open_events(target_session, next_run)
                try:
                    next_events = completed_sse(response.read(), label, next_run)
                finally:
                    conn.close()
                if any(event["kind"] == "tool-started" for event in next_events):
                    fail(label + " started tool execution")
                settled = [event["detail"] for event in next_events if event["kind"] == "tool-finished"]
                if len(settled) != 1:
                    fail(label + " did not report one denied tool outcome")
                outcome = settled[0].get("outcome", {})
                if (
                    outcome.get("status") != "Denied"
                    or outcome.get("effect") != "NotStarted"
                    or outcome.get("evidence") != "HostObserved"
                ):
                    fail(label + " did not deny before execution")
                server.wait_decision("not-delegated", minimum=before + 1, timeout=5.0)

            denied_after_revocation(sid, "approval revoked existing session")
            second = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            denied_after_revocation(second.get("session"), "approval revoked new session")

            provider = server.traces["provider-peer"]
            provider_events = provider.wait(
                lambda items: len(
                    [event for event in items if event.get("event") == "callback" and event.get("action") == "open"]
                )
                == 6,
                timeout=5.0,
                label="provider",
            )
            check_trace_isolation(provider_events, fixture)
            opens = [
                event.get("turn")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "open"
            ]
            closes = [
                event.get("stream")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "close"
            ]
            if opens != [1, 2, 3, 4, 5, 6] or closes != ["stream-%d" % index for index in range(1, 7)]:
                fail("revoked approval provider turn or close sequence mismatch")
            approval_events = approval.events()
            check_trace_isolation(approval_events, fixture)
            callbacks = [event for event in approval_events if event.get("event") == "callback"]
            if len(callbacks) != 1 or callbacks[0].get("action") != "timeout":
                fail("revoked approval callback count mismatch")
            if any(event.get("event") == "cancel" for event in approval_events):
                fail("revoked approval emitted a cancellation instead of revocation")
            backend_events = server.traces["backend-peer"].events()
            check_trace_isolation(backend_events, fixture)
            if any(event.get("event") == "callback" for event in backend_events):
                fail("revoked approval reached external execution")
            if (workspace / "note").exists():
                fail("revoked approval modified the workspace")
        finally:
            server.close()


def run_composition_revoked(binary, digest):
    fixture = load_fixture("composition-revoked")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            def run_once(target_session, input_text, label):
                accepted = server.post(
                    "/sessions/%s/runs" % target_session,
                    {"input": input_text},
                    expected=201,
                )
                run = accepted.get("run")
                conn, response = server.open_events(target_session, run)
                try:
                    events = parse_sse(response.read(), label, run)
                finally:
                    conn.close()
                if any(event["kind"] == "approval-required" for event in events):
                    fail(label + " emitted an approval prompt")
                return events

            first = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            first_events = run_once(first.get("session"), "first", "composition first run")
            if first_events[-1]["detail"].get("outcome") != "completed":
                fail("composition first run did not complete")
            review = server.traces["review-peer"]
            review_events = review.wait(
                lambda items: len(
                    [event for event in items if event.get("event") == "callback" and event.get("op") == "review.result.v1"]
                )
                == 1,
                timeout=5.0,
                label="review",
            )
            check_trace_isolation(review_events, fixture)
            server.post(
                "/peer/operator/revoke",
                {
                    "principal": "review-peer",
                    "installation": "5555555555555555555555555555555555555555555555555555555555555555",
                },
                expected=200,
            )
            following = [("composition existing session", first.get("session"))]
            second = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            following.append(("composition new session", second.get("session")))
            for label, sid in following:
                events = run_once(sid, "after revoke", label)
                terminal = events[-1]["detail"]
                if terminal.get("outcome") != "refused" or terminal.get("error") is not None:
                    fail(label + " did not refuse without its required review gate")
            provider = server.traces["provider-peer"]
            provider_events = provider.wait(
                lambda items: len(
                    [event for event in items if event.get("event") == "callback" and event.get("action") == "open"]
                )
                == 3,
                timeout=5.0,
                label="provider",
            )
            check_trace_isolation(provider_events, fixture)
            if [
                event.get("turn")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "open"
            ] != [1, 2, 3]:
                fail("composition revoked provider turn sequence mismatch")
            if [
                event.get("stream")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "close"
            ] != ["stream-1", "stream-2", "stream-3"]:
                fail("composition revoked provider close sequence mismatch")
            review_events = review.events()
            check_trace_isolation(review_events, fixture)
            if len([event for event in review_events if event.get("event") == "callback"]) != 1:
                fail("composition review callback ran after revocation")
        finally:
            server.close()


def check_tools_run(server, fixture, workspace):
    session = server.post(
        "/sessions",
        {"project": "default", "provider": "broker", "model": "m"},
        expected=201,
    )
    execution = session.get("execution")
    if execution != {"backend": "external", "backend_id": "reference", "permission_mode": None}:
        fail("dynamic tool session execution report mismatch")
    sid = session.get("session")
    accepted = server.post("/sessions/%s/runs" % sid, {"input": "read"}, expected=201)
    run = accepted.get("run")
    conn, response = server.open_events(sid, run)
    try:
        completed_sse(response.read(), "tool run", run)
    finally:
        conn.close()
    provider_events = server.traces["provider-peer"].events()
    check_trace_isolation(provider_events, fixture)
    if not any(event.get("action") == "open" for event in provider_events if event.get("event") == "callback"):
        fail("provider callback did not run")
    tools_events = server.traces["tools-peer"].events()
    check_trace_isolation(tools_events, fixture)
    actions = [event.get("action") for event in tools_events if event.get("event") == "callback"]
    if actions != ["open", "pull", "pull", "close"]:
        fail("tool pull callback sequence mismatch")
    if any(event.get("event") == "callback" and event.get("status") == "failed" for event in tools_events):
        fail("tool callback failed")


def run_tools(binary, digest):
    fixture = load_fixture("tools")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            check_tools_run(server, fixture, workspace)
        finally:
            server.close()


def create_trusted_bundle(root, marker_line=None):
    root.mkdir(mode=0o700)
    root.chmod(0o700)
    host_directory = root / "host"
    host_directory.mkdir(mode=0o700)
    host_directory.chmod(0o700)
    data = PEER_SOURCE.read_bytes()
    if marker_line is not None:
        first, separator, remainder = data.partition(b"\n")
        if not separator:
            fail("reference peer source is invalid")
        data = first + b"\n" + marker_line.encode("utf-8") + b"\n" + remainder
    entry = host_directory / "reference-host"
    entry.write_bytes(data)
    entry.chmod(0o600)
    manifest = root / launcher.MANIFEST_NAME
    manifest.write_text(
        json.dumps(
            {"v": 1, "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data)},
            sort_keys=True,
        )
        + "\n",
        encoding="utf-8",
    )
    manifest.chmod(0o600)
    return entry


def create_decoy_host(directory, name, marker):
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    directory.chmod(0o700)
    path = directory / name
    path.write_text(
        "#!%s -I\nfrom pathlib import Path\nPath(%r).write_text('ran', encoding='utf-8')\nraise SystemExit(1)\n"
        % (sys.executable, str(marker)),
        encoding="utf-8",
    )
    path.chmod(0o700)


def run_bundled_host(binary, digest):
    fixture = load_fixture("tools")
    marker_line = "# reference-host trusted bundle fixture provenance marker"
    if marker_line in PEER_SOURCE.read_text(encoding="utf-8"):
        fail("bundle provenance marker collides with repository source")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        bundle_root = root / "trusted-bundle"
        bundle_entry = create_trusted_bundle(bundle_root, marker_line)
        bundled = launcher.discover(bundle_root)
        if bundled is None or bundled.path != bundle_entry:
            fail("explicit trusted bundle host was not discovered")
        if bundled.sha256 != hashlib.sha256(bundle_entry.read_bytes()).hexdigest():
            fail("explicit trusted bundle host digest mismatch")
        if marker_line not in bundled.text:
            fail("trusted bundle provenance marker is missing")
        marker = root / "decoy-ran"
        decoy_path = root / "decoy-bin"
        create_decoy_host(workspace, "reference_host.py", marker)
        create_decoy_host(workspace / "host", "reference-host", marker)
        create_decoy_host(decoy_path, "reference-host", marker)
        create_decoy_host(decoy_path, "reference_host.py", marker)
        (workspace / launcher.MANIFEST_NAME).write_text(
            json.dumps({"v": 1, "sha256": "0" * 64, "bytes": 1}),
            encoding="utf-8",
        )
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "strict", "--tools-root", str(workspace)],
            digest=digest,
            bundle_root=bundle_root,
            env_extra={"PATH": str(decoy_path)},
        )
        try:
            if server.bundle is None or server.bundle.sha256 != bundled.sha256:
                fail("server did not use the explicit bundled host")
            if not server.peer_mode:
                fail("explicit bundled host did not enable peer mode")
            for index, binding in enumerate(fixture["bindings"], 1):
                peer = root / "peers" / ("%02d-%s" % (index, binding["principal"])) / "peer"
                expected_source = "#!%s -I\n%s" % (
                    sys.executable,
                    bundled.text.partition("\n")[2],
                )
                staged = peer.read_text(encoding="utf-8") if peer.is_file() else ""
                if staged != expected_source or marker_line not in staged:
                    fail("staged peer did not come from the trusted bundle")
                if workspace in peer.parents:
                    fail("staged peer was placed inside the project")
            check_tools_run(server, fixture, workspace)
            if marker.exists():
                fail("bundle launch executed a workspace or PATH decoy host")
        finally:
            server.close()


def run_no_peer(binary, digest):
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        empty_bundle = root / "empty-bundle"
        empty_bundle.mkdir(mode=0o700)
        empty_bundle.chmod(0o700)
        if launcher.discover(empty_bundle) is not None:
            fail("empty trusted bundle reported an installed host")
        marker = root / "decoy-ran"
        decoy_path = root / "decoy-bin"
        create_decoy_host(workspace, "reference_host.py", marker)
        create_decoy_host(workspace / "host", "reference-host", marker)
        create_decoy_host(decoy_path, "reference-host", marker)
        create_decoy_host(decoy_path, "reference_host.py", marker)
        implicit_bundle = workspace / "implicit-bundle"
        implicit_entry = create_trusted_bundle(implicit_bundle)
        implicit_source = implicit_entry.read_bytes()
        provider = http.server.ThreadingHTTPServer(("127.0.0.1", 0), MockProvider)
        provider.requests = []
        thread = threading.Thread(target=provider.serve_forever, daemon=True)
        thread.start()
        try:
            config = root / "config.json"
            config.write_text(
                json.dumps(
                    {
                        "revision": 2,
                        "favourites": [],
                        "recent": [],
                        "providers": [{
                            "id": "mock",
                            "display_name": "Mock",
                            "adapter": "direct",
                            "protocol": "chat_completions",
                            "endpoint": "http://127.0.0.1:%d/v1" % provider.server_port,
                            "credential": {"env": "TEST_PROVIDER"},
                            "default_model": "mock-model",
                        }],
                        "models": [{"id": "m", "provider": "mock", "name": "mock-model"}],
                    }
                ),
                encoding="utf-8",
            )
            server = Server(
                binary,
                root,
                None,
                [
                    "--config", str(config),
                    "--tools", "real",
                    "--strict-tools",
                    "--tools-root", str(workspace),
                    "--session-store", str(root / "sessions"),
                ],
                digest=digest,
                bundle_root=empty_bundle,
                env_extra={"TEST_PROVIDER": secrets.token_hex(32), "PATH": str(decoy_path)},
            )
            try:
                if server.peer_mode or server.traces:
                    fail("no-peer Core started a peer binding")
                if any(argument == "--peer-runtime" for argument in server.args):
                    fail("no-peer Core received a runtime peer launch document")
                for path, expected in [("/health", 200), ("/sessions", 401)]:
                    actual = server.raw_status("GET", path, auth=False)
                    if actual != expected:
                        fail("no-peer Core route isolation mismatch")
                session = server.post(
                    "/sessions",
                    {"project": "default", "provider": "mock", "model": "m"},
                    expected=201,
                )
                sid = session.get("session")
                accepted = server.post("/sessions/%s/runs" % sid, {"input": "test message"}, expected=201)
                run = accepted.get("run")
                conn, response = server.open_events(sid, run)
                try:
                    completed_sse(response.read(), "no-peer run", run)
                finally:
                    conn.close()
                if len(provider.requests) != 1:
                    fail("no-peer Core did not complete an independent model run")
                if marker.exists():
                    fail("no-peer Core executed a workspace or PATH decoy host")
                if implicit_entry.read_bytes() != implicit_source:
                    fail("no-peer Core modified an unselected workspace bundle")
            finally:
                server.close()
        finally:
            provider.shutdown()
            provider.server_close()


def run_unrestricted_env(binary, digest):
    fixture = load_fixture("unrestricted-env")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "unrestricted", "--tools-root", str(workspace)],
            digest=digest,
            env_extra={"TEST_INHERITED": "native-env-marker"},
        )
        try:
            session = server.post(
                "/sessions", {"project": "default", "provider": "broker", "model": "m"}, expected=201
            )
            if session.get("execution") != {"backend": "local", "permission_mode": "unrestricted"}:
                fail("unrestricted session execution report mismatch")
            sid = session["session"]
            run = server.post("/sessions/%s/runs" % sid, {"input": "check environment"}, expected=201)["run"]
            events = stream_run(server, sid, run, label="unrestricted environment")
            outcomes = tool_finished_outcomes(events)
            if (len(outcomes) != 1 or outcomes[0].get("status") != "Succeeded"
                    or outcomes[0].get("content") != "native-env-marker"):
                fail("native command inherited the operator variable or lost the benign variable")
            if any(event["kind"] == "approval-required" for event in events):
                fail("unrestricted command required approval")
            if events[-1]["detail"].get("outcome") != "completed":
                fail("unrestricted provider did not receive the native command result")
            check_trace_isolation(server.traces["provider-peer"].events(), fixture)
        finally:
            server.close()


def run_transfer(binary, digest):
    fixture = load_fixture("transfer")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        workspace = root / "project"
        workspace.mkdir(mode=0o700)
        server = Server(
            binary,
            root,
            fixture,
            ["--tools", "real", "--permission-mode", "development", "--tools-root", str(workspace)],
            digest=digest,
        )
        try:
            session = server.post(
                "/sessions",
                {"project": "default", "provider": "broker", "model": "m"},
                expected=201,
            )
            if session.get("execution") != {"backend": "local", "permission_mode": "development"}:
                fail("transfer session execution report mismatch")
            sid = session.get("session")
            accepted = server.post("/sessions/%s/runs" % sid, {"input": "write"}, expected=201)
            run = accepted.get("run")
            conn, response = server.open_events(sid, run)
            call = None
            stream = bytearray()
            try:
                for line in response:
                    stream.extend(line)
                    if not line.startswith(b"data: "):
                        continue
                    try:
                        event = json.loads(line[6:])
                    except (TypeError, ValueError):
                        fail("transfer SSE data is malformed")
                    if isinstance(event, dict) and event.get("kind") == "tool-started":
                        call = event.get("detail", {}).get("call")
                        break
                if call is None:
                    fail("foreground command did not start")
                deadline = time.monotonic() + 4.0
                while not (workspace / "launches").exists() and time.monotonic() < deadline:
                    time.sleep(0.01)
                if not (workspace / "launches").exists():
                    fail("foreground command did not launch")
                if sys.platform.startswith("linux"):
                    owned = workspace / "owned"
                    deadline = time.monotonic() + 4.0
                    while not owned.is_file() and time.monotonic() < deadline:
                        time.sleep(0.01)
                    if not owned.is_file():
                        fail("foreground command did not retain its fd marker")
                transfer = {"session": sid, "run": run, "call": call}
                path = "/peer/operator/transfer"
                server.post(path, transfer, expected=401, auth=False)
                server.post(path, dict(transfer, call="foreign"), expected=409)
                receipt = server.post(path, transfer, expected=200)
                if receipt.get("started") is not True:
                    fail("foreground transfer receipt mismatch")
                if server.post(path, transfer, expected=200) != receipt:
                    fail("foreground transfer replay changed its receipt")
                server.post("/sessions/%s/tasks/%s/stop" % (sid, receipt.get("task_id")), {}, expected=200)
                stream.extend(response.read())
            finally:
                conn.close()
            sse_events = completed_sse(bytes(stream), "transfer run", run)
            started = [event["detail"] for event in sse_events if event["kind"] == "tool-started"]
            if len(started) != 1 or started[0].get("call") != call or started[0].get("tool") != "host_exec":
                fail("foreground command start correlation mismatch")
            launches = (workspace / "launches").read_text(encoding="utf-8").splitlines()
            if len(launches) != 1:
                fail("foreground command was launched more than once")
            if sys.platform.startswith("linux"):
                owned = workspace / "owned"
                deadline = time.monotonic() + 5.0
                owners = []
                while time.monotonic() < deadline:
                    owners = [
                        fd for fd in Path("/proc").glob("[0-9]*/fd/9")
                        if fd.is_symlink() and os.path.realpath(fd) == str(owned)
                    ]
                    if not owners:
                        break
                    time.sleep(0.01)
                if owners:
                    fail("transferred foreground task was not reaped")
            else:
                try:
                    pid = int(launches[0].strip())
                except ValueError:
                    fail("foreground command pid was invalid")
                if pid <= 1:
                    fail("foreground command pid was not a safe positive process id")
                deadline = time.monotonic() + 5.0
                alive = True
                while time.monotonic() < deadline:
                    try:
                        os.kill(pid, 0)
                    except ProcessLookupError:
                        alive = False
                        break
                    except PermissionError:
                        alive = True
                    time.sleep(0.01)
                if alive:
                    fail("transferred foreground task was not reaped")
            provider_events = server.traces["provider-peer"].events()
            check_trace_isolation(provider_events, fixture)
            if [
                event.get("turn")
                for event in provider_events
                if event.get("event") == "callback" and event.get("action") == "open"
            ] != [1, 2]:
                fail("transfer provider turn sequence mismatch")
            approval_events = server.traces["approval-peer"].events()
            check_trace_isolation(approval_events, fixture)
            if any(event.get("event") in ("callback", "cancel", "disconnect") for event in approval_events):
                fail("transfer invoked the approval peer unexpectedly")
        finally:
            server.close()


def main(argv):
    usage = "usage: python3 -B extensions/reference-host/host.py BINARY [--digest SHA256] [--transfer] [--failures]\n"
    if len(argv) < 2:
        sys.stderr.write(usage)
        return 2
    binary = Path(argv[1]).resolve(strict=True)
    digest = None
    transfer = False
    failures = False
    index = 2
    while index < len(argv):
        if argv[index] == "--digest" and index + 1 < len(argv) and digest is None:
            digest = argv[index + 1]
            index += 2
        elif argv[index] == "--transfer" and not transfer:
            transfer = True
            index += 1
        elif argv[index] == "--failures" and not failures:
            failures = True
            index += 1
        else:
            sys.stderr.write(usage)
            return 2
    if digest is not None and not DIGEST_PATTERN.fullmatch(digest):
        sys.stderr.write("reference host: digest must be 64 lowercase hex digits\n")
        return 2
    os.umask(0o077)
    scenarios = [
        ("limits", run_limits),
        ("runtime", run_runtime),
        ("memory-rag", run_memory_rag),
        ("auto-review", run_review),
        ("approval-allow-deny", run_approval_mixed),
        ("tools", run_tools),
        ("dynamic-tool", run_dynamic_tool),
        ("provider-execution", run_provider_execution),
        ("unrestricted-env", run_unrestricted_env),
        ("tracked-allow", lambda b, d: run_tracked(b, d, "tracked-allow")),
        ("tracked-deny", lambda b, d: run_tracked(b, d, "tracked-deny")),
        ("tracked-bad-ack", lambda b, d: run_tracked(b, d, "tracked-bad-ack")),
        ("bundled-host", run_bundled_host),
        ("no-peer", run_no_peer),
        ("external-profile", run_external_profile),
        ("built-in-parity", run_builtin_parity),
        ("supervisor", run_supervisor),
        ("multi-agent", run_multi_agent),
        ("plugin-v2", run_plugin_v2),
        ("independent-client", run_independent_client),
    ]
    if failures:
        scenarios.extend([
            ("approval-timeout", lambda b, d: run_approval_failure(b, d, "approval-timeout")),
            ("approval-malformed", lambda b, d: run_approval_failure(b, d, "approval-malformed")),
            ("approval-disconnect", lambda b, d: run_approval_failure(b, d, "approval-disconnect")),
            ("approval-revoked", run_approval_revoked),
            ("composition-revoked", run_composition_revoked),
        ])
    if transfer:
        scenarios.append(("transfer", run_transfer))
    name = "startup"
    try:
        verify_binary(binary, digest)
        for name, scenario in scenarios:
            scenario(binary, digest)
    except (HostError, AssertionError) as error:
        sys.stderr.write("reference host %s failed: %s\n" % (name, error))
        return 1
    except Exception:
        traceback.print_exc()
        return 1
    print("Reference host: runtime, matrix, composition, provider, approval, tool, tracked write, restore, operator, plugin, client and bundle routes PASS", [name for name, _ in scenarios])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
