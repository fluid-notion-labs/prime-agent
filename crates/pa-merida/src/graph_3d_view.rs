//! Bevy 3D graph demo: a cached bitmap fills the view. A small scene-name
//! button opens the shared text tree as a scene picker. Rendering is requested
//! only for an active window, so headless a11y tests request no frames.

use std::cell::Cell as SharedCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Context, Entity, ImageSource, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, Point, Render, RenderImage, ScrollWheelEvent, SharedString,
    Window, canvas, div, img, px, rgb,
};
use serde_json::{Map, Value};

use crate::bevy_3d::GraphView3d;
use crate::demos::TreeFile;
use crate::graph_3d::{CameraMode, FlyMove, Scene3d};
use crate::load_trace::LoadTrace;
use crate::molecule_3d::MOLECULES;
use crate::plant_graph::plant_scene;
use crate::spring_graph::{Edge, EdgeKind, Graph, GraphNode};
#[cfg(feature = "symbios")]
use crate::symbios_demo::tree_scene;
use crate::theme;
use crate::timing::timed;
use crate::tree_view::{TreeLeafSelected, TreeView};
use crate::view_surface::{Bitmap, Slot};

const CACHE_BUDGET_BYTES: usize = 67_108_864;
const DEMO_NODE_NAMES: [&str; 6] = ["origin", "layout", "scene", "render", "bitmap", "demo"];

#[derive(Clone, Copy)]
enum SceneChoice {
    Graph,
    Plant,
    #[cfg(feature = "symbios")]
    Symbios,
    Molecule(usize),
}

/// The small fixed graph shown by the 3D demo.
#[must_use]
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
        SceneChoice::Plant => plant_scene(),
        #[cfg(feature = "symbios")]
        SceneChoice::Symbios => tree_scene(),
        SceneChoice::Molecule(index) => MOLECULES[index].scene(),
    }
}

/// One sampled 3D scene and its pop-out scene picker.
pub struct Graph3dView {
    graph: GraphView3d,
    source_graph: Graph,
    choice: SceneChoice,
    picker: Entity<TreeView>,
    picker_open: bool,
    on_ready: Arc<dyn Fn() + Send + Sync>,
    measured: Rc<SharedCell<(f32, f32)>>,
    drag_position: Option<Point<Pixels>>,
    image_cache: Option<(Arc<Bitmap>, Arc<RenderImage>)>,
    trace: Arc<LoadTrace>,
}

impl Graph3dView {
    pub fn new(graph: Graph, cx: &mut Context<Self>) -> Self {
        Self::with_scene(graph, SceneChoice::Graph, cx)
    }

    /// The plant graph demo: opens on the plant scene; the picker still lists the other scenes.
    pub fn plant(cx: &mut Context<Self>) -> Self {
        Self::with_scene(demo_graph(), SceneChoice::Plant, cx)
    }

    /// The symbios tree demo: opens on the L-system tree scene.
    #[cfg(feature = "symbios")]
    pub fn symbios(cx: &mut Context<Self>) -> Self {
        Self::with_scene(demo_graph(), SceneChoice::Symbios, cx)
    }

