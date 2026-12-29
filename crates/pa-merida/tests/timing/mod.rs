//! Reusable headless frame-timing helpers for merida performance tests.
//!
//! Opens the real `MeridaApp` on gpui's test platform (no display, no daemon)
//! and measures wall time of the work a user waits on: a keystroke or a state
//! update plus the frame it triggers (`run_until_parked` draws dirty windows).
//! Other test files include this module with `mod timing;`; the render
//! benchmarks build on the same helpers.

#![allow(
    dead_code,
    reason = "each test binary that includes this module uses a subset"
)]

use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, Keystroke, TestAppContext, VisualTestContext, WindowHandle};
use pa_merida::app_state::{AppState, MessageSink, TranscriptRow, UiUpdate};
use pa_merida::devforge::dead_seam;
use pa_merida::devforge_panel::DevforgePanel;
use pa_merida::merida_app::MeridaApp;
use pa_merida::sidebar::SidebarView;

/// The opened app: root window handle plus the shared state entity.
pub struct HeadlessApp {
    pub window: WindowHandle<MeridaApp>,
    pub state: Entity<AppState>,
}

/// Open the real app headless with the given outgoing sink, UI ready.
pub fn open_headless(
    cx: &mut TestAppContext,
    sink: Box<dyn MessageSink>,
) -> (HeadlessApp, &mut VisualTestContext) {
    let (seam, _notices, _commands) = dead_seam();
    cx.update(|app| {
        gpui_kit::init(app);
        gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, app);
    });
    let state = cx.new(|_| AppState::new("/test/daemon.sock"));
    state.update(cx, |state, _| {
        state.apply_update(UiUpdate::Ready, &mut || {});
    });
    let window = cx.add_window({
        let state = state.clone();
        move |window, cx| {
            let devforge = cx.new(|_| DevforgePanel::new(seam.handle.clone()));
            let sidebar = cx.new(|cx| SidebarView::from_forest(&[], cx));
            MeridaApp::new(state, devforge, sidebar, sink, window, cx)
        }
    });
    let cx = VisualTestContext::from_window(*window, cx).into_mut();
    cx.run_until_parked();
    (HeadlessApp { window, state }, cx)
}

/// A realistic long transcript: user prompts, assistant replies, tool output.
/// Text sizes mirror a working session (tool results dominate the bytes).
pub fn transcript_rows(count: usize) -> Vec<TranscriptRow> {
    let filler = "the quick brown fox jumps over the lazy dog. ";
    (0..count)
        .map(|index| match index % 4 {
            0 => TranscriptRow::User {
                text: format!("user prompt {index}: {}", filler.repeat(2)),
            },
            1 | 3 => TranscriptRow::Assistant {
                text: format!("assistant reply {index}: {}", filler.repeat(9)),
            },
            _ => TranscriptRow::Tool {
                name: "bash".to_owned(),
                text: format!("tool output {index}: {}", filler.repeat(34)),
            },
        })
        .collect()
}

/// Replace the transcript the way the wiring pump does (notify + draw).
pub fn apply_rows(app: &HeadlessApp, cx: &mut VisualTestContext, rows: Vec<TranscriptRow>) {
    app.state.update(cx, |state, cx| {
        state.apply_update(UiUpdate::Rows(rows), &mut || cx.notify());
    });
    cx.run_until_parked();
}

/// Wall time of one forced full frame (refresh + draw).
pub fn timed_frame(cx: &mut VisualTestContext) -> Duration {
    let start = Instant::now();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    start.elapsed()
}

/// Wall time of one keystroke plus the frame it triggers.
pub fn timed_keystroke(cx: &mut VisualTestContext, app: &HeadlessApp, key: &str) -> Duration {
    let keystroke = Keystroke::parse(key).expect("keystroke parses");
    let start = Instant::now();
    cx.dispatch_keystroke(app.window.into(), keystroke);
    cx.run_until_parked();
    start.elapsed()
}

/// Wall time of one transcript replacement plus the frame it triggers.
pub fn timed_rows_event(
    app: &HeadlessApp,
    cx: &mut VisualTestContext,
    rows: Vec<TranscriptRow>,
) -> Duration {
    let start = Instant::now();
    app.state.update(cx, |state, cx| {
        state.apply_update(UiUpdate::Rows(rows), &mut || cx.notify());
    });
    cx.run_until_parked();
    start.elapsed()
}

/// Collected samples for one measured surface, printed as a compact table.
pub struct Samples {
    pub name: &'static str,
    pub times: Vec<Duration>,
}

impl Samples {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            times: Vec::new(),
        }
    }

    pub fn push(&mut self, time: Duration) {
        self.times.push(time);
    }

    pub fn max(&self) -> Duration {
        self.times.iter().copied().max().unwrap_or_default()
    }

    pub fn median(&self) -> Duration {
        let mut sorted = self.times.clone();
        sorted.sort();
        sorted.get(sorted.len() / 2).copied().unwrap_or_default()
    }

    pub fn p95(&self) -> Duration {
        let mut sorted = self.times.clone();
        sorted.sort();
        let rank = (sorted.len() * 95).div_ceil(100).saturating_sub(1);
        sorted.get(rank).copied().unwrap_or_default()
    }

    /// Write `<dir>/<name>.json` with the samples in ms, the build profile and
    /// the commit. `dir` is `PA_MERIDA_TIMING_DIR`, else `tmp/runs/timing-local`.
    fn record(&self) {
        let dir = std::env::var_os("PA_MERIDA_TIMING_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/runs/timing-local")
            });
        let commit = std::process::Command::new("git")
            .args(["rev-parse", "--short", "HEAD"])
            .output()
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .unwrap_or_default();
        let profile = if cfg!(debug_assertions) {
            "dev"
        } else {
            "release"
        };
        let host = std::env::var("PA_MERIDA_TIMING_HOST").unwrap_or_default();
        let ms: Vec<f64> = self
            .times
            .iter()
            .map(|t| t.as_secs_f64() * 1000.0)
            .collect();
        let record = serde_json::json!({
            "name": self.name,
            "profile": profile,
            "host": host,
            "commit": commit.trim(),
            "median_ms": self.median().as_secs_f64() * 1000.0,
            "p95_ms": self.p95().as_secs_f64() * 1000.0,
            "samples_ms": ms,
        });
        let file = dir.join(format!("{}.json", self.name.replace([' ', '/'], "-")));
        std::fs::create_dir_all(&dir).expect("create timing dir");
        std::fs::write(file, serde_json::to_string_pretty(&record).expect("json"))
            .expect("write timing record");
    }

    /// Print one line: name, count, median, max (milliseconds), and record it.
    pub fn report(&self) {
        self.record();
        println!(
            "{:<28} n={:<3} median={:>8.2}ms max={:>8.2}ms",
            self.name,
            self.times.len(),
            self.median().as_secs_f64() * 1000.0,
            self.max().as_secs_f64() * 1000.0,
        );
    }

    /// Assert every sample stayed under the budget, naming the worst frame.
    pub fn assert_under(&self, budget: Duration) {
        self.report();
        assert!(
            self.max() <= budget,
            "{}: slowest frame {:?} over budget {budget:?}",
            self.name,
            self.max(),
        );
    }
}
