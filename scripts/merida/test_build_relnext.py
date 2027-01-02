#!/usr/bin/env python3
"""build-relnext-dist.sh builds release-fast by default and copies from that profile dir (fake target-slot, fake git)."""
import os
import subprocess
import tempfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "build-relnext-dist.sh"

FAKE_TARGET_SLOT = """#!/bin/bash
case "$1" in
  acquire) echo "$FAKE_SLOT" ;;
  cargo) shift 2; echo "$@" > "$FAKE_SLOT/cargo-args"
         profile=$(echo "$@" | sed 's/.*--profile \\([^ ]*\\).*/\\1/')
         mkdir -p "$FAKE_SLOT/$profile"
         for b in prime-agent pa-merida pa-daemon; do echo bin > "$FAKE_SLOT/$profile/$b"; done
         echo "    Finished \\`$profile\\` profile [optimized] target(s) in 1s" ;;
  release) ;;
esac
"""


def run_script(profile):
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        bindir, slot, repo, out, home = (tmp / d for d in ("bin", "slot-1", "repo", "out", "home"))
        for d in (bindir, slot, repo, out, home):
            d.mkdir()
        (bindir / "target-slot").write_text(FAKE_TARGET_SLOT)
        (bindir / "target-slot").chmod(0o755)
        subprocess.run(["git", "init", "-q", str(repo)], check=True)
        env = dict(os.environ, HOME=str(home), PATH=f"{bindir}:{os.environ['PATH']}",
                   FAKE_SLOT=str(slot), BQ_REPO=str(repo), BQ_OUT=str(out))
        env.pop("BQ_PROFILE", None)
        if profile:
            env["BQ_PROFILE"] = profile
        env["GIT_DIR"] = str(repo / ".git")
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"],
                       cwd=repo, env={**env}, check=True)
        subprocess.run(["bash", str(SCRIPT)], env=env, check=True, capture_output=True)
        (build_dir,) = out.iterdir()
        return (slot / "cargo-args").read_text(), sorted(p.name for p in build_dir.iterdir()), (build_dir / "BUILD.txt").read_text()


def test_default_profile_is_release_fast():
    args, files, build_txt = run_script(None)
    assert "--profile release-fast" in args
    assert files == ["BUILD.txt", "pa-daemon", "pa-merida", "prime-agent"]
    assert "profile: " in build_txt and "`release-fast` profile" in build_txt


def test_dist_on_request():
    args, files, _ = run_script("dist")
    assert "--profile dist" in args
    assert files == ["BUILD.txt", "pa-daemon", "pa-merida", "prime-agent"]


if __name__ == "__main__":
    test_default_profile_is_release_fast()
    test_dist_on_request()
    print("ok")
