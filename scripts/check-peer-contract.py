#!/usr/bin/env python3
"""Validate peer v2 draft fixtures offline, without starting a runtime."""

import json
from pathlib import Path

from jsonschema import Draft202012Validator


PROTOCOL = Path(__file__).resolve().parents[1] / "extensions" / "protocol"


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON key")
    return result


def load(path):
    return json.loads((PROTOCOL / path).read_text(encoding="utf-8"), object_pairs_hook=unique_object)


def negotiate(hello, binding):
    required = set(hello["required"])
    if required.intersection(hello["optional"]):
        return "invalid-hello"
    if binding["revision"] not in hello["revisions"]:
        return "unsupported-revision"
    if required.difference(binding["supported"]):
        return "unsupported-capability"
    if required.difference(binding["granted"]):
        return "not-granted"
    return "ready"


def accepts(hello, ready):
    required = set(hello["required"])
    optional = set(hello["optional"])
    return (
        required.isdisjoint(optional)
        and ready["revision"] in hello["revisions"]
        and required <= set(ready["granted"]) <= set(ready["supported"]) <= (required | optional)
    )


def main():
    schema = load("peer-v2.schema.json")
    Draft202012Validator.check_schema(schema)
    bootstrap = Draft202012Validator(schema)
    validators = {
        name: Draft202012Validator({"$defs": schema["$defs"], "$ref": f"#/$defs/{name}"})
        for name in schema["$defs"]
    }
    fixtures = load("fixtures/peer-v2.json")
    cases = fixtures["cases"]
    for i, case in enumerate(cases):
        validator = validators[case["definition"]]
        if validator.is_valid(case["value"]) != case["valid"]:
            raise ValueError(f"cases[{i}] disagrees with {case['definition']}")
        handshake = case["definition"] in ("Hello", "Ready", "Refused")
        if bootstrap.is_valid(case["value"]) != (handshake and case["valid"]):
            raise ValueError(f"cases[{i}] has incorrect bootstrap eligibility")

    offer, binding = cases[0]["value"], cases[1]["value"]
    for i, row in enumerate(fixtures["negotiation"]):
        hello = {key: value for key, value in row.items() if key != "expect"}
        hello.update(v=2, kind="hello")
        validators["Hello"].validate(hello)
        if negotiate(hello, binding) != row["expect"]:
            raise ValueError(f"negotiation[{i}] has the wrong disposition")

    for i, row in enumerate(fixtures["ready_checks"]):
        hello = {**offer, **row["hello"]}
        ready = {**binding, **row["ready"]}
        validators["Hello"].validate(hello)
        validators["Ready"].validate(ready)
        if accepts(hello, ready) != row["valid"]:
            raise ValueError(f"ready_checks[{i}] disagrees with the offer")

    print("Peer v2 contract: PASS", {name: len(rows) for name, rows in fixtures.items()})


if __name__ == "__main__":
    main()
