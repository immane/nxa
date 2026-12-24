#!/usr/bin/env python3
"""Migrate macOS revision-5 session snapshots to the revision-6 store.

This standalone script runs without the NXA executable.
It reads the desktop Server and TUI snapshot roots, validates project
bindings, writes a private staging store, preserves the old TUI and desktop
sources, and publishes the verified union with no-replacement renames.
"""

from __future__ import annotations

import contextlib
import ctypes
import errno
import fcntl
import json
import math
import os
from pathlib import Path
import re
import stat
import sys
import time
import unicodedata

REVISION = 6
LEGACY_SOURCE = "legacy-v5"
SNAPSHOT_REVISION = 5
OPERATIONS_REVISION = 1
WARNING_BYTES = 256 * 1024 * 1024
MAX_STORE_BYTES = 16 * 1024 * 1024
MAX_DOCUMENT_DEPTH = 48
MAX_DOCUMENT_NODES = 200_000
MAX_SESSIONS = 64
MAX_INTENT_RECORDS = 4_096
MAX_OUTCOME_RECORDS = 4_096
MAX_SOURCE_RECORDS = 16_384
MAX_STORED_MESSAGES = 256
MAX_PROFILE_LEN = 128
MAX_TOOL_OUTPUT_BYTES = 262_144
MAX_ARG_ASSEMBLY_BYTES = 1024 * 1024
MAX_SCOPE_BYTES = 1_024
MAX_ID_LEN = 64
MAX_ITEM_KEY_LEN = 128
MAX_PROVIDER_REF_LEN = 256
MAX_TOOL_NAME_LEN = 64
MAX_PROJECT_NAME_BYTES = 128
MAX_PROJECT_PATH_BYTES = 4_096
MAX_PROJECTS = 32
PROJECT_CATALOG_BYTES = 32_768
MAX_PROJECT_BINDINGS_BYTES = 128 * 1024
MAX_SERVER_BINDINGS = 64 + 128
MAX_PROJECT_ID_BYTES = 128
MAX_TUI_BINDINGS_BYTES = 1024 * 1024
MAX_TUI_BINDING_ENTRIES = 64 + 64
MAX_PATH_BYTES = 4_096
MAX_TUI_PREFERENCES_BYTES = 65_536
MAX_IMAGE_INPUT_BYTES = 10 * 1024 * 1024
MAX_IMAGE_INPUT_BASE64 = math.ceil(MAX_IMAGE_INPUT_BYTES / 3) * 4
MAX_PROMPT_IMAGES = 4
MAX_PROMPT_IMAGE_BYTES = 20 * 1024 * 1024
MAX_CHILD_TEXT_BYTES = 8_192
RENAME_EXCL = 0x00000004
AT_FDCWD = -2

