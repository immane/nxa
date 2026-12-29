"""Exercise installed multicall Server -> TUI -> Server -> Headless -> Server."""

import ctypes
from ctypes import wintypes as w
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import msvcrt
import os
from pathlib import Path
import queue
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import uuid

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "perf"))
from readiness import ProbeScreen

CREDENTIAL_ENV = "NXA_WINDOWS_TUI_TEST_KEY"
SECRET = "nxa-tui-continuity-synthetic-key"
HTTP_TOKEN = "0123456789abcdef" * 4
TOKEN_ENV = "NXA_WINDOWS_TUI_TEST_TOKEN"
DESKTOP_PROMPT = "desktop prompt"
TUI_PROMPT = "tui prompt"
STDIO_PROMPT = "stdio prompt"

kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)


class COORD(ctypes.Structure):
    _fields_ = [("X", ctypes.c_short), ("Y", ctypes.c_short)]


class STARTUPINFOW(ctypes.Structure):
    _fields_ = [
        ("cb", w.DWORD), ("lpReserved", w.LPWSTR), ("lpDesktop", w.LPWSTR),
        ("lpTitle", w.LPWSTR), ("dwX", w.DWORD), ("dwY", w.DWORD),
        ("dwXSize", w.DWORD), ("dwYSize", w.DWORD), ("dwXCountChars", w.DWORD),
        ("dwYCountChars", w.DWORD), ("dwFillAttribute", w.DWORD),
        ("dwFlags", w.DWORD), ("wShowWindow", w.WORD), ("cbReserved2", w.WORD),
        ("lpReserved2", ctypes.POINTER(w.BYTE)), ("hStdInput", w.HANDLE),
        ("hStdOutput", w.HANDLE), ("hStdError", w.HANDLE),
    ]


class STARTUPINFOEXW(ctypes.Structure):
    _fields_ = [("StartupInfo", STARTUPINFOW), ("lpAttributeList", ctypes.c_void_p)]


class PROCESS_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("hProcess", w.HANDLE), ("hThread", w.HANDLE),
        ("dwProcessId", w.DWORD), ("dwThreadId", w.DWORD),
    ]


kernel32.CreatePipe.argtypes = [
    ctypes.POINTER(w.HANDLE), ctypes.POINTER(w.HANDLE), ctypes.c_void_p, w.DWORD,
]
kernel32.CreatePipe.restype = w.BOOL
kernel32.CloseHandle.argtypes = [w.HANDLE]
kernel32.CloseHandle.restype = w.BOOL
kernel32.CreatePseudoConsole.argtypes = [
    COORD, w.HANDLE, w.HANDLE, w.DWORD, ctypes.POINTER(ctypes.c_void_p),
]
kernel32.CreatePseudoConsole.restype = ctypes.c_long
kernel32.ClosePseudoConsole.argtypes = [ctypes.c_void_p]
kernel32.ClosePseudoConsole.restype = None
kernel32.InitializeProcThreadAttributeList.argtypes = [
    ctypes.c_void_p, w.DWORD, w.DWORD, ctypes.POINTER(ctypes.c_size_t),
]
kernel32.InitializeProcThreadAttributeList.restype = w.BOOL
kernel32.UpdateProcThreadAttribute.argtypes = [
    ctypes.c_void_p, w.DWORD, ctypes.c_size_t, ctypes.c_void_p,
    ctypes.c_size_t, ctypes.c_void_p, ctypes.c_void_p,
]
kernel32.UpdateProcThreadAttribute.restype = w.BOOL
kernel32.DeleteProcThreadAttributeList.argtypes = [ctypes.c_void_p]
kernel32.DeleteProcThreadAttributeList.restype = None
kernel32.CreateProcessW.argtypes = [
    w.LPCWSTR, w.LPWSTR, ctypes.c_void_p, ctypes.c_void_p, w.BOOL, w.DWORD,
    ctypes.c_void_p, w.LPCWSTR, ctypes.c_void_p, ctypes.POINTER(PROCESS_INFORMATION),
]
kernel32.CreateProcessW.restype = w.BOOL
kernel32.WaitForSingleObject.argtypes = [w.HANDLE, w.DWORD]
kernel32.WaitForSingleObject.restype = w.DWORD
kernel32.GetExitCodeProcess.argtypes = [w.HANDLE, ctypes.POINTER(w.DWORD)]
kernel32.GetExitCodeProcess.restype = w.BOOL
kernel32.TerminateProcess.argtypes = [w.HANDLE, w.UINT]
kernel32.TerminateProcess.restype = w.BOOL

PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE = 0x00020016
EXTENDED_STARTUPINFO_PRESENT = 0x00080000
CREATE_UNICODE_ENVIRONMENT = 0x00000400
STARTF_USESTDHANDLES = 0x100


def resolved_local_app_data(env):
    saved = {key: os.environ.get(key) for key in ("USERPROFILE", "LOCALAPPDATA")}
    try:
        for key in saved:
            os.environ[key] = env[key]

        class Guid(ctypes.Structure):
            _fields_ = [
                ("data1", ctypes.c_uint32), ("data2", ctypes.c_uint16),
                ("data3", ctypes.c_uint16), ("data4", ctypes.c_ubyte * 8),
            ]

        guid = Guid.from_buffer_copy(
            uuid.UUID("{F1B32785-6FBA-4FCF-9D55-7B8E7F157091}").bytes_le
        )
        output = ctypes.c_wchar_p()
        lookup = ctypes.windll.shell32.SHGetKnownFolderPath
        lookup.argtypes = [
            ctypes.POINTER(Guid), ctypes.c_uint32, ctypes.c_void_p,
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


def env_block(env):
    items = sorted(env.items(), key=lambda kv: kv[0].upper())
    return ctypes.create_unicode_buffer("\0".join(f"{key}={value}" for key, value in items) + "\0\0")


class MockProvider:
    def __init__(self):
        self.prompts = []
        self.lock = threading.Lock()
        provider = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args):
                pass

            def do_POST(self):
                length = int(self.headers.get("Content-Length", "0"))
                body = self.rfile.read(length)
                if self.path != "/v1/chat/completions":
                    self.send_error(404)
                    return
                request = json.loads(body)
                messages = request.get("messages", [])
                prompt = ""
                for message in reversed(messages):
                    if message.get("role") == "user":
                        content = message.get("content")
                        prompt = content if isinstance(content, str) else ""
                        break
                with provider.lock:
                    provider.prompts.append(prompt)
                    if self.headers.get("Authorization") != f"Bearer {SECRET}":
                        self.send_error(401)
                        return
                events = [
                    {
                        "id": "fixture",
                        "object": "chat.completion.chunk",
                        "choices": [{"index": 0, "delta": {
                            "role": "assistant", "content": "fixture reply",
                        }, "finish_reason": None}],
                    },
                    {
                        "id": "fixture",
                        "object": "chat.completion.chunk",
                        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                    },
                ]
                payload = (
                    "".join("data: " + json.dumps(event) + "\n\n" for event in events)
                    + "data: [DONE]\n\n"
                ).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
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


