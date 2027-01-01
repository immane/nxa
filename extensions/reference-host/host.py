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
        env = {"HOME": str(root), "TEST_OPERATOR": self.token}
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
            found = re.search(rb"127\.0\.0\.1:(\d+)", data)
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
            if len((workspace / "launches").read_text(encoding="utf-8").splitlines()) != 1:
                fail("foreground command was launched more than once")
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
        ("approval-allow-deny", run_approval_mixed),
        ("tools", run_tools),
        ("tracked-allow", lambda b, d: run_tracked(b, d, "tracked-allow")),
        ("tracked-deny", lambda b, d: run_tracked(b, d, "tracked-deny")),
        ("tracked-bad-ack", lambda b, d: run_tracked(b, d, "tracked-bad-ack")),
        ("bundled-host", run_bundled_host),
        ("no-peer", run_no_peer),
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
    print("Reference host: runtime, composition, provider, approval, tool, tracked write, restore, operator and bundle routes PASS", [name for name, _ in scenarios])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