STATUSES = {"succeeded", "failed", "denied", "cancelled", "timed_out", "interrupted"}
EFFECTS = {"not_started", "known_not_applied", "known_applied", "unknown"}
EVIDENCES = {"host_observed", "plugin_reported", "uncertain"}
CHILD_STATUSES = {"completed", "refused", "failed", "cancelled", "timed-out", "limit-reached"}
ID_BYTES = frozenset(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-")


class MigrationError(Exception):
    """A safe, user-facing migration failure without raw private data."""


def fail(message: str) -> MigrationError:
    return MigrationError(message)


def invalid() -> MigrationError:
    return fail("invalid session log or index")


def io_error() -> MigrationError:
    return fail("session storage I/O failed; reopen to reconcile")


def utf8_len(value: str) -> int:
    try:
        return len(value.encode("utf-8"))
    except UnicodeEncodeError:
        raise invalid() from None


def check_string_text(value: str) -> str:
    try:
        value.encode("utf-8")
    except UnicodeEncodeError:
        raise invalid() from None
    return value


def no_duplicates(pairs):
    result = {}
    for key, value in pairs:
        check_string_text(key)
        if key in result:
            raise ValueError("duplicate object key")
        result[key] = value
    return result


def reject_constant(value: str):
    raise ValueError(f"invalid JSON constant {value}")


def bounded_int(value: str) -> int:
    number = int(value)
    if number < -(1 << 63) or number > (1 << 64) - 1:
        raise ValueError("number out of range")
    return number


def bounded_float(value: str) -> float:
    number = float(value)
    if not math.isfinite(number):
        raise ValueError("number out of range")
    return number


def validate_json_tree(root) -> None:
    stack = [(root, 0)]
    nodes = 0
    while stack:
        value, depth = stack.pop()
        nodes += 1
        if nodes > MAX_DOCUMENT_NODES:
            raise fail("document node budget is exhausted")
        if depth > MAX_DOCUMENT_DEPTH:
            raise fail("document depth budget is exhausted")
        if isinstance(value, dict):
            for key, item in value.items():
                check_string_text(key)
                stack.append((item, depth + 1))
        elif isinstance(value, list):
            for item in value:
                stack.append((item, depth + 1))
        elif isinstance(value, str):
            check_string_text(value)


def strict_json(raw: bytes, limit: int):
    if len(raw) > limit:
        raise fail("document byte budget is exhausted")
    try:
        text = raw.decode("utf-8")
        value = json.loads(
            text,
            object_pairs_hook=no_duplicates,
            parse_constant=reject_constant,
            parse_int=bounded_int,
            parse_float=bounded_float,
        )
    except MigrationError:
        raise
    except (ValueError, UnicodeError):
        raise invalid() from None
    validate_json_tree(value)
    return value


def parse_document(raw: bytes, limit: int) -> dict:
    value = strict_json(raw, limit)
    if not isinstance(value, dict):
        raise invalid()
    return value


def compact(value) -> bytes:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode(
        "utf-8"
    )


def check_keys(value, expected: tuple[str, ...]) -> None:
    if not isinstance(value, dict) or set(value) != set(expected) or len(value) != len(expected):
        raise invalid()


def as_u64(value) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 0 or value >= 1 << 64:
        raise invalid()
    return value


def as_u32(value) -> int:
    number = as_u64(value)
    if number > (1 << 32) - 1:
        raise invalid()
    return number


def as_string(value) -> str:
    if not isinstance(value, str):
        raise invalid()
    return value


def as_bool(value) -> bool:
    if not isinstance(value, bool):
        raise invalid()
    return value


def optional_string(value):
    if value is None:
        return None
    return as_string(value)


def checked_id(value, label: str = "identifier") -> str:
    text = as_string(value)
    raw = text.encode("utf-8", "surrogatepass")
    if not text or len(raw) > MAX_ID_LEN or any(byte not in ID_BYTES for byte in raw):
        raise fail(f"{label} is invalid")
    return text


def project_id(value) -> str:
    text = as_string(value)
    if text == "default":
        return text
    digits = text[8:] if text.startswith("project-") else ""
    if (
        digits
        and all("0" <= char <= "9" for char in digits)
        and int(digits) > 0
        and int(digits) <= (1 << 64) - 1
    ):
        return text
    raise fail("invalid session project")


def pre_dispatch(outcome: dict) -> bool:
    return (
        outcome["status"] in ("denied", "failed")
        and outcome["effect"] == "not_started"
        and outcome["evidence"] == "host_observed"
    )


def check_limited_text(value, limit: int, *, nonempty: bool = False) -> str:
    text = as_string(value)
    size = utf8_len(text)
    if (nonempty and size == 0) or size > limit:
        raise invalid()
    return text


def normalized_reasoning(value, *, required: bool) -> str | None:
    if not required and value is None:
        return None
    reasoning = optional_string(value)
    if reasoning is not None:
        if utf8_len(reasoning) > MAX_TOOL_OUTPUT_BYTES:
            raise invalid()
        if reasoning == "":
            return None
    return reasoning


def has_control_char(value: str) -> bool:
    return any(unicodedata.category(char) == "Cc" for char in value)


def valid_tool_name(value: str) -> bool:
    raw = value.encode("utf-8", "surrogatepass")
    return 0 < len(raw) <= MAX_TOOL_NAME_LEN and all(byte in ID_BYTES for byte in raw)


def parse_image(value) -> tuple[dict, int]:
    check_keys(value, ("mime", "base64"))
    mime = as_string(value["mime"])
    encoded = as_string(value["base64"])
    if mime == "image/png":
        if not (
            encoded.startswith("iVBORw0KGg")
            and len(encoded) > 10
            and encoded[10] in "opqr"
        ):
            raise invalid()
    elif mime == "image/jpeg":
        if not encoded.startswith("/9j/"):
            raise invalid()
    else:
        raise invalid()
    raw = encoded.encode("utf-8", "surrogatepass")
    unpadded = encoded.rstrip("=")
    padding = len(encoded) - len(unpadded)
    if (
        len(raw) < 12
        or len(raw) > MAX_IMAGE_INPUT_BASE64
        or len(raw) % 4 != 0
        or padding > 2
        or (len(raw) // 4 * 3 - padding) > MAX_IMAGE_INPUT_BYTES
        or any(
            not (
                "A" <= char <= "Z"
                or "a" <= char <= "z"
                or "0" <= char <= "9"
                or char in "+/"
            )
            for char in unpadded
        )
    ):
        raise invalid()
    decoded = len(raw) // 4 * 3 - padding
    return {"mime": mime, "base64": encoded}, decoded


def parse_user_images(value, *, single: bool) -> dict:
    if single:
        check_keys(value, ("kind", "text", "mime", "base64"))
        text = as_string(value["text"])
        normalized_text = check_limited_text(text, MAX_TOOL_OUTPUT_BYTES)
        mime_value = {"mime": value["mime"], "base64": value["base64"]}
        image, decoded = parse_image(mime_value)
        if decoded > MAX_PROMPT_IMAGE_BYTES:
            raise invalid()
        return {
            "kind": "user_image",
            "text": normalized_text,
            "mime": image["mime"],
            "base64": image["base64"],
        }
    check_keys(value, ("kind", "text", "images"))
    text = check_limited_text(value["text"], MAX_TOOL_OUTPUT_BYTES)
    images = value["images"]
    if not isinstance(images, list) or not (1 <= len(images) <= MAX_PROMPT_IMAGES):
        raise invalid()
    normalized = []
    total = 0
    for item in images:
        image, decoded = parse_image(item)
        total += decoded
        normalized.append(image)
    if total > MAX_PROMPT_IMAGE_BYTES:
        raise invalid()
    return {"kind": "user_images", "text": text, "images": normalized}


def parse_child_completion(value) -> dict:
    required = {"kind", "parent_run", "job_id", "status", "text", "truncated"}
    optional = {"follow_up", "usage_input", "usage_output"}
    if not isinstance(value, dict):
        raise invalid()
    keys = set(value)
    if not required.issubset(keys) or not keys.issubset(required | optional):
        raise invalid()
    parent = checked_id(value["parent_run"], "child completion parent")
    job = checked_id(value["job_id"], "child completion job")
    status = as_string(value["status"])
    if status not in CHILD_STATUSES:
        raise invalid()
    text = as_string(value["text"])
    if utf8_len(text) > MAX_CHILD_TEXT_BYTES:
        raise invalid()
    truncated = as_bool(value["truncated"])
    if status != "completed" and (text != "" or truncated):
        raise invalid()
    follow_up = as_bool(value.get("follow_up", False)) if "follow_up" in value else False
    normalized = {
        "kind": "child_completion",
        "parent_run": parent,
        "job_id": job,
        "status": status,
        "text": text,
        "truncated": truncated,
        "follow_up": follow_up,
    }
    if "usage_input" in value:
        normalized["usage_input"] = as_u64(value["usage_input"])
    if "usage_output" in value:
        normalized["usage_output"] = as_u64(value["usage_output"])
    return normalized


def parse_context_item(value) -> dict:
    if not isinstance(value, dict):
        raise invalid()
    kind = as_string(value.get("kind"))
    if kind == "user_text":
        check_keys(value, ("kind", "text"))
        return {"kind": "user_text", "text": check_limited_text(value["text"], MAX_TOOL_OUTPUT_BYTES, nonempty=True)}
    if kind == "user_image":
        return parse_user_images(value, single=True)
    if kind == "user_images":
        return parse_user_images(value, single=False)
    if kind == "child_completion":
        return parse_child_completion(value)
    if kind == "assistant_text":
        check_keys(value, ("kind", "item_key", "text", "reasoning"))
        item_key = check_limited_text(value["item_key"], MAX_ITEM_KEY_LEN, nonempty=True)
        text = check_limited_text(value["text"], MAX_TOOL_OUTPUT_BYTES, nonempty=True)
        reasoning = normalized_reasoning(value["reasoning"], required=True)
        return {
            "kind": "assistant_text",
            "item_key": item_key,
            "text": text,
            "reasoning": reasoning,
        }
    if kind == "assistant_call":
        check_keys(
            value,
            (
                "kind",
                "item_key",
                "provider_ref",
                "run",
                "turn",
                "call",
                "tool",
                "tool_revision",
                "args",
                "reasoning",
            ),
        )
        item_key = check_limited_text(value["item_key"], MAX_ITEM_KEY_LEN, nonempty=True)
        provider_ref = check_limited_text(value["provider_ref"], MAX_PROVIDER_REF_LEN, nonempty=True)
        run = checked_id(value["run"], "run")
        turn = checked_id(value["turn"], "turn")
        call = checked_id(value["call"], "call")
        tool = check_limited_text(value["tool"], MAX_TOOL_NAME_LEN, nonempty=True)
        if not valid_tool_name(tool):
            raise invalid()
        tool_revision = as_u32(value["tool_revision"])
        args = as_string(value["args"])
        if not args or utf8_len(args) > MAX_ARG_ASSEMBLY_BYTES:
            raise invalid()
        trimmed = args.strip()
        if not (trimmed.startswith("{") and trimmed.endswith("}")):
            raise invalid()
        reasoning = normalized_reasoning(value["reasoning"], required=True)
        return {
            "kind": "assistant_call",
            "item_key": item_key,
            "provider_ref": provider_ref,
            "run": run,
            "turn": turn,
            "call": call,
            "tool": tool,
            "tool_revision": tool_revision,
            "args": args,
            "reasoning": reasoning,
        }
    if kind == "assistant_denied_call":
        check_keys(
            value,
            (
                "kind",
                "call",
                "item_key",
                "provider_ref",
                "tool_name",
                "arguments_json",
                "reasoning",
            ),
        )
        call = checked_id(value["call"], "call")
        item_key = check_limited_text(value["item_key"], MAX_ITEM_KEY_LEN, nonempty=True)
        provider_ref = check_limited_text(value["provider_ref"], MAX_PROVIDER_REF_LEN, nonempty=True)
        tool_name = check_limited_text(value["tool_name"], MAX_TOOL_NAME_LEN, nonempty=True)
        if not valid_tool_name(tool_name):
            raise invalid()
        arguments_json = check_limited_text(value["arguments_json"], MAX_ARG_ASSEMBLY_BYTES)
        reasoning = normalized_reasoning(value["reasoning"], required=True)
        return {
            "kind": "assistant_denied_call",
            "call": call,
            "item_key": item_key,
            "provider_ref": provider_ref,
            "tool_name": tool_name,
            "arguments_json": arguments_json,
            "reasoning": reasoning,
        }
    if kind == "assistant_reasoning":
        check_keys(value, ("kind", "reasoning"))
        reasoning = check_limited_text(value["reasoning"], MAX_TOOL_OUTPUT_BYTES)
        return {"kind": "assistant_reasoning", "reasoning": reasoning}
    if kind == "tool_result":
        check_keys(
            value,
            (
                "kind",
                "call",
                "item_key",
                "provider_ref",
                "tool",
                "tool_revision",
                "status",
                "effect",
                "evidence",
                "content",
                "truncated",
            ),
        )
        call = checked_id(value["call"], "call")
        item_key = check_limited_text(value["item_key"], MAX_ITEM_KEY_LEN, nonempty=True)
        provider_ref = check_limited_text(value["provider_ref"], MAX_PROVIDER_REF_LEN, nonempty=True)
        tool = check_limited_text(value["tool"], MAX_TOOL_NAME_LEN, nonempty=True)
        if not valid_tool_name(tool):
            raise invalid()
        tool_revision = as_u32(value["tool_revision"])
        status = as_string(value["status"])
        effect = as_string(value["effect"])
        evidence = as_string(value["evidence"])
        if status not in STATUSES or effect not in EFFECTS or evidence not in EVIDENCES:
            raise invalid()
        if status == "denied" and effect != "not_started":
            raise invalid()
        content = check_limited_text(value["content"], MAX_TOOL_OUTPUT_BYTES)
        truncated = as_bool(value["truncated"])
        return {
            "kind": "tool_result",
            "call": call,
            "item_key": item_key,
            "provider_ref": provider_ref,
            "tool": tool,
            "tool_revision": tool_revision,
            "status": status,
            "effect": effect,
            "evidence": evidence,
            "content": content,
            "truncated": truncated,
        }
    raise invalid()


def parse_source_record(value) -> dict:
    check_keys(value, ("session", "sequence", "run", "item"))
    session = checked_id(value["session"], "session")
    sequence = as_u64(value["sequence"])
    if sequence == 0:
        raise invalid()
    run = checked_id(value["run"], "run")
    item = parse_context_item(value["item"])
    if item["kind"] == "assistant_call" and item["run"] != run:
        raise invalid()
    return {"session": session, "sequence": sequence, "run": run, "item": item}


def parse_checkpoint(value) -> dict:
    check_keys(value, ("session", "revision", "logical_revision", "profile", "messages"))
    session = checked_id(value["session"], "session")
    revision = as_u32(value["revision"])
    if revision != 0:
        raise fail("unsupported session format revision")
    logical = as_u64(value["logical_revision"])
    profile = check_limited_text(value["profile"], MAX_PROFILE_LEN, nonempty=True)
    messages_value = value["messages"]
    if not isinstance(messages_value, list) or len(messages_value) > MAX_STORED_MESSAGES:
        raise invalid()
    messages = []
    for message in messages_value:
        check_keys(message, ("source", "text", "complete"))
        source = check_limited_text(message["source"], 64, nonempty=True)
        text = check_limited_text(message["text"], MAX_TOOL_OUTPUT_BYTES)
        complete = as_bool(message["complete"])
        messages.append({"source": source, "text": text, "complete": complete})
    return {
        "session": session,
        "revision": revision,
        "logical_revision": logical,
        "profile": profile,
        "messages": messages,
    }


def parse_intent(value) -> dict:
    check_keys(value, ("run", "call", "tool", "tool_revision", "args", "scope"))
    run = checked_id(value["run"], "run")
    call = checked_id(value["call"], "call")
    tool = check_limited_text(value["tool"], MAX_TOOL_NAME_LEN, nonempty=True)
    if not valid_tool_name(tool):
        raise invalid()
    revision = as_u32(value["tool_revision"])
    args = as_string(value["args"])
    if not args or utf8_len(args) > MAX_ARG_ASSEMBLY_BYTES:
        raise invalid()
    trimmed = args.strip()
    if not (trimmed.startswith("{") and trimmed.endswith("}")):
        raise invalid()
    scope = check_limited_text(value["scope"], MAX_SCOPE_BYTES)
    return {
        "run": run,
        "call": call,
        "tool": tool,
        "tool_revision": revision,
        "args": args,
        "scope": scope,
    }


def parse_outcome(value) -> dict:
    check_keys(value, ("run", "call", "status", "effect", "evidence", "truncated"))
    run = checked_id(value["run"], "run")
    call = checked_id(value["call"], "call")
    status = as_string(value["status"])
    effect = as_string(value["effect"])
    evidence = as_string(value["evidence"])
    if status not in STATUSES or effect not in EFFECTS or evidence not in EVIDENCES:
        raise invalid()
    if status == "denied" and effect != "not_started":
        raise invalid()
    truncated = as_bool(value["truncated"])
    return {
        "run": run,
        "call": call,
        "status": status,
        "effect": effect,
        "evidence": evidence,
        "truncated": truncated,
    }


def read_private_file(path: Path, limit: int, missing_ok: bool = False) -> bytes | None:
    try:
        before = os.lstat(path)
    except FileNotFoundError:
        if missing_ok:
            return None
        raise io_error() from None
    except OSError:
        raise io_error() from None
    if not stat.S_ISREG(before.st_mode) or before.st_mode & 0o077 or before.st_nlink != 1:
        raise invalid()
    if before.st_size > limit:
        raise fail("session store size limit is exceeded")
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0)
    try:
        fd = os.open(path, flags)
    except OSError:
        raise io_error() from None
    try:
        opened = os.fstat(fd)
        if (
            not stat.S_ISREG(opened.st_mode)
            or opened.st_mode & 0o077
            or opened.st_nlink != 1
            or (opened.st_dev, opened.st_ino) != (before.st_dev, before.st_ino)
            or opened.st_size > limit
        ):
            raise invalid()
        chunks = []
        received = 0
        open_size = opened.st_size
        while True:
            chunk = os.read(fd, min(65536, limit + 1 - received))
            if not chunk:
                break
            chunks.append(chunk)
            received += len(chunk)
            if received > limit:
                raise fail("session store size limit is exceeded")
        data = b"".join(chunks)
        after = os.fstat(fd)
        if len(data) != open_size or after.st_size != open_size or after.st_mtime_ns != opened.st_mtime_ns:
            raise io_error()
        return data
    finally:
        os.close(fd)


def private_directory(path: Path) -> os.stat_result:
    try:
        info = os.lstat(path)
    except OSError:
        raise invalid() from None
    if not stat.S_ISDIR(info.st_mode) or info.st_mode & 0o077:
        raise invalid()
    return info


def identity(path: Path) -> int | None:
    try:
        info = os.lstat(path)
    except FileNotFoundError:
        return None
    except OSError:
        raise io_error() from None
    if not stat.S_ISDIR(info.st_mode) or info.st_mode & 0o077:
        raise invalid()
    return info.st_ino


def sibling(root: Path, suffix: str) -> Path:
    if not root.name:
        raise invalid()
    return root.with_name(root.name + suffix)


def operations_path(snapshot: Path) -> Path:
    if snapshot.suffix:
        return snapshot.with_suffix(".operations.jsonl")
    return snapshot.with_name(snapshot.name + ".operations.jsonl")


def prepare_private_directory(path: Path, recursive: bool = False) -> None:
    try:
        if recursive:
            path.mkdir(mode=0o700, parents=True, exist_ok=True)
        else:
            path.mkdir(mode=0o700)
    except FileExistsError:
        pass
    except OSError:
        raise fail("session store directory could not be created") from None
    try:
        private_directory(path)
    except MigrationError:
        raise fail("session store directory is not private") from None


def sync_directory(path: Path) -> None:
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_CLOEXEC", 0)
    try:
        fd = os.open(path, flags)
    except OSError:
        raise fail("session store durability could not be confirmed") from None
    try:
        os.fsync(fd)
    except OSError:
        raise fail("session store durability could not be confirmed") from None
    finally:
        os.close(fd)


def write_new_file(path: Path, data: bytes) -> None:
    flags = (
        os.O_WRONLY
        | os.O_CREAT
        | os.O_EXCL
        | getattr(os, "O_NOFOLLOW", 0)
        | getattr(os, "O_CLOEXEC", 0)
    )
    try:
        fd = os.open(path, flags, 0o600)
    except FileExistsError:
        raise fail("migration staging file already exists") from None
    except OSError:
        raise fail("private session storage could not be written") from None
    failed = True
    try:
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            if written <= 0:
                raise OSError(errno.EIO, "short write")
            view = view[written:]
        os.fsync(fd)
        failed = False
    except OSError:
        raise fail("private session storage could not be written") from None
    finally:
        os.close(fd)
        if failed:
            with contextlib.suppress(OSError):
                os.unlink(path)


def atomic_write(path: Path, data: bytes) -> None:
    parent = path.parent
    temp = parent / f".migrate-macos-sessions-{os.getpid()}-{time.time_ns()}.tmp"
    write_new_file(temp, data)
    try:
        os.replace(temp, path)
    except OSError:
        with contextlib.suppress(OSError):
            os.unlink(temp)
        raise fail("session store could not be written") from None
    sync_directory(parent)


def rename_noreplace(source: Path, target: Path) -> None:
    libc = ctypes.CDLL(None, use_errno=True)
    fn = libc.renameatx_np
    fn.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
    fn.restype = ctypes.c_int
    result = fn(
        AT_FDCWD,
        os.fsencode(source),
        AT_FDCWD,
        os.fsencode(target),
        RENAME_EXCL,
    )
    if result != 0:
        raise fail("migration rename failed; inspect target and retry")
    sync_directory(target.parent)


@contextlib.contextmanager
def exclusive_file_lock(path: Path, *, create: bool):
    try:
        before = os.lstat(path)
    except FileNotFoundError:
        before = None
    except OSError:
        raise io_error() from None
    if before is not None:
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_mode & 0o077
            or before.st_nlink != 1
        ):
            raise fail("session store lock file is not private")
    flags = os.O_RDWR | os.O_APPEND | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    if create:
        flags |= os.O_CREAT
    try:
        fd = os.open(path, flags, 0o600)
    except OSError:
        raise fail("session store lock could not be opened") from None
    try:
        info = os.fstat(fd)
        if (
            not stat.S_ISREG(info.st_mode)
            or info.st_mode & 0o077
            or info.st_nlink != 1
            or (before is not None and (info.st_dev, info.st_ino) != (before.st_dev, before.st_ino))
        ):
            raise fail("session store lock file is not private")
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise fail("close all session clients before migration") from None
        except OSError:
            raise fail("session store lock could not be opened") from None
        yield fd
    finally:
        os.close(fd)


