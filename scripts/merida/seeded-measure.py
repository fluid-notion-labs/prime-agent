#!/usr/bin/env python3
"""Measure a seeded pa-merida run dir (see run.sh): idle fps, row growth, streaming.

usage: seeded-measure.py RUN_DIR OUT_DIR [--sizes 50,2000,20000] [--tps 400] [--stream-words 3000]
Drives only the private headless sway and private daemon that RUN_DIR/run.sh starts.
"""
import argparse, json, os, re, socket, subprocess, sys, time

STAT = re.compile(
    r"frames root=(\d+) transcript=(\d+) rebuilds=(\d+) transcript_ms=([\d.]+) transcript_max_ms=([\d.]+) "
    r"row_updates=(\d+) rows_copied=(\d+) gap_max_ms=([\d.]+) gap>16=(\d+) gap>100=(\d+) cpu_proc=(\d+)% cpu_main=(\d+)%"
)
FIELDS = ["root", "transcript", "rebuilds", "transcript_ms", "transcript_max_ms", "row_updates",
          "rows_copied", "gap_max_ms", "gap16", "gap100", "cpu_proc", "cpu_main"]
PROTOCOL = {"name": "prime-agent.daemon", "version": 7}


def parse_stat(line):
    m = STAT.search(line)
    return dict(zip(FIELDS, (float(x) for x in m.groups()))) if m else None


def summarize(rows):
    """Per-second stat lines -> one summary: sums for counters, max for gaps/cpu, mean for cpu."""
    if not rows:
        return {"seconds": 0}
    n = len(rows)
    return {
        "seconds": n,
        "paints_per_s": sum(r["root"] for r in rows) / n,
        "row_updates_per_s": sum(r["row_updates"] for r in rows) / n,
        "rows_copied_per_s": sum(r["rows_copied"] for r in rows) / n,
        "transcript_ms_per_s": sum(r["transcript_ms"] for r in rows) / n,
        "transcript_max_ms": max(r["transcript_max_ms"] for r in rows),
        "gap_max_ms": max(r["gap_max_ms"] for r in rows),
        "gap_over_16": sum(r["gap16"] for r in rows),
        "gap_over_100": sum(r["gap100"] for r in rows),
        "cpu_proc_mean": sum(r["cpu_proc"] for r in rows) / n,
        "cpu_main_mean": sum(r["cpu_main"] for r in rows) / n,
        "cpu_main_max": max(r["cpu_main"] for r in rows),
    }


