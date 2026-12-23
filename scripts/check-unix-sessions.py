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

    migrate = ["migrate", "--from", "legacy-v5"]
    if sys.platform == "linux":
        migrate.extend(["--server-store", desktop])
        run("migrate", "--from", "legacy-v5", "--dry-run", code=1)
        run("migrate", "--from", "legacy-v5", "--server-store", store, "--yes", code=1)
    run(*migrate, "--dry-run")
    assert not store.exists()
    run(*migrate, "--yes")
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
    if sys.platform == "linux":
        for state in (home / "custom state", home / ".local/state"):
            env = {"HOME": str(home)}
            if state != home / ".local/state":
                env["XDG_STATE_HOME"] = str(state)
            hello = {"v": 1, "kind": "hello", "protocol": {"min": 1, "max": 1},
                     "client": "history-smoke"}
            child = subprocess.run(
                [binary, "headless", "--stdio", "--history-default"],
                cwd=home, env=env, input=json.dumps(hello) + "\n", text=True,
                capture_output=True, timeout=15, check=True,
            )
            assert json.loads(child.stdout.splitlines()[0])["kind"] == "ready"
            root = state / "nxa/sessions"
            assert (root / "session-store.lock").is_file()
            listing = subprocess.check_output(
                [binary, "sessions", "list", "--json"], cwd=home, env=env, timeout=15,
            )
            assert json.loads(listing)["sessions"] == []
        run(*migrate, "--yes", code=1)
        store = desktop
        inplace = ["migrate", "--from", "legacy-v5"]
        run(*inplace, "--server-store", desktop, "--yes", code=1)
        run(*inplace, "--dry-run")
        assert snapshot.read_bytes() == original
        run(*inplace, "--yes")
        backups = list(desktop.parent.glob("sessions.backup-*/session-store.json"))
        assert len(backups) == 1 and backups[0].read_bytes() == original
        assert len(json.loads(run("records", "demo", "--json"))["records"]) == 2
    print("Packaged migration, listing, preview, deletion and stale version checks passed.")


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as directory:
        check(Path(sys.argv[1]).resolve(), Path(directory))