def sync_tree(root: Path) -> None:
    directories = [root]
    for current, dirs, files in os.walk(root, topdown=True, followlinks=False):
        current_path = Path(current)
        directories.append(current_path)
        for name in dirs:
            child = current_path / name
            info = os.lstat(child)
            if not stat.S_ISDIR(info.st_mode):
                raise invalid()
        for name in files:
            child = current_path / name
            info = os.lstat(child)
            if not stat.S_ISREG(info.st_mode) or info.st_mode & 0o077 or info.st_nlink != 1:
                raise invalid()
            fd = os.open(child, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
            try:
                os.fsync(fd)
            finally:
                os.close(fd)
    for directory in reversed(directories):
        sync_directory(directory)


def strip_json_comments(text: str) -> str:
    raw = bytearray(text.encode("utf-8"))
    if len(raw) > MAX_TUI_PREFERENCES_BYTES:
        raise fail("TUI preferences are too large")
    index = 0
    in_string = False
    while index < len(raw):
        if in_string:
            if raw[index] == ord("\\"):
                index += 1
            elif raw[index] == ord('"'):
                in_string = False
        elif raw[index] == ord('"'):
            in_string = True
        elif raw[index : index + 2] == b"//":
            while index < len(raw) and raw[index] not in (10, 13):
                raw[index] = 32
                index += 1
            continue
        elif raw[index : index + 2] == b"/*":
            raw[index : index + 2] = b"  "
            index += 2
            while True:
                if index >= len(raw):
                    raise fail("TUI preferences are invalid")
                if raw[index : index + 2] == b"*/":
                    raw[index : index + 2] = b"  "
                    index += 2
                    break
                if raw[index] not in (10, 13):
                    raw[index] = 32
                index += 1
            continue
        index += 1
    try:
        return bytes(raw).decode("utf-8")
    except UnicodeDecodeError:
        raise fail("TUI preferences are invalid") from None


def load_tui_preferences() -> dict:
    override = os.environ.get("NXA_TUI_CONFIG", "")
    if override:
        path = Path(override)
    else:
        xdg = os.environ.get("XDG_CONFIG_HOME", "")
        home = os.environ.get("HOME", "")
        if xdg:
            path = Path(xdg) / "nxa" / "tui.json"
        elif home:
            path = Path(home) / ".config" / "nxa" / "tui.json"
        else:
            return {}
    try:
        with path.open("rb") as file:
            raw = file.read(MAX_TUI_PREFERENCES_BYTES + 1)
    except FileNotFoundError:
        return {}
    except OSError:
        raise fail("TUI preferences could not be read") from None
    if len(raw) > MAX_TUI_PREFERENCES_BYTES:
        raise fail("TUI preferences are too large")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        raise fail("TUI preferences are invalid") from None
    try:
        value = parse_document(
            strip_json_comments(text).encode("utf-8"), MAX_TUI_PREFERENCES_BYTES
        )
    except MigrationError:
        raise fail("TUI preferences are invalid") from None
    if any(key not in ("revision", "session") for key in value):
        raise fail("TUI preferences are invalid")
    if as_u64(value.get("revision")) != 1:
        raise fail("TUI preferences revision is unsupported")
    session = value.get("session", {})
    if not isinstance(session, dict) or any(
        key not in ("source", "shared_store", "shared_projects", "shared_default_project")
        for key in session
    ):
        raise fail("TUI preferences are invalid")
    source = session.get("source", "shared")
    if source not in ("shared", "local"):
        raise fail("TUI preferences are invalid")
    result = {"source": source}
    for key in ("shared_store", "shared_projects", "shared_default_project"):
        if key in session:
            item = session[key]
            if (
                not isinstance(item, str)
                or not item
                or utf8_len(item) > MAX_PATH_BYTES
                or "\0" in item
            ):
                raise fail("TUI preferences are invalid")
            result[key] = item
    return result


def canonical_workspace(value: str | Path) -> Path:
    try:
        return Path(value).resolve(strict=True)
    except (OSError, RuntimeError):
        raise fail("workspace is unavailable") from None


def validate_project_root(value: str) -> Path:
    if not os.path.isabs(value):
        raise fail("invalid project catalog")
    try:
        canonical = Path(value).resolve(strict=True)
        info = os.stat(canonical)
    except OSError:
        raise fail("invalid project catalog") from None
    if not stat.S_ISDIR(info.st_mode):
        raise fail("invalid project catalog")
    if utf8_len(str(canonical)) > MAX_PROJECT_PATH_BYTES or str(canonical) == "/":
        raise fail("invalid project catalog")
    for broad in (
        "/etc",
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/boot",
        "/dev",
        "/proc",
        "/sys",
        "/var",
        "/System",
        "/Library",
        "/Applications",
    ):
        with contextlib.suppress(OSError):
            if Path(broad).resolve(strict=True) == canonical:
                raise fail("invalid project catalog")
    home_env = os.environ.get("HOME")
    if home_env:
        with contextlib.suppress(OSError):
            home = Path(home_env).resolve(strict=True)
            if canonical == home or home.is_relative_to(canonical):
                raise fail("invalid project catalog")
            for relative in (
                ".ssh",
                ".aws",
                ".gnupg",
                ".azure",
                ".kube",
                ".netrc",
                ".npmrc",
                ".pypirc",
                ".config/gcloud",
                ".config/gh",
            ):
                with contextlib.suppress(OSError):
                    protected = (home / relative).resolve(strict=True)
                    if canonical == protected or protected.is_relative_to(canonical):
                        raise fail("invalid project catalog")
    return canonical


def load_startup_label(path: Path) -> None:
    try:
        with path.open("rb") as file:
            raw = file.read(PROJECT_CATALOG_BYTES + 1)
    except FileNotFoundError:
        return
    except OSError:
        raise fail("invalid project catalog") from None
    if len(raw) > PROJECT_CATALOG_BYTES:
        raise fail("invalid project catalog")
    try:
        label = strict_json(raw, PROJECT_CATALOG_BYTES)
    except MigrationError:
        raise fail("invalid project catalog") from None
    if not isinstance(label, dict) or len(label) != 2 or "path" not in label or "name" not in label:
        raise fail("invalid project catalog")
    path_value = label.get("path")
    name = label.get("name")
    if (
        not isinstance(path_value, str)
        or not os.path.isabs(path_value)
        or utf8_len(path_value) > MAX_PATH_BYTES
        or "\0" in path_value
        or not isinstance(name, str)
        or not name.strip()
        or utf8_len(name.strip()) > MAX_PROJECT_NAME_BYTES
        or has_control_char(name.strip())
    ):
        raise fail("invalid project catalog")


def load_project_catalog(path: Path | None) -> list[dict] | None:
    if path is None:
        return None
    catalog = None
    try:
        with path.open("rb") as file:
            raw = file.read(PROJECT_CATALOG_BYTES + 1)
    except FileNotFoundError:
        raw = None
    except OSError:
        raise fail("invalid project catalog") from None
    if raw is not None:
        if len(raw) > PROJECT_CATALOG_BYTES:
            raise fail("invalid project catalog")
        try:
            document = parse_document(raw, PROJECT_CATALOG_BYTES)
        except MigrationError:
            raise fail("invalid project catalog") from None
        if any(key not in ("revision", "projects", "next") for key in document) or "projects" not in document:
            raise fail("invalid project catalog")
        if as_u64(document.get("revision")) != 1:
            raise fail("invalid project catalog")
        entries = document["projects"]
        if not isinstance(entries, list) or len(entries) > MAX_PROJECTS:
            raise fail("invalid project catalog")
        projects = []
        seen_ids = set()
        seen_paths = set()
        for entry in entries:
            if not isinstance(entry, dict) or any(
                key not in ("id", "name", "path") for key in entry
            ) or not {"id", "name", "path"}.issubset(entry):
                raise fail("invalid project catalog")
            project = as_string(entry.get("id"))
            digits = project[8:] if project.startswith("project-") else ""
            if (
                not digits
                or not all("0" <= char <= "9" for char in digits)
                or int(digits) <= 0
                or int(digits) > (1 << 64) - 1
                or project in seen_ids
            ):
                raise fail("invalid project catalog")
            name = as_string(entry.get("name")).strip()
            if (
                not name
                or utf8_len(name) > MAX_PROJECT_NAME_BYTES
                or has_control_char(name)
            ):
                raise fail("invalid project catalog")
            path_text = as_string(entry.get("path"))
            if utf8_len(path_text) > MAX_PROJECT_PATH_BYTES:
                raise fail("invalid project catalog")
            root = validate_project_root(path_text)
            if root in seen_paths:
                raise fail("invalid project catalog")
            seen_ids.add(project)
            seen_paths.add(root)
            projects.append({"id": project, "name": name, "path": root})
        if "next" in document:
            highest = max((int(project[8:]) for project in seen_ids), default=0)
            if as_u64(document["next"]) < min(highest + 1, (1 << 64) - 1):
                raise fail("invalid project catalog")
        catalog = projects
    load_startup_label(path.with_name("startup-project-label.json"))
    return catalog


class ProjectMapping:
    def __init__(self, catalog: Path | None, default_root: Path | None):
        self.catalog = catalog
        self.default_root = default_root

    def resolve(self, workspace_value: str) -> str:
        workspace = canonical_workspace(workspace_value)
        selected = None
        if self.default_root is not None:
            try:
                default_root = self.default_root.resolve(strict=True)
            except (OSError, RuntimeError):
                raise io_error() from None
            if default_root == workspace:
                selected = "default"
        if self.catalog is not None:
            try:
                catalog = load_project_catalog(self.catalog)
            except MigrationError:
                raise fail("invalid project catalog") from None
            if catalog is not None:
                for project in catalog:
                    if project["path"] == workspace:
                        if selected is not None:
                            raise fail(
                                "workspace matches multiple projects; resolve the mapping first"
                            )
                        selected = project["id"]
        if selected is None:
            raise fail(
                "register this workspace in the project catalog or configure session.shared_default_project"
            )
        return selected


def read_snapshot_file(path: Path) -> bytes | None:
    return read_private_file(path, MAX_STORE_BYTES, missing_ok=True)


def file_exists_following(path: Path) -> bool:
    try:
        os.stat(path)
        return True
    except FileNotFoundError:
        return False
    except OSError:
        raise io_error() from None


def read_server_project_bindings(directory: Path) -> dict[str, str | None]:
    raw = read_snapshot_file(directory / "session-projects.json")
    if raw is None:
        raise fail("shared project bindings are missing")
    if len(raw) > MAX_PROJECT_BINDINGS_BYTES:
        raise fail("shared project bindings are invalid")
    try:
        value = parse_document(raw, MAX_PROJECT_BINDINGS_BYTES)
    except MigrationError:
        raise fail("shared project bindings are invalid") from None
    if len(value) > MAX_SERVER_BINDINGS:
        raise fail("shared project bindings are invalid")
    result = {}
    for session, project in value.items():
        checked_id(session, "session")
        if project is None:
            result[session] = None
        elif isinstance(project, str):
            if (
                not project
                or utf8_len(project) > MAX_PROJECT_ID_BYTES
                or any(ord(char) < 32 or ord(char) == 127 for char in project)
            ):
                raise fail("shared project bindings are invalid")
            result[session] = project
        else:
            raise fail("shared project bindings are invalid")
    return result


def read_tui_bindings(path: Path) -> dict[str, str]:
    raw = read_snapshot_file(path)
    if raw is None:
        return {}
    if len(raw) > MAX_TUI_BINDINGS_BYTES:
        raise fail("TUI session project bindings are invalid")
    try:
        value = parse_document(raw, MAX_TUI_BINDINGS_BYTES)
        check_keys(value, ("revision", "sessions"))
    except MigrationError:
        raise fail("TUI session project bindings are invalid") from None
    if as_u64(value["revision"]) != 1:
        raise fail("TUI session project bindings revision is unsupported")
    entries = value["sessions"]
    if not isinstance(entries, dict) or len(entries) > MAX_TUI_BINDING_ENTRIES:
        raise fail("TUI session project bindings are invalid")
    result = {}
    for session, workspace in entries.items():
        checked_id(session, "session")
        if (
            not isinstance(workspace, str)
            or not workspace
            or utf8_len(workspace) > MAX_PATH_BYTES
            or "\0" in workspace
        ):
            raise fail("TUI session project bindings are invalid")
        result[session] = workspace
    return result


def read_legacy_session_index(path: Path) -> list[dict]:
    raw = read_snapshot_file(path)
    if raw is None:
        return []
    if len(raw) > 16 * 1024:
        raise fail("session index size limit is exceeded")
    try:
        root = parse_document(raw, 16 * 1024)
        check_keys(root, ("revision", "sessions"))
    except MigrationError:
        raise fail("session index is invalid") from None
    if as_u64(root["revision"]) != 1:
        raise fail("session index format revision is unsupported")
    sessions = root["sessions"]
    if not isinstance(sessions, list) or len(sessions) > MAX_SESSIONS:
        raise fail("session index is invalid")
    result = []
    seen = set()
    for item in sessions:
        try:
            check_keys(item, ("session", "logical_revision"))
        except MigrationError:
            raise fail("session index is invalid") from None
        session = checked_id(item["session"], "session")
        logical = as_u64(item["logical_revision"])
        if session in seen:
            raise fail("session index contains duplicate sessions")
        seen.add(session)
        result.append({"session": session, "logical_revision": logical})
    return result


def decode_snapshot(raw: bytes) -> tuple[list[dict], list[dict], list[dict], list[dict]]:
    try:
        root = parse_document(raw, MAX_STORE_BYTES)
        check_keys(
            root,
            ("revision", "sessions", "intents", "outcomes", "source_records"),
        )
    except MigrationError as exc:
        if "size" in str(exc):
            raise
        raise fail("session store is invalid") from None
    revision = as_u64(root["revision"])
    if revision not in (2, 3, 4, 5):
        raise fail("session store format revision is unsupported")
    sessions_raw = root["sessions"]
    intents_raw = root["intents"]
    outcomes_raw = root["outcomes"]
    sources_raw = root["source_records"]
    if (
        not isinstance(sessions_raw, list)
        or len(sessions_raw) > MAX_SESSIONS
        or not isinstance(intents_raw, list)
        or len(intents_raw) > MAX_INTENT_RECORDS
        or not isinstance(outcomes_raw, list)
        or len(outcomes_raw) > MAX_OUTCOME_RECORDS
        or not isinstance(sources_raw, list)
        or len(sources_raw) > MAX_SOURCE_RECORDS
    ):
        raise fail("session store record limit is exceeded")
    sessions = [parse_checkpoint(item) for item in sessions_raw]
    intents = [parse_intent(item) for item in intents_raw]
    outcomes = [parse_outcome(item) for item in outcomes_raw]
    sources = [parse_source_record(item) for item in sources_raw]
    session_ids = set()
    for checkpoint in sessions:
        if checkpoint["session"] in session_ids:
            raise fail("session store contains duplicate sessions")
        session_ids.add(checkpoint["session"])
    for records, label in ((intents, "intents"), (outcomes, "outcomes")):
        seen = set()
        for record in records:
            key = (record["run"], record["call"])
            if key in seen:
                raise fail(f"session store contains duplicate {label}")
            seen.add(key)
    seen_sources = set()
    last_sequence = {}
    for record in sources:
        key = (record["session"], record["sequence"])
        if key in seen_sources:
            raise fail("session store contains duplicate source sequence")
        seen_sources.add(key)
        expected = last_sequence.get(record["session"], 0) + 1
        if record["sequence"] != expected:
            raise fail("session store source sequence is invalid")
        last_sequence[record["session"]] = expected
    return sessions, intents, outcomes, sources


def merge_source(
    session_ids: set[str],
    records: list[dict],
    by_key: dict[tuple[str, int], dict],
    last: dict[str, int],
    record: dict,
) -> None:
    session = record["session"]
    if session not in session_ids:
        raise fail("source history session is not initialized")
    key = (session, record["sequence"])
    if key in by_key:
        if by_key[key] != record:
            raise fail("source record conflicts with existing sequence")
        return
    expected = last.get(session, 0) + 1
    if record["sequence"] != expected:
        raise fail("source record sequence is not contiguous")
    if len(records) >= MAX_SOURCE_RECORDS:
        raise fail("session source history is full; restart in a new session")
    records.append(record)
    by_key[key] = record
    last[session] = expected


def merge_evidence(records: list[dict], value: dict, limit: int, label: str) -> None:
    key = (value["run"], value["call"])
    for existing in records:
        if (existing["run"], existing["call"]) == key:
            if existing != value:
                raise fail(f"session store {label} conflicts with existing record")
            return
    if len(records) >= limit:
        raise fail("session operation history is full; restart in a new session")
    records.append(value)


def load_operations_from(
    path: Path,
    session_ids: set[str],
    intents: list[dict],
    outcomes: list[dict],
    sources: list[dict],
) -> None:
    raw = read_private_file(path, MAX_STORE_BYTES, missing_ok=True)
    if raw is None:
        return
    complete = raw.rfind(b"\n") + 1 if b"\n" in raw else 0
    try:
        text = raw[:complete].decode("utf-8")
    except UnicodeDecodeError:
        raise fail("session operation journal is invalid") from None
    source_by_key = {(item["session"], item["sequence"]): item for item in sources}
    source_last = {}
    for record in sources:
        source_last[record["session"]] = source_last.get(record["session"], 0) + 1
    for line in text.split("\n"):
        if line.endswith("\r"):
            line = line[:-1]
        if not line:
            continue
        try:
            value = parse_document(line.encode("utf-8"), MAX_STORE_BYTES)
            check_keys(value, ("revision", "kind", "record"))
        except MigrationError:
            raise fail("session operation journal is invalid") from None
        if as_u64(value["revision"]) != OPERATIONS_REVISION:
            raise fail("session operation journal revision is unsupported")
        kind = as_string(value["kind"])
        record = value["record"]
        if kind == "intent":
            merge_evidence(intents, parse_intent(record), MAX_INTENT_RECORDS, "intent")
        elif kind == "outcome":
            merge_evidence(outcomes, parse_outcome(record), MAX_OUTCOME_RECORDS, "outcome")
        elif kind == "source_batch":
            if not isinstance(record, list) or len(record) > MAX_SOURCE_RECORDS:
                raise fail("session operation journal is invalid")
            for item in record:
                merge_source(
                    session_ids,
                    sources,
                    source_by_key,
                    source_last,
                    parse_source_record(item),
                )
        else:
            raise fail("session operation journal is invalid")


def legacy_records(path: Path) -> tuple[list[dict], list[dict], list[dict], list[dict]]:
    if read_private_file(path, MAX_STORE_BYTES, missing_ok=True) is None:
        raise invalid()
    journal = operations_path(path)
    journal_raw = read_private_file(journal, MAX_STORE_BYTES, missing_ok=True)
    if journal_raw is not None and journal_raw and not journal_raw.endswith(b"\n"):
        raise fail("reconcile the incomplete legacy operation journal before migration")
    raw = read_snapshot_file(path)
    if raw is None:
        raise invalid()
    try:
        root = parse_document(raw, MAX_STORE_BYTES)
        revision = as_u64(root.get("revision")) if isinstance(root, dict) else None
    except MigrationError:
        raise fail("session store is invalid") from None
    if revision != SNAPSHOT_REVISION:
        raise fail("migration requires snapshot revision 5")
    sessions, intents, outcomes, sources = decode_snapshot(raw)
    load_operations_from(journal, {item["session"] for item in sessions}, intents, outcomes, sources)
    return sessions, intents, outcomes, sources


class History:
    def __init__(self, checkpoint: dict, project: str = ""):
        self.checkpoint = checkpoint
        self.project = project
        self.sources: list[dict] = []
        self.intents: list[dict] = []
        self.outcomes: list[dict] = []

    def events(self) -> list[tuple[str, list[dict] | dict]]:
        events: list[tuple[str, list[dict] | dict]] = []
        for source in self.sources:
            events.append(("source_batch", [source]))
        for intent in self.intents:
            events.append(("intent", intent))
        for outcome in self.outcomes:
            events.append(("outcome", outcome))
        return events

    def event_bytes(self) -> list[bytes]:
        result = []
        for kind, record in self.events():
            result.append(compact({"kind": kind, "record": record}) + b"\n")
        return result

    def compare(self, other: "History") -> None:
        if other.project != self.project:
            raise fail("conflicting legacy project bindings")
        common = 0
        for left, right in zip(self.sources, other.sources):
            if left != right:
                break
            common += 1
        identical = (
            self.sources == other.sources
            and self.intents == other.intents
            and self.outcomes == other.outcomes
            and self.checkpoint == other.checkpoint
        )
        relation = (
            "identical"
            if identical
            else "prefix"
            if common == min(len(self.sources), len(other.sources))
            else "divergent"
        )
        extra = sum(1 for item in other.intents if item not in self.intents)
        evidence = sum(1 for item in other.outcomes if item not in self.outcomes)
        print(
            f"{self.checkpoint['session']}: {relation}; desktop selected; "
            f"backup-only TUI sources={len(other.sources) - common}, "
            f"intents={extra}, outcomes={evidence}"
        )
        for intent in other.intents:
            outcome = next(
                (
                    item
                    for item in other.outcomes
                    if item["run"] == intent["run"] and item["call"] == intent["call"]
                ),
                None,
            )
            if (outcome is None or outcome["effect"] == "unknown" or outcome["evidence"] == "uncertain") and (
                intent not in self.intents
                or next(
                    (
                        item
                        for item in self.outcomes
                        if item["run"] == intent["run"] and item["call"] == intent["call"]
                    ),
                    None,
                )
                != outcome
            ):
                raise fail("desktop selection would hide unresolved TUI effects")


def split_records(records) -> dict[str, History]:
    sessions, intents, outcomes, sources = records
    histories = {item["session"]: History(item) for item in sessions}
    owners = {}
    for source in sources:
        old = owners.get(source["run"])
        if old is not None and old != source["session"]:
            raise fail("ambiguous legacy run ownership")
        owners[source["run"]] = source["session"]
        history = histories.get(source["session"])
        if history is None:
            raise invalid()
        history.sources.append(source)
    for intent in intents:
        owner = owners.get(intent["run"])
        if owner is None:
            raise fail("legacy intent has no owning run")
        history = histories.get(owner)
        if history is None:
            raise invalid()
        history.intents.append(intent)
    for outcome in outcomes:
        owner = owners.get(outcome["run"])
        if owner is None:
            raise fail("legacy outcome has no owning run")
        history = histories.get(owner)
        if history is None:
            raise invalid()
        if not pre_dispatch(outcome) and not any(
            item["run"] == outcome["run"] and item["call"] == outcome["call"]
            for item in history.intents
        ):
            raise fail("legacy outcome lacks intent")
        history.outcomes.append(outcome)
    return histories


def read_histories(
    tui: Path, app: Path, mapping: ProjectMapping
) -> tuple[dict[str, History], int, int]:
    if file_exists_following(tui / "session-pending.json") or file_exists_following(
        tui / "sessions" / "pending-body.json"
    ):
        raise fail("reconcile the unfinished legacy transaction before migration")
    snapshot = app / "session-store.json"
    if snapshot.exists():
        histories = split_records(legacy_records(snapshot))
        if histories:
            bindings = read_server_project_bindings(app)
            for session, history in histories.items():
                bound = bindings.pop(session, None)
                if bound is None:
                    raise fail("server session has no project mapping")
                history.project = project_id(bound)
    else:
        if file_exists_following(operations_path(snapshot)):
            raise invalid()
        histories = {}

    entries = read_legacy_session_index(tui / "session-index.json")
    paths = read_tui_bindings(tui / "tui-session-projects.json")
    bodies = tui / "sessions"
    try:
        bodies_info = os.lstat(bodies)
    except FileNotFoundError:
        bodies_info = None
    if bodies_info is not None:
        private_directory(bodies)
        expected = set()
        for row in entries:
            body = bodies / f"{row['session'].encode('utf-8').hex()}.json"
            expected.add(os.fsdecode(body))
            expected.add(os.fsdecode(operations_path(body)))
        try:
            actual = {os.path.join(os.fsdecode(bodies), name) for name in os.listdir(bodies)}
        except OSError:
            raise invalid() from None
        if any(item not in expected for item in actual):
            raise fail("unindexed legacy session file; reconcile before migration")
    duplicates = 0
    selected: dict[str, History] = {}
    for row in entries:
        session = row["session"]
        path = bodies / f"{session.encode('utf-8').hex()}.json"
        records = split_records(legacy_records(path))
        if len(records) != 1:
            raise invalid()
        current = records.get(session)
        if current is None:
            raise invalid()
        if current.checkpoint["logical_revision"] != row["logical_revision"]:
            raise invalid()
        workspace = paths.pop(session, None)
        if workspace is None:
            raise fail("TUI session has no workspace binding")
        current.project = mapping.resolve(workspace)
        preferred = histories.pop(session, None)
        if preferred is not None:
            duplicates += 1
            preferred.compare(current)
            selected[session] = preferred
        else:
            selected[session] = current
    for session, history in histories.items():
        selected[session] = history
    return selected, duplicates, len(entries)


def prompt_title(sources) -> str | None:
    for source in sources:
        item = source["item"]
        if item["kind"] not in ("user_text", "user_image", "user_images"):
            continue
        # Python's split() also treats U+001C..U+001F as whitespace; Rust does not.
        text = " ".join(re.findall(r"[\S\x1c-\x1f]+", item["text"]))
        if text:
            return text[:80] + ("…" if len(text) > 80 else "")
        if item["kind"] != "user_text" and not item["text"]:
            return "Image attachment"
    return None


def make_index(histories: dict[str, History]) -> bytes:
    epochs = len(histories)
    order = sorted(histories)
    chunks = [f'[{{"revision":{REVISION},"epoch":{epochs}}}\n'.encode("utf-8")]
    for number, session in enumerate(order, 1):
        history = histories[session]
        row = compact(
            {
                "session": session,
                "generation": number,
                "logical_revision": history.checkpoint["logical_revision"],
                "title": prompt_title(history.sources),
            }
        )
        chunks.append(b"," + row + b"\n")
    chunks.append(b"]\n")
    return b"".join(chunks)


def make_bindings(histories: dict[str, History]) -> bytes:
    order = sorted(histories)
    chunks = [b"{\n"]
    separator = ""
    for session in order:
        line = compact(session) + b":" + compact(histories[session].project)
        chunks.append(separator.encode("utf-8") + line + b"\n")
        separator = ","
    chunks.append(b"}\n")
    return b"".join(chunks)


def session_directory(root: Path, session: str) -> Path:
    return root / "sessions" / session.encode("utf-8").hex()


def build_v6_store(root: Path, histories: dict[str, History]) -> None:
    original_umask = os.umask(0o077)
    try:
        try:
            root.mkdir(mode=0o700)
        except OSError:
            raise fail("session store directory could not be created") from None
        private_directory(root)
        write_new_file(root / "session-store.lock", b"")
        write_new_file(root / "index.lock", b"")
        (root / "sessions").mkdir(mode=0o700)
        (root / "locks").mkdir(mode=0o700)
        private_directory(root / "sessions")
        private_directory(root / "locks")
        write_new_file(root / "session-index.json", make_index(histories))
        write_new_file(root / "session-projects.json", make_bindings(histories))
        created_at = int(time.time())
        order = sorted(histories)
        for number, session in enumerate(order, 1):
            history = histories[session]
            directory = root / "sessions" / session.encode("utf-8").hex()
            directory.mkdir(mode=0o700)
            private_directory(directory)
            write_new_file(root / "locks" / f"{session.encode('utf-8').hex()}.lock", b"")
            header = compact(
                {
                    "format": "nxa-session",
                    "revision": REVISION,
                    "session": session,
                    "generation": number,
                    "created_at": created_at,
                }
            )
            checkpoint_event = compact(
                {"kind": "checkpoint", "record": history.checkpoint}
            )
            events = b"\n".join(
                [header, checkpoint_event, *(item[:-1] for item in history.event_bytes())]
            ) + b"\n"
            write_new_file(directory / "events.jsonl", events)
        sync_tree(root)
        sync_directory(root.parent)
    finally:
        os.umask(original_umask)


def line_from(reader, limit: int) -> bytes | None:
    line = reader.readline(limit + 1)
    if not line:
        return None
    if len(line) > limit or not line.endswith(b"\n"):
        raise invalid()
    return line[:-1]


def validate_index(root: Path, *, allow_untitled=False) -> tuple[int, dict[str, dict]]:
    index_raw = read_private_file(root / "session-index.json", MAX_STORE_BYTES)
    bindings_raw = read_private_file(root / "session-projects.json", MAX_STORE_BYTES)
    if index_raw is None or bindings_raw is None:
        raise invalid()
    index_lines = index_raw.splitlines(keepends=True)
    binding_lines = bindings_raw.splitlines(keepends=True)
    if not index_lines or not binding_lines or binding_lines[0] != b"{\n":
        raise invalid()
    first = index_lines[0]
    if not first.startswith(b"[") or len(first) > 4096 or not first.endswith(b"\n"):
        raise invalid()
    header = parse_document(first[1:-1], 4096)
    check_keys(header, ("revision", "epoch"))
    if as_u64(header["revision"]) != REVISION:
        raise invalid()
    epoch = as_u64(header["epoch"])
    entries = {}
    previous = None
    index_pos = 1
    bind_pos = 1
    while index_pos < len(index_lines):
        row_line = index_lines[index_pos]
        index_pos += 1
        if len(row_line) > 4096:
            raise invalid()
        if bind_pos >= len(binding_lines):
            raise invalid()
        binding_line = binding_lines[bind_pos]
        bind_pos += 1
        if not binding_line.endswith(b"\n") or len(binding_line) > 4096:
            raise invalid()
        if row_line == b"]\n":
            if binding_line != b"}\n" or index_pos != len(index_lines) or bind_pos != len(binding_lines):
                raise invalid()
            return epoch, entries
        if not row_line.startswith(b",") or not row_line.endswith(b"\n"):
            raise invalid()
        data = parse_document(row_line[1:-1], 4096)
        keys = ("session", "generation", "logical_revision")
        if not allow_untitled or "title" in data:
            keys += ("title",)
        check_keys(data, keys)
        session = checked_id(data["session"], "session")
        pair = binding_line[len(b"," if previous is not None else b"") : -1]
        wrap = b"{" + pair + b"}"
        binding = parse_document(wrap, 4096)
        check_keys(binding, (session,))
        data["project"] = binding[session]
        entry = {
            "session": session,
            "generation": as_u64(data["generation"]),
            "logical_revision": as_u64(data["logical_revision"]),
            "project": project_id(data["project"]),
        }
        if "title" in data:
            title = data["title"]
            if title is not None and not 1 <= len(as_string(title)) <= 81:
                raise invalid()
            entry["title"] = title
        if entry["generation"] == 0 or entry["generation"] > epoch:
            raise invalid()
        if previous is not None and previous >= session:
            raise invalid()
        previous = session
        entries[session] = entry
    raise invalid()


def validate_log(path: Path, entry: dict) -> tuple[dict, list[tuple[str, object]]]:
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0))
    except OSError:
        raise invalid() from None
    info = os.fstat(fd)
    if (
        not stat.S_ISREG(info.st_mode)
        or info.st_mode & 0o077
        or info.st_nlink != 1
    ):
        os.close(fd)
        raise invalid()
    with os.fdopen(fd, "rb") as reader:
        first = line_from(reader, MAX_STORE_BYTES)
        if first is None:
            raise invalid()
        header = parse_document(first, MAX_STORE_BYTES)
        check_keys(header, ("format", "revision", "session", "generation", "created_at"))
        as_u64(header["created_at"])
        if (
            header["format"] != "nxa-session"
            or as_u64(header["revision"]) != REVISION
            or header["session"] != entry["session"]
            or as_u64(header["generation"]) != entry["generation"]
        ):
            raise invalid()
        second = line_from(reader, MAX_STORE_BYTES)
        if second is None:
            raise invalid()
        first_event = parse_document(second, MAX_STORE_BYTES)
        check_keys(first_event, ("kind", "record"))
        if first_event["kind"] != "checkpoint":
            raise invalid()
        checkpoint = parse_checkpoint(first_event["record"])
        if checkpoint["session"] != entry["session"]:
            raise invalid()
        current_checkpoint = checkpoint
        events: list[tuple[str, object]] = []
        operation_slots: dict[tuple[str, str], dict[str, object]] = {}
        sources_by_seq: dict[int, dict] = {}
        source_runs: set[str] = set()
        latest_run = None
        last_source = 0
        while True:
            line = line_from(reader, MAX_STORE_BYTES)
            if line is None:
                break
            value = parse_document(line, MAX_STORE_BYTES)
            check_keys(value, ("kind", "record"))
            kind = as_string(value["kind"])
            record = value["record"]
            if kind == "checkpoint":
                parsed = parse_checkpoint(record)
                if parsed == current_checkpoint:
                    continue
                if (
                    parsed["session"] != entry["session"]
                    or parsed["logical_revision"] <= current_checkpoint["logical_revision"]
                ):
                    raise fail("stale or conflicting session checkpoint")
                current_checkpoint = parsed
                events.append((kind, parsed))
            elif kind == "source_batch":
                if not isinstance(record, list) or not record:
                    raise invalid()
                last = last_source
                previous = None
                for item in record:
                    source = parse_source_record(item)
                    sequence = source["sequence"]
                    if (
                        source["session"] != entry["session"]
                        or (
                            source["item"]["kind"] == "assistant_call"
                            and source["item"]["run"] != source["run"]
                        )
                        or (previous is not None and previous + 1 != sequence)
                    ):
                        raise invalid()
                    previous = sequence
                    if sequence <= last_source:
                        if sources_by_seq.get(sequence) != source:
                            raise fail("conflicting source sequence")
                    elif last + 1 == sequence:
                        last = sequence
                    else:
                        raise fail("source sequence gap")
                    if sequence > last_source:
                        sources_by_seq[sequence] = source
                    source_runs.add(source["run"])
                last_record_run = parse_source_record(record[-1])["run"]
                if last != last_source:
                    last_source = last
                    latest_run = last_record_run
                events.append((kind, [parse_source_record(item) for item in record]))
            elif kind in ("intent", "outcome"):
                if kind == "intent":
                    parsed = parse_intent(record)
                    key = (parsed["run"], parsed["call"])
                    not_started = False
                else:
                    parsed = parse_outcome(record)
                    key = (parsed["run"], parsed["call"])
                    not_started = pre_dispatch(parsed)
                slots = operation_slots.get(key, {"intent": None, "outcome": None})
                if kind == "intent" and slots["intent"] is None and slots["outcome"] is not None:
                    raise invalid()
                if kind == "outcome" and slots["intent"] is None and not not_started:
                    raise fail("tool outcome has no intent in this session")
                slot_name = kind
                if slots[slot_name] is not None:
                    if slots[slot_name] != value:
                        raise fail("conflicting session operation")
                    continue
                if kind == "intent" or not_started:
                    if latest_run != key[0] and key[0] not in source_runs:
                        raise fail("tool intent has no owning run in this session")
                slots[slot_name] = value
                operation_slots[key] = slots
                events.append((kind, parsed))
            else:
                raise invalid()
        if entry["logical_revision"] != current_checkpoint["logical_revision"]:
            raise invalid()
        return checkpoint, events


