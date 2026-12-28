//! Default-open, read-only side pane for the selected session's tool calls.

use gpui::prelude::*;
use gpui::{
    Context, Entity, ListAlignment, ListState, Render, Role, Window, div, list, px, relative, rgb,
};

use crate::app_state::AppState;
use crate::session_detail::{SessionToolCall, SessionToolKind};

const BG: u32 = 0x10_10_14;
const HEADER_BG: u32 = 0x16_16_1b;
const ROW_BG: u32 = 0x16_16_1b;
const TEXT: u32 = 0xd8_d8_df;
const TEXT_DIM: u32 = 0x9a_9a_a5;
const MUTED: u32 = 0x6a_6a_75;
const WARN: u32 = 0xb0_5a_5a;

fn truncated(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_owned()
    } else {
        let prefix = text.chars().take(limit).collect::<String>();
        format!("{prefix}…")
    }
}

/// Virtualized so a daemon-scale call log builds only the visible rows each
/// frame and never clones the whole [`crate::session_detail::SessionDetail`].
pub struct SessionDetailView {
    state: Entity<AppState>,
    list: ListState,
    last_session_id: Option<String>,
    last_call_count: usize,
}

impl SessionDetailView {
    #[must_use]
    pub fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            list: ListState::new(0, ListAlignment::Top, px(200.0)),
            last_session_id: None,
            last_call_count: 0,
        }
    }
}

impl Render for SessionDetailView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let selected_id = state
            .session_tree_selected_session()
            .map(|session| session.active_session_id.clone());
        let detail = state.session_detail();

        // Resolve the effective detail by reference, without cloning it: only
        // the selected session's loaded detail is shown; any other selection
        // is still loading.
        let matches = selected_id
            .as_deref()
            .map(|session_id| detail.session_id == session_id)
            .unwrap_or(true);
        let error = if matches {
            detail.error.as_deref()
        } else {
            None
        };
        let loading = if matches { detail.loading } else { true };
        let session_id_empty = if matches {
            detail.session_id.is_empty()
        } else {
            false
        };
        let calls: &[SessionToolCall] = if matches { &detail.calls } else { &[] };

        let show_calls = error.is_none()
            && selected_id.is_some()
            && !loading
            && !session_id_empty
            && !calls.is_empty();
        let call_count = if show_calls { calls.len() } else { 0 };

        // Reset the virtualized list when the selection or its call count
        // changes; a reset also returns the scroll to the top.
        if self.last_session_id != selected_id || self.last_call_count != call_count {
            self.list.reset(call_count);
            self.last_session_id = selected_id.clone();
            self.last_call_count = call_count;
        }

        let header = div()
            .px(px(12.0))
            .py(px(8.0))
            .bg(rgb(HEADER_BG))
            .text_color(rgb(TEXT_DIM))
            .child(match selected_id.as_deref() {
                Some(session_id) => {
                    let short_id = truncated(session_id, 48);
                    format!("session detail · {short_id}")
                }
                None => "session detail".to_owned(),
            });

        let mut content = div()
            .id("session-detail-calls")
            .role(Role::List)
            .aria_label("session tool calls")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .p(px(10.0));

        if let Some(error) = error {
            content = content.child(
                div()
                    .id("session-detail-error")
                    .role(Role::Alert)
                    .aria_label("session detail error")
                    .text_color(rgb(WARN))
                    .child(error.to_owned()),
            );
        } else if selected_id.is_none() {
            content = content.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("select a session to see its bash and python calls"),
            );
        } else if loading || session_id_empty {
            content = content.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("loading session details…"),
            );
        } else if calls.is_empty() {
            content = content.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("no bash or python calls in this session"),
            );
        } else {
            let state_entity = self.state.clone();
            let item_session_id = selected_id.clone();
            content = content.child(
                list(self.list.clone(), move |index, _window, cx| {
                    let state = state_entity.read(cx);
                    let detail = state.session_detail();
                    let matches = item_session_id
                        .as_deref()
                        .map(|session_id| detail.session_id == session_id)
                        .unwrap_or(true);
                    let call = if matches {
                        detail.calls.get(index)
                    } else {
                        None
                    };
                    let Some(call) = call else {
                        return div().into_any_element();
                    };
                    let kind = match call.kind {
                        SessionToolKind::Bash => "bash",
                        SessionToolKind::Python => "python",
                    };
                    let command = &call.command;
                    let call_id = &call.id;
                    let aria = match &call.result {
                        Some(result) if !result.is_error => {
                            format!("{kind}: {command} -> {}", result.text)
                        }
                        Some(result) => {
                            format!("{kind}: {command} -> error: {}", result.text)
                        }
                        None => format!("{kind}: {command} -> waiting for result"),
                    };
                    let short_id = truncated(call_id, 32);
                    let mut call_row = div()
                        .id(format!("session-call-{call_id}"))
                        .role(Role::ListItem)
                        .aria_label(aria)
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .w_full()
                        .p(px(8.0))
                        .mb(px(8.0))
                        .bg(rgb(ROW_BG))
                        .child(
                            div()
                                .text_color(rgb(TEXT_DIM))
                                .child(format!("{kind} · {short_id}")),
                        )
                        .child(div().text_color(rgb(TEXT)).child(command.clone()));
                    call_row = match &call.result {
                        Some(result) => call_row.child(
                            div()
                                .text_color(rgb(if result.is_error { WARN } else { TEXT_DIM }))
                                .child(if result.is_error {
                                    format!("error: {}", result.text)
                                } else {
                                    format!("result: {}", result.text)
                                }),
                        ),
                        None => {
                            call_row.child(div().text_color(rgb(MUTED)).child("waiting for result"))
                        }
                    };
                    call_row.into_any_element()
                })
                .flex_1()
                .min_h_0()
                .w_full(),
            );
        }

        div()
            .id("session-detail-pane")
            .role(Role::Group)
            .aria_label("session detail side pane")
            .flex()
            .flex_col()
            .w(relative(0.42))
            .min_w(px(280.0))
            .h_full()
            .border_l_1()
            .border_color(rgb(HEADER_BG))
            .bg(rgb(BG))
            .child(header)
            .child(content)
    }
}
