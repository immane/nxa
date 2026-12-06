#!/usr/bin/env python3
"""Offline smoke test for the packaged multicall executable."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def check(executable):
    with tempfile.TemporaryDirectory(prefix="nxa-release-home-") as temp:
        home = Path(temp)
        env = dict(os.environ, HOME=temp, XDG_CONFIG_HOME=temp, XDG_STATE_HOME=temp,
                   XDG_DATA_HOME=temp, APPDATA=temp, LOCALAPPDATA=temp,
                   NXA_CONFIG=str(home / "config.json"))

        def run(*args, input_text="", code=0):
            result = subprocess.run([executable, *args], cwd=home, env=env,
                                    input=input_text, capture_output=True, text=True, timeout=15)
            if result.returncode != code:
                raise RuntimeError(f"{args}: expected exit {code}, got {result.returncode}: {result.stderr}")
            return result.stdout

        print(run("--version").strip())
        if "Configuration is valid." not in run("server", "--check-config"):
            raise ValueError("Server config validation did not report success")
        if os.name != "nt":
            if "Usage: nxa config" not in run("config", "--help"):
                raise ValueError("paired configuration wizard not available")
        if "type=result outcome=completed" not in run("headless", "offline packaging smoke"):
            raise ValueError("scripted Headless did not complete")
        if "Usage: nxa run" not in run("run", "--help"):
            raise ValueError("live one-shot command is not available")
        if run("run", "offline packaging smoke", code=1):
            raise ValueError("live one-shot without configuration wrote a reply")
        hello = {"v": 1, "kind": "hello", "protocol": {"min": 1, "max": 1}, "client": "release-smoke"}
        frames = run("headless", "--stdio", input_text=json.dumps(hello) + "\n").splitlines()
        if not frames or json.loads(frames[0]).get("kind") != "ready":
            raise ValueError("interactive Headless did not report readiness")
        run("tui", "--backend", "in-process", "--check-config", code=2)
        if "this executable's Headless subcommand" not in run("tui", "--help"):
            raise ValueError("TUI does not advertise its paired stdio Headless")
    print("Packaged CLI, Server config, live one-shot, scripted/stdio Headless and TUI dispatch passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    check(parser.parse_args().executable.absolute())
