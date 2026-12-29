#!/usr/bin/env python3
"""Exercise installed Windows revision-6 history commands on disposable data."""

import argparse
import ctypes
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import re
import shutil
import subprocess
import tempfile
import threading
import time
import uuid


HELLO = {
    "v": 1,
    "kind": "hello",
    "protocol": {"min": 1, "max": 1},
    "client": "windows-installed-smoke",
}
CREDENTIAL_ENV = "NXA_WINDOWS_INSTALLED_SMOKE_KEY"
SECRET = "nxa-synthetic-installed-smoke-key"
TIMEOUT = 30
VERSION = re.compile(r"^\d+:\d+:w6-[0-9a-f]{64}$")


def resolved_local_app_data(env):
    """Resolve FOLDERID_LocalAppData with the synthetic profile environment."""
    if os.name != "nt":
        raise RuntimeError("the Windows installed-history smoke test requires Windows")
    saved = {key: os.environ.get(key) for key in ("USERPROFILE", "LOCALAPPDATA")}
    try:
        for key in saved:
            os.environ[key] = env[key]

        class Guid(ctypes.Structure):
            _fields_ = [
                ("data1", ctypes.c_uint32),
                ("data2", ctypes.c_uint16),
                ("data3", ctypes.c_uint16),
                ("data4", ctypes.c_ubyte * 8),
            ]

        guid = Guid.from_buffer_copy(
            uuid.UUID("{F1B32785-6FBA-4FCF-9D55-7B8E7F157091}").bytes_le
        )
        output = ctypes.c_wchar_p()
        lookup = ctypes.windll.shell32.SHGetKnownFolderPath
        lookup.argtypes = [
            ctypes.POINTER(Guid),
            ctypes.c_uint32,
            ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_wchar_p),
        ]
        lookup.restype = ctypes.c_long
        status = lookup(ctypes.byref(guid), 0, None, ctypes.byref(output))
        if status < 0:
            raise RuntimeError(f"FOLDERID_LocalAppData lookup failed: 0x{status & 0xFFFFFFFF:08x}")
        try:
            return Path(output.value)
        finally:
            free = ctypes.windll.ole32.CoTaskMemFree
            free.argtypes = [ctypes.c_void_p]
            free.restype = None
            free(ctypes.cast(output, ctypes.c_void_p))
    finally:
        for key, value in saved.items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value


def snapshot_tree(root):
    if not root.exists():
        return {}
    entries = {}
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root).as_posix()
        if path.is_dir():
            entries[relative] = None
        else:
            entries[relative] = path.read_bytes()
    return entries


class MockProvider:
    def __init__(self):
        self.requests = []
        self.lock = threading.Lock()
        provider = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args):
                pass

            def do_POST(self):
                length = int(self.headers.get("Content-Length", "0"))
                body = self.rfile.read(length)
                try:
                    request = json.loads(body)
                except ValueError:
                    request = None
                with provider.lock:
                    provider.requests.append(
                        (self.path, request, self.headers.get("Authorization"))
                    )
                    served = len(provider.requests)
                if self.path != "/v1/chat/completions" or request is None:
                    self.send_response(400)
                    self.send_header("Content-Length", "0")
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.close_connection = True
                    return
                payload = json.dumps(
                    {
                        "choices": [
                            {
                                "message": {
                                    "role": "assistant",
                                    "content": f"installed mock reply {served}",
                                },
                                "finish_reason": "stop",
                            }
                        ],
                        "usage": {"prompt_tokens": 2, "completion_tokens": 2},
                    }
                ).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(payload)
                self.close_connection = True

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    @property
    def endpoint(self):
        return f"http://127.0.0.1:{self.server.server_address[1]}/v1"

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


