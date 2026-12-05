#!/usr/bin/env python3
"""Measure `nxa-headless --stdio` spawn-to-ready time (Python 3 stdlib only).

Each sample spawns the binary, writes one revision-1 `hello` frame, and waits
for the child's `ready` frame. The reported value is wall-clock time from just
before process spawn until the ready frame is read, so it includes process
startup and configuration loading. It is not a claim about the first TUI frame
or the first accepted command.

Usage:
    python3 tools/perf/stdio_ready.py target/release/nxa-headless -n 20
    python3 tools/perf/stdio_ready.py target/release/nxa-headless -n 20 \\
        --home /tmp/nxa-perf-home --warmup 1 --json results.json
    python3 tools/perf/stdio_ready.py target/release/nxa-headless -- --scripted-provider

Without --json the JSON document goes to stdout and the human summary to
stderr; with --json PATH the document is written there and the summary goes to
stdout. Exit codes: 0 every sample succeeded, 1 at least one sample failed,
2 usage error.
"""

import argparse
import json
import math
import os
import platform
import select
import subprocess
import sys
import time
from datetime import datetime, timezone

SCHEMA = "nxa.perf.stdio_ready/1"
HELLO = {
    "v": 1,
    "kind": "hello",
    "protocol": {"min": 1, "max": 1},
    "client": "nxa-perf/0",
}


def percentile_nearest_rank(sorted_values, pct):
    if not sorted_values:
        return None
    if len(sorted_values) == 1:
        return float(sorted_values[0])
    rank = (pct / 100.0) * len(sorted_values)
    index = min(max(math.ceil(rank) - 1, 0), len(sorted_values) - 1)
    return float(sorted_values[index])


def summarize_ms(values_ms):
    ordered = sorted(float(value) for value in values_ms)
    if not ordered:
        return {
            "n": 0,
            "p50_ms": None,
            "p95_ms": None,
            "max_ms": None,
        }
    return {
        "n": len(ordered),
        "p50_ms": percentile_nearest_rank(ordered, 50),
        "p95_ms": percentile_nearest_rank(ordered, 95),
        "max_ms": ordered[-1],
    }


def positive_seconds(value):
    try:
        seconds = float(value)
    except (TypeError, ValueError):
        raise argparse.ArgumentTypeError(f"invalid number: {value!r}")
    if not math.isfinite(seconds) or seconds <= 0:
        raise argparse.ArgumentTypeError("must be a positive finite number of seconds")
    return seconds


def positive_int(value):
    try:
        number = int(value)
    except (TypeError, ValueError):
        raise argparse.ArgumentTypeError(f"invalid integer: {value!r}")
    if number < 1:
        raise argparse.ArgumentTypeError("must be a positive integer")
    return number


def isolated_environment(home):
    if home is None:
        return None
    environment = dict(os.environ)
    environment["HOME"] = home
    environment["XDG_CONFIG_HOME"] = os.path.join(home, "config")
    environment["XDG_DATA_HOME"] = os.path.join(home, "data")
    environment["XDG_STATE_HOME"] = os.path.join(home, "state")
    environment.pop("NXA_CONFIG", None)
    return environment


def terminate(process):
    if process.stdin is not None and not process.stdin.closed:
        try:
            process.stdin.close()
        except OSError:
            pass
    try:
        process.wait(timeout=2.0)
    except subprocess.TimeoutExpired:
        try:
            process.kill()
        except OSError:
            pass
        try:
            process.wait(timeout=2.0)
        except subprocess.TimeoutExpired:
            pass
    if process.stdout is not None and not process.stdout.closed:
        try:
            process.stdout.close()
        except OSError:
            pass


def run_once(binary, extra_args, timeout, environment):
    started = time.perf_counter()
    process = subprocess.Popen(
        [binary, "--stdio", *extra_args],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        env=environment,
    )
    try:
        assert process.stdin is not None
        assert process.stdout is not None
        process.stdin.write((json.dumps(HELLO) + "\n").encode("utf-8"))
        process.stdin.flush()
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("ready frame did not arrive before the timeout")
            readable, _, _ = select.select([process.stdout], [], [], remaining)
            if not readable:
                raise TimeoutError("ready frame did not arrive before the timeout")
            line = process.stdout.readline()
            if not line:
                raise RuntimeError("child stdout closed before the ready frame")
            try:
                frame = json.loads(line.decode("utf-8").strip())
            except (UnicodeDecodeError, json.JSONDecodeError):
                raise RuntimeError("child wrote a non-JSON frame before ready")
            kind = frame.get("kind")
            if kind == "ready":
                elapsed_ms = (time.perf_counter() - started) * 1000.0
                return {
                    "outcome": "ok",
                    "spawn_to_ready_ms": elapsed_ms,
                    "protocol": frame.get("protocol"),
                    "server": frame.get("server"),
                }
            if kind == "protocol-error":
                raise RuntimeError(
                    "child refused the handshake: " + str(frame.get("code"))
                )
    finally:
        terminate(process)


