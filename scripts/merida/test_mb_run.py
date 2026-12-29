#!/usr/bin/env python3
"""Test for scripts/merida/mb-run using a fake ssh on PATH (no real mbpro)."""
import os
import subprocess
import tempfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "mb-run"

FAKE_SSH = """#!/bin/bash
# Real git push runs receive-pack locally; any other command records its stdin and exits FAKE_EXIT.
cmd="${@: -1}"
case "$cmd" in
  *git-receive-pack*) eval "exec $cmd" ;;
  *) cat > "$FAKE_STDIN"; echo "fake-remote: $cmd"; exit "${FAKE_EXIT:-0}" ;;
esac
"""


def sh(*args, cwd=None, env=None):
    return subprocess.run(args, cwd=cwd, env=env, capture_output=True, text=True)


def main():
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        remote = tmp / "remote.git"
        work = tmp / "work"
        shim = tmp / "bin"
        shim.mkdir()
        (shim / "ssh").write_text(FAKE_SSH)
        (shim / "ssh").chmod(0o755)
        sh("git", "init", "--quiet", "--bare", str(remote))
        sh("git", "init", "--quiet", "-b", "feat/demo", str(work))
        (work / "a.txt").write_text("a")
        sh("git", "-C", str(work), "add", "a.txt")
        sh("git", "-C", str(work), "-c", "user.name=t", "-c", "user.email=t@t", "commit", "--quiet", "-m", "t")
        sha = sh("git", "-C", str(work), "rev-parse", "HEAD").stdout.strip()
        stdin_log = tmp / "stdin"
        env = {
            **os.environ,
            "PATH": f"{shim}:{os.environ['PATH']}",
            "MB_HOST": "fake",
            "MB_REPO": str(remote),
            "FAKE_STDIN": str(stdin_log),
            "FAKE_EXIT": "3",
        }
        run = sh(str(SCRIPT), str(work), "--", "check", "-p", "pa-types", cwd=tmp, env=env)
        assert run.returncode == 3, run.stderr
        pushed = sh("git", "-C", str(remote), "rev-parse", "refs/mb/feat-demo").stdout.strip()
        assert pushed == sha
        script = stdin_log.read_text()
        assert "target-slot cargo \"$n\" -- check --offline -p pa-types" in script
        assert f"checkout --quiet --detach {sha}" in script

        (work / "a.txt").write_text("dirty")
        dirty = sh(str(SCRIPT), str(work), "--", "check", cwd=tmp, env=env)
        assert dirty.returncode == 2 and "dirty" in dirty.stderr


if __name__ == "__main__":
    main()
    print("ok")
