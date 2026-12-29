//! Debug-level timing guards (`RUST_LOG=pa_merida::timing=debug`).
//!
//! [`timed`] names a stretch of UI-thread work: on drop it logs the elapsed
//! microseconds, and while it lives the stall watchdog reports its name.

use std::time::Instant;

use crate::stall_watch::{self, Entered};

/// Logs `name` and its duration when dropped.
pub struct Timed {
    name: &'static str,
    started: Instant,
    _entered: Entered,
}

/// Start timing `name`.
#[must_use]
pub fn timed(name: &'static str) -> Timed {
    Timed {
        name,
        started: Instant::now(),
        _entered: stall_watch::enter(name),
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        tracing::debug!(
            target: "pa_merida::timing",
            name = self.name,
            elapsed_us = self.started.elapsed().as_micros() as u64,
        );
    }
}