def index_titles(root: Path, *, dry: bool) -> None:
    private_directory(root)
    with contextlib.ExitStack() as locks:
        if not dry:
            locks.enter_context(exclusive_file_lock(sibling(root, ".migration.lock"), create=True))
            locks.enter_context(exclusive_file_lock(root / "session-store.lock", create=False))
            locks.enter_context(exclusive_file_lock(root / "index.lock", create=False))
        if read_marker(sibling(root, ".migration.json")) is not None or os.path.lexists(root / "session-pending.json"):
            raise fail("finish pending session publication before indexing titles")
        private_directory(root / "sessions")
        epoch, entries = validate_index(root, allow_untitled=True)
        if all("title" in row for row in entries.values()):
            print("titles already indexed")
            return
        if any("title" in row for row in entries.values()):
            raise invalid()
        chunks = [b"[" + compact({"revision": REVISION, "epoch": as_u64(epoch + 1)}) + b"\n"]
        named = 0
        for session, row in entries.items():
            directory = session_directory(root, session)
            private_directory(directory)
            _, events = validate_log(directory / "events.jsonl", row)
            row["title"] = prompt_title(
                source for kind, batch in events if kind == "source_batch" for source in batch
            )
            named += row["title"] is not None
            del row["project"]
            line = b"," + compact(row) + b"\n"
            if len(line) > 4096:
                raise invalid()
            chunks.append(line)
        print(f"Titles: {named}/{len(entries)} sessions")
        if dry:
            return
        index = root / "session-index.json"
        backup = sibling(root, f".index-backup-{time.time_ns()}.json")
        write_new_file(backup, read_private_file(index, MAX_STORE_BYTES))
        sync_directory(root.parent)
        print(f"Index backup: {backup}")
        atomic_write(index, b"".join(chunks) + b"]\n")


