"""Exercise installed revision-6 maintenance commands on disposable data."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

LAYOUT_DIAGNOSTIC = "unsupported session store layout; back up and reset the store"


def check(binary, home):
    store = home / "sessions"
    migration_lock = home / "sessions.migration.lock"

    def run(*args, code=0, stderr=None):
        result = subprocess.run(
            [binary, "sessions", *args, "--store", store], cwd=home,
            env={"HOME": str(home)}, stdin=subprocess.DEVNULL,
            capture_output=True, timeout=180,
        )
        assert result.returncode == code, result
        if stderr is not None:
            assert stderr.encode() in result.stderr, result
        return result.stdout

    run("migrate", "--from", "legacy-v5", "--yes", code=2)
    assert not store.exists()
    key = b"demo".hex()
    body = store / "sessions" / key
    body.mkdir(parents=True)
    (store / "locks").mkdir()
    for lock in ("index.lock", "session-store.lock", f"locks/{key}.lock"):
        (store / lock).touch()
    (store / "session-index.json").write_text(
        '[{"revision":6,"epoch":1}\n,{"generation":1,"logical_revision":0,"session":"demo","title":"remove"}\n]\n'
    )
    (store / "session-projects.json").write_text('{\n"demo":"default"\n}\n')
    events = [
        {"created_at": 1, "format": "nxa-session", "generation": 1,
         "revision": 6, "session": "demo"},
        {"kind": "checkpoint", "record": {"logical_revision": 0, "messages": [],
         "profile": "test", "revision": 0, "session": "demo"}},
    ]
    for i, text in enumerate(("remove", "keep"), 1):
        events.append({"kind": "source_batch", "record": [{
            "session": "demo", "sequence": i, "run": "r",
            "item": {"kind": "user_text", "text": text},
        }]})
    (body / "events.jsonl").write_text("".join(json.dumps(e) + "\n" for e in events))
    assert json.loads(run("list", "--json"))["sessions"][0]["session"] == "demo"
    assert not migration_lock.exists(), "inspection created an obsolete sibling lock"
    legacy_lock_bytes = b"obsolete migration lock\n"
    migration_lock.write_bytes(legacy_lock_bytes)
    delete = ["delete-records", "demo", "--seq", "1"]
    lock = store / "locks" / f"{key}.lock"
    index_lock = store / "index.lock"
    store_lock = store / "session-store.lock"
    before = json.loads(run("records", "demo", "--json"))
    for path in (index_lock, store_lock):
        path.unlink()
        run("list", "--json", code=1)
        assert not path.exists()
        path.touch(mode=0o600)
    lock.unlink()
    assert json.loads(run("list", "--json"))["sessions"][0]["session"] == "demo"
    assert not lock.exists()
    run("records", "demo", "--json", code=1)
    run(*delete, "--dry-run", code=1)
    run(*delete, "--yes", "--if-version", before["version"], code=1)
    assert not lock.exists()
    locks = store / "locks"
    locks.rmdir()
    assert json.loads(run("list", "--json"))["sessions"][0]["session"] == "demo"
    assert not locks.exists()
    run("records", "demo", "--json", code=1)
    run(*delete, "--dry-run", code=1)
    assert not locks.exists()
    locks.mkdir(mode=0o700)
    lock.touch(mode=0o600)
    preview = json.loads(run(*delete, "--dry-run"))
    assert preview["sequences"] == [1] and before["version"] == preview["version"]
    log = body / "events.jsonl"
    original = log.read_bytes()
    log.write_bytes(original + b'{"kind":"source_batch"')
    def snapshot():
        return {p: (p.stat().st_mtime_ns, p.read_bytes() if p.is_file() else None)
                for p in home.rglob("*")}
    torn = snapshot()
    run("list", "--json")
    run("records", "demo", "--json")
    # Listing and records can use the committed prefix, but a rewrite
    # preview must reject an incomplete log rather than repair it.
    run(*delete, "--dry-run", code=1)
    assert snapshot() == torn, "inspection must not repair a tail or publish metadata"
    log.write_bytes(original)
    run(*delete, code=1)
    run(*delete, "--yes", code=2)
    apply = [*delete, "--yes", "--if-version", preview["version"]]
    # A valid deletion token must not override a mixed or interrupted layout.
    for marker in (home / "sessions.migration.json", store / "session-store.json"):
        marker.write_bytes(b"legacy sentinel")
        mixed = snapshot()
        run("list", "--json", code=1, stderr=LAYOUT_DIAGNOSTIC)
        run(*apply, code=1, stderr=LAYOUT_DIAGNOSTIC)
        assert snapshot() == mixed, "refusal changed the store"
        marker.unlink()
    run(*apply)
    assert lock.is_file() and index_lock.is_file() and store_lock.is_file()
    run(*apply, code=1)
    after = json.loads(run("records", "demo", "--json"))
    assert [(r["sequence"], r["preview"]) for r in after["records"]] == [(1, "keep")]

    assert migration_lock.read_bytes() == legacy_lock_bytes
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
            assert not (state / "nxa/sessions.migration.lock").exists()
            listing = subprocess.check_output(
                [binary, "sessions", "list", "--json"], cwd=home, env=env, timeout=15,
            )
            assert json.loads(listing)["sessions"] == []
    print("Packaged listing, preview, deletion, stale version and layout checks passed.")


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as directory:
        check(Path(sys.argv[1]).resolve(), Path(directory))
