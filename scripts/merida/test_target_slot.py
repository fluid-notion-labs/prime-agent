#!/usr/bin/env python3
"""Tests for scripts/merida/target-slot against a fake btrfs target root."""
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "merida" / "target-slot"
BLOB_MB = 128


def run(args, root, timeout=15):
    env = dict(os.environ, TARGET_SLOT_ROOT=str(root))
    return subprocess.run([str(SCRIPT)] + args, env=env, capture_output=True, text=True, timeout=timeout)


def spawn_caller(root, out_path, sleep_s=30):
    """A live shell that acquires a slot and stays alive (the owner pid)."""
    cmd = f"{SCRIPT} acquire > {out_path}; sleep {sleep_s}"
    env = dict(os.environ, TARGET_SLOT_ROOT=str(root))
    return subprocess.Popen(["bash", "-c", cmd], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def wait_for(path, timeout=15):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if path.exists() and path.read_text().strip():
            return path.read_text().strip()
        time.sleep(0.1)
    raise AssertionError(f"timed out waiting for {path}")


def check(name, cond, detail=""):
    if not cond:
        print(f"FAIL: {name} {detail}")
        sys.exit(1)
    print(f"ok: {name}")


def main():
    tmp = Path(tempfile.mkdtemp(prefix="target-slot-test-", dir=REPO / "tmp"))
    root = tmp / "root"
    base = root / "base"
    base.mkdir(parents=True)
    blob = base / "blob.bin"
    blob.write_bytes(os.urandom(BLOB_MB * 1024 * 1024))

    callers = []
    try:
        # --- acquire gives distinct slots; a fourth caller fails ---
        dirs = []
        for i in range(3):
            out = tmp / f"acquire{i}.txt"
            callers.append(spawn_caller(root, out))
            dirs.append(wait_for(out))
        check("three distinct slots", len(set(dirs)) == 3, dirs)
        check("slots under root", all(d.startswith(str(root / "slot-")) for d in dirs), dirs)

        fourth_out = tmp / "acquire3.txt"
        fourth = subprocess.run(
            ["bash", "-c", f"{SCRIPT} acquire > {fourth_out}"],
            capture_output=True, text=True, timeout=15,
            env=dict(os.environ, TARGET_SLOT_ROOT=str(root)),
        )
        check("fourth acquire fails", fourth.returncode != 0, fourth.stderr)
        check("failure message is clear", "slots are taken" in fourth.stderr, fourth.stderr)

        # --- owner file holds the caller pid; reset refuses while owned ---
        first_slot = int(Path(dirs[0]).name.split("-")[1])
        owner = run(["status"], root)
        check("status shows owner alive", "owned-by-pid" in owner.stdout, owner.stdout)
        reset_owned = run(["reset", str(first_slot)], root)
        check("reset refuses owned slot", reset_owned.returncode != 0, reset_owned.stderr)

        # --- release frees the slot ---
        rel = run(["release", str(first_slot)], root)
        check("release succeeds", rel.returncode == 0, rel.stderr)
        check("owner file gone", not (root / f"slot-{first_slot}.owner").exists())

        # --- acquire skips a slot whose flock is held by a running build ---
        held_slot = int(Path(dirs[1]).name.split("-")[1])
        # lock files live in lockdir (parent of root)
        lock_path = tmp / f"slot-{held_slot}.lock"
        holder = subprocess.Popen(["flock", str(lock_path), "sleep", "5"])
        time.sleep(0.3)
        out = tmp / "acquire4.txt"
        callers.append(spawn_caller(root, out))
        got = wait_for(out)
        check("acquire skips lock-held slot", got != dirs[1], (got, dirs[1]))
        check("acquire took the released slot", got == dirs[0], (got, dirs[0]))

        # --- reset reflink-copies base: tiny exclusive footprint ---
        # free slot 1 again (the caller that took it must die first)
        callers[-1].kill()
        run(["release", str(int(Path(got).name.split("-")[1]))], root)
        run(["release", str(held_slot)], root)
        rst = run(["reset", str(first_slot)], root)
        check("reset succeeds", rst.returncode == 0, rst.stderr)
        slot_blob = root / f"slot-{first_slot}" / "blob.bin"
        check("slot content matches base", slot_blob.read_bytes() == blob.read_bytes())
        du = subprocess.run(
            ["btrfs", "filesystem", "du", "-s", str(root / f"slot-{first_slot}")],
            capture_output=True, text=True, timeout=30,
        )
        check("btrfs du ran", du.returncode == 0, du.stderr)
        parts = du.stdout.split("\n")[1].split()
        exclusive = parts[1]
        check("reflink copy is near-zero exclusive", exclusive in ("0.00B", "0B") or "MiB" not in exclusive, exclusive)

        # --- stale owner is cleaned up and the slot is reusable ---
        stale_out = tmp / "acquire5.txt"
        short = subprocess.Popen(["bash", "-c", f"{SCRIPT} acquire > {stale_out}"],
                                 env=dict(os.environ, TARGET_SLOT_ROOT=str(root)),
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        short.wait(timeout=15)
        check("short-lived caller exited", short.returncode == 0)
        out = tmp / "acquire6.txt"
        callers.append(spawn_caller(root, out))
        got = wait_for(out)
        check("stale slot reused", got == dirs[0], (got, dirs[0]))

        # --- cargo subcommand runs under flock with clean env ---
        cargo = run(["cargo", str(first_slot), "--", "--version"], root, timeout=60)
        check("cargo --version works", cargo.returncode == 0 and "cargo" in cargo.stdout, cargo.stdout + cargo.stderr)
        cargo_missing = run(["cargo", "9", "--", "--version"], root)
        check("cargo fails clearly on missing slot", cargo_missing.returncode != 0, cargo_missing.stderr)

        holder.kill()
        print("ALL TESTS PASSED")
    finally:
        for caller in callers:
            caller.kill()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
