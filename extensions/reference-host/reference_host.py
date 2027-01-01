#!/usr/bin/env python3
"""Independent deterministic peer for the dedicated Unix runtime profile.

Only the Python standard library is used. The trusted launcher configures one
role per installation directory in a sibling ``reference-host.json`` file.
Core starts this process with no arguments, a cleared environment and ``/`` as
its working directory. This is a reference fixture peer, not a production host
or a sandbox for untrusted code.
"""

import json
import os
from pathlib import Path
import sys
import time

V = 2
LIMIT = 1_048_576
MAX_ID = 9_007_199_254_740_991
MAX_CAPABILITIES = 32
CONFIG_NAME = "reference-host.json"

CONTROL_CAPABILITIES = {
    "session.create.v1",
    "session.restore.v1",
    "session.list.v1",
    "session.inspect.v1",
    "session.history.v1",
    "history.rewind.v1",
    "session.close.v1",
    "receipt.read.v1",
    "run.submit.v1",
    "run.snapshot.v1",
    "run.observe.v1",
    "run.cancel.v1",
    "run.steer.v1",
    "queue.add.v1",
    "run.lifecycle.v1",
}
COMPOSE_CAPABILITIES = {
    "context.contribute.v1",
    "context.read.v1",
    "review.result.v1",
    "profile.constraints.v1",
    "skill.contribute.v1",
}
APPROVAL = "approval.decision.v1"
APPROVAL_MODES = {"reply", "timeout", "malformed", "disconnect"}
PROVIDER = "provider.stream.v1"
TOOL = "tool.invoke.v1"
BACKEND = "backend.execute.v1"
CAPTURE = "checkpoint.capture.v1"
RESTORE = "checkpoint.restore.v1"
TOOL_CAPABILITIES = {TOOL, BACKEND, CAPTURE, RESTORE}
ROLE_CAPABILITIES = {
    "controller": CONTROL_CAPABILITIES,
    "composition": COMPOSE_CAPABILITIES,
    "approval": {APPROVAL},
    "provider": {PROVIDER},
    "tools": TOOL_CAPABILITIES,
}
CONTEXT_ITEMS = 16
CONTEXT_BYTES = CONTEXT_ITEMS * 16 * 1024
CONTEXT_TOKENS = 6_000
MAX_TTL_MS = 600_000
DEFAULT_SKILL_TTL_MS = 300_000
DEFAULT_USAGE = {
    "input_tokens": 2,
    "output_tokens": 3,
    "cache_read_input_tokens": None,
    "cache_write_input_tokens": None,
    "finality": "final",
}


class PeerError(Exception):
    """Static, non-secret failure from the reference peer."""


NO_REPLY = object()
DISCONNECT = object()


def fail(message):
    raise PeerError(message)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            fail("duplicate JSON key")
        result[key] = value
    return result


def parse_json(text):
    try:
        return json.loads(text, object_pairs_hook=unique_object)
    except PeerError:
        raise
    except (TypeError, ValueError):
        fail("invalid JSON")


def load_config():
    path = Path(__file__).resolve().parent / CONFIG_NAME
    try:
        data = path.read_text(encoding="utf-8")
    except (OSError, UnicodeError):
        fail("reference host configuration unavailable")
    return parse_json(data)


def object_keys(value, required, allowed, label):
    if not isinstance(value, dict):
        fail(label + " must be an object")
    keys = set(value)
    missing = set(required) - keys
    extra = keys - set(allowed)
    if missing or extra:
        fail(label + " has an invalid shape")


def text_value(value, label, maximum=4096, allow_newlines=False):
    if not isinstance(value, str) or not value or len(value.encode("utf-8")) > maximum:
        fail(label + " is invalid")
    for ch in value:
        if ch == "\n" or ch == "\t":
            if allow_newlines:
                continue
            fail(label + " contains a control character")
        if ord(ch) < 32 or ord(ch) == 127:
            fail(label + " contains a control character")
    return value


def bool_value(value, label):
    if not isinstance(value, bool):
        fail(label + " must be a boolean")
    return value


def int_value(value, low, high, label):
    if not isinstance(value, int) or isinstance(value, bool) or not (low <= value <= high):
        fail(label + " is out of range")
    return value


def label_value(value, label, maximum=64):
    if not isinstance(value, str) or not (1 <= len(value) <= maximum):
        fail(label + " is invalid")
    if not all(ch.isalnum() and ch.isascii() or ch in "_-" for ch in value):
        fail(label + " is invalid")
    return value


def capability_value(value, label):
    if not isinstance(value, str) or not (1 <= len(value) <= 128):
        fail(label + " is invalid")
    parts = value.split(".")
    if len(parts) < 2 or not parts[-1].startswith("v"):
        fail(label + " is invalid")
    revision = parts[-1][1:]
    if not revision or (len(revision) > 1 and revision[0] == "0") or not revision.isdigit():
        fail(label + " is invalid")
    if int(revision) < 1:
        fail(label + " is invalid")
    for part in parts[:-1]:
        if not part or not ("a" <= part[0] <= "z"):
            fail(label + " is invalid")
        if not all(("a" <= ch <= "z") or ch.isdigit() or ch == "-" for ch in part):
            fail(label + " is invalid")
    return value


def string_list(value, label, unique=True, maximum=32):
    if not isinstance(value, list) or len(value) > maximum:
        fail(label + " is invalid")
    result = []
    for item in value:
        result.append(text_value(item, label, 2048, True))
    if unique and len(set(result)) != len(result):
        fail(label + " has duplicates")
    return result


def capability_list(value, label, required=True):
    if not isinstance(value, list) or (required and not value) or len(value) > MAX_CAPABILITIES:
        fail(label + " is invalid")
    result = []
    for item in value:
        result.append(capability_value(item, label))
    if len(set(result)) != len(result):
        fail(label + " has duplicates")
    return result


def validate_execution(value, label="execution"):
    object_keys(value, ["backend", "permission_mode"], ["backend", "permission_mode", "backend_id"], label)
    backend = value["backend"]
    if backend not in ("none", "local", "container", "external"):
        fail(label + " backend is invalid")
    mode = value["permission_mode"]
    if backend == "local":
        if mode not in ("strict", "development", "unrestricted"):
            fail(label + " permission_mode is invalid")
    elif mode is not None:
        fail(label + " permission_mode must be null")
    if backend == "external":
        if "backend_id" not in value:
            fail(label + " requires backend_id")
        text_value(value["backend_id"], label + " backend_id", 128)
    elif "backend_id" in value:
        fail(label + " has an unexpected backend_id")
    return value


def validate_expected(value):
    if value is None:
        return {}
    object_keys(
        value,
        [],
        ["principal", "installation", "epoch", "project", "model", "execution"],
        "expected binding",
    )
    expected = dict(value)
    for name in ("principal", "installation", "project", "model"):
        if name in expected:
            text_value(expected[name], "expected " + name, 128)
    if "epoch" in expected:
        int_value(expected["epoch"], 1, MAX_ID, "expected epoch")
    if "execution" in expected:
        validate_execution(expected["execution"], "expected execution")
    return expected


def validate_context_items(value, label):
    if not isinstance(value, list) or len(value) > CONTEXT_ITEMS:
        fail(label + " is invalid")
    totals = 0
    for item in value:
        object_keys(
            item,
            ["kind", "key", "revision", "content", "priority", "expires_in_ms"],
            ["kind", "key", "revision", "content", "priority", "expires_in_ms"],
            label + " item",
        )
        if item["kind"] not in (
            "memory",
            "document",
            "reference",
            "tool_evidence",
            "summary_proposal",
        ):
            fail(label + " kind is invalid")
        text_value(item["key"], label + " key", 128)
        int_value(item["revision"], 1, MAX_ID, label + " revision")
        content = text_value(item["content"], label + " content", 16 * 1024, True)
        totals += len(content.encode("utf-8"))
        int_value(item["priority"], 0, 255, label + " priority")
        int_value(item["expires_in_ms"], 1, MAX_TTL_MS, label + " expires_in_ms")
    if totals > CONTEXT_BYTES:
        fail(label + " exceeds the configured aggregate byte bound")
    return value


def validate_context_sequence(value, label):
    if not isinstance(value, list) or not (1 <= len(value) <= 32):
        fail(label + " is invalid")
    for index, items in enumerate(value):
        validate_context_items(items, "%s[%d]" % (label, index))
    return value


