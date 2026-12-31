//! Opt-in facet switch timing, usable in release builds.
//!
//! Set `PA_MERIDA_TRACE_FACET=1` and merida prints one stderr line per facet
//! switch: total milliseconds from the key press to the end of the first frame
//! that drew the new facet, plus the time spent in the view renders measured
//! inside it. The binary installs no `tracing` subscriber, so the line goes to
//! stderr directly. Off by default: every entry point is one atomic load and
//! an early return. Only mode names and durations are recorded.

use std::cell::RefCell;
use std::fmt::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::app_state::AppMode;

/// Environment variable that turns the trace on.
pub const TRACE_ENV: &str = "PA_MERIDA_TRACE_FACET";

static FORCED: AtomicBool = AtomicBool::new(false);
static FROM_ENV: OnceLock<bool> = OnceLock::new();

/// One finished facet switch.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchReport {
    pub from: AppMode,
    pub to: AppMode,
    /// Key press to end of the first frame showing `to`.
    pub total: Duration,
    /// Time inside the named view renders, in call order.
    pub phases: Vec<(&'static str, Duration)>,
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
        });
    });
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
    };
    let mut phases = String::new();
    for (name, time) in &report.phases {
        // Writing to a `String` never fails.
        let _ = write!(phases, " {name}={:.1}ms", time.as_secs_f64() * 1000.0);
    }
    eprintln!(
        "pa-merida facet-switch {:?}->{:?} total={:.1}ms{phases} other={:.1}ms",
        report.from,
        report.to,
        report.total.as_secs_f64() * 1000.0,
        report.unattributed().as_secs_f64() * 1000.0,
    );
    LAST.with(|last| *last.borrow_mut() = Some(report));
}
