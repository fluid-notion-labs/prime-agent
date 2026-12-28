//! Facet-switch and transcript-event frame budgets, headless.
//!
//! Portable across the session-tree bisect range: uses only the app APIs that
//! exist before and after the session-tree work. A long transcript (2000 rows)
//! is loaded through the same `UiUpdate::Rows` path the wiring pump uses, then
//! facet cycling, streaming-style row events, and typing are timed. Each
//! measured action must paint within the budget on the next frame.
#![cfg(debug_assertions)]

mod timing;

use std::time::Duration;

use gpui::TestAppContext;
use pa_merida::app_state::{AppMode, MessageSink, TranscriptRow};
use timing::{
    HeadlessApp, Samples, apply_rows, open_headless, timed_frame, timed_keystroke,
    timed_rows_event, transcript_rows,
};

/// One user action (facet switch, row event, keystroke) must paint within this
/// budget. Set from the measured fast path (sierra-happy, f3ee2c654) with
/// headroom; see tmp/facet-switch-slow.md for the numbers.
const FRAME_BUDGET: Duration = Duration::from_millis(50);

const TRANSCRIPT_ROWS: usize = 2000;

struct QuietSink;
impl MessageSink for QuietSink {
    fn send_message(&mut self, _text: &str) {}
}

fn open_with_transcript(cx: &mut TestAppContext) -> (HeadlessApp, &mut gpui::VisualTestContext) {
    let (app, cx) = open_headless(cx, Box::new(QuietSink));
    apply_rows(&app, cx, transcript_rows(TRANSCRIPT_ROWS));
    // Warm up: first draw pays one-time text-system costs.
    timed_frame(cx);
    (app, cx)
}

#[gpui::test]
#[ignore = "pre-existing transcript render-all-rows cost, present at base f3ee2c654; baseline benchmark for render-benchmarks, not the session-tree regression"]
fn facet_switches_paint_within_budget(cx: &mut TestAppContext) {
    let (app, cx) = open_with_transcript(cx);
    let mut samples = Samples::new("facet switch");
    for _ in 0..12 {
        samples.push(timed_keystroke(cx, &app, "ctrl-shift-right"));
    }
    samples.assert_under(FRAME_BUDGET);
    // Sanity: cycling really moved through the facets.
    let mode = app.state.read_with(cx, |state, _| state.mode());
    assert_eq!(mode, AppMode::Chat);
}

#[gpui::test]
#[ignore = "pre-existing transcript render-all-rows cost, present at base f3ee2c654; baseline benchmark for render-benchmarks, not the session-tree regression"]
fn transcript_events_paint_within_budget(cx: &mut TestAppContext) {
    let (app, cx) = open_with_transcript(cx);
    let mut rows = transcript_rows(TRANSCRIPT_ROWS);
    let mut samples = Samples::new("transcript event");
    for index in 0..20 {
        rows.push(TranscriptRow::Assistant {
            text: format!("streamed reply {index}: {}", "delta text ".repeat(30)),
        });
        samples.push(timed_rows_event(&app, cx, rows.clone()));
    }
    samples.assert_under(FRAME_BUDGET);
}

#[gpui::test]
#[ignore = "pre-existing transcript render-all-rows cost, present at base f3ee2c654; baseline benchmark for render-benchmarks, not the session-tree regression"]
fn typing_paints_within_budget(cx: &mut TestAppContext) {
    let (app, cx) = open_with_transcript(cx);
    let mut samples = Samples::new("typing");
    for _ in 0..20 {
        samples.push(timed_keystroke(cx, &app, "a"));
    }
    samples.assert_under(FRAME_BUDGET);
}

#[gpui::test]
#[ignore = "pre-existing transcript render-all-rows cost, present at base f3ee2c654; baseline benchmark for render-benchmarks, not the session-tree regression"]
fn steady_chat_frame_paints_within_budget(cx: &mut TestAppContext) {
    let (_app, cx) = open_with_transcript(cx);
    let mut samples = Samples::new("steady chat frame");
    for _ in 0..5 {
        samples.push(timed_frame(cx));
    }
    samples.assert_under(FRAME_BUDGET);
}
