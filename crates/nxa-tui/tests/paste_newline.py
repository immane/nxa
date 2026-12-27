"""Real PTY check for multicall TUI paste, newlines, queue and steer.

Runs the multicall `nxa tui` path against a loopback Chat Completions
fixture. No live provider, user state, or Cargo build step is used here.

Run with:
    python3 -B crates/nxa-tui/tests/paste_newline.py target/debug/nxa --multicall
"""

from contextlib import contextmanager
import http.server
import json
from pathlib import Path
import sys
import tempfile
import threading
import time

from stage3_parity import (Provider, Tui, last_user_text, prepare_home,
                           text_sse, tool_call_sse, write_config)

PASTED = b"paste-alpha\r\npaste-beta\npaste-gamma"
PASTED_DRAFT = "paste-alpha\npaste-beta\npaste-gamma"
TAIL = "shift-tail"
EXPECTED_PASTE = PASTED_DRAFT + "\n" + TAIL
ACTIVE_PROMPT = "hold-active-run"
QUEUED_CTRL = "queued-via-ctrl"
QUEUED_CMD = "queued-via-cmd"
STEER_PROMPT = "steer-now"


class PasteProvider(Provider):
    requests = []
    errors = []
    lock = threading.Lock()
    release = threading.Event()
    active_started = threading.Event()
    stop = threading.Event()

    def log_message(self, *_args):
        pass

    def do_POST(self):
        try:
            assert self.path == "/v1/chat/completions", self.path
            size = int(self.headers["Content-Length"])
            assert 0 < size <= 1024 * 1024, size
            payload = json.loads(self.rfile.read(size))
            prompt = last_user_text(payload)
            with self.lock:
                type(self).requests.append((prompt, payload))
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            if prompt == ACTIVE_PROMPT:
                self.active_started.set()
                while not self.release.is_set() and not self.stop.is_set():
                    self.release.wait(0.05)
                if not self.stop.is_set():
                    # A safe tool boundary lets steering deliver before the
                    # runtime's next provider request in the same run.
                    self.wfile.write(tool_call_sse(
                        "fixture-probe-1", "fixture_probe", {}))
                    self.wfile.flush()
            elif prompt == STEER_PROMPT:
                self.wfile.write(text_sse("steered continuation complete"))
                self.wfile.flush()
            elif prompt == EXPECTED_PASTE:
                self.wfile.write(text_sse("paste fixture complete"))
                self.wfile.flush()
            else:
                self.wfile.write(text_sse("unexpected fixture prompt"))
                self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception as error:
            with self.lock:
                type(self).errors.append(repr(error))


@contextmanager
def provider_fixture():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), PasteProvider)
    server.daemon_threads = True
    PasteProvider.requests = []
    PasteProvider.errors = []
    PasteProvider.lock = threading.Lock()
    PasteProvider.release = threading.Event()
    PasteProvider.active_started = threading.Event()
    PasteProvider.stop = threading.Event()
    Provider.endpoint = "http://127.0.0.1:%d/v1" % server.server_port
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        yield PasteProvider
    finally:
        PasteProvider.stop.set()
        PasteProvider.release.set()
        server.shutdown()
        server.server_close()
        worker.join(timeout=5)
        assert not worker.is_alive(), "provider fixture failed to stop"


def recorded_requests():
    with PasteProvider.lock:
        return list(PasteProvider.requests)


def wait(tui, predicate, label, timeout=15):
    end = time.monotonic() + timeout
    while not predicate():
        assert not PasteProvider.errors, PasteProvider.errors
        assert tui.proc.poll() is None, (label, tui.proc.returncode,
                                         tui.captured[-2000:])
        assert time.monotonic() < end, (label, tui.captured[-4000:])
        tui.drain(0.1)


def quiet(tui, seconds):
    tui.drain(seconds)
    assert not PasteProvider.errors, PasteProvider.errors


def row_with(tui, text):
    rows = [index for index in range(len(tui.screen.cells))
            if text in tui.row(index)]
    assert len(rows) == 1, (text, rows, ["".join(row) for row in tui.screen.cells])
    return rows[0]