def verify_store(root: Path, histories: dict[str, History]) -> None:
    epoch, entries = validate_index(root)
    if set(entries) != set(histories):
        raise invalid()
    sessions_dir = root / "sessions"
    locks_dir = root / "locks"
    private_directory(sessions_dir)
    private_directory(locks_dir)
    for session, history in histories.items():
        entry = entries[session]
        if (
            entry["project"] != history.project
            or entry["title"] != prompt_title(history.sources)
            or entry["logical_revision"] != history.checkpoint["logical_revision"]
            or entry["generation"] == 0
            or entry["generation"] > epoch
        ):
            raise invalid()
        directory = session_directory(root, session)
        private_directory(directory)
        checkpoint, events = validate_log(directory / "events.jsonl", entry)
        if checkpoint != history.checkpoint or events != history.events():
            raise invalid()
        if not (locks_dir / f"{session.encode('utf-8').hex()}.lock").is_file():
            raise invalid()


def is_unified(root: Path) -> bool:
    raw = read_private_file(root / "session-index.json", MAX_STORE_BYTES, missing_ok=True)
    return raw is not None and raw.startswith(b"[")


def output_summary(histories: dict[str, History], entry_count: int, duplicates: int) -> None:
    total = 0
    for session, history in histories.items():
        checkpoint_bytes = compact({"kind": "checkpoint", "record": history.checkpoint}) + b"\n"
        session_bytes = len(checkpoint_bytes) + sum(len(item) for item in history.event_bytes())
        total += session_bytes
        warning = " (at least 256 MiB)" if session_bytes >= WARNING_BYTES else ""
        print(f"{session} -> {history.project}{warning}")
    print(
        f"sessions={len(histories)} duplicates={duplicates} "
        f"TUI-only={entry_count - duplicates} estimated record bytes={total}"
    )