class Run:
    def __init__(self, run_dir, out_dir):
        self.run, self.out = run_dir, out_dir
        self.env = os.path.join(run_dir, "env")
        self.log = os.path.join(run_dir, "logs", "merida.log")
        self.sock = os.path.join(self.env, "daemon.sock")
        os.makedirs(out_dir, exist_ok=True)

    def sh(self, *args, env=None, timeout=300):
        e = dict(os.environ, **(env or {}))
        return subprocess.run(args, cwd=self.run, env=e, capture_output=True, text=True, timeout=timeout).stdout

    def lines_since(self, offset):
        with open(self.log, "rb") as f:
            f.seek(offset)
            data = f.read()
        return offset + len(data), data.decode(errors="replace").splitlines()

    def window(self, seconds):
        """Collect stat lines for `seconds` of wall time."""
        offset = os.path.getsize(self.log)
        end, rows = time.time() + seconds, []
        while time.time() < end:
            time.sleep(0.25)
            offset, lines = self.lines_since(offset)
            rows += [s for s in map(parse_stat, lines) if s]
        return rows

    def rpc(self, command, wait=60):
        s = socket.socket(socket.AF_UNIX)
        s.settimeout(wait)
        s.connect(self.sock)
        f = s.makefile("rw")
        f.write(json.dumps({"type": "command", "id": "m", "protocol": PROTOCOL, "command": command}) + "\n")
        f.flush()
        while True:
            d = json.loads(f.readline())
            if d.get("id") == "m":
                s.close()
                return d

    def session(self):
        return open(os.path.join(self.env, "session.id")).read().strip()

    def message_count(self, sid):
        d = self.rpc({"type": "list"})
        return next(x["messageCount"] for x in d["data"]["sessions"] if x["activeSessionId"] == sid)

    def prompts(self, sid, n, batch=50):
        """Send n prompts in batches; the daemon queue is bounded, so wait for each batch to finish."""
        s = socket.socket(socket.AF_UNIX)
        s.settimeout(120)
        s.connect(self.sock)
        f = s.makefile("rw")
        base = self.message_count(sid)
        sent = 0
        while sent < n:
            count = min(batch, n - sent)
            for i in range(count):
                f.write(json.dumps({"type": "command", "id": f"p{sent + i}", "protocol": PROTOCOL, "command": {
                    "type": "prompt", "activeSessionId": sid, "message": f"q{sent + i}",
                    "input": {"queueIfBusy": True, "streamingBehavior": "followUp"}}}) + "\n")
            f.flush()
            acked = 0
            while acked < count:
                d = json.loads(f.readline())
                if str(d.get("id", "")).startswith("p"):
                    acked += 1
                    if not d.get("success"):
                        raise RuntimeError(f"prompt rejected: {d.get('error')}")
            sent += count
            while self.message_count(sid) < base + 2 * sent:
                time.sleep(0.2)
        s.close()

    def shot(self, name):
        path = os.path.join(self.out, name)
        self.sh("./run.sh", "shot", path)
        return path

    def sway(self, *args):
        sock = next(os.path.join(self.env, "xdg", "run", x) for x in os.listdir(os.path.join(self.env, "xdg", "run")) if x.startswith("sway-ipc"))
        # foot inherits the pipe of an `exec`, so never wait on its stdout.
        return subprocess.run(["swaymsg", "-s", sock, *args], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode


def measure_size(run, rows_target, tps, stream_words):
    fill = rows_target // 2
    out = {"rows": rows_target}
    run.sh("./run.sh", "up", env={"FAUX_TPS": str(tps), "FAUX_FILL": str(fill), "FAUX_REPLY_WORDS": str(stream_words)})
    time.sleep(2)
    sid = run.session()
    out["idle_empty_focused"] = summarize(run.window(8))
    t0 = time.time()
    if fill:
        grow = []
        offset = os.path.getsize(run.log)
        run.prompts(sid, fill)
        time.sleep(3)
        offset, lines = run.lines_since(offset)
        grow += [s for s in map(parse_stat, lines) if s]
        out["growth"] = dict(summarize([g for g in grow if g["row_updates"] > 0]), wall_s=round(time.time() - t0, 1))
    out["idle_loaded_focused"] = summarize(run.window(8))
    run.sway("exec", "foot")
    time.sleep(3)
    out["idle_loaded_unfocused"] = summarize(run.window(8))
    run.sway("[app_id=foot] kill")
    time.sleep(2)
    run.rpc({"type": "prompt", "activeSessionId": sid, "message": "stream please",
             "input": {"queueIfBusy": True, "streamingBehavior": "followUp"}})
    time.sleep(3)
    out["stream_shot"] = run.shot(f"stream-{rows_target}.png")
    stream = run.window(12)
    out["stream"] = summarize([s for s in stream if s["row_updates"] > 0])
    out["stream_raw"] = stream
    return out


def grab(run):
    """Raw PPM bytes of the private compositor's screen."""
    env = dict(os.environ, XDG_RUNTIME_DIR=os.path.join(run.env, "xdg", "run"), WAYLAND_DISPLAY="wayland-1")
    return subprocess.run(["grim", "-t", "ppm", "-"], env=env, capture_output=True).stdout


def changed_fraction(a, b):
    step = 97
    pairs = list(zip(a[::step], b[::step]))
    return sum(1 for x, y in pairs if abs(x - y) > 24) / max(len(pairs), 1)


def measure_startup(run, boots):
    """Time from merida process start to the first screenshot that differs from the empty compositor."""
    results = []
    run.sh("./run.sh", "up", "--no-merida", env={"FAUX_TPS": "400", "FAUX_FILL": "0", "FAUX_REPLY_WORDS": "100"})
    pid_file = os.path.join(run.env, "merida.pid")
    base = grab(run)
    for i in range(boots):
        if os.path.exists(pid_file):
            os.remove(pid_file)
        proc = subprocess.Popen(["./run.sh", "merida"], cwd=run.run, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        while not os.path.exists(pid_file):
            time.sleep(0.01)
        t0 = time.time()
        first = ready = None
        while time.time() - t0 < 15 and not (first and ready):
            if first is None:
                if changed_fraction(base, grab(run)) > 0.2:
                    first = time.time() - t0
            if ready is None and "pa-merida ready" in open(run.log).read():
                ready = time.time() - t0
            time.sleep(0.02)
        time.sleep(5)
        stats = [s for s in map(parse_stat, open(run.log).read().splitlines()) if s]
        results.append({"first_paint_s": first, "ready_s": ready, "first_stat_lines": stats[:3]})
        proc.wait(timeout=30)
    run.sh("./run.sh", "down")
    return results


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run_dir")
    ap.add_argument("out_dir")
    ap.add_argument("--sizes", default="50,2000,20000")
    ap.add_argument("--tps", type=int, default=400)
    ap.add_argument("--stream-words", type=int, default=3000)
    ap.add_argument("--startup", type=int, default=0, help="only measure this many cold starts (first paint)")
    a = ap.parse_args()
    run = Run(os.path.abspath(a.run_dir), os.path.abspath(a.out_dir))
    if a.startup:
        print(json.dumps(measure_startup(run, a.startup), indent=1))
        return
    results = []
    for size in (int(x) for x in a.sizes.split(",")):
        results.append(measure_size(run, size, a.tps, a.stream_words))
        json.dump(results, open(os.path.join(run.out, "results.json"), "w"), indent=1)
        run.sh("./run.sh", "down")
    print(json.dumps([{k: v for k, v in r.items() if k != "stream_raw"} for r in results], indent=1))


if __name__ == "__main__":
    sys.exit(main())
