#!/usr/bin/env python3
"""Verify a packaged terminal tar.gz archive and optionally extract it."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import tarfile
import tomllib


SCHEMA = "nxa.release/3"


def digest_bytes(data):
    return hashlib.sha256(data).hexdigest()


def check_sidecar(archive):
    sidecar = Path(str(archive) + ".sha256")
    if not sidecar.is_file():
        return None
    fields = sidecar.read_text(encoding="ascii").split()
    if len(fields) != 2 or fields[1] != archive.name:
        raise ValueError("invalid archive SHA-256 sidecar")
    actual = digest_bytes(archive.read_bytes())
    if fields[0] != actual:
        raise ValueError("archive SHA-256 sidecar mismatch")
    return actual


def check_manifest(root, manifest, variant):
    if manifest.get("schema") != SCHEMA:
        raise ValueError("unsupported release manifest schema")
    if manifest.get("variant") != variant:
        raise ValueError(f"archive variant {manifest.get('variant')!r} != {variant!r}")
    version = tomllib.loads((root / "crates/nxa-cli/Cargo.toml").read_text())["package"]["version"]
    if manifest.get("version") != version:
        raise ValueError(f"archive version {manifest.get('version')!r} != {version!r}")
    if not manifest.get("target", "").startswith(("aarch64-apple-darwin", "x86_64-unknown-linux-gnu",
                                                   "x86_64-pc-windows-msvc")):
        raise ValueError("unsupported release target")


def check_host(manifest):
    expected = (manifest["system"], manifest["machine"])
    actual = (platform.system(), platform.machine())
    if expected[0] == "Windows" and actual[0] == "Windows":
        if expected[1] in ("AMD64", "x86_64") and actual[1] in ("AMD64", "x86_64"):
            return
    if expected != actual:
        raise ValueError(f"archive platform {expected} does not match host {actual}")


def find_prefix(members):
    prefixes = {member.name.split("/", 1)[0] for member in members if "/" in member.name}
    if len(prefixes) != 1:
        raise ValueError("archive must have one top-level directory")
    return prefixes.pop()


def verify_archive(root, archive, variant, extract_to):
    archive = archive.resolve()
    archive_digest = check_sidecar(archive)
    with tarfile.open(archive, "r:gz") as package_tar:
        members = package_tar.getmembers()
        prefix = find_prefix(members)
        names = {member.name for member in members}
        manifest_path = f"{prefix}/manifest.json"
        if manifest_path not in names:
            raise ValueError("archive has no manifest.json")
        manifest_file = package_tar.extractfile(manifest_path)
        if manifest_file is None:
            raise ValueError("archive manifest is not a regular file")
        manifest = json.loads(manifest_file.read())
        check_manifest(root, manifest, variant)
        files = manifest.get("files")
        if not isinstance(files, dict) or not files:
            raise ValueError("manifest has no files")
        expected_files = set(files) | {"manifest.json"}
        expected_names = {f"{prefix}/{name}" for name in expected_files}
        if names != expected_names:
            raise ValueError("archive file list does not match manifest")
        for name in sorted(expected_files - {"manifest.json"}):
            member = package_tar.getmember(f"{prefix}/{name}")
            if not member.isfile() or member.issym() or member.islnk():
                raise ValueError(f"archive entry is not a regular file: {name}")
            data = package_tar.extractfile(member).read()
            metadata = files[name]
            if len(data) != metadata["bytes"] or digest_bytes(data) != metadata["sha256"]:
                raise ValueError(f"archive checksum mismatch: {name}")
            if member.mode & 0o777 != int(metadata["mode"], 8):
                raise ValueError(f"archive mode mismatch: {name}")
        if extract_to is not None:
            if extract_to.exists() and (not extract_to.is_dir() or any(extract_to.iterdir())):
                raise ValueError(f"extraction destination must be empty: {extract_to}")
            extract_to.mkdir(parents=True, exist_ok=True)
            if hasattr(tarfile, "data_filter"):
                package_tar.extractall(extract_to, filter="data")
            else:
                package_tar.extractall(extract_to)
    check_host(manifest)
    extracted = extract_to / prefix if extract_to is not None else None
    if extracted is not None:
        target = "x86_64-pc-windows-msvc"
        if manifest["target"] == target:
            executable = extracted / "nxa-cli.exe"
        else:
            executable = extracted / "libexec/nxa/nxa"
        if not executable.is_file() or (
            platform.system() != "Windows" and not os.access(executable, os.X_OK)
        ):
            raise ValueError("archive executable is missing or not executable")
        raw = executable.read_bytes()
        if manifest["target"] == target:
            if raw[:2] != b"MZ":
                raise ValueError("minimal Windows payload is not a PE executable")
        else:
            metadata = files["libexec/nxa/nxa"]
            if len(raw) != metadata["bytes"] or digest_bytes(raw) != metadata["sha256"]:
                raise ValueError("extracted executable checksum mismatch")
            if platform.system() == "Darwin":
                subprocess.run(["codesign", "--verify", "--strict", str(executable)], check=True)
                details = subprocess.run(["codesign", "-dv", "--verbose=4", str(executable)],
                                         check=True, capture_output=True, text=True)
                text = details.stdout + details.stderr
                if "Signature=adhoc" in text:
                    signing = "ad-hoc"
                elif "Authority=Developer ID Application" in text:
                    signing = "developer-id"
                else:
                    signing = "other"
                print(f"codesign={signing}")
    return {
        "archive": str(archive),
        "archive_bytes": archive.stat().st_size,
        "archive_sha256": archive_digest or digest_bytes(archive.read_bytes()),
        "variant": manifest["variant"],
        "target": manifest["target"],
        "prefix": prefix,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--variant", required=True, choices=("minimal", "server-web-tui"))
    parser.add_argument("--extract-to", type=Path)
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    report = verify_archive(root, args.archive, args.variant, args.extract_to)
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    main()
