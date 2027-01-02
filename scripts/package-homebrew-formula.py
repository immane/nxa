#!/usr/bin/env python3
"""Generate a Homebrew formula for a built macOS terminal tar.gz archive."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import tarfile


DEFAULT_REPOSITORY = "immane/nxa"
FORMULAS = {
    "minimal": {
        "token": "nxa-runtime",
        "desc": "Runtime CLI, headless and Server API for nxa",
        "conflict": "nxa",
        "test": """    assert_match "nxa #{version}", shell_output("#{bin}/nxa --version")
    assert_match "Configuration is valid.", shell_output("#{bin}/nxa server --tools none --check-config")
    assert_match "unavailable in this build", shell_output("#{bin}/nxa tui 2>&1", 2)""",
    },
    "server-web-tui": {
        "token": "nxa",
        "desc": "Terminal, embedded Web and Server for nxa",
        "conflict": "nxa-runtime",
        "test": """    assert_match "nxa #{version}", shell_output("#{bin}/nxa --version")
    assert_match "Configuration is valid.", shell_output("#{bin}/nxa server --tools none --check-config")
    assert_match "Usage: nxa tui", shell_output("#{bin}/nxa tui --help")""",
    },
}


def class_name(token):
    return "".join(part.capitalize() for part in token.split("-") if part)


def read_manifest(archive):
    with tarfile.open(archive, "r:gz") as package:
        members = package.getmembers()
        prefixes = {member.name.split("/", 1)[0] for member in members if "/" in member.name}
        if len(prefixes) != 1:
            raise ValueError("archive must have one top-level directory")
        prefix = prefixes.pop()
        member = package.getmember(f"{prefix}/manifest.json")
        return json.loads(package.extractfile(member).read())


def verify_sidecar(archive):
    sidecar = Path(str(archive) + ".sha256")
    if not sidecar.is_file():
        return hashlib.sha256(archive.read_bytes()).hexdigest()
    fields = sidecar.read_text(encoding="ascii").split()
    actual = hashlib.sha256(archive.read_bytes()).hexdigest()
    if len(fields) != 2 or fields[1] != archive.name or fields[0] != actual:
        raise ValueError("archive SHA-256 sidecar mismatch")
    return actual


def render(archive, variant, repository, tag, formula=None):
    if variant not in FORMULAS:
        raise ValueError(f"unsupported Homebrew variant: {variant}")
    archive = archive.resolve()
    manifest = read_manifest(archive)
    if manifest.get("variant") != variant:
        raise ValueError("archive variant does not match requested formula variant")
    if manifest.get("target") != "aarch64-apple-darwin":
        raise ValueError("Homebrew formulae target macOS arm64 only")
    version = manifest["version"]
    if not re.fullmatch(r"[0-9A-Za-z.+~-]+", version):
        raise ValueError("invalid formula version")
    token = formula or FORMULAS[variant]["token"]
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", token):
        raise ValueError("invalid Homebrew formula token")
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
        raise ValueError("repository must be owner/name")
    if not re.fullmatch(r"v[0-9A-Za-z.+~-]+", tag):
        raise ValueError("release tag must start with v")
    digest = verify_sidecar(archive)
    url = f"https://github.com/{repository}/releases/download/{tag}/{archive.name}"
    config = FORMULAS[variant]
    return f"""class {class_name(token)} < Formula
  desc "{config['desc']}"
  homepage "https://github.com/{repository}"
  url "{url}"
  version "{version}"
  sha256 "{digest}"
  license "MIT"

  depends_on arch: :arm64
  depends_on :macos
  conflicts_with "{config['conflict']}", because: "both formulas install the nxa executable"

  def install
    libexec.install "libexec/nxa"
    bin.install_symlink libexec/"nxa/nxa"
    doc.install "LICENSE"
  end

  test do
{config['test']}
  end
end
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--variant", required=True, choices=sorted(FORMULAS))
    parser.add_argument("--repository", default=DEFAULT_REPOSITORY)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--formula")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.output.exists() or args.output.is_symlink():
        parser.exit(2, f"refusing to overwrite {args.output}\n")
    try:
        text = render(args.archive, args.variant, args.repository, args.tag, args.formula)
    except (OSError, ValueError, KeyError, tarfile.TarError) as error:
        parser.exit(1, f"Homebrew formula generation failed: {error}\n")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(text, encoding="utf-8")
    print(args.output)


if __name__ == "__main__":
    main()