class ConPty:
    def __init__(self, command, cwd, env, cols=120, rows=40):
        self.out_read, self.out_write = w.HANDLE(), w.HANDLE()
        self.in_read, self.in_write = w.HANDLE(), w.HANDLE()
        if not kernel32.CreatePipe(ctypes.byref(self.in_read), ctypes.byref(self.in_write), None, 0):
            raise ctypes.WinError(ctypes.get_last_error())
        if not kernel32.CreatePipe(ctypes.byref(self.out_read), ctypes.byref(self.out_write), None, 0):
            raise ctypes.WinError(ctypes.get_last_error())
        self.pc = ctypes.c_void_p()
        hr = kernel32.CreatePseudoConsole(
            COORD(cols, rows), self.in_read, self.out_write, 0, ctypes.byref(self.pc)
        )
        if hr < 0:
            raise OSError(f"CreatePseudoConsole failed: 0x{hr & 0xffffffff:08x}")
        kernel32.CloseHandle(self.in_read)
        kernel32.CloseHandle(self.out_write)

        attr_size = ctypes.c_size_t(0)
        kernel32.InitializeProcThreadAttributeList(None, 1, 0, ctypes.byref(attr_size))
        self.attr_buf = ctypes.create_string_buffer(attr_size.value)
        if not kernel32.InitializeProcThreadAttributeList(
            self.attr_buf, 1, 0, ctypes.byref(attr_size)
        ):
            raise ctypes.WinError(ctypes.get_last_error())
        if not kernel32.UpdateProcThreadAttribute(
            self.attr_buf, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            self.pc.value, ctypes.sizeof(ctypes.c_void_p), None, None,
        ):
            raise ctypes.WinError(ctypes.get_last_error())

        startup = STARTUPINFOEXW()
        startup.StartupInfo.cb = ctypes.sizeof(STARTUPINFOEXW)
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES
        startup.lpAttributeList = ctypes.cast(self.attr_buf, ctypes.c_void_p)
        info = PROCESS_INFORMATION()
        env_buf = env_block(env)
        cmdline = ctypes.create_unicode_buffer(subprocess.list2cmdline(command))
        cwd_buf = ctypes.create_unicode_buffer(str(cwd))
        if not kernel32.CreateProcessW(
            None, cmdline, None, None, False,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            ctypes.cast(env_buf, ctypes.c_void_p), cwd_buf,
            ctypes.byref(startup), ctypes.byref(info),
        ):
            raise ctypes.WinError(ctypes.get_last_error())
        self.process, self.thread, self.pid = info.hProcess, info.hThread, info.dwProcessId
        kernel32.DeleteProcThreadAttributeList(self.attr_buf)

        self.in_fd = msvcrt.open_osfhandle(self.in_write.value, os.O_WRONLY)
        self.out_fd = msvcrt.open_osfhandle(self.out_read.value, os.O_RDONLY)
        self.chunks = queue.Queue()
        self.reader = threading.Thread(target=self._read_output, daemon=True)
        self.reader.start()
        self.closed = False

    def _read_output(self):
        while True:
            try:
                data = os.read(self.out_fd, 65536)
            except OSError:
                data = b""
            if not data:
                self.chunks.put(None)
                return
            self.chunks.put(data)

    def write(self, data):
        os.write(self.in_fd, data)

    def wait(self, timeout):
        result = kernel32.WaitForSingleObject(self.process, int(timeout * 1000))
        if result == 0:
            code = w.DWORD()
            kernel32.GetExitCodeProcess(self.process, ctypes.byref(code))
            return code.value
        return None

    def read_now(self, timeout=0.0):
        output = bytearray()
        deadline = time.monotonic() + timeout
        while True:
            wait = max(0.0, deadline - time.monotonic())
            try:
                item = self.chunks.get(timeout=wait if wait > 0 else 0)
            except queue.Empty:
                break
            if item is None:
                self.chunks.put(None)
                break
            output.extend(item)
            if wait <= 0:
                while True:
                    try:
                        item = self.chunks.get_nowait()
                    except queue.Empty:
                        break
                    if item is None:
                        self.chunks.put(None)
                        break
                    output.extend(item)
                break
        return bytes(output)

    def close(self):
        if self.closed:
            return
        self.closed = True
        try:
            os.close(self.in_fd)
        except OSError:
            pass
        if self.wait(1) is None:
            subprocess.run(
                ["taskkill", "/F", "/T", "/PID", str(self.pid)],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15,
            )
            self.wait(5)
        kernel32.ClosePseudoConsole(self.pc)
        time.sleep(0.1)
        try:
            os.close(self.out_fd)
        except OSError:
            pass
        kernel32.CloseHandle(self.process)
        kernel32.CloseHandle(self.thread)


