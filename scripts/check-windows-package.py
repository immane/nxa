#!/usr/bin/env python3
"""Verify an extracted Windows portable package against its archive manifest."""

import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import struct
import subprocess
import tomllib
import zipfile


TARGET = "x86_64-pc-windows-msvc"
BINARIES = {"nxa.exe": 2, "nxa-cli.exe": 3}
EXPECTED_FILES = {
    "LICENSE",
    "START-HERE.txt",
    "WebView2Loader-LICENSE.txt",
    "WebView2Loader-NOTICE.txt",
    "nxa-cli.exe",
    "nxa.exe",
}
EXPECTED_ARCHIVE_FILES = EXPECTED_FILES | {"manifest.json"}
SHA256 = re.compile(r"^[0-9a-f]{64}$")
REVISION = re.compile(r"^[0-9a-f]{40}$")
VERSION = re.compile(r"^[0-9]+(?:\.[0-9]+){2}(?:[-+][0-9A-Za-z.+-]+)?$")


def pe_subsystem(name, data):
    def invalid(reason):
        return ValueError(f"{name}: {reason}")

    if len(data) < 64 or not data.startswith(b"MZ"):
        raise invalid("not a PE executable")
    pe = struct.unpack_from("<I", data, 60)[0]
    coff = pe + 4
    optional = coff + 20
    if pe < 64 or optional > len(data) or data[pe:coff] != b"PE\0\0":
        raise invalid("invalid PE header")
    machine, sections = struct.unpack_from("<HH", data, coff)
    optional_size, flags = struct.unpack_from("<HH", data, coff + 16)
    if (
        machine != 0x8664
        or sections == 0
        or not flags & 0x0002
        or flags & 0x2000
        or optional_size < 112
        or optional + optional_size + sections * 40 > len(data)
        or struct.unpack_from("<H", data, optional)[0] != 0x020B
    ):
        raise invalid("not a Windows x64 PE32+ executable")
    subsystem = struct.unpack_from("<H", data, optional + 68)[0]
    if subsystem != BINARIES[name]:
        raise invalid(f"unexpected subsystem {subsystem}")


def expected_version():
    manifest = Path(__file__).resolve().parents[1] / "crates/nxa-cli/Cargo.toml"
    version = tomllib.loads(manifest.read_text(encoding="utf-8"))["package"]["version"]
    if not VERSION.match(version):
        raise ValueError(f"invalid release version in {manifest}: {version}")
    return version


def verify_archive(archive):
    if not archive.is_file():
        raise ValueError(f"missing Windows archive: {archive}")
    sidecar = archive.with_name(archive.name + ".sha256")
    if not sidecar.is_file():
        raise ValueError(f"missing archive checksum: {sidecar}")
    lines = sidecar.read_text(encoding="ascii").splitlines()
    if len(lines) != 1 or "  " not in lines[0]:
        raise ValueError(f"malformed checksum sidecar: {sidecar}")
    recorded, name = lines[0].split("  ", 1)
    if name != archive.name or not SHA256.match(recorded):
        raise ValueError(f"unexpected checksum sidecar content: {sidecar}")
    data = archive.read_bytes()
    if hashlib.sha256(data).hexdigest() != recorded:
        raise ValueError("Windows archive checksum mismatch")
    return data


