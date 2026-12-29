#!/usr/bin/env python3
"""Test for scripts/merida/mbpro-alert: flag file, rate limit, clear on success."""
import os
import subprocess
import tempfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "mbpro-alert"


def run(tmp, ssh_ok, mode="check"):
    ssh = tmp / "ssh"
    ssh.write_text("#!/bin/sh\nexit %d\n" % (0 if ssh_ok else 255))
    ssh.chmod(0o755)
    spoke = tmp / "spoke"
    say = tmp / "say"
    say.write_text('#!/bin/sh\necho "$1" >> %s\n' % spoke)
    say.chmod(0o755)
    env = dict(os.environ, MBPRO_RUNTIME_DIR=str(tmp), MBPRO_SSH_CMD=str(ssh),
               MBPRO_SPEAK_CMD=str(say), MBPRO_HOSTS="a b")
    code = subprocess.run(["bash", str(SCRIPT), mode], env=env).returncode
    return code, spoke.read_text() if spoke.exists() else ""


def test_down_flags_speaks_once_then_clears():
    with tempfile.TemporaryDirectory() as d:
        tmp = Path(d)
        assert run(tmp, False) == (1, "mbpro is down\n")
        assert (tmp / "mbpro-down").exists()
        assert run(tmp, False) == (1, "mbpro is down\n")  # rate limited: no second line
        assert run(tmp, True) == (0, "mbpro is down\n")
        assert not (tmp / "mbpro-down").exists()


if __name__ == "__main__":
    test_down_flags_speaks_once_then_clears()
    print("ok")
