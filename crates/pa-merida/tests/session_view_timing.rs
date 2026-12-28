//! Session-view frame budgets with realistic daemon data, headless.
//!
//! Injects a large session tree (`list(all = true)` shape) and a long tool-call
//! detail through the same `UiUpdate` path the wiring pump uses, then times
//! facet switches, tree frames, detail navigation, and chat streaming events
//! while the tree facet is open. Requires the session-tree UiUpdate API, so it
//! only runs at commits that have it (968c195a0 and later).
#![cfg(debug_assertions)]

mod timing;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::TestAppContext;
use pa_merida::app_state::{AppState, MessageSink, TranscriptRow, UiUpdate};
use pa_merida::session_detail::{
    SessionDetail, SessionToolCall, SessionToolKind, SessionToolResult,
};
use pa_merida::session_tree_model::SessionTreeModel;
use serde_json::{Value, json};
use timing::{
    HeadlessApp, Samples, apply_rows, open_headless, timed_frame, timed_keystroke,
    timed_rows_event, transcript_rows,
};

/// One user action paints within this budget. Calibrated on the virtualized
/// session tree + detail (debug, headless NoopTextSystem): the unfixed side pane
/// took ~2.3 s per frame at daemon scale; the fix renders only visible rows and
/// paints in ~60-105 ms here, so 150 ms separates fixed from regressed with
/// headroom. See tmp/facet-switch-slow.md for the before/after numbers.
const FRAME_BUDGET: Duration = Duration::from_millis(150);

const TRANSCRIPT_ROWS: usize = 2000;
const ROOT_SESSIONS: usize = 150;
const SUBTASKS_PER_ROOT: usize = 3;
const DETAIL_CALLS: usize = 200;

