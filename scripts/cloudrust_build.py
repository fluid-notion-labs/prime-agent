#!/usr/bin/env python3
"""cloudrust_build.py — remote Rust build with persistent workdir.

Providers:
  local-server   ssh to a LAN host (rsync --rsync flag, or git clone/fetch default)
  cloudflare     cloudrust CLI/API (Cloudflare Containers)

Usage — git mode (default; remote clones origin directly):
  python scripts/cloudrust_build.py --provider local-server \
      --origin git@github.com:org/repo.git --ref next-release \
      --remote-dir ~/.cloudrust-builds/prime-agent-next-release \
      --seed-target ~/Projects/nursery/prime-agent/target \
      --host mbpro.local --out ./dist

Usage — rsync mode (uncommitted local work):
  python scripts/cloudrust_build.py --provider local-server --rsync \
      --repo /path/to/crate --host mbpro.local --out ./dist

The script prints each lifecycle step with wall-time.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import time
from abc import ABC, abstractmethod
from dataclasses import dataclass, field
from pathlib import Path
from typing import Optional


# ---------------------------------------------------------------------------
# Timing helpers
# ---------------------------------------------------------------------------

_T0: float = 0.0


def _now() -> float:
    return time.monotonic()


def step(label: str) -> None:
    elapsed = _now() - _T0
    print(f"\n[{elapsed:6.1f}s] == {label} ==", flush=True)


def ok(msg: str) -> None:
    elapsed = _now() - _T0
    print(f"[{elapsed:6.1f}s]    OK  {msg}", flush=True)


def die(msg: str) -> None:
    elapsed = _now() - _T0
    print(f"[{elapsed:6.1f}s]  FAIL  {msg}", file=sys.stderr, flush=True)
    sys.exit(1)


def run(cmd: list[str], *, check: bool = True, capture: bool = False, **kw):
    if not capture:
        kw.setdefault("stdout", None)
        kw.setdefault("stderr", None)
    return subprocess.run(cmd, check=check, capture_output=capture, **kw)


# ---------------------------------------------------------------------------
# Provider interface
# ---------------------------------------------------------------------------

@dataclass
class BuildResult:
    binary_path: Path
    duration_s: float
    step_times: dict[str, float] = field(default_factory=dict)


class Provider(ABC):
    @abstractmethod
    def prepare(self) -> None:
        """Check connectivity; set up persistent connection."""

    @abstractmethod
    def sync_source(self, repo: Path) -> None:
        """Bring remote workdir to the right source state."""

    @abstractmethod
    def build(self, repo_name: str, jobs: Optional[int]) -> None:
        """Run cargo build --release on the remote."""

    @abstractmethod
    def fetch_artifact(self, repo_name: str, out_dir: Path) -> Path:
        """Copy the built binary locally; return its path."""

    @abstractmethod
    def cleanup(self) -> None:
        """Teardown (close connection; leave workdir for incremental)."""


# ---------------------------------------------------------------------------
# SSH / local-server provider
# ---------------------------------------------------------------------------

class SshProvider(Provider):
    """
    Builds on a LAN host via ssh.

    Default (git mode):
      Remote clones origin with `git clone --filter=blob:none`.
      Subsequent runs: `git fetch origin <ref>` then `git checkout --force --detach FETCH_HEAD`.
      No source is transferred from the local machine.
      --seed-target: on first run, cp -a <path> <remote-dir>/target (warm cache, read-only copy).

    --rsync mode:
      rsync local working tree to remote (for uncommitted changes).

    Speed:
      Persistent CARGO_TARGET_DIR across runs.
      SSH ControlMaster: one master connection reused for all calls.
      CARGO_INCREMENTAL=0, -j sized to host.
      Wall time and RAM at link step logged.
    """

    def __init__(
        self,
        host: str,
        ssh_key: Optional[str] = None,
        jobs: Optional[int] = None,
        remote_dir: Optional[str] = None,
        remote_base: str = "~/Projects/builds",
        project: Optional[str] = None,
        git_origin: Optional[str] = None,
        git_ref: str = "main",
        seed_target: Optional[str] = None,
        use_rsync: bool = False,
    ):
        self.host = host
        self.ssh_key = ssh_key
        self.jobs = jobs
        self.remote_dir = remote_dir       # explicit override; computed from remote_base+repo_name if None
        self.remote_base = remote_base
        self.project = project
        self.git_origin = git_origin
        self.git_ref = git_ref
        self.seed_target = seed_target
        self.use_rsync = use_rsync
        self._repo_name: str = ""
        self._ctl: Optional[str] = None    # SSH ControlMaster socket path

    def _ssh(self, cmd: str, capture: bool = False):
        args = ["ssh"]
        if self.ssh_key:
            args += ["-i", self.ssh_key]
        if self._ctl:
            args += ["-o", f"ControlPath={self._ctl}", "-o", "ControlMaster=no"]
        args += ["-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=accept-new", self.host, cmd]
        return run(args, capture=capture)

    def prepare(self) -> None:
        step("prepare: opening ssh master connection")
        import tempfile
        self._ctl = os.path.join(tempfile.mkdtemp(prefix="cloudrust-ssh-"), "ctl")
        master_args = ["ssh", "-fNM",
                       "-o", f"ControlPath={self._ctl}",
                       "-o", "ControlMaster=yes",
                       "-o", "ControlPersist=120",
                       "-o", "BatchMode=yes",
                       "-o", "StrictHostKeyChecking=accept-new"]
        if self.ssh_key:
            master_args += ["-i", self.ssh_key]
        master_args.append(self.host)
        try:
            subprocess.run(master_args, check=True, capture_output=True)
        except subprocess.CalledProcessError as e:
            die(f"ssh master to {self.host} failed: {e.stderr.decode().strip()}")
        try:
            r = self._ssh("uname -s && nproc", capture=True)
            info = r.stdout.decode().strip().split()
            ok(f"connected to {self.host}: {info[0]} {info[1]} cores")
            if self.jobs is None:
                try:
                    self.jobs = int(info[1])
                except (IndexError, ValueError):
                    self.jobs = 4
            ok(f"build parallelism: -j{self.jobs}")
        except subprocess.CalledProcessError as e:
            die(f"ssh to {self.host} failed: {e}")

    def sync_source(self, repo: Path) -> None:
        self._repo_name = self.remote_dir.rstrip("/").rsplit("/", 1)[-1] if self.remote_dir else repo.name
        if self.remote_dir:
            workdir = self.remote_dir
        elif self.project and not self.use_rsync:
            workdir = f"{self.remote_base}/{self.project}/{self.git_ref}"
        else:
            workdir = f"{self.remote_base}/{self._repo_name}"
        src_dir = f"{workdir}/src"

        if self.use_rsync:
            step("sync_source: rsync (local working tree)")
            self._ssh(f"mkdir -p {src_dir}")
            ctl_opts = f"-o ControlPath={self._ctl} -o ControlMaster=no" if self._ctl else ""
            ssh_opts = f"{ctl_opts} -o BatchMode=yes -o StrictHostKeyChecking=accept-new".strip()
            rsync_args = [
                "rsync", "-az", "--delete",
                "--filter=:- .gitignore",
                "--exclude=target/",
                "--exclude=.git/",
                "--exclude=*.swp",
            ]
            if self.ssh_key:
                rsync_args += ["-e", f"ssh -i {self.ssh_key} {ssh_opts}"]
            else:
                rsync_args += ["-e", f"ssh {ssh_opts}"]
            rsync_args += [f"{repo}/", f"{self.host}:{src_dir}/"]
            run(rsync_args)
            ok(f"rsynced to {self.host}:{src_dir}/")
            return

        # Git mode: remote clones/fetches origin
        step(f"sync_source: git fetch {self.git_ref!r} on {self.host}")
        if not self.git_origin:
            die("--origin required (or use --rsync for local working tree)")

        # Verify origin is reachable from remote first
        chk = self._ssh(f"git ls-remote {self.git_origin} HEAD 2>&1 | head -1", capture=True)
        out = chk.stdout.decode().strip()
        if not out or "fatal" in out.lower() or "error" in out.lower():
            die(
                f"origin not reachable from {self.host}: {out!r}\n"
                "Check HTTPS access or add a deploy key on the remote host."
            )
        ok(f"origin reachable ({out[:16]}...)")

        # Clone on first run; fetch on subsequent runs
        exists = self._ssh(f"test -d {src_dir}/.git && echo yes || echo no", capture=True)
        if exists.stdout.decode().strip() == "no":
            self._ssh(f"mkdir -p {workdir}")
            ok(f"cloning {self.git_origin} → {self.host}:{src_dir}")
            self._ssh(f"git clone --filter=blob:none {self.git_origin} {src_dir}")

        # Always fetch the target ref to update origin/<ref> and set FETCH_HEAD
        ok(f"fetching {self.git_ref!r}")
        self._ssh(f"git -C {src_dir} fetch origin {self.git_ref}")

        # Detach at fetched ref; never git clean -x so target/ survives
        self._ssh(f"git -C {src_dir} checkout --detach origin/{self.git_ref}")
        rev = self._ssh(
            f"git -C {src_dir} rev-parse --short HEAD", capture=True
        ).stdout.decode().strip()
        ok(f"checked out {self.git_ref} @ {rev}")

        # Seed target/ once if requested and not present
        if self.seed_target:
            target_dir = f"{workdir}/target"
            already = self._ssh(
                f"test -d {target_dir}/release && echo yes || echo no", capture=True
            ).stdout.decode().strip()
            if already == "no":
                ok(f"seeding target/ from {self.seed_target} (one-time cp -a)")
                self._ssh(f"cp -a {self.seed_target} {target_dir}")
                ok("seed done")
            else:
                ok(f"target/ already present at {self.host}:{target_dir}")

    def build(self, repo_name: str, jobs: Optional[int]) -> None:
        step("build: cargo build --release on remote")
        j = jobs or self.jobs or 4
        if self.remote_dir:
            workdir = self.remote_dir
        elif self.project:
            workdir = f"{self.remote_base}/{self.project}/{self.git_ref}"
        else:
            workdir = f"{self.remote_base}/{repo_name}"
        src_dir = f"{workdir}/src"
        target_dir = f"{workdir}/target"
        lld = self._ssh("command -v lld 2>/dev/null && echo yes || echo no", capture=True)
        rustflags = ""
        if lld.stdout.decode().strip() == "yes":
            rustflags = 'RUSTFLAGS="-C linker=clang -C link-arg=-fuse-ld=lld"'
            ok("lld available")
        build_cmd = (
            f"cd {src_dir} && "
            f"CARGO_TARGET_DIR={target_dir} "
            f"CARGO_INCREMENTAL=0 "
            f"{rustflags} "
            f"cargo build --release -j{j} 2>&1"
        )
        # Stream output live; also watch RAM at link time
        self._ssh(build_cmd)
        # Report RAM after build
        ram = self._ssh("free -h 2>/dev/null | grep Mem | awk '{print $3\"/\"$2}'", capture=True)
        ok(f"build done  RAM used: {ram.stdout.decode().strip()}")

    def fetch_artifact(self, repo_name: str, out_dir: Path) -> Path:
        step("fetch_artifact: scp binary to local")
        out_dir.mkdir(parents=True, exist_ok=True)
        if self.remote_dir:
            workdir = self.remote_dir
        elif self.project:
            workdir = f"{self.remote_base}/{self.project}/{self.git_ref}"
        else:
            workdir = f"{self.remote_base}/{repo_name}"
        target_dir = f"{workdir}/target"
        # Try exact name first, then first executable in release/
        find_cmd = (
            f"ls {target_dir}/release/{repo_name} 2>/dev/null || "
            f"find {target_dir}/release -maxdepth 1 -type f -executable "
            f"  -not -name '*.d' -not -name '*.so' | sort | head -5"
        )
        r = self._ssh(find_cmd, capture=True)
        candidates = [l.strip() for l in r.stdout.decode().strip().splitlines() if l.strip()]
        if not candidates:
            die(f"no release binary found in {target_dir}/release/")
        binary_remote = candidates[0]
        local_path = out_dir / Path(binary_remote).name
        scp_args = ["scp"]
        if self.ssh_key:
            scp_args += ["-i", self.ssh_key]
        if self._ctl:
            scp_args += ["-o", f"ControlPath={self._ctl}", "-o", "ControlMaster=no"]
        scp_args += [
            "-o", "BatchMode=yes",
            "-o", "StrictHostKeyChecking=accept-new",
            f"{self.host}:{binary_remote}",
            str(local_path),
        ]
        run(scp_args)
        local_path.chmod(0o755)
        size_kb = local_path.stat().st_size // 1024
        ok(f"binary at {local_path} ({size_kb} KB)")
        return local_path

    def cleanup(self) -> None:
        step("cleanup: (remote workdir kept for incremental builds)")
        if self._ctl:
            subprocess.run(
                ["ssh", "-O", "exit", "-o", f"ControlPath={self._ctl}", self.host],
                capture_output=True, check=False,
            )
        ok("done")


# ---------------------------------------------------------------------------
# Cloudflare (cloudrust CLI) provider
# ---------------------------------------------------------------------------

class CloudflareProvider(Provider):
    """
    Builds via cloudrust CLI + Cloudflare Containers.

    Requires:
      CLOUDRUST_URL and CLOUDRUST_TOKEN env vars (or --cloudrust-url / --cloudrust-token).
      `cloudrust` binary on PATH.
    """

    def __init__(
        self,
        cloudrust_url: Optional[str] = None,
        cloudrust_token: Optional[str] = None,
        cloudrust_bin: str = "cloudrust",
    ):
        self.url = cloudrust_url or os.environ.get("CLOUDRUST_URL", "")
        self.token = cloudrust_token or os.environ.get("CLOUDRUST_TOKEN", "")
        self.bin = cloudrust_bin
        self._repo_name: str = ""

    def _cli(self, args: list[str], *, capture: bool = False, check: bool = True):
        env = os.environ.copy()
        if self.url:
            env["CLOUDRUST_URL"] = self.url
        if self.token:
            env["CLOUDRUST_TOKEN"] = self.token
        return run([self.bin] + args, capture=capture, check=check, env=env)

    def prepare(self) -> None:
        step("prepare: checking cloudrust CLI")
        if not self.url:
            die("CLOUDRUST_URL not set (--cloudrust-url or env)")
        if not self.token:
            die("CLOUDRUST_TOKEN not set (--cloudrust-token or env)")
        try:
            self._cli(["--help"], capture=True, check=False)
            ok("cloudrust CLI found")
        except FileNotFoundError:
            die(f"cloudrust binary not found: {self.bin}")

    def sync_source(self, repo: Path) -> None:
        step("sync_source: cloudrust serve (push to Cloudflare Artifacts)")
        self._repo_name = repo.name
        self._cli(["serve", str(repo), "--provenance", "agent"])
        ok(f"session started for {self._repo_name}")

    def build(self, repo_name: str, jobs: Optional[int]) -> None:
        step("build: cloudrust build --release on container")
        j_flag = f"-j{jobs}" if jobs else ""
        cmd = f"cargo build --release {j_flag}".strip()
        self._cli(["build", repo_name, "--cmd", cmd])
        ok("container build succeeded")

    def fetch_artifact(self, repo_name: str, out_dir: Path) -> Path:
        step("fetch_artifact: cloudrust get")
        out_dir.mkdir(parents=True, exist_ok=True)
        local_path = out_dir / repo_name
        self._cli(["get", repo_name, "--path", f"target/release/{repo_name}", "-o", str(local_path)])
        local_path.chmod(0o755)
        size_kb = local_path.stat().st_size // 1024
        ok(f"binary at {local_path} ({size_kb} KB)")
        return local_path

    def cleanup(self) -> None:
        step("cleanup: cloudrust stop (snapshot session)")
        if self._repo_name:
            self._cli(["stop", self._repo_name], check=False)
        ok("session stopped")


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def parse_args() -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Remote Rust build via local-server (ssh) or cloudflare provider.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    p.add_argument("--provider", choices=["local-server", "cloudflare"], default="local-server")
    p.add_argument("--repo", default=".", help="Local path (rsync mode) or name hint")
    p.add_argument("--out", default="./dist", help="Local dir for the built binary")
    p.add_argument("--jobs", type=int, default=None, help="cargo -j (auto-detect if unset)")

    sg = p.add_argument_group("local-server options")
    sg.add_argument("--host", default="mbpro.local")
    sg.add_argument("--ssh-key", default=None)
    sg.add_argument("--remote-dir", default=None,
                    help="Explicit remote workdir (default: ~/.cloudrust-builds/<repo-name>)")
    sg.add_argument("--remote-base", default="~/Projects/builds")
    sg.add_argument("--project", default=None,
                    help="Project name (sub-dir under remote-base, e.g. prime-agent)")
    sg.add_argument("--origin", default=None,
                    help="Git remote URL for git mode (e.g. git@github.com:org/repo.git)")
    sg.add_argument("--ref", default="main", dest="git_ref",
                    help="Branch/tag/ref to build (git mode)")
    sg.add_argument("--seed-target", default=None,
                    help="Path on remote to cp -a as target/ seed (git mode, first run only)")
    sg.add_argument("--rsync", action="store_true",
                    help="Transfer local working tree via rsync instead of git on remote")

    cg = p.add_argument_group("cloudflare options")
    cg.add_argument("--cloudrust-url", default=None)
    cg.add_argument("--cloudrust-token", default=None)
    cg.add_argument("--cloudrust-bin", default="cloudrust")

    return p.parse_args()


def main() -> None:
    global _T0
    _T0 = _now()

    args = parse_args()
    repo = Path(args.repo).expanduser().resolve()
    out_dir = Path(args.out).expanduser().resolve()

    mode = "rsync" if (args.provider == "local-server" and args.rsync) else "git"
    print(
        f"cloudrust_build.py  provider={args.provider}  mode={mode}  "
        f"ref={args.git_ref}  out={out_dir}",
        flush=True,
    )

    if args.provider == "local-server":
        provider: Provider = SshProvider(
            host=args.host,
            ssh_key=args.ssh_key,
            jobs=args.jobs,
            remote_dir=args.remote_dir,
            remote_base=args.remote_base,
            project=args.project,
            git_origin=args.origin,
            git_ref=args.git_ref,
            seed_target=args.seed_target,
            use_rsync=args.rsync,
        )
    else:
        provider = CloudflareProvider(
            cloudrust_url=args.cloudrust_url,
            cloudrust_token=args.cloudrust_token,
            cloudrust_bin=args.cloudrust_bin,
        )

    t_steps: dict[str, float] = {}

    def timed(label: str, fn):
        t = _now()
        fn()
        t_steps[label] = _now() - t

    repo_name = Path(args.remote_dir).name if args.remote_dir else repo.name

    try:
        timed("prepare",        lambda: provider.prepare())
        timed("sync_source",    lambda: provider.sync_source(repo))
        timed("build",          lambda: provider.build(repo_name, args.jobs))
        timed("fetch_artifact", lambda: provider.fetch_artifact(repo_name, out_dir))
        timed("cleanup",        lambda: provider.cleanup())
    except SystemExit:
        raise
    except Exception as e:
        die(f"unexpected error: {e}")

    total = _now() - _T0
    step("done")
    print("\nStep timings:")
    for name, t in t_steps.items():
        print(f"  {name:<20} {t:6.1f}s")
    print(f"  {'TOTAL':<20} {total:6.1f}s")
    ok(f"binary in {out_dir}/")


if __name__ == "__main__":
    main()