    fn with_scene(graph: Graph, choice: SceneChoice, cx: &mut Context<Self>) -> Self {
        let trace = LoadTrace::new("graph_3d");
        let scene = scene_for(choice, &graph);
        trace.mark("scene_built");
        let mut groups: BTreeMap<&str, Map<String, Value>> = BTreeMap::new();
        groups
            .entry("graph")
            .or_default()
            .insert("graph 3d".to_owned(), Value::String("scene".to_owned()));
        for molecule in MOLECULES {
            groups.entry(molecule.group).or_default().insert(
                molecule.name.to_owned(),
                Value::String(molecule.formula.to_owned()),
            );
        }
        let picker_file: TreeFile = Some((
            "scenes".to_owned(),
            Value::Object(
                groups
                    .into_iter()
                    .map(|(group, leaves)| (group.to_owned(), Value::Object(leaves)))
                    .collect(),
            ),
        ));
        let Some((picker_title, picker_value)) = picker_file else {
            unreachable!("the scene picker always has a TreeFile")
        };
        let picker = cx.new(|cx| TreeView::new(&picker_title, picker_value, cx));
        trace.mark("picker_built");
        cx.subscribe(&picker, |this, _, event: &TreeLeafSelected, cx| {
            let choice = if event.path == "/graph/graph 3d" {
                Some(SceneChoice::Graph)
            } else {
                MOLECULES
                    .iter()
                    .position(|molecule| {
                        event.path == format!("/{}/{}", molecule.group, molecule.name)
                    })
                    .map(SceneChoice::Molecule)
            };
            if let Some(choice) = choice {
                this.set_scene(choice, cx);
                this.close_picker(cx);
            }
        })
        .detach();
        let (ready_tx, mut ready_rx) = tokio::sync::mpsc::unbounded_channel();
        cx.spawn(async move |view, cx| {
            while ready_rx.recv().await.is_some() {
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let ready_trace = trace.clone();
        let on_ready: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            ready_trace.mark("first_bitmap_delivered");
            let _ = ready_tx.send(());
        });
        cx.on_release(|view, cx| {
            if let Some((_, image)) = view.image_cache.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let renderer = GraphView3d::new(scene, CACHE_BUDGET_BYTES, on_ready.clone(), trace.clone());
        trace.mark("view_built");
        Self {
            graph: renderer,
            source_graph: graph,
            choice,
            picker,
            picker_open: false,
            on_ready,
            measured: Rc::new(SharedCell::new((0.0, 0.0))),
            drag_position: None,
            image_cache: None,
            trace,
        }
    }

    #[must_use]
    pub fn tree(&self) -> &Entity<TreeView> {
        &self.picker
    }

    pub(crate) fn picker_open(&self) -> bool {
        self.picker_open
    }

    pub(crate) fn close_picker(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = self.picker_open;
        if was_open {
            self.picker_open = false;
            cx.notify();
        }
        was_open
    }

    #[must_use]
    pub fn node_count(&self) -> usize {
        self.graph.node_count()
    }

    /// Cycle through the graph and registered molecules without rebuilding the renderer.
    pub(crate) fn cycle_scene(&mut self, cx: &mut Context<Self>) {
        let next = match self.choice {
            SceneChoice::Graph | SceneChoice::Plant => SceneChoice::Molecule(0),
            #[cfg(feature = "symbios")]
            SceneChoice::Symbios => SceneChoice::Molecule(0),
            SceneChoice::Molecule(index) => {
                if index + 1 < MOLECULES.len() {
                    SceneChoice::Molecule(index + 1)
                } else {
                    SceneChoice::Graph
                }
            }
        };
        self.set_scene(next, cx);
    }

    fn set_scene(&mut self, choice: SceneChoice, cx: &mut Context<Self>) {
        self.choice = choice;
        let scene = scene_for(self.choice, &self.source_graph);
        self.graph.retarget(scene, self.on_ready.clone());
        cx.notify();
    }

    /// Advance one discrete orbit step. The next paint requests a new cache key.
    pub fn step_yaw(&mut self, cx: &mut Context<Self>) {
        self.graph.step_yaw();
        cx.notify();
    }

    pub(crate) fn toggle_camera_mode(&mut self, cx: &mut Context<Self>) {
        self.graph.toggle_camera_mode();
        cx.notify();
    }

    /// Applies a fly-mode key (`w a s d q e`). Returns whether the key moved the camera.
    pub(crate) fn fly_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let movement = match key {
            "w" => FlyMove::Forward,
            "s" => FlyMove::Back,
            "a" => FlyMove::Left,
            "d" => FlyMove::Right,
            "e" => FlyMove::Up,
            "q" => FlyMove::Down,
            _ => return false,
        };
        if self.graph.camera().mode != CameraMode::Fly {
            return false;
        }
        self.graph.fly(movement);
        cx.notify();
        true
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
        let _decode = timed("graph_3d_image_decode");
        let buffer =
            image::RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.pixels.to_vec())?;
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.trace.mark("first_image_decoded");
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
            self.trace.finish("first_image_in_frame");
            *status = status_message.into();
            img(ImageSource::Render(image))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            *status = "invalid bitmap".into();
            div().size_full().into_any_element()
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
        let has_size = measured_width >= 1.0 && measured_height >= 1.0;
        let slot = (window.is_window_active() && has_size)
            .then(|| self.graph.slot(width, height, dpi_milli));
        let node_count = self.graph.node_count();
        let edge_count = self.graph.edge_count();
        let scene_label = match self.choice {
            SceneChoice::Graph => "graph 3d".to_owned(),
            SceneChoice::Plant => "plant graph".to_owned(),
            #[cfg(feature = "symbios")]
            SceneChoice::Symbios => "symbios tree".to_owned(),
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
                status = message.into();
                div().size_full().into_any_element()
            }
            Some(Slot::Loading) => {
                status = "rendering 3d graph".into();
                div().size_full().into_any_element()
            }
            None => div().size_full().into_any_element(),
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
        let scene_button = div()
            .id("graph-3d-scene-button")
            .role(Role::Button)
            .aria_label(format!("{scene_label} scene picker"))
            .absolute()
            .top_0()
            .left_0()
            .m(px(8.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(rgb(theme::BAR))
            .text_color(rgb(theme::TEXT))
            .text_size(px(12.0))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_: &mut Self, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.picker_open = true;
                cx.notify();
            }))
            .child(scene_label);
        let dismiss_picker = cx.listener(
            |this: &mut Self, _: &MouseDownEvent, _, cx: &mut Context<Self>| {
                this.close_picker(cx);
                cx.stop_propagation();
            },
        );
        let keep_picker_open = cx.listener(
            |_: &mut Self, _: &MouseDownEvent, _, cx: &mut Context<Self>| {
                cx.stop_propagation();
            },
        );
        let plot = div()
            .id("graph-3d-plot")
            .debug_selector(|| "graph-3d-plot".to_owned())
            .role(Role::Image)
            .aria_label(aria)
            .aria_description(aria_description)
            .relative()
            .size_full()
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
            .child(scene_button)
            .when(self.picker_open, |plot| {
                plot.child(
                    div()
                        .id("graph-3d-picker-backdrop")
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_start()
                        .justify_center()
                        .pt(px(48.0))
                        .bg(rgb(theme::BG))
                        .on_mouse_down(MouseButton::Left, dismiss_picker)
                        .child(
                            div()
                                .id("graph-3d-scene-popout")
                                .role(Role::Group)
                                .aria_label("scene picker")
                                .w(px(360.0))
                                .h(px(320.0))
                                .border_1()
                                .border_color(rgb(theme::BORDER))
                                .bg(rgb(theme::BG))
                                .on_mouse_down(MouseButton::Left, keep_picker_open)
                                .child(self.picker.clone()),
                        ),
                )
            });
        div()
            .id("graph-3d-view")
            .size_full()
            .relative()
            .bg(rgb(theme::BG))
            .child(plot)
    }
}