def run_samples(binary, extra_args, runs, timeout, environment, warmup):
    for _ in range(warmup):
        try:
            run_once(binary, extra_args, timeout, environment)
        except Exception:
            # A failed warmup is not a measured sample; the measured batch still
            # reports its own outcome.
            pass
    samples = []
    for index in range(runs):
        try:
            result = run_once(binary, extra_args, timeout, environment)
            result["index"] = index
            samples.append(result)
        except Exception as error:
            samples.append(
                {
                    "index": index,
                    "outcome": "failed",
                    "error": str(error),
                }
            )
    return samples


def build_parser():
    parser = argparse.ArgumentParser(
        description=(
            "Measure spawn-to-ready for `nxa-headless --stdio` by writing one "
            "hello frame and waiting for ready (stdlib only)."
        )
    )
    parser.add_argument("binary", help="Path to the nxa-headless binary.")
    parser.add_argument(
        "-n",
        "--runs",
        type=positive_int,
        default=20,
        help="Measured samples (default: 20).",
    )
    parser.add_argument(
        "--warmup",
        type=positive_int,
        default=0,
        help="Unmeasured warmup samples before the measured batch (default: 0).",
    )
    parser.add_argument(
        "--timeout",
        type=positive_seconds,
        default=10.0,
        help="Per-sample ready deadline in seconds (default: 10).",
    )
    parser.add_argument(
        "--home",
        default=None,
        help=(
            "Isolated HOME for every child; also sets XDG_CONFIG_HOME, "
            "XDG_DATA_HOME, XDG_STATE_HOME below it and removes NXA_CONFIG."
        ),
    )
    parser.add_argument(
        "--build-profile",
        default="unknown/external binary",
        help="Build-profile label recorded in the methodology.",
    )
    parser.add_argument(
        "--label",
        action="append",
        default=[],
        metavar="KEY=VALUE",
        help="User-supplied evidence label; repeatable.",
    )
    parser.add_argument(
        "--json",
        metavar="PATH",
        default=None,
        help="Write the JSON document to PATH; without it JSON goes to stdout.",
    )
    return parser


def parse_labels(values):
    labels = {}
    for value in values:
        key, separator, label = value.partition("=")
        if not separator or not key:
            raise ValueError(f"expected KEY=VALUE, got {value!r}")
        labels[key] = label
    return labels


def main(argv=None):
    raw = list(sys.argv[1:] if argv is None else argv)
    if "--" in raw:
        cut = raw.index("--")
        extra_args = raw[cut + 1 :]
        raw = raw[:cut]
    else:
        extra_args = []
    parser = build_parser()
    args = parser.parse_args(raw)
    try:
        labels = parse_labels(args.label)
    except ValueError as error:
        parser.error(str(error))
    environment = isolated_environment(args.home)
    started = datetime.now(timezone.utc).isoformat()
    samples = run_samples(
        args.binary,
        extra_args,
        args.runs,
        args.timeout,
        environment,
        args.warmup,
    )
    successful = [
        sample["spawn_to_ready_ms"]
        for sample in samples
        if sample["outcome"] == "ok"
    ]
    results = {
        "attempted": len(samples),
        "successful": len(successful),
        **summarize_ms(successful),
    }
    document = {
        "schema": SCHEMA,
        "methodology": {
            "timestamp": started,
            "platform": platform.platform(),
            "machine": platform.machine(),
            "python": platform.python_version(),
            "binary": os.path.abspath(args.binary),
            "arguments": ["--stdio", *extra_args],
            "runs": args.runs,
            "warmup": args.warmup,
            "timeout_s": args.timeout,
            "home": args.home,
            "build_profile": args.build_profile,
            "labels": labels,
            "method": (
                "wall-clock spawn to decoded ready frame after one hello frame; "
                "stderr discarded; child closed and reaped after readiness"
            ),
        },
        "results": results,
        "samples": samples,
    }
    if args.json:
        with open(args.json, "w", encoding="utf-8") as handle:
            json.dump(document, handle, indent=2, sort_keys=True)
            handle.write("\n")
        summary = sys.stdout
    else:
        json.dump(document, sys.stdout, indent=2, sort_keys=True)
        sys.stdout.write("\n")
        summary = sys.stderr
    print(
        "stdio ready: "
        f"{results['successful']}/{results['attempted']} ok, "
        f"p50={results['p50_ms']} ms, p95={results['p95_ms']} ms, "
        f"max={results['max_ms']} ms",
        file=summary,
    )
    for sample in samples:
        if sample["outcome"] != "ok":
            print(
                f"sample {sample['index']} failed: {sample.get('error')}",
                file=summary,
            )
    return 0 if results["successful"] == results["attempted"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