class Tui:
    def __init__(self, binary, env, workspace):
        self.screen = ProbeScreen(120, 40)
        self.captured = bytearray()
        self.pty = ConPty(
            [str(binary), "tui", "--tools-root", str(workspace),
             "--strict-tools", "--network", "disabled"],
            workspace, env,
        )

    def row(self, index):
        return "".join(self.screen.cells[index])

    def contains(self, text):
        return self.screen.contains(text)

    def drain(self, seconds=0.1):
        end = time.monotonic() + seconds
        while True:
            data = self.pty.read_now(max(0.0, min(0.05, end - time.monotonic())))
            if data:
                self.screen.feed(data)
                self.captured.extend(data)
                del self.captured[:-65536]
            if time.monotonic() >= end:
                break

    def wait(self, predicate, label, timeout=20):
        deadline = time.monotonic() + timeout
        while not predicate():
            code = self.pty.wait(0)
            assert code is None, (label, code, bytes(self.captured[-2000:]))
            assert time.monotonic() < deadline, (
                label, bytes(self.captured[-4000:]),
                [self.row(index) for index in range(35, 40)],
            )
            self.drain(0.1)

    def write(self, data):
        self.pty.write(data)

    def status(self):
        for status in (
            "finished: Completed", "finished: Cancelled", "finished: Failed",
            "awaiting approval", "executing tool", "running", "idle",
        ):
            if status in self.row(-1):
                return status
        return "updating"

    def normal(self):
        self.write(b"\x1b")
        self.wait(lambda: "Type i / o to edit" in self.row(-3), "normal mode")

    def command(self, text):
        self.normal()
        self.write(b":")
        self.wait(lambda: self.row(-1).startswith(":▊"), "command prompt")
        self.write(text.encode("utf-8") + b"\r")

    def composer(self):
        if "Type i / o to edit" in self.row(-3):
            self.write(b"i")
            self.wait(
                lambda: "Type a task or ask a question" in self.row(-3),
                "composer",
            )
        elif "Type a task or ask a question" not in self.row(-3):
            raise AssertionError(("composer not available", self.row(-3), self.row(-4)))

    def submit(self, text):
        self.composer()
        self.write(text.encode("utf-8") + b"\r")


def http_request(port, method, path, body=None, token=True):
    payload = "" if body is None else json.dumps(body)
    headers = [
        f"{method} {path} HTTP/1.1",
        f"Host: 127.0.0.1:{port}",
        "Connection: close",
        f"Content-Length: {len(payload.encode('utf-8'))}",
    ]
    if body is not None:
        headers.append("Content-Type: application/json")
    if token:
        headers.append(f"Authorization: Bearer {HTTP_TOKEN}")
    request = ("\r\n".join(headers) + "\r\n\r\n" + payload).encode("utf-8")
    with socket.create_connection(("127.0.0.1", port), timeout=30) as connection:
        connection.sendall(request)
        chunks = []
        while True:
            chunk = connection.recv(65536)
            if not chunk:
                break
            chunks.append(chunk)
    raw = b"".join(chunks)
    head, _, response_body = raw.partition(b"\r\n\r\n")
    status = int(head.split(b" ", 2)[1])
    return status, response_body.decode("utf-8", "replace")


