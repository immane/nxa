"""Real PTY input during bounded loopback SSE traffic; no live provider calls."""

from contextlib import ExitStack
import fcntl
import http.server
import json
import os
from pathlib import Path
import pty
import re
import secrets
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools" / "perf"))
from readiness import ProbeScreen


CHILD_DIAGNOSTIC = b"nxa-headless: nxa-runtime: context budget"


def stop_target(proc):
    if proc.poll() is not None:
        return
    os.killpg(proc.pid, signal.SIGTERM)
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.wait(timeout=5)


def check(binary, controlling=False, backend="in-process", redirect_stderr=False, entry="standalone"):
    if entry != "standalone":
        assert backend == "stdio"
    stop = threading.Event()
    sent = []
    errors = []

    class Provider(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            try:
                assert self.path == "/v1/chat/completions", self.path
                size = int(self.headers["Content-Length"])
                assert 0 < size <= 1024 * 1024, size
                self.rfile.read(size)
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                for index in range(10000):
                    if stop.is_set():
                        break
                    chunk = {"id": "pressure", "object": "chat.completion.chunk",
                             "choices": [{"index": 0, "delta": {
                                 "content": "stream-%04d " % index},
                                 "finish_reason": None}]}
                    self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
                    self.wfile.flush()
                    sent.append(index)
                    stop.wait(0.001)
            except (BrokenPipeError, ConnectionResetError):
                # Cancellation closes the provider connection deliberately.
                pass
            except Exception as error:
                errors.append(repr(error))

    server = http.server.HTTPServer(("127.0.0.1", 0), Provider)
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    proc = None
    master = slave = None
    try:
        with ExitStack() as cleanup:
            root = cleanup.enter_context(tempfile.TemporaryDirectory(prefix="nxa-input-pressure-"))
            config = {
                "revision": 2,
                "providers": [{"id": "p", "display_name": "Local fixture",
                               "adapter": "direct", "protocol": "chat_completions",
                               "endpoint": "http://127.0.0.1:%d/v1" % server.server_port,
                               "credential": {"env": "TEST_PROVIDER_KEY"},
                               "default_model": "model"}],
                "models": [{"id": "m", "provider": "p", "name": "model"}],
                "favourites": [], "recent": [],
            }
            path = Path(root) / "config.json"
            path.write_text(json.dumps(config))
            prefs = Path(root) / "tui.json"
            prefs.write_text(json.dumps({"revision": 1, "session": {"shared_default_project": root}}))
            env = {"HOME": root, "XDG_CONFIG_HOME": root + "/config",
                   "NXA_TUI_CONFIG": str(prefs),
                   "XDG_STATE_HOME": root + "/state", "XDG_DATA_HOME": root + "/data",
                   "XDG_CACHE_HOME": root + "/cache", "NXA_CONFIG": str(path),
                   "TERM": "xterm-256color", "TEST_PROVIDER_KEY": "synthetic",
                   "PATH": os.environ.get("PATH", "/usr/bin:/bin")}
            master, slave = pty.openpty()
            # A readiness observer must not change the stdin file description
            # used by Crossterm. Keep an alias to detect flag changes in-child.
            input_monitor = os.dup(slave)
            cleanup.callback(os.close, input_monitor)
            input_flags = fcntl.fcntl(input_monitor, fcntl.F_GETFL)
            terminal_mask = termios.ECHO | termios.ICANON
            initial_terminal_flags = termios.tcgetattr(input_monitor)[3] & terminal_mask
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
            # The helper acquires the controlling terminal after exec, avoiding
            # Python preexec_fn in this multithreaded fixture.
            command = [binary]
            if entry == "multicall":
                command.append("tui")
            elif entry == "standalone":
                command.extend(["--backend", backend])
            if controlling:
                command = [sys.executable, __file__, "--controlling-child", *command]
            diagnostics = cleanup.enter_context(tempfile.TemporaryFile()) if redirect_stderr else None
            proc = subprocess.Popen(command, stdin=slave, stdout=slave,
                                    stderr=diagnostics if diagnostics is not None else slave,
                                    env=env, cwd=root, start_new_session=True)
            cleanup.callback(stop_target, proc)
            os.close(slave)
            slave = None
            screen = ProbeScreen(120, 40)
            captured = bytearray()

            def latest_visible_fragment():
                indices = re.findall(r"stream-(\d+)", "\n".join(
                    "".join(row) for row in screen.cells))
                return max(map(int, indices), default=-1)

            def read_frame():
                if select.select([master], [], [], 0.05)[0]:
                    data = os.read(master, 65536)
                    screen.feed(data)
                    captured.extend(data)
                    assert CHILD_DIAGNOSTIC not in captured, "child diagnostics leaked onto the PTY"
                    del captured[:-65536]

            def await_condition(condition, label):
                deadline = time.monotonic() + 10
                while not condition():
                    assert not errors, errors
                    assert proc.poll() is None, (label, proc.returncode, captured[-2000:])
                    assert time.monotonic() < deadline, (label, captured[-2000:])
                    read_frame()

            def run_command(text):
                os.write(master, b"\x1b")
                await_condition(lambda: "Type i / o to edit" in "".join(screen.cells[-3]),
                                "normal mode")
                os.write(master, b":")
                await_condition(lambda: "".join(screen.cells[-1]).startswith(":▊"),
                                "command prompt")
                os.write(master, text + b"\r")

            def cancelled():
                return "finished: Cancelled" in "".join(screen.cells[-1])

            await_condition(lambda: screen.contains("composer (fixed)"), "first frame")
            observed_flags = fcntl.fcntl(input_monitor, fcntl.F_GETFL)
            # macOS may add private tty flags during terminal setup. Compare
            # the shared NONBLOCK bit that reopening/dup-based observers affect.
            assert observed_flags & os.O_NONBLOCK == input_flags & os.O_NONBLOCK, (
                "stdin NONBLOCK changed", input_flags, observed_flags)
            if sys.platform.startswith("linux"):
                assert not screen.contains("native input readiness unavailable"), "native input fallback"
            assert not termios.tcgetattr(master)[3] & termios.ECHO, "PTY echo must be off"
            os.write(master, b"exercise streaming pressure\r")
            await_condition(lambda: len(sent) >= 32 and screen.contains("stream-"),
                            "visible streaming output")
            # Eighty characters exceed the frontend's 32-key batch bound but
            # fit on one composer row. Verify the entire ordered burst, not echo.
            marker = secrets.token_hex(40)
            before = len(sent)
            started = time.monotonic()
            os.write(master, marker.encode())
            await_condition(lambda: screen.contains(marker), "complete composer burst")
            elapsed = (time.monotonic() - started) * 1000
            assert not termios.tcgetattr(master)[3] & termios.ECHO
            await_condition(lambda: latest_visible_fragment() > before + 32,
                            "frontend output progress during input")
            os.write(master, b"\x03")  # Clear the draft before requesting cancellation.
            await_condition(lambda: not screen.contains(marker), "clear composer")

            run_command(b"session new")
            await_condition(lambda: screen.contains("sess:s2"), "second slot")
            before = len(sent)
            await_condition(lambda: len(sent) > before + 16, "background provider progress")
            assert not screen.contains("stream-"), "background output leaked into the new slot"
            run_command(b"session switch s1")
            await_condition(lambda: screen.contains("sess:s1") and screen.contains("stream-"),
                            "switch back to the streaming slot")
            os.write(master, b"\x03")
            cancel_started = time.monotonic()
            await_condition(cancelled, "cancelled terminal outcome")
            cancel_elapsed = (time.monotonic() - cancel_started) * 1000

            # A second slot goes through a separate session.create path. It
            # must also submit using the backend's identity, not the UI label.
            run_command(b"session switch s2")
            await_condition(lambda: screen.contains("sess:s2"), "second slot")
            os.write(master, b"i")
            await_condition(lambda: screen.contains("Type a task or ask a question"),
                            "second slot composer")
            before = len(sent)
            os.write(master, b"exercise second slot\r")
            await_condition(lambda: len(sent) >= before + 32 and screen.contains("stream-"),
                            "visible streaming output in second slot")
            os.write(master, b"\x03")
            await_condition(cancelled, "cancelled second slot")
            run_command(b"q")
            # Keep reading while the TUI restores the terminal: a full PTY
            # output buffer can otherwise block the exit we are testing.
            deadline = time.monotonic() + 10
            while proc.poll() is None and time.monotonic() < deadline:
                read_frame()
            assert proc.returncode == 0, ("TUI did not quit cleanly", captured[-2000:])
            assert termios.tcgetattr(input_monitor)[3] & terminal_mask == initial_terminal_flags, (
                "TUI did not restore terminal echo and canonical mode")
            if diagnostics is not None:
                diagnostics.seek(0)
                assert CHILD_DIAGNOSTIC in diagnostics.read(), "child diagnostics lost from redirected stderr"
            assert not errors, errors
            print(json.dumps({"backend": backend, "burst_chars": len(marker),
                              "burst_response_ms": elapsed,
                              "provider_fragments": len(sent), "cancelled": True,
                              "controlling_terminal": controlling,
                              "redirected_stderr": redirect_stderr,
                              "cancel_response_ms": cancel_elapsed}),
                  flush=True)
    finally:
        stop.set()
        for fd in (master, slave):
            if fd is not None:
                os.close(fd)
        server.shutdown()
        server.server_close()
        worker.join(timeout=5)
        assert not worker.is_alive(), "provider fixture failed to stop"


if __name__ == "__main__":
    if sys.argv[1] == "--controlling-child":
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)
        os.execv(sys.argv[2], sys.argv[2:])
    if sys.argv[2:] == ["--multicall"]:
        check(sys.argv[1], backend="stdio", entry="multicall")
    elif sys.argv[2:] == ["--installed"]:
        check(sys.argv[1], backend="stdio", entry="installed")
    else:
        check(sys.argv[1])
        if sys.argv[2:] == ["--both"]:
            check(sys.argv[1], controlling=True)
        elif sys.argv[2:] == ["--compare-backends"]:
            check(sys.argv[1], backend="stdio")
            check(sys.argv[1], backend="stdio", redirect_stderr=True)
