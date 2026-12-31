#!/usr/bin/env python3
"""run-release.py – list and launch prime-agent release drops.

Usage:
  run-release.py                     interactive list (TTY) or --list (non-TTY)
  run-release.py <name|next|current> [-- <args>]  run a named drop
  run-release.py --list              print table and exit
  run-release.py --info <name>       print BUILD.txt and exit
  run-release.py --bin <name> <drop> run another binary from the drop (default pa-merida)
  run-release.py --state <dir>       set per-drop state dir (--state auto for default)
  run-release.py --selftest          run internal self-test and exit
"""
import argparse
import difflib
import os
import re
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Optional


# ---------------------------------------------------------------------------
# Releases directory resolution
# ---------------------------------------------------------------------------

def releases_dir() -> Path:
    env = os.environ.get("PA_RELEASES_DIR")
    if env:
        return Path(env)
    cfg = Path("~/.config/prime-agent/releases-dir").expanduser()
    if cfg.exists():
        text = cfg.read_text().strip()
        if text:
            return Path(text)
    return Path("/mnt/data/releases/prime-agent")


# ---------------------------------------------------------------------------
# BUILD.txt parsing
# ---------------------------------------------------------------------------

def parse_build_txt(path: Path) -> dict:
    meta = {}
    if not path.exists():
        return meta
    for line in path.read_text().splitlines():
        if line.startswith("# "):
            m = re.match(r"^# (\w+): ?(.*)", line)
            if m:
                meta[m.group(1)] = m.group(2).strip()
    return meta


# ---------------------------------------------------------------------------
# Drop discovery
# ---------------------------------------------------------------------------

_WORD_RE = re.compile(r"^[a-z]+-[a-z]+$")
_TS_RE   = re.compile(r"^\d{4}-\d{2}-\d{2}$|^\d{8}-\d{6}$")


def is_word_drop(name: str) -> bool:
    return bool(_WORD_RE.match(name))


def is_ts_drop(name: str) -> bool:
    return bool(_TS_RE.match(name))


def load_drops(rdir: Path, include_old: bool = False) -> list:
    """Return list of drop dicts, newest built_at first, undated last."""
    if not rdir.exists():
        return []

    # Resolve symlink channels
    channels: dict = {}
    for sym in ("next", "current"):
        p = rdir / sym
        if p.is_symlink():
            try:
                target = os.readlink(p)
                name = Path(target).name
                channels[name] = channels.get(name, "") + f"[{sym}]"
            except OSError:
                pass

    drops = []

    for entry in rdir.iterdir():
        name = entry.name
        if entry.is_symlink() or not entry.is_dir():
            continue
        if name in ("old", "retired") and not include_old:
            continue
        if not (is_word_drop(name) or is_ts_drop(name)):
            continue

        meta = parse_build_txt(entry / "BUILD.txt")
        if not meta.get("built_at"):
            mtime = datetime.fromtimestamp(entry.stat().st_mtime, tz=timezone.utc)
            meta["built_at"] = mtime.strftime("%Y-%m-%dT%H:%M:%SZ")
        drop = {
            "name":     name,
            "path":     entry,
            "version":  meta.get("version", ""),
            "commit":   meta.get("commit", ""),
            "dirty":    meta.get("dirty", "no").lower() == "yes",
            "built_at": meta.get("built_at", ""),
            "branch":   meta.get("branch", ""),
            "tags":     channels.get(name, ""),
            "meta_raw": meta,
        }
        drops.append(drop)

    drops.sort(key=lambda d: built_at_sort_key(d["built_at"]), reverse=True)
    return drops


# ---------------------------------------------------------------------------
# Table formatting
# ---------------------------------------------------------------------------

def short_commit(c: str) -> str:
    return c[:12] if c else ""


_BUILT_AT_RE = re.compile(r"^(\d{4}-\d{2}-\d{2})(?:[T ](\d{2}:\d{2}:\d{2}))?")


def built_at_sort_key(s: str) -> str:
    m = _BUILT_AT_RE.match(s)
    if not m:
        return ""
    return f"{m.group(1)}T{m.group(2) or '00:00:00'}"


def fmt_built_at(s: str) -> str:
    m = _BUILT_AT_RE.match(s)
    return m.group(1) if m else "-"


