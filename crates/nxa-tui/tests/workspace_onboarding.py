"""Exercise interactive project registration and the desktop Server handoff."""

from contextlib import ExitStack, contextmanager
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import select
import socket
import subprocess
import sys
import tempfile
import time

from stage3_parity import (Provider, Tui, history_index, last_user_text, prepare_home,
                           provider_fixture, write_config)


NOTICE = "workspace added to the project catalog"
HANDOFF_DESKTOP = "desktop handoff fixture one"
HANDOFF_TUI = "approval fixture handoff"
HANDOFF_DESKTOP_TWO = "desktop handoff fixture two"
HANDOFF_STDIO = "stdio handoff fixture"

IMMUTABLE_IMAGE = re.compile(r"sha256:[0-9a-f]{64}\Z")


def container_images():
    """Return pre-cached immutable gateway and workload IDs; never pull."""
    images = []
    for name in ("NXA_TEST_GATEWAY_IMAGE", "NXA_TEST_WORKLOAD_IMAGE"):
        value = os.environ.get(name, "")
        if not IMMUTABLE_IMAGE.fullmatch(value):
            raise SystemExit(
                f"container mode requires {name} to be a locally cached immutable "
                "sha256:<64 hex> image ID; no image is pulled and local execution is never substituted")
        images.append(value)
    return images[0], images[1]


def container_environment(env, home):
    tmp = home / "tmp"
    tmp.mkdir(mode=0o700, exist_ok=True)
    env["TMPDIR"] = str(tmp)
    if "NXA_CONTAINER_BACKEND" in os.environ:
        env["NXA_CONTAINER_BACKEND"] = os.environ["NXA_CONTAINER_BACKEND"]
    return env


def check_without_config(binary, mode, root):
    home, workspace = prepare_home(root, mode + "-empty")
    config = home / "config/nxa/config.json"
    catalog = config.with_name("projects.json")
    assert not config.parent.exists()
    # The installed multicall entry point should also work as plain `nxa`.
    entry = "bare" if mode == "multicall" else mode
    tui = Tui(binary, entry, home, workspace, config, mapped=False)
    try:
        tui.wait(lambda: tui.contains("Connect a provider"), "first frame without config")
        tui.write(b"\x1b")
        tui.wait(lambda: tui.contains(NOTICE) and tui.contains("composer (fixed)"), "skip provider")
        assert json.loads(catalog.read_text())["projects"][0]["path"] == str(workspace.resolve())
        tui.quit()
    finally:
        tui.close()

    def refused(directory, reason):
        before = catalog.read_bytes()
        child = Tui(binary, mode, home, directory, config, mapped=False)
        try:
            assert child.proc.wait(timeout=10) != 0
            child.drain(0.1)
            assert reason in child.captured, child.captured[-800:]
            assert catalog.read_bytes() == before
        finally:
            child.close()

    refused(home, b"project path is too broad")
    blocked = home / "new"
    blocked.mkdir()
    lock = catalog.with_name(".nxa-projects.lock")
    lock.unlink()
    lock.mkdir()
    refused(blocked, b"project list could not be locked")
    lock.rmdir()
    full = [{"id": f"project-{i}", "name": str(i), "path": str(home.resolve() / str(i))}
            for i in range(1, 33)]
    catalog.write_text(json.dumps({"revision": 1, "projects": full}))
    refused(blocked, b"project list is full")
    print(mode, "zero configuration, invalid root, lock failure and full catalog: PASS")


