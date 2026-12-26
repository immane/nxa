#!/usr/bin/env python3
"""Minimal fake `nxa headless --stdio` child for Python SDK tests."""
from __future__ import annotations

import json
import os
from pathlib import Path
import sys


def send(frame: dict) -> None:
    sys.stdout.write(json.dumps({"v": 1, **frame}, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def main() -> int:
    args = sys.argv[1:]
    root = args[args.index("--tools-root") + 1] if "--tools-root" in args else "/"
    state = os.environ.get("FAKE_CHILD_STATE")
    if state:
        Path(state).write_text("started", encoding="utf-8")
    log = os.environ.get("FAKE_CHILD_LOG")
    if log:
        with open(log, "a", encoding="utf-8") as file:
            file.write(json.dumps({"argv": args}, separators=(",", ":")) + "\n")
    mode = os.environ.get("FAKE_CHILD_MODE")
    model = ""
    last_run = "r1"
    last_outcome = "completed"
    last_seq = 6
    try:
        for line in sys.stdin:
            if not line.strip():
                continue
            request = json.loads(line)
            if log:
                with open(log, "a", encoding="utf-8") as file:
                    file.write(json.dumps({"request": request}, separators=(",", ":")) + "\n")
            if request.get("kind") == "hello":
                capabilities = ["sessions", "submit", "cancel", "snapshot"]
                if mode not in ("old", "late-model-no-read-only"):
                    capabilities.insert(2, "submit-read-only")
                if mode in ("late-model", "late-model-no-read-only"):
                    capabilities.extend(["helpers", "submit-model", "helpers-late-model-v1"])
                send(
                    {
                        "kind": "ready",
                        "protocol": 1,
                        "server": "fake-python-sdk",
                        "workspace": {"root": root, "execution": "local"},
                        "capabilities": capabilities,
                        "limits": {
                            "max_frame_bytes": 1_048_576,
                            "max_pending_requests": 4,
                            "max_sessions": 1,
                        },
                    }
                )
            elif request.get("op") == "session.create":
                model = request.get("model", "")
                send(
                    {
                        "kind": "reply",
                        "id": "create",
                        "reply": "accepted",
                        "result": {
                            "session": "s1",
                            "model": model,
                            "helpers": model == "helpers",
                            "writable": True,
                        },
                    }
                )
            elif request.get("op") == "submit":
                request_id = request["request"]
                session = request["session"]
                reply = {
                    "kind": "reply",
                    "id": request_id,
                    "reply": "accepted",
                    "result": {"model": model, "run": last_run},
                }
                if model == "reject":
                    send(
                        {
                            "kind": "reply",
                            "id": request_id,
                            "reply": "rejected",
                            "error": {"category": "policy", "code": "rejected", "retry": "do-not-retry"},
                        }
                    )
                    continue
                events = [
                    {
                        "kind": "event",
                        "session": session,
                        "run": last_run,
                        "seq": 0,
                        "payload": {"type": "run-started", "request": request_id},
                    },
                    {
                        "kind": "event",
                        "session": session,
                        "run": last_run,
                        "seq": 1,
                        "payload": {"type": "context-reduced"},
                    },
                    {
                        "kind": "event",
                        "session": session,
                        "run": last_run,
                        "seq": 2,
                        "payload": {
                            "type": "model-request-started",
                            "turn": "t1",
                            "purpose": "task",
                        },
                    },
                    {
                        "kind": "event",
                        "session": session,
                        "run": last_run,
                        "seq": 3,
                        "payload": {
                            "type": "model-request-finished",
                            "turn": "t1",
                            "response_validated": True,
                        },
                    },
                    {
                        "kind": "event",
                        "session": session,
                        "run": last_run,
                        "seq": 4,
                        "payload": {
                            "type": "assistant-text",
                            "turn": "t1",
                            "item": "item-1",
                            "text": "hello 世界",
                        },
                    },
                    {
                        "kind": "event",
                        "session": session,
                        "run": last_run,
                        "seq": 5,
                        "payload": {
                            "type": "usage",
                            "finality": "Final",
                            "input": 3,
                            "output": 2,
                        },
                    },
                    {
                        "kind": "event",
                        "session": session,
                        "run": last_run,
                        "seq": 6,
                        "payload": {
                            "type": "run-finished",
                            "outcome": last_outcome,
                            "persistence": "Ephemeral",
                            "error": None,
                            "persistence_error": None,
                        },
                    },
                ]
                if model == "bad-event":
                    events[1]["payload"] = {"type": "approval-required"}
                if model == "events-first":
                    for event in events:
                        send(event)
                    send(reply)
                else:
                    send(reply)
                    for event in events:
                        send(event)
            elif request.get("op") == "snapshot":
                send(
                    {
                        "kind": "reply",
                        "id": "snapshot",
                        "reply": "accepted",
                        "result": {
                            "session": "s1",
                            "run": request.get("run", last_run),
                            "lifecycle": "finalized",
                            "outcome": last_outcome,
                            "last_sequence": last_seq,
                            "content_truncated": model == "bad-snapshot",
                            "pending_approvals": [],
                            "known_outcomes": [],
                        },
                    }
                )
            elif request.get("op") == "cancel":
                if state:
                    Path(state).write_text("cancel", encoding="utf-8")
    finally:
        if state:
            Path(state).write_text("closed", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
