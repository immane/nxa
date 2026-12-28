#!/usr/bin/env python3
"""Offline core coding workflow over real Server and Headless public APIs.

Reuses workspace_onboarding's isolated fixtures and loopback provider hooks.
The model reads/searches, edits two files, runs the check in the local OS
sandbox, receives the failure, repairs it, and verifies the workspace result.
With --container the same workflow runs through the opt-in container backend
using pre-cached immutable images from NXA_TEST_GATEWAY_IMAGE and
NXA_TEST_WORKLOAD_IMAGE; no image is pulled and local execution is never used
as a fallback. NXA_CONTAINER_BACKEND is passed through when set.
Cancellation and restore coverage lives in stage3_parity.py and
workspace_onboarding.py.
"""
from contextlib import contextmanager, suppress
import http.server
import json
import os
from pathlib import Path
import shlex
import sys
import time
from urllib.parse import urlsplit

sys.dont_write_bytecode = True

import tempfile
import threading

from workspace_onboarding import (StdioChild, container_images, desktop,
                                  history_index, prepare_home)

ISOLATION_MARKER = "CONTAINER ISOLATION: PASS"
CHECK = (
    "grep -qx 'mode=release' config.txt || "
    "{ echo 'FAIL: config.txt must contain mode=release' >&2; exit 1; }\n"
    "grep -qx 'status=ready' message.txt || "
    "{ echo 'FAIL: message.txt must contain status=ready' >&2; exit 1; }\n"
    "echo 'PASS: core workflow checks green'\n"
)

def require(condition, detail):
    if not condition:
        raise AssertionError(detail)

def container_check(workspace, endpoint):
    host_workspace = shlex.quote(str(workspace.resolve()))
    port = urlsplit(endpoint).port
    require(port is not None, endpoint)
    return (
        '[ "$(pwd -P)" = /workspace ] || '
        '{ echo "FAIL: container shell cwd is not /workspace: $(pwd -P)" >&2; exit 1; }\n'
        '[ "$(id -u)" -ne 0 ] || '
        "{ echo 'FAIL: container shell runs as root' >&2; exit 1; }\n"
        "grep -q '^CapPrm:[[:space:]]*0000000000000000$' /proc/self/status || "
        "{ echo 'FAIL: container retains permitted capabilities' >&2; exit 1; }\n"
        "grep -q '^CapEff:[[:space:]]*0000000000000000$' /proc/self/status || "
        "{ echo 'FAIL: container retains effective capabilities' >&2; exit 1; }\n"
        "grep -q '^NoNewPrivs:[[:space:]]*1$' /proc/self/status || "
        "{ echo 'FAIL: container allows privilege gain' >&2; exit 1; }\n"
        "grep -q ' / [^ ]* ro' /proc/mounts || "
        "{ echo 'FAIL: container root filesystem is writable' >&2; exit 1; }\n"
        f"[ ! -e {host_workspace} ] || "
        "{ echo 'FAIL: host workspace path is visible in the container' >&2; exit 1; }\n"
        "routes=$(/bin/busybox ip -o -4 route)\n"
        '[ -z "$routes" ] || '
        "{ echo 'FAIL: container has an IPv4 route' >&2; exit 1; }\n"
        "routes=$(/bin/busybox ip -o -6 route)\n"
        '[ -z "$routes" ] || '
        "{ echo 'FAIL: container has an IPv6 route' >&2; exit 1; }\n"
        "[ \"$(/bin/busybox ip -o -4 addr | cut -d' ' -f2 | sort -u)\" = lo ] || "
        "{ echo 'FAIL: container has a non-loopback IPv4 address' >&2; exit 1; }\n"
        f"if /bin/bash -c ': >/dev/tcp/127.0.0.1/{port}' 2>/dev/null; then "
        "echo 'FAIL: container reached the host loopback provider port' >&2; exit 1; fi\n"
        f"echo '{ISOLATION_MARKER}'\n"
    )

