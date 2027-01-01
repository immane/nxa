"""Standard-library tests for the standalone reference host roles."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

import host  # noqa: E402


CONNECTION = "peer-0123456789abcdef0123456789abcdef"
CHALLENGE = "0123456789abcdef0123456789abcdef"


def send(child, frame):
    child.stdin.write(json.dumps(frame) + "\n")
    child.stdin.flush()


def receive(child):
    line = child.stdout.readline()
    if not line:
        raise AssertionError("reference host closed without a frame")
    return json.loads(line)


class PeerCase(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name).resolve(strict=True)
        self.children = []

    def tearDown(self):
        for child in self.children:
            if child.poll() is None:
                child.kill()
            child.wait()
            for stream in (child.stdin, child.stdout, child.stderr):
                try:
                    stream.close()
                except OSError:
                    pass
        self.temporary.cleanup()

    def start(self, fixture_name, binding_index, env=None):
        fixture = host.load_fixture(fixture_name)
        binding = fixture["bindings"][binding_index]
        launch, trace = host.install_binding(self.root, fixture, binding, binding_index + 1)
        child = subprocess.Popen(
            [launch["executable"]],
            cwd="/",
            env={} if env is None else env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self.children.append(child)
        hello = receive(child)
        self.assertEqual(hello, {
            "v": 2,
            "kind": "hello",
            "revisions": [2],
            "required": binding["capabilities"],
            "optional": binding.get("optional", []),
        })
        ready = {
            "v": 2,
            "kind": "ready",
            "revision": 2,
            "connection": CONNECTION,
            "epoch": binding["epoch"],
            "supported": list(binding["capabilities"]),
            "granted": list(binding["capabilities"]),
            "execution": {"backend": "local", "permission_mode": "strict"},
        }
        send(child, ready)
        return child, launch, binding, Path(trace)

    def callback(self, child, frame_id, op, body):
        send(child, {
            "v": 2,
            "kind": "callback",
            "id": frame_id,
            "op": op,
            "challenge": CHALLENGE,
            "body": body,
        })
        frame = receive(child)
        self.assertEqual(frame["kind"], "result")
        self.assertEqual(frame["id"], frame_id)
        self.assertEqual(frame["challenge"], CHALLENGE)
        return frame["body"]


class ReferenceHostTests(PeerCase):
    def test_approval_decision_and_forbidden_body_failure(self):
        child, _, _, trace = self.start("tracked-allow", 1)
        request = {
            "id": "decision-appr-1",
            "tool": "host_write",
            "action": "mutate",
            "resources": ["scope-0123456789abcdef0123456789abcdef"],
            "effects": ["write", "unknown"],
            "preview": "tool host_write scope [path]",
            "timeout_ms": 4999,
        }
        body = self.callback(child, 1, "approval.decision.v1", request)
        self.assertEqual(body, {
            "id": "decision-appr-1",
            "decision": "allow",
            "reason": "approved by reference host",
        })
        leaked = dict(request, id="decision-appr-2", preview="tool host_write scope payload")
        send(child, {
            "v": 2,
            "kind": "callback",
            "id": 2,
            "op": "approval.decision.v1",
            "challenge": "fedcba9876543210fedcba9876543210",
            "body": leaked,
        })
        self.assertEqual(child.stdout.read(), "")
        self.assertEqual(child.wait(timeout=5), 1)
        events = json.loads(trace.read_text(encoding="utf-8").splitlines()[-1])
        self.assertEqual(events["event"], "error")

    def test_limits_fixture_offers_every_required_and_optional_capability(self):
        fixture = host.load_fixture("limits")
        binding = fixture["bindings"][0]
        self.assertEqual(len(binding["capabilities"]), 15)
        self.assertEqual(len(binding["optional"]), 32)
        child, _, _, trace = self.start("limits", 0)
        child.stdin.close()
        self.assertEqual(child.wait(timeout=5), 0)
        events = [json.loads(line) for line in trace.read_text(encoding="utf-8").splitlines()]
        ready = next(event for event in events if event.get("event") == "ready")
        self.assertEqual(set(ready["granted"]), set(binding["capabilities"]))
        self.assertEqual(set(ready["supported"]), set(binding["capabilities"]))
        self.assertTrue(any(event.get("event") == "complete" for event in events))

    def test_limits_rejects_more_than_32_optional_capabilities(self):
        fixture = host.load_fixture("limits")
        binding = dict(fixture["bindings"][0])
        binding["optional"] = list(binding["optional"]) + ["future-cap-33.v1"]
        launch, trace = host.install_binding(self.root, fixture, binding, 1)
        child = subprocess.run(
            [launch["executable"]],
            cwd="/",
            env={},
            capture_output=True,
            text=True,
            timeout=10,
        )
        self.assertEqual(child.returncode, 1)
        self.assertEqual(child.stdout, "")
        events = [json.loads(line) for line in Path(trace).read_text(encoding="utf-8").splitlines()]
        self.assertEqual(events[-1]["event"], "error")

    def test_approval_timeout_withholds_reply_and_ignores_cancel(self):
        child, _, _, trace = self.start("approval-timeout", 1)
        request = {
            "id": "decision-appr-1",
            "tool": "host_write",
            "action": "mutate",
            "resources": ["scope-0123456789abcdef0123456789abcdef"],
            "effects": ["write", "unknown"],
            "preview": "tool host_write scope [path]",
            "timeout_ms": 4999,
        }
        send(child, {
            "v": 2,
            "kind": "callback",
            "id": 1,
            "op": "approval.decision.v1",
            "challenge": CHALLENGE,
            "body": request,
        })
        send(child, {"v": 2, "kind": "cancel", "id": 1})
        child.stdin.close()
        self.assertEqual(child.stdout.read(), "")
        self.assertEqual(child.wait(timeout=5), 0)
        events = [json.loads(line) for line in trace.read_text(encoding="utf-8").splitlines()]
        callback = next(event for event in events if event.get("event") == "callback")
        self.assertEqual(callback.get("action"), "timeout")
        self.assertEqual(callback.get("mode"), "timeout")
        self.assertEqual(
            [event.get("id") for event in events if event.get("event") == "cancel"],
            [callback.get("id")],
        )

    def test_approval_malformed_reply_is_explicit(self):
        child, _, _, trace = self.start("approval-malformed", 1)
        request = {
            "id": "decision-appr-2",
            "tool": "host_write",
            "action": "mutate",
            "resources": ["scope-0123456789abcdef0123456789abcdef"],
            "effects": ["write", "unknown"],
            "preview": "tool host_write scope [path]",
            "timeout_ms": 4999,
        }
        body = self.callback(child, 1, "approval.decision.v1", request)
        self.assertEqual(body, {"id": "decision-appr-2", "decision": "allow", "extra": True})
        child.stdin.close()
        self.assertEqual(child.wait(timeout=5), 0)
        events = [json.loads(line) for line in trace.read_text(encoding="utf-8").splitlines()]
        callback = next(event for event in events if event.get("event") == "callback")
        self.assertEqual(callback.get("action"), "malformed")
        self.assertEqual(callback.get("mode"), "malformed")
        self.assertFalse(any(event.get("event") == "cancel" for event in events))

    def test_approval_disconnect_closes_without_a_result(self):
        child, _, _, trace = self.start("approval-disconnect", 1)
        send(child, {
            "v": 2,
            "kind": "callback",
            "id": 1,
            "op": "approval.decision.v1",
            "challenge": CHALLENGE,
            "body": {
                "id": "decision-appr-3",
                "tool": "host_write",
                "action": "mutate",
                "resources": ["scope-0123456789abcdef0123456789abcdef"],
                "effects": ["write", "unknown"],
                "preview": "tool host_write scope [path]",
                "timeout_ms": 4999,
            },
        })
        self.assertEqual(child.stdout.read(), "")
        self.assertEqual(child.wait(timeout=5), 0)
        events = [json.loads(line) for line in trace.read_text(encoding="utf-8").splitlines()]
        callback = next(event for event in events if event.get("event") == "callback")
        self.assertEqual(callback.get("action"), "disconnect")
        self.assertEqual(callback.get("mode"), "disconnect")
        self.assertEqual(
            [event.get("id") for event in events if event.get("event") == "disconnect"],
            [callback.get("id")],
        )
        self.assertFalse(any(event.get("event") == "cancel" for event in events))

    def test_completed_sse_rejects_prompts_bad_frames_and_incomplete_runs(self):
        def frame(seq, kind, terminal=False, detail=None):
            event = {
                "seq": seq,
                "run": "r",
                "kind": kind,
                "terminal": terminal,
                "detail": {} if detail is None else detail,
            }
            return ("id: %d\ndata: %s\n\n" % (seq, json.dumps(event))).encode("utf-8")

        valid = frame(0, "run-started") + frame(1, "run-finished", True, {
            "outcome": "completed",
            "persistence": "Ephemeral",
            "error": None,
        })
        self.assertEqual(len(host.completed_sse(valid, "valid", "r")), 2)
        with self.assertRaises(host.HostError):
            host.completed_sse(valid, "wrong-run", "other")
        prompted = frame(0, "run-started") + frame(1, "approval-required") + frame(
            2, "run-finished", True, {"outcome": "completed", "persistence": "Ephemeral", "error": None}
        )
        with self.assertRaises(host.HostError):
            host.completed_sse(prompted, "prompted")
        failed = frame(0, "run-finished", True, {
            "outcome": "failed",
            "persistence": "Ephemeral",
            "error": {"message": "failed"},
        })
        with self.assertRaises(host.HostError):
            host.completed_sse(failed, "failed")
        with self.assertRaises(host.HostError):
            host.completed_sse(frame(0, "run-started"), "incomplete")
        with self.assertRaises(host.HostError):
            host.completed_sse(b"id: 0\ndata: {}\n\n", "malformed")
        with self.assertRaises(host.HostError):
            host.completed_sse(frame(1, "run-finished", True, {
                "outcome": "completed",
                "persistence": "Ephemeral",
                "error": None,
            }), "gap")
        with self.assertRaises(host.HostError):
            host.completed_sse(frame(0, "run-started") + frame(0, "run-finished", True, {
                "outcome": "completed",
                "persistence": "Ephemeral",
                "error": None,
            }), "duplicate")

    def test_trace_log_rejects_errors_and_malformed_records(self):
        good = self.root / "good.jsonl"
        good.write_text('{"event":"startup"}\n', encoding="utf-8")
        self.assertEqual(len(host.TraceLog(good).events()), 1)
        malformed = self.root / "malformed.jsonl"
        malformed.write_text('{"event":\n', encoding="utf-8")
        with self.assertRaises(host.HostError):
            host.TraceLog(malformed).events()
        errored = self.root / "errored.jsonl"
        errored.write_text('{"event":"error","message":"failed"}\n', encoding="utf-8")
        with self.assertRaises(host.HostError):
            host.TraceLog(errored).events()

    def test_forbidden_environment_fails_before_handshake(self):
        fixture = host.load_fixture("runtime")
        binding = fixture["bindings"][1]
        launch, trace = host.install_binding(self.root, fixture, binding, 2)
        env = dict(os.environ, TEST_OPERATOR="must-not-leak")
        child = subprocess.run(
            [launch["executable"]],
            cwd="/",
            env=env,
            capture_output=True,
            text=True,
            timeout=10,
        )
        self.assertEqual(child.returncode, 1)
        self.assertEqual(child.stdout, "")
        events = [json.loads(line) for line in Path(trace).read_text(encoding="utf-8").splitlines()]
        self.assertEqual(events[-1]["event"], "error")

    def test_provider_turns_are_deterministic(self):
        child, _, _, _ = self.start("tracked-allow", 0)
        open_body = {
            "action": "open",
            "request": {"profile": "review", "enabled_tools": [{"name": "host_write", "revision": 0}]},
        }
        stream = self.callback(child, 1, "provider.stream.v1", open_body)
        self.assertEqual(stream, {"stream": "stream-1"})
        chunk = self.callback(child, 2, "provider.stream.v1", {"action": "pull", "stream": "stream-1"})
        self.assertEqual(chunk["stream"], "stream-1")
        self.assertTrue(chunk["done"])
        self.assertEqual(chunk["events"][0]["type"], "tool_call_ready")
        self.assertEqual(chunk["events"][-1]["type"], "turn_finished")
        closed = self.callback(child, 3, "provider.stream.v1", {"action": "close", "stream": "stream-1"})
        self.assertEqual(closed, {"stream": "stream-1", "closed": True})
        stream = self.callback(child, 4, "provider.stream.v1", open_body)
        self.assertEqual(stream, {"stream": "stream-2"})
        chunk = self.callback(child, 5, "provider.stream.v1", {"action": "pull", "stream": "stream-2"})
        self.assertEqual(chunk["events"][0], {"type": "text_delta", "item_key": "answer", "text": "done"})
        self.assertEqual(chunk["events"][-1]["reason"], "stop")
        self.assertEqual(
            self.callback(child, 6, "provider.stream.v1", {"action": "close", "stream": "stream-2"}),
            {"stream": "stream-2", "closed": True},
        )

    def test_tool_invoke_pending_pull_and_close(self):
        child, _, _, _ = self.start("tools", 2)
        open_body = {
            "action": "open",
            "backend": "reference",
            "tool": "peer_read",
            "revision": 0,
            "call": {"run": "r", "turn": "t", "call": "c", "tool": {"name": "peer_read", "revision": 0}, "arguments_json": "{\"value\":\"x\"}"},
            "scope": "project-read",
            "output_budget_bytes": 4096,
            "timeout_ms": 4999,
        }
        handle = self.callback(child, 1, "tool.invoke.v1", open_body)
        self.assertEqual(handle, {"handle": "handle-1"})
        self.assertEqual(
            self.callback(child, 2, "tool.invoke.v1", {"action": "pull", "handle": "handle-1"}),
            {"handle": "handle-1", "pending": True},
        )
        outcome = self.callback(child, 3, "tool.invoke.v1", {"action": "pull", "handle": "handle-1"})
        self.assertEqual(outcome, {
            "handle": "handle-1",
            "outcome": {
                "tool": "peer_read",
                "revision": 0,
                "status": "succeeded",
                "effect": "known_applied",
                "content": "reference read result",
                "truncated": False,
            },
        })
        self.assertEqual(
            self.callback(child, 4, "tool.invoke.v1", {"action": "close", "handle": "handle-1"}),
            {"handle": "handle-1", "closed": True},
        )

    def test_checkpoint_plan_apply_conflict_and_restore(self):
        child, _, _, _ = self.start("tracked-allow", 2)
        plan = self.callback(child, 1, "checkpoint.capture.v1", {
            "action": "plan",
            "session": "s",
            "run": "r",
            "call": "c",
            "file": "note",
            "content": "payload",
        })
        self.assertEqual(plan, {"before": None, "after": "rev1"})
        binding = {
            "session": "s",
            "run": "r",
            "call": "c",
            "file": "note",
            "before": None,
            "after": "rev1",
        }
        capture = self.callback(child, 2, "checkpoint.capture.v1", {
            "action": "capture",
            "binding": binding,
        })
        self.assertEqual(capture, {"checkpoint": "cp-1", "binding": binding})
        target = {"checkpoint": "cp-1", "binding": binding}
        applied = self.callback(child, 3, "backend.execute.v1", {
            "action": "apply",
            "target": target,
            "arguments_json": "{\"path\":\"note\",\"content\":\"payload\"}",
        })
        self.assertEqual(applied, {"applied": target})
        self.assertEqual(
            self.callback(child, 4, "checkpoint.restore.v1", target),
            {"conflict": True},
        )
        self.assertEqual(
            self.callback(child, 5, "checkpoint.restore.v1", target),
            {"restored": target},
        )
        self.assertEqual(
            self.callback(child, 6, "checkpoint.restore.v1", target),
            {"conflict": True},
        )

    def test_bad_capture_acknowledgement_is_explicit(self):
        child, _, _, _ = self.start("tracked-bad-ack", 2)
        plan = self.callback(child, 1, "checkpoint.capture.v1", {
            "action": "plan",
            "session": "s",
            "run": "r",
            "call": "c",
            "file": "note",
            "content": "payload",
        })
        binding = {
            "session": "s",
            "run": "r",
            "call": "c",
            "file": "note",
            "before": plan["before"],
            "after": plan["after"],
        }
        capture = self.callback(child, 2, "checkpoint.capture.v1", {
            "action": "capture",
            "binding": binding,
        })
        self.assertEqual(capture["binding"], dict(binding, file="foreign"))


if __name__ == "__main__":
    unittest.main()
