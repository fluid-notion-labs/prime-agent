//! Headless a11y coverage for the session-tree detail side pane.
#![cfg(debug_assertions)]

use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use pa_merida::app_state::{AppMode, AppState, ConnectionStatus, TranscriptRow, UiUpdate};
use pa_merida::devforge::dead_seam;
use pa_merida::devforge_panel::DevforgePanel;
use pa_merida::merida_app::MeridaApp;
use pa_merida::sidebar::SidebarView;
use serde_json::Value;

struct App {
    state: Entity<AppState>,
}

struct Stub {
    child: std::process::Child,
    log: std::path::PathBuf,
    ui: std::sync::mpsc::Receiver<UiUpdate>,
    _runtime: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Stub {
    fn frames(&self, direction: &str) -> Vec<Value> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|record| record["direction"] == direction)
            .map(|record| record["frame"].clone())
            .collect()
    }
}

fn open_with_stub<'a>(
    cx: &'a mut TestAppContext,
    script: &str,
) -> (App, Stub, &'a mut VisualTestContext) {
    use std::io::BufRead;

    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("daemon.sock");
    let log = dir.path().join("events.jsonl");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_pa-merida-stubd"))
        .arg("--script")
        .arg(format!(
            "{}/fixtures/stubd/{script}.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .arg("--socket")
        .arg(&socket)
        .arg("--log")
        .arg(&log)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn stubd");
    let mut ready = String::new();
    std::io::BufReader::new(child.stdout.take().expect("stdout"))
        .read_line(&mut ready)
        .expect("stubd ready line");
    assert_eq!(ready.trim(), "ready");

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let (devforge_seam, _notices, _commands) = dead_seam();
    let devforge_handle = devforge_seam.handle.clone();
    let (sink, mut ui) = pa_merida::wiring::launch(runtime.handle(), socket, devforge_seam);
    let (update_tx, update_rx) = std::sync::mpsc::channel();
    runtime.spawn(async move {
        while let Some(update) = ui.recv().await {
            if update_tx.send(update).is_err() {
                break;
            }
        }
    });

    cx.update(|app| {
        gpui_kit::init(app);
        gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, app);
    });
    let state = cx.new(|_| AppState::new("/test/daemon.sock"));
    let window = cx.add_window({
        let state = state.clone();
        move |window, cx| {
            let devforge = cx.new(|_| DevforgePanel::new(devforge_handle.clone()));
            let sidebar = cx.new(|cx| SidebarView::from_forest(&[], cx));
            MeridaApp::new(state, devforge, sidebar, Box::new(sink), window, cx)
        }
    });
    let cx = VisualTestContext::from_window(*window, cx).into_mut();
    cx.run_until_parked();
    (
        App { state },
        Stub {
            child,
            log,
            ui: update_rx,
            _runtime: runtime,
            _dir: dir,
        },
        cx,
    )
}

fn nodes(cx: &mut VisualTestContext) -> Vec<Value> {
    cx.update(|window, _| {
        window.force_a11y_active();
        window.refresh();
    });
    cx.run_until_parked();
    let json = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("a11y tree after a drawn frame");
    let tree: Value = serde_json::from_str(&json).expect("tree json");
    tree["nodes"]
        .as_object()
        .expect("nodes map")
        .values()
        .cloned()
        .collect()
}

fn has(cx: &mut VisualTestContext, role: &str, label: &str) -> bool {
    nodes(cx).iter().any(|node| {
        node["aria"]["role"].as_str() == Some(role) && node["aria"]["label"].as_str() == Some(label)
    })
}

fn transcript_has(app: &App, cx: &mut VisualTestContext, text: &str) -> bool {
    app.state.read_with(cx, |state, _| {
        state.transcript().iter().any(|row| match row {
            TranscriptRow::User { text: row_text }
            | TranscriptRow::Assistant { text: row_text }
            | TranscriptRow::Tool { text: row_text, .. } => row_text == text,
        })
    })
}

fn selected_session_is(app: &App, cx: &mut VisualTestContext, session_id: &str) -> bool {
    app.state.read_with(cx, |state, _| {
        state
            .session_tree_selected_session()
            .is_some_and(|session| session.active_session_id == session_id)
    })
}

fn wait_for(
    app: &App,
    stub: &mut Stub,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&App, &Stub, &mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let update = stub
            .ui
            .recv_timeout(remaining)
            .unwrap_or_else(|error| panic!("timed out waiting for {what}: {error}"));
        app.state
            .update(cx, |state, _| state.apply_update(update, &mut || {}));
        cx.run_until_parked();
        if done(app, stub, cx) {
            return;
        }
    }
}