def visit(
    tui: Path,
    app: Path,
    mapping: ProjectMapping,
    *,
    verify_root: Path | None = None,
    write_root: Path | None = None,
    print_plan: bool = True,
) -> dict[str, History]:
    histories, duplicates, entry_count = read_histories(tui, app, mapping)
    if write_root is not None:
        build_v6_store(write_root, histories)
    if verify_root is not None:
        verify_store(verify_root, histories)
    if print_plan:
        output_summary(histories, entry_count, duplicates)
    return histories


def desktop_path(root: Path) -> Path:
    parent = root.parent
    candidate = parent / "desktop" / "sessions"
    if root == parent / "desktop" or root.parts[-2:] == ("desktop", "sessions"):
        raise fail("legacy session roots overlap")
    if file_exists_following(candidate):
        desktop_parent = parent / "desktop"
        if desktop_parent.is_symlink():
            raise fail("legacy session roots overlap")
        try:
            if candidate.resolve(strict=True).is_relative_to(root):
                raise fail("legacy session roots overlap")
        except OSError:
            raise fail("legacy session roots overlap") from None
    return candidate


def config_default_path() -> Path | None:
    xdg = os.environ.get("XDG_CONFIG_HOME", "")
    if xdg:
        return Path(xdg) / "nxa" / "config.json"
    home = os.environ.get("HOME", "")
    if home:
        return Path(home) / ".config" / "nxa" / "config.json"
    return None