def validate_controller_behavior(behavior, capabilities, expected):
    if behavior.get("scenario") == "negotiate":
        object_keys(behavior, ["scenario"], ["scenario"], "controller behavior")
        return behavior
    if behavior.get("scenario") == "supervisor":
        object_keys(
            behavior,
            ["scenario", "provider", "model", "runs"],
            [
                "scenario",
                "provider",
                "model",
                "runs",
                "profile",
                "forbidden_text",
                "cancel_delay_ms",
                "expect_empty_list",
            ],
            "controller behavior",
        )
        text_value(behavior["provider"], "behavior provider", 64)
        text_value(behavior["model"], "behavior model", 64)
        if "profile" in behavior:
            label_value(behavior["profile"], "behavior profile", 128)
        if "forbidden_text" in behavior:
            string_list(behavior["forbidden_text"], "forbidden_text", True, 64)
        if "cancel_delay_ms" in behavior:
            int_value(behavior["cancel_delay_ms"], 0, 5000, "cancel_delay_ms")
        runs = behavior["runs"]
        if not isinstance(runs, list) or not (2 <= len(runs) <= 4):
            fail("supervisor runs are invalid")
        for item in runs:
            text_value(item, "supervisor run input", 65_536, True)
        required = {
            "session.create.v1",
            "session.inspect.v1",
            "run.submit.v1",
            "run.observe.v1",
            "run.lifecycle.v1",
            "run.snapshot.v1",
            "run.cancel.v1",
            "receipt.read.v1",
        }
        if not required.issubset(capabilities):
            fail("supervisor requires create, observe, snapshot, cancel and receipt")
        if "model" in expected and expected["model"] != behavior["model"]:
            fail("controller model does not match its binding")
        return behavior
    object_keys(
        behavior,
        ["provider", "model", "input"],
        [
            "scenario",
            "provider",
            "model",
            "project",
            "input",
            "profile",
            "forbidden_text",
            "expect_empty_list",
            "probe_unnegotiated",
            "close_source",
            "expect_tool_finished",
            "expect_no_approval_prompt",
            "expect_terminal",
            "expect_create_refused",
        ],
        "controller behavior",
    )
    if behavior.get("scenario", "control") != "control":
        fail("controller scenario is invalid")
    text_value(behavior["provider"], "behavior provider", 64)
    text_value(behavior["model"], "behavior model", 64)
    if "project" in behavior and behavior["project"] != "default":
        fail("controller project must be default")
    text_value(behavior["input"], "behavior input", 65_536, True)
    if "profile" in behavior:
        label_value(behavior["profile"], "behavior profile", 128)
    if "forbidden_text" in behavior:
        string_list(behavior["forbidden_text"], "forbidden_text", True, 64)
    if "expect_empty_list" in behavior:
        bool_value(behavior["expect_empty_list"], "expect_empty_list")
    if "probe_unnegotiated" in behavior:
        bool_value(behavior["probe_unnegotiated"], "probe_unnegotiated")
    if "close_source" in behavior:
        bool_value(behavior["close_source"], "close_source")
    if "expect_tool_finished" in behavior:
        int_value(behavior["expect_tool_finished"], 0, 32, "expect_tool_finished")
    if "expect_no_approval_prompt" in behavior:
        bool_value(behavior["expect_no_approval_prompt"], "expect_no_approval_prompt")
    if "expect_create_refused" in behavior:
        bool_value(behavior["expect_create_refused"], "expect_create_refused")
    if "expect_terminal" in behavior:
        if behavior["expect_terminal"] not in (
            "completed",
            "failed",
            "refused",
            "cancelled",
            "limit-reached",
        ):
            fail("expect_terminal is invalid")
    if behavior.get("expect_create_refused") and "session.create.v1" not in capabilities:
        fail("expect_create_refused requires session.create.v1")
    if behavior.get("probe_unnegotiated") and "run.cancel.v1" in capabilities:
        fail("probe operation must not be granted")
    if "run.submit.v1" in capabilities:
        for name in ("run.observe.v1", "run.snapshot.v1", "receipt.read.v1"):
            if name not in capabilities:
                fail("controller scenario requires the complete run observation set")
    if "session.history.v1" in capabilities and "session.inspect.v1" not in capabilities:
        fail("history requires inspect")
    if "history.rewind.v1" in capabilities and not {
        "session.inspect.v1",
        "session.history.v1",
    }.issubset(capabilities):
        fail("rewind requires inspect and history")
    if "session.inspect.v1" in capabilities and "session.create.v1" not in capabilities:
        fail("controller scenario requires create with inspect")
    if behavior.get("probe_unnegotiated") and not {"session.create.v1", "run.submit.v1"}.issubset(
        capabilities
    ):
        fail("probe requires a created session and run")
    if "model" in expected and expected["model"] != behavior["model"]:
        fail("controller model does not match its binding")
    return behavior


def validate_composition_behavior(behavior, capabilities):
    object_keys(
        behavior,
        [],
        [
            "profile",
            "context_read",
            "context_read_sequence",
            "context_contribute",
            "context_contribute_sequence",
            "skill",
            "reviews",
        ],
        "composition behavior",
    )
    if "profile" in behavior:
        profile = behavior["profile"]
        object_keys(profile, ["read_only", "delegate", "tools"], ["read_only", "delegate", "tools", "model"], "profile")
        bool_value(profile["read_only"], "profile read_only")
        bool_value(profile["delegate"], "profile delegate")
        if not isinstance(profile["tools"], list) or len(profile["tools"]) > 128:
            fail("profile tools are invalid")
        if len(set(profile["tools"])) != len(profile["tools"]):
            fail("profile tools have duplicates")
        for tool in profile["tools"]:
            text_value(tool, "profile tool", 128)
        if "model" in profile and profile["model"] is not None:
            text_value(profile["model"], "profile model", 128)
    if "context_read" in behavior and "context_read_sequence" in behavior:
        fail("context_read cannot combine with a sequence")
    if "context_contribute" in behavior and "context_contribute_sequence" in behavior:
        fail("context_contribute cannot combine with a sequence")
    if "context_read" in behavior:
        if "context.read.v1" not in capabilities:
            fail("context_read requires context.read.v1")
        validate_context_items(behavior["context_read"], "context_read")
    if "context_read_sequence" in behavior:
        if "context.read.v1" not in capabilities:
            fail("context_read_sequence requires context.read.v1")
        validate_context_sequence(behavior["context_read_sequence"], "context_read_sequence")
    if "context_contribute" in behavior:
        if "context.contribute.v1" not in capabilities:
            fail("context_contribute requires context.contribute.v1")
        validate_context_items(behavior["context_contribute"], "context_contribute")
    if "context_contribute_sequence" in behavior:
        if "context.contribute.v1" not in capabilities:
            fail("context_contribute_sequence requires context.contribute.v1")
        validate_context_sequence(
            behavior["context_contribute_sequence"], "context_contribute_sequence"
        )
    if "skill" in behavior:
        if "skill.contribute.v1" not in capabilities:
            fail("skill requires skill.contribute.v1")
        skill = behavior["skill"]
        object_keys(skill, [], ["instructions", "skill", "expires_in_ms"], "skill contribution")
        if "instructions" not in skill and "skill" not in skill:
            fail("skill contribution needs instructions or a skill")
        if "instructions" in skill:
            text_value(skill["instructions"], "skill instructions", 4096, True)
        if "skill" in skill:
            item = skill["skill"]
            object_keys(item, ["id", "body"], ["id", "body"], "skill item")
            sid = text_value(item["id"], "skill id", 64)
            if not (sid.startswith("user:") or sid.startswith("project:")):
                fail("skill id is invalid")
            text_value(item["body"], "skill body", 8192, True)
        if "expires_in_ms" in skill:
            int_value(skill["expires_in_ms"], 1, MAX_TTL_MS, "skill expires_in_ms")
    if "reviews" in behavior:
        if "review.result.v1" not in capabilities:
            fail("reviews requires review.result.v1")
        reviews = behavior["reviews"]
        if not isinstance(reviews, list) or not reviews or len(reviews) > 32:
            fail("reviews is invalid")
        for review in reviews:
            if not isinstance(review, dict):
                fail("review is invalid")
            action = review.get("action")
            if action == "continue":
                object_keys(review, ["action"], ["action"], "review")
            elif action == "suggest":
                object_keys(review, ["action", "text"], ["action", "text"], "review")
                text_value(review["text"], "review text", 1024, True)
            elif action == "deny":
                object_keys(review, ["action", "reason"], ["action", "reason"], "review")
                text_value(review["reason"], "review reason", 512, True)
            else:
                fail("review action is invalid")
    return behavior


