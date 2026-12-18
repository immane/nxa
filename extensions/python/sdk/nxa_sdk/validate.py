"""Strict runtime validator for the closed revision-1 extension schema."""
from __future__ import annotations

import json
import math
from typing import Any

from .protocol_schema import DEFINITIONS, SCHEMA_VERSION


class SchemaError(ValueError):
    """A protocol value does not satisfy the closed schema."""

    code = "invalid"


MAX_SAFE_INTEGER = 9_007_199_254_740_991
MAX_EVENT_BYTES = 131_072
MAX_PROTOCOL_FRAME_BYTES = 1_048_576


def valid(condition: object) -> None:
    if not condition:
        raise SchemaError("invalid protocol value")


def _is_int(value: object) -> bool:
    return type(value) is int


def _is_safe_integer(value: object) -> bool:
    return _is_int(value) and -MAX_SAFE_INTEGER <= value <= MAX_SAFE_INTEGER


def _is_number(value: object) -> bool:
    return (type(value) is int or type(value) is float) and math.isfinite(value)


def _json_equal(value: object, expected: object) -> bool:
    if type(value) is not type(expected):
        return False
    return value == expected


def _duplicate_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def _reject_constant(value: str) -> None:
    raise ValueError(f"invalid JSON constant: {value}")


def parse_json_strict(text: str) -> Any:
    """Parse JSON while rejecting duplicate object keys and non-finite constants."""
    return json.loads(
        text,
        object_pairs_hook=_duplicate_pairs,
        parse_constant=_reject_constant,
    )


def validate_schema(schema: dict[str, Any], value: object) -> None:
    if "$ref" in schema:
        name = str(schema["$ref"]).replace("#/definitions/", "")
        target = DEFINITIONS.get(name)
        valid(target is not None)
        validate_schema(target, value)
        if name in ("Snapshot", "StdioSnapshot"):
            validate_snapshot_semantics(value)
        return

    if "enum" in schema:
        valid(any(_json_equal(value, item) for item in schema["enum"]))
        return

    if "oneOf" in schema:
        matches = 0
        for branch in schema["oneOf"]:
            try:
                validate_schema(branch, value)
                matches += 1
            except SchemaError:
                pass
        valid(matches == 1)
        return

    schema_type = schema.get("type")
    types = [schema_type] if isinstance(schema_type, str) else (schema_type or [])

    def matches_type(kind: str) -> bool:
        if kind == "null":
            return value is None
        if kind == "boolean":
            return type(value) is bool
        if kind == "string":
            return isinstance(value, str)
        if kind == "integer":
            return _is_safe_integer(value)
        if kind == "number":
            return _is_number(value)
        if kind == "array":
            return isinstance(value, list)
        if kind == "object":
            return isinstance(value, dict)
        return False

    valid(any(matches_type(kind) for kind in types))

    if "array" in types and isinstance(value, list) and "items" in schema:
        for item in value:
            validate_schema(schema["items"], item)

    if "object" in types and isinstance(value, dict):
        properties = schema.get("properties", {})
        for key in schema.get("required", []):
            valid(key in value)
        for key, child_value in value.items():
            if key in properties:
                validate_schema(properties[key], child_value)
            else:
                valid(schema.get("additionalProperties") is not False)


def validate_definition(name: str, value: object) -> object:
    valid(
        name in DEFINITIONS
        and name[:1].isupper()
        and name.isalnum()
        and name.isascii()
    )
    validate_schema({"$ref": f"#/definitions/{name}"}, value)
    return value