def workspace_files(workspace, container, endpoint):
    isolation = container_check(workspace, endpoint) if container else ""
    check = "#!/bin/sh\nset -eu\n" + isolation + CHECK
    initial = {
        "config.txt": "mode=staged\n",
        "message.txt": "status=broken\nnote=core-workflow-search-token\n",
        "check.sh": check,
    }
    final = {**initial, "config.txt": "mode=release\n",
             "message.txt": "status=ready\nnote=core-workflow-search-token\n"}
    return initial, final

def reset_workspace(workspace, container, endpoint):
    initial, final = workspace_files(workspace, container, endpoint)
    for name, text in initial.items():
        (workspace / name).write_text(text)
    return final

def verify_workspace(workspace, final, container):
    if not container:
        actual = {path.name: path.read_text() for path in workspace.iterdir()}
        require(actual == final, actual)
        return
    entries = {path.name: path for path in workspace.iterdir()}
    files = {name: path.read_text() for name, path in entries.items()
             if path.is_file() and not path.is_symlink()}
    require(files == final, files)
    extras = {name: path for name, path in entries.items() if name not in final}
    require(set(extras) <= {"node_modules", ".next"}, sorted(extras))
    require(all(path.is_dir() and not path.is_symlink() and not any(path.iterdir())
                for path in extras.values()),
            {name: str(list(path.iterdir())) for name, path in extras.items()})

def model_turn(message, finish):
    return {"choices": [{"index": 0, "message": message, "finish_reason": finish}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1}}

def tool_turn(calls, step):
    calls = [{"id": f"call-{step}-{index}", "type": "function",
              "function": {"name": name, "arguments": json.dumps(args)}}
             for index, (name, args) in enumerate(calls)]
    return model_turn({"role": "assistant", "tool_calls": calls}, "tool_calls")

def workflow(container):
    def path(name):
        return f"/workspace/{name}" if container else name
    root = "/workspace" if container else "."
    return (
        (0, (), (("host_read", {"path": path("config.txt")}),
                 ("host_read", {"path": path("message.txt")}),
                 ("host_search", {"path": root, "query": "core-workflow-search-token"}))),
        (3, ("mode=staged", "status=broken", "message.txt", "core-workflow-search-token"),
         (("host_patch", {"path": path("config.txt"), "old_text": "mode=staged", "new_text": "mode=release"}),
          ("host_patch", {"path": path("message.txt"), "old_text": "status=broken", "new_text": "status=unready"}))),
        (5, (), (("host_exec", {"argv": ["/bin/sh", "check.sh"]}),)),
        (6, ("exit status 1", "FAIL: message.txt must contain status=ready"),
         (("host_patch", {"path": path("message.txt"), "old_text": "status=unready", "new_text": "status=ready"}),)),
        (7, (), (("host_exec", {"argv": ["/bin/sh", "check.sh"]}),)),
        (8, ("PASS: core workflow checks green",), None),
    )

def answer(state, payload):
    require(payload.get("model") == "fixture-model", payload.get("model"))
    tools = {t["function"]["name"]: t["function"]
             for t in payload.get("tools", []) if "function" in t}
    require({"host_read", "host_search", "host_patch", "host_exec"} <= set(tools), sorted(tools))
    if state["container"]:
        require("inside the container workspace" in tools["host_read"].get("description", ""),
                tools["host_read"].get("description"))
        require("existing container at /workspace" in tools["host_exec"].get("description", "")
                and "Network disabled" in tools["host_exec"].get("description", ""),
                tools["host_exec"].get("description"))
        schema = tools["host_exec"].get("parameters", {})
        require(set(schema.get("properties", {})) == {"argv", "shell_command"}, schema)
    msgs = payload.get("messages", [])
    user = max(i for i, m in enumerate(msgs) if m.get("role") == "user")
    results = [str(m.get("content", "")) for m in msgs[user + 1:] if m.get("role") == "tool"]
    step = state["step"]
    state["step"] += 1
    sequence = state["workflow"]
    require(step < len(sequence), f"unexpected model request {step}")
    count, needles, calls = sequence[step]
    joined = "\n".join(results)
    require(len(results) == count and all(n in joined for n in needles), (step, needles, results))
    if calls is None:
        return model_turn({"role": "assistant",
                           "content": "Core workflow completed after fixing the failure."}, "stop")
    return tool_turn(calls, step)

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        state = self.server.state
        try:
            require(self.path == "/v1/chat/completions", self.path)
            size = int(self.headers.get("Content-Length", "0"))
            payload = json.dumps(answer(state, json.loads(self.rfile.read(size)))).encode()
        except Exception as error:
            state["errors"].append(f"{type(error).__name__}: {error}")
            self.send_error(500, "loopback fixture failure")
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        with suppress(OSError):
            self.wfile.write(payload)