class Headless:
    def __init__(self, executable, args, env, cwd):
        self.process = subprocess.Popen(
            [str(executable), "headless", "--stdio", *args],
            cwd=cwd,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
        )
        self.frames = queue.Queue()
        self.pending = []
        self.transcript = []
        self.stderr_text = ""
        self.finished = False
        self.stdout_thread = threading.Thread(target=self._read_stdout, daemon=True)
        self.stderr_thread = threading.Thread(target=self._read_stderr, daemon=True)
        self.stdout_thread.start()
        self.stderr_thread.start()

    def _read_stdout(self):
        for line in self.process.stdout:
            self.transcript.append(line.rstrip("\r\n"))
            self.frames.put(("line", line.rstrip("\r\n")))
        self.frames.put(("eof", None))

    def _read_stderr(self):
        self.stderr_text = self.process.stderr.read()

    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc, traceback):
        if not self.finished:
            if self.process.poll() is None:
                self.process.kill()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                pass
            self._join()
            self.finished = True

    def _join(self):
        try:
            if self.process.stdin and not self.process.stdin.closed:
                self.process.stdin.close()
        except OSError:
            pass
        self.stdout_thread.join(timeout=5)
        self.stderr_thread.join(timeout=5)

    def _failure(self, reason):
        if self.process.poll() is None:
            self.process.kill()
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass
        self._join()
        self.finished = True
        transcript = "\n".join(self.transcript)
        raise RuntimeError(
            f"{reason}; exit={self.process.returncode}\nstderr:\n{self.stderr_text}\nstdout:\n{transcript}"
        )

    def send(self, message):
        try:
            self.process.stdin.write(
                json.dumps(message, separators=(",", ":")) + "\n"
            )
            self.process.stdin.flush()
        except OSError as error:
            self._failure(f"failed to write protocol frame: {error}")

    def wait_frame(self, predicate, context, timeout=TIMEOUT):
        deadline = time.monotonic() + timeout
        while True:
            for index, frame in enumerate(self.pending):
                if predicate(frame):
                    return self.pending.pop(index)
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                self._failure(f"timed out waiting for {context}")
            try:
                kind, value = self.frames.get(timeout=remaining)
            except queue.Empty:
                self._failure(f"timed out waiting for {context}")
            if kind == "eof":
                self._failure(f"stdout closed while waiting for {context}")
            try:
                frame = json.loads(value)
            except ValueError:
                self._failure(f"non-JSON protocol frame while waiting for {context}: {value!r}")
            self.pending.append(frame)

    def handshake(self):
        self.send(HELLO)
        ready = self.wait_frame(
            lambda frame: frame.get("kind") in ("ready", "protocol-error"),
            "handshake",
        )
        if ready.get("kind") != "ready":
            raise AssertionError(f"history startup failed: {ready}")
        capabilities = ready.get("capabilities")
        if not isinstance(capabilities, list) or "history" not in capabilities:
            raise AssertionError(f"history capability missing: {ready}")
        if ready.get("protocol") != 1:
            raise AssertionError(f"unexpected protocol: {ready}")
        return ready

    def call(self, frame_id, operation, fields, expected="accepted"):
        message = {"v": 1, "kind": "request", "id": frame_id, "op": operation}
        message.update(fields)
        self.send(message)
        reply = self.wait_frame(
            lambda frame: frame.get("kind") == "reply" and frame.get("id") == frame_id,
            f"reply {frame_id}",
        )
        if reply.get("reply") != expected:
            raise AssertionError(
                f"{operation} reply was {reply.get('reply')!r}, expected {expected!r}: {reply}"
            )
        return reply

    def finish(self, expected_code=0):
        try:
            if self.process.stdin and not self.process.stdin.closed:
                self.process.stdin.close()
        except OSError:
            pass
        try:
            code = self.process.wait(timeout=TIMEOUT)
        except subprocess.TimeoutExpired:
            self._failure("child did not exit after stdin closed")
        self._join()
        self.finished = True
        if code != expected_code:
            raise AssertionError(
                f"child exited {code}, expected {expected_code}\n"
                f"stderr:\n{self.stderr_text}\nstdout:\n{chr(10).join(self.transcript)}"
            )
        if SECRET in self.stderr_text or SECRET in "\n".join(self.transcript):
            raise AssertionError("synthetic credential leaked through stdio child outputs")


