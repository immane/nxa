#!/usr/bin/env python3
"""Exercise a separately installed backend with cached, offline Docker images."""
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import time


def send(child, request_id, request):
    child.stdin.write(json.dumps([request_id, request]).encode() + b"\n")
    child.stdin.flush()


def receive(child, expected, timeout=60):
    assert select.select([child.stdout], [], [], timeout)[0], "backend response timeout"
    frame = child.stdout.readline(65536)
    assert frame.endswith(b"\n"), "missing or oversized reply"
    request_id, reply = json.loads(frame)
    assert request_id == expected, request_id
    return reply


def run(binary, root, version, interrupt):
    workspace = root / "workspace"
    state = root / "state"
    env = dict(HOME=str(root), PATH=os.environ["PATH"], XDG_STATE_HOME=str(state),
               TMPDIR=str(root))
    child = subprocess.Popen([binary, "--stdio"], cwd="/", env=env,
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        hello = {"version": version, "capability": "container.lifecycle-v1"}
        send(child, 1, {"hello": hello})
        reply = receive(child, 1, 5)
        if version != 1:
            assert reply == "refused" and not state.exists(), reply
            return
        assert reply == {"ready": hello}, reply
        send(child, 2, {"open": {
            "root": str(workspace), "projects": [], "read_only": False, "network": False,
            "gateway": os.environ["NXA_TEST_GATEWAY_IMAGE"],
            "workload": os.environ["NXA_TEST_WORKLOAD_IMAGE"],
            "list_entry_limit": 32, "search_file_bytes": 4096,
        }})
        assert receive(child, 2, 300) == {"opened": {"slot": 2}}
        if interrupt:
            send(child, 3, {"call": {
                "slot": 2, "tool": "host_exec", "output_limit": 256, "timeout_ms": 30000,
                "args": json.dumps({"shell_command": "echo once >> marker; sleep 25"}),
            }})
            deadline = time.monotonic() + 10
            while not (workspace / "marker").exists():
                assert time.monotonic() < deadline, "command did not start"
                time.sleep(0.02)
            # Lost host, no Close and no acknowledgement. EOF must cancel the
            # outstanding command and finish cleanup before the next process.
        else:
            send(child, 3, {"call": {
                "slot": 2, "tool": "host_read", "output_limit": 256, "timeout_ms": 10000,
                "args": json.dumps({"path": "marker"}),
            }})
            outcome = receive(child, 3)["outcome"]
            assert outcome["status"] == "succeeded" and "once" in outcome["content"], outcome
            send(child, 4, {"close": {"slot": 2}})
            assert receive(child, 4) == "closed"
    finally:
        child.stdin.close()
        try:
            assert child.wait(timeout=45) == 0
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            raise
        finally:
            child.stdout.close()
    assert (workspace / "marker").read_text() == "once\n"
    assert not list((state / "nxa/container").iterdir()), "unresolved ownership"
    assert not list(root.glob("nxa-resolver-*")), "resolver cleanup failed"


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        raise SystemExit("usage: python3 -B extensions/apps/container/check-backend.py BACKEND (without -O)")
    binary = Path(sys.argv[1]).resolve(strict=True)
    # Preserve the disposable state for manual reconciliation on failure.
    root = Path(tempfile.mkdtemp(prefix="nxa-backend-", dir="/tmp")).resolve()
    print("Disposable state:", root, flush=True)
    (root / "workspace").mkdir()
    for version in (0, 2):
        run(binary, root, version, False)
    run(binary, root, 1, True)
    run(binary, root, 1, False)
    shutil.rmtree(root)
    print("Version rejection, active disconnect, cleanup and restart: PASS")