def validate_event(event, label):
    if not isinstance(event, dict) or not isinstance(event.get("type"), str):
        fail(label + " must be an event object")
    kind = event["type"]
    if kind == "text_delta":
        object_keys(event, ["type", "item_key", "text"], ["type", "item_key", "text"], label)
        text_value(event["item_key"], label + " item_key", 128)
        if not isinstance(event["text"], str):
            fail(label + " text is invalid")
    elif kind == "reasoning_delta":
        object_keys(event, ["type", "text"], ["type", "text"], label)
        if not isinstance(event["text"], str):
            fail(label + " text is invalid")
    elif kind == "tool_call_delta":
        object_keys(event, ["type", "item_key", "assembled_bytes"], ["type", "item_key", "assembled_bytes"], label)
        text_value(event["item_key"], label + " item_key", 128)
        int_value(event["assembled_bytes"], 0, 1_048_576, label + " assembled_bytes")
    elif kind == "tool_call_ready":
        object_keys(
            event,
            ["type", "item_key", "provider_ref", "tool_name", "arguments_json"],
            ["type", "item_key", "provider_ref", "tool_name", "arguments_json"],
            label,
        )
        for field in ("item_key", "provider_ref", "tool_name", "arguments_json"):
            text_value(event[field], label + " " + field, 65_536, True)
    elif kind == "usage":
        object_keys(event, ["type", "usage"], ["type", "usage"], label)
        if not isinstance(event["usage"], dict):
            fail(label + " usage is invalid")
    elif kind == "retrying":
        object_keys(
            event,
            ["type", "attempt", "max_attempts", "delay_seconds", "category"],
            ["type", "attempt", "max_attempts", "delay_seconds", "category"],
            label,
        )
        int_value(event["attempt"], 1, 64, label + " attempt")
        int_value(event["max_attempts"], 1, 64, label + " max_attempts")
        int_value(event["delay_seconds"], 0, 3600, label + " delay_seconds")
        text_value(event["category"], label + " category", 64)
    elif kind == "turn_finished":
        object_keys(
            event,
            ["type", "reason", "usage", "continuation"],
            ["type", "reason", "usage", "continuation"],
            label,
        )
        if event["reason"] not in ("stop", "tool_calls", "output_limit", "refusal", "incomplete"):
            fail(label + " reason is invalid")
        if not isinstance(event["usage"], dict) or event["usage"].get("finality") != "final":
            fail(label + " usage is invalid")
        if event["continuation"] is not None and not isinstance(event["continuation"], dict):
            fail(label + " continuation is invalid")
    elif kind == "failed":
        object_keys(event, ["type", "error"], ["type", "error"], label)
        error = event["error"]
        object_keys(error, ["category", "retry", "message"], ["category", "retry", "message"], label + " error")
        if error["category"] not in (
            "invalid-input",
            "unsupported-capability",
            "authentication",
            "permission-denied",
            "rate-limited",
            "protocol",
            "timeout",
            "cancelled",
            "resource-limit",
            "unavailable",
            "tool-failure",
            "storage-failure",
            "uncertain-outcome",
            "internal",
        ):
            fail(label + " error category is invalid")
        if error["retry"] not in ("do_not_retry", "retry_after_backoff", "safe_to_retry"):
            fail(label + " error retry is invalid")
        text_value(error["message"], label + " error message", 1024, True)
    else:
        fail(label + " event type is invalid")
    return event


def validate_provider_behavior(behavior):
    object_keys(
        behavior,
        [],
        [
            "turns",
            "expect_enabled_tools_exact",
            "expect_enabled_tools_contains",
            "expect_profile",
            "cycle_turns",
        ],
        "provider behavior",
    )
    cycle_turns = bool_value(behavior.get("cycle_turns", False), "cycle_turns")
    if "expect_enabled_tools_exact" in behavior and "expect_enabled_tools_contains" in behavior:
        fail("provider cannot both require exact and contained tools")
    for name in ("expect_enabled_tools_exact", "expect_enabled_tools_contains"):
        if name in behavior:
            values = behavior[name]
            if not isinstance(values, list) or any(not isinstance(v, str) for v in values):
                fail(name + " is invalid")
            if len(set(values)) != len(values):
                fail(name + " has duplicates")
    if "expect_profile" in behavior:
        label_value(behavior["expect_profile"], "expect_profile", 128)
    turns = behavior.get("turns")
    if turns is None:
        turns = [
            {
                "pending_polls": 0,
                "chunks": [
                    {
                        "events": [
                            {"type": "text_delta", "item_key": "answer", "text": "reference answer"},
                            {
                                "type": "turn_finished",
                                "reason": "stop",
                                "usage": dict(DEFAULT_USAGE),
                                "continuation": None,
                            },
                        ],
                        "done": True,
                    }
                ],
            }
        ]
    if not isinstance(turns, list) or not turns or len(turns) > 32:
        fail("provider turns are invalid")
    normalized = []
    for turn in turns:
        object_keys(
            turn,
            ["chunks"],
            [
                "pending_polls",
                "chunks",
                "expect_request_contains",
                "forbid_request_contains",
                "expect_request_counts",
                "expect_agent_contains",
                "forbid_agent_contains",
            ],
            "provider turn",
        )
        pending = int_value(turn.get("pending_polls", 0), 0, 64, "pending_polls")
        normalized_turn = {"pending_polls": pending}
        for name in (
            "expect_request_contains",
            "forbid_request_contains",
            "expect_agent_contains",
            "forbid_agent_contains",
        ):
            if name in turn:
                normalized_turn[name] = string_list(turn[name], name, True, 16)
        if "expect_request_counts" in turn:
            counts = turn["expect_request_counts"]
            if not isinstance(counts, dict) or not (1 <= len(counts) <= 8):
                fail("expect_request_counts is invalid")
            normalized_counts = {}
            for token, count in counts.items():
                text_value(token, "expect_request_counts token", 2048)
                normalized_counts[token] = int_value(count, 0, 64, "expect_request_counts count")
            normalized_turn["expect_request_counts"] = normalized_counts
        chunks = turn["chunks"]
        if not isinstance(chunks, list) or not chunks or len(chunks) > 64:
            fail("provider chunks are invalid")
        normalized_chunks = []
        for index, chunk in enumerate(chunks):
            object_keys(chunk, ["events", "done"], ["events", "done"], "provider chunk")
            events = chunk["events"]
            if not isinstance(events, list) or len(events) > 64:
                fail("provider chunk events are invalid")
            for event in events:
                validate_event(event, "provider event")
            done = bool_value(chunk["done"], "chunk done")
            if done and index != len(chunks) - 1:
                fail("only the final provider chunk may finish")
            normalized_chunks.append({"events": list(events), "done": done})
        if not normalized_chunks[-1]["done"]:
            fail("provider turn must finish")
        final_events = normalized_chunks[-1]["events"]
        if not final_events or final_events[-1]["type"] not in ("turn_finished", "failed"):
            fail("provider turn must end with a terminal event")
        normalized_turn["chunks"] = normalized_chunks
        normalized.append(normalized_turn)
    return {
        "turns": normalized,
        "expect_enabled_tools_exact": behavior.get("expect_enabled_tools_exact"),
        "expect_enabled_tools_contains": behavior.get("expect_enabled_tools_contains"),
        "expect_profile": behavior.get("expect_profile"),
        "cycle_turns": cycle_turns,
    }


def validate_approval_behavior(behavior):
    object_keys(behavior, [], ["decisions", "expect_tool"], "approval behavior")
    if "expect_tool" in behavior:
        label_value(behavior["expect_tool"], "expect_tool", 64)
    decisions = behavior.get("decisions")
    if decisions is None:
        decisions = [{"decision": "allow", "reason": "reference host approved"}]
    if not isinstance(decisions, list) or not decisions or len(decisions) > 32:
        fail("approval decisions are invalid")
    normalized = []
    for decision in decisions:
        object_keys(decision, ["decision"], ["decision", "reason", "mode"], "approval decision")
        if decision["decision"] not in ("allow", "deny"):
            fail("approval decision is invalid")
        mode = decision.get("mode", "reply")
        if mode not in APPROVAL_MODES:
            fail("approval decision mode is invalid")
        row = {"decision": decision["decision"], "mode": mode}
        if "reason" in decision:
            row["reason"] = text_value(decision["reason"], "approval reason", 512, True)
        normalized.append(row)
    return {
        "decisions": normalized,
        "expect_tool": behavior.get("expect_tool"),
    }


def validate_tool_outcome(value, label):
    object_keys(
        value,
        ["status", "effect", "content", "truncated"],
        ["status", "effect", "content", "truncated", "pending_polls"],
        label,
    )
    if value["status"] not in (
        "succeeded",
        "failed",
        "denied",
        "cancelled",
        "timed_out",
        "interrupted",
    ):
        fail(label + " status is invalid")
    if value["effect"] not in (
        "not_started",
        "known_not_applied",
        "known_applied",
        "unknown",
    ):
        fail(label + " effect is invalid")
    if not isinstance(value["content"], str):
        fail(label + " content is invalid")
    bool_value(value["truncated"], label + " truncated")
    pending = int_value(value.get("pending_polls", 0), 0, 64, label + " pending_polls")
    outcome = {
        "status": value["status"],
        "effect": value["effect"],
        "content": value["content"],
        "truncated": value["truncated"],
    }
    return {"outcome": outcome, "pending_polls": pending}