def check(binary):
    with tempfile.TemporaryDirectory(prefix="nxa-paste-newline-") as root, provider_fixture():
        home, workspace = prepare_home(Path(root), "multicall")
        config = write_config(home)
        tui = Tui(binary, "multicall", home, workspace, config)
        try:
            wait(tui, lambda: tui.contains("composer (fixed)") and tui.contains("m1 @ p"),
                 "first frame")
            assert b"\x1b[?2004h" in tui.captured, "bracketed paste was not enabled"
            assert not recorded_requests()

            # Bracketed paste must remain draft text until manual Enter.
            tui.write(b"\x1b[200~" + PASTED + b"\x1b[201~")
            wait(tui, lambda: all(tui.contains(part) for part in
                                  ("paste-alpha", "paste-beta", "paste-gamma")),
                 "pasted multiline draft")
            tui.write(b"\x1b[13;2u" + TAIL.encode())
            wait(tui, lambda: tui.contains(TAIL), "Shift+Enter newline and tail")
            lines = [row_with(tui, part) for part in
                     ("paste-alpha", "paste-beta", "paste-gamma", TAIL)]
            assert len(set(lines)) == 4, ("draft did not keep separate rows", lines)
            quiet(tui, 0.8)
            assert not recorded_requests(), ("paste or Shift+Enter submitted early",
                                             recorded_requests())

            tui.write(b"\r")
            wait(tui, lambda: len(recorded_requests()) == 1,
                 "one provider request after Enter")
            wait(tui, lambda: tui.status() == "finished: Completed", "paste run complete")
            quiet(tui, 0.4)
            requests = recorded_requests()
            assert len(requests) == 1, [prompt for prompt, _ in requests]
            assert requests[0][0] == EXPECTED_PASTE, requests[0][0]

            # Active run: Ctrl/Cmd+Enter queues locally; Enter stages steering.
            before_active = len(requests)
            tui.submit(ACTIVE_PROMPT)
            wait(tui, lambda: PasteProvider.active_started.is_set()
                 and len(recorded_requests()) == before_active + 1
                 and tui.status() == "running", "active provider request")
            wait(tui, lambda: "Enter steer" in tui.row(-3), "active composer hint")

            tui.write(QUEUED_CTRL.encode())
            wait(tui, lambda: tui.contains(QUEUED_CTRL), "Ctrl+Enter queue draft")
            tui.write(b"\x1b[13;5u")
            wait(tui, lambda: tui.contains(":queue 1")
                 and not tui.contains(QUEUED_CTRL), "Ctrl+Enter queue")
            quiet(tui, 0.4)
            assert len(recorded_requests()) == before_active + 1, (
                "Ctrl+Enter issued a provider request", recorded_requests())

            tui.write(QUEUED_CMD.encode())
            wait(tui, lambda: tui.contains(QUEUED_CMD), "Cmd+Enter queue draft")
            tui.write(b"\x1b[13;9u")
            wait(tui, lambda: tui.contains(":queue 2")
                 and not tui.contains(QUEUED_CMD), "Cmd+Enter queue")
            quiet(tui, 0.4)
            assert len(recorded_requests()) == before_active + 1, (
                "Cmd+Enter issued a provider request", recorded_requests())

            tui.command("queue")
            wait(tui, lambda: tui.contains("1. Task") and tui.contains("2. Task")
                 and tui.contains(QUEUED_CTRL) and tui.contains(QUEUED_CMD),
                 ":queue overlay")
            tui.write(b"\x1b")
            wait(tui, lambda: not tui.contains("1. Task"), "dismiss :queue overlay")
            # Already in normal mode: another ESC can merge with ':' as Alt+:.
            tui.write(b":queue clear\r")
            wait(tui, lambda: tui.contains("Waiting prompts cleared.")
                 and ":queue " not in tui.row(0), "clear queue")
            quiet(tui, 0.3)
            assert len(recorded_requests()) == before_active + 1

            tui.write(b"i")
            wait(tui, lambda: "Enter steer" in tui.row(-3), "steer composer focus")
            tui.write(STEER_PROMPT.encode())
            wait(tui, lambda: tui.contains(STEER_PROMPT), "steer draft")
            tui.write(b"\r")
            wait(tui, lambda: tui.contains("Steer pending"), "steer staged")
            quiet(tui, 0.4)
            assert len(recorded_requests()) == before_active + 1, (
                "steer issued a provider request before the next boundary",
                recorded_requests())
            assert tui.status() == "running"

            PasteProvider.release.set()
            wait(tui, lambda: len(recorded_requests()) == before_active + 2,
                 "steered continuation request")
            wait(tui, lambda: tui.status() == "finished: Completed",
                 "steered run complete")
            quiet(tui, 0.4)
            requests = recorded_requests()
            assert len(requests) == before_active + 2, [prompt for prompt, _ in requests]
            assert requests[before_active][0] == ACTIVE_PROMPT
            assert requests[before_active + 1][0] == STEER_PROMPT
            assert tui.contains(STEER_PROMPT)
            assert not tui.contains("Steer not confirmed")
            assert not any(prompt in (QUEUED_CTRL, QUEUED_CMD)
                           for prompt, _ in requests)
            assert not PasteProvider.errors, PasteProvider.errors
            tui.quit()
        finally:
            PasteProvider.release.set()
            tui.close()
    print("multicall TUI paste, Shift+Enter, :queue and steer: PASS")


if __name__ == "__main__":
    args = [arg for arg in sys.argv[1:] if arg != "--multicall"]
    if len(args) != 1:
        raise SystemExit("usage: paste_newline.py /path/to/nxa [--multicall]")
    check(str(Path(args[0]).resolve()))
