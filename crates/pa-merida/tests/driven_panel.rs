//! Headless checks for the driven panel: a JSON file on disk feeds the real
//! tree view inside gpui's test platform, and a rewrite updates the rows.
#![cfg(debug_assertions)]

use std::time::Duration;

use gpui::{AppContext, TestAppContext, VisualTestContext};
use pa_merida::app_state::{AppState, NoopSink, UiUpdate};
use pa_merida::devforge::dead_seam;
use pa_merida::devforge_panel::DevforgePanel;
use pa_merida::driven_panel::DrivenPanel;
use pa_merida::merida_app::MeridaApp;
use pa_merida::sidebar::SidebarView;
use serde_json::{json, Value};
use tempfile::TempDir;

/// One node of the debug a11y tree, as dev-relay would ship it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    role: String,
    label: String,
}

/// Force a11y on, draw a frame, dump the tree.
fn nodes(cx: &mut VisualTestContext) -> Vec<Node> {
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
        .map(|node| Node {
            role: node["aria"]["role"].as_str().unwrap_or_default().to_owned(),
            label: node["aria"]["label"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        })
        .collect()
}

fn has(cx: &mut VisualTestContext, role: &str, label: &str) -> bool {
    nodes(cx).iter().any(|n| n.role == role && n.label == label)
}

/// The tree row labels currently drawn, in tree order.
fn tree_rows(cx: &mut VisualTestContext) -> Vec<String> {
    nodes(cx)
        .into_iter()
        .filter(|n| n.role == "TreeItem")
        .map(|n| n.label)
        .collect()
}

/// Open a panel watching `path` in its own window.
fn open_panel<'a>(path: &std::path::Path, cx: &'a mut TestAppContext) -> &'a mut VisualTestContext {
    let path = path.to_path_buf();
    let window = cx.add_window(move |_, cx| DrivenPanel::new(path, cx));
    let cx = VisualTestContext::from_window(*window, cx).into_mut();
    cx.run_until_parked();
    cx
}

/// Let the poll task see the rewritten file, then settle.
fn poll_once(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
}

#[gpui::test]
fn file_contents_feed_the_tree_and_a_rewrite_updates_it(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("driven-panel.json");
    std::fs::write(
        &path,
        json!({"alpha": {"beta": 1}, "gamma": [2, 3]}).to_string(),
    )
    .expect("write payload");
    let cx = open_panel(&path, cx);
    assert_eq!(
        tree_rows(cx),
        vec!["$".to_owned(), "alpha".to_owned(), "gamma".to_owned()]
    );

    std::fs::write(&path, json!({"delta": 9}).to_string()).expect("rewrite payload");
    poll_once(cx);
    assert_eq!(tree_rows(cx), vec!["$".to_owned(), "delta: 9".to_owned()]);
}

#[gpui::test]
fn invalid_json_shows_a_notice_and_a_valid_rewrite_recovers(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("driven-panel.json");
    std::fs::write(&path, "not json").expect("write invalid payload");
    let cx = open_panel(&path, cx);
    assert_eq!(tree_rows(cx), Vec::<String>::new());
    let drawn = nodes(cx);
    let notice = drawn
        .iter()
        .find(|n| n.role == "Status")
        .expect("a notice while the file is invalid");
    assert!(
        notice.label.contains("driven-panel.json"),
        "notice names the file: {notice:?}"
    );

    std::fs::write(&path, json!({"ok": true}).to_string()).expect("rewrite valid payload");
    poll_once(cx);
    assert_eq!(tree_rows(cx), vec!["$".to_owned(), "ok: true".to_owned()]);
}

#[gpui::test]
fn ctrl_alt_j_opens_the_driven_panel_and_escape_returns_to_chat(cx: &mut TestAppContext) {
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
            MeridaApp::new(state, devforge, sidebar, Box::new(NoopSink), window, cx)
        }
    });
    let cx = VisualTestContext::from_window(*window, cx).into_mut();
    cx.run_until_parked();

    cx.simulate_keystrokes("ctrl-alt-j");
    assert!(has(cx, "Group", "driven panel"), "tree: {:#?}", nodes(cx));
    assert!(
        !has(cx, "TextInput", "Message"),
        "composer not rendered while the panel is open"
    );

    cx.simulate_keystrokes("escape");
    assert!(!has(cx, "Group", "driven panel"));
    assert!(has(cx, "TextInput", "Message"), "composer back after esc");

    // ctrl-alt-j toggles from chat again.
    cx.simulate_keystrokes("ctrl-alt-j");
    assert!(has(cx, "Group", "driven panel"));
    cx.simulate_keystrokes("ctrl-alt-j");
    assert!(!has(cx, "Group", "driven panel"));
}
