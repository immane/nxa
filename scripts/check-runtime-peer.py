#!/usr/bin/env python3
"""Compatibility entry point for the independent reference-host checks."""

from pathlib import Path
import runpy
import sys

TARGET = Path(__file__).resolve().parents[1] / "extensions" / "reference-host" / "host.py"

if __name__ == "__main__":
    if not __debug__:
        sys.exit("reference host checks require assertions")
    runpy.run_path(str(TARGET), run_name="__main__")
