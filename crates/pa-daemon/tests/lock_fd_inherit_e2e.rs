//! Regression: a detached supervisor must not keep an inherited build-lock fd.
//!
//! cargo/target-slot build locks are `flock` fds without `FD_CLOEXEC`, so they
//! ride down into a test binary and into any daemon it spawns. When the test
//! dies, an orphaned supervisor that kept the fd starves every other build
//! machine-wide. The supervisor sheds inherited descriptors at entry; this
//! test holds an inheritable exclusive flock, spawns the real supervisor, ends
//! the launcher's hold, and asserts the lock is free while the supervisor lives.
#![cfg(unix)]

#[path = "support/daemon_socket.rs"]
mod daemon_socket;

use std::os::unix::io::AsRawFd;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use nix::fcntl::{fcntl, FcntlArg, FdFlag};

struct DaemonGuard {
    child: Child,
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn supervisor_sheds_an_inherited_build_lock_fd() {
    let dir = tempfile::tempdir().expect("temp dir");
    let lock_path = dir.path().join("build.lock");
    let socket = dir.path().join("daemon.sock");
    let agent_dir = dir.path().join("agent");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");

    // The launcher holds an exclusive flock on an inheritable fd (no
    // FD_CLOEXEC) — exactly how a cargo build lock reaches a test binary.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .expect("open lock file");
    pa_core::platform::lock_exclusive(&lock).expect("launcher takes the flock");
    fcntl(lock.as_raw_fd(), FcntlArg::F_SETFD(FdFlag::empty()))
        .expect("clear FD_CLOEXEC so the fd is inheritable");

    // The real supervisor inherits the lock fd across spawn.
    let mut command = Command::new(env!("CARGO_BIN_EXE_pa-daemon"));
    command
        .arg("supervisor")
        .arg("--socket")
        .arg(&socket)
        .arg("--agent-dir")
        .arg(&agent_dir)
        .env("PRIME_AGENT_CODING_AGENT_DIR", &agent_dir)
        .env(
            pa_daemon::worker::WORKER_SUPERVISOR_LOST_EXIT_MS_ENV,
            "15000",
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command.spawn().expect("spawn pa-daemon supervisor");
    // Restore FD_CLOEXEC so no later spawn in this test binary inherits the fd.
    fcntl(lock.as_raw_fd(), FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).expect("restore FD_CLOEXEC");
    let _guard = DaemonGuard { child };
    // Readiness is observable: the supervisor binds and listens only after it
    // has shed inherited descriptors at entry.
    daemon_socket::wait_until_listening(&socket, Duration::from_secs(10));

    // The launcher's hold ends (its fd closes, as on death). Only an inherited
    // copy in the supervisor could keep the lock now.
    drop(lock);

    // A fresh nonblocking exclusive lock must succeed: the lock is free.
    let probe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .expect("reopen lock file");
    let result = pa_core::platform::try_lock_exclusive(&probe);
    assert!(
        result.is_ok(),
        "supervisor kept an inherited build-lock fd: {result:?}"
    );
}
