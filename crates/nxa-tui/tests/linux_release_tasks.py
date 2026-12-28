#!/usr/bin/env python3
"""Offline Linux acceptance for the extracted, task-enabled release CLI."""

import json
import os
from pathlib import Path
import sys
import tempfile
import time

from core_workflow import provider, require
from workspace_onboarding import StdioChild, prepare_home


def request_when_idle(child, label, operation, fields):
    # A terminal event can precede release of the run lease. Only an
    # explicit busy response proves that this submission was not admitted.
    deadline = time.monotonic() + 5
    while True:
        reply = child.request(label, operation, fields)
        if reply.get("reply") != "busy" or time.monotonic() >= deadline:
            break
        time.sleep(0.05)
    require(reply.get("reply") == "accepted", reply)
    return reply


def run_tool(child, session, state, label, tool, args):
    state.update(step=0, workflow=((0, (), ((tool, args),)), (1, (), None)))
    reply = request_when_idle(child, label, "submit", {
        "session": session, "request": f"req-{label}", "input": label, "profile": "release",
    })
    run = reply["result"]["run"]
    outcomes = []
    while True:
        event = child.wait(lambda row: row.get("kind") == "event" and row.get("run") == run,
                           "task event")["payload"]
        require(event["type"] != "approval-required", event)
        if event["type"] == "tool-finished":
            outcomes.append(event["outcome"])
        if event["type"] == "run-finished":
            require(event["outcome"] == "completed" and not state["errors"], (event, state["errors"]))
            break
    require(len(outcomes) == 1 and outcomes[0]["status"] == "Succeeded", outcomes)
    return json.loads(outcomes[0]["content"])


def exercise(child, workspace, state):
    ready = child.handshake()
    require("task-views-v1" in ready["capabilities"], ready)
    created = child.request("create", "session.create-tasks", {
        "model": "fixture-model", "project_root": str(workspace.resolve()),
    })
    require(created["reply"] == "accepted" and created["result"]["task_views"] is True, created)
    session = created["result"]["session"]
    started = run_tool(child, session, state, "start", "host_exec", {
        "background": True, "argv": ["/bin/sh", "-c", "printf collected; exit 7"],
    })
    require(started["started"] is True, started)
    task = started["task_id"]
    result = run_tool(child, session, state, "collect", "task", {"action": "wait", "task_id": task})
    require(result["status"] == "exited" and result["exit_code"] == 7, result)
    page = child.request("page", "task.inspect", {
        "session": session, "action": "output", "task_id": task, "stream": "stdout", "offset": 0,
    })
    require(page["reply"] == "accepted" and page["result"]["text"] == "collected", page)

    # Observe an inherited descriptor, not a PID from the sandbox's namespace.
    marker = workspace / "owned"
    live = run_tool(child, session, state, "live", "host_exec", {
        "background": True, "argv": ["/bin/sh", "-c", "exec 9>owned; exec /bin/sleep 60"],
    })
    require(live["started"] is True, live)
    deadline = time.monotonic() + 5
    while True:
        owners = [fd for fd in Path("/proc").glob("[0-9]*/fd/9") if fd.is_symlink()
                  and os.path.realpath(fd) == str(marker)]
        if owners:
            break
        require(time.monotonic() < deadline, "live command did not retain the marker")
        time.sleep(0.05)
    request_when_idle(child, "close", "session.close", {"session": session})
    require(all(os.path.realpath(fd) != str(marker) for fd in owners), "command outlived session")


def check(binary):
    with tempfile.TemporaryDirectory(prefix="nxa-tasks-") as temp, provider() as state:
        home, workspace = prepare_home(Path(temp), "tasks")
        config = home / "config/nxa/config.json"
        config.parent.mkdir(mode=0o700)
        config.write_text(json.dumps({
            "revision": 2, "providers": [{
                "id": "fixture", "display_name": "Fixture", "adapter": "direct",
                "protocol": "chat_completions", "endpoint": state["endpoint"],
                "credential": {"env": "TEST_PROVIDER_KEY"}, "default_model": "fixture-model",
            }],
            "models": [{"id": "fixture-model", "provider": "fixture", "name": "fixture-model"}],
            "favourites": [], "recent": [],
        }))
        child = StdioChild(binary, home, workspace, config, strict=False)
        try:
            exercise(child, workspace, state)
        finally:
            code = child.close()
        require(code == 0, child.diagnostics())
    print("Linux task negotiation, collection, output and close cleanup: PASS")


if __name__ == "__main__":
    if not __debug__ or sys.platform != "linux" or len(sys.argv) != 2:
        raise SystemExit("usage on Linux: python3 -B linux_release_tasks.py INSTALLED_NXA")
    os.umask(0o077)
    check(Path(sys.argv[1]).absolute())
