//! Opt-in facet switch timing, usable in release builds.
//!
//! Set `PA_MERIDA_TRACE_FACET=1` and merida prints one stderr line per facet
//! switch: total milliseconds from the key press to the end of the first frame
//! that drew the new facet, plus the time spent in the view renders measured
//! inside it. Lines go through `tracing` (target `pa_merida::facet`, see
//! [`crate::logging`]). Off by default: every entry point is one atomic load and
//! an early return. Only mode names and durations are recorded.
//!
//! Each line starts with `t=<unix ms>` so it can be merged with outside logs.
//! [`mark`] adds named stages (state changed, tree refresh asked, tree
//! applied, ...) with their offset from the key press. `PA_MERIDA_TRACE_FRAMES=1`
//! also prints one `frame` line per root render and per frame end.

use std::cell::RefCell;
use std::fmt::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::app_state::AppMode;

/// Environment variable that turns the trace on.
pub const TRACE_ENV: &str = "PA_MERIDA_TRACE_FACET";

/// Environment variable that adds one line per root render and frame end.
pub(crate) const TRACE_FRAMES_ENV: &str = "PA_MERIDA_TRACE_FRAMES";

static FORCED: AtomicBool = AtomicBool::new(false);
static FROM_ENV: OnceLock<bool> = OnceLock::new();
static FRAMES_FROM_ENV: OnceLock<bool> = OnceLock::new();
static FRAME_COUNT: AtomicU64 = AtomicU64::new(0);

/// One finished facet switch.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchReport {
    pub from: AppMode,
    pub to: AppMode,
    /// Key press to end of the first frame showing `to`.
    pub total: Duration,
    /// Time inside the named view renders, in call order.
    pub phases: Vec<(&'static str, Duration)>,
    /// Stages reached, as offsets from the key press, in call order.
    pub(crate) marks: Vec<(&'static str, Duration)>,
}

impl SwitchReport {
    /// Everything not in a named render: key dispatch, layout, paint, and
    /// the renders no phase covers (session tree, sidebar).
    #[must_use]
    pub fn unattributed(&self) -> Duration {
        let named: Duration = self.phases.iter().map(|(_, time)| *time).sum();
        self.total.saturating_sub(named)
    }
}

struct Switch {
    started: Instant,
    from: AppMode,
    to: Option<AppMode>,
    phases: Vec<(&'static str, Duration)>,
    marks: Vec<(&'static str, Duration)>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Switch>> = const { RefCell::new(None) };
    static LAST: RefCell<Option<SwitchReport>> = const { RefCell::new(None) };
}

/// Whether the trace is on (env var, or [`force_enable`]).
#[must_use]
pub fn enabled() -> bool {
    FORCED.load(Ordering::Relaxed)
        || *FROM_ENV.get_or_init(|| std::env::var(TRACE_ENV).is_ok_and(|value| value == "1"))
}

fn unix_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64() * 1000.0)
}

/// Print one line stamped with the wall clock; used by wiring code that runs
/// off the UI thread.
pub(crate) fn log(message: &str) {
    if enabled() {
        tracing::info!(target: "pa_merida::facet", "t={:.1} {message}", unix_ms());
    }
}

/// Turn the trace on without the environment variable (tests).
pub fn force_enable() {
    FORCED.store(true, Ordering::Relaxed);
}

/// Take the most recent finished switch on this thread.
#[must_use]
pub fn take_last_report() -> Option<SwitchReport> {
    LAST.with(|last| last.borrow_mut().take())
}

/// Mark the key press that may switch facet. A press while a switch is
/// still in flight keeps the earlier start.
pub fn begin(from: AppMode) {
    if !enabled() {
        return;
    }
    ACTIVE.with(|active| {
        active.borrow_mut().get_or_insert_with(|| Switch {
            started: Instant::now(),
            from,
            to: None,
            phases: Vec::new(),
            marks: Vec::new(),
        });
        tracing::info!(target: "pa_merida::facet", "t={:.1} facet-key from={from:?}", unix_ms());
    });
}

/// Record a named stage of the switch in flight; no-op when none is.
pub(crate) fn mark(stage: &'static str) {
    if !enabled() {
        return;
    }
    ACTIVE.with(|active| {
        if let Some(switch) = active.borrow_mut().as_mut() {
            switch.marks.push((stage, switch.started.elapsed()));
        }
    });
}

/// Count and print one root render (`PA_MERIDA_TRACE_FRAMES=1`).
pub(crate) fn frame_render(mode: AppMode) {
    tracing::debug!(target: "pa_merida::timing", name = "frame_gap", gap_us = frame_gap_us(), ?mode);
    if frames_enabled() {
        let frame = FRAME_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
        tracing::info!(
            target: "pa_merida::facet",
            "t={:.1} frame-render n={frame} mode={mode:?}",
            unix_ms()
        );
    }
}

/// Microseconds since the previous root render, `0` for the first.
fn frame_gap_us() -> u64 {
    thread_local! { static LAST_FRAME: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) }; }
    LAST_FRAME.with(|last| {
        let now = Instant::now();
        let gap = last
            .replace(Some(now))
            .map_or(0, |prev| now.duration_since(prev).as_micros() as u64);
        gap
    })
}