def validate_tools_behavior(behavior, capabilities):
    object_keys(behavior, [], ["tool_outcomes", "default_tool_outcome", "checkpoint"], "tools behavior")
    tool_outcomes = {}
    if "tool_outcomes" in behavior:
        if not isinstance(behavior["tool_outcomes"], dict):
            fail("tool_outcomes is invalid")
        for name, value in behavior["tool_outcomes"].items():
            label_value(name, "tool outcome name", 64)
            tool_outcomes[name] = validate_tool_outcome(value, "tool outcome")
    default_outcome = {
        "outcome": {
            "status": "succeeded",
            "effect": "known_applied",
            "content": "reference tool result",
            "truncated": False,
        },
        "pending_polls": 0,
    }
    if "default_tool_outcome" in behavior:
        default_outcome = validate_tool_outcome(behavior["default_tool_outcome"], "default tool outcome")
    checkpoint = None
    if "checkpoint" in behavior:
        value = behavior["checkpoint"]
        object_keys(
            value,
            [],
            ["capture_bad_ack", "restore_conflicts", "expect_plan", "revision_prefix"],
            "checkpoint behavior",
        )
        checkpoint = {
            "capture_bad_ack": bool_value(value.get("capture_bad_ack", False), "capture_bad_ack"),
            "restore_conflicts": int_value(
                value.get("restore_conflicts", 0), 0, 64, "restore_conflicts"
            ),
            "expect_plan": None,
            "revision_prefix": label_value(
                value.get("revision_prefix", "rev"), "revision_prefix", 48
            ),
        }
        if "expect_plan" in value:
            plan = value["expect_plan"]
            object_keys(plan, [], ["file", "content"], "expect_plan")
            normalized = {}
            if "file" in plan:
                normalized["file"] = label_value(plan["file"], "expect_plan file", 64)
            if "content" in plan:
                normalized["content"] = text_value(
                    plan["content"], "expect_plan content", 65_536, True
                )
            checkpoint["expect_plan"] = normalized
    if CAPTURE in capabilities or RESTORE in capabilities:
        if CAPTURE not in capabilities or BACKEND not in capabilities:
            fail("tracked checkpoint role requires backend and capture capabilities")
        if TOOL in capabilities:
            fail("tracked checkpoint role cannot grant tool.invoke.v1")
        if checkpoint is None:
            fail("tracked checkpoint role requires checkpoint behavior")
    elif checkpoint is not None:
        fail("checkpoint behavior requires checkpoint capabilities")
    return {
        "tool_outcomes": tool_outcomes,
        "default_tool_outcome": default_outcome,
        "checkpoint": checkpoint,
    }


def load_role_config(config):
    object_keys(
        config,
        ["v", "role", "capabilities"],
        [
            "v",
            "role",
            "capabilities",
            "optional",
            "expected",
            "behavior",
            "trace",
            "forbid_env",
            "forbid_body",
        ],
        "reference host configuration",
    )
    if config["v"] != 1:
        fail("unsupported reference host configuration")
    role = config["role"]
    allowed = ROLE_CAPABILITIES.get(role)
    if allowed is None:
        fail("unknown reference host role")
    capabilities = capability_list(config["capabilities"], "required capabilities")
    if any(cap not in allowed for cap in capabilities):
        fail("capability does not belong to this role")
    if role in ("approval", "provider") and len(capabilities) != 1:
        fail("this role requires exactly one capability")
    if role == "composition" and not capabilities:
        fail("composition needs a capability")
    optional = capability_list(config.get("optional", []), "optional capabilities", False)
    if set(capabilities) & set(optional):
        fail("required and optional capabilities overlap")
    expected = validate_expected(config.get("expected"))
    behavior = config.get("behavior", {})
    if not isinstance(behavior, dict):
        fail("behavior must be an object")
    if role == "controller":
        behavior = validate_controller_behavior(behavior, set(capabilities), expected)
    elif role == "composition":
        behavior = validate_composition_behavior(behavior, set(capabilities))
    elif role == "provider":
        behavior = validate_provider_behavior(behavior)
    elif role == "approval":
        behavior = validate_approval_behavior(behavior)
    else:
        behavior = validate_tools_behavior(behavior, set(capabilities))
    trace = config.get("trace")
    if trace is not None:
        text_value(trace, "trace path", 4096)
    forbid_env = config.get("forbid_env", [])
    string_list(forbid_env, "forbid_env", True, 64)
    forbid_body = config.get("forbid_body", [])
    string_list(forbid_body, "forbid_body", True, 64)
    for name in forbid_env:
        if name in os.environ:
            fail("forbidden environment variable present")
    return {
        "role": role,
        "capabilities": capabilities,
        "optional": optional,
        "expected": expected,
        "behavior": behavior,
        "trace": trace,
        "forbid_body": forbid_body,
    }


class Trace:
    def __init__(self, path):
        self.path = path

    def emit(self, **event):
        if self.path is None:
            return
        try:
            path = Path(self.path)
            with path.open("a", encoding="utf-8") as handle:
                handle.write(json.dumps(event, ensure_ascii=False, sort_keys=True) + "\n")
                handle.flush()
        except (OSError, TypeError, ValueError):
            fail("reference host trace unavailable")


def read_frame():
    line = sys.stdin.buffer.readline(LIMIT + 1)
    if not line:
        return None
    if len(line) > LIMIT or not line.endswith(b"\n"):
        fail("truncated or oversized frame")
    try:
        text = line.decode("utf-8")
    except UnicodeError:
        fail("invalid UTF-8 frame")
    frame = parse_json(text)
    if not isinstance(frame, dict) or frame.get("v") != V:
        fail("invalid frame envelope")
    return frame


