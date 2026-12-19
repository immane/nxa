"""Exercise the piped Unix installer without contacting GitHub."""
import hashlib
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest


class Installer(unittest.TestCase):
    def test_latest_beta_upgrade_and_corruption(self):
        with tempfile.TemporaryDirectory(prefix="nxa home ") as root:
            home = Path(root)
            asset = home / "nxa-linux-x64.tgz"
            for name, script in {
                "uname": 'case "$1" in -s) echo Linux;; -m) echo x86_64;; esac',
                "curl": """
while [ $# -gt 1 ]; do
    if [ "$1" = -o ]; then shift; out=$1; fi
    shift
done
case "$1" in
    */latest/download/*.sha256)
        if [ "$BETA" = yes ]; then echo 404; exit; fi
        cp "$HOME/${1##*/}" "$out"; echo 200 ;;
    https://api.github.com/repos/immane/nxa/releases)
        echo '  "browser_download_url": "https://github.com/immane/nxa/releases/download/v1-beta.1/nxa-linux-x64.tgz",' > "$out" ;;
    */download/v1-beta.1/*|*/latest/download/*.tgz) cp "$HOME/${1##*/}" "$out" ;;
    *) exit 1 ;;
esac""",
            }.items():
                (home / name).write_text("#!/bin/sh\nset -eu\n" + script)
                (home / name).chmod(0o755)
            env = dict(HOME=root, PATH=f"{root}:/usr/bin:/bin", BETA="no")
            def run():
                return subprocess.run(["sh"], input=Path(__file__).with_name("get.sh").read_bytes(),
                                      env=env, capture_output=True)
            binary = home / ".local/bin/nxa"
            for version in ("stable", "beta"):
                with tarfile.open(asset, "w:gz") as archive:
                    for name in ("nxa", "nxa-config-multicall"):
                        (home / name).write_text(f"#!/bin/sh\necho {version}\n")
                        archive.add(home / name, arcname=name)
                digest = hashlib.sha256(asset.read_bytes()).hexdigest()
                Path(str(asset) + ".sha256").write_text(f"{digest}  {asset.name}\n")
                result = run()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(version, binary.read_text())
                env["BETA"] = "yes"
            asset.write_bytes(b"corrupt")
            self.assertIn(b"checksum verification failed", run().stderr)
            self.assertIn("beta", binary.read_text())


if __name__ == "__main__":
    unittest.main()
