#!/usr/bin/env python3
"""Check the Core/Server-minimal and Full multicall feature variants.

Uses only the Python standard library. The script records each executable's
SHA-256 and byte length, verifies explicit digests when supplied, and checks
served surfaces without requiring a host, provider, network or integrated UI.
"""

import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import select
import secrets
import subprocess
import sys
import tempfile
import time

HELLO = {
    "v": 2,
    "kind": "hello",
    "revisions": [2],
    "required": ["transport.check.v1"],
    "optional": [],
}
DIGEST = re.compile(r"^[0-9a-f]{64}$")


def fail(message):
    raise AssertionError(message)


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while True:
            chunk = handle.read(65536)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def check_binary(path, expected):
    if not path.is_file() or not os.access(path, os.X_OK):
        fail("variant executable is unavailable")
    digest = sha256(path)
    if expected is not None:
        if not DIGEST.fullmatch(expected):
            fail("expected digest must be 64 lowercase hex digits")
        if digest != expected:
            fail("variant digest mismatch")
    return {"path": str(path), "bytes": path.stat().st_size, "sha256": digest}


def run(args, expected, cwd, env, timeout=30):
    result = subprocess.run(
        args,
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=timeout,
    )
    if result.returncode != expected:
        fail("unexpected command exit %d for %s" % (result.returncode, args[1:]))
    return result


def check_headless(binary, cwd, env):
    result = subprocess.run(
        [str(binary), "headless", "--peer-stdio"],
        cwd=cwd,
        env=env,
        input=json.dumps(HELLO) + "\n",
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=15,
    )
    if result.returncode != 0:
        fail("headless peer transport did not exit cleanly")
    try:
        ready = json.loads(result.stdout.splitlines()[0])
    except (IndexError, TypeError, ValueError):
        fail("headless peer transport returned no ready frame")
    if ready.get("kind") != "ready" or ready.get("v") != 2:
        fail("headless peer transport ready frame mismatch")
    if ready.get("supported") != ["transport.check.v1"] or ready.get("granted") != ["transport.check.v1"]:
        fail("headless peer transport capabilities mismatch")
    if ready.get("execution") != {"backend": "none", "permission_mode": None}:
        fail("headless peer transport execution report mismatch")


def stop_server(process):
    if process.poll() is not None:
        return
    process.terminate()
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


