"""Exercise the installed migration and rewrite commands on disposable data."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def check(binary, home):
    store = home / "sessions"
    desktop = home / "desktop" / "sessions"
    desktop.mkdir(parents=True)
    snapshot = desktop / "session-store.json"
    snapshot.write_text(json.dumps({
        "revision": 5,
        "sessions": [{"session": "demo", "revision": 0, "logical_revision": 0,
                      "profile": "test", "messages": []}],
        "intents": [], "outcomes": [],
        "source_records": [
            {"session": "demo", "sequence": i, "run": "r",
             "item": {"kind": "user_text", "text": text}}
            for i, text in enumerate(["remove", "keep"], 1)
        ],
    }))
    (desktop / "session-projects.json").write_text('{"demo":"default"}')
    original = snapshot.read_bytes()

    def run(*args, code=0):
        result = subprocess.run(
            [binary, "sessions", *args, "--store", store], cwd=home,
            env={"HOME": str(home)}, stdin=subprocess.DEVNULL,
            capture_output=True, timeout=180,
        )
        assert result.returncode == code, result
        return result.stdout

    run("migrate", "--from", "legacy-v5", "--dry-run")
    assert not store.exists()
    run("migrate", "--from", "legacy-v5", "--yes")
    assert json.loads(run("list", "--json"))["sessions"][0]["session"] == "demo"
    before = json.loads(run("records", "demo", "--json"))
    delete = ["delete-records", "demo", "--seq", "1"]
    preview = json.loads(run(*delete, "--dry-run"))
    assert preview["sequences"] == [1] and before["version"] == preview["version"]
    run(*delete, code=1)
    run(*delete, "--yes", code=2)
    apply = [*delete, "--yes", "--if-version", preview["version"]]
    run(*apply)
    run(*apply, code=1)
    after = json.loads(run("records", "demo", "--json"))
    assert [(r["sequence"], r["preview"]) for r in after["records"]] == [(1, "keep")]
    assert snapshot.read_bytes() == original
    print("Packaged migration, listing, preview, deletion and stale version checks passed.")


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as directory:
        check(Path(sys.argv[1]).resolve(), Path(directory))
