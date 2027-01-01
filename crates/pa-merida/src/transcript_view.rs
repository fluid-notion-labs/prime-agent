//! Scrolling list of transcript rows rendered from the shared state.
//! Rows are filtered by the active [`ViewFilter`] before rendering.

use gpui::prelude::*;
use std::rc::Rc;

use gpui::{div, list, px, relative, rgb, AnyElement, Context, Entity, Render, Role, Window};

use crate::app_state::{AppState, TranscriptRow, ViewFilter};
use crate::facet_trace;

/// Palette: dark surfaces, muted labels, per-variant text tones.
const BG: u32 = 0x10_10_14;
const LABEL: u32 = 0x7c_7c_88;
const TEXT: u32 = 0xd8_d8_df;
const TOOL_TEXT: u32 = 0xa8_c4_e0;

/// One transcript row as a styled line: label plus body.
fn row_element(index: usize, row: &TranscriptRow) -> AnyElement {
    let (speaker, text, body_color) = match row {
        TranscriptRow::User { text } => ("you".to_owned(), text.clone(), TEXT),
        TranscriptRow::Assistant { text } => ("assistant".to_owned(), text.clone(), TEXT),
        TranscriptRow::Tool { name, text } => (name.clone(), text.clone(), TOOL_TEXT),
    };
    // Label is the message text (truncated to stay concise); the speaker is the description.
    let preview: String = text.chars().take(120).collect();
    div()
        .id(format!("row-{index}"))
        .pb_2()
        .role(Role::ListItem)
        .aria_label(preview)
        .aria_description(speaker.clone())
        .flex()
        .gap_2()
        .text_size(px(13.0))
        .text_color(rgb(body_color))
        .child(
            div()
                .w(px(72.0))
                .flex_shrink_0()
                .text_color(rgb(LABEL))
                .child(speaker),
        )
        .child(div().flex_1().min_w_0().child(text))
        .into_any_element()
}

/// Empty-state message: different text when a filter is active vs no data yet.
fn empty_message(filter: ViewFilter) -> String {
    match filter {
        ViewFilter::All | ViewFilter::Protocol => "No messages yet".to_owned(),
        other => format!("{}: no messages yet", other.label()),
    }
}

/// Scrolling transcript: rows from app state filtered by the active view filter.
/// Only the rows near the viewport are built and laid out.
pub struct TranscriptView {
    state: Entity<AppState>,
    /// Filtered rows the list reads from; rebuilt when the transcript or filter changes.
    rows: Rc<Vec<TranscriptRow>>,
    synced: Option<(u64, ViewFilter)>,
}

impl TranscriptView {
    /// New transcript view reading the shared state entity.
    #[must_use]
    pub fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            rows: Rc::new(Vec::new()),
            synced: None,
        }
    }
}

impl Render for TranscriptView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::timing::timed("transcript_render_timed");
        let _trace = facet_trace::phase("transcript_render");
        let _stats = crate::frame_stats::transcript_render();
        let st = self.state.read(cx);
        let filter = st.view_filter();
        let list_state = st.transcript_list().clone();
        let current = (st.transcript_revision(), filter);
        if self.synced != Some(current) {
            crate::frame_stats::transcript_rebuilt();
            let sync_started = std::time::Instant::now();
            self.rows = Rc::new(
                st.transcript()
                    .iter()
                    .filter(|row| filter.matches(row))
                    .cloned()
                    .collect(),
            );
            let anchored = list_state.is_following_tail();
            let top = list_state.logical_scroll_top();
            list_state.reset(self.rows.len());
            if !anchored {
                list_state.scroll_to(gpui::ListOffset {
                    item_ix: top.item_ix.min(self.rows.len()),
                    ..top
                });
            }
            self.synced = Some(current);
            tracing::debug!(
                target: "pa_merida::timing",
                name = "transcript_sync",
                rows = self.rows.len(),
                elapsed_us = sync_started.elapsed().as_micros() as u64,
            );
        }

        let rows = Rc::clone(&self.rows);
        div()
            .id("transcript")
            .role(Role::List)
            .aria_label("Transcript")
            .flex_1()
            .w(relative(1.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .p_3()
            .bg(rgb(BG))
            .children(rows.is_empty().then(|| {
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(LABEL))
                    .child(empty_message(filter))
            }))
            .child(
                list(list_state, move |index, _window, _cx| {
                    rows.get(index)
                        .map_or_else(|| div().into_any_element(), |row| row_element(index, row))
                })
                .flex_1()
                .w_full(),
            )
    }
}