def default_data_dir() -> Path:
    home = os.environ.get("HOME", "")
    if not home or not os.path.isabs(home):
        raise fail("the default macOS session store location is unavailable")
    return Path(home) / "Library" / "Application Support" / "nxa" / "sessions"


def build_mapping(root: Path, custom: bool) -> ProjectMapping:
    if custom:
        return ProjectMapping(root.with_name("projects.json"), None)
    preferences = load_tui_preferences()
    config_path = config_default_path()
    catalog = config_path.with_name("projects.json") if config_path is not None else None
    default_root = (
        Path(preferences["shared_default_project"])
        if "shared_default_project" in preferences
        else None
    )
    return ProjectMapping(catalog, default_root)


def read_marker(path: Path) -> bytes | None:
    raw = read_private_file(path, MAX_STORE_BYTES, missing_ok=True)
    if raw is None:
        return None
    return raw


def parse_marker(raw: bytes, root: Path) -> tuple[int, int | None, int]:
    data = parse_document(raw, MAX_STORE_BYTES)
    check_keys(data, ("nonce", "old", "new", "target"))
    if data["target"] != str(root):
        raise invalid()
    nonce = as_u64(data["nonce"])
    old = None if data["old"] is None else as_u64(data["old"])
    new = as_u64(data["new"])
    return nonce, old, new


