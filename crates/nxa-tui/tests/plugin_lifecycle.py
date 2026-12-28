#!/usr/bin/env python3
"""Offline packaged-host lifecycle acceptance for a separately installed LSP plugin."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import sys

sys.dont_write_bytecode = True

import tempfile
import time
from types import SimpleNamespace
import urllib.error
import urllib.request

import stage3_parity as stage3


PLUGINS_SOURCE = (Path(__file__).resolve().parents[3] / "plugins").resolve()
LSP_TOOLS = {"plugin_lsp_navigate", "plugin_lsp_hover",
             "plugin_lsp_document-symbols", "plugin_lsp_workspace-symbols"}
HOVER_ARGS = {"path": "lib.rs", "line": 1, "column": 3}
HOVER_TEXT = "1: \U0001F600first"
UPDATE_HOVER_TEXT = "v2: 1: \U0001F600first"
CALLS = {"lsp-hover": ("plugin_lsp_hover", HOVER_ARGS),
         "core-read": ("host_read", {"path": "core.txt"})}


def require(condition, detail):
    if not condition:
        raise AssertionError(detail)


def find_node():
    for candidate in ["/usr/local/bin/node", "/opt/homebrew/bin/node", shutil.which("node")]:
        node = Path(candidate).resolve() if candidate and Path(candidate).is_file() else None
        if node and str(node).startswith(("/usr/", "/opt/homebrew/", "/bin/", "/System/")):
            return str(node)
    raise AssertionError("no Node.js executable under a host-readable system path was found")


def install_plugins(destination, marker=None):
    shutil.copytree(PLUGINS_SOURCE, destination,
                    ignore=shutil.ignore_patterns("node_modules", ".DS_Store", "__pycache__"))
    if marker:
        # Prefix hover text so an update is observable through the real call.
        peer = destination / "tests/fixtures/peer.mjs"
        text = peer.read_text(encoding="utf-8")
        old = "value: `${opened}: ${document.text.trim()}`"
        require(text.count(old) == 1, "fake LSP peer hover text changed")
        peer.write_text(text.replace(old, f"value: `{marker}: ${{opened}}: ${{document.text.trim()}}`"))
    return destination.resolve()


def generate_manifest(node, install, workspace, config_path):
    config_path.write_text(json.dumps({"servers": {"rust": [node, str(install / "tests/fixtures/peer.mjs"), "lsp"]}}))
    result = subprocess.run([node, str(install / "manifest.mjs"), "lsp", str(config_path)],
                            cwd=workspace, capture_output=True, text=True, timeout=15)
    require(result.returncode == 0, ("installed manifest failed", result.stderr))
    text = result.stdout.strip()
    manifest = json.loads(text)
    require(0 < len(text.encode("utf-8")) <= 16 * 1024 and "\n" not in text, "manifest not one bounded line")
    require(manifest.get("version") == 2 and manifest.get("id") == "lsp"
            and manifest["session_argv"][:2] == [node, str(install / "lsp/session.mjs")]
            and str(install) in text and str(PLUGINS_SOURCE) not in text, manifest)
    tools = manifest["tools"]
    require({tool["name"] for tool in tools} == {"navigate", "hover", "document-symbols", "workspace-symbols"}
            and all(tool["exec"] == {"argv": [tool["name"]], "input": "json-session"} for tool in tools), tools)
    return text


class LifecycleProvider(stage3.Provider):
    def do_POST(self):
        try:
            require(self.path == "/v1/chat/completions", self.path)
            payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            self.requests.append(payload)
            response = None
            if not stage3.tool_result_after_last_user(payload):
                call = CALLS.get(stage3.last_user_text(payload).split()[0])
                if call:
                    response = stage3.tool_call_sse(f"fixture-{len(self.requests)}", *call)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            self.wfile.write(response or stage3.text_sse("fixture complete"))
        except (BrokenPipeError, ConnectionResetError):
            pass


stage3.Provider = LifecycleProvider  # reuse provider_fixture/write_config with this transport


@contextmanager
def host_fixture(binary, home, config, startup):
    # Like workspace_onboarding.desktop, plus a live SSE stream for approvals.
    token = secrets.token_hex(32)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               XDG_STATE_HOME=str(home / "state"), XDG_DATA_HOME=str(home / "data"),
               XDG_CACHE_HOME=str(home / "cache"), NXA_CONFIG=str(config),
               NXA_DESKTOP_SERVER_TOKEN=token, TEST_PROVIDER_KEY="fixture",
               PATH=os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"))
    auth = {"Authorization": "Bearer " + token, "Content-Type": "application/json"}
    server = subprocess.Popen([
        str(binary), "server", "--port", str(port), "--auth-token-env", "NXA_DESKTOP_SERVER_TOKEN",
        "--session-store", str(stage3.history_index(home).parent), "--tools", "real",
        "--tools-root", str(startup), "--network", "disabled",
    ], cwd=startup, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    base = f"http://127.0.0.1:{port}"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def raw(method, path, body=None, timeout=15):
        http_request = urllib.request.Request(
            base + path, method=method, headers=auth,
            data=None if body is None else json.dumps(body).encode())
        try:
            with opener.open(http_request, timeout=timeout) as response:
                return response.status, json.loads(response.read())
        except urllib.error.HTTPError as error:
            return error.code, json.loads(error.read())

    def request(method, path, body=None, expected=200):
        status, data = raw(method, path, body)
        require(status == expected, (method, path, status, data))
        return data

    def stream(session, run, on_event=None, timeout=30):
        http_request = urllib.request.Request(
            f"{base}/sessions/{session}/runs/{run}/events",
            headers={"Authorization": auth["Authorization"]})
        deadline, events = time.monotonic() + timeout, []
        with opener.open(http_request, timeout=timeout) as response:
            for line in response:
                require(time.monotonic() < deadline, ("event stream timeout", events))
                if line.startswith(b"data:"):
                    event = json.loads(line[5:])
                    events.append(event)
                    if on_event:
                        on_event(event)
                    if event.get("terminal") is True:
                        break
        require(events and events[-1].get("terminal") is True, events)
        return events

    try:
        deadline = time.monotonic() + 20
        while True:
            require(server.poll() is None, ("server exited during startup", server.returncode))
            try:
                raw("GET", "/projects")
                break
            except (OSError, urllib.error.URLError):
                require(time.monotonic() < deadline, "server startup timed out")
                time.sleep(0.05)
        yield SimpleNamespace(request=request, raw=raw, stream=stream)
    finally:
        if server.poll() is None:
            server.terminate()
            server.wait(timeout=10)


def plugin(host, action, expected=None, install=None, enabled=False, **fields):
    body = {"action": action, "manifest": fields["manifest"]} if action == "import" else {
        "action": action, "id": "lsp", **fields}
    reply = host.request("POST", "/plugins", body)
    if expected is not None:
        item, = reply["items"]
        require(item["manifest"] == expected and item["enabled"] is enabled
                and item.get("read_directory") == (str(install) if install else None), item)
    return reply


def activate(host, manifest_text, manifest, install):
    plugin(host, "import", manifest, manifest=manifest_text)
    plugin(host, "set-read-directory", manifest, install, directory=str(install))
    plugin(host, "enable", manifest, install, enabled=True)


def new_session(host, project):
    created = host.request("POST", "/sessions", {"provider": "p", "model": "m1", "project": project}, expected=201)
    require(created.get("project") == project, created)
    return created["session"]


def run_turn(host, provider, session, prompt, decide=None):
    before = len(provider)
    run = host.request("POST", f"/sessions/{session}/runs", {"input": prompt}, expected=201)["run"]

    def on_event(event):
        if event["kind"] == "approval-required":
            require(decide is not None, ("unexpected approval-required", event))
            decide(run, event["detail"])

    events = host.stream(session, run, on_event)
    calls = provider[before:]
    require(calls and events[-1]["kind"] == "run-finished" and events[-1]["detail"]["outcome"] == "completed",
            (calls[:1], events[-1]))
    return run, events, calls


def advertised_tools(call):
    return {entry["function"]["name"] for entry in call.get("tools", []) if "function" in entry}


def tool_outcome(events, status, effect, text=None):
    finished = [event["detail"] for event in events if event["kind"] == "tool-finished"]
    require(len(finished) == 1, finished)
    outcome = finished[0]["outcome"]
    require(outcome["status"] == status and outcome["effect"] == effect and outcome["evidence"] == "HostObserved"
            and not outcome["truncated"] and (text is None or text in outcome["content"]), outcome)
    return outcome


def check_preview(detail, manifest, install, name, arguments):
    tool = next(tool for tool in manifest["tools"] if tool["name"] == name)
    expected = {"lifecycle": "session", "argv": manifest["session_argv"], "fixed": tool["exec"]["argv"],
                "stdin": arguments, "read_only_directory": str(install)}
    require(json.loads(detail["args_preview"]) == expected and str(PLUGINS_SOURCE) not in detail["args_preview"],
            detail["args_preview"])


def hover_turn(host, provider, session, prompt, manifest, install, text):
    details = []

    def approve(run, detail):
        details.append(detail)
        check_preview(detail, manifest, install, "hover", HOVER_ARGS)
        reply = host.request("POST", f"/sessions/{session}/runs/{run}/approve",
                             {"approval": detail["approval"], "call": detail["call"], "scope": "once"})
        require(reply.get("reply") == "accepted", reply)

    _, events, calls = run_turn(host, provider, session, prompt, approve)
    require(len(details) == 1, details)
    outcome = tool_outcome(events, "Succeeded", "Unknown")
    require(json.loads(outcome["content"]) == {"text": text, "truncated": False}
            and len(outcome["content"].encode()) <= 16 * 1024, outcome)
    last = calls[-1]["messages"][-1]
    require(last["role"] == "tool" and text in str(last.get("content", "")), last)
    return calls


def check(binary, node, root, provider):
    home, workspace = stage3.prepare_home(root, "lsp")
    config = home / "config/nxa/config.json"
    config.parent.mkdir(mode=0o700)
    stage3.write_config(home).rename(config)
    startup = home / "desktop-root"
    startup.mkdir(mode=0o700)
    (workspace / "lib.rs").write_text("\U0001F600first\n", encoding="utf-8")
    (workspace / "core.txt").write_text("core fixture content\n", encoding="utf-8")
    v1 = install_plugins(home / "p1")
    v2 = install_plugins(home / "p2", "v2")
    m1_text = generate_manifest(node, v1, workspace, home / "lsp-v1.json")
    m2_text = generate_manifest(node, v2, workspace, home / "lsp-v2.json")
    m1, m2 = json.loads(m1_text), json.loads(m2_text)

    with host_fixture(binary, home, config, startup) as host:
        project = host.request("POST", "/projects", {"path": str(workspace)}, expected=201)["project"]["id"]
        require(host.request("GET", "/plugins")["items"] == [], "plugin catalog was not initially empty")
        activate(host, m1_text, m1, v1)
        session = new_session(host, project)
        calls = hover_turn(host, provider, session, "lsp-hover initial", m1, v1, HOVER_TEXT)
        require(LSP_TOOLS <= advertised_tools(calls[0]), advertised_tools(calls[0]))
        print("HTTP import/grant/enable and approved bounded LSP call: PASS")

        denied_details = []

        def deny(run, detail):
            denied_details.append(detail)
            reply = host.request("POST", f"/sessions/{session}/runs/{run}/deny",
                                 {"approval": detail["approval"], "call": detail["call"]})
            require(reply.get("reply") == "accepted", reply)

        denied_run, events, calls = run_turn(host, provider, session, "lsp-hover denied", deny)
        require(len(denied_details) == 1, denied_details)
        require(not any(event["kind"] == "tool-started" for event in events), "denied tool dispatched")
        tool_outcome(events, "Denied", "NotStarted", "approval refused")
        require("approval refused" in str(calls[-1]["messages"][-1].get("content", "")), calls[-1])
        stale = denied_details[0]
        status, reply = host.raw("POST", f"/sessions/{session}/runs/{denied_run}/approve",
                                 {"approval": stale["approval"], "call": stale["call"]})
        require(status != 200 and reply.get("reply") != "accepted", (status, reply))

        snapshot = host.request("GET", "/plugins")
        broken = {key: value for key, value in m2.items() if key != "session_argv"}
        future = {**m2, "version": 3}
        for label, manifest, expected in [
            ("stale replacement", m2_text, 409), ("malformed JSON", '{"version":2,', 400),
            ("broken session framing", broken, 400), ("incompatible version", future, 400),
        ]:
            status, reply = host.raw("POST", "/plugins", {"action": "import", "manifest": manifest})
            require(status == expected, (label, status, reply))
            require(host.request("GET", "/plugins") == snapshot, (label, "catalog changed"))
        revoke_details = []

        def revoke_pending(run, detail):
            revoke_details.append(detail)
            check_preview(detail, m1, v1, "hover", HOVER_ARGS)
            plugin(host, "disable", m1, v1)

        _, events, _ = run_turn(host, provider, session, "lsp-hover revoked while pending", revoke_pending)
        require(len(revoke_details) == 1, revoke_details)
        require(not any(event["kind"] == "tool-started" for event in events), "revoked tool dispatched")
        tool_outcome(events, "Denied", "NotStarted", "revoked")
        print("approval denial/stale decision, rejected upgrades, and pending revocation: PASS")

        require(plugin(host, "remove")["items"] == [], "plugin was not removed")
        run_turn(host, provider, session, "plain request after removal")
        unrelated = new_session(host, project)
        _, events, calls = run_turn(host, provider, unrelated, "core-read after removal")
        names = advertised_tools(calls[0])
        require("host_read" in names and not any(name.startswith("plugin_lsp_") for name in names), names)
        outcome = tool_outcome(events, "Succeeded", "KnownNotApplied")
        require("core fixture content" in outcome["content"], outcome)

        activate(host, m2_text, m2, v2)
        updated = new_session(host, project)
        hover_turn(host, provider, updated, "lsp-hover updated", m2, v2, UPDATE_HOVER_TEXT)
        _, events, _ = run_turn(host, provider, session, "lsp-hover stale old session")
        require(not any(e["kind"] == "approval-required" for e in events), "old registration requested approval")
        require(not any(e["kind"] == "tool-started" for e in events), "stale tool dispatched")
        tool_outcome(events, "Denied", "NotStarted", "revoked")

        plugin(host, "disable", m2, v2)
        require(plugin(host, "remove")["items"] == [], "updated plugin was not removed")
        activate(host, m1_text, m1, v1)
        rolled = new_session(host, project)
        hover_turn(host, provider, rolled, "lsp-hover rolled back", m1, v1, HOVER_TEXT)

        _, _, calls = run_turn(host, provider, unrelated, "plain request across update rollback")
        require(len(calls) == 1 and not any(name.startswith("plugin_lsp_")
                                            for name in advertised_tools(calls[0])), calls[0])
        plugin(host, "disable", m1, v1)
        require(plugin(host, "remove")["items"] == [], "plugin was not removed")
        require(host.request("GET", "/plugins")["items"] == [], "plugin removal was not reflected")
        require(json.loads(config.with_name("plugins.json").read_text(encoding="utf-8")) == [],
                "plugin catalog file still contains entries")
        print("removal, compatible update, rollback, and unrelated session usability: PASS")


def main():
    require(__debug__, "plugin_lifecycle.py must run without Python -O")
    args = [arg for arg in sys.argv[1:] if arg != "--multicall"]
    require(len(args) == 1, f"usage: {sys.argv[0]} EXECUTABLE [--multicall]")
    binary = Path(args[0]).resolve()
    require(binary.is_file() and os.access(binary, os.X_OK), f"executable is not runnable: {binary}")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="nxa-lsp-") as directory, stage3.provider_fixture():
        check(binary, find_node(), Path(directory).resolve(), stage3.Provider.requests)
    print("Offline packaged-host installed LSP plugin lifecycle acceptance passed.")


if __name__ == "__main__":
    main()
