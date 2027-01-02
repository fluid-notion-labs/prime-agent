//! Every facet pair, plus the 3D demo, through the real views headless.
//!
//! Runs in debug and release (no `debug_assertions` gate) so the numbers are
//! the ones users see. Each switch is timed twice: by the wall clock around
//! the keystroke, and by `facet_trace`, the same instrument users turn on
//! with `PA_MERIDA_TRACE_FACET=1`. The 3D demo covers the gpui side only: the
//! bevy renderer needs a GPU adapter and is exercised by `graph_3d_wgpu`.

use crate::timing;

use std::time::{Duration, Instant};

use gpui::{TestAppContext, VisualTestContext};
use pa_merida::app_state::{AppMode, MessageSink, UiUpdate};
use pa_merida::demos::DemoId;
use pa_merida::facet_trace::{self, SwitchReport};
use pa_merida::session_tree_model::SessionTreeModel;
use serde_json::json;
use timing::{apply_rows, open_headless, timed_frame, transcript_rows, HeadlessApp, Samples};

/// Release numbers on mbpro (2000 rows, 600 sessions): every switch, chat
/// included, takes under 6 ms since the transcript is virtualized (it took
/// 280-340 ms before). The budget is a tripwire above 2x the slowest, not a
/// target. Unoptimized builds run far slower (bevy start alone is seconds),
/// so debug gets a flat multiplier.
const FRAME_BUDGET: Duration =
    Duration::from_millis(if cfg!(debug_assertions) { 8000 } else { 25 });
const TRANSCRIPT_ROWS: usize = 2000;
const SESSIONS: usize = 600;

struct QuietSink;
impl MessageSink for QuietSink {
    fn send_message(&mut self, _text: &str) {}
}

fn session_tree() -> SessionTreeModel {
    let sessions: Vec<_> = (0..SESSIONS)
        .map(|index| {
            json!({
                "activeSessionId": format!("sess-{index:04}"),
                "sessionName": format!("worker session {index}"),
                "lifecycle": "running",
                "activity": "running",
            })
        })
        .collect();
    SessionTreeModel::from_list_reply(&json!({ "sessions": sessions }))
}

fn mode(app: &HeadlessApp, cx: &mut VisualTestContext) -> AppMode {
    app.state.read_with(cx, |state, _| state.mode())
}

fn press(
    cx: &mut VisualTestContext,
    app: &HeadlessApp,
    key: &'static str,
) -> (Duration, Option<SwitchReport>) {
    let _ = facet_trace::take_last_report();
    let wall = timing::timed_keystroke(cx, app, key);
    // The test platform never requests a platform frame, so end the trace here,
    // after `run_until_parked` drew the new facet.
    facet_trace::finish();
    (wall, facet_trace::take_last_report())
}

#[gpui::test]
fn every_facet_pair_paints_within_budget(cx: &mut TestAppContext) {
    facet_trace::force_enable();
    let (app, cx) = open_headless(cx, Box::new(QuietSink));
    apply_rows(&app, cx, transcript_rows(TRANSCRIPT_ROWS));
    let request = app
        .state
        .update(cx, |state, _| state.session_tree_refresh_request());
    app.state.update(cx, |state, cx| {
        state.apply_update(
            UiUpdate::Sessions {
                request,
                tree: session_tree(),
            },
            &mut || cx.notify(),
        );
    });
    timed_frame(cx);

    let steps = [
        (AppMode::Chat, "ctrl-shift-s", AppMode::SessionTree),
        (AppMode::SessionTree, "ctrl-shift-s", AppMode::Chat),
        (AppMode::Chat, "ctrl-shift-right", AppMode::SessionTree),
        (AppMode::SessionTree, "ctrl-shift-left", AppMode::Chat),
        (AppMode::Chat, "ctrl-shift-left", AppMode::Rolling),
        (AppMode::Rolling, "ctrl-shift-right", AppMode::Chat),
    ];
    let mut samples = Samples::new("facet pair");
    let mut seen = Vec::new();
    for (from, key, to) in steps {
        assert_eq!(mode(&app, cx), from);
        let (wall, report) = press(cx, &app, key);
        let report = report.expect("trace report for a real switch");
        println!(
            "{from:?}->{to:?} wall={wall:?} total={:?} phases={:?} other={:?}",
            report.total,
            report.phases,
            report.unattributed()
        );
        seen.push((report.from, report.to));
        samples.push(wall);
    }
    assert_eq!(
        seen,
        steps
            .iter()
            .map(|(from, _, to)| (*from, *to))
            .collect::<Vec<_>>()
    );
    samples.assert_under(FRAME_BUDGET);
}

#[gpui::test]
fn the_3d_demo_opens_and_closes_within_budget(cx: &mut TestAppContext) {
    let (app, cx) = open_headless(cx, Box::new(QuietSink));
    apply_rows(&app, cx, transcript_rows(TRANSCRIPT_ROWS));
    timed_frame(cx);
    let mut first_open = Samples::new("3d demo first open");
    let mut later = Samples::new("3d demo close/reopen");
    for round in 0..3 {
        let start = Instant::now();
        app.window
            .update(cx, |root, window, cx| {
                root.show_demo(DemoId::Graph3d, window, cx);
            })
            .expect("open 3D demo");
        cx.run_until_parked();
        let open = start.elapsed();
        let close = timing::timed_keystroke(cx, &app, "ctrl-alt-d");
        println!("round {round}: open={open:?} close={close:?}");
        if round == 0 {
            first_open.push(open);
            later.push(close);
        } else {
            later.push(open);
            later.push(close);
        }
    }
    first_open.report();
    later.assert_under(FRAME_BUDGET);
}

#[gpui::test]
fn a_long_transcript_builds_only_the_visible_rows(cx: &mut TestAppContext) {
    let (app, cx) = open_headless(cx, Box::new(QuietSink));
    apply_rows(&app, cx, transcript_rows(TRANSCRIPT_ROWS));
    timed_frame(cx);
    cx.update(|window, _| window.force_a11y_active());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let json = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("a11y tree after a drawn frame");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("tree json");
    let rows = tree["nodes"]
        .as_object()
        .expect("nodes map")
        .values()
        .filter(|node| {
            node["aria"]["role"] == "ListItem"
                && node["aria"]["label"]
                    .as_str()
                    .is_some_and(|label| label.contains(" reply ") || label.contains(" output "))
        })
        .count();
    assert!(
        (1..TRANSCRIPT_ROWS / 10).contains(&rows),
        "built {rows} of {TRANSCRIPT_ROWS} transcript rows"
    );
}
