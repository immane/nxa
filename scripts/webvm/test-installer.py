#!/usr/bin/env python3
"""Exercise the guest installer state machine over a real PTY without QEMU."""

from __future__ import annotations

import argparse
import hashlib
import os
import pty
import select
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from installer_protocol import (
    ACK,
    BEGIN,
    ERROR,
    READY,
    Decoder,
    InstallerError,
    begin_payload,
    encode_frame,
    install_stream,
    parse_ready,
    parse_error,
)


class InstallerProcess:
    def __init__(self, binary: Path, work: Path, build_id: str, timeout: int = 3):
        self.master, self.slave = pty.openpty()
        self.destination = work / "bin" / "nxa"
        self.destination.parent.mkdir(parents=True, exist_ok=True)
        build_id_file = work / "build-id"
        build_id_file.write_text(build_id + "\n")
        slave_name = os.ttyname(self.slave)
        self.process = subprocess.Popen(
            [
                str(binary), "--channel", slave_name, "--dest", str(self.destination),
                "--build-id-file", str(build_id_file), "--timeout", str(timeout),
            ],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        # Keep the slave descriptor open in the test process until the child
        # has opened its endpoint; otherwise select() on the master can signal a
        # spurious hangup before the child starts.
        self.decoder = Decoder()
        self.pending = []

    def send(self, data: bytes) -> None:
        view = memoryview(data)
        while view:
            written = os.write(self.master, view)
            view = view[written:]
        if os.environ.get("NXA_TEST_DEBUG"):
            print(f"host sent {len(data)} bytes", file=sys.stderr, flush=True)

    def read_frame(self, wait: float):
        if self.pending:
            return self.pending.pop(0)
        deadline = time.monotonic() + wait
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise InstallerError("installer process timed out")
            ready, _, _ = select.select([self.master], [], [], remaining)
            if not ready:
                if self.process.poll() is not None:
                    stderr = self.process.stderr.read().decode("utf-8", "replace")
                    raise InstallerError(f"installer exited {self.process.returncode}: {stderr}")
                raise InstallerError("installer process timed out")
            try:
                data = os.read(self.master, 65536)
            except OSError as error:
                if error.errno == 5:  # EIO when the slave side closes
                    self.process.wait(timeout=5)
                    stderr = self.process.stderr.read().decode("utf-8", "replace")
                    raise InstallerError(f"installer channel closed (exit {self.process.returncode}): {stderr}") from None
                raise
            if not data:
                raise InstallerError("installer channel closed")
            frames = self.decoder.feed(data)
            if frames:
                if os.environ.get("NXA_TEST_DEBUG"):
                    print(f"host received frame {frames[0][0]} status {frames[0][1]} len {len(frames[0][2])}", file=sys.stderr, flush=True)
                self.pending.extend(frames[1:])
                return frames[0]

    def close(self) -> tuple[int, str]:
        self.process.wait(timeout=10)
        stderr = self.process.stderr.read().decode("utf-8", "replace") if self.process.stderr else ""
        os.close(self.master)
        os.close(self.slave)
        return self.process.returncode, stderr


def finish_check(proc: InstallerProcess, code: int, stderr: str) -> None:
    if code != 0:
        raise AssertionError(f"installer failed: {code}: {stderr}")
    if ".nxa-install-" in stderr:
        raise AssertionError(stderr)


def test_valid(binary: Path, root: Path) -> None:
    work = root / "valid"
    work.mkdir()
    (work / "bin").mkdir()
    (work / "bin" / "nxa").write_bytes(b"old")
    proc = InstallerProcess(binary, work, "test-build-id")
    package = bytes((i * 31) % 256 for i in range(100_000))
    result = install_stream(proc.send, proc.read_frame, package, "test-build-id", timeout=10)
    code, stderr = proc.close()
    finish_check(proc, code, stderr)
    assert result["bytes"] == len(package)
    assert proc.destination.read_bytes() == package
    assert (proc.destination.stat().st_mode & 0o777) == 0o755
    leftovers = [p.name for p in proc.destination.parent.iterdir() if ".nxa-install-" in p.name]
    assert not leftovers, leftovers
    print("valid package: atomically replaced destination")


def test_corrupt(binary: Path, root: Path) -> None:
    work = root / "corrupt"
    work.mkdir()
    (work / "bin").mkdir()
    sentinel = b"previous-nxa-must-survive"
    (work / "bin" / "nxa").write_bytes(sentinel)
    proc = InstallerProcess(binary, work, "test-build-id")
    package = bytearray(os.urandom(70_000))
    digest = hashlib.sha256(package).digest()
    package[100] ^= 0xFF
    try:
        install_stream(proc.send, proc.read_frame, bytes(package), "test-build-id", digest=digest, timeout=10)
    except InstallerError as error:
        assert str(error).startswith("digest:"), str(error)
    else:
        raise AssertionError("corrupt package was accepted")
    code, stderr = proc.close()
    assert code == 1
    assert proc.destination.read_bytes() == sentinel
    leftovers = [p.name for p in proc.destination.parent.iterdir() if ".nxa-install-" in p.name]
    assert not leftovers, leftovers
    print("corrupt package: rejected, prior binary intact, staging file removed")


def test_build_id(binary: Path, root: Path) -> None:
    work = root / "build-id"
    work.mkdir()
    (work / "bin").mkdir()
    sentinel = b"previous-nxa"
    (work / "bin" / "nxa").write_bytes(sentinel)
    proc = InstallerProcess(binary, work, "guest-build-id")
    frame_type, status, payload = proc.read_frame(5)
    assert frame_type == READY and status == 0
    ready = parse_ready(payload)
    assert ready["buildId"] == "guest-build-id"
    package = b"package-for-wrong-guest"
    digest = hashlib.sha256(package).digest()
    proc.send(encode_frame(BEGIN, begin_payload("other-guest-build", package, digest)))
    frame_type, status, payload = proc.read_frame(5)
    assert frame_type == ERROR, (frame_type, status, payload)
    assert str(parse_error(status, payload)).startswith("build_id:"), (status, payload)
    code, _ = proc.close()
    assert code == 1
    assert proc.destination.read_bytes() == sentinel
    print("wrong build id: rejected before staging file creation")


def test_timeout(binary: Path, root: Path) -> None:
    work = root / "timeout"
    work.mkdir()
    proc = InstallerProcess(binary, work, "test-build-id", timeout=1)
    frame_type, status, payload = proc.read_frame(5)
    assert frame_type == READY and parse_ready(payload)["buildId"] == "test-build-id"
    code, _ = proc.close()
    assert code == 1
    assert not proc.destination.exists()
    print("timeout: exits without installing")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--installer", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="nxa-installer-test-") as directory:
        root = Path(directory)
        test_valid(args.installer, root)
        test_corrupt(args.installer, root)
        test_build_id(args.installer, root)
        test_timeout(args.installer, root)
    print("installer protocol tests passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
