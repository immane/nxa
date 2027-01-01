#!/usr/bin/env python3
"""Exercise the one-shot revision projection against a pinned multicall payload."""

import hashlib
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time


OP = "history.revision.v1"
CHECK = "transport.check.v1"


def send(child, kind, **fields):
    child.stdin.write(json.dumps(dict(v=2, kind=kind, **fields)).encode() + b"\n")


def receive(child):
    deadline = time.monotonic() + 6
    data = bytearray()
    while len(data) < 4096:
        assert select.select([child.stdout], [], [], max(0, deadline - time.monotonic()))[0]
        byte = child.stdout.read(1)
        assert byte, "unexpected EOF"
        if byte == b"\n":
            return json.loads(data)
        data.extend(byte)
    raise ValueError("oversized projection")


def index(root, revision, generation=3, project="default"):
    row = dict(session="demo", generation=generation, logical_revision=revision, title="PRIVATE")
    (root / "session-index.json").write_text(
        '[{"revision":6,"epoch":4}\n,' + json.dumps(row) + "\n]\n"
    )
    (root / "session-projects.json").write_text('{\n"demo":"' + project + '"\n}\n')


def check(binary, digest, root):
    for name in ("index.lock", "session-store.lock"):
        (root / name).touch()
    seen = set()
    cases = ("check-only", "wrong-op", "wrong-project", "wrong-generation",
             "retarget", "continue", "deny", "cancel", "stale", "replaced",
             "remapped", "replay", "wrong-id", "malformed", "disconnect", "timeout")
    for epoch, case in enumerate(cases, 1):
        index(root, 17)
        args = ["--peer-history", "tester", "a" * 64, str(epoch), root,
                "project-1" if case == "wrong-project" else "default",
                "demo", "1" if case == "wrong-generation" else "3"]
        if case == "check-only":
            args = ["--peer-stdio"]
        assert hashlib.sha256(binary.read_bytes()).hexdigest() == digest, "payload changed"
        child = subprocess.Popen(
            [binary, "headless", *args], cwd=root, env={"HOME": str(root)},
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0,
        )
        try:
            send(child, "hello", revisions=[2], required=[CHECK if case == "wrong-op" else OP],
                 optional=[])
            ready = receive(child)
            if case in cases[:4]:
                code = "unsupported-capability" if case in cases[:2] else "not-granted"
                assert ready == dict(v=2, kind="refused", code=code), (case, ready)
                assert child.wait(timeout=6) == 3 and not child.stdout.read()
                continue
            connection = ready.pop("connection")
            assert connection and connection not in seen
            seen.add(connection)
            assert ready == dict(v=2, kind="ready", revision=2, epoch=epoch,
                                 supported=[OP], granted=[OP],
                                 execution=dict(backend="none", permission_mode=None))
            if case == "retarget":
                send(child, "request", id=7, op=OP, session="other")
                assert child.wait(timeout=6) == 3 and not child.stdout.read()
                continue
            send(child, "request", id=7, op=OP)
            callback = receive(child)
            challenge = callback.pop("challenge")
            assert len(challenge) == 32 and challenge not in seen
            seen.add(challenge)
            assert callback == dict(v=2, kind="callback", id=7, op=OP)
            if case == "stale":
                index(root, 18)
            elif case == "replaced":
                index(root, 17, generation=4)
            elif case == "remapped":
                index(root, 17, project="project-1")
            if case == "disconnect":
                child.stdin.close()
            elif case == "timeout":
                child.stdin.write(b'{"v":2,')
            elif case == "cancel":
                send(child, "cancel", id=7)
            else:
                action = {"deny": "deny", "malformed": "allow"}.get(case, "continue")
                if case == "continue":
                    previous = challenge
                send(child, "result", id=8 if case == "wrong-id" else 7, action=action,
                     challenge=previous if case == "replay" else challenge)
            if case in ("replay", "wrong-id", "malformed", "disconnect", "timeout"):
                assert child.wait(timeout=6) == 3 and not child.stdout.read(), case
                continue
            expected = dict(v=2, kind="reply", id=7, status="denied")
            if case == "continue":
                expected.update(status="completed", revision="17")
            elif case == "cancel":
                expected.update(status="cancelled")
            assert receive(child) == expected, case
            assert child.wait(timeout=6) == 0 and not child.stdout.read()
        finally:
            if child.poll() is None:
                child.kill()
            child.wait()
            child.stdin.close()
            child.stdout.close()
    print(f"History peer: {len(cases)} cases PASS; payload SHA-256 {digest}")


if __name__ == "__main__":
    if len(sys.argv) != 3 or not __debug__:
        sys.exit("usage: python3 -B scripts/check-peer-history.py BINARY EXPECTED_SHA256")
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as directory:
        check(Path(sys.argv[1]).resolve(strict=True), sys.argv[2], Path(directory).resolve())
