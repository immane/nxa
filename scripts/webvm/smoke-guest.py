#!/usr/bin/env python3
"""Drive a real i686 guest over ttyS0 and verify P1 install/boot and P2 channels.

This script runs QEMU (use a Linux builder on hosts that cannot run it
natively). It does not emulate command results: each assertion waits for
bytes produced by the guest. ANSI escapes are stripped only for matching.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import select
import socket
import subprocess
import sys
import time
from pathlib import Path

from installer_protocol import InstallerError, install_socket
from guest_channels import ChannelError, FrameSocket, PtyChannel, WebChannel

ANSI = re.compile(rb"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07]*(?:\x07|\x1b\\)|[()][A-Z0-9])")


class Guest:
    def __init__(self, argv: list[str], log_path: Path):
        self.argv = argv
        self.log_path = log_path
        self.raw = bytearray()
        self.plain = ""
        self.tail = b""
        self.process = subprocess.Popen(
            argv,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            bufsize=0,
        )
        assert self.process.stdin is not None and self.process.stdout is not None
        os.set_blocking(self.process.stdout.fileno(), False)

    def pump(self, timeout: float) -> None:
        assert self.process.stdout is not None
        ready, _, _ = select.select([self.process.stdout], [], [], timeout)
        if not ready:
            if self.process.poll() is not None:
                raise RuntimeError("QEMU exited before the expected serial output")
            return
        chunk = os.read(self.process.stdout.fileno(), 65536)
        if not chunk:
            if self.process.poll() is not None:
                raise RuntimeError("QEMU exited before the expected serial output")
            return
        self.raw += chunk
        self.tail = (self.tail + chunk)[-8000:]
        # Act as a terminal for the cursor-position report. BusyBox vi waits
        # for this before drawing; a bare serial pipe is not a terminal.
        if self.raw.endswith(b"\x1b[6n"):
            self.send(b"\x1b[1;1R")
        cleaned = ANSI.sub(b"", chunk).decode("utf-8", "replace")
        self.plain += cleaned
        self.log_path.write_bytes(self.raw)

    def mark(self) -> int:
        return len(self.plain)

    def wait(self, needle: str, timeout: float, since: int | None = None) -> str:
        deadline = time.monotonic() + timeout
        start = len(self.plain) if since is None else since
        while True:
            found = self.plain.find(needle, start)
            if found >= 0:
                return self.plain[start:found + len(needle)]
            if time.monotonic() >= deadline:
                raise TimeoutError(
                    f"timed out waiting for {needle!r}; recent serial output:\n"
                    + self.plain[-2500:]
                )
            self.pump(0.05)

    def send(self, data: bytes) -> None:
        assert self.process.stdin is not None
        self.process.stdin.write(data)
        self.process.stdin.flush()

    def line(self, command: str, marker: str, timeout: float = 30) -> str:
        since = self.mark()
        self.send(command.encode() + b"\r")
        return self.wait(marker, timeout, since)

    def close(self) -> None:
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)


def expect_channel_error(callable_fn, needle: str) -> str:
    try:
        callable_fn()
    except ChannelError as error:
        assert needle in str(error), str(error)
        return str(error)
    raise AssertionError(f"expected channel error containing {needle!r}")


def exercise_quickjs(shell: PtyChannel, web: WebChannel) -> None:
    status, body = web.request("GET", "/", port=8000)
    assert status == 200 and b"<html" in body.lower(), (status, body[:300])
    shell.line(
        "echo 'if (web.request.method === \"POST\") {"
        " web.writeJson(\"smoke\", web.form); web.redirect(\"/smoke.qjs\", 303);"
        " } else web.json(web.readJson(\"smoke\", null));' > /workspace/site/smoke.qjs"
        ' && echo QJS_"READY"'
    )
    shell.wait_for(b"QJS_READY", 10)
    post = web.stream(
        "POST", "/smoke.qjs", b"name=Ada+Lovelace&action=save",
        {"Content-Type": "application/x-www-form-urlencoded"}, port=8000,
    )
    status = post.status(20)
    body = post.read_all(10)
    assert status == 303 and post.headers.get("location") == "/smoke.qjs", (status, post.headers, body[:300])
    status, body = web.request("GET", "/smoke.qjs", port=8000)
    assert status == 200 and json.loads(body) == {"name": "Ada Lovelace", "action": "save"}, (status, body[:300])
    print("QuickJS: index, CGI form POST, redirect and persisted JSON GET passed")


def exercise_guest_port_proxy(web: WebChannel) -> None:
    status, body = web.request("GET", "/hello", timeout=20, port=18080)
    assert status == 200 and b"guest-hello" in body, (status, body[:300])
    status, auth_body = web.request(
        "GET", "/auth", headers={"Authorization": "Bearer guest-secret"}, timeout=20, port=18080,
    )
    text = auth_body.decode("utf-8", "replace")
    assert status == 200 and "authorization=Bearer guest-secret" in text, text
    assert "host=127.0.0.1:18080" in text, text
    status, no_auth = web.request("GET", "/auth", timeout=20, port=18080)
    no_auth_text = no_auth.decode("utf-8", "replace")
    assert status == 200 and "authorization=\n" in no_auth_text, no_auth_text
    assert "authorization=Bearer" not in no_auth_text, no_auth_text
    status, post_auth = web.request(
        "POST", "/auth", b"hello-body",
        {"Authorization": "Bearer guest-secret", "Content-Type": "text/plain"},
        timeout=20, port=18080,
    )
    post_text = post_auth.decode("utf-8", "replace")
    assert status == 200 and "method=POST" in post_text and "body=hello-body" in post_text, post_text
    expect_channel_error(lambda: web.request("GET", "/hello", timeout=20, port=18081), "guest port not allowed")
    expect_channel_error(lambda: web.request("DELETE", "/hello", timeout=20, port=18080), "method not allowed")
    expect_channel_error(
        lambda: web.request("POST", "/auth", b"A" * 70000, {"Content-Type": "text/plain"}, timeout=30, port=18080),
        "request too large",
    )
    expect_channel_error(
        lambda: web.request("GET", "/big", timeout=30, port=18080),
        "response too large",
    )
    forbid = web.stream("GET", "/forbid", port=18080)
    assert forbid.status(10) == 200
    assert forbid.headers.get("x-frame-options", "").upper() == "DENY", forbid.headers
    assert "frame-ancestors 'none'" in forbid.headers.get("content-security-policy", ""), forbid.headers
    forbid.read_all(5)
    sse = web.stream("GET", "/sse", port=18080)
    assert sse.status(10) == 200
    assert sse.read_sse_event(10) == {"seq": 1}
    assert sse.read_sse_event(10) == {"seq": 2}
    assert sse.read_sse_event(10) is None
    sse.read_all(5)
    streams = []
    for index in range(4):
        stream = web.stream("GET", "/hold", port=18080)
        assert stream.status(10) == 200, index
        streams.append(stream)
    expect_channel_error(lambda: web.request("GET", "/hello", timeout=20, port=18080), "too many guest streams")
    web.cancel(streams[0].stream)
    streams[0].read_all(5)
    assert web.closed.get(streams[0].stream) == 1, web.closed.get(streams[0].stream)
    status, body = web.request("GET", "/hello", timeout=20, port=18080)
    assert status == 200 and b"guest-hello" in body
    for stream in streams[1:]:
        web.cancel(stream.stream)
    print("Guest port proxy: allowlist, auth preservation, limits, headers, SSE and concurrency passed")


def exercise_mock_provider(shell: PtyChannel, web: WebChannel) -> None:
    # Deterministic fixture provider (test rootfs only) for real Web runs.
    shell.line("nxa-mock-model 9999 >/tmp/mock.log 2>&1 &")
    time.sleep(0.3)
    shell.line('echo MOCK_"UP"')
    shell.wait_for(b"MOCK_UP", 5)
    # Pad the request beyond one 4000-byte frame to exercise streaming
    # request assembly across multiple WEB_REQUEST frames.
    status, body = web.request(
        "POST", "/sessions", b'{"provider":"mock","model":"mock"}' + b" " * 9000,
        {"Content-Type": "application/json"}, timeout=20,
    )
    assert status == 201, (status, body)
    session = json.loads(body)["session"]

    def run_start(prompt: str, retry_busy: bool = False) -> str:
        deadline = time.monotonic() + 10
        while True:
            status, response = web.request(
                "POST", f"/sessions/{session}/runs", json.dumps({"input": prompt}).encode(),
                {"Content-Type": "application/json"}, timeout=20,
            )
            if status == 201:
                return json.loads(response)["run"]
            if not retry_busy or status != 409 or b'"busy"' not in response:
                assert False, (status, response)
            if time.monotonic() >= deadline:
                raise TimeoutError("run start remained busy")
            time.sleep(0.2)

    def collect_events(run_id: str, timeout: float = 25.0) -> list[dict]:
        stream = web.stream("GET", f"/sessions/{session}/runs/{run_id}/events")
        assert stream.status(10) == 200
        events = []
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            event = stream.read_sse_event(max(0.1, deadline - time.monotonic()))
            if event is None:
                break
            events.append(event)
            if event.get("kind") == "approval-required":
                detail = event.get("detail", {})
                status, reply = web.request(
                    "POST", f"/sessions/{session}/runs/{run_id}/approve",
                    json.dumps({"approval": detail["approval"], "call": detail["call"]}).encode(),
                    {"Content-Type": "application/json"}, timeout=20,
                )
                assert status == 200 and json.loads(reply).get("reply") == "accepted", (status, reply)
            if event.get("terminal") is True:
                return events
        raise TimeoutError(f"run did not reach terminal event: {events[-3:]}")

    # Real nxa model-driven host_exec inside the guest Bubblewrap sandbox.
    run = run_start("MOCK_TOOL")
    tool_events = collect_events(run)
    assert any(event.get("terminal") for event in tool_events), tool_events
    shell.line('cat /workspace/host-exec.txt; echo TOOL_FILE_"DONE"')
    tool_file = shell.wait_for(b"TOOL_FILE_DONE", 10)
    assert b"host-exec-ok" in tool_file, (tool_file, [event for event in tool_events if str(event.get("kind", "")).startswith("tool")])
    print("Web run: model-driven host_exec executed inside guest sandbox")

    # Read the file edited by vi in the Shell PTY through a model host_read.
    run = run_start("MOCK_READ pty.txt")
    read_events = collect_events(run)
    serialized = json.dumps(read_events)
    assert "nxa-read: pty-works" in serialized, [event for event in read_events if str(event.get("kind", "")).startswith(("tool", "assistant"))]
    print("Web run: nxa host_read saw the file edited in the Shell PTY")

    # Stream a slow model response, cancel it, and observe terminal event.
    run = run_start("MOCK_SLOW")
    slow_stream = web.stream("GET", f"/sessions/{session}/runs/{run}/events")
    assert slow_stream.status(10) == 200
    seen_text = ""
    cancel_deadline = time.monotonic() + 20
    while time.monotonic() < cancel_deadline:
        event = slow_stream.read_sse_event(max(0.1, cancel_deadline - time.monotonic()))
        if event is None:
            break
        seen_text += json.dumps(event)
        if "mock slow start" in seen_text:
            break
    assert "mock slow start" in seen_text, seen_text[-1000:]
    status, cancel_reply = web.request(
        "POST", f"/sessions/{session}/runs/{run}/cancel", b"{}",
        {"Content-Type": "application/json"}, timeout=20,
    )
    assert status == 200, (status, cancel_reply)
    terminal = None
    while time.monotonic() < cancel_deadline:
        event = slow_stream.read_sse_event(max(0.1, cancel_deadline - time.monotonic()))
        if event is None:
            break
        if event.get("terminal") is True:
            terminal = event
            break
    assert terminal is not None and terminal.get("kind") == "run-finished", terminal
    assert "cancel" in json.dumps(terminal).lower(), terminal
    print("Web run: streaming and cancellation passed")

    # Transport-level WEB_CANCEL closes the proxied SSE stream with status 1.
    run = run_start("MOCK_SLOW", retry_busy=True)
    stream = web.stream("GET", f"/sessions/{session}/runs/{run}/events")
    assert stream.status(10) == 200
    seen = ""
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        event = stream.read_sse_event(max(0.1, deadline - time.monotonic()))
        if event is None:
            break
        seen += json.dumps(event)
        if "mock slow start" in seen:
            break
    assert "mock slow start" in seen, seen[-500:]
    web.cancel(stream.stream)
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if stream.read_sse_event(max(0.1, deadline - time.monotonic())) is None:
            break
    else:
        raise TimeoutError("transport cancel did not close SSE stream")
    assert web.closed.get(stream.stream) == 1, (stream.stream, web.closed)
    status, reply = web.request(
        "POST", f"/sessions/{session}/runs/{run}/cancel", b"{}",
        {"Content-Type": "application/json"}, timeout=20,
    )
    assert status in (200, 409), (status, reply)
    print("Web channel: transport WEB_CANCEL closed the stream")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--qemu", default="qemu-system-i386")
    parser.add_argument("--kernel", type=Path, required=True)
    parser.add_argument("--initrd", type=Path, required=True)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument("--package", type=Path, required=True)
    parser.add_argument("--build-id", required=True)
    parser.add_argument("--expect", choices=("success", "corrupt-package"), default="success")
    parser.add_argument("--preserve-marker")
    parser.add_argument("--with-mock", action="store_true")
    parser.add_argument("--with-guest-port", action="store_true")
    parser.add_argument("--memory", default="64M")
    parser.add_argument("--timeout", type=float, default=90)
    args = parser.parse_args()

    args.log.parent.mkdir(parents=True, exist_ok=True)
    channel_sockets = [f"/tmp/nxa-webvm-ctl-{os.getpid()}-{index}.sock" for index in range(4)]
    for channel_socket in channel_sockets:
        try:
            os.unlink(channel_socket)
        except FileNotFoundError:
            pass
    argv = [
        args.qemu,
        "-nographic",
        "-monitor", "none",
        "-no-reboot",
        "-m", args.memory,
        "-kernel", str(args.kernel),
        "-initrd", str(args.initrd),
        "-append", "console=ttyS0,115200 rdinit=/init panic=-1",
        "-device", "virtio-serial-pci",
    ]
    for index, channel_socket in enumerate(channel_sockets):
        argv.extend([
            "-chardev", f"socket,id=nxactl{index},path={channel_socket},server=on,wait=off",
            "-device", f"virtconsole,chardev=nxactl{index}",
        ])
    guest = Guest(argv, args.log)
    control = None
    extra_channels: list[FrameSocket] = []
    started = time.monotonic()
    try:
        deadline = time.monotonic() + 15
        while True:
            try:
                control = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                control.connect(channel_sockets[0])
                break
            except OSError:
                control.close()
                control = None
                if time.monotonic() >= deadline:
                    raise TimeoutError("QEMU control socket did not appear")
                time.sleep(0.05)
        for channel_socket in channel_sockets[1:]:
            extra_channels.append(FrameSocket.connect(channel_socket))

        package = args.package.read_bytes()
        digest = hashlib.sha256(package).digest()
        if args.expect == "corrupt-package":
            corrupted = bytearray(package)
            corrupted[len(corrupted) // 2] ^= 0xFF
            try:
                install_socket(control, bytes(corrupted), args.build_id, timeout=args.timeout, digest=digest)
            except InstallerError as error:
                assert "digest" in str(error), str(error)
                print(f"installer rejected corrupted package: {error}")
            else:
                raise AssertionError("installer accepted a corrupted package")
        else:
            result = install_socket(control, package, args.build_id, timeout=args.timeout)
            print(f"installer accepted {result['bytes']} bytes sha256={result['sha256']}")

        marker = "NXA_WEBVM_READY installed" if args.expect == "success" else "NXA_WEBVM_READY failed"
        boot = guest.wait(marker, args.timeout)
        print(f"boot marker after {time.monotonic() - started:.1f}s")
        assert "\n" in boot
        guest.wait("~ # ", 15, 0)

        since = guest.mark()
        guest.send(b"stty -echo rows 24 cols 80\r")
        guest.wait("~ # ", 5, since)

        if args.expect != "success":
            out = guest.line("ls -a /usr/bin; echo P1_BIN_LIST", "P1_BIN_LIST", 15)
            assert ".nxa-install-" not in out, out
            if args.preserve_marker:
                out = guest.line("cat /usr/bin/nxa; echo P1_PRESERVED", "P1_PRESERVED", 15)
                assert args.preserve_marker in out, out
                print("prior nxa preserved after rejected package")
            else:
                out = guest.line("test ! -e /usr/bin/nxa && echo P1_NO_NXA", "P1_NO_NXA", 15)
                assert "P1_NO_NXA" in out, out
                print("no nxa installed after rejected package")
            guest.line("echo P1_FAIL_PATH_DONE", "P1_FAIL_PATH_DONE", 15)
            return 0

        # P2 channels: TUI on hvc1, Shell on hvc2, Web proxy on hvc3.
        shell = PtyChannel(channel=extra_channels[1])
        rows, cols = shell.attach()
        assert (rows, cols) == (24, 80), (rows, cols)
        shell.line('echo PTY_SHELL_"OK"')
        assert b"PTY_SHELL_OK" in shell.wait_for(b"PTY_SHELL_OK", 10)
        shell.line('uname -m; id -un; pwd; echo PTY_INFO_"DONE"')
        shell_info = shell.wait_for(b"PTY_INFO_DONE", 10)
        assert b"i686" in shell_info and b"nxa" in shell_info and b"/workspace" in shell_info, shell_info
        shell.line(
            "touch /workspace/tmpfs-flags.txt; "
            "chattr +d /workspace/tmpfs-flags.txt; "
            "lsattr /workspace/tmpfs-flags.txt; "
            "chattr -d /workspace/tmpfs-flags.txt; echo P1_LSATTR_\"DONE\""
        )
        lsattr_output = shell.wait_for(b"P1_LSATTR_DONE", 10)
        assert b"lsattr:" not in lsattr_output and b"chattr:" not in lsattr_output, lsattr_output
        shell.line(
            "bwrap --die-with-parent --new-session --unshare-all --proc /proc --dev /dev "
            "--ro-bind / / /bin/sh -c 'echo NXA_BWRAP_OK' 2>&1; echo NXA_BWRAP_\"EXIT\"=$?"
        )
        bwrap_as_nxa = shell.wait_for(b"NXA_BWRAP_EXIT=", 10)
        assert b"NXA_BWRAP_OK" in bwrap_as_nxa and b"NXA_BWRAP_EXIT=0" in bwrap_as_nxa, bwrap_as_nxa
        # Ctrl-C, UTF-8 and a 6000-byte paste split across channel frames.
        shell.line('echo SLEEP_"READY"; sleep 30')
        shell.wait_for(b"SLEEP_READY", 10)
        time.sleep(0.3)
        shell.send(b"\x03")
        time.sleep(0.3)
        shell.line('echo PTY_CTRL_"C"')
        assert b"PTY_CTRL_C" in shell.wait_for(b"PTY_CTRL_C", 10)
        shell.line('printf "héllo 世界\\n"; echo PTY_UTF8_"DONE"')
        utf8_output = shell.wait_for(b"PTY_UTF8_DONE", 5)
        assert "héllo 世界".encode() in utf8_output, utf8_output
        shell.line('stty -icanon -echo; echo PTY_STTY_"RAW"')
        shell.wait_for(b"PTY_STTY_RAW", 5)
        shell.line('head -c 6000 > /tmp/paste.bin; echo PTY_PASTE_"DONE"')
        time.sleep(0.15)
        shell.send(b"A" * 6000)
        shell.wait_for(b"PTY_PASTE_DONE", 10)
        shell.line('stty icanon echo; echo PTY_STTY_"BACK"')
        shell.wait_for(b"PTY_STTY_BACK", 5)
        shell.line('sha256sum /tmp/paste.bin; echo PTY_PASTE_"SUM"')
        paste_sum = shell.wait_for(b"PTY_PASTE_SUM", 5)
        assert hashlib.sha256(b"A" * 6000).hexdigest().encode() in paste_sum, paste_sum
        print("PTY Shell: Ctrl-C, UTF-8 and 6000-byte multi-frame paste passed")
        # vi in the Shell PTY, then read the file back through the same PTY.
        shell.resize(24, 80)
        shell.line("vi /workspace/pty.txt")
        shell.wait_for(b"pty.txt", 10)
        time.sleep(0.2)
        for keys in (b"i", b"pty-works", b"\x1b"):
            shell.send(keys)
            time.sleep(0.3)
        shell.send(b":wq\r")
        shell.wait_for(b"/workspace $ ", 10)
        time.sleep(0.2)
        shell.read_available(0.2)
        shell.line('cat /workspace/pty.txt; echo PTY_VI_"DONE"')
        vi_output = shell.wait_for(b"PTY_VI_DONE", 10)
        assert b"pty-works" in vi_output, vi_output
        # A process keeps running while detached (view hidden); output written
        # during the detached interval is buffered and delivered on re-attach.
        shell.line("(sleep 1; echo PTY_MID_\"OUTPUT\"; sleep 2; echo PTY_PERSIST_\"OK\") &")
        shell.detach()
        time.sleep(3.5)
        assert shell.attach() == (24, 80)
        persisted = shell.wait_for(b"PTY_PERSIST_OK", 10)
        assert b"PTY_MID_OUTPUT" in persisted and b"PTY_PERSIST_OK" in persisted, persisted
        print("PTY Shell: attach, vi, resize, detach/re-attach persistence passed")

        tui = PtyChannel(channel=extra_channels[0])
        tui.attach()
        tui_output = bytearray()
        tui_deadline = time.monotonic() + 15
        while time.monotonic() < tui_deadline:
            tui_output.extend(tui.read_available(0.2))
            if b"\x1b[" in tui_output and b"nxa" in tui_output:
                break
        assert b"\x1b[" in tui_output and b"nxa" in tui_output, bytes(tui_output[-500:])
        tui.resize(30, 100)
        resized = tui.read_available(1.0)
        tui.detach()
        assert tui.attach() == (30, 100)
        after_attach = tui.read_available(0.5)
        assert len(resized) + len(after_attach) > 0
        print("PTY TUI: render, resize, detach/re-attach passed")

        web = WebChannel(channel=extra_channels[2])
        exercise_quickjs(shell, web)
        status, health_body = web.request("GET", "/health", timeout=20)
        assert status == 200 and b'"status":"ok"' in health_body.replace(b" ", b""), (status, health_body)
        status, config_body = web.request("GET", "/config", timeout=20)
        assert status == 200 and config_body.startswith(b"{"), (status, config_body[:300])
        # Native server framing/auth/origin protections must still apply when
        # requests travel through the local proxy channel.
        page = web.stream("GET", "/")
        assert page.status(10) == 200
        assert page.headers.get("x-frame-options", "").upper() == "DENY", page.headers
        assert "frame-ancestors 'none'" in page.headers.get("content-security-policy", ""), page.headers
        assert len(page.read_all(15)) > 1000
        status, denied = web.request("GET", "/config", headers={"Origin": "http://evil.example"}, timeout=20)
        assert status == 403, (status, denied)
        status, spoofed = web.request(
            "GET", "/config",
            headers={"Authorization": "Bearer " + "00" * 32, "Host": "evil.test"},
            timeout=20,
        )
        assert status == 200, (status, spoofed)
        print("Web channel: authenticated API, native headers, origin check and header rewrite passed")

        if args.with_guest_port:
            exercise_guest_port_proxy(web)
        else:
            expect_channel_error(
                lambda: web.request("GET", "/hello", timeout=20, port=18080),
                "guest port not allowed",
            )
            print("Guest port proxy: production allowlist defaults to denying port 18080")

        if args.with_mock:
            exercise_mock_provider(shell, web)

        # Shell exit + restart on the same persistent channel.
        shell.line("exit")
        exit_code = shell.wait_exit(10)
        assert exit_code == 0, exit_code
        assert shell.restart() == (24, 80)
        shell.line('echo PTY_RESTAR"TED"')
        assert b"PTY_RESTARTED" in shell.wait_for(b"PTY_RESTARTED", 10)
        shell.detach()
        assert shell.attach() == (24, 80)
        shell.detach()
        print("PTY Shell: exit and restart passed")

        out = guest.line("echo P1_SHELL_READY", "P1_SHELL_READY")
        assert "P1_SHELL_READY" in out

        out = guest.line(
            "uname -m; nxa -V; nxa --help | head -1; echo P1_CLI_DONE",
            "P1_CLI_DONE",
        )
        assert "i686" in out, out
        assert "nxa 0.5.2-beta.0" in out, out
        assert "Usage: nxa" in out, out
        print("CLI: i686 nxa version and help passed")

        guest.line(
            "printf 'alpha\\n' > /workspace/vi.txt; echo P0_FILE_READY",
            "P0_FILE_READY",
        )
        since = guest.mark()
        guest.send(b"vi /workspace/vi.txt\r")
        guest.wait("vi.txt", 10, since)
        time.sleep(0.2)
        for keys in (b"i", b"vi-works", b"\x1b", b":wq\r"):
            guest.send(keys)
            time.sleep(0.3)
        guest.wait("# ", 8, since)
        out = guest.line("cat /workspace/vi.txt; echo P0_VI_DONE", "P0_VI_DONE")
        assert "vi-works" in out and "alpha" in out, out
        print("vi: inserted text and saved through :wq")

        token = "ab" * 32
        guest.line(f"export NXA_TOKEN={token}; echo P0_TOKEN_SET", "P0_TOKEN_SET")
        out = guest.line(
            "(cd /workspace && nxa server --port 0 --tools fake "
            ">/tmp/server.log 2>&1) & sleep 3; cat /tmp/server.log; echo P0_SERVER_LOG",
            "P0_SERVER_LOG",
            20,
        )
        match = re.search(r"127\.0\.0\.1:(\d+)", out)
        assert match, out
        port = int(match.group(1))
        out = guest.line(
            f"wget -qO- http://127.0.0.1:{port}/health; echo; echo P0_HEALTH_DONE",
            "P0_HEALTH_DONE",
            20,
        )
        assert '"status":"ok"' in out.replace(" ", ""), out
        out = guest.line(
            f"wget -qO /tmp/web.html http://127.0.0.1:{port}/ && "
            f"wc -c /tmp/web.html; echo P0_WEB_DONE",
            "P0_WEB_DONE",
            20,
        )
        count = re.search(r"(\d+)\s+/tmp/web\.html", out)
        assert count and int(count.group(1)) > 1000, out
        print(f"Web: server on {port}, health ok, embedded page {count.group(1)} bytes")

        out = guest.line(
            "test -x /usr/bin/bwrap && bwrap --version; echo P1_BWRAP_DONE",
            "P1_BWRAP_DONE",
            15,
        )
        assert "bubblewrap" in out, out
        bwrap = (
            "bwrap --die-with-parent --new-session --unshare-all "
            "--proc /proc --dev /dev --ro-bind / / --bind /workspace /workspace "
            "--tmpfs /tmp --chdir /workspace"
        )
        out = guest.line(
            f"{bwrap} /bin/sh -c 'echo sandbox > /workspace/sandbox.txt; "
            "echo private > /tmp/bwrap-tmp.txt; test -f /tmp/bwrap-tmp.txt && echo BWRAP_WRITE_OK'; "
            "echo P1_BWRAP_WRITE_DONE",
            "P1_BWRAP_WRITE_DONE",
            20,
        )
        assert "BWRAP_WRITE_OK" in out, out
        out = guest.line(
            "test ! -e /tmp/bwrap-tmp.txt && echo BWRAP_TMP_PRIVATE_OK; echo P1_BWRAP_TMP_DONE",
            "P1_BWRAP_TMP_DONE",
            15,
        )
        assert "BWRAP_TMP_PRIVATE_OK" in out, out
        out = guest.line(
            f"{bwrap} /bin/sh -c 'touch /etc/nxa-denied 2>/dev/null; "
            "test ! -e /etc/nxa-denied && echo BWRAP_RO_OK'; echo P1_BWRAP_RO_DONE",
            "P1_BWRAP_RO_DONE",
            20,
        )
        assert "BWRAP_RO_OK" in out, out
        out = guest.line(
            f"{bwrap} /bin/sh -c 'wget -T 1 -qO- http://127.0.0.1:{port}/health "
            ">/dev/null 2>&1; test $? -ne 0 && echo BWRAP_NET_DENIED_OK'; echo P1_BWRAP_NET_DONE",
            "P1_BWRAP_NET_DONE",
            20,
        )
        assert "BWRAP_NET_DENIED_OK" in out, out
        out = guest.line(
            "bwrap --die-with-parent --new-session --unshare-all --share-net "
            "--proc /proc --dev /dev --ro-bind / / "
            f"/bin/sh -c 'wget -qO- http://127.0.0.1:{port}/health' "
            "| grep -q '\"status\":\"ok\"' && echo BWRAP_SHARED_NET_OK; echo P1_BWRAP_SHARED_DONE",
            "P1_BWRAP_SHARED_DONE",
            20,
        )
        assert "BWRAP_SHARED_NET_OK" in out, out
        out = guest.line(
            f"({bwrap} /bin/sh -c 'sleep 29 & wait' & child=$!; sleep 1; "
            "kill -TERM \"$child\" 2>/dev/null; sleep 1; "
            "if ps | grep -q '[s]leep 29'; then echo BWRAP_TEARDOWN_FAIL; "
            "else echo BWRAP_TEARDOWN_OK; fi); echo P1_BWRAP_TEARDOWN_DONE",
            "P1_BWRAP_TEARDOWN_DONE",
            20,
        )
        assert "BWRAP_TEARDOWN_OK" in out, out
        print("Sandbox: bubblewrap userns/mount/tmp/net/teardown isolation checks passed")

        raw_since = len(guest.raw)
        only_since = guest.mark()
        guest.send(b"nxa tui\r")
        time.sleep(2)
        guest.pump(0.2)
        tui_bytes = bytes(guest.raw[raw_since:])
        assert len(tui_bytes) > 100, guest.plain[-2000:]
        # The onboarding dialog must be dismissed before Ctrl-C reaches the
        # main screen; repeated Ctrl-C is the documented deliberate quit.
        for _ in range(3):
            guest.send(b"\x03")
            time.sleep(0.4)
        guest.wait("~ # ", 10, only_since)
        out = guest.line("echo P0_TUI_RETURNED", "P0_TUI_RETURNED", 15)
        assert "P0_TUI_RETURNED" in out
        print(f"TUI: rendered {len(tui_bytes)} serial bytes and returned to shell")

        guest.line("echo P1_ALL_DONE", "P1_ALL_DONE")
        print(f"P1 guest smoke passed in {time.monotonic() - started:.1f}s")
        return 0
    except Exception as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    finally:
        for channel in extra_channels:
            channel.close()
        if control is not None:
            control.close()
        guest.close()
        for channel_socket in channel_sockets:
            try:
                os.unlink(channel_socket)
            except FileNotFoundError:
                pass


if __name__ == "__main__":
    sys.exit(main())