@contextmanager
def provider():
    state = {"step": 0, "errors": [], "endpoint": None,
             "container": False, "workflow": workflow(False)}
    server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
    server.state = state
    state["endpoint"] = f"http://127.0.0.1:{server.server_port}/v1"
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        yield state
    finally:
        server.shutdown()
        server.server_close()
        worker.join(timeout=5)
        require(not worker.is_alive(), "loopback fixture thread did not stop")

def verify_outcomes(outcomes, state):
    statuses = [outcome["status"] for outcome in outcomes]
    require(len(outcomes) == 8 and statuses.count("Succeeded") == 7
            and statuses.count("Failed") == 1, outcomes)
    require(sum("PASS: core workflow checks green" in o.get("content", "") for o in outcomes) == 1
            and any("FAIL: message.txt must contain status=ready" in o.get("content", "")
                    for o in outcomes), outcomes)
    if state["container"]:
        require(sum(ISOLATION_MARKER in o.get("content", "") for o in outcomes) == 2, outcomes)
    require(state["step"] == 6 and not state["errors"], state)

def close_session(request, session, timeout=15):
    deadline = time.monotonic() + timeout
    while True:
        deleted = request("DELETE", f"/sessions/{session}", expected=(200, 409))
        if deleted.get("reply") == "deleted":
            return
        require(time.monotonic() < deadline, deleted)
        time.sleep(0.05)

def check_server(binary, home, workspace, startup, config, state):
    container = state["container"]
    final = reset_workspace(workspace, container, state["endpoint"])
    state["step"], state["errors"] = 0, []
    with desktop(binary, home, config, startup, container=container) as request:
        if container:
            gateway, workload = container_images()
            projects = request("GET", "/projects")
            require(projects.get("mode") == "container"
                    and projects.get("enabled") is True
                    and projects.get("network_access") is False
                    and projects.get("container_supported") is True,
                    projects)
            require(projects.get("images") == {"gateway": gateway, "workload": workload},
                    projects)
        request("POST", "/config/providers", {
            "id": "fixture", "display_name": "Loopback Fixture", "adapter": "direct",
            "protocol": "chat_completions", "endpoint": state["endpoint"],
            "credential": {"env": "TEST_PROVIDER_KEY"}, "default_model": "fixture-model"})
        request("POST", "/config/models", {
            "id": "fixture-model", "provider": "fixture", "name": "fixture-model"})
        snapshot = request("GET", "/config")
        require(any(r["id"] == "fixture" for r in snapshot["providers"])
                and any(r["id"] == "fixture-model" for r in snapshot["models"]), snapshot)
        require("fixture-model" in config.read_text(), "model config was not saved")
        added = request("POST", "/projects",
                        {"name": "Core Workspace", "path": str(workspace)}, expected=201)
        project = added["project"]["id"]
        if container:
            require("path" not in added["project"]
                    and str(workspace.resolve()) not in json.dumps(added), added)
        else:
            require(Path(added["project"]["path"]) == workspace.resolve(), added)
        created = request("POST", "/sessions", {
            "provider": "fixture", "model": "fixture-model", "project": project}, expected=201)
        require(created.get("project") == project, created)
        session = created["session"]
        try:
            run = request("POST", f"/sessions/{session}/runs",
                          {"input": "core workflow fixture"}, expected=201)["run"]
            events = request("GET", f"/sessions/{session}/runs/{run}/events", stream=True)
            require(events[-1]["kind"] == "run-finished"
                    and events[-1]["detail"].get("outcome") == "completed",
                    (events[-1], state["errors"]))
            require(not any(e["kind"] == "approval-required" for e in events), "unexpected approval")
            verify_outcomes([e["detail"]["outcome"] for e in events
                             if e["kind"] == "tool-finished"], state)
        except BaseException:
            if container:
                with suppress(Exception):
                    close_session(request, session)
            raise
        else:
            if container:
                close_session(request, session)
    verify_workspace(workspace, final, container)
    print("Server container core coding workflow: PASS" if container
          else "Server core coding workflow: PASS")

