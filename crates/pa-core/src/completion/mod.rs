//! Command-line completion: sources, the resident loop, and its client.
//!
//! One [`Engine`] answers a completion request from in-memory snapshots. The resident loop (`serve`) keeps one engine alive on a unix socket so a call skips process start and source loading; [`complete`] falls back to a fresh in-process engine whenever the loop is off or unreachable.

mod engine;
#[cfg(unix)]
mod hot;
mod sources;

pub use engine::{Engine, Host, Kind};
#[cfg(unix)]
pub use hot::{serve, socket_path};
pub use pa_complete::Candidate;

use std::path::Path;

/// Env var the detached loop reads so it serves the same agent directory as its starter.
pub const AGENT_DIR_ENV: &str = "PRIME_AGENT_CODING_AGENT_DIR";

/// Shell glue installed by `prime-agent complete init bash`.
pub const BASH_GLUE: &str = include_str!("glue/bash.sh");
/// Shell glue installed by `prime-agent complete init zsh`.
pub const ZSH_GLUE: &str = include_str!("glue/zsh.zsh");

/// Completes `prefix` for `kind` from the resident loop when `loop_mode` is on, starting it if absent, else in-process.
/// Never waits on a hanging source or a dead loop beyond fixed bounds.
pub async fn complete(
    host: &Host,
    loop_mode: HotLoop,
    kind: Kind,
    prefix: &str,
    cwd: &Path,
) -> Vec<Candidate> {
    #[cfg(unix)]
    if matches!(loop_mode, HotLoop::On) {
        if let Some(rows) = hot::ask(&host.agent_dir, kind, prefix, cwd).await {
            return rows;
        }
        hot::start_detached(host);
    }
    #[cfg(not(unix))]
    let _ = loop_mode;
    Engine::new(host.clone()).complete(kind, prefix, cwd).await
}

/// Whether [`complete`] may use the resident loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HotLoop {
    On,
    Off,
}
