//! Debug-level timing guards (`RUST_LOG=pa_merida::timing=debug`).
//!
//! [`timed`] names a stretch of UI-thread work: on drop it logs the elapsed
//! microseconds, and while it lives the stall watchdog reports its name.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static LAST_NOTIFY_US: AtomicU64 = AtomicU64::new(0);
static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn now_us() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// Record that state changed and a repaint was requested.
pub fn notified() {
    LAST_NOTIFY_US.store(now_us(), Ordering::Relaxed);
}

/// Log the delay from the last [`notified`] to this root render, once per notify.
pub fn rendered_after_notify() {
    let at = LAST_NOTIFY_US.swap(0, Ordering::Relaxed);
    if at != 0 {
        tracing::debug!(
            target: "pa_merida::timing",
            name = "notify_to_render",
            elapsed_us = now_us().saturating_sub(at),
        );
    }
}

/// Log whenever a tokio worker wakes late from a 10 ms sleep: runtime starvation or blocking in async code.
pub fn spawn_runtime_probe(runtime: &tokio::runtime::Handle) {
    const PERIOD: Duration = Duration::from_millis(10);
    runtime.spawn(async move {
        loop {
            let started = Instant::now();
            tokio::time::sleep(PERIOD).await;
            let lag = started.elapsed().saturating_sub(PERIOD);
            if lag >= Duration::from_millis(5) {
                tracing::debug!(
                    target: "pa_merida::timing",
                    name = "runtime_lag",
                    lag_us = lag.as_micros() as u64,
                );
            }
        }
    });
}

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