def send_frame(frame):
    data = json.dumps(frame, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    if len(data) >= LIMIT:
        fail("outgoing frame is oversized")
    try:
        sys.stdout.buffer.write(data + b"\n")
        sys.stdout.buffer.flush()
    except (OSError, BrokenPipeError):
        raise SystemExit(0)


def validate_ready(frame, config):
    if frame.get("kind") == "refused":
        object_keys(frame, ["v", "kind", "code"], ["v", "kind", "code"], "refused")
        if frame["code"] not in (
            "invalid-hello",
            "unsupported-revision",
            "unsupported-capability",
            "not-granted",
            "unavailable",
        ):
            fail("invalid refusal code")
        fail("handshake refused")
    object_keys(
        frame,
        [
            "v",
            "kind",
            "revision",
            "connection",
            "epoch",
            "supported",
            "granted",
            "execution",
        ],
        [
            "v",
            "kind",
            "revision",
            "connection",
            "epoch",
            "supported",
            "granted",
            "execution",
        ],
        "ready",
    )
    if frame["kind"] != "ready" or frame["revision"] != 2:
        fail("invalid ready frame")
    label_value(frame["connection"], "connection", 128)
    int_value(frame["epoch"], 1, MAX_ID, "ready epoch")
    supported = capability_list(frame["supported"], "ready supported", False)
    granted = capability_list(frame["granted"], "ready granted", False)
    requested = set(config["capabilities"]) | set(config["optional"])
    required = set(config["capabilities"])
    if not (required <= set(granted) <= set(supported) <= requested):
        fail("ready capability containment is invalid")
    execution = validate_execution(frame["execution"])
    expected = config["expected"]
    if "epoch" in expected and expected["epoch"] != frame["epoch"]:
        fail("ready epoch does not match the configured binding")
    if "execution" in expected and expected["execution"] != execution:
        fail("ready execution does not match the configuration")
    return frame


def handshake(config, trace):
    hello = {
        "v": V,
        "kind": "hello",
        "revisions": [2],
        "required": config["capabilities"],
        "optional": config["optional"],
    }
    send_frame(hello)
    frame = read_frame()
    if frame is None:
        fail("handshake closed without a reply")
    ready = validate_ready(frame, config)
    trace.emit(
        event="ready",
        role=config["role"],
        epoch=ready["epoch"],
        granted=sorted(ready["granted"]),
        supported=sorted(ready["supported"]),
    )
    return ready


def expect_binding(body, ready, config, fields=("v", "op")):
    expected = config["expected"]
    if body.get("connection") != ready["connection"]:
        fail("callback connection changed")
    if body.get("epoch") != ready["epoch"]:
        fail("callback epoch changed")
    if body.get("project") != expected.get("project", "default"):
        fail("callback project mismatch")
    if body.get("model") != expected.get("model"):
        fail("callback model mismatch")
    if body.get("principal") != expected.get("principal"):
        fail("callback principal mismatch")
    if body.get("installation") != expected.get("installation"):
        fail("callback installation mismatch")
    for field in fields:
        if field not in body:
            fail("callback field missing")


class Controller:
    def __init__(self, ready, config, trace):
        self.ready = ready
        self.config = config
        self.behavior = config["behavior"]
        self.trace = trace
        self.capabilities = set(config["capabilities"])
        self.sequence = 0
        self.saved = {}
        self.approval_required = 0
        self.tool_finished = 0
        self.terminal_outcome = None
        self.observed_kinds = {}

    def note_observation(self, response):
        if response.get("state") != "event" or not isinstance(response.get("event"), dict):
            return
        event = response["event"]
        kind = event.get("kind")
        if isinstance(kind, str):
            self.observed_kinds[kind] = self.observed_kinds.get(kind, 0) + 1
        if kind == "approval.required":
            self.approval_required += 1
        elif kind == "tool.finished":
            self.tool_finished += 1
        elif kind == "run.finished" and isinstance(event.get("detail"), dict):
            outcome = event["detail"].get("outcome")
            if isinstance(outcome, str):
                self.terminal_outcome = outcome

    def observe_to_terminal(self, session, run, tag):
        terminal = False
        for _ in range(64):
            event = self.call(
                "run.observe",
                {"session": session, "run": run},
                200,
                tag,
            )
            self.note_observation(event)
            self.forbidden(event, "observations")
            if event.get("state") == "event" and isinstance(event.get("event"), dict):
                if event["event"].get("terminal") is True:
                    terminal = True
                    break
        if not terminal:
            fail("run did not reach a terminal observation")

    def emit_observation_summary(self):
        self.trace.emit(
            event="observations",
            approval_required=self.approval_required,
            tool_finished=self.tool_finished,
            terminal=self.terminal_outcome,
            kinds=sorted(self.observed_kinds),
        )

    def has(self, capability):
        return capability in self.capabilities

    def call(self, op, body, expected_status, tag):
        self.sequence += 1
        capability = op + ".v1"
        if capability not in self.capabilities:
            fail("scenario attempted an ungranted operation")
        send_frame(
            {
                "v": V,
                "kind": "request",
                "connection": self.ready["connection"],
                "id": self.sequence,
                "op": capability,
                "body": body,
            }
        )
        reply = read_frame()
        if reply is None:
            fail("engine closed before replying")
        object_keys(reply, ["v", "kind", "id", "status", "body"], ["v", "kind", "id", "status", "body"], "reply")
        if reply["kind"] != "reply" or reply["id"] != self.sequence:
            fail("reply correlation mismatch")
        int_value(reply["status"], 100, 599, "reply status")
        if not isinstance(reply["body"], dict):
            fail("reply body is invalid")
        statuses = expected_status if isinstance(expected_status, tuple) else (expected_status,)
        if reply["status"] not in statuses:
            fail("unexpected reply status")
        self.trace.emit(event="call", op=capability, status=reply["status"], tag=tag)
        return reply["body"]

    def forbidden(self, value, label):
        rendered = json.dumps(value, ensure_ascii=False, sort_keys=True)
        for text in self.behavior.get("forbidden_text", []):
            if text in rendered:
                fail("projected response disclosed forbidden " + label)

    def run(self):
        scenario = self.behavior.get("scenario", "control")
        if scenario == "negotiate":
            return
        if scenario == "supervisor":
            self.run_supervisor()
            return
        b = self.behavior
        provider = b["provider"]
        model = b["model"]
        input_text = b["input"]
        profile = b.get("profile")
        session = None
        run = None
        created = None

        if self.has("session.list.v1"):
            listing = self.call("session.list", {}, 200, "list")
            if b.get("expect_empty_list", True) and listing != {"sessions": []}:
                fail("expected an empty session list")

        if b.get("expect_create_refused"):
            self.call(
                "session.create",
                {"operation_id": "create", "args": {"provider": provider, "model": model}},
                (400, 403),
                "create-refused",
            )
            return

        if self.has("session.create.v1"):
            args = {"provider": provider, "model": model}
            self.call(
                "session.create",
                {"operation_id": "create", "project": "another", "args": args},
                400,
                "create-invalid",
            )
            created = self.call(
                "session.create",
                {"operation_id": "create", "args": args},
                201,
                "create",
            )
            session = text_value(created.get("session"), "created session", 128)
            if self.call(
                "session.create",
                {"operation_id": "create", "args": args},
                201,
                "create-replay",
            ) != created:
                fail("create replay changed its disposition")
            self.saved["session"] = session
            if self.has("session.inspect.v1"):
                view = self.call("session.inspect", {"session": session}, 200, "inspect")
                if view.get("project") != "default":
                    fail("inspect project mismatch")
                if view.get("read_only") is not True:
                    fail("scoped session must be read-only")
                if view.get("epoch") != self.ready["epoch"]:
                    fail("inspect epoch mismatch")
                self.call("session.inspect", {"session": "other"}, 403, "inspect-forbidden")
                self.call(
                    "session.inspect", {"session": "../sessions"}, 400, "inspect-invalid"
                )

        if self.has("run.submit.v1"):
            if session is None:
                fail("run submission requires a created session")
            self.call(
                "run.submit",
                {
                    "session": session,
                    "operation_id": "bad",
                    "args": {"input": "prompt", "delivery": "steer"},
                },
                400,
                "submit-invalid",
            )
            submit_args = {"input": input_text}
            if profile is not None:
                submit_args["profile"] = profile
            accepted = self.call(
                "run.submit",
                {"session": session, "operation_id": "submit", "args": submit_args},
                201,
                "submit",
            )
            run = text_value(accepted.get("run"), "submitted run", 128)
            self.saved["run"] = run
            if self.call(
                "run.submit",
                {"session": session, "operation_id": "submit", "args": submit_args},
                201,
                "submit-replay",
            ) != accepted:
                fail("submit replay changed its disposition")
            changed = dict(submit_args, input=input_text + " changed")
            self.call(
                "run.submit",
                {"session": session, "operation_id": "submit", "args": changed},
                409,
                "submit-conflict",
            )
            if self.has("receipt.read.v1"):
                receipt = self.call(
                    "receipt.read",
                    {
                        "session": session,
                        "generation": self.ready["epoch"],
                        "operation_id": "submit",
                    },
                    200,
                    "submit-receipt",
                )
                if receipt.get("status") != 201:
                    fail("submit receipt status mismatch")
            if self.has("run.observe.v1"):
                self.observe_to_terminal(session, run, "observe")
            if self.has("run.snapshot.v1"):
                self.call("run.snapshot", {"session": session, "run": run}, 200, "snapshot")
            if (
                "expect_tool_finished" in b
                or "expect_no_approval_prompt" in b
                or "expect_terminal" in b
            ):
                if "expect_tool_finished" in b and self.tool_finished != b["expect_tool_finished"]:
                    fail("observed tool-finished count mismatch")
                if b.get("expect_no_approval_prompt") and self.approval_required != 0:
                    fail("unexpected approval prompt")
                if "expect_terminal" in b and self.terminal_outcome != b["expect_terminal"]:
                    fail("observed terminal outcome mismatch")
                self.emit_observation_summary()

        page = None
        if self.has("session.history.v1"):
            if session is None:
                fail("history requires a created session")
            page = self.call(
                "session.history", {"session": session, "after": 0}, 200, "history"
            )
            self.forbidden(page, "history")
            items = page.get("items")
            if not isinstance(items, list) or not items:
                fail("history page is empty")
            if items[0].get("exchange_start") is not True:
                fail("history exchange boundary missing")
            if page.get("head") != items[-1].get("sequence"):
                fail("history head mismatch")
            if self.has("history.rewind.v1"):
                target = items[0].get("sequence")
                revision = page.get("revision")
                head = page.get("head")
                self.call(
                    "history.rewind",
                    {
                        "session": session,
                        "operation_id": "stale",
                        "target": target,
                        "revision": revision,
                        "head": 0,
                    },
                    409,
                    "rewind-stale",
                )
                fork_body = {
                    "session": session,
                    "operation_id": "branch",
                    "target": target,
                    "revision": revision,
                    "head": head,
                }
                fork = self.call("history.rewind", fork_body, 200, "rewind")
                branch = text_value(fork.get("branch"), "branch", 128)
                if branch == session:
                    fail("rewind did not create a distinct branch")
                draft = fork.get("draft")
                if not isinstance(draft, dict) or draft.get("text") != input_text:
                    fail("rewind draft mismatch")
                if self.call("history.rewind", fork_body, 200, "rewind-replay") != fork:
                    fail("rewind replay changed its disposition")
                if self.call("session.history", {"session": session, "after": 0}, 200, "history-after") != page:
                    fail("history changed after branching")
                if self.has("receipt.read.v1"):
                    replay_receipt = self.call(
                        "receipt.read",
                        {
                            "session": session,
                            "generation": self.ready["epoch"],
                            "operation_id": "branch",
                        },
                        200,
                        "branch-receipt",
                    )
                    if replay_receipt.get("status") != 200:
                        fail("branch receipt status mismatch")
                self.saved["branch"] = branch

        if self.has("session.close.v1") and self.behavior.get("close_source"):
            if session is None:
                fail("close requires a created session")
            closing = {"session": session, "operation_id": "close"}
            closed = self.call("session.close", closing, 200, "close")
            if self.call("session.close", closing, 200, "close-replay") != closed:
                fail("close replay changed its disposition")

    def run_supervisor(self):
        b = self.behavior
        provider = b["provider"]
        model = b["model"]
        profile = b.get("profile")
        runs = b["runs"]
        if self.has("session.list.v1"):
            listing = self.call("session.list", {}, 200, "list")
            if b.get("expect_empty_list", True) and listing != {"sessions": []}:
                fail("expected an empty session list")
        created = self.call(
            "session.create",
            {"operation_id": "supervisor-create", "args": {"provider": provider, "model": model}},
            201,
            "create",
        )
        session = text_value(created.get("session"), "created session", 128)
        self.trace.emit(event="session", session=session)
        total = len(runs)
        for index, input_text in enumerate(runs, 1):
            submit_args = {"input": input_text}
            if profile is not None:
                submit_args["profile"] = profile
            accepted = self.call(
                "run.submit",
                {
                    "session": session,
                    "operation_id": "run-%d" % index,
                    "args": submit_args,
                },
                201,
                "submit-%d" % index,
            )
            run = text_value(accepted.get("run"), "submitted run", 128)
            self.trace.emit(event="run", session=session, run=run, index=index)
            if index < total:
                self.observe_to_terminal(session, run, "observe-%d" % index)
                if self.terminal_outcome != "completed":
                    fail("supervisor run did not complete")
                snapshot = self.call(
                    "run.snapshot",
                    {"session": session, "run": run},
                    200,
                    "snapshot-%d" % index,
                )
                if (
                    snapshot.get("run") != run
                    or snapshot.get("lifecycle") != "finalized"
                    or snapshot.get("outcome") != "completed"
                ):
                    fail("supervisor completed snapshot mismatch")
                self.trace.emit(event="run_result", index=index, outcome=self.terminal_outcome)
                continue
            self.terminal_outcome = None
            started = False
            for _ in range(64):
                event = self.call(
                    "run.observe",
                    {"session": session, "run": run},
                    200,
                    "observe-slow",
                )
                self.note_observation(event)
                self.forbidden(event, "observations")
                if event.get("state") == "event" and isinstance(event.get("event"), dict):
                    kind = event["event"].get("kind")
                    if kind == "model.started":
                        started = True
                        break
                    if event["event"].get("terminal") is True:
                        fail("slow run terminated before supervision cancel")
            if not started:
                fail("slow run did not expose model start")
            delay = b.get("cancel_delay_ms", 0)
            if delay:
                time.sleep(delay / 1000.0)
            self.trace.emit(event="cancel_requested", session=session, run=run)
            self.call(
                "run.cancel",
                {"session": session, "run": run, "operation_id": "cancel-slow"},
                200,
                "cancel",
            )
            receipt = self.call(
                "receipt.read",
                {
                    "session": session,
                    "generation": self.ready["epoch"],
                    "operation_id": "cancel-slow",
                },
                200,
                "cancel-receipt",
            )
            if receipt.get("status") != 200:
                fail("cancel receipt status mismatch")
            self.observe_to_terminal(session, run, "observe-cancel")
            if self.terminal_outcome != "cancelled":
                fail("slow run did not cancel")
            snapshot = self.call(
                "run.snapshot",
                {"session": session, "run": run},
                200,
                "snapshot-slow",
            )
            if (
                snapshot.get("run") != run
                or snapshot.get("lifecycle") != "finalized"
                or snapshot.get("outcome") != "cancelled"
            ):
                fail("supervisor cancelled snapshot mismatch")
            self.trace.emit(event="run_result", index=index, outcome=self.terminal_outcome)
            self.emit_observation_summary()

    def send_probe(self):
        self.sequence += 1
        send_frame(
            {
                "v": V,
                "kind": "request",
                "connection": self.ready["connection"],
                "id": self.sequence,
                "op": "run.cancel.v1",
                "body": {
                    "session": self.saved["session"],
                    "run": self.saved["run"],
                    "operation_id": "probe",
                },
            }
        )


def run_controller(config, ready, trace):
    controller = Controller(ready, config, trace)
    controller.run()
    trace.emit(event="complete", role="controller")
    if config["behavior"].get("probe_unnegotiated"):
        # The completed trace is published before this intentionally
        # unnegotiated request. Core rejects it by terminating the binding.
        controller.send_probe()
    while read_frame() is not None:
        # Core sends only replies to controller requests. A completed scenario
        # waits for the dedicated server to close the connection.
        fail("unexpected frame after the controller scenario")


class Composition:
    def __init__(self, ready, config, trace):
        self.ready = ready
        self.config = config
        self.behavior = config["behavior"]
        self.trace = trace
        self.review_index = 0
        self.read_index = 0
        self.contribute_index = 0

    def common(self, frame):
        body = frame["body"]
        if body.get("v") != 1 or body.get("op") != frame["op"]:
            fail("composition callback envelope mismatch")
        expect_binding(body, self.ready, self.config, ("v", "op", "session", "run"))
        if not isinstance(body.get("session"), str) or not isinstance(body.get("run"), str):
            fail("composition runtime identity missing")
        return body

    def handle(self, frame):
        op = frame["op"]
        body = frame["body"]
        if op == "profile.constraints.v1":
            object_keys(
                body,
                [
                    "v",
                    "op",
                    "principal",
                    "installation",
                    "connection",
                    "epoch",
                    "project",
                    "model",
                    "profile",
                    "read_only",
                    "models",
                ],
                [
                    "v",
                    "op",
                    "principal",
                    "installation",
                    "connection",
                    "epoch",
                    "project",
                    "model",
                    "profile",
                    "read_only",
                    "models",
                ],
                "profile callback",
            )
            expect_binding(body, self.ready, self.config, ("v", "op", "profile", "models"))
            profile = text_value(body["profile"], "profile request", 128)
            model = body["model"]
            if body["v"] != 1 or body["op"] != frame["op"]:
                fail("profile callback envelope mismatch")
            configured = self.behavior.get("profile", {})
            if not configured and "profile.constraints.v1" in self.config["capabilities"]:
                configured = {"read_only": True, "delegate": False, "tools": []}
            response = {
                "v": 1,
                "op": op,
                "id": profile,
                "read_only": configured.get("read_only", True),
                "delegate": configured.get("delegate", False),
                "tools": list(configured.get("tools", [])),
            }
            if configured.get("model", model) is not None:
                response["model"] = configured.get("model", model)
            self.trace.emit(event="callback", op=op, action="profile")
            return response
        body = self.common(frame)
        if op in ("context.read.v1", "context.contribute.v1"):
            object_keys(
                body,
                [
                    "v",
                    "op",
                    "principal",
                    "installation",
                    "connection",
                    "epoch",
                    "project",
                    "model",
                    "session",
                    "run",
                    "budget",
                ],
                [
                    "v",
                    "op",
                    "principal",
                    "installation",
                    "connection",
                    "epoch",
                    "project",
                    "model",
                    "session",
                    "run",
                    "budget",
                ],
                "context callback",
            )
            budget = body["budget"]
            object_keys(budget, ["items", "bytes", "tokens"], ["items", "bytes", "tokens"], "budget")
            if budget["items"] < 1 or budget["bytes"] < 1 or budget["tokens"] < 1:
                fail("context budget is invalid")
            key = "context_read" if op == "context.read.v1" else "context_contribute"
            sequence = self.behavior.get(key + "_sequence")
            if sequence is not None:
                index = self.read_index if key == "context_read" else self.contribute_index
                if key == "context_read":
                    self.read_index += 1
                else:
                    self.contribute_index += 1
                items = sequence[min(index, len(sequence) - 1)]
            else:
                items = self.behavior.get(key, [])
            self.trace.emit(event="callback", op=op, action=key, items=len(items))
            return {"v": 1, "op": op, "items": [dict(item) for item in items]}
        if op == "skill.contribute.v1":
            object_keys(
                body,
                [
                    "v",
                    "op",
                    "principal",
                    "installation",
                    "connection",
                    "epoch",
                    "project",
                    "model",
                    "session",
                    "run",
                ],
                [
                    "v",
                    "op",
                    "principal",
                    "installation",
                    "connection",
                    "epoch",
                    "project",
                    "model",
                    "session",
                    "run",
                ],
                "skill callback",
            )
            contribution = self.behavior.get(
                "skill", {"instructions": "Follow the reference host review instructions."}
            )
            response = {"v": 1, "op": op}
            for name in ("instructions", "skill", "expires_in_ms"):
                if name in contribution:
                    response[name] = contribution[name]
            self.trace.emit(event="callback", op=op, action="skill")
            return response
        if op == "review.result.v1":
            object_keys(
                body,
                [
                    "v",
                    "op",
                    "principal",
                    "installation",
                    "connection",
                    "epoch",
                    "project",
                    "model",
                    "session",
                    "run",
                    "review",
                ],
                [
                    "v",
                    "op",
                    "principal",
                    "installation",
                    "connection",
                    "epoch",
                    "project",
                    "model",
                    "session",
                    "run",
                    "review",
                ],
                "review callback",
            )
            review = body["review"]
            if not isinstance(review, dict):
                fail("review request is invalid")
            if review.get("kind") == "turn":
                object_keys(review, ["kind", "requests_tools"], ["kind", "requests_tools"], "turn review request")
                if review["requests_tools"] is not False:
                    fail("turn review request must not request tools")
            elif review.get("kind") == "task":
                object_keys(review, ["kind", "outcome"], ["kind", "outcome"], "task review request")
                if review["outcome"] not in (
                    "completed",
                    "refused",
                    "failed",
                    "cancelled",
                    "limit_reached",
                ):
                    fail("task review outcome is invalid")
            else:
                fail("review request is invalid")
            reviews = self.behavior.get("reviews", [{"action": "continue"}])
            choice = reviews[min(self.review_index, len(reviews) - 1)]
            self.review_index += 1
            response = {"v": 1, "op": op, "action": choice["action"]}
            if choice["action"] == "suggest":
                response["text"] = choice["text"]
            elif choice["action"] == "deny":
                response["reason"] = choice["reason"]
            self.trace.emit(event="callback", op=op, action=choice["action"])
            return response
        fail("unsupported composition callback")


class Provider:
    def __init__(self, ready, config, trace):
        self.ready = ready
        self.config = config
        self.behavior = config["behavior"]
        self.trace = trace
        self.opens = 0
        self.active = None

    def handle(self, frame):
        body = frame["body"]
        action = body.get("action")
        if action == "open":
            object_keys(body, ["action", "request"], ["action", "request"], "provider open")
            if self.active is not None:
                fail("provider opened a second active stream")
            request = body["request"]
            if not isinstance(request, dict):
                fail("provider request is invalid")
            if (
                self.behavior["expect_profile"] is not None
                and request.get("profile") != self.behavior["expect_profile"]
            ):
                fail("provider profile mismatch")
            exact = self.behavior["expect_enabled_tools_exact"]
            contains = self.behavior["expect_enabled_tools_contains"]
            tools = request.get("enabled_tools")
            if not isinstance(tools, list) or any(
                not isinstance(item, dict) or not isinstance(item.get("name"), str)
                for item in tools
            ):
                fail("provider enabled tools are invalid")
            names = [item["name"] for item in tools]
            if exact is not None and names != exact:
                fail("provider enabled tools mismatch")
            if contains is not None and any(name not in names for name in contains):
                fail("provider required tool missing")
            self.opens += 1
            turns = self.behavior["turns"]
            index = (
                (self.opens - 1) % len(turns)
                if self.behavior["cycle_turns"]
                else min(self.opens - 1, len(turns) - 1)
            )
            turn = turns[index]
            serialized = json.dumps(request, ensure_ascii=False, sort_keys=True)
            instructions = request.get("instructions")
            agent = instructions.get("agent") if isinstance(instructions, dict) else None
            for token in turn.get("expect_request_contains", []):
                if token not in serialized:
                    fail("provider request is missing expected content")
            for token in turn.get("forbid_request_contains", []):
                if token in serialized:
                    fail("provider request contained forbidden content")
            for token, count in turn.get("expect_request_counts", {}).items():
                if serialized.count(token) != count:
                    fail("provider request content count mismatch")
            if turn.get("expect_agent_contains") or turn.get("forbid_agent_contains"):
                if not isinstance(agent, str):
                    fail("provider request agent instructions are invalid")
                for token in turn.get("expect_agent_contains", []):
                    if token not in agent:
                        fail("provider agent instructions are missing expected content")
                for token in turn.get("forbid_agent_contains", []):
                    if token in agent:
                        fail("provider agent instructions contained forbidden content")
            stream = "stream-%d" % self.opens
            chunks = []
            for chunk in turn["chunks"]:
                chunks.append({"events": list(chunk["events"]), "done": chunk["done"]})
            self.active = {
                "stream": stream,
                "pending": turn["pending_polls"],
                "chunks": chunks,
                "next": 0,
            }
            self.trace.emit(event="callback", op=frame["op"], action="open", turn=self.opens)
            return {"stream": stream}
        if action == "pull":
            object_keys(body, ["action", "stream"], ["action", "stream"], "provider pull")
            if self.active is None or body["stream"] != self.active["stream"]:
                fail("provider stream mismatch")
            if self.active["pending"] > 0:
                self.active["pending"] -= 1
                self.trace.emit(event="callback", op=frame["op"], action="pull", pending=True)
                return {"stream": self.active["stream"], "pending": True}
            if self.active["next"] >= len(self.active["chunks"]):
                fail("provider pull after completion")
            chunk = self.active["chunks"][self.active["next"]]
            self.active["next"] += 1
            self.trace.emit(event="callback", op=frame["op"], action="pull", chunk=self.active["next"])
            return {
                "stream": self.active["stream"],
                "events": [dict(event) for event in chunk["events"]],
                "done": chunk["done"],
            }
        if action == "close":
            object_keys(body, ["action", "stream"], ["action", "stream"], "provider close")
            if self.active is None or body["stream"] != self.active["stream"]:
                fail("provider close mismatch")
            stream = self.active["stream"]
            self.active = None
            self.trace.emit(event="callback", op=frame["op"], action="close", stream=stream)
            return {"stream": stream, "closed": True}
        fail("unsupported provider callback")


class Approval:
    def __init__(self, ready, config, trace):
        self.ready = ready
        self.config = config
        self.behavior = config["behavior"]
        self.trace = trace
        self.index = 0

    def handle(self, frame):
        body = frame["body"]
        object_keys(
            body,
            ["id", "tool", "action", "resources", "effects", "preview", "timeout_ms"],
            ["id", "tool", "action", "resources", "effects", "context_ref", "preview", "timeout_ms"],
            "decision request",
        )
        decision_id = label_value(body["id"], "decision id", 128)
        tool = label_value(body["tool"], "decision tool", 128)
        if body["action"] not in ("read", "mutate", "execute", "unknown"):
            fail("decision action is invalid")
        if not isinstance(body["resources"], list) or not (0 <= len(body["resources"]) <= 16):
            fail("decision resources are invalid")
        if not isinstance(body["effects"], list) or not body["effects"]:
            fail("decision effects are invalid")
        if not isinstance(body["preview"], str) or not (1 <= len(body["preview"]) <= 2048):
            fail("decision preview is invalid")
        int_value(body["timeout_ms"], 1, 30_000, "decision timeout_ms")
        if self.behavior["expect_tool"] is not None and tool != self.behavior["expect_tool"]:
            fail("decision tool mismatch")
        decisions = self.behavior["decisions"]
        choice = decisions[min(self.index, len(decisions) - 1)]
        self.index += 1
        mode = choice["mode"]
        if mode == "timeout":
            self.trace.emit(
                event="callback",
                id=frame["id"],
                op=frame["op"],
                action="timeout",
                mode="timeout",
            )
            return NO_REPLY
        if mode == "disconnect":
            self.trace.emit(
                event="callback",
                id=frame["id"],
                op=frame["op"],
                action="disconnect",
                mode="disconnect",
            )
            return DISCONNECT
        if mode == "malformed":
            self.trace.emit(
                event="callback",
                id=frame["id"],
                op=frame["op"],
                action="malformed",
                mode="malformed",
            )
            return {"id": decision_id, "decision": "allow", "extra": True}
        response = {"id": decision_id, "decision": choice["decision"]}
        if "reason" in choice:
            response["reason"] = choice["reason"]
        self.trace.emit(
            event="callback",
            id=frame["id"],
            op=frame["op"],
            action="decide",
            decision=choice["decision"],
        )
        return response


class Tools:
    def __init__(self, ready, config, trace):
        self.ready = ready
        self.config = config
        self.behavior = config["behavior"]
        self.capabilities = set(config["capabilities"])
        self.trace = trace
        self.active = None
        self.handles = 0
        self.files = {}
        self.revision_counter = 0
        self.plans = {}
        self.checkpoints = {}
        self.capture_counter = 0
        self.restore_conflicts = (
            self.behavior["checkpoint"]["restore_conflicts"]
            if self.behavior["checkpoint"] is not None
            else 0
        )
        self.restored = set()

    def tool_open(self, frame, body, capability):
        object_keys(
            body,
            [
                "action",
                "backend",
                "tool",
                "revision",
                "call",
                "scope",
                "output_budget_bytes",
                "timeout_ms",
            ],
            [
                "action",
                "backend",
                "tool",
                "revision",
                "call",
                "scope",
                "output_budget_bytes",
                "timeout_ms",
            ],
            "tool open",
        )
        tool = label_value(body["tool"], "tool name", 64)
        revision = int_value(body["revision"], 0, MAX_ID, "tool revision")
        if self.active is not None:
            fail("tool opened while another handle is active")
        self.handles += 1
        handle = "handle-%d" % self.handles
        configured = self.behavior["tool_outcomes"].get(tool)
        if configured is None:
            configured = self.behavior["default_tool_outcome"]
        self.active = {
            "handle": handle,
            "tool": tool,
            "revision": revision,
            "pending": configured["pending_polls"],
            "outcome": dict(configured["outcome"]),
        }
        self.trace.emit(event="callback", op=frame["op"], action="open", tool=tool)
        return {"handle": handle}

    def tool_pull(self, frame, body):
        object_keys(body, ["action", "handle"], ["action", "handle"], "tool pull")
        if self.active is None or body["handle"] != self.active["handle"]:
            fail("tool handle mismatch")
        if self.active["pending"] > 0:
            self.active["pending"] -= 1
            self.trace.emit(event="callback", op=frame["op"], action="pull", tool=self.active["tool"], pending=True)
            return {"handle": self.active["handle"], "pending": True}
        outcome = dict(self.active["outcome"])
        outcome["tool"] = self.active["tool"]
        outcome["revision"] = self.active["revision"]
        self.trace.emit(
            event="callback",
            op=frame["op"],
            action="pull",
            tool=self.active["tool"],
            status=outcome["status"],
            effect=outcome["effect"],
        )
        return {"handle": self.active["handle"], "outcome": outcome}

    def tool_close(self, frame, body):
        object_keys(body, ["action", "handle"], ["action", "handle"], "tool close")
        if self.active is None or body["handle"] != self.active["handle"]:
            fail("tool close mismatch")
        handle = self.active["handle"]
        self.active = None
        self.trace.emit(event="callback", op=frame["op"], action="close", handle=handle)
        return {"handle": handle, "closed": True}

    def plan(self, frame, body):
        object_keys(
            body,
            ["action", "session", "run", "call", "file", "content"],
            ["action", "session", "run", "call", "file", "content"],
            "checkpoint plan",
        )
        session = label_value(body["session"], "plan session", 128)
        run = label_value(body["run"], "plan run", 128)
        call = label_value(body["call"], "plan call", 128)
        file = label_value(body["file"], "plan file", 64)
        content = text_value(body["content"], "plan content", 65_536, True)
        expected = self.behavior["checkpoint"]["expect_plan"]
        if expected is not None:
            if "file" in expected and expected["file"] != file:
                fail("plan file mismatch")
            if "content" in expected and expected["content"] != content:
                fail("plan content mismatch")
        key = (session, run, call, file)
        if key in self.plans:
            fail("plan duplicated")
        before = self.files.get(file)
        self.revision_counter += 1
        prefix = self.behavior["checkpoint"]["revision_prefix"]
        after = "%s%d" % (prefix, self.revision_counter)
        self.plans[key] = {"before": before, "after": after, "content": content}
        self.trace.emit(
            event="callback",
            op=frame["op"],
            action="plan",
            session=session,
            run=run,
            call=call,
            file=file,
        )
        return {"before": before, "after": after}

    def capture(self, frame, body):
        object_keys(body, ["action", "binding"], ["action", "binding"], "checkpoint capture")
        binding = body["binding"]
        object_keys(
            binding,
            ["session", "run", "call", "file", "before", "after"],
            ["session", "run", "call", "file", "before", "after"],
            "capture binding",
        )
        key = (
            label_value(binding["session"], "capture session", 128),
            label_value(binding["run"], "capture run", 128),
            label_value(binding["call"], "capture call", 128),
            label_value(binding["file"], "capture file", 64),
        )
        plan = self.plans.get(key)
        if plan is None:
            fail("capture has no matching plan")
        if binding["before"] != plan["before"] or binding["after"] != plan["after"]:
            fail("capture binding does not match its plan")
        self.plans.pop(key)
        self.capture_counter += 1
        checkpoint = "cp-%d" % self.capture_counter
        self.checkpoints[checkpoint] = {
            "binding": dict(binding),
            "content": plan["content"],
            "restored": False,
        }
        response_binding = dict(binding)
        if self.behavior["checkpoint"]["capture_bad_ack"]:
            response_binding["file"] = "foreign"
        self.trace.emit(
            event="callback",
            op=frame["op"],
            action="capture",
            session=key[0],
            run=key[1],
            call=key[2],
            file=key[3],
            checkpoint=checkpoint,
        )
        return {"checkpoint": checkpoint, "binding": response_binding}

    def apply(self, frame, body):
        object_keys(body, ["action", "target", "arguments_json"], ["action", "target", "arguments_json"], "checkpoint apply")
        target = body["target"]
        object_keys(target, ["checkpoint", "binding"], ["checkpoint", "binding"], "apply target")
        checkpoint = label_value(target["checkpoint"], "checkpoint id", 64)
        binding = target["binding"]
        stored = self.checkpoints.get(checkpoint)
        if stored is None or binding != stored["binding"]:
            fail("apply target does not match the capture")
        try:
            arguments = parse_json(body["arguments_json"])
        except PeerError:
            fail("apply arguments are invalid")
        if not isinstance(arguments, dict) or set(arguments) != {"path", "content"}:
            fail("apply arguments are not the tracked write shape")
        if arguments["path"] != binding["file"] or arguments["content"] != stored["content"]:
            fail("apply arguments differ from the planned write")
        file = binding["file"]
        current = self.files.get(file)
        if current != binding["before"]:
            conflict = True
            response = {"conflict": True}
        else:
            conflict = False
            self.files[file] = binding["after"]
            response = {"applied": dict(target)}
        self.trace.emit(
            event="callback",
            op=frame["op"],
            action="apply",
            session=binding["session"],
            run=binding["run"],
            call=binding["call"],
            file=file,
            checkpoint=checkpoint,
            conflict=conflict,
        )
        return response

    def restore(self, frame, target):
        object_keys(target, ["checkpoint", "binding"], ["checkpoint", "binding"], "restore target")
        checkpoint = label_value(target["checkpoint"], "restore checkpoint", 64)
        binding = target["binding"]
        stored = self.checkpoints.get(checkpoint)
        if self.restore_conflicts > 0:
            self.restore_conflicts -= 1
            conflict = True
            response = {"conflict": True}
        elif stored is None or checkpoint in self.restored or binding != stored["binding"]:
            conflict = True
            response = {"conflict": True}
        else:
            file = binding["file"]
            if self.files.get(file) != binding["after"]:
                conflict = True
                response = {"conflict": True}
            else:
                conflict = False
                if binding["before"] is None:
                    self.files.pop(file, None)
                else:
                    self.files[file] = binding["before"]
                self.restored.add(checkpoint)
                response = {"restored": dict(target)}
        self.trace.emit(
            event="callback",
            op=frame["op"],
            action="restore",
            checkpoint=checkpoint,
            file=binding.get("file") if isinstance(binding, dict) else None,
            conflict=conflict,
        )
        return response

    def handle(self, frame):
        op = frame["op"]
        body = frame["body"]
        if op == CAPTURE:
            action = body.get("action")
            if action == "plan":
                return self.plan(frame, body)
            if action == "capture":
                return self.capture(frame, body)
            fail("unsupported capture action")
        if op == RESTORE:
            return self.restore(frame, body)
        if op in (TOOL, BACKEND):
            action = body.get("action")
            if action == "apply" and op == BACKEND:
                return self.apply(frame, body)
            if action == "open":
                return self.tool_open(frame, body, op)
            if action == "pull":
                return self.tool_pull(frame, body)
            if action == "close":
                return self.tool_close(frame, body)
            fail("unsupported tool action")
        fail("unsupported tools callback")


def validate_callback(frame, config):
    object_keys(
        frame,
        ["v", "kind", "id", "op", "challenge", "body"],
        ["v", "kind", "id", "op", "challenge", "body"],
        "callback frame",
    )
    if frame["kind"] != "callback":
        fail("expected callback frame")
    int_value(frame["id"], 1, MAX_ID, "callback id")
    challenge = frame["challenge"]
    if (
        not isinstance(challenge, str)
        or len(challenge) != 32
        or any(ch not in "0123456789abcdef" for ch in challenge)
    ):
        fail("callback challenge is invalid")
    if frame["op"] not in config["capabilities"]:
        fail("callback operation is not granted")
    if not isinstance(frame["body"], dict):
        fail("callback body is invalid")
    if config["forbid_body"]:
        rendered = json.dumps(frame["body"], ensure_ascii=False, sort_keys=True)
        for forbidden in config["forbid_body"]:
            if forbidden in rendered:
                fail("callback body disclosed forbidden content")


def validate_cancel(frame):
    object_keys(frame, ["v", "kind", "id"], ["v", "kind", "id"], "cancel frame")
    if frame["kind"] != "cancel":
        fail("expected cancel frame")
    int_value(frame["id"], 1, MAX_ID, "cancel id")


def run_callbacks(config, ready, trace):
    role = config["role"]
    if role == "composition":
        handler = Composition(ready, config, trace)
    elif role == "provider":
        handler = Provider(ready, config, trace)
    elif role == "approval":
        handler = Approval(ready, config, trace)
    else:
        handler = Tools(ready, config, trace)
    trace.emit(event="listening", role=role)
    while True:
        frame = read_frame()
        if frame is None:
            return
        if frame.get("kind") == "cancel":
            validate_cancel(frame)
            trace.emit(event="cancel", id=frame["id"])
            continue
        validate_callback(frame, config)
        body = handler.handle(frame)
        if body is NO_REPLY:
            continue
        if body is DISCONNECT:
            trace.emit(event="disconnect", id=frame["id"])
            return
        if not isinstance(body, dict):
            fail("callback handler returned an invalid body")
        result = {
            "v": V,
            "kind": "result",
            "id": frame["id"],
            "challenge": frame["challenge"],
            "body": body,
        }
        send_frame(result)


def main():
    trace = Trace(None)
    try:
        raw = load_config()
        trace_path = (
            raw.get("trace")
            if isinstance(raw, dict) and isinstance(raw.get("trace"), str)
            else None
        )
        trace = Trace(trace_path)
        config = load_role_config(raw)
        trace.emit(
            event="startup",
            role=config["role"],
            cwd=os.getcwd(),
            environment=sorted(os.environ),
        )
        ready = handshake(config, trace)
        if config["role"] == "controller":
            run_controller(config, ready, trace)
        else:
            run_callbacks(config, ready, trace)
        return 0
    except PeerError as error:
        try:
            trace.emit(event="error", message=str(error))
        except PeerError:
            pass
        sys.stderr.write("reference-host: %s\n" % error)
        return 1
    except Exception as error:
        message = "unexpected " + type(error).__name__
        try:
            trace.emit(event="error", message=message)
        except PeerError:
            pass
        sys.stderr.write("reference-host: %s\n" % message)
        return 1


if __name__ == "__main__":
    sys.exit(main())
