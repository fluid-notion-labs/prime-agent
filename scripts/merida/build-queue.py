#!/usr/bin/env python3
"""build-queue.py - a small sequential build queue (in-tree port of the mbpro `bq` bash script).

Usage:
  build-queue.py add <prio> <name> -- <cmd...>   queue a job (lower prio number runs first)
  build-queue.py run                              run queued jobs one at a time (single runner)
  build-queue.py list                             show queued / running / done jobs

Queue layout (default ~/Projects/buildbot/queue; override with --queue or $BQ_QUEUE):
  <prio:03d>-<epoch>-<name>.job   waiting
  lifecycle of a picked-up job: .run  .start  .log  .end  .done

Only one runner at a time (flock on <queue-parent>/queue.lock, same file `bq` uses). Jobs run
sequentially, so with a single build slot they queue naturally: a job starts only after the
previous one finished and freed its target-slot. The queue is repo-agnostic - a job command can
cd into any ~/Projects/buildbot/repos/<name> worktree, so a new repo needs no special handling.
"""
import argparse
import fcntl
import os
import shlex
import subprocess
import sys
import time
from pathlib import Path


def queue_dir(args):
    raw = getattr(args, "queue", None) or os.environ.get("BQ_QUEUE") or "~/Projects/buildbot/queue"
    q = Path(raw).expanduser()
    q.mkdir(parents=True, exist_ok=True)
    return q


def cmd_add(args):
    q = queue_dir(args)
    command = list(args.command)
    if command and command[0] == "--":
        command = command[1:]
    if not command:
        print("error: no command given after --", file=sys.stderr)
        return 2
    base = f"{args.prio:03d}-{int(time.time())}-{args.name}"
    (q / f"{base}.job").write_text(shlex.join(command) + "\n")
    print("queued")
    return 0


def cmd_run(args):
    q = queue_dir(args)
    lock_fh = open(q.parent / "queue.lock", "w")
    try:
        fcntl.flock(lock_fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        print("runner already active")
        return 1
    while True:
        jobs = sorted(q.glob("*.job"), key=lambda p: p.name)
        if not jobs:
            break
        job = jobs[0]
        base = job.name[: -len(".job")]
        run_file = q / f"{base}.run"
        job.rename(run_file)
        (q / f"{base}.start").write_text(f"{int(time.time())}\n")
        command = run_file.read_text()
        with open(q / f"{base}.log", "w") as log:
            code = subprocess.run(["bash", "-c", command], stdout=log, stderr=subprocess.STDOUT).returncode
            log.write(f"exit={code}\n")
        (q / f"{base}.end").write_text(f"{int(time.time())}\n")
        run_file.rename(q / f"{base}.done")
    return 0


def cmd_list(args):
    q = queue_dir(args)
    for ext in (".job", ".run", ".done"):
        for f in sorted(q.glob(f"*{ext}"), key=lambda p: p.name):
            base = f.name[: -len(ext)]
            log = q / f"{base}.log"
            last = ""
            if log.exists():
                lines = log.read_text().splitlines()
                last = lines[-1] if lines else ""
            print(f"{ext.lstrip('.')} {base} {last}")
    return 0


def main(argv):
    parser = argparse.ArgumentParser(prog="build-queue.py", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--queue", help="queue directory (default ~/Projects/buildbot/queue or $BQ_QUEUE)")
    sub = parser.add_subparsers(dest="command", required=True)

    add = sub.add_parser("add", help="queue a job")
    add.add_argument("prio", type=int, help="lower runs first")
    add.add_argument("name", help="job label")
    add.add_argument("command", nargs=argparse.REMAINDER, help="command after --")
    add.set_defaults(func=cmd_add)

    run = sub.add_parser("run", help="run queued jobs (single runner)")
    run.set_defaults(func=cmd_run)

    lst = sub.add_parser("list", help="show jobs")
    lst.set_defaults(func=cmd_list)

    args = parser.parse_args(argv)
    sys.exit(args.func(args))


if __name__ == "__main__":
    main(sys.argv[1:])
