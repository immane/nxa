#!/usr/bin/env python3
"""Development-only protocol schema snapshot generator for the Python SDK.

The generated module is committed. The standard NXA distribution never runs or
bundles this script; run it from the repository root after schema changes.
"""
from __future__ import annotations

import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[3]
SCHEMA_PATH = ROOT / "protocol" / "v1.schema.json"
OUTPUT_PATH = Path(__file__).resolve().parents[1] / "sdk" / "nxa_sdk" / "protocol_schema.py"


def generate() -> str:
    schema = json.loads(SCHEMA_PATH.read_text(encoding="utf-8"))
    if schema.get("version") != 1 or not isinstance(schema.get("definitions"), dict):
        raise SystemExit("unsupported schema")
    definitions = schema["definitions"]
    lines = [
        "# Generated from ../../../../protocol/v1.schema.json by extensions/sdk/python/scripts/generate_schema.py.",
        "# Do not edit; regenerate after schema changes.",
        f"SCHEMA_VERSION = {schema['version']!r}",
        f"DEFINITIONS = {definitions!r}",
        "",
    ]
    return "\n".join(lines)


def main(argv: list[str]) -> int:
    output = generate()
    if "--check" in argv:
        if not OUTPUT_PATH.exists() or OUTPUT_PATH.read_text(encoding="utf-8") != output:
            print("generated protocol schema is stale", file=sys.stderr)
            return 1
        return 0
    OUTPUT_PATH.write_text(output, encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