def table_rows(drops: list) -> list:
    rows = []
    for d in drops:
        dirty = "*" if d["dirty"] else " "
        tags  = d["tags"] or ""
        rows.append(
            f"{dirty}{d['name']:<20} {d['version']:<10} "
            f"{short_commit(d['commit']):<13} {fmt_built_at(d['built_at']):<17} {tags}"
        )
    return rows


def print_table(drops: list):
    header = f" {'name':<20} {'version':<10} {'commit':<13} {'built_at':<17} tags"
    print(header)
    print("-" * len(header))
    use_ansi_green = sys.stdout.isatty() and "NO_COLOR" not in os.environ
    for drop, row in zip(drops, table_rows(drops)):
        if use_ansi_green and drop["tags"]:
            print(f"\x1b[32m{row}\x1b[0m")
        else:
            print(row)


# ---------------------------------------------------------------------------
# Name resolution
# ---------------------------------------------------------------------------

def resolve_name(name: str, drops: list, rdir: Path) -> Optional[dict]:
    if name in ("next", "current"):
        p = rdir / name
        if p.is_symlink():
            target = Path(os.readlink(p)).name
            name = target
        else:
            return None
    for d in drops:
        if d["name"] == name:
            return d
    matches = [d for d in drops if d["name"].startswith(name)]
    if len(matches) == 1:
        return matches[0]
    return None


def closest_names(name: str, drops: list) -> list:
    names = [d["name"] for d in drops]
    return difflib.get_close_matches(name, names, n=5, cutoff=0.4) or names[:5]


# ---------------------------------------------------------------------------
# Isolated launch — reuses mtest.sh (single source of truth for the private env)
# ---------------------------------------------------------------------------

MTSH = Path(__file__).resolve().parent / "mtest.sh"
DEFAULT_BIN = "pa-merida"
DEFAULT_MODE = "live-auth"


def isolated_root(drop: dict, state_dir: Optional[str]) -> Path:
    """Private mtest root for this drop: --state override, else per-drop default."""
    if state_dir and state_dir != "auto":
        return Path(state_dir)
    return Path(f"/mnt/data/releases/cfg/prime/{drop['name']}")


def isolated_plan(drop: dict, state_dir: Optional[str], bin_name: str, lite: bool) -> dict:
    root = isolated_root(drop, state_dir)
    return {
        "root":   root,
        "socket": root / "daemon.sock",
        "binary": drop["path"] / bin_name,
        "mode":   "lite" if lite else DEFAULT_MODE,
    }


def run_drop(drop: dict, extra_args: list, state_dir: Optional[str],
             bin_name: str = DEFAULT_BIN, lite: bool = False):
    plan = isolated_plan(drop, state_dir, bin_name, lite)
    binary = plan["binary"]
    if not binary.exists():
        print(f"error: binary not found: {binary}", file=sys.stderr)
        sys.exit(1)
    if not MTSH.exists():
        print(f"error: mtest.sh not found: {MTSH}", file=sys.stderr)
        sys.exit(1)
    commit = short_commit(drop["commit"])
    print(f"▶  {drop['name']}  commit={commit}")
    print(f"  isolated root: {plan['root']}")
    print(f"  socket:        {plan['socket']}")
    print(f"  auth mode:     {plan['mode']}")
    cmd = [str(MTSH), "run", f"--{plan['mode']}", str(binary)]
    if extra_args:
        cmd += ["--"] + extra_args
    os.environ["MTEST_DIR"] = str(plan["root"])
    os.execv(str(MTSH), cmd)


# ---------------------------------------------------------------------------
# Curses interactive UI
# ---------------------------------------------------------------------------

HINT_LIST = "↑↓ move  Enter=run  i=info  q=quit"
HINT_INFO = "↑↓/PgUp/PgDn/Home/End scroll  Esc/q=back"


