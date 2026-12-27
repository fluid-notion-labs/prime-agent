//! Bevy 3D graph demo: a cached bitmap on the right and the node text tree
//! on the left. The tree is the keyboard and accessibility surface. Rendering
//! runs only for an active window, so headless a11y tests never start a GPU.

use std::cell::Cell as SharedCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    Context, Entity, ImageSource, ObjectFit, Render, RenderImage, SharedString, Window, canvas,
    div, img, px, rgb,
};
use serde_json::{Map, Value};

use crate::bevy_3d::{GraphView3d, YAW_STEPS};
use crate::graph_3d::Scene3d;
use crate::spring_graph::{Edge, EdgeKind, Graph, GraphNode};
use crate::theme;
use crate::tree_view::TreeView;
use crate::view_surface::{Bitmap, Slot};

const CACHE_BUDGET_BYTES: usize = 67_108_864;
const DEMO_NODE_NAMES: [&str; 6] = ["origin", "layout", "scene", "render", "bitmap", "demo"];

/// The small fixed graph shown by the 3D demo.
pub fn demo_graph() -> Graph {
    let edges = [
        (0, 1, EdgeKind::Child),
        (0, 2, EdgeKind::Child),
        (1, 3, EdgeKind::Child),
        (2, 3, EdgeKind::Child),
        (3, 4, EdgeKind::Child),
        (4, 5, EdgeKind::Child),
        (2, 5, EdgeKind::Link),
    ];
    Graph {
        nodes: DEMO_NODE_NAMES
            .iter()
            .map(|label| GraphNode {
                label: (*label).to_owned(),
                id: None,
            })
            .collect(),
        edges: edges
            .iter()
            .map(|&(from, to, kind)| Edge { from, to, kind })
            .collect(),
    }
}

/// One sampled 3D graph and its text fallback.
pub struct Graph3dView {
    graph: GraphView3d,
    tree: Entity<TreeView>,
    node_count: usize,
    edge_count: usize,
    yaw_step: u32,
    measured: Rc<SharedCell<(f32, f32)>>,
    image_cache: Option<(Arc<Bitmap>, Arc<RenderImage>)>,
}

impl Graph3dView {
    pub fn new(graph: Graph, cx: &mut Context<Self>) -> Self {
        let node_count = graph.nodes.len();
        let edge_count = graph.edges.len();
        let list: Map<String, Value> = graph
            .nodes
            .iter()
            .map(|node| (node.label.clone(), Value::String("node".to_owned())))
            .collect();
        let tree = cx.new(|cx| TreeView::new("graph 3d", Value::Object(list), cx));
        let scene = Scene3d::from_graph(&graph);
        let (ready_tx, mut ready_rx) = tokio::sync::mpsc::unbounded_channel();
        cx.spawn(async move |view, cx| {
            while ready_rx.recv().await.is_some() {
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let on_ready = Arc::new(move || {
            let _ = ready_tx.send(());
        });
        Self {
            graph: GraphView3d::new(scene, CACHE_BUDGET_BYTES, on_ready),
            tree,
            node_count,
            edge_count,
            yaw_step: 0,
            measured: Rc::new(SharedCell::new((0.0, 0.0))),
            image_cache: None,
        }
    }

    pub fn tree(&self) -> &Entity<TreeView> {
        &self.tree
    }

    pub fn node_count(&self) -> usize {
        self.node_count
    }

    /// Advance one discrete orbit step. The next paint requests a new cache key.
    pub fn step_yaw(&mut self, cx: &mut Context<Self>) {
        self.yaw_step = (self.yaw_step + 1) % YAW_STEPS;
        cx.notify();
    }

    fn image(&mut self, bitmap: &Arc<Bitmap>) -> Option<Arc<RenderImage>> {
        if let Some((cached_bitmap, image)) = &self.image_cache {
            if Arc::ptr_eq(cached_bitmap, bitmap) {
                return Some(image.clone());
            }
        }
        let buffer =
            image::RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.pixels.to_vec())?;
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.image_cache = Some((bitmap.clone(), image.clone()));
        Some(image)
    }

    fn present(
        &mut self,
        bitmap: &Arc<Bitmap>,
        status: &mut SharedString,
        status_message: &'static str,
    ) -> gpui::AnyElement {
        if let Some(image) = self.image(bitmap) {
            *status = status_message.into();
            img(ImageSource::Render(image))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            *status = "invalid bitmap".into();
            div().child(status.clone()).into_any_element()
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the explicit finite clamp bounds the float-to-integer conversion"
)]
fn clamped_u32(value: f32, min: f32, max: f32) -> u32 {
    if value.is_finite() {
        value.round().clamp(min, max) as u32
    } else {
        min as u32
    }
}

impl Render for Graph3dView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.graph.poll();
        let (measured_width, measured_height) = self.measured.get();
        let width = clamped_u32(measured_width, 1.0, 2048.0);
        let height = clamped_u32(measured_height, 1.0, 2048.0);
        let dpi_milli = clamped_u32(window.scale_factor() * 1000.0, 500.0, 4000.0);
        let has_size = measured_width >= 1.0 && measured_height >= 1.0;
        let slot = (window.is_window_active() && has_size)
            .then(|| self.graph.slot(width, height, dpi_milli, self.yaw_step));
        let aria: SharedString = format!(
            "graph 3d: {} nodes, {} edges, yaw {}",
            self.node_count, self.edge_count, self.yaw_step
        )
        .into();
        let mut status: SharedString = "activate the window to render".into();
        let content: gpui::AnyElement = match slot {
            Some(Slot::Ready(bitmap)) => self.present(&bitmap, &mut status, "ready"),
            Some(Slot::Stale(bitmap)) => self.present(&bitmap, &mut status, "rendering 3d graph"),
            Some(Slot::Failed(message)) => {
                status = message.clone().into();
                div().child(message).into_any_element()
            }
            Some(Slot::Loading) => {
                status = "rendering 3d graph".into();
                div().child(status.clone()).into_any_element()
            }
            None => div().child(status.clone()).into_any_element(),
        };
        let measured = self.measured.clone();
        let probe = canvas(
            move |bounds, window, _| {
                let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                if measured.replace(size) != size {
                    window.refresh();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .id("graph-3d-view")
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
                    .id("graph-3d-plot")
                    .role(Role::Image)
                    .aria_label(aria)
                    .aria_description(status.clone())
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .overflow_hidden()
                    .child(probe)
                    .child(content)
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .px(px(8.0))
                            .py(px(4.0))
                            .text_color(rgb(theme::DIM))
                            .child(status),
                    ),
            )
    }
}
