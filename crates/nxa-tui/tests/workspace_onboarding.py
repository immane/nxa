"""Exercise interactive project registration and the desktop Server handoff."""

from contextlib import ExitStack, contextmanager
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import time

from stage3_parity import Provider, Tui, history_index, prepare_home, provider_fixture, write_config


NOTICE = "workspace added to the project catalog"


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
def desktop(binary, home, config, startup):
    token = secrets.token_hex(32)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               NXA_CONFIG=str(config), NXA_DESKTOP_SERVER_TOKEN=token,
               TEST_PROVIDER_KEY="fixture", PATH=os.environ["PATH"])
    server = subprocess.Popen([
        binary, "server", "--port", str(port), "--auth-token-env", "NXA_DESKTOP_SERVER_TOKEN",
        "--session-store", history_index(home).parent, "--tools", "real", "--tools-root", startup,
    ], cwd=startup, env=env, stdin=subprocess.DEVNULL)

    def request(method, path, body=None, expected=200):
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
        try:
            conn.request(method, path, None if body is None else json.dumps(body),
                         {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
            response = conn.getresponse()
            data = json.loads(response.read())
            assert response.status == expected, (response.status, data)
            return data
        finally:
            conn.close()

    try:
        deadline = time.monotonic() + 15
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
        server.wait(timeout=10)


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
