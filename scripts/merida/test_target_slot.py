#!/usr/bin/env python3
"""Tests for scripts/merida/target-slot against a fake btrfs target root."""
import fcntl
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


def slot_env(root=None, home=None, repo=None, extra=None):
    env = {k: v for k, v in os.environ.items() if not k.startswith("TARGET_SLOT_")}
    if root is not None:
        env["TARGET_SLOT_ROOT"] = str(root)
    if home is not None:
        env["TARGET_SLOT_HOME"] = str(home)
    if repo is not None:
        env["TARGET_SLOT_REPO"] = repo
    if extra:
        env.update(extra)
    return env


def run(args, root, timeout=15):
    return subprocess.run([str(SCRIPT)] + args, env=slot_env(root=root, home=root.parent),
                          capture_output=True, text=True, timeout=timeout)


def spawn_caller(root, out_path, sleep_s=30):
    """A live shell that acquires a slot and stays alive (the owner pid)."""
    cmd = f"{SCRIPT} acquire > {out_path}; sleep {sleep_s}"
    return subprocess.Popen(["bash", "-c", cmd], env=slot_env(root=root, home=root.parent),
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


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
            env=slot_env(root=root, home=root.parent),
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
        # lock files live in lockdir (parent of root), prefixed with the root basename
        lock_path = tmp / f"root-slot-{held_slot}.lock"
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
                                 env=slot_env(root=root, home=root.parent),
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

        # --- build modes: polite default caps at 6 jobs, full omits the cap ---
        mode_home = tmp / "modehome"
        (mode_home / "testrepo" / "slot-1").mkdir(parents=True)
        modebin = tmp / "modebin"
        modebin.mkdir()
        mode_cargo = modebin / "cargo"
        mode_cargo.write_text('#!/usr/bin/env bash\necho "jobs=${CARGO_BUILD_JOBS:-unset}"\n')
        mode_cargo.chmod(0o755)

        def mode_call(args, extra=None):
            return subprocess.run(
                [str(SCRIPT), "--repo", "testrepo"] + args,
                env=slot_env(home=mode_home, repo="testrepo", extra=extra),
                capture_output=True, text=True, timeout=15)

        mode_file = mode_home / "build-mode"
        dflt = mode_call(["mode"])
        check("default mode prints polite", dflt.returncode == 0 and dflt.stdout.strip() == "polite",
              dflt.stdout + dflt.stderr)
        polite_run = mode_call(["cargo", "1", "--", "version"],
                               extra={"PATH": f"{modebin}:{os.environ['PATH']}"})
        check("polite cargo caps at 6 jobs",
              polite_run.returncode == 0 and "jobs=6" in polite_run.stdout,
              polite_run.stdout + polite_run.stderr)
        set_full = mode_call(["mode", "full"])
        check("mode full succeeds", set_full.returncode == 0, set_full.stderr)
        check("mode file written", mode_file.exists() and mode_file.read_text().strip() == "full")
        read_full = mode_call(["mode"])
        check("mode reads back full", read_full.returncode == 0 and read_full.stdout.strip() == "full",
              read_full.stdout + read_full.stderr)
        full_run = mode_call(["cargo", "1", "--", "version"],
                             extra={"PATH": f"{modebin}:{os.environ['PATH']}"})
        check("full cargo omits the jobs cap",
              full_run.returncode == 0 and "jobs=unset" in full_run.stdout,
              full_run.stdout + full_run.stderr)
        back = mode_call(["mode", "polite"])
        check("mode polite succeeds", back.returncode == 0, back.stderr)
        read_back = mode_call(["mode"])
        check("mode reads back polite", read_back.returncode == 0 and read_back.stdout.strip() == "polite",
              read_back.stdout + read_back.stderr)
        env_full = mode_call(["cargo", "1", "--", "version"],
                             extra={"PATH": f"{modebin}:{os.environ['PATH']}",
                                    "TARGET_SLOT_MODE": "full"})
        check("TARGET_SLOT_MODE overrides the mode file",
              env_full.returncode == 0 and "jobs=unset" in env_full.stdout,
              env_full.stdout + env_full.stderr)
        mode_call(["mode", "full"])
        env_polite = mode_call(["mode"], extra={"TARGET_SLOT_MODE": "polite"})
        check("TARGET_SLOT_MODE=polite overrides a full file",
              env_polite.returncode == 0 and env_polite.stdout.strip() == "polite",
              env_polite.stdout + env_polite.stderr)
        bad = mode_call(["mode", "turbo"])
        check("mode rejects an invalid mode", bad.returncode != 0, bad.stderr)

        # --- polite jobs cap: build-jobs file, env override, invalid rejected ---
        mode_call(["mode", "polite"])
        jobs_file = mode_home / "build-jobs"
        jobs_file.write_text("3\n")
        file_jobs = mode_call(["cargo", "1", "--", "version"],
                              extra={"PATH": f"{modebin}:{os.environ['PATH']}"})
        check("build-jobs file caps at 3",
              file_jobs.returncode == 0 and "jobs=3" in file_jobs.stdout,
              file_jobs.stdout + file_jobs.stderr)
        env_jobs = mode_call(["cargo", "1", "--", "version"],
                             extra={"PATH": f"{modebin}:{os.environ['PATH']}",
                                    "TARGET_SLOT_POLITE_JOBS": "2"})
        check("TARGET_SLOT_POLITE_JOBS overrides the jobs file",
              env_jobs.returncode == 0 and "jobs=2" in env_jobs.stdout,
              env_jobs.stdout + env_jobs.stderr)
        bad_jobs = mode_call(["cargo", "1", "--", "version"],
                             extra={"PATH": f"{modebin}:{os.environ['PATH']}",
                                    "TARGET_SLOT_POLITE_JOBS": "lots"})
        check("invalid jobs cap is rejected", bad_jobs.returncode != 0, bad_jobs.stderr)
        jobs_file.unlink()

        # --- refresh-base respects the build mode and jobs cap ---
        rb_bin = tmp / "rbbin"
        rb_bin.mkdir()
        rb_log = tmp / "rb-args.log"
        rb_cargo = rb_bin / "cargo"
        rb_cargo.write_text(f'#!/usr/bin/env bash\necho "cargo-args: $*" >> {rb_log}\n')
        rb_cargo.chmod(0o755)
        rb_work = tmp / "rbwork"
        rb_work.mkdir()

        def refresh_run(extra=None):
            rb_log.unlink(missing_ok=True)
            env = slot_env(home=mode_home, repo="testrepo",
                           extra={"PATH": f"{rb_bin}:{os.environ['PATH']}", **(extra or {})})
            res = subprocess.run([str(SCRIPT), "--repo", "testrepo", "refresh-base", str(rb_work)],
                                 env=env, capture_output=True, text=True, timeout=15)
            check("refresh-base starts", res.returncode == 0, res.stderr)
            return wait_for(rb_log, timeout=30)

        polite_rb = refresh_run()
        check("polite refresh-base caps at -j6", "-j6" in polite_rb, polite_rb)
        full_rb = refresh_run({"TARGET_SLOT_MODE": "full"})
        check("full refresh-base has no -j cap", "-j" not in full_rb.split("cargo-args:")[1],
              full_rb)
        jobs_rb = refresh_run({"TARGET_SLOT_POLITE_JOBS": "2"})
        check("refresh-base honors the jobs cap override", "-j2" in jobs_rb, jobs_rb)

        # --- multi-repo: repo name from origin url, --repo and env overrides ---
        home = tmp / "home"
        detect = tmp / "detect"
        detect.mkdir()
        subprocess.run(["git", "init", "-q", str(detect)], check=True)
        subprocess.run(["git", "-C", str(detect), "remote", "add", "origin",
                        "git@github.com:org/repo-a.git"], check=True)
        det = subprocess.run([str(SCRIPT), "status"], cwd=detect, env=slot_env(home=home),
                             capture_output=True, text=True, timeout=15)
        check("repo detected from origin url", str(home / "repo-a" / "base") in det.stdout,
              det.stdout + det.stderr)
        check("fresh home has no phantom lock-held", "lock-held" not in det.stdout, det.stdout)
        flag = subprocess.run([str(SCRIPT), "--repo", "beta", "status"], cwd=detect,
                              env=slot_env(home=home), capture_output=True, text=True, timeout=15)
        check("--repo override wins", str(home / "beta" / "base") in flag.stdout, flag.stdout)
        envrep = subprocess.run([str(SCRIPT), "status"], cwd=detect,
                                env=slot_env(home=home, repo="gamma"),
                                capture_output=True, text=True, timeout=15)
        check("TARGET_SLOT_REPO override", str(home / "gamma" / "base") in envrep.stdout, envrep.stdout)

        # --- two repos acquire slot-1 independently; locks do not collide ---
        a_out = tmp / "acquire-a.txt"
        b_out = tmp / "acquire-b.txt"
        for repo_name, out in (("alpha", a_out), ("beta", b_out)):
            callers.append(subprocess.Popen(
                ["bash", "-c", f"{SCRIPT} acquire > {out}; sleep 30"],
                env=slot_env(home=home, repo=repo_name),
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        a_dir = wait_for(a_out)
        b_dir = wait_for(b_out)
        check("two repos both get slot-1",
              a_dir == str(home / "alpha" / "slot-1") and b_dir == str(home / "beta" / "slot-1"),
              (a_dir, b_dir))
        # a held lock in alpha must not block beta's same-numbered slot
        for repo_name in ("alpha", "beta"):
            subprocess.run([str(SCRIPT), "release", "1"], env=slot_env(home=home, repo=repo_name),
                           capture_output=True, text=True, timeout=15, check=True)
        alpha_lock = home / "alpha-slot-1.lock"
        alpha_lock_f = open(alpha_lock, "w")
        fcntl.flock(alpha_lock_f, fcntl.LOCK_EX)
        a2_out = tmp / "acquire-a2.txt"
        callers.append(subprocess.Popen(["bash", "-c", f"{SCRIPT} acquire > {a2_out}; sleep 30"],
                                        env=slot_env(home=home, repo="alpha"),
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        check("alpha skips its lock-held slot-1", wait_for(a2_out) == str(home / "alpha" / "slot-2"),
              wait_for(a2_out))
        b2_out = tmp / "acquire-b2.txt"
        callers.append(subprocess.Popen(["bash", "-c", f"{SCRIPT} acquire > {b2_out}; sleep 30"],
                                        env=slot_env(home=home, repo="beta"),
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        check("beta slot-1 unaffected by alpha lock", wait_for(b2_out) == str(home / "beta" / "slot-1"),
              wait_for(b2_out))
        alpha_lock_f.close()

        # --- machine-wide cap: a third concurrent cargo waits, across repos ---
        fakebin = tmp / "bin"
        fakebin.mkdir()
        cap_log = tmp / "cap.log"
        fake_cargo = fakebin / "cargo"
        fake_cargo.write_text(f"#!/usr/bin/env bash\necho start >> {cap_log}\nsleep 2\necho end >> {cap_log}\n")
        fake_cargo.chmod(0o755)
        for d in (home / "alpha" / "slot-1", home / "alpha" / "slot-2", home / "beta" / "slot-1"):
            d.mkdir(parents=True, exist_ok=True)
        jobs = []
        for repo_name, slot in (("alpha", 1), ("beta", 1), ("alpha", 2)):
            jobs.append(subprocess.Popen(
                [str(SCRIPT), "cargo", str(slot), "--", "build"],
                env=slot_env(home=home, repo=repo_name,
                             extra={"PATH": f"{fakebin}:{os.environ['PATH']}"}),
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        deadline = time.time() + 30
        while time.time() < deadline:
            events = cap_log.read_text().split() if cap_log.exists() else []
            if events.count("end") == 3:
                break
            time.sleep(0.1)
        for j in jobs:
            j.wait(timeout=15)
        events = cap_log.read_text().split()
        check("all three cargo runs finished",
              events.count("start") == 3 and events.count("end") == 3, events)
        running = peak = 0
        for ev in events:
            running += 1 if ev == "start" else -1
            peak = max(peak, running)
        check("cap holds: at most 2 concurrent, third waited", peak == 2, (peak, events))

        holder.kill()
        print("ALL TESTS PASSED")
    finally:
        for caller in callers:
            caller.kill()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