def verify_package(archive, extracted):
    archive = archive.resolve()
    archive_data = verify_archive(archive)

    with zipfile.ZipFile(io.BytesIO(archive_data)) as bundle:
        names = bundle.namelist()
        if len(names) != len(set(names)):
            raise ValueError("duplicate ZIP entry")
        if any(name.startswith("/") or "\\" in name or ".." in name.split("/") for name in names):
            raise ValueError("unsafe ZIP entry path")
        directories = {name.split("/", 1)[0] for name in names}
        if len(directories) != 1:
            raise ValueError(f"ZIP must have one top-level directory: {directories}")
        package_name = directories.pop()
        if any("/" not in name for name in names):
            raise ValueError("ZIP entry outside the package directory")
        relative = {name.split("/", 1)[1] for name in names}
        if relative != EXPECTED_ARCHIVE_FILES:
            raise ValueError(f"unexpected ZIP entries: {sorted(relative)}")
        archive_files = {
            name.split("/", 1)[1]: bundle.read(name)
            for name in names
        }

    version = expected_version()
    if package_name != f"nxa-{version}-{TARGET}":
        raise ValueError(
            f"archive package name {package_name!r} does not match nxa-{version}-{TARGET}"
        )
    if archive.stem != package_name:
        raise ValueError(f"archive name {archive.name!r} does not match package {package_name!r}")

    extracted = extracted.resolve()
    if not extracted.is_dir():
        raise ValueError(f"missing extracted directory: {extracted}")
    if (extracted / "manifest.json").is_file():
        package_dir = extracted
    else:
        children = [path for path in extracted.iterdir() if path.is_dir()]
        if len(children) != 1:
            raise ValueError(f"expected one extracted package directory in {extracted}")
        package_dir = children[0]
    if package_dir.name != package_name:
        raise ValueError(f"extracted directory {package_dir.name!r} does not match {package_name!r}")
    extracted_names = {path.name for path in package_dir.iterdir()}
    if extracted_names != EXPECTED_ARCHIVE_FILES:
        raise ValueError(f"unexpected extracted entries: {sorted(extracted_names)}")
    for name, expected in archive_files.items():
        if (package_dir / name).read_bytes() != expected:
            raise ValueError(f"extracted file differs from archive: {name}")

    manifest = json.loads(archive_files["manifest.json"])
    if manifest.get("schema") != "nxa.windows-portable/2":
        raise ValueError("unexpected manifest schema")
    if manifest.get("version") != version:
        raise ValueError("manifest version does not match Cargo.toml")
    if manifest.get("target") != TARGET:
        raise ValueError("unexpected manifest target")
    if not isinstance(manifest.get("build_revision"), str) or not REVISION.match(
        manifest["build_revision"]
    ):
        raise ValueError("invalid manifest build_revision")
    files = manifest.get("files")
    if not isinstance(files, dict) or set(files) != EXPECTED_FILES:
        raise ValueError("manifest file inventory differs from the package")
    for name, metadata in files.items():
        data = archive_files[name]
        if (
            not isinstance(metadata, dict)
            or metadata.get("bytes") != len(data)
            or metadata.get("sha256") != hashlib.sha256(data).hexdigest()
        ):
            raise ValueError(f"manifest metadata mismatch for {name}")
    build = manifest.get("build")
    if not isinstance(build, dict):
        raise ValueError("manifest build inputs are missing")
    if build.get("cli_features") != ["windows-beta"]:
        raise ValueError("unexpected CLI feature manifest")
    if build.get("cli_profile") != "release-package":
        raise ValueError("unexpected CLI profile manifest")
    if build.get("static_crt") is not True:
        raise ValueError("CLI was not built with the static C runtime")
    sdk = build.get("webview2_sdk")
    if (
        not isinstance(sdk, dict)
        or not isinstance(sdk.get("version"), str)
        or not sdk["version"]
        or not isinstance(sdk.get("sha256"), str)
        or not SHA256.match(sdk["sha256"])
    ):
        raise ValueError("invalid WebView2 SDK manifest entry")

    for name in BINARIES:
        pe_subsystem(name, archive_files[name])

    cli = package_dir / "nxa-cli.exe"
    result = subprocess.run(
        [str(cli), "--version"],
        cwd=package_dir,
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=15,
    )
    if result.returncode != 0 or result.stdout.strip() != f"nxa {version}":
        raise ValueError(
            f"CLI version mismatch: exit={result.returncode} "
            f"stdout={result.stdout!r} stderr={result.stderr!r}"
        )
    print(
        f"Windows package manifest, checksum, file hashes, PE subsystems and "
        f"CLI version {version} passed."
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="portable nxa Windows ZIP")
    parser.add_argument("extracted", type=Path, help="directory containing the extracted ZIP")
    args = parser.parse_args()
    try:
        verify_package(args.archive, args.extracted)
    except (OSError, ValueError, KeyError, struct.error, zipfile.BadZipFile) as error:
        parser.exit(1, f"Windows package check failed: {error}\n")
