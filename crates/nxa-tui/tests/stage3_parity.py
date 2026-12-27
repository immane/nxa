"""Offline Stage 3 parity, including persistence errors and draft retention.

Runs the same fixtures against the in-process and stdio TUI backends. The
provider is a loopback Chat Completions SSE server; no live service or user
credential is used. Build the two executables together, then run:

    python3 -B crates/nxa-tui/tests/stage3_parity.py target/debug/nxa-tui --compare-backends
    python3 -B crates/nxa-tui/tests/stage3_parity.py target/debug/nxa --multicall
    python3 -B crates/nxa-tui/tests/stage3_parity.py /path/to/libexec/nxa/nxa-tui --installed

The `--multicall` form checks the Stage 4 candidate through `nxa tui`; it does
not require or resolve a sibling Headless executable. `--installed` exercises
the installed TUI with its paired Headless executable and no backend override.
"""

import fcntl
import http.server
import json
import os
from contextlib import contextmanager
from pathlib import Path
import pty
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools" / "perf"))
from readiness import ProbeScreen


def stop_target(proc):
    if proc.poll() is not None:
        return
    os.killpg(proc.pid, signal.SIGTERM)
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.wait(timeout=5)


def text_sse(text):
    return ("data: " + json.dumps({
        "choices": [{"index": 0, "delta": {"content": text},
                     "finish_reason": "stop"}],
    }) + "\n\ndata: [DONE]\n\n").encode()


def tool_call_sse(call, name, arguments):
    open_event = {"choices": [{"index": 0, "delta": {
        "tool_calls": [{"index": 0, "id": call, "type": "function",
                        "function": {"name": name,
                                     "arguments": json.dumps(arguments)}}]},
        "finish_reason": None}]}
    finish = {"choices": [{"index": 0, "delta": {},
                           "finish_reason": "tool_calls"}]}
    return ("data: " + json.dumps(open_event) + "\n\ndata: "
            + json.dumps(finish) + "\n\ndata: [DONE]\n\n").encode()


def last_user_index(messages):
    for index in range(len(messages) - 1, -1, -1):
        if messages[index].get("role") == "user":
            return index
    return -1


def tool_result_after_last_user(payload):
    messages = payload.get("messages", [])
    start = last_user_index(messages)
    return any(message.get("role") == "tool" for message in messages[start + 1:])


def last_user_text(payload):
    messages = payload.get("messages", [])
    index = last_user_index(messages)
    if index < 0:
        return ""
    content = messages[index].get("content")
    return content if isinstance(content, str) else ""


class Provider(http.server.BaseHTTPRequestHandler):
    stop = None
    sent = None
    requests = None
    finish_save_failure_run = threading.Event()

    def log_message(self, *_args):
        pass

    def do_POST(self):
        try:
            assert self.path == "/v1/chat/completions", self.path
            size = int(self.headers["Content-Length"])
            payload = json.loads(self.rfile.read(size))
            prompt = last_user_text(payload)
            self.requests.append(payload)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            if "approval" in prompt and not tool_result_after_last_user(payload):
                self.wfile.write(tool_call_sse(
                    "fixture-write-1", "host_write",
                    {"path": "approval-note.txt", "content": "stage3-fixture"}))
            elif "approval" in prompt:
                self.wfile.write(text_sse("approval fixture complete"))
            elif prompt == "save failure after acceptance":
                assert self.finish_save_failure_run.wait(20), "save-failure run was not released"
                self.wfile.write(text_sse("save failure fixture complete"))
            elif "model freeze" in prompt and "follow-up" in prompt:
                self.wfile.write(text_sse("freeze fixture complete"))
            elif "model freeze" in prompt:
                for index in range(10000):
                    if self.stop.is_set():
                        break
                    chunk = {"id": "freeze", "object": "chat.completion.chunk",
                             "choices": [{"index": 0, "delta": {
                                 "content": "freeze-%04d " % index},
                                 "finish_reason": None}]}
                    self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
                    self.wfile.flush()
                    self.sent.append(index)
                    self.stop.wait(0.001)
            else:
                self.wfile.write(text_sse("fixture complete"))
        except (BrokenPipeError, ConnectionResetError):
            pass


