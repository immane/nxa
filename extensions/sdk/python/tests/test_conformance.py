from __future__ import annotations

import json
from pathlib import Path
import subprocess
import sys
import unittest

from nxa_sdk import (
    SCHEMA_VERSION,
    SchemaError,
    parse_json_strict,
    validate_definition,
    validate_discovery,
    validate_schema,
    validate_snapshot,
)
from nxa_sdk.protocol_schema import DEFINITIONS

EXTENSIONS = Path(__file__).resolve().parents[3]
REPO = EXTENSIONS.parent


class ConformanceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.schema = json.loads((EXTENSIONS / "protocol" / "v1.schema.json").read_text())
        cls.conformance = json.loads(
            (EXTENSIONS / "protocol" / "fixtures" / "v1-conformance.json").read_text()
        )

    def test_generated_schema_snapshot_matches_canonical_schema(self) -> None:
        self.assertEqual(self.schema["version"], 1)
        self.assertEqual(SCHEMA_VERSION, self.schema["version"])
        self.assertEqual(DEFINITIONS, self.schema["definitions"])
        subprocess.run(
            [
                sys.executable,
                "-B",
                str(EXTENSIONS / "sdk" / "python" / "scripts" / "generate_schema.py"),
                "--check",
            ],
            cwd=REPO,
            check=True,
        )

    def test_accepted_rejected_and_wire_fixtures(self) -> None:
        self.assertEqual(self.schema["$id"], "https://nxa.local/protocol/extensions/v1")
        self.assertEqual(self.conformance["version"], 1)
        self.assertGreaterEqual(len(self.conformance["cases"]), 10)
        self.assertGreaterEqual(len(self.conformance["rejected"]), 8)
        for entry in self.conformance["cases"]:
            with self.subTest(case=entry["name"]):
                validate_definition(entry["definition"], entry["value"])
        for entry in self.conformance["rejected"]:
            with self.subTest(case=entry["name"]):
                with self.assertRaises(SchemaError):
                    validate_definition(entry["definition"], entry["value"])
        self.assertGreaterEqual(len(self.conformance["wireFixtures"]), 15)
        for entry in self.conformance["wireFixtures"]:
            with self.subTest(case=entry["name"]):
                fixture = json.loads(
                    (
                        REPO
                        / "crates"
                        / "nxa-wire"
                        / "tests"
                        / "fixtures"
                        / f"{entry['fixture']}.json"
                    ).read_text()
                )
                validate_definition(entry["definition"], fixture)

    def test_sdk_does_not_depend_on_applications(self) -> None:
        sdk = EXTENSIONS / "sdk" / "python" / "sdk" / "nxa_sdk"
        for path in sorted(sdk.glob("*.py")):
            with self.subTest(module=path.name):
                self.assertNotIn("extensions/apps", path.read_text(encoding="utf-8"))

    def test_raw_malformed_and_semantic_checks_fail_closed(self) -> None:
        for entry in self.conformance["rawMalformed"]:
            with self.subTest(case=entry["name"]):
                try:
                    value = parse_json_strict(entry["text"])
                except ValueError:
                    continue
                with self.assertRaises(SchemaError):
                    validate_definition("GrantError", value)
        discovery = next(
            entry["value"]
            for entry in self.conformance["cases"]
            if entry["name"] == "discovery"
        )
        with self.assertRaises(SchemaError):
            validate_discovery({**discovery, "protocol": {"min": 2, "max": 2}})
        with self.assertRaises(SchemaError):
            validate_discovery({**discovery, "protocol": {"min": 0, "max": 0}})
        validate_discovery({**discovery, "protocol": {"min": 0, "max": 1}})
        validate_discovery({**discovery, "protocol": {"min": 1, "max": 2}})
        snapshot = next(
            entry["value"]
            for entry in self.conformance["cases"]
            if entry["name"] == "snapshot-active"
        )
        with self.assertRaises(SchemaError):
            validate_snapshot({**snapshot, "outcome": "completed"})
        with self.assertRaises(SchemaError):
            validate_snapshot({**snapshot, "lifecycle": "finalized"})
        finalized = next(
            entry["value"]
            for entry in self.conformance["cases"]
            if entry["name"] == "snapshot-finalized"
        )
        with self.assertRaises(SchemaError):
            validate_snapshot({**finalized, "last_sequence": None})
        nullable_array = {"type": ["array", "null"], "items": {"type": "string"}}
        validate_schema(nullable_array, None)
        with self.assertRaises(SchemaError):
            validate_schema(nullable_array, ["ok", 7])
        with self.assertRaises(ValueError):
            parse_json_strict('{"error":"a","error":"b"}')


if __name__ == "__main__":
    unittest.main()