#[gpui::test]
fn side_pane_loads_each_selected_session_without_attaching(cx: &mut TestAppContext) {
    let (app, mut stub, cx) = open_with_stub(cx, "session-tree-side-pane");
    // Queue the facet before attach; its refresh must ride the outbox.
    cx.simulate_keystrokes("ctrl-shift-s");
    cx.run_until_parked();
    wait_for(&app, &mut stub, cx, "attach", |app, _, cx| {
        app.state.read_with(cx, |state, _| state.ui_ready())
    });

    assert!(
        has(cx, "Group", "session detail side pane"),
        "side pane is on by default: {:#?}",
        nodes(cx)
    );
    wait_for(&app, &mut stub, cx, "parent bash detail", |_, _, cx| {
        has(
            cx,
            "ListItem",
            "bash: cargo test -p pa-merida -> test result: ok",
        )
    });
    assert!(has(cx, "ListItem", "python: print(42) -> 42",));
    assert!(
        stub.frames("received")
            .iter()
            .any(|frame| { frame["command"]["type"] == "list" && frame["command"]["all"] == true })
    );

    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    wait_for(&app, &mut stub, cx, "child detail", |_, _, cx| {
        has(
            cx,
            "ListItem",
            "bash: cargo check -p pa-merida -> child result: ok",
        )
    });

    let received = stub.frames("received");
    let detail_requests: Vec<&Value> = received
        .iter()
        .filter(|frame| frame["command"]["type"] == "get_session_messages")
        .collect();
    assert_eq!(detail_requests.len(), 2);
    assert_eq!(
        detail_requests[0]["command"]["activeSessionId"],
        "stub-sess-1"
    );
    assert_eq!(
        detail_requests[0]["command"]["sessionFile"],
        "/tmp/stub-sess-1.jsonl"
    );
    assert_eq!(
        detail_requests[1]["command"]["activeSessionId"],
        "stub-child-1"
    );
    assert_eq!(
        received
            .iter()
            .filter(|frame| frame["command"]["type"] == "attach")
            .count(),
        1,
        "detail reads must not attach or wake another session"
    );
}

#[gpui::test]
fn modified_enter_opens_sessions_and_rejects_stale_events(cx: &mut TestAppContext) {
    let (app, mut stub, cx) = open_with_stub(cx, "session-tree-side-pane");
    wait_for(
        &app,
        &mut stub,
        cx,
        "initial parent transcript",
        |app, _, cx| transcript_has(app, cx, "parent live"),
    );

    cx.simulate_keystrokes("ctrl-shift-s");
    cx.run_until_parked();
    wait_for(&app, &mut stub, cx, "daemon session tree", |app, _, cx| {
        app.state.read_with(cx, |state, _| {
            state.mode() == AppMode::SessionTree
                && state
                    .session_tree_rows()
                    .first()
                    .is_some_and(|row| row.node.id == "stub-sess-1")
        })
    });
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert!(selected_session_is(&app, cx, "stub-child-1"));

    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    wait_for(&app, &mut stub, cx, "child session open", |app, _, cx| {
        app.state
            .read_with(cx, |state, _| state.mode() == AppMode::Chat)
            && transcript_has(app, cx, "child live")
    });
    assert!(app.state.read_with(cx, |state, _| {
        matches!(
            state.status(),
            ConnectionStatus::Connected { session }
                if session == "stub-child-live"
        )
    }));
    let child_rows = app
        .state
        .read_with(cx, |state, _| state.transcript().to_vec());
    assert_eq!(
        child_rows,
        vec![
            TranscriptRow::User {
                text: "child history".to_owned(),
            },
            TranscriptRow::Assistant {
                text: "child live".to_owned(),
            },
        ]
    );

    cx.simulate_keystrokes("ctrl-shift-s");
    cx.run_until_parked();
    assert!(
        app.state
            .read_with(cx, |state, _| state.mode() == AppMode::SessionTree)
    );
    assert!(selected_session_is(&app, cx, "stub-child-1"));
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    assert!(selected_session_is(&app, cx, "stub-sess-1"));

    cx.simulate_keystrokes("alt-enter");
    cx.run_until_parked();
    wait_for(
        &app,
        &mut stub,
        cx,
        "parent session reopened",
        |app, _, cx| {
            app.state
                .read_with(cx, |state, _| state.mode() == AppMode::Chat)
                && transcript_has(app, cx, "parent live")
        },
    );
    assert!(app.state.read_with(cx, |state, _| {
        matches!(
            state.status(),
            ConnectionStatus::Connected { session }
                if session == "stub-sess-1"
        )
    }));
    let parent_rows = app
        .state
        .read_with(cx, |state, _| state.transcript().to_vec());
    assert_eq!(
        parent_rows,
        vec![
            TranscriptRow::User {
                text: "parent history".to_owned(),
            },
            TranscriptRow::Assistant {
                text: "parent live".to_owned(),
            },
        ]
    );

    let received = stub.frames("received");
    let attach_ids: Vec<&str> = received
        .iter()
        .filter(|frame| frame["command"]["type"] == "attach")
        .filter_map(|frame| frame["command"]["activeSessionId"].as_str())
        .collect();
    assert_eq!(
        attach_ids,
        vec!["stub-sess-1", "stub-child-1", "stub-sess-1"]
    );
    let detach_ids: Vec<&str> = received
        .iter()
        .filter(|frame| frame["command"]["type"] == "detach")
        .filter_map(|frame| frame["command"]["activeSessionId"].as_str())
        .collect();
    assert_eq!(detach_ids, vec!["stub-sess-1", "stub-child-live"]);
}
