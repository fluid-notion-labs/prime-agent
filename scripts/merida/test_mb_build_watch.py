#!/usr/bin/env python3
"""Test for scripts/merida/mb-build-watch.sh poll parsing on captured poll output."""
import subprocess
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "mb-build-watch.sh"

CAPTURED = """log=/home/nick/Projects/buildbot/repos/prime-agent/tmp/direct-1.log
swap_used_mb=3500
oom=1
tail=Compiling pa-core v0.1.0 error: could not compile (signal: 9, SIGKILL) 
"""


def test_oom_poll_trips_guard():
    out = subprocess.run(
        ["bash", "-c", f"source {SCRIPT}; parse_poll 3072"],
        input=CAPTURED, capture_output=True, text=True, check=True,
    ).stdout
    assert out == (
        "log=/home/nick/Projects/buildbot/repos/prime-agent/tmp/direct-1.log\n"
        "state=running\nexit=\nswap_mb=3500\noom=1\nguard=1\n"
        "tail=Compiling pa-core v0.1.0 error: could not compile (signal: 9, SIGKILL) \n"
    )


if __name__ == "__main__":
    test_oom_poll_trips_guard()
    print("ok")
