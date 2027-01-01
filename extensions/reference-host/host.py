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


def install_binding(root, fixture, binding, index):
    directory = root / "peers" / ("%02d-%s" % (index, binding["principal"]))
    directory.mkdir(mode=0o700, parents=True, exist_ok=False)
    directory.chmod(0o700)
    if any(character.isspace() for character in sys.executable):
        fail("reference interpreter path cannot be represented in a shebang")
    source = PEER_SOURCE.read_text(encoding="utf-8")
    _, separator, remainder = source.partition("\n")
    if not separator:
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
        result = []
        try:
            text = self.path.read_text(encoding="utf-8")
        except OSError:
            return result
        for line in text.splitlines():
            if not line:
                continue
            try:
                item = json.loads(line, object_pairs_hook=unique_object)
            except (HostError, TypeError, ValueError):
                continue
            if isinstance(item, dict):
                result.append(item)
        return result

    def wait(self, predicate, timeout=20.0, label="reference host trace"):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            events = self.events()
            for event in events:
                if event.get("event") == "error":
                    fail("%s error: %s" % (label, event.get("message", "unknown")))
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


class Server:
    def __init__(self, binary, root, fixture, server_args, digest=None, env_extra=None, refuse_without_auth=False):
        self.binary = binary
        self.root = root
        self.fixture = fixture
        self.token = secrets.token_hex(32)
        self.traces = {}
        bindings = []
        for index, binding in enumerate(fixture["bindings"], 1):
            launch, trace = install_binding(root, fixture, binding, index)
            bindings.append(launch)
            self.traces[binding["principal"]] = TraceLog(trace)
        self.spec = {
            "provider": fixture["provider"],
            "model": fixture["model"],
            "bindings": bindings,
        }
        env = {"HOME": str(root), "TEST_OPERATOR": self.token}
        if env_extra:
            env.update(env_extra)
        self.env = env
        base = [
            str(binary),
            "server",
            "--peer-runtime",
            json.dumps(self.spec, separators=(",", ":")),
            "--port",
            "0",
            *server_args,
        ]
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
            remaining = b""
            try:
                if process.stderr is not None:
                    remaining = process.stderr.read() or b""
                    process.stderr.close()
            except OSError:
                pass
            if process.returncode not in (0, -15):
                sys.stderr.write((self.stderr_seen + remaining).decode("utf-8", "replace"))
        finally:
            self.process = None


def terminal_in_sse(raw):
    return b'"outcome":"completed"' in raw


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
                events = response.read()
            finally:
                conn.close()
            if not terminal_in_sse(events):
                fail("tracked run did not complete")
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
                events = response.read()
            finally:
                conn.close()
            if not terminal_in_sse(events):
                fail("tool run did not complete")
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
            try:
                for line in response:
                    if not line.startswith(b"data:"):
                        continue
                    event = json.loads(line[5:])
                    if event.get("kind") == "tool-started":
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
                events = response.read()
            finally:
                conn.close()
            if not terminal_in_sse(events):
                fail("transfer run did not complete")
            if len((workspace / "launches").read_text(encoding="utf-8").splitlines()) != 1:
                fail("foreground command was launched more than once")
            provider_events = server.traces["provider-peer"].events()
            check_trace_isolation(provider_events, fixture)
            approval_events = server.traces["approval-peer"].events()
            check_trace_isolation(approval_events, fixture)
        finally:
            server.close()


def main(argv):
    if len(argv) < 2:
        sys.stderr.write("usage: python3 -B extensions/reference-host/host.py BINARY [--digest SHA256] [--transfer]\n")
        return 2
    binary = Path(argv[1]).resolve(strict=True)
    digest = None
    transfer = False
    index = 2
    while index < len(argv):
        if argv[index] == "--digest" and index + 1 < len(argv) and digest is None:
            digest = argv[index + 1]
            index += 2
        elif argv[index] == "--transfer" and not transfer:
            transfer = True
            index += 1
        else:
            sys.stderr.write("usage: python3 -B extensions/reference-host/host.py BINARY [--digest SHA256] [--transfer]\n")
            return 2
    if digest is not None and not DIGEST_PATTERN.fullmatch(digest):
        sys.stderr.write("reference host: digest must be 64 lowercase hex digits\n")
        return 2
    os.umask(0o077)
    scenarios = [
        ("runtime", run_runtime),
        ("tools", run_tools),
        ("tracked-allow", lambda b, d: run_tracked(b, d, "tracked-allow")),
        ("tracked-deny", lambda b, d: run_tracked(b, d, "tracked-deny")),
        ("tracked-bad-ack", lambda b, d: run_tracked(b, d, "tracked-bad-ack")),
    ]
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
    print("Reference host: runtime, composition, provider, approval, tool, tracked write, restore and operator routes PASS", [name for name, _ in scenarios])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
