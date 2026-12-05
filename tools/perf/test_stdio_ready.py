#!/usr/bin/env python3
"""Regression tests for tools/perf/stdio_ready.py (stdlib unittest only).

Run from the repository root:
    python3 -m unittest discover -s tools/perf -p 'test_*.py'
or directly:
    python3 tools/perf/test_stdio_ready.py

Every target here is a benign generated executable; no repository binary,
network, docker, sudo, or cache action is used.
"""

import contextlib
import io
import json
import os
import stat
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import stdio_ready  # noqa: E402

POSIX = os.name == "posix"

READY_SCRIPT = """#!/bin/sh
read line
printf '%s\\n' '{"v":1,"kind":"ready","protocol":1,"server":"fake/0","capabilities":[],"limits":{"max_frame_bytes":1048576,"max_pending_requests":64,"max_sessions":8}}'
cat >/dev/null
"""

EXIT_SCRIPT = """#!/bin/sh
exit 0
"""


def make_executable(directory, name, body):
    path = os.path.join(directory, name)
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(body)
    os.chmod(path, os.stat(path).st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return path


class PercentileTests(unittest.TestCase):
    def test_nearest_rank_percentiles(self):
        values = sorted([1.0, 2.0, 3.0, 4.0, 5.0])
        self.assertEqual(stdio_ready.percentile_nearest_rank(values, 50), 3.0)
        self.assertEqual(stdio_ready.percentile_nearest_rank(values, 95), 5.0)
        self.assertEqual(stdio_ready.percentile_nearest_rank([], 50), None)
        self.assertEqual(
            stdio_ready.summarize_ms([5.0, 1.0, 3.0]),
            {"n": 3, "p50_ms": 3.0, "p95_ms": 5.0, "max_ms": 5.0},
        )

    def test_positive_validation_rejects_bad_values(self):
        for bad in ("0", "-1", "nan", "inf", "nope"):
            with self.assertRaises(Exception):
                stdio_ready.positive_seconds(bad)
        with self.assertRaises(Exception):
            stdio_ready.positive_int("0")


@unittest.skipUnless(POSIX, "stdio_ready subprocess test is POSIX-only")
class MeasurementTests(unittest.TestCase):
    def test_measures_ready_and_reports_percentiles(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = make_executable(directory, "fake-headless", READY_SCRIPT)
            samples = stdio_ready.run_samples(binary, [], 3, 5.0, None, 1)
            self.assertEqual([sample["outcome"] for sample in samples], ["ok"] * 3)
            self.assertTrue(
                all(sample["spawn_to_ready_ms"] >= 0 for sample in samples)
            )
            results = stdio_ready.summarize_ms(
                [sample["spawn_to_ready_ms"] for sample in samples]
            )
            self.assertEqual(results["n"], 3)
            self.assertLessEqual(results["p50_ms"], results["p95_ms"])
            self.assertLessEqual(results["p95_ms"], results["max_ms"])

    def test_missing_ready_frame_is_a_failed_sample(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = make_executable(directory, "fake-exit", EXIT_SCRIPT)
            samples = stdio_ready.run_samples(binary, [], 2, 2.0, None, 0)
            self.assertEqual(
                [sample["outcome"] for sample in samples], ["failed", "failed"]
            )
            with (
                contextlib.redirect_stdout(io.StringIO()),
                contextlib.redirect_stderr(io.StringIO()),
            ):
                self.assertEqual(
                    stdio_ready.main([binary, "-n", "2", "--timeout", "2"]), 1
                )

    def test_isolated_environment_sets_home_roots(self):
        environment = stdio_ready.isolated_environment("/tmp/nxa-home")
        self.assertEqual(environment["HOME"], "/tmp/nxa-home")
        self.assertEqual(
            environment["XDG_CONFIG_HOME"], "/tmp/nxa-home/config"
        )
        self.assertNotIn("NXA_CONFIG", environment)
        self.assertIsNone(stdio_ready.isolated_environment(None))

    def test_json_record_contains_methodology_and_samples(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = make_executable(directory, "fake-headless", READY_SCRIPT)
            output = os.path.join(directory, "results.json")
            with (
                contextlib.redirect_stdout(io.StringIO()),
                contextlib.redirect_stderr(io.StringIO()),
            ):
                self.assertEqual(
                    stdio_ready.main(
                        [
                            binary,
                            "-n",
                            "2",
                            "--timeout",
                            "5",
                            "--json",
                            output,
                            "--build-profile",
                            "test",
                        ]
                    ),
                    0,
                )
            with open(output, encoding="utf-8") as handle:
                document = json.load(handle)
            self.assertEqual(document["schema"], stdio_ready.SCHEMA)
            self.assertEqual(document["results"]["successful"], 2)
            self.assertEqual(document["methodology"]["build_profile"], "test")
            self.assertEqual(len(document["samples"]), 2)


if __name__ == "__main__":
    unittest.main()
