//! Session tree facet with a default-open, read-only tool-call side pane.

use gpui::prelude::*;
use gpui::{
    div, px, rgb, uniform_list, Context, Entity, Render, Role, SharedString,
    UniformListScrollHandle, Window,
};

use crate::app_state::{AppMode, AppState};
use crate::session_detail_view::SessionDetailView;
use crate::session_tree_model::{SessionNodeKind, SessionNodeStatus};

const BG: u32 = 0x10_10_14;
const HEADER_BG: u32 = 0x16_16_1b;
const ROW_BG: u32 = 0x16_16_1b;
const ROW_SEL: u32 = 0x26_26_2e;
const TEXT: u32 = 0xd8_d8_df;
const TEXT_DIM: u32 = 0x9a_9a_a5;
const ACCENT: u32 = 0x4a_9a_df;
const MUTED: u32 = 0x6a_6a_75;
const OK: u32 = 0x3f_bf_6f;
const WARN: u32 = 0xb0_5a_5a;
const INDENT: f32 = 16.0;
const BASE_PAD: f32 = 12.0;

fn kind_glyph(kind: SessionNodeKind) -> (&'static str, u32) {
    match kind {
        SessionNodeKind::Session => ("S", ACCENT),
        SessionNodeKind::Subtask => ("t", TEXT_DIM),
        SessionNodeKind::Bash => ("$", OK),
    }
}

fn status_color(status: SessionNodeStatus) -> u32 {
    match status {
        SessionNodeStatus::Running => ACCENT,
        SessionNodeStatus::Completed => OK,
        SessionNodeStatus::Error => WARN,
    }
}

/// Full-screen session tree and its selected-session detail pane.
pub struct SessionTreeView {
    state: Entity<AppState>,
    detail: Entity<SessionDetailView>,
    scroll: UniformListScrollHandle,
}

impl SessionTreeView {
    /// New view over the shared state entity.
    #[must_use]
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let detail = cx.new(|_| SessionDetailView::new(state.clone()));
        Self {
            state,
            detail,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl Render for SessionTreeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row_count = self.state.read(cx).session_tree_rows().len();

        // Virtualized: only the visible rows are built each frame, so a
        // daemon-scale tree no longer constructs every row on every paint.
        let rows_list = uniform_list(
            "session-tree-rows",
            row_count,
            cx.processor(
                move |this: &mut Self, range: std::ops::Range<usize>, _window, cx| {
                    let state = this.state.read(cx);
                    let rows = state.session_tree_rows();
                    let selected = state.session_tree_selected();
                    range
                        .filter_map(|idx| {
                            let row = rows.get(idx)?;
                            let is_selected = idx == selected;
                            let (glyph, glyph_color) = kind_glyph(row.node.kind);
                            let status_color = status_color(row.node.status);
                            // Tree depth is tiny; f32 pixel precision is never the limit here.
                            #[allow(clippy::cast_precision_loss)]
                            let pad = BASE_PAD + INDENT * row.depth as f32;
                            let row_bg = if is_selected { ROW_SEL } else { ROW_BG };
                            let label: SharedString = row.node.label.clone().into();
                            let status_text: SharedString = match row.node.status {
                                SessionNodeStatus::Running => "running".into(),
                                SessionNodeStatus::Completed => "completed".into(),
                                SessionNodeStatus::Error => "error".into(),
                            };
                            let aria = format!("{} ({})", row.node.label, row.node.id);
                            Some(
                                div()
                                    .id(format!("session-row-{idx}"))
                                    .role(Role::TreeItem)
                                    .aria_label(aria)
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .pl(px(pad))
                                    .py(px(5.0))
                                    .bg(rgb(row_bg))
                                    .when(is_selected, |row| {
                                        row.border_l_2().border_color(rgb(ACCENT))
                                    })
                                    .when(!is_selected, |row| {
                                        row.border_l_2().border_color(rgb(0x00_00_00_u32))
                                    })
                                    .child(div().text_color(rgb(glyph_color)).child(glyph))
                                    .child(
                                        div().flex_1().min_w_0().text_color(rgb(TEXT)).child(label),
                                    )
                                    .child(div().text_color(rgb(status_color)).child(status_text)),
                            )
                        })
                        .collect()
                },
            ),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();

        let mut list = div()
            .id("session-tree")
            .role(Role::Tree)
            .aria_label("session tree")
            .flex()
            .flex_col()
            .w_full()
            .h_full()
            .bg(rgb(BG));
        list = list.child(
            div()
                .px(px(12.0))
                .py(px(8.0))
                .bg(rgb(HEADER_BG))
                .text_color(rgb(TEXT_DIM))
                .child(format!(
                    "session tree ({row_count} rows) · ctrl-enter (app: alt-enter) opens"
                )),
        );

        if row_count == 0 {
            list = list.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_color(rgb(MUTED))
                    .child("no sessions"),
            );
        } else {
            list = list.child(rows_list);
        }

        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(BG))
            .id("session-tree-view")
            .role(Role::Group)
            .aria_label("session tree")
            .child(div().flex_1().min_w_0().h_full().child(list))
            .child(self.detail.clone())
    }
}

/// Convenience: the facet mode this view belongs to (used by the app wiring).
#[must_use]
pub fn session_tree_mode() -> AppMode {
    AppMode::SessionTree
}
