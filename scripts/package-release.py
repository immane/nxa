#!/usr/bin/env python3
"""Build a native, installer-aligned release archive without publishing it."""

import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import subprocess
import tarfile
import tomllib


VARIANTS = {
    "minimal": "session-tasks-internal",
    "server-web-tui": "tui,web,session-tasks-internal",
    "full": "tui,web,app,session-tasks-internal",
}
DEFAULT_VARIANT = "server-web-tui"
FEATURES = VARIANTS[DEFAULT_VARIANT]
ESBUILD_VERSION = "0.28.2"
SIGN_IDENTITY_ENV = "NXA_CODESIGN_IDENTITY"


def output(argv, root):
    return subprocess.check_output(argv, cwd=root, text=True).strip()


def esbuild_executable(root):
    executable = os.environ.get("NXA_ESBUILD", "esbuild")
    try:
        version = output([executable, "--version"], root)
    except (FileNotFoundError, OSError, subprocess.CalledProcessError) as error:
        raise RuntimeError(
            f"set NXA_ESBUILD to the esbuild {ESBUILD_VERSION} executable for Web asset minification"
        ) from error
    if version != ESBUILD_VERSION:
        raise RuntimeError(f"esbuild {ESBUILD_VERSION} is required for Web asset minification; got {version!r}")
    return executable


def native_platform(target):
    architecture = target.split("-", 1)[0]
    if architecture not in ("aarch64", "x86_64"):
        raise ValueError(f"unsupported release architecture: {target}")
    if target.endswith("-apple-darwin"):
        system, machine = "Darwin", "arm64" if architecture == "aarch64" else architecture
    elif "-linux-" in target:
        system, machine = "Linux", architecture
    else:
        raise ValueError(f"unsupported release target: {target}")
    if (system, machine) != (platform.system(), platform.machine()):
        raise ValueError(f"Rust target {target} does not match the Python host platform; "
                         "use matching native Python and Rust toolchains")
    return system, machine


def sign_macos_binary(binary, identity):
    if identity == "-":
        description = "ad-hoc"
    else:
        description = "developer-id"
    subprocess.run(["codesign", "--force", "--sign", identity, "--pagesize", "16384", str(binary)],
                   cwd=binary.parent, check=True)
    subprocess.run(["codesign", "--verify", "--strict", str(binary)], cwd=binary.parent, check=True)
    return description