def validate_discovery(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/Discovery"}, value)
    discovery = value  # type: ignore[assignment]
    protocol = discovery["protocol"]
    valid(protocol["min"] <= 1 <= protocol["max"])
    return discovery  # type: ignore[return-value]


def validate_create_request(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/CreateRequest"}, value)
    return value  # type: ignore[return-value]


def validate_create_response(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/CreateResponse"}, value)
    return value  # type: ignore[return-value]


def validate_submit_request(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/SubmitRequest"}, value)
    return value  # type: ignore[return-value]


def validate_submit_response(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/SubmitResponse"}, value)
    return value  # type: ignore[return-value]


def validate_snapshot_semantics(value: object) -> None:
    valid(isinstance(value, dict))
    lifecycle = value.get("lifecycle")
    if lifecycle == "active":
        valid(value.get("outcome") is None)
    else:
        valid(
            value.get("outcome") is not None
            and value.get("last_sequence") is not None
        )


def validate_snapshot(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/Snapshot"}, value)
    return value  # type: ignore[return-value]


def validate_grant_error(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/GrantError"}, value)
    return value  # type: ignore[return-value]


def validate_cancel_request(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/CancelRequest"}, value)
    return value  # type: ignore[return-value]


def validate_cancel_response(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/CancelResponse"}, value)
    return value  # type: ignore[return-value]


def validate_projected_event(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/ProjectedEvent"}, value)
    event = value  # type: ignore[assignment]
    kind = event["kind"]
    detail = event["detail"]
    valid(event.get("terminal") is (kind == "run.finished"))

    def nonnegative(item: object) -> bool:
        return _is_safe_integer(item) and item >= 0

    if kind == "run.started":
        valid(isinstance(detail.get("request"), str) and detail["request"] != "")
    elif kind == "usage.updated":
        for key in ("input", "output", "cache_read", "cache_write"):
            valid(
                key in detail
                and (detail[key] is None or nonnegative(detail[key]))
            )
        valid(detail.get("finality") in ("provisional", "final"))
    elif kind == "context.reduced":
        valid(
            detail.get("method")
            in (
                "bounded-history",
                "combined",
                "initial-history-omission",
                "summarize",
                "truncate",
                "summary-failed",
            )
        )
        for key in (
            "removed_items",
            "retained_items",
            "item_limit",
            "retained_bytes",
            "byte_limit",
        ):
            valid(key in detail and nonnegative(detail[key]))
    elif kind == "approval.required":
        valid(detail.get("pending") is True)
    elif kind == "run.finished":
        valid(
            detail.get("outcome")
            in ("completed", "failed", "refused", "cancelled", "limit-reached")
        )
        valid(detail.get("persistence") in ("ephemeral", "saved", "save-failed"))
        valid(
            "error" in detail
            and (detail["error"] is None or isinstance(detail["error"], str))
        )
    return event  # type: ignore[return-value]


def validate_queue_request(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/QueueRequest"}, value)
    return value  # type: ignore[return-value]


def validate_queue_response(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/QueueResponse"}, value)
    return value  # type: ignore[return-value]


def validate_steer_request(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/SteerRequest"}, value)
    return value  # type: ignore[return-value]


def validate_steer_response(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/SteerResponse"}, value)
    return value  # type: ignore[return-value]


def validate_restore_request(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/RestoreRequest"}, value)
    return value  # type: ignore[return-value]


def validate_restore_response(value: object) -> dict[str, Any]:
    validate_schema({"$ref": "#/definitions/RestoreResponse"}, value)
    return value  # type: ignore[return-value]


__all__ = [
    "SCHEMA_VERSION",
    "MAX_EVENT_BYTES",
    "MAX_PROTOCOL_FRAME_BYTES",
    "SchemaError",
    "parse_json_strict",
    "valid",
    "validate_cancel_request",
    "validate_cancel_response",
    "validate_create_request",
    "validate_create_response",
    "validate_definition",
    "validate_discovery",
    "validate_grant_error",
    "validate_projected_event",
    "validate_queue_request",
    "validate_queue_response",
    "validate_restore_request",
    "validate_restore_response",
    "validate_schema",
    "validate_snapshot",
    "validate_snapshot_semantics",
    "validate_steer_request",
    "validate_steer_response",
    "validate_submit_request",
    "validate_submit_response",
]