/// Records every outgoing request so tests can count what a switch queues.
#[derive(Clone, Default)]
struct CountingSink(Rc<RefCell<Vec<&'static str>>>);

impl MessageSink for CountingSink {
    fn send_message(&mut self, _text: &str) {
        self.0.borrow_mut().push("send_message");
    }
    fn request_sessions(&mut self, _request: pa_merida::session_tree_model::SessionListRequest) {
        self.0.borrow_mut().push("request_sessions");
    }
    fn request_session_detail(
        &mut self,
        _request: pa_merida::session_detail::SessionDetailRequest,
    ) {
        self.0.borrow_mut().push("request_session_detail");
    }
    fn open_session(&mut self, _active_session_id: &str) {
        self.0.borrow_mut().push("open_session");
    }
}

/// A `list(all = true)` reply: many roots, each with a few subtasks.
fn list_reply() -> Value {
    let mut sessions = Vec::new();
    for root in 0..ROOT_SESSIONS {
        let root_id = format!("sess-{root:04}");
        sessions.push(json!({
            "activeSessionId": root_id,
            "sessionName": format!("worker session {root}"),
            "lifecycle": "running",
            "activity": "running",
            "isStreaming": root % 3 == 0,
        }));
        for sub in 0..SUBTASKS_PER_ROOT {
            sessions.push(json!({
                "activeSessionId": format!("{root_id}-sub-{sub}"),
                "parentActiveSessionId": root_id,
                "sessionName": format!("subtask {sub} of {root}"),
                "lifecycle": "running",
                "activity": "busy",
            }));
        }
    }
    json!({ "sessions": sessions })
}

fn detail_calls() -> Vec<SessionToolCall> {
    let output = "line of tool output that stays in the pane. ".repeat(34);
    (0..DETAIL_CALLS)
        .map(|index| SessionToolCall {
            id: format!("call-{index:04}"),
            kind: if index % 2 == 0 {
                SessionToolKind::Bash
            } else {
                SessionToolKind::Python
            },
            command: format!("cargo test -p pa-merida --test run_{index} -- --exact"),
            result: Some(SessionToolResult {
                text: output.clone(),
                is_error: false,
            }),
        })
        .collect()
}

/// Push a tree refresh reply into state, exactly as the wiring task would.
fn inject_tree(app: &HeadlessApp, cx: &mut gpui::VisualTestContext) {
    let request = app
        .state
        .update(cx, |state, _| state.session_tree_refresh_request());
    let tree = SessionTreeModel::from_list_reply(&list_reply());
    app.state.update(cx, |state, cx| {
        state.apply_update(UiUpdate::Sessions { request, tree }, &mut || cx.notify());
    });
    cx.run_until_parked();
}

/// Push a detail reply for the current selection, as a fast daemon would.
fn inject_detail(app: &HeadlessApp, cx: &mut gpui::VisualTestContext) {
    let request = app
        .state
        .update(cx, |state, _| state.session_tree_detail_request())
        .expect("a selected session");
    let detail = SessionDetail {
        session_id: request.session_id.clone(),
        calls: detail_calls(),
        loading: false,
        error: None,
    };
    app.state.update(cx, |state, cx| {
        state.apply_update(
            UiUpdate::SessionDetail {
                request,
                result: Ok(detail),
            },
            &mut || cx.notify(),
        );
    });
    cx.run_until_parked();
}

fn open_loaded(
    cx: &mut TestAppContext,
) -> (HeadlessApp, CountingSink, &mut gpui::VisualTestContext) {
    let sink = CountingSink::default();
    let (app, cx) = open_headless(cx, Box::new(sink.clone()));
    apply_rows(&app, cx, transcript_rows(TRANSCRIPT_ROWS));
    inject_tree(&app, cx);
    inject_detail(&app, cx);
    timed_frame(cx); // warm up text system
    (app, sink, cx)
}

#[gpui::test]
fn switching_into_the_session_tree_paints_within_budget(cx: &mut TestAppContext) {
    let (app, sink, cx) = open_loaded(cx);
    // Warm up: the first entry into the tree also repaints the outgoing chat
    // transcript once (a pre-existing render-all-rows cost) and the tree/detail
    // pay their first layout. Absorb both so the timed rounds measure
    // steady-state switching, the session-tree regression surface.
    for _ in 0..3 {
        let _ = timed_keystroke(cx, &app, "ctrl-shift-right");
    }
    sink.0.borrow_mut().clear();
    let mut samples = Samples::new("switch into tree");
    // chat -> tree -> synopsis -> chat, four rounds. Time the switches into the
    // tree and synopsis. The switch back to chat re-renders the long transcript
    // (pre-existing, tracked by facet_frame_timing), so it is not timed here.
    for _ in 0..4 {
        samples.push(timed_keystroke(cx, &app, "ctrl-shift-right"));
        samples.push(timed_keystroke(cx, &app, "ctrl-shift-right"));
        let _ = timed_keystroke(cx, &app, "ctrl-shift-right");
    }
    samples.assert_under(FRAME_BUDGET);
    // Each entry into the tree queues one fire-and-forget refresh; the other
    // two switches queue nothing. Nothing is awaited on the switch path.
    let requests = sink.0.borrow().clone();
    assert_eq!(
        requests,
        vec!["request_sessions"; 4],
        "unexpected requests on the switch path: {requests:?}",
    );
}

#[gpui::test]
fn session_tree_frames_paint_within_budget(cx: &mut TestAppContext) {
    let (app, _sink, cx) = open_loaded(cx);
    timed_keystroke(cx, &app, "ctrl-shift-right"); // into the tree
    let mut samples = Samples::new("steady tree frame");
    for _ in 0..5 {
        samples.push(timed_frame(cx));
    }
    samples.assert_under(FRAME_BUDGET);
}

#[gpui::test]
fn chat_events_while_the_tree_is_open_paint_within_budget(cx: &mut TestAppContext) {
    let (app, _sink, cx) = open_loaded(cx);
    timed_keystroke(cx, &app, "ctrl-shift-right"); // into the tree
    let mut rows = transcript_rows(TRANSCRIPT_ROWS);
    let mut samples = Samples::new("chat event in tree");
    for index in 0..10 {
        rows.push(TranscriptRow::Assistant {
            text: format!("streamed reply {index}: {}", "delta text ".repeat(30)),
        });
        samples.push(timed_rows_event(&app, cx, rows.clone()));
    }
    samples.assert_under(FRAME_BUDGET);
}

#[gpui::test]
fn detail_navigation_paints_within_budget(cx: &mut TestAppContext) {
    let (app, _sink, cx) = open_loaded(cx);
    timed_keystroke(cx, &app, "ctrl-shift-right"); // into the tree
    let mut samples = Samples::new("detail navigation");
    for _ in 0..10 {
        // Selection move shows the loading pane, then the reply repaints.
        samples.push(timed_keystroke(cx, &app, "down"));
        inject_detail(&app, cx);
    }
    samples.assert_under(FRAME_BUDGET);
}

#[test]
fn tree_flatten_stays_cheap_at_daemon_scale() {
    let tree = SessionTreeModel::from_list_reply(&list_reply());
    let start = std::time::Instant::now();
    let rows = tree.rows();
    let elapsed = start.elapsed();
    assert_eq!(rows.len(), ROOT_SESSIONS * (1 + SUBTASKS_PER_ROOT));
    println!(
        "tree flatten: {} rows in {:.2}ms",
        rows.len(),
        elapsed.as_secs_f64() * 1000.0
    );
    assert!(
        elapsed <= Duration::from_millis(5),
        "flatten took {elapsed:?} for {} nodes",
        ROOT_SESSIONS * (1 + SUBTASKS_PER_ROOT),
    );
}
