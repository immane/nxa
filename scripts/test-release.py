#!/usr/bin/env python3
"""Offline packaging and installation regression tests (no Cargo build)."""

import base64
import hashlib
import importlib.util
import io
import json
import lzma
import os
import platform
import plistlib
from pathlib import Path
import pty
import signal
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
import zlib
from unittest.mock import patch


SCRIPTS = Path(__file__).resolve().parent


def load(name, path=None):
    spec = importlib.util.spec_from_file_location(name, path or SCRIPTS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


package = load("package-release")
installer = load("install-release")
macos_repack = load("repack-macos-dmg")
macos_icns = load("optimize-macos-icns")
homebrew_formula = load("package-homebrew-formula")
mxc = load("package-windows-mxc")
windows_package = load("package-windows", SCRIPTS.parent / "packaging/windows/package.py")
with patch.dict(sys.modules, {"package": windows_package}):
    windows_build = load("build-windows", SCRIPTS.parent / "packaging/windows/build.py")
PRIVATE = Path("libexec/nxa")


class MacosRepackTests(unittest.TestCase):
    @staticmethod
    def stock_image(blocks):
        dmg = macos_repack
        fork = bytearray()
        runs = []
        sectors = 0
        for raw in blocks:
            packed = lzma.compress(raw, check=lzma.CHECK_NONE)
            count = len(raw) // dmg.SECTOR
            runs.append((dmg.XZ, 0, sectors, count, len(fork), len(packed)))
            fork.extend(packed)
            sectors += count
        runs.append((dmg.END, 0, sectors, 0, 0, 0))
        header = bytearray(dmg.HEADER)
        struct.pack_into(">4sIQQQ", header, 0, b"mish", 1, 0, sectors, 0)
        struct.pack_into(">I", header, 200, len(runs))
        table = bytes(header) + b"".join(dmg.RUN.pack(*run) for run in runs)
        xml = plistlib.dumps({"resource-fork": {"blkx": [{"Name": "disk (Apple_HFS : 4)", "Data": table}]}})
        footer = bytearray(dmg.FOOTER)
        struct.pack_into(">4sII", footer, 0, b"koly", 4, dmg.FOOTER)
        struct.pack_into(">Q", footer, 32, len(fork))
        struct.pack_into(">2Q", footer, 216, len(fork), len(xml))
        struct.pack_into(">Q", footer, 492, sectors)
        return bytes(fork) + xml + footer

    def test_merge_respects_run_limit_and_preserves_logical_bytes(self):
        dmg = macos_repack
        blocks = [bytes([byte]) * (1 << 20) for byte in range(5)]
        stock = self.stock_image(blocks)

        def codec(data, *args):
            # The native mounted-image smoke covers actual ARM64 BCJ decoding.
            if "--decompress" in args:
                return lzma.decompress(data)
            self.assertIn("--arm64", args)
            return lzma.compress(data, check=lzma.CHECK_NONE)

        with patch.object(dmg, "xz", side_effect=codec):
            _, metadata, fork, sectors = dmg.load(dmg.repack(stock))
            [(_, _, runs)] = list(dmg.partitions(metadata, fork, sectors))
            self.assertEqual([run[3] for run in runs], [8192, 2048, 0])
            self.assertEqual(b"".join(dmg.decode(run, fork) for run in runs[:-1]), b"".join(blocks))

    def test_multicall_sections_cross_stock_runs_without_changing_sectors(self):
        dmg = macos_repack
        binary = bytearray(1024 * dmg.SECTOR)
        segments = [
            (b"__TEXT", [(b"__gcc_except_tab", 351), (b"__const", 490),
                         (b"__unwind_info", 823)]),
            (b"__DATA_CONST", [(b"__got", 930), (b"__const", 932)]),
        ]
        pos = 32
        for segment, sections in segments:
            size = 72 + 80 * len(sections)
            struct.pack_into("<II16s", binary, pos, 0x19, size, segment)
            struct.pack_into("<I", binary, pos + 64, len(sections))
            pos += 72
            for name, sector in sections:
                struct.pack_into("<16s16sQQI", binary, pos, name, segment, 0, 128,
                                 sector * dmg.SECTOR - 17)
                pos += 80
        struct.pack_into("<II8xII", binary, 0, 0xFEEDFACF, 0x0100000C, 2, pos - 32)
        raw = bytes(64 * dmg.SECTOR) + binary
        # A small tail run must not hide the Mach-O boundaries from the repacker.
        tail = 48 * dmg.SECTOR
        stock = self.stock_image([raw[:256*1024], raw[256*1024:-tail], raw[-tail:]])

        def codec(data, *args):
            if "--decompress" in args:
                return lzma.decompress(data)
            self.assertEqual("--arm64" in args, data.startswith(raw[:64 * dmg.SECTOR + 4]))
            return lzma.compress(data, check=lzma.CHECK_NONE)

        with patch.object(dmg, "xz", side_effect=codec):
            _, metadata, fork, sectors = dmg.load(dmg.repack(stock, bytes(binary)))
            [(_, _, runs)] = list(dmg.partitions(metadata, fork, sectors))
            self.assertEqual([run[2] for run in runs], [0, 415, 554, 887, 994, 1088])
            self.assertEqual(b"".join(dmg.decode(run, fork) for run in runs[:-1]), raw)
        self.assertEqual(dmg.data_boundaries(raw[:256*1024], binary), [])
        struct.pack_into("<I", binary, 36, 0)
        with self.assertRaisesRegex(ValueError, "invalid Mach-O load command"):
            dmg.data_boundaries(bytes(binary), binary)

    def test_rejects_invalid_footer_and_missing_hfs_payload(self):
        dmg = macos_repack
        with self.assertRaisesRegex(ValueError, "truncated UDIF footer"):
            dmg.repack(b"not a disk image")
        with self.assertRaisesRegex(ValueError, "no HFS"):
            dmg.repack(self.stock_image([bytes(512)]))


class MacosIcnsTests(unittest.TestCase):
    @staticmethod
    def png(width, height, marker=b"payload"):
        return (b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + b"IHDR"
                + struct.pack(">II", width, height) + marker)

    @staticmethod
    def icns(elements):
        body = b"".join(kind + struct.pack(">I", len(payload) + 8) + payload
                        for kind, payload in elements)
        return b"icns" + struct.pack(">I", len(body) + 8) + body

    @staticmethod
    def elements(icns):
        result, offset = [], 8
        while offset < len(icns):
            kind = icns[offset:offset + 4]
            length = struct.unpack(">I", icns[offset + 4:offset + 8])[0]
            result.append((kind, icns[offset + 8:offset + length]))
            offset += length
        return result

    @staticmethod
    def rgba_png(width, height, pixel):
        raw = bytearray()
        for y in range(height):
            raw.append(0)
            for x in range(width):
                raw.extend(pixel(x, y))
        def chunk(kind, data):
            checksum = zlib.crc32(kind)
            checksum = zlib.crc32(data, checksum) & 0xFFFFFFFF
            return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", checksum)
        return (b"\x89PNG\r\n\x1a\n"
                + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(bytes(raw)))
                + chunk(b"IEND", b""))

    def test_replaces_only_the_1024px_payload(self):
        icon = self.png(1024, 1024, b"icon")
        source = self.icns([
            (b"ic14", self.png(512, 512, b"small")),
            (b"ic10", self.png(1024, 1024, b"old")),
            (b"info", b"meta"),
        ])
        result = macos_icns.optimize(source, icon)
        self.assertEqual(struct.unpack(">I", result[4:8])[0], len(result))
        self.assertEqual(self.elements(result), [
            (b"ic14", self.png(512, 512, b"small")),
            (b"ic10", icon),
            (b"info", b"meta"),
        ])

    def test_losslessly_indexes_rgba_payloads(self):
        icon = self.png(1024, 1024, b"icon")
        colors = [
            (255, 0, 0, 255), (0, 255, 0, 128),
            (0, 0, 255, 255), (10, 20, 30, 0),
        ]
        rgba = self.rgba_png(64, 64, lambda x, y: colors[(x // 4 + y // 4) % len(colors)])
        source = self.icns([
            (b"ic14", rgba),
            (b"ic10", self.png(1024, 1024, b"old")),
        ])
        result = macos_icns.optimize(source, icon)
        elements = dict(self.elements(result))
        optimized = elements[b"ic14"]
        self.assertEqual(optimized[25], macos_icns.INDEXED_COLOR_TYPE)
        self.assertLess(len(optimized), len(rgba))
        self.assertEqual(
            macos_icns.decode_png_rgba(optimized),
            macos_icns.decode_png_rgba(rgba),
        )

    def test_rejects_bad_inputs(self):
        icon = self.png(1024, 1024)
        valid = self.icns([(b"ic10", self.png(1024, 1024))])
        for icns, source_icon in [
            (b"nope", icon),
            (self.icns([(b"ic14", self.png(512, 512))]), icon),
            (self.icns([(b"ic10", icon), (b"ic10", icon)]), icon),
            (valid, self.png(512, 512)),
        ]:
            with self.assertRaises(macos_icns.Error):
                macos_icns.optimize(icns, source_icon)


class HomebrewFormulaTests(unittest.TestCase):
    VERSION = "1.0.0-beta.1"

    def archive(self, root, variant):
        name = f"nxa-{self.VERSION}-aarch64-apple-darwin-{variant}"
        archive = root / f"{name}.tar.gz"
        manifest = {
            "schema": "nxa.release/3",
            "version": self.VERSION,
            "target": "aarch64-apple-darwin",
            "variant": variant,
        }
        with tarfile.open(archive, "w:gz") as package:
            data = json.dumps(manifest).encode()
            entry = tarfile.TarInfo(f"{name}/manifest.json")
            entry.size = len(data)
            package.addfile(entry, io.BytesIO(data))
        archive.with_suffix(".gz.sha256").write_text(
            f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n")
        return archive

    def test_renders_minimal_and_server_web_tui_formulae(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            minimal = self.archive(root, "minimal")
            regular = self.archive(root, "server-web-tui")
            minimal_text = homebrew_formula.render(
                minimal, "minimal", "immane/nxa", f"v{self.VERSION}")
            regular_text = homebrew_formula.render(
                regular, "server-web-tui", "immane/nxa", f"v{self.VERSION}")
        self.assertIn("class NxaRuntime < Formula", minimal_text)
        self.assertIn("class Nxa < Formula", regular_text)
        self.assertIn(f'url "https://github.com/immane/nxa/releases/download/v{self.VERSION}/'
                      f'nxa-{self.VERSION}-aarch64-apple-darwin-minimal.tar.gz"', minimal_text)
        self.assertIn(f'version "{self.VERSION}"', minimal_text)
        self.assertIn("depends_on arch: :arm64", minimal_text)
        self.assertIn("depends_on :macos", minimal_text)
        self.assertIn('conflicts_with "nxa", because: "both formulas install the nxa executable"',
                      minimal_text)
        self.assertIn('conflicts_with "nxa-runtime", because: "both formulas install the nxa executable"',
                      regular_text)
        self.assertIn('libexec.install "libexec/nxa"', minimal_text)
        self.assertIn('bin.install_symlink libexec/"nxa/nxa"', minimal_text)
        self.assertIn("unavailable in this build", minimal_text)
        self.assertIn("Usage: nxa tui", regular_text)
        self.assertNotIn("unavailable in this build", regular_text)

    def test_rejects_wrong_variant_or_sidecar(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive = self.archive(root, "minimal")
            with self.assertRaisesRegex(ValueError, "variant"):
                homebrew_formula.render(archive, "server-web-tui", "immane/nxa", "v1.0.0")
            archive.with_suffix(".gz.sha256").write_text("bad  " + archive.name + "\n")
            with self.assertRaisesRegex(ValueError, "sidecar"):
                homebrew_formula.render(archive, "minimal", "immane/nxa", "v1.0.0")


class WindowsMxcPackageTests(unittest.TestCase):
    EXECUTOR = "package/bin/x64/wxc-exec.exe"
    LICENSE = "package/LICENSE.md"
    IMAGE = b"synthetic executor"

    def source(self, entries=None):
        if entries is None:
            entries = [
                (self.EXECUTOR, self.IMAGE),
                (self.LICENSE, b"synthetic license"),
                ("package/bin/x64/mxc_ffi.dll", b"not part of this component"),
                ("package/bin/arm64/wxc-exec.exe", b"wrong target"),
            ]
        output = io.BytesIO()
        with tarfile.open(fileobj=output, mode="w:gz") as archive:
            for name, data in entries:
                item = tarfile.TarInfo(name)
                if data is None:
                    item.type, item.linkname = tarfile.SYMTYPE, "elsewhere"
                    archive.addfile(item)
                else:
                    item.size = len(data)
                    archive.addfile(item, io.BytesIO(data))
        return output.getvalue()

    def build(self, raw, pinned_source=None):
        pinned = raw if pinned_source is None else pinned_source
        integrity = "sha512-" + base64.b64encode(hashlib.sha512(pinned).digest()).decode("ascii")
        with patch.multiple(
            mxc,
            UPSTREAM_INTEGRITY=integrity,
            EXECUTOR_SHA256=hashlib.sha256(self.IMAGE).hexdigest(),
        ):
            return mxc.build_asset(raw)

    def test_asset_is_deterministic_and_contains_only_the_x64_image_and_license(self):
        source = self.source()
        asset = self.build(source)
        self.assertEqual(asset, self.build(source))
        with zipfile.ZipFile(io.BytesIO(asset)) as archive:
            self.assertEqual(archive.namelist(), ["LICENSE.md", "manifest.json", "wxc-exec.exe"])
            self.assertEqual(archive.read("wxc-exec.exe"), self.IMAGE)
            self.assertEqual(archive.read("LICENSE.md"), b"synthetic license")
            manifest = json.loads(archive.read("manifest.json"))
            self.assertEqual(manifest["target"], "x86_64-pc-windows-msvc")
            self.assertEqual(set(manifest["files"]), {"wxc-exec.exe", "LICENSE.md"})
            for path, metadata in manifest["files"].items():
                content = archive.read(path)
                self.assertEqual(metadata["bytes"], len(content))
                self.assertEqual(metadata["sha256"], hashlib.sha256(content).hexdigest())

    def test_refuses_modified_archive_or_incorrect_executor(self):
        source = self.source()
        with self.assertRaisesRegex(ValueError, "archive integrity mismatch"):
            self.build(source + b"tampered", source)
        wrong_image = self.source([(self.EXECUTOR, b"wrong"), (self.LICENSE, b"license")])
        with self.assertRaisesRegex(ValueError, "executor checksum mismatch"):
            self.build(wrong_image)

    def test_help_points_to_pinned_manual_downloads(self):
        help_text = subprocess.check_output(
            [sys.executable, "-B", SCRIPTS / "package-windows-mxc.py", "--help"], text=True
        )
        self.assertIn("https://registry.npmjs.org/@microsoft/mxc-sdk/-/mxc-sdk-1.1.0.tgz", help_text)
        self.assertIn("https://github.com/microsoft/mxc/releases/tag/v1.1.0", help_text)
        self.assertIn("different binaries; not accepted", help_text)
        self.assertIn("no automatic download", help_text)

    def test_refuses_missing_duplicate_and_link_entries(self):
        for entries, reason in [
            ([(self.EXECUTOR, self.IMAGE)], "missing"),
            ([(self.EXECUTOR, self.IMAGE)] * 2, "invalid"),
            ([(self.EXECUTOR, None), (self.LICENSE, b"license")], "invalid"),
        ]:
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                self.build(self.source(entries))


class WindowsPortablePackageTests(unittest.TestCase):
    REVISION = "1" * 40

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.stage = self.root / "stage"
        self.stage.mkdir()
        (self.root / "crates/nxa-cli").mkdir(parents=True)
        (self.root / "crates/nxa-cli/Cargo.toml").write_text('[package]\nversion = "1.0.0-beta.1"\n')
        (self.root / "packaging/windows").mkdir(parents=True)
        (self.root / "packaging/windows/START-HERE.txt").write_text("fixture instructions")
        (self.root / "LICENSE").write_text("fixture license")
        (self.stage / "nxa.exe").write_bytes(self.image(subsystem=2))
        (self.stage / "nxa-cli.exe").write_bytes(self.image(subsystem=3))
        for notice in windows_package.SDK_NOTICES:
            (self.stage / notice).write_text(f"fixture {notice}")

    @staticmethod
    def image(*, machine=0x8664, subsystem=3):
        # Synthetic PE headers only. Never executed or shipped.
        image = bytearray(64 + 24 + 112 + 40)
        image[:2] = b"MZ"
        struct.pack_into("<I", image, 60, 64)
        image[64:68] = b"PE\0\0"
        struct.pack_into("<HH", image, 68, machine, 1)
        struct.pack_into("<HH", image, 84, 112, 0x0002)
        struct.pack_into("<H", image, 88, 0x020B)
        struct.pack_into("<H", image, 88 + 68, subsystem)
        return image

    def package(self, out="dist", revision=REVISION):
        return windows_package.create_archive(self.root, self.stage, self.root / out, revision)

    def test_fixed_portable_layout_does_not_ship_mxc_or_other_staged_files(self):
        (self.stage / "wxc-exec.exe").write_bytes(b"not part of the base package")
        (self.stage / "WebView2Loader.dll").write_bytes(b"statically linked instead")
        (self.stage / "not-for-release.dll").write_bytes(b"also excluded")
        package_path = self.package()
        self.assertEqual(package_path.name, "nxa-1.0.0-beta.1-x86_64-pc-windows-msvc.zip")
        prefix = package_path.stem + "/"
        expected = {"nxa.exe", "nxa-cli.exe", "LICENSE", "START-HERE.txt", *windows_package.SDK_NOTICES}
        with zipfile.ZipFile(package_path) as archive:
            self.assertEqual(set(archive.namelist()), {prefix + name for name in expected | {"manifest.json"}})
            manifest = json.loads(archive.read(prefix + "manifest.json"))
            self.assertEqual(manifest["build_revision"], self.REVISION)
            self.assertEqual(set(manifest["files"]), expected)
            for name, entry in manifest["files"].items():
                data = archive.read(prefix + name)
                self.assertEqual(entry, {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()})
        digest = hashlib.sha256(package_path.read_bytes()).hexdigest()
        self.assertEqual(package_path.with_suffix(".zip.sha256").read_text().split(),
                         [digest, package_path.name])
        self.assertEqual(package_path.read_bytes(), self.package("repeat").read_bytes())
        with self.assertRaises(FileExistsError):
            self.package()

    def test_rejects_wrong_target_or_non_desktop_launcher_before_writing(self):
        launcher = self.stage / "nxa.exe"
        for image, reason in [
            (b"not a PE file", "Windows x64 PE"),
            (self.image(machine=0xAA64, subsystem=2), "Windows x64 PE"),
            (self.image(), "subsystem"),
        ]:
            with self.subTest(reason=reason):
                launcher.write_bytes(image)
                with self.assertRaisesRegex(ValueError, reason):
                    self.package()
                self.assertFalse((self.root / "dist").exists())

    def test_rejects_missing_or_non_console_backend_and_invalid_revision(self):
        cli = self.stage / "nxa-cli.exe"
        cli.unlink()
        with self.assertRaisesRegex(ValueError, "missing staged executable"):
            self.package()
        cli.write_bytes(self.image(subsystem=2))
        with self.assertRaisesRegex(ValueError, "subsystem"):
            self.package()
        with self.assertRaisesRegex(ValueError, "Git revision"):
            self.package(revision="unknown")
        self.assertFalse((self.root / "dist").exists())

    def test_requires_redistribution_notices(self):
        (self.stage / windows_package.SDK_NOTICES[0]).unlink()
        with self.assertRaises(FileNotFoundError):
            self.package()
        self.assertFalse((self.root / "dist").exists())

    def test_native_build_stages_both_binaries_and_records_build_inputs(self):
        raw = WindowsBuildSdkTests.sample()
        expected_revision = self.REVISION
        calls = []

        def compile_fixture(command, **kwargs):
            calls.append(command)
            if command[:2] == ["cmake", "--build"]:
                image = Path(command[2]) / "Release/nxa.exe"
                image.parent.mkdir(parents=True)
                image.write_bytes(self.image(subsystem=2))
            if command[:2] == ["cargo", "build"]:
                self.assertEqual(command[command.index("-p") + 1], "nxa-cli")
                self.assertEqual(command[command.index("--profile") + 1], "release-package")
                self.assertIn("windows-beta", command)
                self.assertIn("--locked", command)
                self.assertIn("--offline", command)
                self.assertIn("+crt-static", kwargs["env"]["CARGO_ENCODED_RUSTFLAGS"])
                rust = Path(command[command.index("--target-dir") + 1])
                image = rust / windows_package.TARGET / "release-package/nxa.exe"
                image.parent.mkdir(parents=True)
                image.write_bytes(self.image(subsystem=3))

        with patch.multiple(
            windows_build,
            require_native_x64=lambda _: None,
            source_revision=lambda _: expected_revision,
            read_sdk=lambda _: raw,
            SDK_SHA256=hashlib.sha256(raw).hexdigest(),
        ), patch.object(windows_build.subprocess, "run", side_effect=compile_fixture):
            result = windows_build.build(self.root, self.root / "dist", Path("fixture.nupkg"), True)
        self.assertEqual([command[0] for command in calls], ["cmake", "cmake", "cargo"])
        with zipfile.ZipFile(result) as archive:
            manifest = json.loads(archive.read(result.stem + "/manifest.json"))
        self.assertEqual(manifest["build"]["cli_features"], ["windows-beta"])
        self.assertEqual(manifest["build"]["cli_profile"], "release-package")
        self.assertIs(manifest["build"]["static_crt"], True)
        self.assertEqual(manifest["build"]["webview2_sdk"]["sha256"], hashlib.sha256(raw).hexdigest())
        self.assertEqual(manifest["build_revision"], expected_revision)

    def test_minimal_tar_archive_layout_and_checksum(self):
        build_inputs = {"cli_features": ["session-tasks-internal"], "static_crt": True}
        archive = windows_package.create_minimal_archive(
            self.root, self.stage / "nxa-cli.exe", self.root / "minimal", self.REVISION,
            build_inputs=build_inputs)
        self.assertEqual(archive.name,
                         "nxa-1.0.0-beta.1-x86_64-pc-windows-msvc-minimal.tar.gz")
        prefix = archive.name.removesuffix(".tar.gz") + "/"
        expected = {"nxa-cli.exe", "LICENSE", "manifest.json"}
        with tarfile.open(archive) as package_tar:
            self.assertEqual(set(package_tar.getnames()), {prefix + name for name in expected})
            manifest = json.loads(package_tar.extractfile(prefix + "manifest.json").read())
            self.assertEqual(manifest["schema"], "nxa.release/3")
            self.assertEqual(manifest["variant"], "minimal")
            self.assertEqual(manifest["target"], windows_package.TARGET)
            self.assertEqual(manifest["build_revision"], self.REVISION)
            self.assertEqual(set(manifest["files"]), {"nxa-cli.exe", "LICENSE"})
            for name, entry in manifest["files"].items():
                data = package_tar.extractfile(prefix + name).read()
                self.assertEqual(entry["bytes"], len(data))
                self.assertEqual(entry["sha256"], hashlib.sha256(data).hexdigest())
            self.assertEqual(manifest["build"]["cli_features"], ["session-tasks-internal"])
            self.assertIs(manifest["build"]["static_crt"], True)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        self.assertEqual(Path(str(archive) + ".sha256").read_text().split(),
                         [digest, archive.name])
        repeat = windows_package.create_minimal_archive(
            self.root, self.stage / "nxa-cli.exe", self.root / "minimal-repeat", self.REVISION,
            build_inputs=build_inputs)
        self.assertEqual(archive.read_bytes(), repeat.read_bytes())
        with self.assertRaises(FileExistsError):
            windows_package.create_minimal_archive(
                self.root, self.stage / "nxa-cli.exe", self.root / "minimal", self.REVISION,
                build_inputs=build_inputs)

    def test_minimal_rejects_wrong_executable_or_revision(self):
        missing = self.stage / "missing.exe"
        with self.assertRaisesRegex(ValueError, "missing staged executable"):
            windows_package.create_minimal_archive(
                self.root, missing, self.root / "rejected-missing", self.REVISION)
        (self.stage / "desktop.exe").write_bytes(self.image(subsystem=2))
        with self.assertRaisesRegex(ValueError, "subsystem"):
            windows_package.create_minimal_archive(
                self.root, self.stage / "desktop.exe", self.root / "rejected-subsystem", self.REVISION)
        with self.assertRaisesRegex(ValueError, "Git revision"):
            windows_package.create_minimal_archive(
                self.root, self.stage / "nxa-cli.exe", self.root / "rejected-revision", "unknown")
        self.assertFalse((self.root / "rejected-missing").exists())
        self.assertFalse((self.root / "rejected-subsystem").exists())
        self.assertFalse((self.root / "rejected-revision").exists())

    def test_native_minimal_build_uses_console_features_and_static_crt(self):
        expected_revision = self.REVISION
        calls = []

        def compile_fixture(command, **kwargs):
            calls.append((command, kwargs))
            rust = Path(command[command.index("--target-dir") + 1])
            image = rust / windows_package.TARGET / "release-package/nxa.exe"
            image.parent.mkdir(parents=True)
            image.write_bytes(self.image(subsystem=3))

        with patch.multiple(
            windows_build,
            require_native_x64=lambda _: None,
            source_revision=lambda _: expected_revision,
        ), patch.object(windows_build.subprocess, "run", side_effect=compile_fixture):
            result = windows_build.build_minimal(self.root, self.root / "minimal-native", True)
        self.assertEqual(result.name,
                         "nxa-1.0.0-beta.1-x86_64-pc-windows-msvc-minimal.tar.gz")
        self.assertEqual(len(calls), 1)
        command, kwargs = calls[0]
        self.assertEqual(command[:2], ["cargo", "build"])
        self.assertIn("--no-default-features", command)
        self.assertEqual(command[command.index("--features") + 1], "session-tasks-internal")
        self.assertNotIn("windows-beta", command)
        self.assertIn("--offline", command)
        self.assertIn("+crt-static", kwargs["env"]["CARGO_ENCODED_RUSTFLAGS"])
        with tarfile.open(result) as package_tar:
            manifest = json.loads(package_tar.extractfile(
                result.name.removesuffix(".tar.gz") + "/manifest.json").read())
        self.assertEqual(manifest["build"]["cli_features"], ["session-tasks-internal"])
        self.assertEqual(manifest["build"]["cli_profile"], "release-package")
        self.assertIs(manifest["build"]["static_crt"], True)


class WindowsBuildSdkTests(unittest.TestCase):
    @staticmethod
    def sample():
        raw = io.BytesIO()
        with zipfile.ZipFile(raw, "w") as archive:
            for name in (*windows_build.SDK_BUILD_FILES, *windows_build.SDK_NOTICES):
                archive.writestr(name, name.encode())
            archive.writestr("build/native/arm64/WebView2LoaderStatic.lib", "not x64")
            archive.writestr("build/native/x64/WebView2Loader.dll", "not the static loader")
        return raw.getvalue()

    def test_only_pinned_build_inputs_and_notices_are_materialized(self):
        raw = self.sample()
        with tempfile.TemporaryDirectory() as tmp, patch.object(
            windows_build, "SDK_SHA256", hashlib.sha256(raw).hexdigest()
        ):
            root = Path(tmp)
            sdk, stage = root / "sdk", root / "stage"
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                windows_build.materialize_sdk(raw + b"tampered", sdk, stage)
            self.assertFalse(sdk.exists())
            self.assertFalse(stage.exists())
            windows_build.materialize_sdk(raw, sdk, stage)
            files = {path.relative_to(sdk).as_posix() for path in sdk.rglob("*") if path.is_file()}
            self.assertEqual(files, set(windows_build.SDK_BUILD_FILES))
            self.assertEqual({path.name for path in stage.iterdir()}, set(windows_package.SDK_NOTICES))

    def test_non_windows_build_fails_before_fetching_or_creating_outputs(self):
        with patch.object(windows_build.platform, "system", return_value="Darwin"), patch.object(
            windows_build, "read_sdk"
        ) as fetch:
            with self.assertRaisesRegex(ValueError, "native Windows x64"):
                windows_build.build(Path("."), Path("dist"), None, False)
            fetch.assert_not_called()


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / "scripts").mkdir()
        (self.root / "binaries").mkdir()
        (self.root / "LICENSE").write_text("test license")
        for name in ("config.sh", "install-release.py"):
            (self.root / "scripts" / name).write_text("test script")
        (self.root / "scripts/nxa-release").write_bytes((SCRIPTS / "nxa-release").read_bytes())
        (self.root / "binaries/nxa").write_text("test binary nxa")

    def archive(self, directory="dist"):
        architecture = "aarch64" if platform.machine() == "arm64" else platform.machine()
        target = f"{architecture}-apple-darwin" if platform.system() == "Darwin" else f"{architecture}-unknown-linux-gnu"
        return package.create_archive(self.root, self.root / "binaries",
                                      self.root / directory, "1.0-test", target, {})

    def extract(self):
        archive = self.archive()
        with tarfile.open(archive) as tar:
            tar.extractall(self.root / "extracted", filter="data")
        return next((self.root / "extracted").iterdir())

    def test_default_packages_omit_container_and_keep_session_tasks(self):
        self.assertEqual(package.DEFAULT_VARIANT, "server-web-tui")
        self.assertEqual(package.FEATURES, "tui,web,session-tasks-internal")
        self.assertEqual(package.VARIANTS, {
            "minimal": "session-tasks-internal",
            "server-web-tui": "tui,web,session-tasks-internal",
            "full": "tui,web,app,session-tasks-internal",
        })
        macos = (SCRIPTS / "package-macos-dmg.sh").read_text()
        self.assertIn("\nFEATURES=session-tasks-internal\n", macos)
        install = (SCRIPTS / "install.sh").read_text()
        self.assertIn("nxa-server/web", install)
        self.assertIn("nxa-server/session-tasks-internal", install)
        self.assertNotIn("nxa-server/container", install)
        self.assertNotIn("nxa-headless/container", install)

    def test_native_archives_build_variants_with_expected_features(self):
        for system, machine, target in [
            ("Linux", "x86_64", "x86_64-unknown-linux-gnu"),
            ("Darwin", "arm64", "aarch64-apple-darwin"),
        ]:
            for variant, features, needs_esbuild in [
                ("minimal", "session-tasks-internal", False),
                ("server-web-tui", "tui,web,session-tasks-internal", True),
                ("full", "tui,web,app,session-tasks-internal", True),
            ]:
                with self.subTest(system=system, variant=variant), \
                        patch.object(sys, "argv", ["package-release.py", "--offline", "--variant", variant]), \
                        patch.object(platform, "system", return_value=system), \
                        patch.object(platform, "machine", return_value=machine), \
                        patch.object(package, "output", return_value=f"host: {target}"), \
                        patch.object(subprocess, "check_output", return_value=b""), \
                        patch.object(package, "esbuild_executable", return_value="/opt/esbuild") as minifier, \
                        patch.object(subprocess, "run") as run, \
                        patch.object(package, "create_archive") as archive, patch("builtins.print"):
                    package.main()
                    if needs_esbuild:
                        minifier.assert_called_once_with(SCRIPTS.parent)
                    else:
                        minifier.assert_not_called()
                    commands = [call.args[0] for call in run.call_args_list]
                    cargo_call = next(call for call in run.call_args_list if call.args[0][0] == "cargo")
                    cargo = cargo_call.args[0]
                    self.assertIn("--no-default-features", cargo)
                    self.assertEqual(cargo[cargo.index("--features") + 1], features)
                    self.assertEqual(cargo[cargo.index("--profile") + 1],
                                     "release-linux-package" if system == "Linux" else "release-package")
                    if needs_esbuild:
                        self.assertEqual(cargo_call.kwargs["env"]["NXA_ESBUILD"], "/opt/esbuild")
                    provenance = archive.call_args.args[-1]
                    self.assertEqual(provenance["features"], features.split(","))
                    self.assertEqual(provenance["variant"], variant)
                    self.assertEqual(archive.call_args.kwargs["variant"], variant)
                    if system == "Darwin":
                        self.assertEqual(provenance["signing"], "ad-hoc")
                        codesign_calls = [command for command in commands if command[0] == "codesign"]
                        self.assertEqual(len(codesign_calls), 2)
                        self.assertIn("--sign", codesign_calls[0])
                        self.assertEqual(codesign_calls[0][codesign_calls[0].index("--sign") + 1], "-")
                    else:
                        self.assertNotIn("signing", provenance)
                        self.assertFalse(any(command[0] == "codesign" for command in commands))

    def test_macos_archive_uses_configured_signing_identity(self):
        with patch.object(package.subprocess, "run") as run:
            self.assertEqual(package.sign_macos_binary(Path("/tmp/nxa"), "Developer ID Application: Fixture"),
                             "developer-id")
        self.assertEqual([call.args[0] for call in run.call_args_list], [
            ["codesign", "--force", "--sign", "Developer ID Application: Fixture", "--pagesize", "16384", "/tmp/nxa"],
            ["codesign", "--verify", "--strict", "/tmp/nxa"],
        ])

    def test_native_esbuild_version_is_pinned(self):
        with patch.object(package, "output", return_value="0.28.2"), \
                patch.dict(os.environ, {"NXA_ESBUILD": "/opt/esbuild"}):
            self.assertEqual(package.esbuild_executable(self.root), "/opt/esbuild")
        with patch.object(package, "output", return_value="0.27.0"), \
                patch.dict(os.environ, {"NXA_ESBUILD": "/opt/esbuild"}):
            with self.assertRaisesRegex(RuntimeError, "0.28.2"):
                package.esbuild_executable(self.root)
        with patch.object(package, "output", side_effect=FileNotFoundError("missing")), \
                patch.dict(os.environ, {}, clear=True):
            with self.assertRaisesRegex(RuntimeError, "NXA_ESBUILD"):
                package.esbuild_executable(self.root)

    def test_deterministic_archive_and_checksum(self):
        first, second = self.archive(), self.archive("second")
        self.assertEqual(first.read_bytes(), second.read_bytes())
        self.assertEqual(first.with_suffix(".gz.sha256").read_text().split()[0],
                         hashlib.sha256(first.read_bytes()).hexdigest())
        with self.assertRaises(FileExistsError):
            self.archive()

    def test_variant_archive_name_and_manifest(self):
        architecture = "aarch64" if platform.machine() == "arm64" else platform.machine()
        target = f"{architecture}-apple-darwin" if platform.system() == "Darwin" else f"{architecture}-unknown-linux-gnu"
        minimal = package.create_archive(self.root, self.root / "binaries", self.root / "minimal",
                                         "1.0-test", target, {"variant": "minimal"}, variant="minimal")
        full = package.create_archive(self.root, self.root / "binaries", self.root / "full",
                                      "1.0-test", target, {"variant": "full"}, variant="full")
        self.assertEqual(minimal.name, f"nxa-1.0-test-{target}-minimal.tar.gz")
        self.assertEqual(full.name, f"nxa-1.0-test-{target}.tar.gz")
        with tarfile.open(minimal) as archive:
            manifest = json.loads(archive.extractfile(archive.getnames()[0].split("/")[0] + "/manifest.json").read())
        self.assertEqual(manifest["variant"], "minimal")
        with self.assertRaisesRegex(ValueError, "unsupported package variant"):
            package.create_archive(self.root, self.root / "binaries", self.root / "bad",
                                   "1.0-test", target, {}, variant="unknown")

    def test_install_and_tamper_rejection_before_writes(self):
        root = self.extract()
        destination = self.root / "installed"
        installer.install(root, destination)
        self.assertEqual({path.name for path in destination.iterdir()}, {"nxa"})
        self.assertEqual({path.name for path in (destination.parent / PRIVATE).iterdir()},
                          {"nxa", "nxa-config-multicall"})
        self.assertEqual((destination / "nxa").stat().st_mode & 0o777, 0o755)
        self.assertEqual((destination.parent / PRIVATE / "nxa").stat().st_mode & 0o777, 0o755)
        (root / PRIVATE / "nxa-config-multicall").write_text("tampered")
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            installer.install(root, self.root / "rejected")
        self.assertFalse((self.root / "rejected").exists())

    def test_tampered_launcher_rejected_before_writes(self):
        root = self.extract()
        (root / "bin/nxa").write_text("tampered")
        destination = self.root / "rejected"
        with self.assertRaisesRegex(ValueError, "checksum mismatch: nxa$"):
            installer.install(root, destination)
        self.assertFalse(destination.exists())

    def test_launcher_preserves_arguments_and_exit_status(self):
        destination = self.root / "installed with spaces"
        (self.root / "binaries/nxa").write_text("#!/bin/sh\nprintf '%s\\n' \"$@\"\nexit 17\n")
        installer.install(self.extract(), destination)
        env = dict(os.environ, PATH=str(destination))
        for command in ("tui", "server", "headless", "config"):
            with self.subTest(command=command):
                args = ["--flag", "two words", "", "*", "--help"]
                result = subprocess.run(["nxa", command, *args], env=env,
                                        capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, 17, result.stderr)
                self.assertEqual(result.stdout.splitlines(), [command, *args])

    def test_launcher_passes_help_and_unknown_command_to_the_binary(self):
        (self.root / "binaries/nxa").write_text(
            '#!/bin/sh\ncase "${1-}" in\n'
            '""|--help|-h) printf "fixture help\\n";;\n'
            '*) printf "fixture unknown: %s\\n" "$1" >&2; exit 2;;\nesac\n'
        )
        destination = self.root / "installed"
        installer.install(self.extract(), destination)
        for args in ([], ["--help"], ["-h"]):
            with self.subTest(args=args):
                result = subprocess.run([destination / "nxa", *args], capture_output=True,
                                        text=True, stdin=subprocess.DEVNULL, timeout=10)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, "fixture help\n")
        result = subprocess.run([destination / "nxa", "unknown"], capture_output=True,
                                text=True, timeout=10)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertIn("fixture unknown: unknown", result.stderr)

    def test_interactive_bare_launcher_execs_multicall_without_injecting_arguments(self):
        root = self.extract()
        tui = root / PRIVATE / "nxa"
        tui.write_text("#!/bin/sh\nprintf '%s:%s\\n' \"$$\" \"$#\" >&2\nkill -TERM \"$$\"\n")
        master, terminal = pty.openpty()
        try:
            with subprocess.Popen([root / "bin/nxa"], stdin=terminal, stdout=terminal,
                                  stderr=subprocess.PIPE, text=True) as proc:
                _, stderr = proc.communicate(timeout=10)
                self.assertEqual(proc.returncode, -signal.SIGTERM)
                self.assertEqual(stderr.strip(), f"{proc.pid}:0")
        finally:
            os.close(terminal)
            os.close(master)

    def test_missing_companion_does_not_fall_back_to_path(self):
        root = self.extract()
        sibling = root / PRIVATE / "nxa"
        other = self.root / "other"
        other.mkdir()
        alternate = other / sibling.name
        alternate.write_text("#!/bin/sh\nexit 0\n")
        alternate.chmod(0o755)
        sibling.unlink()
        env = dict(os.environ, PATH=str(other))
        result = subprocess.run([root / "bin/nxa", "server"], env=env,
                                capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 127)
        self.assertIn("bundled executable is missing", result.stderr)

    def test_installed_config_requires_its_private_validator(self):
        (self.root / "scripts/config.sh").write_bytes((SCRIPTS / "config.sh").read_bytes())
        destination = self.root / "installed"
        installer.install(self.extract(), destination)
        server = self.root / PRIVATE / "nxa"
        server.unlink()
        alternate = destination / "nxa-server"
        alternate.write_text("#!/bin/sh\nexit 0\n")
        alternate.chmod(0o755)
        config = self.root / "config.json"
        env = dict(os.environ, NXA_CONFIG=str(config),
                   PATH=f"{destination}{os.pathsep}{os.environ['PATH']}")
        result = subprocess.run([server.with_name("nxa-config-multicall"), "provider"], input="",
                                env=env, capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 1)
        self.assertIn("bundled validator is missing", result.stderr)
        self.assertFalse(config.exists())

    def test_uninstall_removes_launcher_and_companions_only(self):
        destination = self.root / "installed"
        installer.install(self.extract(), destination)
        unrelated = destination / "unrelated"
        unrelated.touch()
        previous = destination / "nxa-server"
        previous.touch()
        (destination.parent / PRIVATE / "nxa-tui").touch()
        result = subprocess.run(["sh", SCRIPTS / "uninstall.sh", destination], input="y\n",
                                capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(set(destination.iterdir()), {unrelated, previous})
        self.assertFalse((destination.parent / PRIVATE).exists())

    def test_source_and_destination_symlinks_rejected(self):
        root = self.extract()
        destination = self.root / "installed"
        destination.mkdir()
        victim = self.root / "victim"
        victim.write_text("unchanged")
        private = destination.parent / PRIVATE
        private.mkdir(parents=True)
        (private / "nxa").symlink_to(victim)
        with self.assertRaisesRegex(ValueError, "symbolic-link destination"):
            installer.install(root, destination)
        self.assertEqual(victim.read_text(), "unchanged")
        (root / PRIVATE / "nxa").unlink()
        (root / PRIVATE / "nxa").symlink_to(victim)
        with self.assertRaisesRegex(ValueError, "regular release file"):
            installer.install(root, self.root / "rejected")

    def test_install_and_uninstall_reject_symlinked_private_directory(self):
        root = self.extract()
        destination = self.root / "installed"
        (self.root / PRIVATE.parent).mkdir()
        victim = self.root / "victim"
        victim.mkdir()
        (victim / "nxa-tui").touch()
        (self.root / PRIVATE).symlink_to(victim, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "symbolic-link destination"):
            installer.install(root, destination)
        self.assertFalse(destination.exists())
        result = subprocess.run(["sh", SCRIPTS / "uninstall.sh", destination], input="y\n",
                                capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 1)
        self.assertTrue((victim / "nxa-tui").exists())

    def test_wrong_platform_rejected_before_install(self):
        root = self.extract()
        path = root / "manifest.json"
        manifest = json.loads(path.read_text())
        manifest["machine"] = "different-architecture"
        path.write_text(json.dumps(manifest))
        with self.assertRaisesRegex(ValueError, "platform does not match"):
            installer.install(root, self.root / "rejected")
        self.assertFalse((self.root / "rejected").exists())

    def test_replacement_does_not_modify_existing_hardlink(self):
        root = self.extract()
        destination = self.root / "installed"
        destination.mkdir()
        victim = self.root / "victim"
        victim.write_text("old binary")
        private = destination.parent / PRIVATE
        private.mkdir(parents=True)
        (private / "nxa").hardlink_to(victim)
        installer.install(root, destination)
        self.assertEqual(victim.read_text(), "old binary")
        self.assertEqual((private / "nxa").read_text(), "test binary nxa")

    def test_verified_bytes_survive_source_change(self):
        root = self.extract()
        original_mkdir = Path.mkdir

        def mutate_source(path, *args, **kwargs):
            (root / PRIVATE / "nxa").write_text("changed after verification")
            return original_mkdir(path, *args, **kwargs)

        with patch.object(Path, "mkdir", mutate_source):
            installer.install(root, self.root / "installed")
        self.assertEqual((self.root / PRIVATE / "nxa").read_text(), "test binary nxa")

    def test_dangling_checksum_symlink_does_not_get_followed(self):
        destination = self.root / "dist"
        destination.mkdir()
        archive = self.archive("initial")
        sidecar = destination / f"{archive.name}.sha256"
        victim = self.root / "missing"
        sidecar.symlink_to(victim)
        with self.assertRaises(FileExistsError):
            self.archive()
        self.assertFalse(victim.exists())

    def test_rust_python_architecture_mismatch_rejected(self):
        with patch.object(package.platform, "system", return_value="Darwin"), \
                patch.object(package.platform, "machine", return_value="x86_64"):
            with self.assertRaisesRegex(ValueError, "matching native Python"):
                package.create_archive(self.root, self.root / "binaries", self.root / "rejected",
                                       "1.0-test", "aarch64-apple-darwin", {})
            with self.assertRaisesRegex(ValueError, "matching native Python"):
                package.native_platform("aarch64-apple-darwin")
        self.assertFalse((self.root / "rejected").exists())

    def test_target_platform_mapping(self):
        for target, system, machine in (
            ("aarch64-apple-darwin", "Darwin", "arm64"),
            ("x86_64-apple-darwin", "Darwin", "x86_64"),
            ("aarch64-unknown-linux-gnu", "Linux", "aarch64"),
            ("x86_64-unknown-linux-gnu", "Linux", "x86_64"),
        ):
            with self.subTest(target=target), \
                    patch.object(package.platform, "system", return_value=system), \
                    patch.object(package.platform, "machine", return_value=machine):
                self.assertEqual(package.native_platform(target), (system, machine))


if __name__ == "__main__":
    unittest.main()