def drain_stderr(process, data, timeout=0.5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        ready, _, _ = select.select([process.stderr], [], [], 0.05)
        if not ready:
            continue
        chunk = os.read(process.stderr.fileno(), 4096)
        if not chunk:
            break
        data.extend(chunk)
    return bytes(data)


def start_server(binary, root, env):
    process = subprocess.Popen(
        [str(binary), "server", "--port", "0", "--auth-token-env", "TEST_OPERATOR", "--tools", "none"],
        cwd=root,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        bufsize=0,
    )
    data = bytearray()
    deadline = time.monotonic() + 20.0
    match = None
    pattern = re.compile(rb"127\.0\.0\.1:(\d+)(?=[ )\r\n])")
    while time.monotonic() < deadline:
        ready, _, _ = select.select([process.stderr], [], [], 0.2)
        if ready:
            chunk = os.read(process.stderr.fileno(), 4096)
            if not chunk:
                break
            data.extend(chunk)
            match = pattern.search(data)
            if match:
                break
    if match is None:
        stop_server(process)
        fail("variant server did not report a loopback port: " + data.decode("utf-8", "replace"))
    return process, int(match.group(1)), data


def get(port, path, token):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    headers = {"Authorization": "Bearer " + token} if token else {}
    connection.request("GET", path, headers=headers)
    response = connection.getresponse()
    body = response.read(256)
    status = response.status
    connection.close()
    return status, body


def check_server(binary, root, env, token, full):
    process, port, data = start_server(binary, root, env)
    try:
        if get(port, "/health", None)[0] != 200:
            fail("variant server health check failed")
        if get(port, "/sessions", None)[0] != 401:
            fail("variant server accepted unauthenticated sessions")
        if get(port, "/sessions", token)[0] != 200:
            fail("variant server authenticated API failed")
        status, body = get(port, "/", None)
        text = drain_stderr(process, data).decode("utf-8", "replace")
        if full:
            if status != 200 or b"<!doctype html>" not in body.lower():
                fail("Full variant did not serve the embedded web client")
            if "web client unavailable" in text or "embedded web client at" not in text:
                fail("Full variant startup report did not expose the embedded web client")
        else:
            if status != 503 or b"web interface is unavailable in this build" not in body:
                fail("Core/Server-minimal did not fail the web UI explicitly")
            if "web client unavailable in this build" not in text:
                fail("Core/Server-minimal startup report omitted the web feature state")
    finally:
        stop_server(process)


def check_variant(binary, full, root):
    env = {
        "HOME": str(root),
        "TEST_OPERATOR": secrets.token_hex(32),
        "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
    }
    version = run([str(binary), "--version"], 0, root, env)
    if not version.stdout.startswith("nxa "):
        fail("variant CLI version output mismatch")
    if full:
        ru = run([str(binary), "tui", "--help"], 0, root, env)
        if "Usage: nxa tui" not in ru.stdout:
            fail("Full variant lost its TUI surface")
    else:
        ru = run([str(binary), "tui"], 2, root, env)
        if "nxa tui: unavailable in this build" not in ru.stderr:
            fail("Core/Server-minimal TUI did not fail explicitly")
    check_headless(binary, root, env)
    check_server(binary, root, env, env["TEST_OPERATOR"], full)
    help_result = run([str(binary), "--help"], 0, root, env)
    if "Usage: nxa" not in help_result.stdout:
        fail("variant CLI help surface failed")
    sessions = subprocess.run(
        [str(binary), "sessions", "--help"],
        cwd=root,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=15,
    )
    if sessions.returncode != 0 or "Usage: nxa sessions" not in sessions.stderr:
        fail("variant CLI sessions surface failed")


def check_feature_graph():
    manifest = Path(__file__).resolve().parents[2] / "crates" / "nxa-cli" / "Cargo.toml"
    if not manifest.is_file():
        fail("nxa-cli manifest unavailable")
    text = manifest.read_text(encoding="utf-8")
    if not re.search(r'^app\s*=\s*\["web"\]\s*$', text, flags=re.MULTILINE):
        fail("App feature must require Web")


def main(argv):
    minimal = None
    server_web_tui = None
    full = None
    expected_minimal = None
    expected_server_web_tui = None
    expected_full = None
    index = 1
    while index < len(argv):
        name = argv[index]
        if name in (
            "--minimal", "--server-web-tui", "--full",
            "--expected-minimal", "--expected-server-web-tui", "--expected-full",
        ) and index + 1 < len(argv):
            value = argv[index + 1]
            index += 2
            if name == "--minimal":
                minimal = Path(value).resolve(strict=True)
            elif name == "--server-web-tui":
                server_web_tui = Path(value).resolve(strict=True)
            elif name == "--full":
                full = Path(value).resolve(strict=True)
            elif name == "--expected-minimal":
                expected_minimal = value
            elif name == "--expected-server-web-tui":
                expected_server_web_tui = value
            else:
                expected_full = value
        else:
            sys.stderr.write(
                "usage: variants.py --minimal PATH "
                "[--full PATH] [--server-web-tui PATH] "
                "[--expected-minimal SHA256 --expected-full SHA256 "
                "--expected-server-web-tui SHA256]\n"
            )
            return 2
    if minimal is None or (full is None and server_web_tui is None):
        sys.stderr.write(
            "reference host variants: --minimal and at least one of --full or --server-web-tui are required\n"
        )
        return 2
    check_feature_graph()
    minimal_report = check_binary(minimal, expected_minimal)
    full_report = check_binary(full, expected_full) if full is not None else None
    server_web_tui_report = None
    if server_web_tui is not None:
        server_web_tui_report = check_binary(server_web_tui, expected_server_web_tui)
    if full_report is not None and minimal_report["sha256"] == full_report["sha256"]:
        fail("minimal and Full variants must not share one payload digest")
    if server_web_tui_report is not None and server_web_tui_report["sha256"] == minimal_report["sha256"]:
        fail("minimal and server-web-tui variants must not share one payload digest")
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve(strict=True)
        minimal_root = root / "minimal"
        minimal_root.mkdir(mode=0o700)
        check_variant(minimal, False, minimal_root)
        if full is not None:
            full_root = root / "full"
            full_root.mkdir(mode=0o700)
            check_variant(full, True, full_root)
        if server_web_tui is not None:
            server_web_tui_root = root / "server-web-tui"
            server_web_tui_root.mkdir(mode=0o700)
            check_variant(server_web_tui, True, server_web_tui_root)
    report = {
        "minimal": minimal_report,
        "core_minimal": "CLI, headless and API; explicit disabled TUI/Web",
    }
    if full_report is not None:
        report["full_binary"] = full_report
        report["full_surfaces"] = "CLI, headless, API, TUI and embedded Web surfaces in one multicall binary"
    if server_web_tui_report is not None:
        report["server_web_tui"] = server_web_tui_report
        report["server_web_tui_surfaces"] = "CLI, headless, API, TUI and embedded Web surfaces without desktop App"
    print(json.dumps(report, sort_keys=True))
    return 0


if __name__ == "__main__":
    if not __debug__:
        sys.exit("variant checks require assertions")
    try:
        sys.exit(main(sys.argv))
    except (AssertionError, OSError, subprocess.SubprocessError, ValueError) as error:
        sys.stderr.write("reference host variants failed: %s\n" % error)
        sys.exit(1)
