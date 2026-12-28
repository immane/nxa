"""Experimental single-session, text-only profile of contract 07.

Pure protocol helpers with no process or HTTP dependencies. Never expose raw
frames to a policy; callers only see the typed observations and final result.
"""
from __future__ import annotations

from dataclasses import dataclass
import re
from typing import Any, Callable, Literal, TypeAlias

Frame: TypeAlias = dict[str, Any]
Outcome: TypeAlias = Literal[
    "completed", "failed", "refused", "cancelled", "limit-reached"
]

IDENTIFIER = re.compile(r"^[a-zA-Z0-9_-]{1,64}$")
MAX_SAFE_INTEGER = 9_007_199_254_740_991
MAX_FRAME_BYTES = 1_048_576
MAX_EVENT_COUNT = 4_096
MAX_TEXT_UNITS = 8_192
MAX_PENDING_OBSERVATIONS = 128
MAX_INPUT_BYTES = 65_536


@dataclass(frozen=True)
class Observation:
    type: str
    run: str
    tokens: int | None = None
    outcome: str | None = None


@dataclass(frozen=True)
class RunResult:
    run: str
    outcome: Outcome
    text: str
    tokens: int | None
    seq: int


class ControlError(Exception):
    """Safe client-side control error with a closed error code."""

    def __init__(self, code: str):
        super().__init__(code)
        self.code = code


def check(condition: object) -> None:
    if not condition:
        raise ControlError("protocol")


def _is_int(value: object) -> bool:
    return type(value) is int


def _is_safe_integer(value: object) -> bool:
    return _is_int(value) and -MAX_SAFE_INTEGER <= value <= MAX_SAFE_INTEGER


def _utf16_units(value: str) -> int:
    return len(value.encode("utf-16-le")) // 2


def object_value(value: object) -> Frame:
    check(isinstance(value, dict))
    return value  # type: ignore[return-value]


def identifier(value: object) -> str:
    check(isinstance(value, str) and IDENTIFIER.fullmatch(value) is not None)
    return value


def ready(frame: Frame, root: str) -> None:
    protocol = frame.get("protocol")
    check(frame.get("kind") == "ready" and _is_int(protocol) and protocol == 1)
    workspace = object_value(frame.get("workspace"))
    check(workspace.get("root") == root and workspace.get("execution") == "local")
    features = frame.get("capabilities")
    check(isinstance(features, list) and all(isinstance(f, str) for f in features))
    required = ["sessions", "submit", "submit-read-only", "cancel", "snapshot"]
    if not all(feature in features for feature in required):
        raise ControlError("unsupported")
    limits = object_value(frame.get("limits"))
    check(_is_int(limits.get("max_frame_bytes")) and limits.get("max_frame_bytes") == MAX_FRAME_BYTES)


def confirm(frame: Frame, session: str, result: RunResult) -> None:
    check(
        frame.get("kind") == "reply"
        and frame.get("id") == "snapshot"
        and frame.get("reply") == "accepted"
    )
    snapshot = object_value(frame.get("result"))
    check(
        snapshot.get("session") == session
        and snapshot.get("run") == result.run
        and snapshot.get("lifecycle") == "finalized"
        and snapshot.get("outcome") == result.outcome
        and snapshot.get("last_sequence") == result.seq
        and snapshot.get("content_truncated") is False
        and isinstance(snapshot.get("pending_approvals"), list)
        and not snapshot["pending_approvals"]
        and isinstance(snapshot.get("known_outcomes"), list)
        and not snapshot["known_outcomes"]
    )


def accepted(frame: Frame, request_id: str, model: str) -> Frame:
    check(frame.get("kind") == "reply" and frame.get("id") == request_id)
    if frame.get("reply") != "accepted":
        raise ControlError("rejected")
    result = object_value(frame.get("result"))
    check(result.get("model") == model)
    return result


def collect(
    next_frame: Callable[[], Frame],
    session: str,
    model: str,
    request: str,
    observe: Callable[[Observation], None] | None = None,
) -> RunResult:
    """Collect one validated task result from a v1 stdio stream.

    Runtime data can be dropped before sequence allocation. Even a contiguous
    stream therefore requires the final snapshot before text is usable.
    """
    callback = observe or (lambda _event: None)
    run: str | None = None
    adopted = False
    sequence = 0
    turn: str | None = None
    validated = False
    text = ""
    tokens: int | None = None
    finished: RunResult | None = None
    pending: list[Observation] = []

    def publish(event: Observation) -> None:
        nonlocal pending
        if adopted:
            callback(event)
        elif len(pending) < MAX_PENDING_OBSERVATIONS:
            pending.append(event)
        else:
            raise ControlError("limit")

    while not adopted or finished is None:
        frame = next_frame()
        kind = frame.get("kind")
        if kind == "reply":
            check(not adopted)
            result = accepted(frame, request, model)
            current = identifier(result.get("run"))
            check(run is None or current == run)
            run = current
            adopted = True
            for event in pending:
                callback(event)
            pending = []
            continue
        check(finished is None and kind == "event" and frame.get("session") == session)
        if run is None:
            run = identifier(frame.get("run"))
        seq = frame.get("seq")
        check(frame.get("run") == run and _is_int(seq) and seq == sequence)
        payload = object_value(frame.get("payload"))
        event_type = payload.get("type")
        check((sequence == 0) == (event_type == "run-started"))
        sequence += 1
        if sequence > MAX_EVENT_COUNT:
            raise ControlError("limit")
        if event_type == "run-started":
            check(payload.get("request") == request)
            publish(Observation("run-started", run))
        elif event_type == "context-reduced":
            publish(Observation("context-reduced", run))
        elif event_type == "model-request-started":
            check(turn is None and payload.get("purpose") == "task")
            turn = identifier(payload.get("turn"))
        elif event_type == "model-request-finished":
            check(turn is not None and payload.get("turn") == turn and not validated)
            validated = payload.get("response_validated") is True
        elif event_type == "assistant-text":
            value = payload.get("text")
            check(
                turn is not None
                and payload.get("turn") == turn
                and isinstance(value, str)
            )
            if _utf16_units(text) + _utf16_units(value) > MAX_TEXT_UNITS:
                raise ControlError("limit")
            text += value
        elif event_type == "usage":
            finality = payload.get("finality")
            check(finality in ("Provisional", "Final"))
            if finality == "Final":
                input_tokens = payload.get("input")
                output_tokens = payload.get("output")
                if (
                    _is_safe_integer(input_tokens)
                    and _is_safe_integer(output_tokens)
                    and input_tokens >= 0
                    and output_tokens >= 0
                    and _is_safe_integer(input_tokens + output_tokens)
                ):
                    tokens = input_tokens + output_tokens
                else:
                    tokens = None
                publish(Observation("usage", run, tokens=tokens))
        elif event_type == "run-finished":
            outcome = payload.get("outcome")
            check(
                outcome
                in ("completed", "failed", "refused", "cancelled", "limit-reached")
            )
            check(
                payload.get("persistence") == "Ephemeral"
                and payload.get("persistence_error") is None
            )
            check(outcome != "completed" or (validated and payload.get("error") is None))
            finished = RunResult(
                run=run,
                outcome=outcome,  # type: ignore[arg-type]
                text=text if outcome == "completed" else "",
                tokens=tokens,
                seq=sequence - 1,
            )
            publish(Observation("run-finished", run, outcome=outcome))
        else:
            # Includes approvals, tool activity, reasoning and unknown events.
            raise ControlError("unsupported")
    return finished
