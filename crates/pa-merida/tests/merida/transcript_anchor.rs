//! The transcript follows new rows only while anchored at the bottom.
#![cfg(debug_assertions)]

use gpui::{px, AppContext, TestAppContext, VisualTestContext};
use pa_merida::app_state::{AppState, TranscriptRow};
use pa_merida::transcript_view::TranscriptView;

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn push(state: &gpui::Entity<AppState>, cx: &mut VisualTestContext, n: usize) {
    state.update(cx, |state, _| {
        state.push_row(TranscriptRow::Assistant {
            text: format!("row {n}"),
        });
    });
    draw(cx);
}

#[gpui::test]
fn new_rows_follow_only_while_anchored(cx: &mut TestAppContext) {
    let state = cx.new(|_| AppState::new("/test/daemon.sock"));
    for n in 0..100 {
        state.update(cx, |state, _| {
            state.push_row(TranscriptRow::Assistant {
                text: format!("row {n}"),
            });
        });
    }
    let window = cx.add_window({
        let state = state.clone();
        move |_, _| TranscriptView::new(state)
    });
    let cx = VisualTestContext::from_window(*window, cx).into_mut();
    draw(cx);
    let list = state.read_with(cx, |state, _| state.transcript_list().clone());

    push(&state, cx, 100);
    assert!(list.is_following_tail());

    list.scroll_by(px(-300.0));
    draw(cx);
    let away = list.logical_scroll_top();
    push(&state, cx, 101);
    let after = list.logical_scroll_top();
    assert_eq!(
        (after.item_ix, after.offset_in_item),
        (away.item_ix, away.offset_in_item)
    );
    assert!(!list.is_following_tail());
}