class Server:
    def __init__(self, binary, env, config, project):
        self.process = subprocess.Popen(
            [
                str(binary), "server", "--port", "0", "--config", str(config),
                "--history-default", "--tools", "real", "--strict-tools",
                "--tools-root", str(project), "--auth-token-env", TOKEN_ENV,
            ],
            cwd=project, env=env, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
            text=True, encoding="utf-8", errors="replace", bufsize=1,
        )
        self.lines = []
        self.ready = queue.Queue()
        self.reader = threading.Thread(target=self._read_stderr, daemon=True)
        self.reader.start()
        try:
            self.port = self.ready.get(timeout=20)
        except queue.Empty:
            self.kill()
            raise AssertionError(f"server did not become ready: {self.lines}")

    def _read_stderr(self):
        for line in self.process.stderr:
            self.lines.append(line)
            prefix = "nxa-server: embedded web client at http://127.0.0.1:"
            if line.startswith(prefix):
                suffix = line[len(prefix):].strip()
                if suffix.endswith("/"):
                    suffix = suffix[:-1]
                try:
                    self.ready.put(int(suffix))
                except ValueError:
                    pass

    def kill(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.wait(timeout=15)
        self.reader.join(timeout=5)


class Headless:
    def __init__(self, binary, env, config, project):
        self.process = subprocess.Popen(
            [
                str(binary), "headless", "--stdio", "--config", str(config),
                "--history-default", "--strict-tools", "--tools-root", str(project),
            ],
            cwd=project, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace",
            bufsize=1,
        )
        self.frames = queue.Queue()
        self.pending = []
        self.stderr_text = ""
        self.stdout_thread = threading.Thread(target=self._read_stdout, daemon=True)
        self.stderr_thread = threading.Thread(target=self._read_stderr, daemon=True)
        self.stdout_thread.start()
        self.stderr_thread.start()

    def _read_stdout(self):
        for line in self.process.stdout:
            self.frames.put(("line", line.rstrip("\r\n")))
        self.frames.put(("eof", None))

    def _read_stderr(self):
        self.stderr_text = self.process.stderr.read()

    def send(self, message):
        self.process.stdin.write(json.dumps(message, separators=(",", ":")) + "\n")
        self.process.stdin.flush()

    def wait(self, predicate, label, timeout=20):
        deadline = time.monotonic() + timeout
        while True:
            for index, frame in enumerate(self.pending):
                if predicate(frame):
                    return self.pending.pop(index)
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise AssertionError((label, self.stderr_text, self.pending))
            try:
                kind, value = self.frames.get(timeout=remaining)
            except queue.Empty:
                raise AssertionError((label, self.stderr_text, self.pending))
            if kind == "eof":
                raise AssertionError((label, "eof", self.stderr_text, self.pending))
            self.pending.append(json.loads(value))

    def call(self, request_id, operation, fields):
        message = {"v": 1, "kind": "request", "id": request_id, "op": operation}
        message.update(fields)
        self.send(message)
        reply = self.wait(
            lambda frame: frame.get("kind") == "reply" and frame.get("id") == request_id,
            f"reply {request_id}",
        )
        assert reply.get("reply") == "accepted", reply
        return reply

    def close(self):
        self.process.stdin.close()
        code = self.process.wait(timeout=20)
        self.stdout_thread.join(timeout=5)
        self.stderr_thread.join(timeout=5)
        assert code == 0, (code, self.stderr_text)


def main():
    if os.name != "nt":
        raise SystemExit("this TUI continuity test requires native Windows")
    source = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(prefix="nxa-tc-", ignore_cleanup_errors=True) as td:
        root = Path(td)
        profile = root / "p"
        local = profile / "AppData" / "Local"
        roaming = profile / "AppData" / "Roaming"
        home = root / "h"
        project = root / "c"
        for directory in (local, roaming, home, project):
            directory.mkdir(parents=True, exist_ok=True)
        (project / "note.txt").write_text("synthetic continuity input\n", encoding="utf-8")
        installed = root / "in" / "nxa-cli.exe"
        installed.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, installed)

        env = os.environ.copy()
        for key in (
            "NXA_CONFIG", "NXA_TUI_CONFIG", "NXA_WINDOWS_DESKTOP_HANDOFF",
            "NXA_WINDOWS_DESKTOP_LAUNCHER", "NXA_DESKTOP_LAUNCHER",
            "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy",
        ):
            env.pop(key, None)
        env.update({
            "USERPROFILE": str(profile),
            "LOCALAPPDATA": str(local),
            "APPDATA": str(roaming),
            "HOME": str(home),
            "XDG_CONFIG_HOME": str(home / "config"),
            "XDG_STATE_HOME": str(home / "state"),
            "XDG_DATA_HOME": str(home / "data"),
            "XDG_CACHE_HOME": str(home / "cache"),
            "NXA_CONFIG": str(root / "config.json"),
            "NXA_TUI_CONFIG": str(root / "tui.json"),
            "NO_PROXY": "127.0.0.1,localhost",
            "no_proxy": "127.0.0.1,localhost",
            "TERM": "xterm-256color",
            CREDENTIAL_ENV: SECRET,
            TOKEN_ENV: HTTP_TOKEN,
        })
        resolved = resolved_local_app_data(env)
        assert os.path.normcase(str(resolved.resolve())) == os.path.normcase(str(local.resolve()))

        with MockProvider() as provider:
            config = root / "config.json"
            config.write_text(json.dumps({
                "revision": 2,
                "providers": [{
                    "id": "mock", "display_name": "Mock", "adapter": "direct",
                    "protocol": "chat_completions", "endpoint": provider.endpoint,
                    "credential": {"env": CREDENTIAL_ENV},
                    "default_model": "mock-model",
                }],
                "models": [{"id": "m", "provider": "mock", "name": "mock-model"}],
                "favourites": ["m"], "recent": [],
            }), encoding="utf-8")

            server = Server(installed, env, config, project)
            try:
                status, body = http_request(
                    server.port, "POST", "/sessions",
                    {"project": "default", "provider": "mock"},
                )
                assert status == 201, body
                session = json.loads(body)["session"]
                status, body = http_request(
                    server.port, "POST", f"/sessions/{session}/runs",
                    {"input": DESKTOP_PROMPT},
                )
                assert status == 201, body
                run = json.loads(body)["run"]
                status, body = http_request(
                    server.port, "GET", f"/sessions/{session}/runs/{run}/events"
                )
                assert status == 200 and "run-finished" in body, body
            finally:
                server.kill()
            assert provider.prompts == [DESKTOP_PROMPT], provider.prompts

            tui = Tui(installed, env, project)
            try:
                tui.wait(
                    lambda: tui.contains("composer (fixed)") and tui.contains("m @ mock"),
                    "TUI first frame",
                )
                assert provider.prompts == [DESKTOP_PROMPT]
                tui.command("session restore " + session)
                tui.wait(
                    lambda: tui.contains("sess:s2")
                    and tui.contains("interrupted calls remain uncertain")
                    and tui.contains(DESKTOP_PROMPT)
                    and tui.status() == "idle",
                    "TUI restored session",
                )
                assert provider.prompts == [DESKTOP_PROMPT], "restore contacted the provider"
                tui.submit(TUI_PROMPT)
                tui.wait(lambda: tui.status() == "finished: Completed", "TUI continuation")
                assert provider.prompts == [DESKTOP_PROMPT, TUI_PROMPT], provider.prompts
                tui.command("q")
                deadline = time.monotonic() + 15
                while tui.pty.wait(0) is None and time.monotonic() < deadline:
                    tui.drain(0.05)
                assert tui.pty.wait(0) == 0, bytes(tui.captured[-2000:])
                assert SECRET.encode() not in tui.captured
            finally:
                tui.pty.close()

            server = Server(installed, env, config, project)
            try:
                status, body = http_request(server.port, "GET", "/sessions")
                assert status == 200 and session in body, body
                status, body = http_request(
                    server.port, "GET", f"/sessions/{session}/history?limit=100"
                )
                assert status == 200, body
                assert DESKTOP_PROMPT in body and TUI_PROMPT in body, body
            finally:
                server.kill()
            assert provider.prompts == [DESKTOP_PROMPT, TUI_PROMPT], provider.prompts

            headless = Headless(installed, env, config, project)
            try:
                headless.send({
                    "v": 1, "kind": "hello", "protocol": {"min": 1, "max": 1},
                    "client": "windows-tui-continuity",
                })
                ready = headless.wait(
                    lambda frame: frame.get("kind") == "ready"
                    or frame.get("kind") == "protocol-error",
                    "headless handshake",
                )
                assert ready.get("kind") == "ready", ready
                assert "history" in ready.get("capabilities", []), ready
                listed = headless.call(
                    "list", "history.list", {"request": "req-list", "limit": 10}
                )
                assert any(
                    item.get("session") == session for item in listed["result"]["sessions"]
                ), listed
                restored = headless.call(
                    "restore", "history.restore", {"target": session}
                )
                texts = [
                    item.get("text")
                    for item in restored["result"]["restored"]["restored_history"]
                    if item.get("type") == "user-text"
                ]
                assert texts == [DESKTOP_PROMPT, TUI_PROMPT], texts
                submitted = headless.call(
                    "submit", "submit", {
                        "session": session, "request": "req-stdio",
                        "input": STDIO_PROMPT, "profile": "stdio-continuity", "model": "m",
                    },
                )
                run = submitted["result"]["run"]
                finished = headless.wait(
                    lambda frame: frame.get("kind") == "event"
                    and frame.get("run") == run
                    and frame.get("payload", {}).get("type") == "run-finished",
                    "headless continuation",
                )
                assert finished["payload"]["outcome"] == "completed", finished
            finally:
                headless.close()
            assert provider.prompts == [
                DESKTOP_PROMPT, TUI_PROMPT, STDIO_PROMPT
            ], provider.prompts

            server = Server(installed, env, config, project)
            try:
                status, body = http_request(server.port, "GET", "/sessions")
                assert status == 200 and session in body, body
                status, body = http_request(
                    server.port, "GET", f"/sessions/{session}/history?limit=100"
                )
                assert status == 200, body
                for prompt in (DESKTOP_PROMPT, TUI_PROMPT, STDIO_PROMPT):
                    assert prompt in body, (prompt, body)
            finally:
                server.kill()
            assert provider.prompts == [
                DESKTOP_PROMPT, TUI_PROMPT, STDIO_PROMPT
            ], provider.prompts

        print(
            "Windows installed Server -> TUI -> Server -> direct stdio -> Server "
            "continuity passed."
        )


if __name__ == "__main__":
    main()
