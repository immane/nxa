#!/usr/bin/env python3
"""Offline smoke test for the packaged multicall executable."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def check(executable, variant="full"):
    if variant not in ("minimal", "server-web-tui", "full"):
        raise ValueError(f"unsupported release variant: {variant}")
    # Dispatch can reject a fixture flag even if its implementation was linked.
    binary = executable.read_bytes()
    for marker in (b"demo script", b"scripted tools", b"scripted provider unavailable",
                   b"--tools fake", b"--scripted-provider", b"NXA_STDIO_TEST_HOLD_REQUESTS",
                   b"FAKE TEST-ONLY wiring"):
        if marker in binary:
            raise ValueError(f"Packaged executable contains a simulation marker: {marker!r}")

    with tempfile.TemporaryDirectory(prefix="nxa-release-home-") as temp:
        home = Path(temp)
        env = dict(os.environ, HOME=temp, XDG_CONFIG_HOME=temp, XDG_STATE_HOME=temp,
                   XDG_DATA_HOME=temp, APPDATA=temp, LOCALAPPDATA=temp,
                   NXA_CONFIG=str(home / "config.json"))

        def invoke(*args, input_text=""):
            return subprocess.run([executable, *args], cwd=home, env=env,
                                  input=input_text, capture_output=True, text=True, timeout=15)

        def run(*args, input_text="", code=0):
            result = invoke(*args, input_text=input_text)
            if result.returncode != code:
                raise RuntimeError(f"{args}: expected exit {code}, got {result.returncode}: {result.stderr}")
            return result.stdout

        print(run("--version").strip())
        if "Configuration is valid." not in run("server", "--check-config"):
            raise ValueError("Server config validation did not report success")
        if "Configuration is valid." not in run("server", "--tools", "none", "--check-config"):
            raise ValueError("Server --tools none validation did not report success")
        legacy_tools = invoke("server", "--tools", "fake", "--check-config")
        if legacy_tools.returncode != 2 or "use --tools none" not in legacy_tools.stderr:
            raise ValueError("Server --tools fake was not rejected with migration guidance")
        legacy_config = home / "legacy-fake.jsonc"
        legacy_config.write_text(
            '{"revision":1,"defaults":{"launch":{"server_tools":"fake"}}}\n', encoding="utf-8")
        legacy_settings = invoke("server", "--base-config", str(legacy_config), "--check-config")
        if legacy_settings.returncode != 2 or "use none" not in legacy_settings.stderr:
            raise ValueError("Legacy server_tools fake was not rejected with migration guidance")
        if os.name != "nt":
            if "Usage: nxa config" not in run("config", "--help"):
                raise ValueError("paired configuration wizard not available")
        if run("headless", "offline packaging smoke", code=2):
            raise ValueError("removed scripted runner wrote a reply")
        if invoke("headless", "--stdio", "--scripted-provider").returncode != 2:
            raise ValueError("release build accepted test-only --scripted-provider")
        if "Usage: nxa run" not in run("run", "--help"):
            raise ValueError("live one-shot command is not available")
        if run("run", "offline packaging smoke", code=1):
            raise ValueError("live one-shot without configuration wrote a reply")
        hello = {"v": 1, "kind": "hello", "protocol": {"min": 1, "max": 1}, "client": "release-smoke"}
        frames = run("headless", "--stdio", input_text=json.dumps(hello) + "\n").splitlines()
        if not frames or json.loads(frames[0]).get("kind") != "ready":
            raise ValueError("interactive Headless did not report readiness")
        if variant == "minimal":
            missing = invoke("tui")
            if missing.returncode != 2 or "nxa tui: unavailable in this build" not in missing.stderr:
                raise ValueError("minimal build did not reject the disabled TUI explicitly")
        else:
            run("tui", "--backend", "in-process", "--check-config", code=2)
            if "this executable's Headless subcommand" not in run("tui", "--help"):
                raise ValueError("TUI does not advertise its paired stdio Headless")
    print(f"Packaged {variant} CLI, Server config, live one-shot, stdio Headless and TUI dispatch passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--variant", choices=("minimal", "server-web-tui", "full"), default="full")
    args = parser.parse_args()
    check(args.executable.absolute(), args.variant)