def check_headless(binary, home, workspace, config, state):
    container = state["container"]
    final = reset_workspace(workspace, container, state["endpoint"])
    state["step"], state["errors"] = 0, []
    child = StdioChild(binary, home, workspace, config, history_index(home).parent,
                       config.with_name("projects.json"), strict=False, container=container)
    session = None
    try:
        ready = child.handshake()
        expected = "container" if container else "local"
        require(ready.get("workspace", {}).get("root") == str(workspace.resolve())
                and ready["workspace"].get("execution") == expected, ready)
        created = child.request("create", "session.create", {
            "model": "fixture-model", "project_root": str(workspace.resolve())})
        require(created.get("reply") == "accepted", created)
        session = created["result"]["session"]
        submitted = child.request("submit", "submit", {"session": session,
                                 "request": "req-core-workflow", "input": "core workflow fixture",
                                 "profile": "core-workflow"})
        require(submitted.get("reply") == "accepted", submitted)
        run, events = submitted["result"]["run"], []
        while True:
            events.append(child.wait(
                lambda row: row.get("kind") == "event" and row.get("run") == run,
                "headless event")["payload"])
            if events[-1].get("type") == "run-finished":
                break
        require(events[-1].get("outcome") == "completed",
                (events[-1], state["errors"], child.diagnostics()))
        require(not any(e.get("type") == "approval-required" for e in events), "unexpected approval")
        verify_outcomes([e["outcome"] for e in events if e.get("type") == "tool-finished"], state)
        if container:
            closed = child.request("close-session", "session.close", {"session": session})
            require(closed.get("reply") == "accepted", closed)
            session = None
    finally:
        if container and session is not None:
            with suppress(Exception):
                child.request("close-failed-session", "session.close", {"session": session})
        code = child.close()
    require(code == 0, (code, child.diagnostics()))
    verify_workspace(workspace, final, container)
    print("Headless stdio container core coding workflow: PASS" if container
          else "Headless stdio core coding workflow: PASS")

def check(binary, container=False):
    parent = "/private/tmp" if container and Path("/private/tmp").is_dir() else None
    with tempfile.TemporaryDirectory(prefix="nxa-core-workflow-", dir=parent) as temp, \
            provider() as state:
        root = Path(temp)
        if container:
            if Path("/private/tmp").is_dir():
                require(root.parent == Path("/private/tmp"), root)
            require(root.resolve() == root, (root, root.resolve()))
        state["container"] = container
        state["workflow"] = workflow(container)
        home, workspace = prepare_home(root, "workflow")
        if container:
            require(workspace.resolve() == workspace, (workspace, workspace.resolve()))
        config = home / "config/nxa/config.json"
        config.parent.mkdir(mode=0o700)
        config.write_text('{"revision":2,"providers":[],"models":[],"favourites":[],"recent":[]}')
        startup = home / "startup"
        startup.mkdir(mode=0o700)
        check_server(binary, home, workspace, startup, config, state)
        check_headless(binary, home, workspace, config, state)
    print("Offline container core coding workflow acceptance passed." if container
          else "Offline core coding workflow acceptance passed.")

if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("core_workflow.py must run without Python -O")
    raw = sys.argv[1:]
    unknown = [arg for arg in raw if arg.startswith("--") and arg not in ("--multicall", "--container")]
    args = [arg for arg in raw if arg not in ("--multicall", "--container")]
    if unknown or len(args) != 1:
        raise SystemExit(f"usage: {sys.argv[0]} EXECUTABLE [--multicall] [--container]")
    container = "--container" in raw
    os.umask(0o077)
    executable = Path(args[0]).resolve()
    require(executable.is_file() and os.access(executable, os.X_OK),
            f"executable is not runnable: {executable}")
    if container:
        gateway, workload = container_images()
        print(f"Container images: gateway={gateway} workload={workload}")
    check(executable, container)