/// Print the end of a frame that had a root render (`PA_MERIDA_TRACE_FRAMES=1`).
pub(crate) fn frame_end() {
    if frames_enabled() {
        let frame = FRAME_COUNT.load(Ordering::Relaxed);
        tracing::info!(target: "pa_merida::facet", "t={:.1} frame-end n={frame}", unix_ms());
    }
}

/// Whether frame lines are on.
#[must_use]
pub(crate) fn frames_enabled() -> bool {
    FORCED.load(Ordering::Relaxed)
        || *FRAMES_FROM_ENV
            .get_or_init(|| std::env::var(TRACE_FRAMES_ENV).is_ok_and(|value| value == "1"))
}

/// Times a named render until dropped; no-op when no switch is in flight.
pub struct PhaseGuard {
    name: &'static str,
    started: Instant,
}

/// Start timing one render phase of the switch in flight.
#[must_use]
pub fn phase(name: &'static str) -> Option<PhaseGuard> {
    if !enabled() || ACTIVE.with(|active| active.borrow().is_none()) {
        return None;
    }
    Some(PhaseGuard {
        name,
        started: Instant::now(),
    })
}

impl Drop for PhaseGuard {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        ACTIVE.with(|active| {
            if let Some(switch) = active.borrow_mut().as_mut() {
                switch.phases.push((self.name, elapsed));
            }
        });
    }
}

/// Called from the root render with the mode being drawn. Returns true when
/// a switch to a new mode is in flight and the caller should schedule
/// [`finish`] for after the frame. A press that changed nothing is dropped.
#[must_use]
pub fn rendered(mode: AppMode) -> bool {
    if !enabled() {
        return false;
    }
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let Some(switch) = active.as_mut() else {
            return false;
        };
        if switch.from == mode {
            *active = None;
            return false;
        }
        let first = switch.to.is_none();
        switch.to = Some(mode);
        first
    })
}

/// End the switch in flight: print the line and keep the report.
pub fn finish() {
    let Some(switch) = ACTIVE.with(|active| active.borrow_mut().take()) else {
        return;
    };
    let Some(to) = switch.to else {
        return;
    };
    let report = SwitchReport {
        from: switch.from,
        to,
        total: switch.started.elapsed(),
        phases: switch.phases,
        marks: switch.marks,
    };
    let mut phases = String::new();
    for (name, time) in &report.phases {
        // Writing to a `String` never fails.
        let _ = write!(phases, " {name}={:.1}ms", time.as_secs_f64() * 1000.0);
    }
    let mut marks = String::new();
    for (name, time) in &report.marks {
        // Writing to a `String` never fails.
        let _ = write!(marks, " @{name}={:.1}ms", time.as_secs_f64() * 1000.0);
    }
    tracing::info!(
        target: "pa_merida::facet",
        "t={:.1} facet-switch {:?}->{:?} total={:.1}ms{phases}{marks} other={:.1}ms",
        unix_ms(),
        report.from,
        report.to,
        report.total.as_secs_f64() * 1000.0,
        report.unattributed().as_secs_f64() * 1000.0,
    );
    LAST.with(|last| *last.borrow_mut() = Some(report));
}
