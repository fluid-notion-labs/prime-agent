//! One-shot phase timeline for opening a 3D demo (`RUST_LOG=pa_merida::timing=debug`).
//!
//! The UI thread, the bevy render thread and the image worker each [`mark`](LoadTrace::mark)
//! the moment a phase ends. [`finish`](LoadTrace::finish) logs one `demo_load` line with the
//! milliseconds between each mark and the previous one, as `name=delta@offset`, and later marks are ignored.
//! Phases that run on different threads overlap in time, so a phase is the wait
//! between two marks, not CPU time.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

struct Marks {
    ends: Vec<(&'static str, Duration)>,
    finished: bool,
}

/// Collects phase marks for one demo load.
pub(crate) struct LoadTrace {
    demo: &'static str,
    started: Instant,
    marks: Mutex<Marks>,
}

impl LoadTrace {
    pub(crate) fn new(demo: &'static str) -> Arc<Self> {
        Arc::new(Self {
            demo,
            started: Instant::now(),
            marks: Mutex::new(Marks {
                ends: Vec::new(),
                finished: false,
            }),
        })
    }

    /// Record that `phase` ended now. Only the first mark per name counts.
    pub(crate) fn mark(&self, phase: &'static str) {
        let at = self.started.elapsed();
        let mut marks = self.marks.lock().unwrap_or_else(PoisonError::into_inner);
        if !marks.finished && marks.ends.iter().all(|(name, _)| *name != phase) {
            marks.ends.push((phase, at));
        }
    }

    /// Record the last phase and log the summary line once.
    pub(crate) fn finish(&self, phase: &'static str) {
        self.mark(phase);
        let mut marks = self.marks.lock().unwrap_or_else(PoisonError::into_inner);
        if marks.finished {
            return;
        }
        marks.finished = true;
        let mut phases = String::new();
        let mut previous = Duration::ZERO;
        for (name, at) in &marks.ends {
            let ms = at.saturating_sub(previous).as_secs_f64() * 1000.0;
            let end_ms = at.as_secs_f64() * 1000.0;
            let _ = write!(phases, " {name}={ms:.1}@{end_ms:.1}");
            previous = *at;
        }
        tracing::debug!(
            target: "pa_merida::timing",
            name = "demo_load",
            demo = self.demo,
            total_ms = format!("{:.1}", previous.as_secs_f64() * 1000.0),
            phases_ms = phases.trim_start(),
        );
    }
}
