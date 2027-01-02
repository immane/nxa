"""Run with the output directory printed by build.sh on macOS."""

import json
import os
import re
import select
import socket
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack, closing
from http.client import HTTPConnection
from pathlib import Path
from statistics import median


def line(stream):
    if not select.select([stream], [], [], 8)[0]:
        raise TimeoutError("fixture readiness")
    data = stream.readline()
    if not data:
        raise RuntimeError("early exit")
    return data


def rss(child):
    return int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(child.pid)])) * 1024


def finish(child):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        pid, status, usage = os.wait4(child.pid, os.WNOHANG)
        if pid:
            child.returncode = os.waitstatus_to_exitcode(status)
            return usage.ru_maxrss
        time.sleep(0.01)
    raise TimeoutError("child shutdown")


def cleanup(child):
    if child.poll() is None:
        child.kill()
        child.wait()


def check_rejections(binary):
    with tempfile.TemporaryDirectory() as home, socket.socket(socket.AF_UNIX) as listener:
        listener.bind(str(Path(home, "test.sock")))
        listener.listen(1)
        listener.settimeout(5)
        for reply in (b"allow:2\n", b"deny::1\n", b"", None):
            with ExitStack() as stack:
                child = subprocess.Popen(
                    [binary, "server", "--port", "0"], cwd=home,
                    env=dict(HOME=home, NXA_26B_SOCKET="test.sock"))
                stack.callback(cleanup, child)
                conn, _ = listener.accept()
                with conn:
                    conn.settimeout(3)
                    conn.sendall(b"start:1\n")
                    if conn.recv(8, socket.MSG_WAITALL) != b"check:1\n":
                        raise RuntimeError("missing check frame")
                    if reply:
                        conn.sendall(reply)
                    elif reply == b"":
                        conn.shutdown(socket.SHUT_WR)
                    if child.wait(timeout=4) != 2 or conn.recv(1):
                        raise RuntimeError("invalid callback accepted")


def sample(binary, hosted, callback, mode=None):
    with tempfile.TemporaryDirectory() as home, ExitStack() as stack:
        workspace = Path(home, "workspace")
        workspace.mkdir()
        env = dict(PATH="/usr/bin:/bin", HOME=home, XDG_CONFIG_HOME=home,
                   TMPDIR=home, NXA_26B_MARKER="fixture")
        if mode:
            env["NXA_26B_MODE"] = mode
        start = time.monotonic()
        if hosted:
            peer = subprocess.Popen(
                [sys.executable, "-I", Path(__file__).resolve().with_name("peer.py"),
                 "callback" if callback else "health"],
                cwd=workspace, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
            stack.callback(cleanup, peer)
            if line(peer.stdout) != b"listening\n":
                raise RuntimeError("peer startup")
            if callback:
                env["NXA_26B_SOCKET"] = "peer.sock"
        launch = time.monotonic()
        server = subprocess.Popen([binary, "server", "--port", "0"], cwd=workspace,
                                  env=env, stderr=subprocess.PIPE, bufsize=0)
        stack.callback(cleanup, server)
        verified = not mode
        while True:
            record = line(server.stderr)
            if mode and record.strip() == f"fixture passed: {mode}".encode():
                verified = True
            match = re.search(rb"loopback API on 127.0.0.1:(\d+)", record)
            if match:
                break
        if not verified:
            raise RuntimeError("mode was ignored")
        port = int(match[1])
        with closing(HTTPConnection("127.0.0.1", port, timeout=3)) as http:
            http.request("GET", "/health")
            health = json.load(http.getresponse())
            if health["status"] != "ok" or not health["task_views"]:
                raise RuntimeError(health)
        ready = time.monotonic()
        if hosted:
            peer.stdin.write(f"{port}\n".encode())
            if line(peer.stdout) != b"connected\n":
                raise RuntimeError("peer handshake")
        time.sleep(1)
        idle = rss(server)
        peer_idle = rss(peer) if hosted else 0
        # Exercise the embedded Web assets on every build, without a provider.
        for path in ["/", "/assets/app.js", "/assets/app.css"] * 3:
            with closing(HTTPConnection("127.0.0.1", port, timeout=3)) as http:
                http.request("GET", path)
                response = http.getresponse()
                if response.status != 200 or not response.read():
                    raise RuntimeError(path)
        server.terminate()
        peak = finish(server)
        if hosted:
            peer.stdin.close()
            peer_peak = finish(peer)
            if peer.returncode:
                raise RuntimeError("peer failed")
        return [(ready - launch) * 1000, (ready - start) * 1000, idle, peak,
                peer_idle, peer_peak if hosted else 0]


if __name__ == "__main__":
    root = Path(sys.argv[1]).resolve()
    for variant in sys.argv[2:] or ["base", "callback", "modes", "combined"]:
        binary = root / variant / "nxa.app/Contents/Resources/nxa"
        callback = variant in ("callback", "combined")
        modes = variant in ("modes", "combined")
        if callback:
            check_rejections(binary)
            print(variant, "wrong ID, denial, EOF and stall rejected", flush=True)
        if modes:
            for mode in ("strict", "development", "unrestricted"):
                sample(binary, callback, callback, mode)
                print(variant, mode, "passed", flush=True)
        for hosted in (False, True):
            rows = [sample(binary, hosted, callback) for _ in range(7)]
            print(variant, hosted, [round(median(col), 3) for col in zip(*rows)], flush=True)