@contextmanager
def desktop(binary, home, config, startup, *, container=False):
    token = secrets.token_hex(32)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               XDG_STATE_HOME=str(home / "state"), XDG_DATA_HOME=str(home / "data"),
               XDG_CACHE_HOME=str(home / "cache"), NXA_CONFIG=str(config),
               NXA_DESKTOP_SERVER_TOKEN=token, TEST_PROVIDER_KEY="fixture",
               PATH=os.environ["PATH"])
    command = [
        binary, "server", "--port", str(port), "--auth-token-env", "NXA_DESKTOP_SERVER_TOKEN",
        "--session-store", history_index(home).parent, "--tools", "real", "--tools-root", startup,
        "--network", "disabled",
    ]
    if container:
        gateway, workload = container_images()
        container_environment(env, home)
        command.extend([
            "--execution", "container",
            "--gateway-image", gateway,
            "--container-image", workload,
        ])
    server = subprocess.Popen(command, cwd=startup, env=env, stdin=subprocess.DEVNULL)
    request_timeout = 120 if container else 10

    def request(method, path, body=None, expected=200, *, stream=False):
        allowed = expected if isinstance(expected, tuple) else (expected,)
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=request_timeout)
        try:
            conn.request(method, path, None if body is None else json.dumps(body),
                         {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
            response = conn.getresponse()
            if stream:
                assert response.status in allowed, (response.status, response.read())
                events = []
                for line in response:
                    if line.startswith(b"data:"):
                        event = json.loads(line[5:])
                        events.append(event)
                        if event.get("terminal") is True:
                            break
                assert events and events[-1].get("terminal") is True, events
                return events
            data = json.loads(response.read())
            assert response.status in allowed, (response.status, data)
            return data
        finally:
            conn.close()

    try:
        deadline = time.monotonic() + (30 if container else 15)
        while True:
            try:
                request("GET", "/projects")
                break
            except ConnectionRefusedError:
                assert server.poll() is None and time.monotonic() < deadline
                time.sleep(0.05)
        yield request
    finally:
        server.terminate()
        server.wait(timeout=30 if container else 10)


class StdioChild:
    def __init__(self, binary, home, workspace, config, store=None, catalog=None, *, strict=True, container=False):
        if container and strict:
            raise SystemExit("container execution cannot be combined with --strict-tools")
        env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
                   XDG_STATE_HOME=str(home / "state"), XDG_DATA_HOME=str(home / "data"),
                   XDG_CACHE_HOME=str(home / "cache"), NXA_CONFIG=str(config),
                   TEST_PROVIDER_KEY="fixture", PATH=os.environ["PATH"])
        self.timeout = 120 if container else 20
        self.close_timeout = 30 if container else 10
        self.log_path = home / "stdio-stderr.log"
        self.log = self.log_path.open("wb")
        command = [
            str(binary), "headless", "--stdio", "--config", str(config),
            "--tools-root", str(workspace), "--network", "disabled",
        ]
        if store is not None or catalog is not None:
            assert store is not None and catalog is not None
            env.update(NXA_TUI_SESSION_SOURCE="shared", NXA_TUI_SHARED_STORE=str(store),
                       NXA_TUI_SHARED_PROJECTS=str(catalog), NXA_TUI_SHARED_DEFAULT_PROJECT="")
            command.append("--history-default")
        if strict:
            command.append("--strict-tools")
        if container:
            gateway, workload = container_images()
            container_environment(env, home)
            command.extend([
                "--execution", "container",
                "--gateway-image", gateway,
                "--workload-image", workload,
            ])
        self.proc = subprocess.Popen(
            command, cwd=workspace, env=env, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=self.log, bufsize=0)
        self.buffer = b""
        self.staged = []
        self.closed = False

    def diagnostics(self):
        if not self.log.closed:
            self.log.flush()
        return self.log_path.read_text(errors="replace")[-4000:]

    def send(self, frame):
        self.proc.stdin.write((json.dumps(frame) + "\n").encode())
        self.proc.stdin.flush()

    def wire_frame(self, timeout):
        deadline = time.monotonic() + timeout
        while b"\n" not in self.buffer:
            remaining = deadline - time.monotonic()
            assert remaining > 0, ("stdio frame timeout", self.diagnostics())
            if not select.select([self.proc.stdout], [], [], remaining)[0]:
                raise AssertionError(("stdio frame timeout", self.diagnostics()))
            chunk = os.read(self.proc.stdout.fileno(), 65536)
            assert chunk, ("stdio exited", self.proc.poll(), self.diagnostics())
            self.buffer += chunk
        line, self.buffer = self.buffer.split(b"\n", 1)
        return json.loads(line)

    def wait(self, predicate, label, timeout=None):
        if timeout is None:
            timeout = self.timeout
        for index, frame in enumerate(self.staged):
            if predicate(frame):
                return self.staged.pop(index)
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            assert remaining > 0, (label, self.diagnostics())
            frame = self.wire_frame(remaining)
            if predicate(frame):
                return frame
            self.staged.append(frame)

    def request(self, id_, op, fields):
        frame = {"v": 1, "kind": "request", "id": id_, "op": op}
        frame.update(fields)
        self.send(frame)
        return self.wait(lambda reply: reply.get("kind") == "reply" and reply.get("id") == id_,
                         op)

    def handshake(self):
        self.send({"v": 1, "kind": "hello", "protocol": {"min": 1, "max": 1},
                   "client": "nxa-workspace-test/0"})
        return self.wait(lambda frame: frame.get("kind") == "ready", "stdio ready")

    def close(self):
        if self.closed:
            return self.proc.returncode
        self.closed = True
        if self.proc.stdin:
            try:
                self.proc.stdin.close()
            except OSError:
                pass
        try:
            self.proc.wait(timeout=self.close_timeout)
        except subprocess.TimeoutExpired:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=10 if self.close_timeout > 10 else 5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
        for stream in (self.proc.stdin, self.proc.stdout):
            if stream:
                try:
                    stream.close()
                except OSError:
                    pass
        self.log.close()
        return self.proc.returncode


def handoff_prompts(base):
    return [last_user_text(payload) for payload in Provider.requests[base:]]


def assert_handoff_history(request, session, expected):
    history = request("GET", f"/sessions/{session}/history?limit=100")
    items = history["items"]
    assert [item["text"] for item in items if item["kind"] == "user"] == expected, items
    writes = [item for item in items
              if item["kind"] == "tool-result" and item.get("tool") == "host_write"]
    assert len(writes) == (1 if HANDOFF_TUI in expected else 0), writes
    return items


def assert_stdio_history(items, expected):
    assert [item["text"] for item in items if item.get("type") == "user-text"] == expected, items
    writes = [item for item in items
              if item.get("type") == "tool-result"
              and isinstance(item.get("tool"), dict)
              and item["tool"].get("name") == "host_write"]
    assert len(writes) == (1 if HANDOFF_TUI in expected else 0), writes


def check_storage_handoff(binary, mode, root):
    home, workspace = prepare_home(root, mode + "-handoff")
    other = home / "desktop-root"
    other.mkdir(mode=0o700)
    config = home / "config/nxa/config.json"
    config.parent.mkdir(mode=0o700)
    write_config(home).rename(config)
    catalog = config.with_name("projects.json")
    store = history_index(home).parent
    note = workspace / "approval-note.txt"
    base = len(Provider.requests)

    def screen_text(tui):
        return "\n".join(tui.row(index) for index in range(len(tui.screen.cells)))

    with desktop(binary, home, config, other) as request:
        added = request("POST", "/projects", {"path": str(workspace)}, expected=201)
        project = added["project"]["id"]
        assert Path(added["project"]["path"]) == workspace.resolve(), added
        created = request("POST", "/sessions",
                          {"provider": "p", "model": "m1", "project": project}, expected=201)
        session = created["session"]
        assert created["project"] == project, created
        run = request("POST", f"/sessions/{session}/runs",
                      {"input": HANDOFF_DESKTOP}, expected=201)["run"]
        events = request("GET", f"/sessions/{session}/runs/{run}/events", stream=True)
        assert events[-1]["kind"] == "run-finished", events
        assert events[-1]["detail"]["outcome"] == "completed", events[-1]
        assert handoff_prompts(base) == [HANDOFF_DESKTOP], Provider.requests[base:]
        assert_handoff_history(request, session, [HANDOFF_DESKTOP])

    tui = Tui(binary, mode, home, workspace, config, mapped=False)
    try:
        tui.wait(lambda: tui.contains("composer (fixed)") and tui.contains("m1 @ p"),
                 "handoff tui ready")
        assert not tui.contains(NOTICE)
        tui.command("session restore " + session)
        tui.wait(lambda: tui.contains("sess:s2")
                 and tui.contains("interrupted calls remain uncertain")
                 and tui.status() == "idle", "handoff tui restored", 20)
        assert handoff_prompts(base) == [HANDOFF_DESKTOP], "TUI restore replayed inference"
        assert not note.exists(), "TUI restore replayed a saved tool"
        assert screen_text(tui).count(HANDOFF_DESKTOP) == 1, screen_text(tui)
        tui.submit(HANDOFF_TUI)
        tui.wait(lambda: tui.status() == "awaiting approval", "handoff tui approval", 10)
        assert not note.exists()
        tui.focus_approval()
        tui.write(b"a")
        tui.wait(lambda: tui.status() == "finished: Completed", "handoff approval completed", 15)
        assert note.read_text() == "stage3-fixture"
        assert handoff_prompts(base) == [HANDOFF_DESKTOP, HANDOFF_TUI, HANDOFF_TUI], (
            Provider.requests[base:])
        tui.quit()
    finally:
        tui.close()
    note.unlink()

    with desktop(binary, home, config, other) as request:
        restored = request("POST", f"/sessions/{session}/restore",
                           {"project": project, "model": "m1", "provider": "p"})
        assert restored["restored"] and restored["session"] == session, restored
        assert restored["project"] == project, restored
        assert handoff_prompts(base) == [HANDOFF_DESKTOP, HANDOFF_TUI, HANDOFF_TUI], (
            "desktop restore replayed inference")
        assert not note.exists(), "desktop restore replayed the saved write"
        assert_handoff_history(request, session, [HANDOFF_DESKTOP, HANDOFF_TUI])
        run = request("POST", f"/sessions/{session}/runs",
                      {"input": HANDOFF_DESKTOP_TWO}, expected=201)["run"]
        events = request("GET", f"/sessions/{session}/runs/{run}/events", stream=True)
        assert events[-1]["kind"] == "run-finished", events
        assert events[-1]["detail"]["outcome"] == "completed", events[-1]
        assert handoff_prompts(base) == [HANDOFF_DESKTOP, HANDOFF_TUI, HANDOFF_TUI,
                                         HANDOFF_DESKTOP_TWO], Provider.requests[base:]
        assert_handoff_history(request, session,
                               [HANDOFF_DESKTOP, HANDOFF_TUI, HANDOFF_DESKTOP_TWO])

    child = StdioChild(binary, home, workspace, config, store, catalog)
    try:
        ready = child.handshake()
        assert ready.get("workspace", {}).get("root") == str(workspace.resolve()), ready
        listed = child.request("list-handoff", "history.list",
                               {"request": "req-list-handoff", "limit": 10})
        assert listed["reply"] == "accepted", listed
        assert [row["session"] for row in listed["result"]["sessions"]] == [session], listed
        restored = child.request("restore-handoff", "history.restore", {"target": session})
        assert restored["reply"] == "accepted", restored
        assert restored["result"]["session"] == session, restored
        assert handoff_prompts(base) == [HANDOFF_DESKTOP, HANDOFF_TUI, HANDOFF_TUI,
                                         HANDOFF_DESKTOP_TWO], "stdio restore replayed inference"
        assert not note.exists(), "stdio restore replayed the saved write"
        items = restored["result"]["restored"]["restored_history"]
        assert_stdio_history(items, [HANDOFF_DESKTOP, HANDOFF_TUI, HANDOFF_DESKTOP_TWO])
        submitted = child.request("submit-handoff", "submit", {
            "session": session, "request": "req-submit-handoff", "input": HANDOFF_STDIO,
            "profile": "stdio-handoff", "model": "m1",
        })
        assert submitted["reply"] == "accepted", submitted
        run = submitted["result"]["run"]
        terminal = child.wait(
            lambda frame: frame.get("kind") == "event" and frame.get("run") == run
            and frame.get("payload", {}).get("type") == "run-finished",
            "handoff stdio run finished")
        assert terminal["payload"]["outcome"] == "completed", terminal
        assert handoff_prompts(base) == [HANDOFF_DESKTOP, HANDOFF_TUI, HANDOFF_TUI,
                                         HANDOFF_DESKTOP_TWO, HANDOFF_STDIO], (
            Provider.requests[base:])
        assert not note.exists(), "stdio run replayed the saved write"
    finally:
        code = child.close()
    assert code == 0, child.diagnostics()

    with desktop(binary, home, config, other) as request:
        restored = request("POST", f"/sessions/{session}/restore",
                           {"project": project, "model": "m1", "provider": "p"})
        assert restored["restored"] and restored["session"] == session, restored
        assert restored["project"] == project, restored
        assert handoff_prompts(base) == [HANDOFF_DESKTOP, HANDOFF_TUI, HANDOFF_TUI,
                                         HANDOFF_DESKTOP_TWO, HANDOFF_STDIO], (
            "final desktop restore replayed inference")
        assert not note.exists(), "final desktop restore replayed the saved write"
        assert_handoff_history(request, session,
                               [HANDOFF_DESKTOP, HANDOFF_TUI, HANDOFF_DESKTOP_TWO,
                                HANDOFF_STDIO])
        listed = request("GET", "/sessions")
        assert [row["session"] for row in listed["sessions"]].count(session) == 1, listed
    print(mode, "Desktop -> TUI -> Desktop -> direct stdio -> Desktop, "
                 "each turn once and restore without replay: PASS")


def check(binary, mode, root):
    home, workspace = prepare_home(root, mode)
    catalog = home / "config/nxa/projects.json"
    config = catalog.with_name("config.json")
    config.parent.mkdir(mode=0o700)
    write_config(home).rename(config)
    alias = home / "alias"
    alias.symlink_to(workspace)
    other = home / "other"
    other.mkdir()
    store = history_index(home).parent
    env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               XDG_STATE_HOME=str(home / "state"), NXA_CONFIG=str(config))
    cmd = [binary, "tui"] if mode == "multicall" else [binary, "--backend", mode]
    for flag in ("--check-config", "--print-effective-config"):
        subprocess.run([*cmd, flag], cwd=workspace, env=env, check=True,
                       stdout=subprocess.DEVNULL, timeout=10)
        assert not catalog.exists() and not store.exists()

    def launch(stack, directory):
        tui = Tui(binary, mode, home, directory, config, mapped=False)
        stack.callback(tui.close)
        return tui

    def ready(tui):
        tui.wait(lambda: tui.contains("composer (fixed)") and tui.contains("m1 @ p"), "ready")

    def projects():
        entries = json.loads(catalog.read_text())["projects"]
        assert len({p["path"] for p in entries}) == len({p["id"] for p in entries}) == len(entries)
        return {Path(p["path"]): p["id"] for p in entries}

    with ExitStack() as stack:
        first = launch(stack, workspace)
        second = launch(stack, alias)
        ready(first)
        ready(second)
        assert first.contains(NOTICE) != second.contains(NOTICE), (first.captured, second.captured)
        assert list(projects()) == [workspace.resolve()]
        project = projects()[workspace.resolve()]
        first.submit("workspace handoff fixture")
        first.wait(lambda: first.status() == "finished: Completed", "save turn")
        first.quit()
        second.quit()
    [(session, bound)] = json.loads((store / "session-projects.json").read_text()).items()
    assert bound == project and bound != "default"
    with ExitStack() as stack:
        reopened = launch(stack, alias)
        ready(reopened)
        assert not reopened.contains(NOTICE) and projects()[workspace.resolve()] == project
        reopened.quit()
    print(mode, "config-only, same-root race, first notice, stable alias and saved binding: PASS")

    with ExitStack() as stack:
        a, b, c = [home / name for name in ("a", "b", "c")]
        for directory in (a, b, c):
            directory.mkdir()
        if mode == "multicall":
            request = stack.enter_context(desktop(binary, home, config, other))
        left = launch(stack, a)
        right = launch(stack, b)
        if mode == "multicall":
            request("POST", "/projects", {"path": str(c)}, expected=201)
        for tui in (left, right):
            ready(tui)
            tui.wait(lambda: tui.contains(NOTICE), "project added")
            tui.quit()
        expected = {workspace.resolve(), a.resolve(), b.resolve()}
        if mode == "multicall":
            expected.add(c.resolve())
            visible = request("GET", "/projects")["projects"]
            assert {Path(p["path"]) for p in visible} == expected
            count = len(Provider.requests)
            path = "/sessions/" + session + "/restore"
            request("POST", path, {"project": projects()[a.resolve()]}, expected=409)
            result = request("POST", path, {"project": project, "model": "m1", "provider": "p"})
            assert result["restored"] and result["project"] == project
            assert len(Provider.requests) == count
            print(mode, "live desktop Server edit, foreign restore denied, resume without replay: PASS")
        assert set(projects()) == expected
        assert not (home / "tui.json").exists()
    print(mode, "concurrent different roots: PASS")


if __name__ == "__main__":
    modes = ["multicall"] if sys.argv[2:] == ["--multicall"] else ["in-process", "stdio"]
    with tempfile.TemporaryDirectory(prefix="nxa-workspace-") as directory, provider_fixture():
        for backend in modes:
            check_without_config(Path(sys.argv[1]).resolve(), backend, Path(directory))
            check(Path(sys.argv[1]).resolve(), backend, Path(directory))
            if backend == "multicall":
                check_storage_handoff(Path(sys.argv[1]).resolve(), backend, Path(directory))
