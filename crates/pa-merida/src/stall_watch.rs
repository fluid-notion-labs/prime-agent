//! UI-thread stall watchdog, off unless `PA_MERIDA_STALL_MS=<n>` is set.
//!
//! A gpui foreground task stamps the clock every [`TICK`]. A plain thread
//! checks the stamp; when the UI thread has not ticked for `<n>` ms it logs
//! (target `pa_merida::stall`) the gap and the label of the work the UI thread
//! was last seen entering, then logs the full stall length when ticks resume.
//! Labels are set with [`enter`]; both are free when the watchdog is off.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::App;

/// Environment variable: stall threshold in milliseconds; unset turns it off.
pub const STALL_ENV: &str = "PA_MERIDA_STALL_MS";

const TICK: Duration = Duration::from_millis(8);
const POLL: Duration = Duration::from_millis(10);

static ACTIVE: AtomicBool = AtomicBool::new(false);
static LAST_TICK_US: AtomicU64 = AtomicU64::new(0);
static LABEL: Mutex<&'static str> = Mutex::new("idle");
static START: OnceLock<Instant> = OnceLock::new();

fn now_us() -> u64 {
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The configured threshold, when the environment asks for the watchdog.
#[must_use]
pub fn configured_threshold() -> Option<Duration> {
    let ms: u64 = std::env::var(STALL_ENV).ok()?.parse().ok()?;
    Some(Duration::from_millis(ms))
}

/// Names the UI-thread work in progress until dropped.
pub struct Entered(bool);

/// Label the UI-thread work that starts now; the label shows in a stall report.
pub fn enter(label: &'static str) -> Entered {
    let on = ACTIVE.load(Ordering::Relaxed);
    if on {
        *LABEL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = label;
    }
    Entered(on)
}

impl Drop for Entered {
    fn drop(&mut self) {
        if self.0 {
            *LABEL
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = "idle";
        }
    }
}

/// Start the ticker and the watcher thread when the environment asks for it.
pub fn start(cx: &mut App) {
    let Some(threshold) = configured_threshold() else {
        return;
    };
    LAST_TICK_US.store(now_us(), Ordering::Relaxed);
    ACTIVE.store(true, Ordering::Relaxed);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            LAST_TICK_US.store(now_us(), Ordering::Relaxed);
        }
    })
    .detach();
    let spawned = std::thread::Builder::new()
        .name("stall-watch".to_owned())
        .spawn(move || watch(threshold));
    if let Err(error) = spawned {
        tracing::warn!(target: "pa_merida::stall", "cannot start watcher: {error}");
    }
}

fn watch(threshold: Duration) {
    let threshold_us = u64::try_from(threshold.as_micros()).unwrap_or(u64::MAX);
    let mut stalled_since: Option<u64> = None;
    loop {
        std::thread::sleep(POLL);
        let now = now_us();
        let gap = now.saturating_sub(LAST_TICK_US.load(Ordering::Relaxed));
        match (gap >= threshold_us, stalled_since) {
            (true, None) => {
                let label = *LABEL
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                tracing::warn!(
                    target: "pa_merida::stall",
                    gap_ms = gap / 1000,
                    label,
                    "UI thread not ticking"
                );
                stalled_since = Some(now.saturating_sub(gap));
            }
            (false, Some(since)) => {
                tracing::warn!(
                    target: "pa_merida::stall",
                    stall_ms = now.saturating_sub(since) / 1000,
                    "UI thread ticking again"
                );
                stalled_since = None;
            }
            (true, Some(_)) | (false, None) => {}
        }
    }
}
