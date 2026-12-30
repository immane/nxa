#!/usr/bin/env python3
"""Exercise the Unix peer transport in a packaged multicall executable."""

import json
from pathlib import Path
import select
import subprocess
import sys
import time


CHECK = "transport.check.v1"


def send(child, kind, **fields):
    child.stdin.write(json.dumps(dict(v=2, kind=kind, **fields)).encode() + b"\n")
    child.stdin.flush()


def receive(child):
    deadline = time.monotonic() + 5
    line = bytearray()
    while len(line) < 1_048_576:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([child.stdout], [], [], remaining)[0]:
            raise TimeoutError("incomplete peer response")
        byte = child.stdout.read(1)
        if not byte:
            raise EOFError("peer disconnected")
        if byte == b"\n":
            return json.loads(line)
        line.extend(byte)
    raise ValueError("oversize peer response")


def check_isolation(binary):
    hello = dict(v=2, kind="hello", revisions=[2], required=[CHECK], optional=[])
    request = dict(v=2, kind="request", id=1, op=CHECK)
    connections = set()
    for extra in (dict(permission_mode="unrestricted"), dict(decision_id="d1")):
        wire = json.dumps(hello) + "\n" + json.dumps(dict(request, **extra)) + "\n"
        child = subprocess.run([binary, "headless", "--peer-stdio"], input=wire,
                               capture_output=True, text=True, timeout=10)
        assert child.returncode == 3
        ready, = map(json.loads, child.stdout.splitlines())
        assert ready["kind"] == "ready"
        assert ready["connection"] not in connections
        connections.add(ready["connection"])
    for extra in (dict(operation_id="op1"), dict(decision="allow"),
                  dict(receipt=dict(operation_id="op1", epoch=1, state="completed"))):
        # Reuse a numeric request ID on a new connection. No embedded business
        # value can settle the pending callback, even with the correct ID.
        result = dict(v=2, kind="result", id=1, **extra)
        wire = "".join(json.dumps(frame) + "\n" for frame in (hello, request, result))
        child = subprocess.run([binary, "headless", "--peer-stdio"], input=wire,
                               capture_output=True, text=True, timeout=10)
        assert child.returncode == 3
        ready, event, callback = map(json.loads, child.stdout.splitlines())
        assert ready["connection"] not in connections
        connections.add(ready["connection"])
        assert event == dict(v=2, kind="event", id=1, state="started")
        assert callback == dict(v=2, kind="callback", id=1)


def check(binary):
    # First launch of a new signed image can be slow before main is entered.
    subprocess.run([binary, "--version"], check=True, timeout=180, stdout=subprocess.DEVNULL)
    check_isolation(binary)
    child = subprocess.Popen(
        [binary, "headless", "--peer-stdio"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0,
    )
    try:
        send(child, "hello", revisions=[2], required=[CHECK], optional=["profile.constraints.v1"])
        ready = receive(child)
        assert ready["kind"] == "ready" and ready["revision"] == ready["v"] == 2
        assert ready["supported"] == ready["granted"] == [CHECK]
        assert ready["execution"] == {"backend": "none", "permission_mode": None}
        for key in (1, 2):
            send(child, "request", id=key, op=CHECK)
            assert receive(child) == dict(v=2, kind="event", id=key, state="started")
            assert receive(child) == dict(v=2, kind="callback", id=key)
        for key, kind, status in [(2, "result", "completed"), (1, "cancel", "cancelled")]:
            send(child, kind, id=key)
            assert receive(child) == dict(v=2, kind="reply", id=key, status=status)

        send(child, "request", id=3, op=CHECK)
        assert receive(child)["kind"] == "event"
        assert receive(child) == dict(v=2, kind="callback", id=3)
        # Keep the pipe open mid-frame. The callback deadline must end the child.
        child.stdin.write(b'{"v":2,')
        started = time.monotonic()
        assert child.wait(timeout=6) == 3
        assert time.monotonic() - started >= 2
        assert not child.stdout.read()
    finally:
        if child.poll() is None:
            child.kill()
        child.wait()
        child.stdin.close()
        child.stdout.close()


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        sys.exit("usage: python3 scripts/check-peer.py /path/to/nxa (assertions required)")
    check(Path(sys.argv[1]).resolve(strict=True))
    print("Peer isolation, negotiation, concurrent callbacks, cancellation and deadline: PASS")
