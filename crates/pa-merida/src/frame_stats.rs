//! Opt-in frame statistics for finding UI-thread stalls, usable in release builds.
//!
//! Set `PA_MERIDA_TRACE_FRAMES=1` and merida prints one stderr line per second:
//! root and transcript render counts, gaps between root renders, rows pushed
//! from the daemon, time spent rebuilding transcript rows, and the CPU time of
//! the process and of its main thread (read from `/proc`). Off by default:
//! every entry point is one atomic load.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Environment variable that turns the statistics on.
pub const TRACE_ENV: &str = "PA_MERIDA_TRACE_FRAMES";

static FROM_ENV: OnceLock<bool> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);
static ROOT_RENDERS: AtomicU64 = AtomicU64::new(0);
static TRANSCRIPT_RENDERS: AtomicU64 = AtomicU64::new(0);
static TRANSCRIPT_REBUILDS: AtomicU64 = AtomicU64::new(0);
static TRANSCRIPT_RENDER_US: AtomicU64 = AtomicU64::new(0);
static TRANSCRIPT_RENDER_MAX_US: AtomicU64 = AtomicU64::new(0);
static ROWS_PUSHED: AtomicU64 = AtomicU64::new(0);
static ROW_UPDATES: AtomicU64 = AtomicU64::new(0);
static GAP_OVER_16: AtomicU64 = AtomicU64::new(0);
static GAP_OVER_100: AtomicU64 = AtomicU64::new(0);
static GAP_MAX_US: AtomicU64 = AtomicU64::new(0);
static LAST_ROOT: Mutex<Option<Instant>> = Mutex::new(None);

fn enabled() -> bool {
    *FROM_ENV.get_or_init(|| std::env::var(TRACE_ENV).is_ok_and(|value| value == "1"))
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// Record one root render and the gap since the previous one.
pub fn root_render() {
    if !enabled() {
        return;
    }
    start_reporter();
    ROOT_RENDERS.fetch_add(1, Ordering::Relaxed);
    let now = Instant::now();
    let mut last = LAST_ROOT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(previous) = last.replace(now) {
        let gap = micros(now - previous);
        if gap > 16_000 {
            GAP_OVER_16.fetch_add(1, Ordering::Relaxed);
        }
        if gap > 100_000 {
            GAP_OVER_100.fetch_add(1, Ordering::Relaxed);
        }
        GAP_MAX_US.fetch_max(gap, Ordering::Relaxed);
    }
}

/// Record one full row snapshot applied on the UI thread.
pub fn rows_pushed(count: usize) {
    if enabled() {
        ROW_UPDATES.fetch_add(1, Ordering::Relaxed);
        ROWS_PUSHED.fetch_add(count as u64, Ordering::Relaxed);
    }
}

/// Times one transcript render.
pub struct TranscriptGuard {
    started: Instant,
}

/// Start timing a transcript render.
#[must_use]
pub fn transcript_render() -> Option<TranscriptGuard> {
    if !enabled() {
        return None;
    }
    start_reporter();
    TRANSCRIPT_RENDERS.fetch_add(1, Ordering::Relaxed);
    Some(TranscriptGuard {
        started: Instant::now(),
    })
}

/// Mark that this transcript render rebuilt the whole row list.
pub fn transcript_rebuilt() {
    if enabled() {
        TRANSCRIPT_REBUILDS.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for TranscriptGuard {
    fn drop(&mut self) {
        let us = micros(self.started.elapsed());
        TRANSCRIPT_RENDER_US.fetch_add(us, Ordering::Relaxed);
        TRANSCRIPT_RENDER_MAX_US.fetch_max(us, Ordering::Relaxed);
    }
}

/// Cumulative `utime+stime` clock ticks from a `/proc` stat file.
fn cpu_ticks(path: &str) -> u64 {
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    let Some((_, rest)) = text.rsplit_once(')') else {
        return 0;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let field = |index: usize| {
        fields
            .get(index)
            .and_then(|f| f.parse::<u64>().ok())
            .unwrap_or(0)
    };
    field(11) + field(12)
}

fn start_reporter() {
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let pid = std::process::id();
    let process_stat = "/proc/self/stat".to_owned();
    let main_stat = format!("/proc/{pid}/task/{pid}/stat");
    std::thread::spawn(move || {
        let mut previous = (cpu_ticks(&process_stat), cpu_ticks(&main_stat));
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = (cpu_ticks(&process_stat), cpu_ticks(&main_stat));
            // 100 clock ticks per second, so ticks are centiseconds of CPU in a 1 s window.
            eprintln!(
                "pa-merida frames root={} transcript={} rebuilds={} transcript_ms={:.1} transcript_max_ms={:.1} row_updates={} rows_copied={} gap_max_ms={:.1} gap>16={} gap>100={} cpu_proc={}% cpu_main={}%",
                ROOT_RENDERS.swap(0, Ordering::Relaxed),
                TRANSCRIPT_RENDERS.swap(0, Ordering::Relaxed),
                TRANSCRIPT_REBUILDS.swap(0, Ordering::Relaxed),
                TRANSCRIPT_RENDER_US.swap(0, Ordering::Relaxed) as f64 / 1000.0,
                TRANSCRIPT_RENDER_MAX_US.swap(0, Ordering::Relaxed) as f64 / 1000.0,
                ROW_UPDATES.swap(0, Ordering::Relaxed),
                ROWS_PUSHED.swap(0, Ordering::Relaxed),
                GAP_MAX_US.swap(0, Ordering::Relaxed) as f64 / 1000.0,
                GAP_OVER_16.swap(0, Ordering::Relaxed),
                GAP_OVER_100.swap(0, Ordering::Relaxed),
                now.0.saturating_sub(previous.0),
                now.1.saturating_sub(previous.1),
            );
            previous = now;
        }
    });
}