def migrate(
    root: Path,
    mapping: ProjectMapping,
    *,
    dry: bool,
) -> None:
    if os.path.dirname(str(root)) in ("", None):
        raise invalid()
    parent = root.parent
    app = desktop_path(root)
    marker_path = sibling(root, ".migration.json")
    lock_path = sibling(root, ".migration.lock")
    with contextlib.ExitStack() as locks:
        if not dry:
            if not parent.exists():
                prepare_private_directory(parent, recursive=True)
            locks.enter_context(exclusive_file_lock(lock_path, create=True))
        pending_raw = read_marker(marker_path)
        current = identity(root)
        if pending_raw is None and is_unified(root):
            validate_index(root)
            print("already migrated")
            return
        if pending_raw is not None:
            nonce, old, new = parse_marker(pending_raw, root)
        else:
            nonce = int(time.time())
            old = current
            new = None
        backup = sibling(root, f".backup-{nonce}")
        stage = sibling(root, f".staging-{nonce}")
        original = root if current == old and old is not None else backup
        if (
            (new is not None and (new == old or new == 0))
            or old == 0
            or identity(original) != old
            or (new is not None and current == new and identity(stage) is not None)
            or (current is not None and current != old and current != new)
            or (original == root and identity(backup) is not None)
            or (new is not None and current != new and identity(stage) != new)
        ):
            raise fail("ambiguous migration state; inspect backup, staging and target")
        inputs = [original]
        if app == original or app.is_relative_to(backup) or app.is_relative_to(stage):
            raise fail("legacy session roots overlap")
        inputs.append(app)
        if not dry:
            for path in sorted(inputs, key=lambda item: os.fsencode(str(item))):
                if identity(path) is not None:
                    locks.enter_context(
                        exclusive_file_lock(path / "session-store.lock", create=True)
                    )
        if old is None and not file_exists_following(app / "session-store.json"):
            raise fail("no legacy session store found")
        if old is not None:
            entries = os.listdir(original)
            allowed = {
                "session-store.lock",
                "sessions",
                "session-index.json",
                "tui-session-projects.json",
                "session-pending.json",
            }
            if any(name not in allowed for name in entries):
                raise fail(
                    "unrecognized file in legacy directory; reconcile before migration"
                )
        if dry:
            visit(original, app, mapping, print_plan=True)
            return
        # Preview must print the selection lines before the actual staging pass.
        visit(original, app, mapping, print_plan=True)
        if old is not None:
            print(f"Legacy backup: {backup}")
        if new is None:
            visit(original, app, mapping, write_root=stage, print_plan=False)
            visit(original, app, mapping, verify_root=stage, print_plan=False)
            sync_tree(stage)
            sync_directory(parent)
            new_identity = identity(stage)
            if new_identity is None:
                raise invalid()
            marker = compact(
                {
                    "target": str(root),
                    "nonce": nonce,
                    "old": old,
                    "new": new_identity,
                }
            )
            atomic_write(marker_path, marker)
        elif current != new:
            visit(original, app, mapping, verify_root=stage, print_plan=False)
        if new is None or current != new:
            if original == root:
                rename_noreplace(root, backup)
            rename_noreplace(stage, root)
        visit(backup, app, mapping, verify_root=root, print_plan=False)
        try:
            os.unlink(marker_path)
        except OSError:
            raise fail("migration marker could not be removed; inspect target and retry") from None
        sync_directory(parent)
        print(f"verified {root}")


def usage(stream=sys.stderr) -> None:
    print(
        "Usage: migrate-macos-sessions.py [--from legacy-v5 | --index-titles] [--dry-run | --yes] [--store DIR]\n"
        "Migrate macOS revision-5 desktop/TUI snapshots to revision 6.\n"
        "\n"
        "  --from legacy-v5  Explicitly identify the source format (only supported value)\n"
        "  --index-titles    Back up and update a pre-title revision-6 index only\n"
        "  --store DIR       Use DIR as the TUI root and destination\n"
        "  --dry-run         Print the selection plan without modifying files\n"
        "  --yes             Apply without the interactive confirmation\n"
        "  -h, --help        Show this help",
        file=stream,
    )


def confirm() -> bool:
    if not sys.stdin.isatty():
        return False
    print("Confirm migration. Type yes:", file=sys.stderr)
    try:
        return sys.stdin.readline().strip() == "yes"
    except OSError:
        return False


def main(argv: list[str]) -> int:
    if sys.platform != "darwin":
        print("migrate-macos-sessions: this script supports macOS only", file=sys.stderr)
        return 1
    os.umask(0o077)
    store = None
    from_value = False
    titles = False
    dry = False
    yes = False
    args = iter(argv)
    try:
        while True:
            try:
                arg = next(args)
            except StopIteration:
                break
            if arg in ("-h", "--help"):
                usage(sys.stdout)
                return 0
            if arg == "--dry-run":
                if yes or dry:
                    raise ValueError
                dry = True
            elif arg == "--yes":
                if dry or yes:
                    raise ValueError
                yes = True
            elif arg == "--store":
                if store is not None:
                    raise ValueError
                store = next(args)
                if not store:
                    raise ValueError
            elif arg == "--index-titles":
                if titles or from_value:
                    raise ValueError
                titles = True
            elif arg == "--from":
                if titles or from_value or next(args) != LEGACY_SOURCE:
                    raise ValueError
                from_value = True
            else:
                raise ValueError
    except (StopIteration, ValueError):
        usage()
        return 2
    if not dry and not yes and not sys.stdin.isatty():
        usage()
        return 2
    try:
        custom = store is not None
        root = Path(os.path.abspath(store)) if store else default_data_dir()
        if str(root) == "/":
            raise invalid()
        if titles:
            if not yes:
                index_titles(root, dry=True)
                if dry:
                    return 0
                print(f"Back up and update the session index in {root}?", file=sys.stderr)
                if not confirm():
                    return 1
            index_titles(root, dry=False)
            return 0
        mapping = build_mapping(root, custom)
        if dry:
            migrate(root, mapping, dry=True)
            return 0
        if not yes:
            migrate(root, mapping, dry=True)
            print(
                f"Close both clients. Migrate {root} and back up old TUI history?",
                file=sys.stderr,
            )
            if not confirm():
                return 1
        migrate(root, mapping, dry=False)
        return 0
    except MigrationError as error:
        print(f"migrate-macos-sessions: {error}", file=sys.stderr)
        return 1
    except OSError:
        print("migrate-macos-sessions: session storage I/O failed; inspect state and retry", file=sys.stderr)
        return 1
    except Exception:
        # Never print tracebacks containing private paths or record contents.
        print("migrate-macos-sessions: migration failed; inspect backup and staging", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
