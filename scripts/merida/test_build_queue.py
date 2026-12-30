#!/usr/bin/env python3
"""Test for scripts/merida/build-queue.py using a temporary queue directory (no real builds)."""
import os
import subprocess
import tempfile
import time
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "build-queue.py"


def sh(*args, env=None):
    return subprocess.run(args, env=env, capture_output=True, text=True)


def main():
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        queue = tmp / "queue"
        order = tmp / "order.txt"
        env = {**os.environ, "BQ_QUEUE": str(queue)}

        # add two jobs: prio 5 then prio 1
        r = sh(str(SCRIPT), "add", "5", "five", "--", "bash", "-c", f"echo five >> {order}", env=env)
        assert r.returncode == 0 and "queued" in r.stdout, r
        r = sh(str(SCRIPT), "add", "1", "one", "--", "bash", "-c", f"echo one >> {order}", env=env)
        assert r.returncode == 0, r

        # a .job file exists for each, with the <prio:03d>-<epoch>-<name> layout
        jobs = sorted(queue.glob("*.job"))
        assert len(jobs) == 2, jobs
        names = [j.name for j in jobs]
        assert any(n.startswith("005-") and n.endswith("-five.job") for n in names), names
        assert any(n.startswith("001-") and n.endswith("-one.job") for n in names), names

        # list shows both as waiting
        r = sh(str(SCRIPT), "list", env=env)
        assert r.returncode == 0 and "one" in r.stdout and "five" in r.stdout, r.stdout

        # run processes both, lowest prio first
        r = sh(str(SCRIPT), "run", env=env)
        assert r.returncode == 0, r
        assert order.read_text() == "one\nfive\n", order.read_text()

        # lifecycle: both done, nothing waiting or running left
        dones = sorted(queue.glob("*.done"))
        assert len(dones) == 2, dones
        assert not list(queue.glob("*.job")), "jobs should be consumed"
        assert not list(queue.glob("*.run")), "no .run left behind"
        for d in dones:
            base = d.name[: -len(".done")]
            assert (queue / f"{base}.start").exists()
            assert (queue / f"{base}.end").exists()
            assert "exit=0" in (queue / f"{base}.log").read_text()

        # list now reports them done
        r = sh(str(SCRIPT), "list", env=env)
        assert "done" in r.stdout, r.stdout

        # a failing job records its non-zero exit code
        sh(str(SCRIPT), "add", "2", "fail", "--", "bash", "-c", "exit 3", env=env)
        sh(str(SCRIPT), "run", env=env)
        fail_logs = [p for p in queue.glob("*-fail.log")]
        assert fail_logs and "exit=3" in fail_logs[0].read_text(), fail_logs

        # single runner: a slow job holds the lock, a second runner refuses
        sh(str(SCRIPT), "add", "1", "slow", "--", "bash", "-c", "sleep 3", env=env)
        proc = subprocess.Popen([str(SCRIPT), "run"], env=env, stdout=subprocess.DEVNULL)
        deadline = time.time() + 5
        while not list(queue.glob("*.run")) and time.time() < deadline:
            time.sleep(0.1)
        assert list(queue.glob("*.run")), "slow job was not picked up"
        r2 = sh(str(SCRIPT), "run", env=env)
        assert r2.returncode == 1 and "runner already active" in r2.stdout, r2
        proc.wait()


if __name__ == "__main__":
    main()
    print("ok")