def run_curses_ui(drops: list, state_dir: Optional[str], bin_name: str = DEFAULT_BIN, lite: bool = False):
    if not drops:
        print("No drops found.")
        return

    os.environ.setdefault("ESCDELAY", "25")

    import curses

    rows = table_rows(drops)

    def _ui(stdscr):
        curses.curs_set(0)
        try:
            curses.set_escdelay(25)
        except AttributeError:
            pass
        has_colors = curses.has_colors()
        if has_colors:
            curses.start_color()
            curses.use_default_colors()
            curses.init_pair(1, curses.COLOR_BLACK, curses.COLOR_CYAN)
            curses.init_pair(2, curses.COLOR_CYAN,  -1)
            curses.init_pair(3, curses.COLOR_WHITE, -1)
            curses.init_pair(4, curses.COLOR_GREEN, -1)
        header_attr = curses.color_pair(2) | curses.A_BOLD if has_colors else curses.A_BOLD
        hint_attr = curses.color_pair(3) if has_colors else 0

        sel = 0

        def draw_list():
            stdscr.erase()
            h, w = stdscr.getmaxyx()
            header = f" {'name':<20} {'version':<10} {'commit':<13} {'built_at':<17} tags"
            stdscr.addnstr(0, 0, header[:w], w, header_attr)
            for i, row in enumerate(rows):
                y = i + 1
                if y >= h - 1:
                    break
                if i == sel:
                    attr = curses.color_pair(1) if has_colors else curses.A_REVERSE
                elif drops[i]["tags"] and has_colors:
                    attr = curses.color_pair(4)
                else:
                    attr = 0
                stdscr.addnstr(y, 0, row[:w], w, attr)
            stdscr.addnstr(h - 1, 0, HINT_LIST[:w], w, hint_attr)
            stdscr.refresh()

        def show_info(drop: dict):
            build_path = drop["path"] / "BUILD.txt"
            content = build_path.read_text() if build_path.exists() else "(no BUILD.txt)"
            lines = content.splitlines()
            scroll = 0

            while True:
                h, w = stdscr.getmaxyx()
                body_h = h - 2
                max_scroll = max(0, len(lines) - body_h)
                stdscr.erase()
                title = f" BUILD.txt — {drop['name']} "
                stdscr.addnstr(0, 0, title[:w], w, header_attr)
                for i in range(body_h):
                    li = scroll + i
                    if li < len(lines):
                        stdscr.addnstr(i + 1, 0, lines[li][:w], w)
                stdscr.addnstr(h - 1, 0, HINT_INFO[:w], w, hint_attr)
                stdscr.refresh()

                ch = stdscr.getch()
                if ch in (ord('q'), 27):        # q or Esc = back
                    break
                elif ch == curses.KEY_UP:
                    scroll = max(0, scroll - 1)
                elif ch == curses.KEY_DOWN:
                    scroll = min(max_scroll, scroll + 1)
                elif ch == curses.KEY_PPAGE:
                    scroll = max(0, scroll - body_h)
                elif ch == curses.KEY_NPAGE:
                    scroll = min(max_scroll, scroll + body_h)
                elif ch == curses.KEY_HOME:
                    scroll = 0
                elif ch == curses.KEY_END:
                    scroll = max_scroll

        while True:
            draw_list()
            ch = stdscr.getch()
            n = len(drops)
            if ch == curses.KEY_UP:
                sel = (sel - 1) % n
            elif ch == curses.KEY_DOWN:
                sel = (sel + 1) % n
            elif ch in (ord('\n'), ord('\r'), curses.KEY_ENTER):
                curses.endwin()
                run_drop(drops[sel], [], state_dir, bin_name, lite)
                return
            elif ch == ord('i'):
                show_info(drops[sel])
            elif ch == ord('q'):
                break

    curses.wrapper(_ui)


# ---------------------------------------------------------------------------
# Self-test
# ---------------------------------------------------------------------------