def create_archive(root, binary_dir, destination, version, target, provenance, variant="full"):
    system, machine = native_platform(target)
    if variant not in VARIANTS:
        raise ValueError(f"unsupported package variant: {variant}")
    suffix = "" if variant == "full" else f"-{variant}"
    name = f"nxa-{version}-{target}{suffix}"
    destination.mkdir(parents=True, exist_ok=True)
    archive = destination / f"{name}.tar.gz"
    sidecar_path = archive.with_suffix(archive.suffix + ".sha256")
    if any(path.exists() or path.is_symlink() for path in (archive, sidecar_path)):
        raise FileExistsError(f"release output already exists: {archive}")
    files = {
        "bin/nxa": ((root / "scripts/nxa-release").read_bytes(), 0o755),
        "libexec/nxa/nxa": ((binary_dir / "nxa").read_bytes(), 0o755),
        "libexec/nxa/nxa-config-multicall": ((root / "scripts/config.sh").read_bytes(), 0o755),
        "install.py": ((root / "scripts/install-release.py").read_bytes(), 0o755),
        "LICENSE": ((root / "LICENSE").read_bytes(), 0o644),
    }
    manifest = {
        "schema": "nxa.release/3", "version": version, "target": target,
        "variant": variant,
        "system": system, "machine": machine,
        "build": provenance,
        "files": {path: {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                         "mode": format(mode, "04o")}
                  for path, (data, mode) in files.items()},
    }
    files["manifest.json"] = ((json.dumps(manifest, indent=2) + "\n").encode(), 0o644)
    # Fixed gzip/tar metadata makes packaging identical for identical inputs;
    # it does not claim that the compiler produces reproducible binaries.
    with archive.open("xb") as raw:
        with gzip.GzipFile(fileobj=raw, mode="wb", filename="", mtime=0) as compressed:
            with tarfile.open(fileobj=compressed, mode="w") as tar:
                for path, (data, mode) in sorted(files.items()):
                    entry = tarfile.TarInfo(f"{name}/{path}")
                    entry.size, entry.mode = len(data), mode
                    tar.addfile(entry, io.BytesIO(data))
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    with archive.with_suffix(archive.suffix + ".sha256").open("x") as sidecar:
        sidecar.write(f"{digest}  {archive.name}\n")
    return archive


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=Path("dist"))
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--variant", choices=sorted(VARIANTS), default=DEFAULT_VARIANT,
                        help="compile-time surface variant (default: %(default)s)")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    if platform.system() not in ("Darwin", "Linux"):
        parser.error("only native Linux and macOS builds are supported")
    compiler = output(["rustc", "-vV"], root)
    target = next(line.removeprefix("host: ") for line in compiler.splitlines()
                  if line.startswith("host: "))
    system, _ = native_platform(target)
    profile = "release-linux-package" if system == "Linux" else "release-package"
    features = VARIANTS[args.variant]
    version = tomllib.loads((root / "crates/nxa-cli/Cargo.toml").read_text())["package"]["version"]
    commit = output(["git", "rev-parse", "HEAD"], root)
    tracked_diff = subprocess.check_output(["git", "diff", "HEAD", "--binary"], cwd=root)
    status = output(["git", "status", "--porcelain", "--untracked-files=all"], root)
    source_paths = set(subprocess.check_output(["git", "ls-files", "-z"], cwd=root).decode().split("\0"))
    source_paths.update(f"scripts/{name}.py" for name in
                         ("package-release", "install-release", "test-release",
                          "check-terminal-package", "package-homebrew-formula"))
    source_paths.add("scripts/nxa-release")
    source_hash = hashlib.sha256()
    for path in sorted(source_paths - {""}):
        file = root / path
        if file.is_file():
            source_hash.update(path.encode() + b"\0" + hashlib.sha256(file.read_bytes()).digest())
    provenance = {
        "source_commit": commit, "source_dirty": bool(status),
        "source_files_sha256": source_hash.hexdigest(),
        "source_files_scope": "existing tracked files plus the release scripts; excludes other untracked files",
        "tracked_diff_sha256": hashlib.sha256(tracked_diff).hexdigest(),
        "untracked_files_present": any(line.startswith("?? ") for line in status.splitlines()),
        "rustc": compiler, "cargo": output(["cargo", "--version"], root),
        "lockfile_sha256": hashlib.sha256((root / "Cargo.lock").read_bytes()).hexdigest(),
        "variant": args.variant, "profile": profile, "features": features.split(","), "default_features": False,
        "locked": True,
        "offline": args.offline,
    }
    target_dir = root / "target/release-package"
    command = ["cargo", "build", "--profile", profile, "--locked",
               "--no-default-features", "--target", target,
               "--target-dir", str(target_dir), "-p", "nxa-cli", "--features", features, "--bin", "nxa"]
    if args.offline:
        command.append("--offline")
    env = os.environ.copy()
    if "web" in features.split(","):
        try:
            env["NXA_ESBUILD"] = esbuild_executable(root)
        except RuntimeError as error:
            parser.exit(2, f"{parser.prog}: error: {error}\n")
    if system == "Darwin":
        env.setdefault("MACOSX_DEPLOYMENT_TARGET", "13.0")
    subprocess.run(command, cwd=root, check=True, env=env)
    if system == "Darwin":
        binary = target_dir / target / profile / "nxa"
        identity = os.environ.get(SIGN_IDENTITY_ENV, "-")
        provenance["signing"] = sign_macos_binary(binary, identity)
    archive = create_archive(root, target_dir / target / profile, args.output_dir.resolve(),
                             version, target, provenance, variant=args.variant)
    print(f"{archive} ({archive.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
