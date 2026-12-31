//! Rolling summaries facet: timeline with the compaction boundary and cut,
//! the chunk table, and summarizer spend. Read-only; the data is fetched off
//! the paint path and stored in [`crate::app_state::AppState`].

use gpui::prelude::*;
use gpui::{div, px, rgb, Context, Entity, Render, Role, SharedString, Window};

use crate::app_state::AppState;
use crate::rolling_model::{RollingModel, RollingView as RollingRows, TimelineMark};

const BG: u32 = 0x10_10_14;
const HEADER_BG: u32 = 0x16_16_1b;
const TEXT: u32 = 0xd8_d8_df;
const TEXT_DIM: u32 = 0x9a_9a_a5;
const MUTED: u32 = 0x6a_6a_75;
const ACCENT: u32 = 0x4a_9a_df;
const OK: u32 = 0x3f_bf_6f;
const WARN: u32 = 0xb0_5a_5a;

fn mark_text(mark: TimelineMark) -> (&'static str, u32) {
    match mark {
        TimelineMark::Summarized => ("summarize", TEXT_DIM),
        TimelineMark::Boundary => ("boundary", ACCENT),
        TimelineMark::Cut => ("cut", WARN),
        TimelineMark::BoundaryAndCut => ("boundary + cut", WARN),
        TimelineMark::Kept => ("kept", OK),
    }
}

fn heading(text: &str) -> impl IntoElement {
    div()
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(4.0))
        .text_color(rgb(TEXT_DIM))
        .child(text.to_owned())
}

fn body(view: &RollingRows) -> gpui::Div {
    let mut page = div().flex().flex_col().w_full();
    let verdict_color = if view.verdict == "Full" { OK } else { WARN };
    page = page.child(
        div()
            .id("rolling-verdict")
            .role(Role::Group)
            .aria_label(format!("next compaction: {}", view.verdict))
            .px(px(12.0))
            .py(px(6.0))
            .text_color(rgb(verdict_color))
            .child(format!("next compaction: {}", view.verdict)),
    );

    page = page.child(heading("timeline"));
    for line in &view.timeline {
        let (mark, color) = mark_text(line.mark);
        let aria = format!("row {} {} {}: {mark}", line.index, line.kind, line.id);
        page = page.child(
            div()
                .id(format!("rolling-row-{}", line.index))
                .role(Role::ListItem)
                .aria_label(aria)
                .flex()
                .gap(px(16.0))
                .px(px(12.0))
                .py(px(2.0))
                .child(
                    div()
                        .w(px(48.0))
                        .text_color(rgb(MUTED))
                        .child(line.index.to_string()),
                )
                .child(
                    div()
                        .w(px(160.0))
                        .text_color(rgb(TEXT))
                        .child(line.kind.clone()),
                )
                .child(
                    div()
                        .w(px(96.0))
                        .text_color(rgb(TEXT_DIM))
                        .child(line.id.clone()),
                )
                .child(div().text_color(rgb(color)).child(mark)),
        );
    }

    page = page.child(heading("chunks"));
    if view.chunks.is_empty() {
        page = page.child(
            div()
                .px(px(12.0))
                .text_color(rgb(MUTED))
                .child("no summary chunks"),
        );
    }
    for chunk in &view.chunks {
        let aria = format!(
            "chunk {}: {} to {}, {}, {}",
            chunk.index, chunk.from, chunk.to, chunk.model, chunk.usage
        );
        page = page.child(
            div()
                .id(format!("rolling-chunk-{}", chunk.index))
                .role(Role::ListItem)
                .aria_label(aria)
                .flex()
                .gap(px(16.0))
                .px(px(12.0))
                .py(px(2.0))
                .text_color(rgb(TEXT))
                .child(
                    div()
                        .w(px(48.0))
                        .text_color(rgb(MUTED))
                        .child(chunk.index.to_string()),
                )
                .child(
                    div()
                        .w(px(200.0))
                        .child(format!("{} → {}", chunk.from, chunk.to)),
                )
                .child(div().w(px(220.0)).child(chunk.model.clone()))
                .child(div().text_color(rgb(TEXT_DIM)).child(chunk.usage.clone())),
        );
    }

    page.child(heading("spend"))
        .child(
            div()
                .px(px(12.0))
                .text_color(rgb(TEXT))
                .child(view.chunk_spend.clone()),
        )
        .child(
            div()
                .px(px(12.0))
                .pb(px(8.0))
                .text_color(rgb(TEXT))
                .child(view.compaction_spend.clone()),
        )
}

/// Full-screen rolling summaries view.
pub struct RollingSummariesView {
    state: Entity<AppState>,
}

impl RollingSummariesView {
    /// New view over the shared state entity.
    #[must_use]
    pub fn new(state: Entity<AppState>) -> Self {
        Self { state }
    }
}

impl Render for RollingSummariesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::timing::timed("rolling_render");
        let model = self.state.read(cx).rolling().clone();
        let content = match &model {
            RollingModel::Loaded(view) => body(view),
            RollingModel::NotLoaded => div()
                .px(px(12.0))
                .py(px(8.0))
                .text_color(rgb(MUTED))
                .child("no report yet"),
            RollingModel::Failed(error) => {
                let error: SharedString = error.clone().into();
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_color(rgb(WARN))
                    .child(error)
            }
        };
        div()
            .id("rolling-summaries")
            .role(Role::Group)
            .aria_label("rolling summaries")
            .text_size(crate::text_scale::TRANSCRIPT)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .bg(rgb(HEADER_BG))
                    .text_color(rgb(TEXT_DIM))
                    .child("rolling summaries · esc returns"),
            )
            .child(
                div()
                    .id("rolling-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}