class Tui:
    def __init__(self, binary, mode, home, workspace, config, *, mapped=True):
        self.master, self.slave = pty.openpty()
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
        self.screen = ProbeScreen(120, 40)
        self.captured = bytearray()
        self.flags = termios.tcgetattr(self.slave)[3] & (termios.ECHO | termios.ICANON)
        prefs = home / "tui.json"
        if mapped:
            prefs.write_text(json.dumps({"revision": 1, "session": {"shared_default_project": str(workspace)}}))
        env = {"HOME": str(home), "XDG_CONFIG_HOME": str(home / "config"),
               "NXA_TUI_CONFIG": str(prefs),
               "XDG_STATE_HOME": str(home / "state"), "XDG_DATA_HOME": str(home / "data"),
               "XDG_CACHE_HOME": str(home / "cache"), "NXA_CONFIG": str(config),
               "TERM": "xterm-256color", "TEST_PROVIDER_KEY": "synthetic",
               "PATH": os.environ.get("PATH", "/usr/bin:/bin")}
        command = [str(Path(binary).resolve())]
        if mode == "multicall":
            command.append("tui")
        elif mode not in ("installed", "bare"):
            command.extend(["--backend", mode])
        if mapped:
            command.extend(["--tools-root", str(workspace)])
        if mode != "bare":
            command.extend(["--strict-tools", "--network", "disabled"])
        self.proc = subprocess.Popen(command, stdin=self.slave, stdout=self.slave,
                                     stderr=self.slave, env=env, cwd=workspace,
                                     start_new_session=True)
        self.closed = False

    def close(self):
        if not self.closed:
            os.close(self.master)
            os.close(self.slave)
            self.closed = True
        if self.proc.poll() is None:
            stop_target(self.proc)

    def row(self, index):
        return "".join(self.screen.cells[index])

    def contains(self, text):
        return self.screen.contains(text)

    def status(self):
        for status in ("finished: Completed", "finished: Cancelled", "finished: Failed",
                       "awaiting approval", "executing tool", "running", "idle"):
            if status in self.row(-1):
                return status
        return "updating"

    def drain(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if not select.select([self.master], [], [], 0.05)[0]:
                continue
            data = os.read(self.master, 65536)
            self.screen.feed(data)
            self.captured.extend(data)
            del self.captured[:-65536]

    def wait(self, predicate, label, timeout=15):
        end = time.monotonic() + timeout
        while not predicate():
            assert self.proc.poll() is None, (label, self.proc.returncode,
                                              self.captured[-2000:])
            assert time.monotonic() < end, (label, self.captured[-4000:])
            self.drain(0.1)

    def write(self, data):
        os.write(self.master, data)

    def normal(self):
        self.write(b"\x1b")
        self.wait(lambda: "Type i / o to edit" in self.row(-3), "normal mode")

    def command(self, text):
        self.normal()
        self.write(b":")
        self.wait(lambda: self.row(-1).startswith(":▊"), "command prompt")
        self.write(text.encode() + b"\r")

    def composer(self):
        if "Type i / o to edit" in self.row(-3):
            self.write(b"i")
            self.wait(lambda: "Type a task or ask a question" in self.row(-3), "composer")
        elif "Type a task or ask a question" not in self.row(-3):
            raise AssertionError(("composer not available", self.row(-3), self.row(-4)))

    def submit(self, text):
        self.composer()
        self.write(text.encode() + b"\r")

    def focus_approval(self):
        self.wait(lambda: self.status() == "awaiting approval", "approval")
        if self.contains("approval unfocused · Tab to focus"):
            self.write(b"\t")
        elif self.contains("approval unfocused · Esc then Tab to focus"):
            self.write(b"\x1b")
            self.wait(lambda: self.contains("approval unfocused · Tab to focus"),
                      "approval focus after park")
            self.write(b"\t")
        self.wait(lambda: self.contains("approval required:"), "approval focused")

    def quit(self):
        self.command("q")
        assert self.proc.wait(timeout=10) == 0, "tui quit failed"
        assert termios.tcgetattr(self.slave)[3] & (termios.ECHO | termios.ICANON) == self.flags


def write_config(home, credential_env="TEST_PROVIDER_KEY"):
    config = home / "config.json"
    config.write_text(json.dumps({
        "revision": 2,
        "providers": [{"id": "p", "display_name": "Fixture", "adapter": "direct",
                       "protocol": "chat_completions",
                       "endpoint": Provider.endpoint,
                       "credential": {"env": credential_env},
                       "default_model": "model-one"}],
        "models": [{"id": "m1", "provider": "p", "name": "model-one"},
                   {"id": "m2", "provider": "p", "name": "model-two"}],
        "favourites": ["m1"], "recent": [],
    }))
    return config


def prepare_home(base, mode):
    home = base / mode
    (home / "config").mkdir(parents=True, mode=0o700)
    for name in ("data", "state", "cache"):
        (home / name).mkdir(mode=0o700)
    workspace = home / "workspace"
    workspace.mkdir(mode=0o700)
    return home, workspace


def history_index(home):
    if sys.platform == "darwin":
        store = home / "Library" / "Application Support" / "nxa" / "sessions"
    else:
        store = home / "state" / "nxa" / "sessions"
    return store / "session-index.json"


@contextmanager
def obstruct_session_bodies(home):
    # An ordinary file where the private store expects its body directory
    # fails even as root, without overwriting any saved history.
    directory = history_index(home).parent / "sessions"
    backup = directory.with_name("sessions-fixture-backup")
    directory.rename(backup)
    try:
        directory.touch(exist_ok=False)
        try:
            yield
        finally:
            directory.unlink()
    finally:
        backup.rename(directory)


def check_save_failure(binary, mode, base):
    label = mode
    home, workspace = prepare_home(base, label + "-save-failure")
    tui = Tui(binary, mode, home, workspace, write_config(home))
    release = Provider.finish_save_failure_run
    release.clear()
    try:
        tui.wait(lambda: tui.contains("composer (fixed)"), "save-failure first frame")
        before = len(Provider.requests)
        draft = "save failure after acceptance"
        tui.submit(draft)
        tui.wait(lambda: tui.status() == "running" and len(Provider.requests) > before,
                 "provider reached after admission")
        assert last_user_text(Provider.requests[before]) == draft
        with obstruct_session_bodies(home):
            release.set()
            tui.wait(lambda: tui.contains("source history save failed"),
                     "terminal notice for failed persistence")
            assert tui.status().startswith("finished: "), tui.row(-1)
            assert not tui.contains("source history saved")
        tui.quit()
        print(label, "accepted run reports failed persistence: PASS")
    finally:
        release.set()
        tui.close()


def check_rejected_draft(binary, mode, base):
    label = mode
    home, workspace = prepare_home(base, label + "-rejected-draft")
    tui = Tui(binary, mode, home, workspace, write_config(home))
    try:
        tui.wait(lambda: tui.contains("composer (fixed)"), "rejection first frame")
        before = len(Provider.requests)
        draft = "retain this rejected draft"
        with obstruct_session_bodies(home):
            tui.submit(draft)
            tui.wait(lambda: tui.contains("submit not accepted (Rejected); draft preserved")
                     and draft in tui.row(-3), "rejected draft still in the composer")
            assert tui.status() == "idle" and "run:no run" in tui.row(0)
            assert len(Provider.requests) == before, "rejected submit reached the provider"
        tui.write(b"\x03")
        tui.wait(lambda: draft not in tui.row(-3), "clear draft")
        tui.quit()
        print(label, "store rejection preserves draft without starting a run: PASS")
    finally:
        tui.close()


def check_main(binary, mode, base):
    label = mode
    home, workspace = prepare_home(base, label)
    config = write_config(home)
    note = workspace / "approval-note.txt"
    first = Tui(binary, mode, home, workspace, config)
    try:
        first.wait(lambda: first.contains("composer (fixed)") and first.contains("m1 @ p"),
                   "first frame")
        first.submit("approval fixture")
        first.wait(lambda: first.status() == "awaiting approval", "approval required", 10)
        assert not note.exists()
        first.command("session new")
        first.wait(lambda: first.contains("sess:s2") and first.status() == "idle",
                   "new slot during approval", 10)
        assert not first.contains("approval required") and not first.contains(
            "approval unfocused"), "approval leaked into another slot"
        first.command("session switch s1")
        first.focus_approval()
        first.write(b"a")
        first.wait(lambda: first.status() == "finished: Completed", "approved run", 15)
        assert note.read_text() == "stage3-fixture", "approved write did not create the expected file"
        print(label, "approval switch/allow once: PASS")
        first.quit()
    finally:
        first.close()

    index = history_index(home)
    for _ in range(100):
        if index.is_file():
            break
        time.sleep(0.05)
    assert index.is_file(), "approved run did not save history"
    document = json.loads(index.read_text())
    if sys.platform in ("darwin", "linux"):
        assert document[0]["revision"] == 6
        sessions = document[1:]
    else:
        sessions = document["sessions"]
    assert len(sessions) == 1, sessions
    session = sessions[0]["session"]
    note.unlink()

    second = Tui(binary, mode, home, workspace, config)
    try:
        second.wait(lambda: second.contains("composer (fixed)"), "restart frame")
        before = len(Provider.requests)
        second.command("session restore " + session)
        second.wait(lambda: second.contains("sess:s2") and second.contains(
            "interrupted calls remain uncertain") and second.status() == "idle",
            "restored session idle", 20)
        assert not note.exists(), "restore replayed the previous write"
        assert len(Provider.requests) == before, "restore called the provider"
        print(label, "restore idle without replay: PASS")

        before = len(Provider.requests)
        second.submit("approval fixture")
        second.wait(lambda: second.status() == "awaiting approval", "restored approval", 10)
        assert len(Provider.requests) > before
        assert not note.exists(), "restored session reused a write grant"
        second.focus_approval()
        second.write(b"d")
        second.wait(lambda: second.status() == "finished: Completed", "denied restored write", 15)
        assert not note.exists(), "denied restored write created a file"
        print(label, "new write after restore still requires approval: PASS")

        second.command("session new")
        second.wait(lambda: second.contains("sess:s3") and second.status() == "idle", "model slot")
        before = len(Provider.requests)
        second.submit("model freeze fixture")
        second.wait(lambda: len(Provider.requests) > before and second.status() == "running",
                    "frozen model request", 10)
        first_model = Provider.requests[before]["model"]
        second.command("model set m2")
        second.wait(lambda: second.contains("model: m2"), "model set m2", 10)
        second.write(b"\x03")
        second.wait(lambda: second.status() == "finished: Cancelled", "cancel frozen model", 10)
        before = len(Provider.requests)
        second.submit("model freeze follow-up")
        second.wait(lambda: len(Provider.requests) > before, "follow-up request", 10)
        second_model = Provider.requests[before]["model"]
        second.wait(lambda: second.status() == "finished: Completed", "follow-up complete", 10)
        assert first_model == "model-one", (first_model, Provider.requests)
        assert second_model == "model-two", (second_model, Provider.requests)
        print(label, "model freeze after acceptance: PASS")

        second.command("session new")
        second.wait(lambda: second.contains("sess:s4") and second.status() == "idle", "plan slot")
        second.composer()
        second.write(b"\t")
        second.wait(lambda: " · plan · " in second.row(-4), "plan mode")
        second.submit("approval fixture")
        second.wait(lambda: second.status() == "finished: Completed", "plan denial complete", 15)
        assert not second.contains("approval required") and not second.contains(
            "approval unfocused"), "Plan asked for approval"
        assert not note.exists(), "plan wrote a file"
        assert second.contains("Denied") or second.contains("read-only"), (
            "Plan denial was not visible")
        print(label, "plan write denial: PASS")
        second.quit()
    finally:
        second.close()


def check_onboarding(binary, mode, root):
    home, workspace = prepare_home(root, mode + "-onboarding")
    config = write_config(home)
    document = json.loads(config.read_text())
    document.update(models=[], favourites=[])
    config.write_text(json.dumps(document))
    before = len(Provider.requests)
    tui = Tui(binary, mode, home, workspace, config)
    try:
        tui.wait(lambda: tui.contains("use saved default"), "first-run setup")
        tui.write(b"\x1b")
        tui.wait(lambda: tui.status() == "idle", "skip onboarding")
        tui.submit("first onboarding task")
        tui.wait(lambda: tui.contains("use saved default"), "reopen for draft")
        tui.write(b"\r")
        tui.wait(lambda: tui.contains("first onboarding task") and tui.contains("model-one"),
                 "draft restored with default model")
        assert len(Provider.requests) == before
        tui.write(b"\r")
        tui.wait(lambda: tui.status() == "finished: Completed", "first task")
        assert Provider.requests[-1]["model"] == "model-one"
        if mode in ("stdio", "multicall", "installed"):
            tools = {tool["function"]["name"]: tool["function"]
                     for tool in Provider.requests[-1]["tools"]}
            assert {"delegate_start", "delegate_await"} <= tools.keys(), tools.keys()
            properties = tools["delegate_start"]["parameters"]["properties"]
            assert "delivery" not in properties and "files" not in properties
        tui.submit("/connect")
        tui.wait(lambda: tui.contains("Connect a provider"), "connect shortcut")
        tui.write(b"\r")
        tui.wait(lambda: tui.contains("API key:"), "masked prompt")
        tui.write(b"synthetic-private-key")
        tui.wait(lambda: tui.contains("••••"), "key masked")
        assert b"synthetic-private-key" not in tui.captured
        tui.write(b"\x1b")
        tui.wait(lambda: tui.contains("Choose"), "back to services")
        tui.write(b"\x1b")
        tui.wait(lambda: tui.status() == "finished: Completed", "cancel")
        assert len(Provider.requests) == before + 1
        tui.quit()
    finally:
        tui.close()
    print(mode, "onboarding, draft and masked key: PASS")


@contextmanager
def provider_fixture():
    server = http.server.HTTPServer(("127.0.0.1", 0), Provider)
    Provider.stop = threading.Event()
    Provider.sent = []
    Provider.requests = []
    Provider.endpoint = "http://127.0.0.1:%d/v1" % server.server_port
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        yield
    finally:
        Provider.stop.set()
        server.shutdown()
        server.server_close()
        worker.join(timeout=5)
        assert not worker.is_alive()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="nxa-stage3-") as directory, provider_fixture():
        root = Path(directory)
        if sys.argv[2:] == ["--multicall"]:
            modes = ["multicall"]
        elif sys.argv[2:] == ["--installed"]:
            modes = ["installed"]
        else:
            modes = ["in-process"]
            if sys.argv[2:] == ["--compare-backends"]:
                modes.append("stdio")
        for mode in modes:
            if mode != "installed":
                check_onboarding(sys.argv[1], mode, root)
            check_main(sys.argv[1], mode, root)
            check_save_failure(sys.argv[1], mode, root)
            check_rejected_draft(sys.argv[1], mode, root)