def run_selftest():
    import subprocess
    import stat
    import tempfile

    print("selftest: creating temp releases dir…")
    with tempfile.TemporaryDirectory() as tmp:
        rdir = Path(tmp)

        for idx, (dname, built) in enumerate([
            ("alice-wonder", "2026-12-18T10:00:00Z"),
            ("bob-builder",  "2026-12-19T12:00:00Z"),
        ]):
            d = rdir / dname
            d.mkdir()
            (d / "BUILD.txt").write_text(
                f"# commit: {'a' * 40}\n"
                f"# branch: release/test\n"
                f"# dirty: no\n"
                f"# version: 0.0.{idx+1}\n"
                f"# built_at: {built}\n"
                f"# written_by: test\n"
                f"# name: {dname}\n"
            )
            for bname in ("pa-merida", "prime-agent"):
                fake = d / bname
                fake.write_text(
                    "#!/bin/sh\n"
                    f'echo "BIN={bname}"\n'
                    'echo "PATH_HEAD=$(echo $PATH | cut -d: -f1)"\n'
                    'echo "ARGS=$@"\n'
                    'echo "AGENT_DIR=${PRIME_AGENT_CODING_AGENT_DIR:-unset}"\n'
                    'echo "SOCK=${PRIME_AGENT_DAEMON_SOCKET:-unset}"\n'
                )
                fake.chmod(fake.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

        # fake daemon: binds the socket, records its env, sleeps (never the live daemon)
        fake_daemon = Path(tmp) / "fake-daemon.py"
        fake_daemon.write_text(
            "#!/usr/bin/env python3\n"
            "import os, socket, sys, time\n"
            "sock = sys.argv[sys.argv.index('--daemon-socket') + 1]\n"
            "s = socket.socket(socket.AF_UNIX)\n"
            "s.bind(sock)\n"
            "s.listen(1)\n"
            "keys = ['PRIME_AGENT_CODING_AGENT_DIR', 'PRIME_AGENT_DAEMON_SOCKET',\n"
            "        'PRIME_AGENT_INTERNAL_DAEMON_WORKER_SCRIPT', 'HOME']\n"
            "with open(sock + '.env', 'w') as f:\n"
            "    for k in keys:\n"
            "        f.write(k + '=' + os.environ.get(k, '') + chr(10))\n"
            "print('faux-daemon ready', flush=True)\n"
            "time.sleep(300)\n"
        )
        fake_daemon.chmod(0o755)

        (rdir / "next").symlink_to("bob-builder")
        (rdir / "current").symlink_to("alice-wonder")

        tmpstate = Path(tmp) / "state-alice"
        env    = {**os.environ, "PA_RELEASES_DIR": str(rdir), "MTEST_DAEMON": str(fake_daemon)}
        script = Path(__file__).resolve()

        def run(*a, **kw):
            return subprocess.run(
                [sys.executable, str(script)] + list(a),
                env=env, capture_output=True, text=True, **kw
            )

        def run_isolated(*a):
            # isolated launch through mtest.sh: fake daemon, lite mode, throwaway root
            return run("--lite", "--state", str(tmpstate), *a)

        # 1. list order
        r = run("--list")
        assert r.returncode == 0, f"--list failed: {r.stderr}"
        data_lines = [l for l in r.stdout.splitlines() if l.strip() and not l.startswith((" name", "-"))]
        names = [l.split()[0].lstrip("* ") for l in data_lines]
        assert names[0] == "bob-builder",  f"order wrong: {names}"
        assert names[1] == "alice-wonder", f"order wrong: {names}"
        print("  PASS: --list order (bob newer first)")

        # 1a. next/current markers, with no ANSI on non-TTY
        bob_row = next(l for l in data_lines if "bob-builder" in l)
        alice_row = next(l for l in data_lines if "alice-wonder" in l)
        assert bob_row.endswith("[next]"), bob_row
        assert alice_row.endswith("[current]"), alice_row
        assert "\x1b" not in r.stdout, f"unexpected ANSI: {r.stdout!r}"
        print("  PASS: --list marks next/current, no ANSI on non-TTY")

        # 1b. date order across word and timestamp drops, free text, missing BUILD.txt
        with tempfile.TemporaryDirectory() as tmp2:
            r2 = Path(tmp2)
            for dname, built in [
                ("old-word", "2026-12-18T10:00:00Z"),
                ("20261219-060000", "2026-12-19T06:00:00Z"),
                ("free-text", "2026-12-20 (mbpro.local, cargo build)"),
            ]:
                (r2 / dname).mkdir()
                (r2 / dname / "BUILD.txt").write_text(f"# built_at: {built}\n")
            (r2 / "no-build").mkdir()
            drops = load_drops(r2)
            assert [d["name"] for d in drops] == ["no-build", "free-text", "20261219-060000", "old-word"], drops
            assert fmt_built_at("2026-12-20 (mbpro.local, cargo build)") == "2026-12-20"
            assert fmt_built_at("") == "-"
            print("  PASS: date order across drop kinds, free text, no BUILD.txt")

        # 2. --info exact
        r = run("--info", "bob-builder")
        assert r.returncode == 0
        assert "0.0.2" in r.stdout
        print("  PASS: --info exact name")

        # 3. next symlink
        r = run("--info", "next")
        assert r.returncode == 0
        assert "0.0.2" in r.stdout
        print("  PASS: --info next resolves symlink")

        # 4. unknown name -> exit 2
        r = run("--info", "zzz-unknown")
        assert r.returncode == 2, f"expected exit 2, got {r.returncode}"
        print("  PASS: unknown name exits 2")

        # 5. --state auto path
        r = run("alice-wonder", "--state", "auto", "--dry-run-state")
        assert r.returncode == 0, f"dry-run-state: {r.stderr}"
        assert "alice-wonder" in r.stdout, f"state path: {r.stdout}"
        print("  PASS: --state auto contains drop name")

        # 5a. default dry-run is isolated: per-drop root + private socket, no live ~/.prime
        r = run("alice-wonder", "--dry-run-state")
        assert r.returncode == 0, f"dry-run-state: {r.stderr}"
        assert "root:   /mnt/data/releases/cfg/prime/alice-wonder" in r.stdout, r.stdout
        assert "socket: /mnt/data/releases/cfg/prime/alice-wonder/daemon.sock" in r.stdout, r.stdout
        assert "mode:   live-auth" in r.stdout, r.stdout
        live_prime = str(Path.home() / ".prime")
        assert live_prime not in r.stdout, f"live ~/.prime referenced: {r.stdout}"
        print("  PASS: default dry-run is isolated (root + socket, no live ~/.prime)")

        # 6. non-TTY no-arg prints list
        r = run()
        assert r.returncode == 0, f"non-TTY: {r.stderr}"
        assert "alice" in r.stdout or "bob" in r.stdout
        print("  PASS: non-TTY no-arg prints list")

        # 7. isolated launch: args passed through, isolated env reaches the binary
        r = run_isolated("alice-wonder", "--", "--headless", "-p", "hi")
        assert r.returncode == 0, f"isolated run: {r.stderr}"
        assert "--headless -p hi" in r.stdout, f"arg passthrough: {r.stdout!r}"
        assert f"AGENT_DIR={tmpstate}/agent" in r.stdout, f"isolated agent dir: {r.stdout!r}"
        assert f"SOCK={tmpstate}/daemon.sock" in r.stdout, f"isolated socket: {r.stdout!r}"
        print("  PASS: isolated launch, args passed through, private agent dir + socket")

        # 7a. the private daemon saw the isolated env, not the live one
        daemon_env = (tmpstate / "daemon.sock.env").read_text()
        assert f"PRIME_AGENT_CODING_AGENT_DIR={tmpstate}/agent" in daemon_env, daemon_env
        assert f"PRIME_AGENT_DAEMON_SOCKET={tmpstate}/daemon.sock" in daemon_env, daemon_env
        assert f"HOME={tmpstate}/home" in daemon_env, daemon_env
        assert "PRIME_AGENT_INTERNAL_DAEMON_WORKER_SCRIPT=" in daemon_env, daemon_env
        live_prime = str(Path.home() / ".prime")
        assert live_prime not in daemon_env, f"daemon saw live ~/.prime: {daemon_env}"
        print("  PASS: private daemon env isolated (agent dir, socket, HOME, faux worker)")

        # 8. default binary is pa-merida; --bin picks another
        r = run_isolated("alice-wonder")
        assert "BIN=pa-merida" in r.stdout, f"default bin: {r.stdout!r} {r.stderr!r}"
        r = run_isolated("--bin", "prime-agent", "alice-wonder")
        assert "BIN=prime-agent" in r.stdout, f"--bin: {r.stdout!r} {r.stderr!r}"
        r = run_isolated("--bin", "nope", "alice-wonder")
        assert r.returncode == 1 and "binary not found" in r.stderr, f"missing bin: {r.returncode} {r.stderr!r}"
        print("  PASS: default bin pa-merida, --bin prime-agent, missing bin errors")

        # 9. curses module importable (smoke)
        import curses as _c
        print("  PASS: curses importable")

        # 10. scan-errors.sh: clean log passes, ERROR line fails and is recorded
        import subprocess as _sp
        scan = Path(__file__).with_name("scan-errors.sh")
        logd = Path(tmp) / "scan"
        logd.mkdir()
        (logd / "ok.log").write_text("2026 INFO a: fine\n2026 WARN a: meh\n")
        (logd / "bad.log").write_text("2026 INFO a: fine\n2026 ERROR bevy: boom\n")
        r = _sp.run([str(scan), str(logd / "o1"), str(logd / "ok.log")], capture_output=True, text=True)
        assert r.returncode == 0, f"scan clean: {r.returncode} {r.stderr!r}"
        r = _sp.run([str(scan), str(logd / "o2"), str(logd / "ok.log"), str(logd / "bad.log")], capture_output=True, text=True)
        assert r.returncode == 1 and "boom" in (logd / "o2" / "errors.txt").read_text(), f"scan bad: {r.returncode} {r.stderr!r}"
        print("  PASS: scan-errors.sh clean passes, ERROR fails")

        print("selftest: ALL PASSED")


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def main():
    dry_run_state = "--dry-run-state" in sys.argv
    if dry_run_state:
        sys.argv.remove("--dry-run-state")

    p = argparse.ArgumentParser(
        prog="run-release.py",
        description="List and launch prime-agent release drops.",
    )
    p.add_argument("name",   nargs="?",           help="Drop name, 'next', or 'current'")
    p.add_argument("--list", action="store_true", help="Print table and exit")
    p.add_argument("--info", metavar="NAME",      help="Print BUILD.txt for a drop and exit")
    p.add_argument("--state", metavar="DIR",      help="Isolated root override; 'auto' or omitted = per-drop /mnt/data/releases/cfg/prime/<name>/")
    p.add_argument("--lite",  action="store_true", help="Run with the faux model instead of live auth")
    p.add_argument("--all",  action="store_true", help="Include timestamp-named drops")
    p.add_argument("--bin",  default=DEFAULT_BIN, metavar="NAME", help=f"Binary in the drop to run (default {DEFAULT_BIN})")
    p.add_argument("--selftest", action="store_true", help="Run self-test and exit")

    # Split off everything after '--' before argparse sees it
    argv = sys.argv[1:]
    if "--" in argv:
        split = argv.index("--")
        extra = argv[split + 1:]
        argv  = argv[:split]
    else:
        extra = []
    if dry_run_state and "--dry-run-state" in argv:
        argv.remove("--dry-run-state")
    args = p.parse_args(argv)

    if args.selftest:
        run_selftest()
        sys.exit(0)

    rdir  = releases_dir()
    drops = load_drops(rdir, include_old=args.all)


    if args.info:
        drop = resolve_name(args.info, drops, rdir)
        if drop is None:
            print(f"error: unknown drop '{args.info}'", file=sys.stderr)
            closest = closest_names(args.info, drops)
            if closest:
                print("  closest: " + ", ".join(closest), file=sys.stderr)
            sys.exit(2)
        build_path = drop["path"] / "BUILD.txt"
        print(build_path.read_text() if build_path.exists() else "(no BUILD.txt)")
        sys.exit(0)

    if args.list or (not args.name and not sys.stdin.isatty()):
        print_table(drops)
        sys.exit(0)

    if args.name:
        drop = resolve_name(args.name, drops, rdir)
        if drop is None:
            print(f"error: unknown drop '{args.name}'", file=sys.stderr)
            closest = closest_names(args.name, drops)
            if closest:
                print("  closest: " + ", ".join(closest), file=sys.stderr)
            sys.exit(2)
        if dry_run_state:
            plan = isolated_plan(drop, args.state, args.bin, args.lite)
            print(f"root:   {plan['root']}")
            print(f"socket: {plan['socket']}")
            print(f"mode:   {plan['mode']}")
            print(f"binary: {plan['binary']}")
            sys.exit(0)
        run_drop(drop, extra, args.state, args.bin, args.lite)
        return

    # Interactive TTY mode
    if not drops:
        print("No drops found in", rdir)
        sys.exit(1)
    run_curses_ui(drops, args.state, args.bin, args.lite)


if __name__ == "__main__":
    main()
