//! Line chart of a small series (the kit chart spike): [`gpui_kit`]'s `LineChart`
//! paints on the right; the text [`TreeView`] on the left lists every point and
//! is the keyboard and accessibility surface, because the kit chart exposes no
//! accessibility nodes of its own.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{div, px, rgb, Context, Entity, Render, SharedString, Window};
use gpui_kit::component::chart::LineChart;
use serde_json::{Map, Value};

use crate::theme;
use crate::tree_view::TreeView;

/// Demo series: tokens used per turn.
#[must_use]
pub fn demo_token_usage() -> Vec<(String, f64)> {
    [
        1200.0, 1850.0, 2400.0, 2100.0, 3300.0, 2900.0, 4100.0, 3800.0, 5200.0, 4700.0, 6100.0,
        5600.0,
    ]
    .iter()
    .enumerate()
    .map(|(i, v)| (format!("t{}", i + 1), *v))
    .collect()
}

pub struct ChartView {
    title: SharedString,
    points: Vec<(String, f64)>,
    tree: Entity<TreeView>,
}

impl ChartView {
    // Demo point values are small positive token counts; rounding to i64 is safe.
    #[allow(clippy::cast_possible_truncation)]
    pub fn new(title: &str, points: Vec<(String, f64)>, cx: &mut Context<Self>) -> Self {
        let list: Map<String, Value> = points
            .iter()
            .map(|(label, value)| (label.clone(), Value::from(value.round() as i64)))
            .collect();
        let tree = cx.new(|cx| TreeView::new(title, Value::Object(list), cx));
        Self {
            title: title.to_owned().into(),
            points,
            tree,
        }
    }

    #[must_use]
    pub fn tree(&self) -> &Entity<TreeView> {
        &self.tree
    }

    #[must_use]
    pub fn points(&self) -> &[(String, f64)] {
        &self.points
    }
}

impl Render for ChartView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let aria: SharedString =
            format!("chart: {}, {} points", self.title, self.points.len()).into();
        let chart = LineChart::new(self.points.clone())
            .x(|p: &(String, f64)| p.0.clone())
            .y(|p: &(String, f64)| p.1)
            .dot()
            .interactive(false);
        div()
            .id("chart-view")
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(theme::BG))
            .child(
                div()
                    .w(px(320.0))
                    .h_full()
                    .border_r_1()
                    .border_color(rgb(theme::BORDER))
                    .child(self.tree.clone()),
            )
            .child(
                div()
                    .id("chart-plot")
                    .role(Role::Image)
                    .aria_label(aria)
                    .flex_1()
                    .h_full()
                    .p(px(16.0))
                    .child(chart),
            )
    }
}
