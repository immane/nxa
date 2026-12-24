#!/usr/bin/env python3
"""Offline tests for the standalone macOS revision-5 migration script."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("migrate-macos-sessions.py")


def write_private(path: Path, data: bytes) -> None:
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    path.write_bytes(data)
    path.chmod(0o600)


def write_json(path: Path, value) -> None:
    write_private(path, json.dumps(value, separators=(",", ":")).encode("utf-8"))


def checkpoint(session: str, revision: int = 1) -> dict:
    return {
        "session": session,
        "revision": 0,
        "logical_revision": revision,
        "profile": "test",
        "messages": [],
    }


def source(session: str, sequence: int, run: str, text: str) -> dict:
    return {
        "session": session,
        "sequence": sequence,
        "run": run,
        "item": {"kind": "user_text", "text": text},
    }


def intent(run: str, call: str) -> dict:
    return {
        "run": run,
        "call": call,
        "tool": "host_read",
        "tool_revision": 0,
        "args": "{}",
        "scope": "",
    }


def outcome(run: str, call: str, status="succeeded", effect="known_applied", evidence="host_observed") -> dict:
    return {
        "run": run,
        "call": call,
        "status": status,
        "effect": effect,
        "evidence": evidence,
        "truncated": False,
    }


def snapshot(sessions, records, intents=(), outcomes=()) -> dict:
    return {
        "revision": 5,
        "sessions": list(sessions),
        "intents": list(intents),
        "outcomes": list(outcomes),
        "source_records": list(records),
    }


def tree_contents(root: Path) -> dict[str, tuple[bytes, int]]:
    if not root.exists():
        return {}
    result = {}
    for current, dirs, files in os.walk(root):
        current_path = Path(current)
        dirs.sort()
        files.sort()
        for name in [*dirs, *files]:
            path = current_path / name
            rel = str(path.relative_to(root))
            if path.is_dir():
                result[rel] = (b"<dir>", path.stat().st_mode & 0o777)
            else:
                result[rel] = (path.read_bytes(), path.stat().st_mode & 0o777)
    return result


def assert_history_preserved(test, before: dict, after: dict):
    """Allow the lock file the migration creates for its legacy input."""
    expected = dict(before)
    if "session-store.lock" not in expected and "session-store.lock" in after:
        test.assertEqual(after["session-store.lock"], (b"", 0o600))
    after_without_lock = {k: v for k, v in after.items() if k != "session-store.lock"}
    expected_without_lock = {k: v for k, v in expected.items() if k != "session-store.lock"}
    test.assertEqual(after_without_lock, expected_without_lock)


def sibling(root: Path, suffix: str) -> Path:
    return root.with_name(root.name + suffix)


class Fixture:
    def __init__(self, base: Path, *, custom: bool = False):
        self.base = base
        base.mkdir(mode=0o700, parents=True, exist_ok=True)
        base.chmod(0o700)
        self.home = base / "home"
        self.workspace = base / "workspace"
        self.home.mkdir(mode=0o700)
        self.workspace.mkdir(mode=0o700)
        self.custom = custom
        if custom:
            self.root = base / "stores" / "history"
            self.root.parent.mkdir(mode=0o700, parents=True)
            self.root.parent.chmod(0o700)
            self.app = self.root.parent / "desktop" / "sessions"
            config_dir = self.root.parent
        else:
            self.nxa = self.home / "Library" / "Application Support" / "nxa"
            self.nxa.mkdir(mode=0o700, parents=True)
            self.root = self.nxa / "sessions"
            self.app = self.nxa / "desktop" / "sessions"
            config_dir = self.home / ".config" / "nxa"
        config_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        config_dir.chmod(0o700)
        write_json(
            config_dir / "projects.json",
            {
                "revision": 1,
                "projects": [
                    {"id": "project-7", "name": "workspace", "path": str(self.workspace)}
                ],
            },
        )
        self.root.mkdir(mode=0o700, parents=True)
        self.root.chmod(0o700)
        (self.root / "sessions").mkdir(mode=0o700)
        self.entries = []
        self.bindings = {}

    def env(self):
        env = {
            "HOME": str(self.home),
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
        }
        if os.environ.get("NXA_SESSION_BINARY"):
            env["NXA_SESSION_BINARY"] = os.environ["NXA_SESSION_BINARY"]
        return env

    def run(self, *args: str, stdin=None):
        return subprocess.run(
            [sys.executable, "-B", str(SCRIPT), *args],
            env=self.env(),
            input=stdin,
            text=True,
            capture_output=True,
            timeout=30,
        )

    def write_desktop(self, snapshot_value: dict, bindings: dict | None) -> None:
        self.app.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.app.chmod(0o700)
        write_json(self.app / "session-store.json", snapshot_value)
        if bindings is not None:
            write_json(self.app / "session-projects.json", bindings)

    def add_tui(self, session: str, snapshot_value: dict, journal: list | None = None) -> None:
        body = self.root / "sessions" / f"{session.encode('utf-8').hex()}.json"
        write_json(body, snapshot_value)
        if journal is not None:
            raw = b"".join(
                json.dumps(item, separators=(",", ":")).encode("utf-8") + b"\n"
                for item in journal
            )
            write_private(body.with_suffix(".operations.jsonl"), raw)
        cp = snapshot_value["sessions"][0]
        self.entries.append(
            {"session": session, "logical_revision": cp["logical_revision"]}
        )
        self.bindings[session] = str(self.workspace)
        write_json(self.root / "session-index.json", {"revision": 1, "sessions": self.entries})
        write_json(
            self.root / "tui-session-projects.json",
            {"revision": 1, "sessions": self.bindings},
        )


@unittest.skipUnless(sys.platform == "darwin", "macOS migration script tests")
class MigrationScriptTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="nxa-migrate-script-")
        self.base = Path(self.temp.name)
        self.base.chmod(0o700)

    def tearDown(self):
        self.temp.cleanup()

    def test_index_titles_preserves_logs_and_backs_up_once(self):
        fixture = self.standard_fixture()
        self.assertEqual(fixture.run("--yes").returncode, 0)
        index = fixture.root / "session-index.json"
        header, *rows = json.loads(index.read_bytes())
        expected = {row["session"]: row.pop("title") for row in rows}
        self.assertEqual(expected["dup"], "desktop dup")
        old = ("[" + json.dumps(header) + "\n" + "".join(
            "," + json.dumps(row) + "\n" for row in rows
        ) + "]\n").encode()
        write_private(index, old)
        before = tree_contents(fixture.root)
        self.assertEqual(fixture.run("--index-titles", "--dry-run").returncode, 0)
        self.assertEqual(tree_contents(fixture.root), before)
        for _ in range(2):
            result = fixture.run("--index-titles", "--yes")
            self.assertEqual(result.returncode, 0, result.stderr)
        backups = list(fixture.root.parent.glob("sessions.index-backup-*.json"))
        self.assertEqual([path.read_bytes() for path in backups], [old])
        updated, *entries = json.loads(index.read_bytes())
        self.assertEqual(updated["epoch"], header["epoch"] + 1)
        self.assertEqual({row["session"]: row["title"] for row in entries}, expected)
        after = tree_contents(fixture.root)
        del before[index.name], after[index.name]
        self.assertEqual(before, after)

    def standard_fixture(self) -> Fixture:
        fixture = Fixture(self.base / "standard")
        desktop_dup = snapshot(
            [checkpoint("dup", 2), checkpoint("desktop_only")],
            [
                source("dup", 1, "rdup", "desktop dup"),
                source("desktop_only", 1, "rdesk", "desktop only"),
            ],
            intents=[intent("rdup", "c1"), intent("rdesk", "c2")],
            outcomes=[outcome("rdup", "c1"), outcome("rdesk", "c2")],
        )
        fixture.write_desktop(
            desktop_dup, {"dup": "project-7", "desktop_only": "project-7"}
        )
        fixture.add_tui(
            "dup",
            snapshot(
                [checkpoint("dup", 2)],
                [source("dup", 1, "rdup", "desktop dup")],
                intents=[intent("rdup", "c1")],
                outcomes=[outcome("rdup", "c1")],
            ),
        )
        uncertain = outcome("rtui", "c3", "interrupted", "unknown", "uncertain")
        fixture.add_tui(
            "tui_only",
            snapshot(
                [checkpoint("tui_only")],
                [source("tui_only", 1, "rtui", "tui only")],
                outcomes=[uncertain],
            ),
            journal=[
                {
                    "revision": 1,
                    "kind": "source_batch",
                    "record": [source("tui_only", 2, "rtui", "tui journal")],
                },
                {"revision": 1, "kind": "intent", "record": intent("rtui", "c3")},
                {"revision": 1, "kind": "outcome", "record": uncertain},
            ],
        )
        return fixture

    def check_cli(
        self,
        fixture: Fixture,
        expected_sessions=("desktop_only", "dup", "tui_only"),
        expected_previews=None,
    ):
        binary = os.environ.get("NXA_SESSION_BINARY")
        if not binary:
            return
        env = fixture.env()
        result = subprocess.run(
            [binary, "sessions", "list", "--store", str(fixture.root), "--json"],
            env=env,
            text=True,
            capture_output=True,
            timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        listing = json.loads(result.stdout)
        self.assertEqual(
            [item["session"] for item in listing["sessions"]],
            list(expected_sessions),
        )
        previews = expected_previews or {
            "desktop_only": ["desktop only"],
            "dup": ["desktop dup"],
            "tui_only": ["tui only", "tui journal"],
        }
        for session, expected in previews.items():
            result = subprocess.run(
                [binary, "sessions", "records", session, "--store", str(fixture.root), "--json"],
                env=env,
                text=True,
                capture_output=True,
                timeout=30,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            records = json.loads(result.stdout)["records"]
            self.assertEqual([item["preview"] for item in records], expected)
        if expected_previews is None or "tui_only" in expected_previews:
            preview = subprocess.run(
                [binary, "sessions", "delete-records", "tui_only", "--store", str(fixture.root), "--seq", "1", "--dry-run"],
                env=env, text=True, capture_output=True, timeout=30,
            )
            self.assertEqual(preview.returncode, 0, preview.stderr)
            self.assertIn("temporary_bytes", preview.stdout)

    def test_dry_run_apply_backup_and_cli_validation(self):
        fixture = self.standard_fixture()
        original_root = tree_contents(fixture.root)
        original_desktop = tree_contents(fixture.app)
        dry = fixture.run("--dry-run")
        self.assertEqual(dry.returncode, 0, dry.stderr)
        self.assertIn("sessions=3 duplicates=1 TUI-only=1", dry.stdout)
        self.assertIn("tui_only -> project-7", dry.stdout)
        self.assertEqual(tree_contents(fixture.root), original_root)
        self.assertEqual(tree_contents(fixture.app), original_desktop)
        self.assertFalse(sibling(fixture.root, ".migration.lock").exists())
        explicit = fixture.run("--from", "legacy-v5", "--dry-run")
        self.assertEqual(explicit.returncode, 0, explicit.stderr)
        self.assertEqual(tree_contents(fixture.root), original_root)
        applied = fixture.run("--from", "legacy-v5", "--yes")
        self.assertEqual(applied.returncode, 0, applied.stderr)
        self.assertIn("verified ", applied.stdout)
        marker = sibling(fixture.root, ".migration.json")
        self.assertFalse(marker.exists())
        self.assertTrue(sibling(fixture.root, ".migration.lock").is_file())
        backups = list(fixture.root.parent.glob("sessions.backup-*"))
        self.assertEqual(len(backups), 1)
        backup = backups[0]
        assert_history_preserved(self, original_root, tree_contents(backup))
        assert_history_preserved(self, original_desktop, tree_contents(fixture.app))
        index = json.loads((fixture.root / "session-index.json").read_text())
        self.assertEqual(index[0], {"revision": 6, "epoch": 3})
        self.assertEqual(len(index), 4)
        projects = json.loads((fixture.root / "session-projects.json").read_text())
        self.assertEqual(projects, {"desktop_only": "project-7", "dup": "project-7", "tui_only": "project-7"})
        events = [
            json.loads(line)
            for line in (fixture.root / "sessions" / "7475695f6f6e6c79" / "events.jsonl")
            .read_text()
            .splitlines()
        ]
        self.assertEqual(events[0]["format"], "nxa-session")
        self.assertEqual(events[0]["revision"], 6)
        self.assertEqual(
            [event["kind"] for event in events[1:]],
            ["checkpoint", "source_batch", "source_batch", "intent", "outcome"],
        )
        self.assertEqual(events[-1]["record"]["effect"], "unknown")
        self.assertEqual(events[-1]["record"]["evidence"], "uncertain")
        self.check_cli(fixture)
        repeat = fixture.run("--yes")
        self.assertEqual(repeat.returncode, 0, repeat.stderr)
        self.assertIn("already migrated", repeat.stdout)

    def test_confirmation_is_required_without_a_terminal(self):
        fixture = self.standard_fixture()
        before = tree_contents(fixture.root)
        result = fixture.run(stdin="")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(tree_contents(fixture.root), before)
        self.assertFalse(sibling(fixture.root, ".migration.lock").exists())

    def test_custom_store_uses_sibling_catalog(self):
        fixture = Fixture(self.base / "custom", custom=True)
        fixture.write_desktop(
            snapshot([checkpoint("only")], [source("only", 1, "r1", "custom")]),
            {"only": "project-7"},
        )
        fixture.add_tui(
            "tui",
            snapshot([checkpoint("tui")], [source("tui", 1, "r2", "custom tui")]),
        )
        result = fixture.run("--store", str(fixture.root), "--yes")
        self.assertEqual(result.returncode, 0, result.stderr)
        listing = json.loads((fixture.root / "session-index.json").read_text())
        self.assertEqual(listing[0]["epoch"], 2)
        self.check_cli(
            fixture,
            expected_sessions=("only", "tui"),
            expected_previews={"only": ["custom"], "tui": ["custom tui"]},
        )

    def test_catalog_high_water_is_validated_without_registering_a_project(self):
        fixture = self.standard_fixture()
        path = fixture.home / ".config" / "nxa" / "projects.json"
        document = json.loads(path.read_text())
        for value, valid in [(11, True), (7, False)]:
            document["next"] = value
            path.write_text(json.dumps(document))
            before = path.read_bytes()
            result = fixture.run("--dry-run")
            self.assertEqual(result.returncode == 0, valid, result.stderr)
            self.assertEqual(path.read_bytes(), before)

    def test_default_project_mapping_accepts_jsonc_comments(self):
        fixture = Fixture(self.base / "default-project")
        (fixture.home / ".config" / "nxa" / "projects.json").unlink()
        tui_config = fixture.home / ".config" / "nxa" / "tui.json"
        write_private(
            tui_config,
            (
                "{\n"
                " // explicit default mapping\n"
                ' "revision": 1,\n'
                ' "session": {"source":"shared","shared_default_project":"'
                + str(fixture.workspace)
                + '"}\n'
                "}\n"
            ).encode(),
        )
        fixture.write_desktop(
            snapshot([checkpoint("desktop")], [source("desktop", 1, "r1", "default")]),
            {"desktop": "default"},
        )
        fixture.add_tui(
            "tui",
            snapshot([checkpoint("tui")], [source("tui", 1, "r2", "default tui")]),
        )
        result = fixture.run("--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("desktop -> default", result.stdout)
        self.assertIn("tui -> default", result.stdout)
        result = fixture.run("--yes")
        self.assertEqual(result.returncode, 0, result.stderr)
        index = json.loads((fixture.root / "session-index.json").read_text())
        self.assertEqual(index[0]["epoch"], 2)

    def test_resume_from_pending_marker_before_rename(self):
        fixture = self.standard_fixture()
        backup = sibling(fixture.root, ".backup-101")
        stage = sibling(fixture.root, ".staging-101")
        template = self.standard_fixture_at(self.base / "template")
        self.assertEqual(template.run("--yes").returncode, 0)
        self.stage_from_template(template.root, stage)
        new_inode = stage.stat().st_ino
        write_json(
            sibling(fixture.root, ".migration.json"),
            {
                "target": str(fixture.root),
                "nonce": 101,
                "old": fixture.root.stat().st_ino,
                "new": stage.stat().st_ino,
            },
        )
        result = fixture.run("--yes")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(fixture.root.stat().st_ino, new_inode)
        self.assertFalse(stage.exists())
        self.assertTrue(backup.is_dir())
        self.assertFalse(sibling(fixture.root, ".migration.json").exists())
        self.assertEqual(len(list((fixture.root / "sessions").iterdir())), 3)

    def test_resume_between_renames_and_after_publish(self):
        for phase in (1, 2):
            with self.subTest(phase=phase):
                base = self.base / f"phase-{phase}"
                fixture = self.standard_fixture_at(base / "fixture")
                template = self.standard_fixture_at(base / "template")
                self.assertEqual(template.run("--yes").returncode, 0)
                backup = sibling(fixture.root, ".backup-202")
                stage = sibling(fixture.root, ".staging-202")
                os.rename(fixture.root, backup)
                self.stage_from_template(template.root, stage)
                old_inode = backup.stat().st_ino
                if phase == 1:
                    current = None
                    write_json(
                        sibling(fixture.root, ".migration.json"),
                        {
                            "target": str(fixture.root),
                            "nonce": 202,
                            "old": old_inode,
                            "new": stage.stat().st_ino,
                        },
                    )
                else:
                    os.rename(stage, fixture.root)
                    current = fixture.root.stat().st_ino
                    write_json(
                        sibling(fixture.root, ".migration.json"),
                        {
                            "target": str(fixture.root),
                            "nonce": 202,
                            "old": old_inode,
                            "new": current,
                        },
                    )
                before = tree_contents(fixture.root) if current is not None else None
                result = fixture.run("--yes")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertFalse(sibling(fixture.root, ".migration.json").exists())
                self.assertTrue(backup.is_dir())
                self.assertEqual(
                    len(list((fixture.root / "sessions").iterdir())), 3
                )
                if before is not None:
                    self.assertEqual(tree_contents(fixture.root), before)

    def standard_fixture_at(self, base: Path) -> Fixture:
        # Build the same logical fixture at a separate path.
        old = self.base
        self.base = base
        base.mkdir(mode=0o700, parents=True)
        base.chmod(0o700)
        try:
            return self.standard_fixture()
        finally:
            self.base = old

    def stage_from_template(self, template_root: Path, stage: Path):
        shutil.copytree(template_root, stage, copy_function=shutil.copy2)
        for current, dirs, files in os.walk(stage):
            Path(current).chmod(0o700)
            for name in files:
                (Path(current) / name).chmod(0o600)

    def test_all_context_item_kinds_round_trip_through_cli(self):
        fixture = Fixture(self.base / "all-kinds")
        png = "iVBORw0KGgo="
        jpeg = "/9j/AAAAAAAA"
        items = [
            {"kind": "user_text", "text": "plain"},
            {"kind": "user_image", "text": "pic", "mime": "image/png", "base64": png},
            {
                "kind": "user_images",
                "text": "",
                "images": [
                    {"mime": "image/png", "base64": png},
                    {"mime": "image/jpeg", "base64": jpeg},
                ],
            },
            {
                "kind": "child_completion",
                "parent_run": "r0",
                "job_id": "job1",
                "status": "completed",
                "text": "child",
                "truncated": False,
                "follow_up": True,
                "usage_input": 1,
                "usage_output": 2,
            },
            {
                "kind": "assistant_text",
                "item_key": "k1",
                "text": "answer",
                "reasoning": "",
            },
            {
                "kind": "assistant_call",
                "item_key": "k2",
                "provider_ref": "p2",
                "run": "r1",
                "turn": "t1",
                "call": "c1",
                "tool": "host_read",
                "tool_revision": 0,
                "args": "{}",
                "reasoning": None,
            },
            {
                "kind": "assistant_denied_call",
                "call": "c2",
                "item_key": "k3",
                "provider_ref": "p3",
                "tool_name": "host_write",
                "arguments_json": "{}",
                "reasoning": "why",
            },
            {"kind": "assistant_reasoning", "reasoning": "think"},
            {
                "kind": "tool_result",
                "call": "c1",
                "item_key": "k4",
                "provider_ref": "p4",
                "tool": "host_read",
                "tool_revision": 0,
                "status": "succeeded",
                "effect": "known_applied",
                "evidence": "host_observed",
                "content": "out",
                "truncated": False,
            },
        ]
        records = [
            {
                "session": "allkinds",
                "sequence": index,
                "run": "r1",
                "item": item,
            }
            for index, item in enumerate(items, 1)
        ]
        fixture.add_tui(
            "allkinds",
            snapshot([checkpoint("allkinds")], records),
        )
        result = fixture.run("--yes")
        self.assertEqual(result.returncode, 0, result.stderr)
        binary = os.environ.get("NXA_SESSION_BINARY")
        if binary:
            env = fixture.env()
            records_result = subprocess.run(
                [
                    binary,
                    "sessions",
                    "records",
                    "allkinds",
                    "--store",
                    str(fixture.root),
                    "--json",
                ],
                env=env,
                text=True,
                capture_output=True,
                timeout=30,
            )
            self.assertEqual(records_result.returncode, 0, records_result.stderr)
            self.assertEqual(len(json.loads(records_result.stdout)["records"]), len(items))

    def test_invalid_inputs_fail_without_publishing(self):
        cases = (
            "missing_binding",
            "unindexed_file",
            "incomplete_journal",
            "stale_revision",
            "hidden_uncertainty",
            "pending_body",
        )
        for name in cases:
            with self.subTest(name=name):
                fixture = Fixture(self.base / name)
                if name == "hidden_uncertainty":
                    fixture.write_desktop(
                        snapshot(
                            [checkpoint("dup")],
                            [source("dup", 1, "r1", "same")],
                        ),
                        {"dup": "project-7"},
                    )
                    fixture.add_tui(
                        "dup",
                        snapshot(
                            [checkpoint("dup")],
                            [source("dup", 1, "r1", "same")],
                            intents=[intent("r1", "c1")],
                            outcomes=[outcome("r1", "c1", "interrupted", "unknown", "uncertain")],
                        ),
                    )
                else:
                    fixture.write_desktop(
                        snapshot(
                            [checkpoint("dup")],
                            [source("dup", 1, "r1", "same")],
                        ),
                        {"dup": "project-7"},
                    )
                    value = snapshot([checkpoint("dup")], [source("dup", 1, "r1", "same")])
                    if name == "stale_revision":
                        value["revision"] = 4
                    fixture.add_tui("dup", value)
                    if name == "missing_binding":
                        write_json(
                            fixture.root / "tui-session-projects.json",
                            {"revision": 1, "sessions": {}},
                        )
                    elif name == "unindexed_file":
                        write_private(fixture.root / "sessions" / "extra.json", b"{}")
                    elif name == "incomplete_journal":
                        write_private(
                            fixture.root / "sessions" / "647570.operations.jsonl",
                            b'{"revision":1',
                        )
                    elif name == "pending_body":
                        write_private(fixture.root / "sessions" / "pending-body.json", b"{}")
                before_root = tree_contents(fixture.root)
                before_desktop = tree_contents(fixture.app)
                result = fixture.run("--yes")
                self.assertNotEqual(result.returncode, 0, (name, result.stdout, result.stderr))
                assert_history_preserved(self, before_root, tree_contents(fixture.root))
                assert_history_preserved(self, before_desktop, tree_contents(fixture.app))

    def test_ambiguous_marker_does_not_modify_history(self):
        fixture = self.standard_fixture()
        marker = sibling(fixture.root, ".migration.json")
        write_json(
            marker,
            {
                "target": str(fixture.root),
                "nonce": 303,
                "old": fixture.root.stat().st_ino,
                "new": fixture.root.stat().st_ino,
            },
        )
        before = tree_contents(fixture.root)
        result = fixture.run("--yes")
        self.assertEqual(result.returncode, 1)
        assert_history_preserved(self, before, tree_contents(fixture.root))
        self.assertTrue(marker.exists())

    def test_cli_usage_errors(self):
        for argv in (
            ["--bogus"],
            ["--yes", "--dry-run"],
            ["--store"],
            ["--from", "legacy-v4", "--dry-run"],
            ["--from", "legacy-v5", "--from", "legacy-v5", "--dry-run"],
        ):
            with self.subTest(argv=argv):
                result = subprocess.run(
                    [sys.executable, "-B", str(SCRIPT), *argv],
                    text=True,
                    capture_output=True,
                    timeout=30,
                )
                self.assertEqual(result.returncode, 2)


if __name__ == "__main__":
    unittest.main()
