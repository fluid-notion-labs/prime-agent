//! Bevy 3D graph demo: a cached bitmap on the right and the node text tree
//! on the left. The tree is the keyboard and accessibility surface. Rendering
//! is requested only for an active window, so headless a11y tests request no frames.

use std::cell::Cell as SharedCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, ImageSource, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, Pixels, Point, Render, RenderImage, ScrollWheelEvent, SharedString, Window, canvas,
    div, img, px, rgb,
};
use serde_json::{Map, Value};

use crate::bevy_3d::GraphView3d;
use crate::graph_3d::Scene3d;
use crate::molecule_3d::MOLECULES;
use crate::spring_graph::{Edge, EdgeKind, Graph, GraphNode};
use crate::theme;
use crate::tree_view::TreeView;
use crate::view_surface::{Bitmap, Slot};

const CACHE_BUDGET_BYTES: usize = 67_108_864;
const DEMO_NODE_NAMES: [&str; 6] = ["origin", "layout", "scene", "render", "bitmap", "demo"];

#[derive(Clone, Copy)]
enum SceneChoice {
    Graph,
    Molecule(usize),
}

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

fn scene_for(choice: SceneChoice, graph: &Graph) -> Scene3d {
    match choice {
        SceneChoice::Graph => Scene3d::from_graph(graph),
        SceneChoice::Molecule(index) => MOLECULES[index].scene(),
    }
}

fn tree_for(choice: SceneChoice, graph: &Graph, cx: &mut Context<Graph3dView>) -> Entity<TreeView> {
    let (title, value) = match choice {
        SceneChoice::Graph => {
            let list: Map<String, Value> = graph
                .nodes
                .iter()
                .map(|node| (node.label.clone(), Value::String("node".to_owned())))
                .collect();
            ("graph 3d".to_owned(), Value::Object(list))
        }
        SceneChoice::Molecule(index) => {
            let molecule = &MOLECULES[index];
            let list: Map<String, Value> = molecule
                .atoms
                .iter()
                .enumerate()
                .map(|(atom_index, atom)| {
                    let atom_number = atom_index + 1;
                    let symbol = atom.element.symbol();
                    (
                        format!("atom {atom_number}: {symbol}"),
                        Value::String("atom".to_owned()),
                    )
                })
                .collect();
            let name = molecule.name;
            let formula = molecule.formula;
            (
                format!("molecule: {name} {formula} (schematic)"),
                Value::Object(list),
            )
        }
    };
    cx.new(|cx| TreeView::new(&title, value, cx))
}

/// One sampled 3D scene and its text fallback.
pub struct Graph3dView {
    graph: GraphView3d,
    source_graph: Graph,
    choice: SceneChoice,
    tree: Entity<TreeView>,
    on_ready: Arc<dyn Fn() + Send + Sync>,
    measured: Rc<SharedCell<(f32, f32)>>,
    drag_position: Option<Point<Pixels>>,
    image_cache: Option<(Arc<Bitmap>, Arc<RenderImage>)>,
}

impl Graph3dView {
    pub fn new(graph: Graph, cx: &mut Context<Self>) -> Self {
        let choice = SceneChoice::Graph;
        let tree = tree_for(choice, &graph, cx);
        let scene = scene_for(choice, &graph);
        let (ready_tx, mut ready_rx) = tokio::sync::mpsc::unbounded_channel();
        cx.spawn(async move |view, cx| {
            while ready_rx.recv().await.is_some() {
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let on_ready: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = ready_tx.send(());
        });
        cx.on_release(|view, cx| {
            if let Some((_, image)) = view.image_cache.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            graph: GraphView3d::new(scene, CACHE_BUDGET_BYTES, on_ready.clone()),
            source_graph: graph,
            choice,
            tree,
            on_ready,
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

    /// Cycle graph, water, ammonia and ethanol without rebuilding the renderer.
    pub(crate) fn cycle_scene(&mut self, cx: &mut Context<Self>) {
        self.choice = match self.choice {
            SceneChoice::Graph => SceneChoice::Molecule(0),
            SceneChoice::Molecule(index) => {
                if index + 1 < MOLECULES.len() {
                    SceneChoice::Molecule(index + 1)
                } else {
                    SceneChoice::Graph
                }
            }
        };
        let scene = scene_for(self.choice, &self.source_graph);
        self.graph.retarget(scene, self.on_ready.clone());
        self.tree = tree_for(self.choice, &self.source_graph, cx);
        cx.notify();
    }

    /// Advance one discrete orbit step. The next paint requests a new cache key.
    pub fn step_yaw(&mut self, cx: &mut Context<Self>) {
        self.graph.step_yaw();
        cx.notify();
    }

    fn clear_image(&mut self, window: &mut Window, cx: &mut App) {
        if let Some((_, image)) = self.image_cache.take() {
            cx.drop_image(image, Some(window));
        }
    }

    fn image(
        &mut self,
        bitmap: &Arc<Bitmap>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        if let Some((cached_bitmap, image)) = &self.image_cache {
            if Arc::ptr_eq(cached_bitmap, bitmap) {
                return Some(image.clone());
            }
        }
        let buffer =
            image::RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.pixels.to_vec())?;
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.clear_image(window, cx);
        self.image_cache = Some((bitmap.clone(), image.clone()));
        Some(image)
    }

    fn present(
        &mut self,
        bitmap: &Arc<Bitmap>,
        status: &mut SharedString,
        status_message: &'static str,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::AnyElement {
        if let Some(image) = self.image(bitmap, window, cx) {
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.graph.poll();
        let (measured_width, measured_height) = self.measured.get();
        let width = clamped_u32(measured_width, 1.0, 2048.0);
        let height = clamped_u32(measured_height, 1.0, 2048.0);
        let dpi_milli = clamped_u32(window.scale_factor() * 1000.0, 500.0, 4000.0);
        let yaw_step = self.graph.yaw_step();
        let camera = self.graph.camera();
        let has_size = measured_width >= 1.0 && measured_height >= 1.0;
        let slot = (window.is_window_active() && has_size)
            .then(|| self.graph.slot(width, height, dpi_milli));
        let node_count = self.graph.node_count();
        let edge_count = self.graph.edge_count();
        let scene_label = match self.choice {
            SceneChoice::Graph => "graph 3d".to_owned(),
            SceneChoice::Molecule(index) => {
                let name = MOLECULES[index].name;
                format!("molecule 3d: {name}")
            }
        };
        let aria: SharedString =
            format!("{scene_label}: {node_count} nodes, {edge_count} edges, yaw {yaw_step}").into();
        let mut status: SharedString = "activate the window to render".into();
        if matches!(&slot, Some(Slot::Loading | Slot::Failed(_))) {
            self.clear_image(window, cx);
        }
        let content: gpui::AnyElement = match slot {
            Some(Slot::Ready(bitmap)) => self.present(&bitmap, &mut status, "ready", window, cx),
            Some(Slot::Stale(bitmap)) => {
                self.present(&bitmap, &mut status, "rendering 3d graph", window, cx)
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
                    .flex()
                    .flex_col()
                    .border_r_1()
                    .border_color(rgb(theme::BORDER))
                    .child(div().flex_1().min_h_0().child(self.tree.clone()))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .text_color(rgb(theme::DIM))
                            .child("m: cycle molecules / graph"),
                    ),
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
