#!/usr/bin/env python3
"""Drive a real i686 guest over ttyS0 and verify the P0 commands.

This script runs QEMU (use a Linux builder on hosts that cannot run it
natively). It does not emulate command results: each assertion waits for
bytes produced by the guest. ANSI escapes are stripped only for matching.
"""

from __future__ import annotations

import argparse
import os
import re
import select
import subprocess
import sys
import time
from pathlib import Path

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


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--qemu", default="qemu-system-i386")
    parser.add_argument("--kernel", type=Path, required=True)
    parser.add_argument("--initrd", type=Path, required=True)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument("--memory", default="64M")
    parser.add_argument("--timeout", type=float, default=90)
    args = parser.parse_args()

    args.log.parent.mkdir(parents=True, exist_ok=True)
    argv = [
        args.qemu,
        "-nographic",
        "-monitor", "none",
        "-no-reboot",
        "-m", args.memory,
        "-kernel", str(args.kernel),
        "-initrd", str(args.initrd),
        "-append", "console=ttyS0,115200 rdinit=/sbin/init panic=-1",
    ]
    guest = Guest(argv, args.log)
    started = time.monotonic()
    try:
        boot = guest.wait("NXA_WEBVM_READY", args.timeout)
        print(f"boot marker after {time.monotonic() - started:.1f}s")
        assert "\n" in boot
        guest.wait("~ # ", 15, 0)

        since = guest.mark()
        guest.send(b"stty -echo rows 24 cols 80\r")
        guest.wait("~ # ", 5, since)

        out = guest.line("echo P0_SHELL_READY", "P0_SHELL_READY")
        assert "P0_SHELL_READY" in out

        out = guest.line(
            "uname -m; nxa -V; nxa --help | head -1; echo P0_CLI_DONE",
            "P0_CLI_DONE",
        )
        assert "i686" in out, out
        assert "nxa 0.5.1-beta.2" in out, out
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

        guest.line("echo P0_ALL_DONE", "P0_ALL_DONE")
        print(f"P0 guest smoke passed in {time.monotonic() - started:.1f}s")
        return 0
    except Exception as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    finally:
        guest.close()


if __name__ == "__main__":
    sys.exit(main())
