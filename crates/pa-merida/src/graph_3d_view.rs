//! Bevy 3D graph demo: a cached bitmap on the right and the node text tree
//! on the left. The tree is the keyboard and accessibility surface. Rendering
//! is requested only for an active window, so headless a11y tests request no frames.

use std::cell::Cell as SharedCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    canvas, div, img, px, rgb, Context, Entity, ImageSource, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point, Render, RenderImage, ScrollWheelEvent,
    SharedString, Window,
};
use serde_json::{Map, Value};

use crate::bevy_3d::GraphView3d;
use crate::graph_3d::{CameraState, Scene3d};
use crate::spring_graph::{Edge, EdgeKind, Graph, GraphNode};
use crate::theme;
use crate::tree_view::TreeView;
use crate::view_surface::{Bitmap, Slot};

const CACHE_BUDGET_BYTES: usize = 67_108_864;
const DEMO_NODE_NAMES: [&str; 6] = ["origin", "layout", "scene", "render", "bitmap", "demo"];

type ImageKey = (u32, u32, u32, CameraState);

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
    measured: Rc<SharedCell<(f32, f32)>>,
    drag_position: Option<Point<Pixels>>,
    image_cache: Option<(ImageKey, Arc<RenderImage>)>,
}

impl Graph3dView {
    pub fn new(graph: Graph, cx: &mut Context<Self>) -> Self {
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
            measured: Rc::new(SharedCell::new((0.0, 0.0))),
            drag_position: None,
            image_cache: None,
        }
    }

    pub fn tree(&self) -> &Entity<TreeView> {
        &self.tree
    }

    pub fn node_count(&self) -> usize {
        self.graph.node_count()
    }

    /// Advance one discrete orbit step. The next paint requests a new cache key.
    pub fn step_yaw(&mut self, cx: &mut Context<Self>) {
        self.graph.step_yaw();
        cx.notify();
    }

    fn image(&mut self, key: ImageKey, bitmap: &Arc<Bitmap>) -> Option<Arc<RenderImage>> {
        if let Some((cached_key, image)) = &self.image_cache {
            if *cached_key == key {
                return Some(image.clone());
            }
        }
        let buffer =
            image::RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.pixels.to_vec())?;
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.image_cache = Some((key, image.clone()));
        Some(image)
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
    #[allow(
        clippy::too_many_lines,
        reason = "one-pass GPUI element tree build; splitting fragments the panel layout"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.graph.poll();
        let (measured_width, measured_height) = self.measured.get();
        let width = clamped_u32(measured_width, 1.0, 2048.0);
        let height = clamped_u32(measured_height, 1.0, 2048.0);
        let dpi_milli = clamped_u32(window.scale_factor() * 1000.0, 500.0, 4000.0);
        let yaw_step = self.graph.yaw_step();
        let camera = self.graph.camera();
        let key = (width, height, dpi_milli, camera);
        let has_size = measured_width >= 1.0 && measured_height >= 1.0;
        let slot = (window.is_window_active() && has_size)
            .then(|| self.graph.slot(width, height, dpi_milli));
        let node_count = self.graph.node_count();
        let edge_count = self.graph.edge_count();
        let aria: SharedString =
            format!("graph 3d: {node_count} nodes, {edge_count} edges, yaw {yaw_step}").into();
        let mut status: SharedString = "activate the window to render".into();
        let content: gpui::AnyElement = match slot {
            Some(Slot::Ready(bitmap)) => {
                if let Some(image) = self.image(key, &bitmap) {
                    status = "ready".into();
                    img(ImageSource::Render(image))
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element()
                } else {
                    status = "invalid bitmap".into();
                    div().child(status.clone()).into_any_element()
                }
            }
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
        let yaw = camera.yaw;
        let pitch = camera.pitch;
        let distance = camera.distance;
        let aria_description: SharedString =
            format!("{status}; yaw {yaw:.2}, pitch {pitch:.2}, distance {distance:.2}").into();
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
                    .debug_selector(|| "graph-3d-plot".to_owned())
                    .role(Role::Image)
                    .aria_label(aria)
                    .aria_description(aria_description)
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                            this.drag_position = Some(event.position);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, _| {
                            this.drag_position = None;
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button != Some(MouseButton::Left) {
                            this.drag_position = None;
                            return;
                        }
                        let Some(previous) = this.drag_position else {
                            return;
                        };
                        this.drag_position = Some(event.position);
                        let delta_x = f32::from(event.position.x - previous.x);
                        let delta_y = f32::from(event.position.y - previous.y);
                        if delta_x == 0.0 && delta_y == 0.0 {
                            return;
                        }
                        this.graph.orbit(delta_x, delta_y);
                        cx.notify();
                    }))
                    .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                        let delta = event.delta.pixel_delta(px(20.0));
                        let delta_y = f32::from(delta.y);
                        if delta_y == 0.0 {
                            return;
                        }
                        this.graph.zoom(delta_y);
                        cx.notify();
                    }))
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
