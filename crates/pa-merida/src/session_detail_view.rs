//! Default-open, read-only side pane for the selected session's tool calls.

use gpui::prelude::*;
use gpui::{Context, Entity, Render, Role, ScrollHandle, Window, div, px, relative, rgb};

use crate::app_state::AppState;
use crate::session_detail::{SessionDetail, SessionToolCall, SessionToolKind};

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

pub struct SessionDetailView {
    state: Entity<AppState>,
    scroll: ScrollHandle,
    last_session_id: Option<String>,
}

impl SessionDetailView {
    #[must_use]
    pub fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            scroll: ScrollHandle::default(),
            last_session_id: None,
        }
    }
}

impl Render for SessionDetailView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let selected = state.session_tree_selected_session().cloned();
        let detail = state.session_detail().clone();

        let selected_id = selected
            .as_ref()
            .map(|session| session.active_session_id.clone());
        if self.last_session_id != selected_id {
            self.scroll.set_offset(gpui::Point::default());
            self.last_session_id = selected_id.clone();
        }
        let detail = match selected_id.as_deref() {
            Some(session_id) if detail.session_id == session_id => detail,
            Some(session_id) => SessionDetail {
                session_id: session_id.to_owned(),
                loading: true,
                ..SessionDetail::default()
            },
            None => detail,
        };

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
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .overflow_x_hidden()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(10.0));

        if let Some(error) = detail.error {
            content = content.child(
                div()
                    .id("session-detail-error")
                    .role(Role::Alert)
                    .aria_label("session detail error")
                    .text_color(rgb(WARN))
                    .child(error),
            );
        } else if selected_id.is_none() {
            content = content.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("select a session to see its bash and python calls"),
            );
        } else if detail.loading || detail.session_id.is_empty() {
            content = content.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("loading session details…"),
            );
        } else if detail.calls.is_empty() {
            content = content.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("no bash or python calls in this session"),
            );
        } else {
            for call in detail.calls {
                let SessionToolCall {
                    id: call_id,
                    kind,
                    command,
                    result,
                } = call;
                let kind = match kind {
                    SessionToolKind::Bash => "bash",
                    SessionToolKind::Python => "python",
                };
                let result = result.map(|result| (result.text, result.is_error));
                let aria = match result.as_ref() {
                    Some((text, false)) => format!("{kind}: {command} -> {text}"),
                    Some((text, true)) => format!("{kind}: {command} -> error: {text}"),
                    None => format!("{kind}: {command} -> waiting for result"),
                };
                let short_id = truncated(&call_id, 32);
                let mut call_row = div()
                    .id(format!("session-call-{call_id}"))
                    .role(Role::ListItem)
                    .aria_label(aria)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .w_full()
                    .p(px(8.0))
                    .bg(rgb(ROW_BG))
                    .child(
                        div()
                            .text_color(rgb(TEXT_DIM))
                            .child(format!("{kind} · {short_id}")),
                    )
                    .child(div().text_color(rgb(TEXT)).child(command));
                call_row = match result {
                    Some((text, is_error)) => call_row.child(
                        div()
                            .text_color(rgb(if is_error { WARN } else { TEXT_DIM }))
                            .child(if is_error {
                                format!("error: {text}")
                            } else {
                                format!("result: {text}")
                            }),
                    ),
                    None => {
                        call_row.child(div().text_color(rgb(MUTED)).child("waiting for result"))
                    }
                };
                content = content.child(call_row);
            }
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