def check(executable):
    if os.name != "nt":
        raise SystemExit("check-windows-sessions.py requires native Windows")
    source = executable.resolve()
    if not source.is_file():
        raise SystemExit(f"missing installed CLI: {source}")

    # Keep the disposable tree short enough for Python file APIs on Windows
    # while still exercising Unicode and spaces in installation, profile and
    # checkout paths; the managed store appends long hexadecimal names.
    with tempfile.TemporaryDirectory(prefix="nxa-ws-") as temporary:
        root = Path(temporary)
        profile = root / "p 户"
        local = profile / "AppData" / "Local"
        roaming = profile / "AppData" / "Roaming"
        home = root / "h 户"
        project = root / "c 项"
        for directory in (local, roaming, home, project):
            directory.mkdir(parents=True, exist_ok=True)
        (project / "note.txt").write_text("synthetic installed smoke input\n", encoding="utf-8")
        staged = root / "in 装" / "nxa-cli.exe"
        staged.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, staged)

        env = os.environ.copy()
        for key in (
            "NXA_CONFIG",
            "NXA_WINDOWS_DESKTOP_HANDOFF",
            "NXA_WINDOWS_DESKTOP_LAUNCHER",
            "NXA_DESKTOP_LAUNCHER",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ):
            env.pop(key, None)
        env.update(
            {
                "USERPROFILE": str(profile),
                "LOCALAPPDATA": str(local),
                "APPDATA": str(roaming),
                "HOME": str(home),
                "XDG_CONFIG_HOME": str(home / "config"),
                "XDG_STATE_HOME": str(home / "state"),
                "XDG_DATA_HOME": str(home / "data"),
                "NO_PROXY": "127.0.0.1,localhost",
                "no_proxy": "127.0.0.1,localhost",
                CREDENTIAL_ENV: SECRET,
            }
        )
        resolved = resolved_local_app_data(env)
        if os.path.normcase(str(resolved.resolve())) != os.path.normcase(str(local.resolve())):
            raise RuntimeError(
                "Windows Known Folder lookup did not honor the disposable profile; "
                "run in an isolated disposable Windows profile or VM"
            )
        nxa_root = local / "nxa"

        def run_cli(args, code=0, extra_env=None):
            command_env = env if extra_env is None else {**env, **extra_env}
            result = subprocess.run(
                [str(staged), *args],
                cwd=root,
                env=command_env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=90,
            )
            if SECRET in result.stdout or SECRET in result.stderr:
                raise AssertionError(f"synthetic credential leaked by {args}")
            if result.returncode != code:
                raise AssertionError(
                    f"{args}: expected exit {code}, got {result.returncode}\n"
                    f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}"
                )
            return result

        print(run_cli(["--version"]).stdout.strip())

        clean_missing = run_cli(
            ["sessions", "list", "--project", str(project), "--json"], code=1
        )
        if "nxa sessions:" not in clean_missing.stderr:
            raise AssertionError(f"missing history lacked diagnostic: {clean_missing.stderr}")
        if nxa_root.exists():
            raise AssertionError("read-only inspection created the private history root")

        usage = run_cli(["sessions", "list", "--store", str(root)], code=2)
        if "Usage: nxa sessions" not in usage.stderr:
            raise AssertionError(f"Unix store selector was not refused as usage: {usage.stderr}")

        with Headless(
            staged,
            ["--history", str(project), "--strict-tools", "--tools-root", str(project)],
            env,
            root,
        ) as child:
            child.send(HELLO)
            error = child.wait_frame(
                lambda frame: frame.get("kind") in ("ready", "protocol-error"),
                "explicit history refusal",
            )
            if (
                error.get("kind") != "protocol-error"
                or error.get("code") != "startup-failed"
                or "explicit session history paths are unavailable on Windows"
                not in error.get("message", "")
            ):
                raise AssertionError(f"unexpected explicit-path refusal: {error}")
            child.finish(expected_code=1)
        if nxa_root.exists():
            raise AssertionError("refused explicit history path created the private root")

        tui_preferences = root / "tui-preferences.json"
        for preferences, expected in (
            (
                {"revision": 1, "session": {"source": "local"}},
                "session.source = local is unsupported",
            ),
            (
                {
                    "revision": 1,
                    "session": {"source": "shared", "shared_store": "shared"},
                },
                "Windows session history is bound to the selected checkout",
            ),
            (
                {
                    "revision": 1,
                    "session": {
                        "source": "shared",
                        "shared_default_project": "checkout",
                    },
                },
                "Windows session history is bound to the selected checkout",
            ),
        ):
            tui_preferences.write_text(json.dumps(preferences), encoding="utf-8")
            refused_tui = run_cli(
                ["tui"],
                code=1,
                extra_env={"NXA_TUI_CONFIG": str(tui_preferences)},
            )
            if refused_tui.stdout != "" or expected not in refused_tui.stderr:
                raise AssertionError(
                    f"TUI policy refusal mismatch for {preferences}: {refused_tui}"
                )
        if nxa_root.exists():
            raise AssertionError("refused TUI preferences created the private history root")

        with MockProvider() as provider:
            config = root / "provider 配置.json"
            config.write_text(
                json.dumps(
                    {
                        "revision": 2,
                        "providers": [
                            {
                                "id": "mock",
                                "display_name": "Mock",
                                "adapter": "direct",
                                "protocol": "chat_completions",
                                "endpoint": provider.endpoint,
                                "credential": {"env": CREDENTIAL_ENV},
                                "default_model": "mock-model",
                            }
                        ],
                        "models": [
                            {"id": "m", "provider": "mock", "name": "mock-model"}
                        ],
                        "favourites": [],
                        "recent": [],
                    },
                    indent=2,
                ),
                encoding="utf-8",
            )
            headless_args = [
                "--config",
                str(config),
                "--history-default",
                "--strict-tools",
                "--tools-root",
                str(project),
            ]

            with Headless(staged, headless_args, env, root) as child:
                child.handshake()
                imported = child.call("import", "history.import", {}, expected="rejected")
                if imported.get("error", {}).get("code") != "migration-required":
                    raise AssertionError(f"legacy import was not refused: {imported}")
                created = child.call(
                    "create",
                    "session.create",
                    {"request": "req-create", "model": "m"},
                )
                session = created["result"]["session"]
                for request_id, text in (("s1", "first record"), ("s2", "second record")):
                    submitted = child.call(
                        request_id,
                        "submit",
                        {
                            "session": session,
                            "request": f"req-{request_id}",
                            "input": text,
                            "profile": "installed-smoke",
                            "model": "m",
                        },
                    )
                    run_id = submitted["result"]["run"]
                    finished = child.wait_frame(
                        lambda frame, run=run_id: frame.get("kind") == "event"
                        and frame.get("run") == run
                        and frame.get("payload", {}).get("type") == "run-finished",
                        f"run {run_id} completion",
                    )
                    if finished["payload"].get("outcome") != "completed":
                        raise AssertionError(f"run did not complete: {finished}")
                child.finish()
            if len(provider.requests) != 2:
                raise AssertionError(f"expected two mock provider requests, got {provider.requests}")

            listed = json.loads(
                run_cli(
                    [
                        "sessions",
                        "list",
                        "--project",
                        str(project),
                        "--json",
                        "--limit",
                        "10",
                    ]
                ).stdout
            )
            if not any(entry.get("session") == session for entry in listed["sessions"]):
                raise AssertionError(f"installed session missing from list: {listed}")
            entry = next(
                item for item in listed["sessions"] if item.get("session") == session
            )
            if entry.get("project") != "default":
                raise AssertionError(f"unexpected project binding: {entry}")

            def records():
                return json.loads(
                    run_cli(
                        [
                            "sessions",
                            "records",
                            session,
                            "--project",
                            str(project),
                            "--json",
                            "--limit",
                            "10",
                        ]
                    ).stdout
                )

            original = records()
            version = original.get("version")
            if not isinstance(version, str) or not VERSION.match(version):
                raise AssertionError(f"invalid Windows version token: {original}")
            previews = [record.get("preview") for record in original["records"]]
            if "first record" not in previews or "second record" not in previews:
                raise AssertionError(f"installed records lost content: {original}")

            before_dry_run = snapshot_tree(nxa_root)
            dry_run = json.loads(
                run_cli(
                    [
                        "sessions",
                        "delete-records",
                        session,
                        "--seq",
                        "1",
                        "--dry-run",
                        "--project",
                        str(project),
                    ]
                ).stdout
            )
            if dry_run.get("version") != version:
                raise AssertionError(f"dry-run version drifted: {dry_run}")
            if dry_run.get("sequences") != [1, 2] or dry_run.get("applied") is not False:
                raise AssertionError(f"unexpected dry-run preview: {dry_run}")
            if snapshot_tree(nxa_root) != before_dry_run:
                raise AssertionError("dry-run modified the installed history tree")

            refused = run_cli(
                [
                    "sessions",
                    "delete-records",
                    session,
                    "--seq",
                    "3",
                    "--project",
                    str(project),
                ],
                code=1,
            )
            if refused.stdout != "":
                raise AssertionError(f"non-interactive refusal wrote stdout: {refused.stdout}")
            if (
                '"sequences":[3,4]' not in refused.stderr
                or '"temporary_bytes"' not in refused.stderr
            ):
                raise AssertionError(f"non-interactive refusal lacked preview: {refused.stderr}")
            if snapshot_tree(nxa_root) != before_dry_run:
                raise AssertionError("non-interactive refusal modified history")

            applied = json.loads(
                run_cli(
                    [
                        "sessions",
                        "delete-records",
                        session,
                        "--seq",
                        "1",
                        "--yes",
                        "--if-version",
                        version,
                        "--project",
                        str(project),
                    ]
                ).stdout
            )
            if applied.get("applied") is not True:
                raise AssertionError(f"deletion did not apply: {applied}")

            stale = run_cli(
                [
                    "sessions",
                    "delete-records",
                    session,
                    "--seq",
                    "3",
                    "--yes",
                    "--if-version",
                    version,
                    "--project",
                    str(project),
                ],
                code=1,
            )
            if stale.stdout != "" or "stale version" not in stale.stderr:
                raise AssertionError(f"stale token was not refused: {stale}")

            rewritten = records()
            rewritten_previews = [record.get("preview") for record in rewritten["records"]]
            if "first record" in rewritten_previews:
                raise AssertionError(f"deleted record survived rewrite: {rewritten}")
            if "second record" not in rewritten_previews:
                raise AssertionError(f"unrelated record was lost: {rewritten}")
            if rewritten.get("version") == version:
                raise AssertionError("rewrite did not issue a fresh version")

            with Headless(staged, headless_args, env, root) as child:
                child.handshake()
                listed = child.call(
                    "history.list",
                    "history.list",
                    {"request": "req-list", "limit": 10},
                )
                if not any(
                    item.get("session") == session
                    for item in listed["result"]["sessions"]
                ):
                    raise AssertionError(f"reopened history list missing session: {listed}")
                restored = child.call(
                    "restore",
                    "history.restore",
                    {"target": session},
                )
                history = restored["result"]["restored"]["restored_history"]
                texts = [
                    item.get("text")
                    for item in history
                    if item.get("type") == "user-text"
                ]
                if "second record" not in texts or "first record" in texts:
                    raise AssertionError(f"unexpected restored history: {history}")
                submitted = child.call(
                    "continue",
                    "submit",
                    {
                        "session": session,
                        "request": "req-continue",
                        "input": "installed continuation",
                        "profile": "installed-smoke",
                        "model": "m",
                    },
                )
                run_id = submitted["result"]["run"]
                finished = child.wait_frame(
                    lambda frame, run=run_id: frame.get("kind") == "event"
                    and frame.get("run") == run
                    and frame.get("payload", {}).get("type") == "run-finished",
                    f"continued run {run_id} completion",
                )
                if finished["payload"].get("outcome") != "completed":
                    raise AssertionError(f"continued run did not complete: {finished}")
                child.finish()
            if len(provider.requests) != 3:
                raise AssertionError(
                    f"expected three mock provider requests, got {len(provider.requests)}"
                )
            for path, request, authorization in provider.requests:
                if path != "/v1/chat/completions" or request.get("model") != "mock-model":
                    raise AssertionError(f"unexpected provider request: {path} {request}")
                if authorization != f"Bearer {SECRET}":
                    raise AssertionError("provider did not receive the synthetic credential")

            continued = records()
            continued_previews = [record.get("preview") for record in continued["records"]]
            if "installed continuation" not in continued_previews:
                raise AssertionError(f"continued turn was not persisted: {continued}")
            if "first record" in continued_previews:
                raise AssertionError(f"deleted content returned after restart: {continued}")

        checkouts = list((nxa_root / "sessions").iterdir())
        if len(checkouts) != 1 or not checkouts[0].is_dir():
            raise AssertionError(f"unexpected managed checkout directories: {checkouts}")
        checkout = checkouts[0]
        if sorted(entry.name for entry in checkout.iterdir()) != ["v6"]:
            raise AssertionError("unexpected layout after normal history use")
        legacy = checkout / "owner"
        legacy.mkdir()
        (legacy / "legacy.bin").write_bytes(b"synthetic legacy sentinel")
        before_legacy = snapshot_tree(nxa_root)
        refused_legacy = run_cli(
            ["sessions", "list", "--project", str(project), "--json"], code=1
        )
        if "unsupported Windows" not in refused_legacy.stderr:
            raise AssertionError(f"legacy layout was not refused: {refused_legacy.stderr}")
        if snapshot_tree(nxa_root) != before_legacy:
            raise AssertionError("legacy layout refusal modified the history tree")
        with Headless(
            staged,
            [
                "--config",
                str(config),
                "--history-default",
                "--strict-tools",
                "--tools-root",
                str(project),
            ],
            env,
            root,
        ) as child:
            child.send(HELLO)
            error = child.wait_frame(
                lambda frame: frame.get("kind") in ("ready", "protocol-error"),
                "legacy history refusal",
            )
            if (
                error.get("kind") != "protocol-error"
                or error.get("code") != "startup-failed"
                or "unsupported Windows" not in error.get("message", "")
            ):
                raise AssertionError(f"unexpected legacy startup refusal: {error}")
            child.finish(expected_code=1)
        if snapshot_tree(nxa_root) != before_legacy:
            raise AssertionError("headless legacy refusal modified the history tree")

    print(
        "Installed Windows revision-6 history listing, inspection, preview, deletion, "
        "stale-token refusal, TUI source-policy refusal, restart continuation and "
        "legacy refusal passed."
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path, help="installed nxa-cli.exe")
    check(parser.parse_args().executable)
