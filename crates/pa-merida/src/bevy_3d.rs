//! Bevy renderer for the 3D graph view (cargo feature `bevy-3d`).
//!
//! Bevy is used for 3D only: it draws the scene offscreen on its own wgpu
//! device and the pixels come back as a [`Bitmap`] through the shared
//! [`ViewSurface`] seam. Layout, labels and everything 2D stay in gpui.
//! One dedicated thread owns a long-lived headless bevy app. Render requests
//! arrive over a channel, so paint never waits for app startup or readback.

use std::any::Any;
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use bevy::{
    app::{App, PluginsState, SubApps},
    camera::RenderTarget,
    prelude::*,
    render::{
        RenderPlugin,
        pipelined_rendering::PipelinedRenderingPlugin,
        render_resource::{PollType, TextureFormat},
        renderer::RenderDevice,
        view::screenshot::{Screenshot, ScreenshotCaptured},
    },
    window::{ExitCondition, WindowPlugin},
};

use crate::graph_3d::{
    CameraMode, CameraState, DEFAULT_EDGE_RADIUS, FlyMove, NodeShape, NodeStyle, Scene3d,
};
use crate::load_trace::LoadTrace;
use crate::view_surface::{Bitmap, Renderer, Slot, ViewKey, ViewSurface};

/// Disc height as a fraction of its radius.
const DISC_THICKNESS: f32 = 0.12;
/// Frames drawn after the first scene is installed. Later requests reuse the app.
const WARMUP_FRAMES: usize = 3;
/// Frames pumped before giving up on one screenshot readback.
const MAX_FRAMES: usize = 120;
type UpdateWorld = Box<dyn FnOnce(&mut World, Handle<Image>) + Send + 'static>;
type RenderResult = Result<Bitmap, String>;

struct RenderRequest {
    width: u32,
    height: u32,
    dpi_milli: u32,
    update: UpdateWorld,
    response: Sender<RenderResult>,
}

enum RenderCommand {
    Render(RenderRequest),
    Shutdown,
}

/// Client handle for the one app owned by the render thread.
struct PersistentApp {
    commands: Sender<RenderCommand>,
    thread: Option<JoinHandle<()>>,
    trace: Arc<LoadTrace>,
}

impl PersistentApp {
    fn new(trace: Arc<LoadTrace>) -> Self {
        let (commands, requests) = mpsc::channel();
        let render_trace = trace.clone();
        let thread = std::thread::Builder::new()
            .name("bevy-3d-render".to_string())
            .spawn(move || render_thread(&requests, render_trace))
            .expect("spawn bevy render thread");
        Self {
            commands,
            thread: Some(thread),
            trace,
        }
    }

    /// Runs on the render thread. Callers are `ViewSurface` workers or tests,
    /// never the paint thread.
    fn render_with(
        &self,
        width: u32,
        height: u32,
        dpi_milli: u32,
        update: impl FnOnce(&mut World, Handle<Image>) + Send + 'static,
    ) -> RenderResult {
        let (response, result) = mpsc::channel();
        self.commands
            .send(RenderCommand::Render(RenderRequest {
                width,
                height,
                dpi_milli,
                update: Box::new(update),
                response,
            }))
            .map_err(|_| "bevy render thread is not running".to_string())?;
        result
            .recv()
            .map_err(|_| "bevy render thread stopped without a result".to_string())?
    }
}

impl Drop for PersistentApp {
    fn drop(&mut self) {
        // The thread may already have stopped after returning a render error.
        let _ = self.commands.send(RenderCommand::Shutdown);
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                tracing::error!("bevy render thread panicked during shutdown");
            }
        }
    }
}

fn physical_size(width: u32, height: u32, dpi_milli: u32) -> (u32, u32) {
    let physical_dimension = |logical| {
        let scaled = (u64::from(logical) * u64::from(dpi_milli) + 500) / 1000;
        u32::try_from(scaled).unwrap_or(u32::MAX).max(1)
    };
    (physical_dimension(width), physical_dimension(height))
}

struct RenderState {
    sub_apps: SubApps,
    target: Handle<Image>,
    size: (u32, u32),
    warmed_up: bool,
    next_request_id: u64,
    screenshot_tx: Sender<(u64, Image)>,
    screenshot_rx: Receiver<(u64, Image)>,
    trace: Arc<LoadTrace>,
}

impl RenderState {
    // Result is the startup-error shape render_thread matches via catch_unwind
    // (Ok(Err(message)) reports a failed startup); keep it for that match.
    #[allow(clippy::unnecessary_wraps)]
    fn new(trace: Arc<LoadTrace>) -> Result<Self, String> {
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    ..default()
                })
                .disable::<PipelinedRenderingPlugin>()
                .disable::<bevy::log::LogPlugin>(),
        );
        trace.mark("bevy_plugins_added");
        while app.plugins_state() == PluginsState::Adding {
            std::thread::yield_now();
        }
        trace.mark("bevy_renderer_ready");
        app.finish();
        app.cleanup();
        trace.mark("bevy_app_finished");
        let mut sub_apps = std::mem::take(app.sub_apps_mut());
        let target = sub_apps
            .main
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(Image::new_target_texture(
                1,
                1,
                TextureFormat::Rgba8UnormSrgb,
                None,
            ));
        let (screenshot_tx, screenshot_rx) = mpsc::channel();
        Ok(Self {
            sub_apps,
            target,
            size: (1, 1),
            warmed_up: false,
            next_request_id: 0,
            screenshot_tx,
            screenshot_rx,
            trace,
        })
    }

    fn update(&mut self) -> Result<(), String> {
        self.sub_apps.update();
        self.sub_apps
            .main
            .world()
            .resource::<RenderDevice>()
            .wgpu_device()
            .poll(PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(|error| format!("gpu poll failed: {error}"))?;
        Ok(())
    }

    fn render(&mut self, request: RenderRequest) -> RenderResult {
        let RenderRequest {
            width: logical_width,
            height: logical_height,
            dpi_milli,
            update,
            ..
        } = request;
        let (width, height) = physical_size(logical_width, logical_height, dpi_milli);
        if self.size != (width, height) {
            let old_target = self.target.clone();
            self.target = {
                let mut images = self
                    .sub_apps
                    .main
                    .world_mut()
                    .resource_mut::<Assets<Image>>();
                images.remove(&old_target);
                images.add(Image::new_target_texture(
                    width,
                    height,
                    TextureFormat::Rgba8UnormSrgb,
                    None,
                ))
            };
            self.size = (width, height);
        }
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1);
        let target = self.target.clone();
        let world = self.sub_apps.main.world_mut();
        update(world, target.clone());
        self.trace.mark("scene_installed");
        let mut cameras = world.query::<(&RenderTarget, &mut Projection)>();
        for (render_target, mut projection) in cameras.iter_mut(world) {
            let RenderTarget::Image(image_target) = render_target else {
                continue;
            };
            if image_target.handle.id() == target.id() {
                // The manual target swap kept the previous aspect in bevy's
                // automatic camera update. Refresh it before rendering.
                #[allow(
                    clippy::cast_precision_loss,
                    reason = "pixel dimensions are small and exact in f32"
                )]
                projection.update(width as f32, height as f32);
            }
        }
        if !self.warmed_up {
            for _ in 0..WARMUP_FRAMES {
                self.update()?;
            }
            self.warmed_up = true;
            self.trace.mark("warmup_frames");
        }
        let screenshot_tx = self.screenshot_tx.clone();
        self.sub_apps
            .main
            .world_mut()
            .spawn(Screenshot::image(self.target.clone()))
            .observe(move |captured: On<ScreenshotCaptured>| {
                let _ = screenshot_tx.send((request_id, captured.image.clone()));
            });
        for _ in 0..MAX_FRAMES {
            self.update()?;
            if let Ok((captured_id, image)) = self.screenshot_rx.try_recv() {
                if captured_id != request_id {
                    continue;
                }
                let pixels = image.data.ok_or("screenshot has no pixel data")?;
                if pixels.len() != (width * height * 4) as usize {
                    return Err(format!(
                        "screenshot has {} bytes, want {width}x{height}x4",
                        pixels.len(),
                    ));
                }
                self.trace.mark("first_frame_readback");
                return Ok(Bitmap {
                    width,
                    height,
                    pixels: pixels.into(),
                });
            }
        }
        Err("3D render produced no frame".to_string())
    }
}

fn panic_message(panic: &(dyn Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string))
        .unwrap_or_default()
}

fn render_thread(requests: &Receiver<RenderCommand>, trace: Arc<LoadTrace>) {
    let first_request = trace.clone();
    let (mut state, startup_error) = match std::panic::catch_unwind(|| RenderState::new(trace)) {
        Ok(Ok(state)) => (Some(state), None),
        Ok(Err(message)) => (None, Some(message)),
        Err(panic) => (
            None,
            Some(format!(
                "bevy render thread panicked: {}",
                panic_message(panic.as_ref())
            )),
        ),
    };
    while let Ok(command) = requests.recv() {
        match command {
            RenderCommand::Shutdown => break,
            RenderCommand::Render(request) => {
                first_request.mark("first_render_request");
                let response = request.response.clone();
                let Some(state) = state.as_mut() else {
                    let message = startup_error
                        .clone()
                        .unwrap_or_else(|| "bevy renderer is unavailable".to_string());
                    if response.send(Err(message)).is_err() {
                        break;
                    }
                    continue;
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    state.render(request)
                }));
                let (result, failed) = match result {
                    Ok(Ok(bitmap)) => (Ok(bitmap), false),
                    Ok(Err(message)) => (Err(message), true),
                    Err(panic) => (
                        Err(format!(
                            "bevy render thread panicked: {}",
                            panic_message(panic.as_ref())
                        )),
                        true,
                    ),
                };
                if response.send(result).is_err() || failed {
                    break;
                }
            }
        }
    }
}

struct SceneRenderer {
    scene: Scene3d,
    /// Camera state per content hash, filled by the view before it asks for a slot.
    cameras: Arc<Mutex<HashMap<u64, CameraState>>>,
    app: Arc<PersistentApp>,
}

impl Renderer for SceneRenderer {
    fn render(&self, key: ViewKey) -> Result<Bitmap, String> {
        let camera = self
            .cameras
            .lock()
            .map_err(|_| "camera table poisoned".to_string())?
            .get(&key.content_hash)
            .copied()
            .ok_or_else(|| "no camera registered for view".to_string())?;
        render_scene(
            &self.app,
            &self.scene,
            camera,
            key.width,
            key.height,
            key.dpi_milli,
        )
    }
}

fn render_scene(
    app: &PersistentApp,
    scene: &Scene3d,
    camera: CameraState,
    width: u32,
    height: u32,
    dpi_milli: u32,
) -> Result<Bitmap, String> {
    let scene = scene.clone();
    app.render_with(width, height, dpi_milli, move |world, target| {
        spawn_scene(world, &scene, target, camera);
    })
}

#[derive(Resource)]
struct GraphAssets {
    sphere_mesh: Handle<Mesh>,
    disc_mesh: Handle<Mesh>,
    edge_mesh: Handle<Mesh>,
    node_materials: HashMap<[u8; 3], Handle<StandardMaterial>>,
    edge_material: Handle<StandardMaterial>,
}

#[derive(Resource)]
struct GraphSceneState {
    scene: Option<Scene3d>,
    nodes: Vec<Entity>,
    edges: Vec<Entity>,
    camera: Entity,
}

/// Reuses graph entities and GPU assets until the scene itself changes.
/// Camera orbit and the render target are updated for every request.
#[allow(
    clippy::too_many_lines,
    reason = "one linear spawn-and-update pass; entity ordering matters and splitting obscures it"
)]
fn spawn_scene(
    world: &mut World,
    scene: &Scene3d,
    target: Handle<Image>,
    camera_state: CameraState,
) {
    if world.get_resource::<GraphSceneState>().is_none() {
        let (sphere_mesh, disc_mesh, edge_mesh) = {
            let mut meshes = world.resource_mut::<Assets<Mesh>>();
            (
                meshes.add(Sphere::new(1.0).mesh().uv(24, 16)),
                meshes.add(Cylinder::new(1.0, DISC_THICKNESS)),
                meshes.add(Cylinder::new(DEFAULT_EDGE_RADIUS, 1.0)),
            )
        };
        let default_style = NodeStyle::default();
        let (node_material, edge_material) = {
            let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
            let node_material = materials.add(StandardMaterial {
                base_color: Color::srgb_u8(
                    default_style.color[0],
                    default_style.color[1],
                    default_style.color[2],
                ),
                perceptual_roughness: 0.5,
                ..default()
            });
            let edge_material = materials.add(StandardMaterial {
                base_color: Color::srgb(0.42, 0.44, 0.53),
                perceptual_roughness: 0.8,
                ..default()
            });
            (node_material, edge_material)
        };
        world.insert_resource(GraphAssets {
            sphere_mesh,
            disc_mesh,
            edge_mesh,
            node_materials: HashMap::from([(default_style.color, node_material)]),
            edge_material,
        });
        world.insert_resource(ClearColor(Color::srgb(0.07, 0.07, 0.11)));
        world.insert_resource(GlobalAmbientLight {
            brightness: 300.0,
            ..default()
        });
        world.spawn((
            DirectionalLight {
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(3.0, 6.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        let camera = world
            .spawn((
                Camera3d::default(),
                RenderTarget::Image(target.clone().into()),
                Transform::IDENTITY,
            ))
            .id();
        world.insert_resource(GraphSceneState {
            scene: None,
            nodes: Vec::new(),
            edges: Vec::new(),
            camera,
        });
    }

    let scene_changed = world.resource::<GraphSceneState>().scene.as_ref() != Some(scene);
    if scene_changed {
        let (old_nodes, old_edges) = {
            let mut state = world.resource_mut::<GraphSceneState>();
            (
                std::mem::take(&mut state.nodes),
                std::mem::take(&mut state.edges),
            )
        };
        for entity in old_nodes.into_iter().chain(old_edges) {
            assert!(world.despawn(entity), "graph entity already despawned");
        }
        let (sphere_mesh, disc_mesh, edge_mesh, edge_material) = {
            let assets = world.resource::<GraphAssets>();
            (
                assets.sphere_mesh.clone(),
                assets.disc_mesh.clone(),
                assets.edge_mesh.clone(),
                assets.edge_material.clone(),
            )
        };
        let mut nodes = Vec::with_capacity(scene.positions.len());
        for (index, position) in scene.positions.iter().enumerate() {
            let style = scene.node_styles[index];
            let cached_material = world
                .resource::<GraphAssets>()
                .node_materials
                .get(&style.color)
                .cloned();
            let node_material = match cached_material {
                Some(material) => material,
                None => {
                    let material =
                        world
                            .resource_mut::<Assets<StandardMaterial>>()
                            .add(StandardMaterial {
                                base_color: Color::srgb_u8(
                                    style.color[0],
                                    style.color[1],
                                    style.color[2],
                                ),
                                perceptual_roughness: 0.5,
                                ..default()
                            });
                    world
                        .resource_mut::<GraphAssets>()
                        .node_materials
                        .insert(style.color, material.clone());
                    material
                }
            };
            let node_mesh = match style.shape {
                NodeShape::Sphere => sphere_mesh.clone(),
                NodeShape::Disc => disc_mesh.clone(),
            };
            nodes.push(
                world
                    .spawn((
                        Mesh3d(node_mesh),
                        MeshMaterial3d(node_material),
                        Transform::from_translation(Vec3::from(*position))
                            .with_scale(Vec3::splat(style.radius)),
                    ))
                    .id(),
            );
        }
        let mut edges = Vec::with_capacity(scene.edges.len());
        for (&(a, b), &radius) in scene.edges.iter().zip(&scene.edge_radii) {
            let (from, to) = (
                Vec3::from(scene.positions[a]),
                Vec3::from(scene.positions[b]),
            );
            let length = from.distance(to);
            if length <= f32::EPSILON {
                continue;
            }
            edges.push(
                world
                    .spawn((
                        Mesh3d(edge_mesh.clone()),
                        MeshMaterial3d(edge_material.clone()),
                        Transform::from_translation((from + to) / 2.0)
                            .with_rotation(Quat::from_rotation_arc(Vec3::Y, (to - from) / length))
                            .with_scale(Vec3::new(
                                radius / DEFAULT_EDGE_RADIUS,
                                length,
                                radius / DEFAULT_EDGE_RADIUS,
                            )),
                    ))
                    .id(),
            );
        }
        let mut state = world.resource_mut::<GraphSceneState>();
        state.scene = Some(scene.clone());
        state.nodes = nodes;
        state.edges = edges;
    }

    let camera = world.resource::<GraphSceneState>().camera;
    let eye = Vec3::from(camera_state.eye());
    world.entity_mut(camera).insert((
        RenderTarget::Image(target.into()),
        Transform::from_translation(eye).looking_at(Vec3::from(camera_state.target()), Vec3::Y),
    ));
}

/// A cheap handle to one 3D graph view: a [`Scene3d`] drawn by bevy behind a
/// [`ViewSurface`]. Clones share the view state and its one persistent app.
#[derive(Clone)]
pub(crate) struct GraphView3d {
    inner: Arc<Mutex<GraphView3dInner>>,
}

struct GraphView3dInner {
    app: Arc<PersistentApp>,
    surface: ViewSurface,
    content_hash: u64,
    node_count: usize,
    edge_count: usize,
    camera: CameraState,
    cameras: Arc<Mutex<HashMap<u64, CameraState>>>,
    budget_bytes: usize,
}

impl GraphView3dInner {
    fn new(
        scene: Scene3d,
        budget_bytes: usize,
        on_ready: Arc<dyn Fn() + Send + Sync>,
        app: Arc<PersistentApp>,
    ) -> Self {
        let content_hash = scene.content_hash();
        let node_count = scene.positions.len();
        let edge_count = scene.edges.len();
        let cameras = Arc::new(Mutex::new(HashMap::new()));
        let renderer = Arc::new(SceneRenderer {
            scene,
            cameras: cameras.clone(),
            app: app.clone(),
        });
        Self {
            app,
            surface: ViewSurface::new(renderer, budget_bytes, on_ready),
            content_hash,
            node_count,
            edge_count,
            camera: CameraState::default(),
            cameras,
            budget_bytes,
        }
    }
}

impl GraphView3d {
    /// `on_ready` runs on the worker thread when a render finishes.
    pub(crate) fn new(
        scene: Scene3d,
        budget_bytes: usize,
        on_ready: Arc<dyn Fn() + Send + Sync>,
        trace: Arc<LoadTrace>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(GraphView3dInner::new(
                scene,
                budget_bytes,
                on_ready,
                Arc::new(PersistentApp::new(trace)),
            ))),
        }
    }

    fn inner(&self) -> MutexGuard<'_, GraphView3dInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replace the scene through any clone; every clone keeps the same app and
    /// observes the new view state. Hosts supply their own redraw callback.
    pub(crate) fn retarget(&self, scene: Scene3d, on_ready: Arc<dyn Fn() + Send + Sync>) {
        let mut inner = self.inner();
        let app = inner.app.clone();
        let budget_bytes = inner.budget_bytes;
        *inner = GraphView3dInner::new(scene, budget_bytes, on_ready, app);
    }

    pub(crate) fn node_count(&self) -> usize {
        self.inner().node_count
    }

    pub(crate) fn edge_count(&self) -> usize {
        self.inner().edge_count
    }

    pub(crate) fn camera(&self) -> CameraState {
        self.inner().camera
    }

    pub(crate) fn yaw_step(&self) -> u32 {
        self.inner().camera.yaw_step()
    }

    pub(crate) fn step_yaw(&self) {
        self.inner().camera.step_yaw();
    }

    /// Drag input: orbits in orbit mode, turns the view in fly mode.
    pub(crate) fn orbit(&self, delta_x: f32, delta_y: f32) {
        let mut inner = self.inner();
        match inner.camera.mode {
            CameraMode::Orbit => inner.camera.orbit(delta_x, delta_y),
            CameraMode::Fly => inner.camera.look(delta_x, delta_y),
        }
    }

    /// Scroll input: zooms in orbit mode, ignored in fly mode.
    pub(crate) fn zoom(&self, delta_y: f32) {
        let mut inner = self.inner();
        if inner.camera.mode == CameraMode::Orbit {
            inner.camera.zoom(delta_y);
        }
    }

    pub(crate) fn toggle_camera_mode(&self) {
        self.inner().camera.toggle_mode();
    }

    /// Moves the fly camera; ignored in orbit mode.
    pub(crate) fn fly(&self, movement: FlyMove) {
        let mut inner = self.inner();
        if inner.camera.mode == CameraMode::Fly {
            inner.camera.fly(movement);
        }
    }

    /// Non-blocking. Starts a render only when this view key is not cached.
    pub(crate) fn slot(&self, width: u32, height: u32, dpi_milli: u32) -> Slot {
        let mut inner = self.inner();
        inner.app.trace.mark("first_slot_request");
        let camera = inner.camera;
        let content_hash = camera.content_hash(inner.content_hash);
        let Ok(mut cameras) = inner.cameras.lock() else {
            return Slot::Failed("camera table poisoned".to_string());
        };
        cameras.insert(content_hash, camera);
        drop(cameras);
        inner.surface.slot(ViewKey {
            content_hash,
            width,
            height,
            dpi_milli,
        })
    }

    /// True when a finished render needs one redraw.
    pub(crate) fn poll(&self) -> bool {
        self.inner().surface.poll()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph_3d::YAW_STEPS;
    use crate::spring_graph::{Edge, EdgeKind, Graph, GraphNode};
    use bevy::camera::ScalingMode;
    use std::time::{Duration, Instant};

    const SIZE: (u32, u32) = (640, 480);
    const CAMERA_Z: f32 = 4.0;
    const BACKDROP: [u8; 3] = [230, 230, 230];
    /// Pixels this close to a shape outline are anti-aliased: not sampled.
    const BAND_PX: f32 = 4.0;

    /// Bevy apps built concurrently in one process race on shader loading and
    /// render blank frames, so every rendering test holds this for its duration.
    fn serialize_gpu() -> MutexGuard<'static, ()> {
        static GPU: Mutex<()> = Mutex::new(());
        GPU.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ring_with_chords(n: usize) -> Graph {
        let edge = |from, to| Edge {
            from,
            to,
            kind: EdgeKind::Child,
        };
        Graph {
            nodes: (0..n)
                .map(|i| GraphNode {
                    label: format!("n{i}"),
                    id: None,
                })
                .collect(),
            edges: (0..n)
                .map(|i| edge(i, (i + 1) % n))
                .chain([edge(0, n / 2), edge(1, n - 2)])
                .collect(),
        }
    }

    fn camera_at_yaw_step(step: u32) -> CameraState {
        let mut camera = CameraState::default();
        for _ in 0..step {
            camera.step_yaw();
        }
        camera
    }

    fn save_png(bitmap: &Bitmap, name: &str) {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/bevy-3d");
        std::fs::create_dir_all(&dir).expect("create tmp/bevy-3d");
        image::save_buffer(
            dir.join(name),
            &bitmap.pixels,
            bitmap.width,
            bitmap.height,
            image::ColorType::Rgba8,
        )
        .expect("write png");
    }

    /// Bevy panics on the calling thread when wgpu finds no adapter. Only that
    /// panic skips the test (with a printed reason); any other failure fails it.
    fn or_skip(render: impl FnOnce() -> Result<Bitmap, String>) -> Option<Bitmap> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(render)) {
            Ok(Ok(bitmap)) => Some(bitmap),
            Ok(Err(message)) => {
                if message.contains("adapter") || message.contains("GPU") {
                    eprintln!("SKIPPED bevy 3D render: no GPU adapter ({message})");
                    None
                } else {
                    panic!("render failed: {message}");
                }
            }
            Err(panic) => {
                let message = panic_message(panic.as_ref());
                if message.contains("adapter") || message.contains("GPU") {
                    eprintln!("SKIPPED bevy 3D render: no GPU adapter ({message})");
                    None
                } else {
                    std::panic::resume_unwind(panic)
                }
            }
        }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped pixel coords index the bitmap
    fn pixel(bitmap: &Bitmap, x: f32, y: f32) -> [u8; 4] {
        let i = ((y as u32).min(bitmap.height - 1) * bitmap.width
            + (x as u32).min(bitmap.width - 1)) as usize
            * 4;
        [
            bitmap.pixels[i],
            bitmap.pixels[i + 1],
            bitmap.pixels[i + 2],
            bitmap.pixels[i + 3],
        ]
    }

    /// Alpha-over a solid backdrop, as the view surface does when painting.
    #[allow(clippy::cast_possible_truncation)] // alpha-blend result is a 0..=255 channel
    fn over_backdrop(bitmap: &Bitmap) -> Bitmap {
        let mut pixels = bitmap.pixels.to_vec();
        for px in pixels.as_chunks_mut::<4>().0 {
            let a = u32::from(px[3]);
            for c in 0..3 {
                px[c] = ((u32::from(px[c]) * a + u32::from(BACKDROP[c]) * (255 - a)) / 255) as u8;
            }
            px[3] = 255;
        }
        Bitmap {
            width: bitmap.width,
            height: bitmap.height,
            pixels: pixels.into(),
        }
    }

    /// Orthographic camera, 100 px per world unit, world origin at the image
    /// centre: a face-on shape's silhouette is exactly its 2D outline.
    #[allow(clippy::cast_precision_loss)] // pixel dims to floats for the ortho camera
    fn px(x: f32, y: f32) -> Vec2 {
        Vec2::new(
            SIZE.0 as f32 / 2.0 + x * 100.0,
            SIZE.1 as f32 / 2.0 - y * 100.0,
        )
    }

    /// Where to expect the shape colour and where the background.
    struct Probe {
        name: &'static str,
        color: [u8; 3],
        inside: Vec<Vec2>,
        outside: Vec<Vec2>,
    }

    /// Probe for a convex shape from its outline points (pixel space, with
    /// outward unit normals) and its interior: outline points just inside and
    /// just outside the band, the centre, and a diagonal through the interior.
    #[allow(clippy::cast_precision_loss)] // lerp factor 0..=10 is exactly representable
    fn probe(
        name: &'static str,
        color: [u8; 3],
        outline: &[(Vec2, Vec2)],
        center: Vec2,
        diagonal: (Vec2, Vec2),
    ) -> Probe {
        let mut inside = vec![center];
        inside.extend((0..=10).map(|i| diagonal.0.lerp(diagonal.1, i as f32 / 10.0)));
        inside.extend(outline.iter().map(|(p, n)| *p - *n * BAND_PX));
        let outside = outline
            .iter()
            .map(|(p, n)| *p + *n * (BAND_PX + 2.0))
            .collect();
        Probe {
            name,
            color,
            inside,
            outside,
        }
    }

    #[allow(clippy::cast_precision_loss)] // lerp factor 1..8 is exactly representable
    fn polygon_probe(name: &'static str, color: [u8; 3], corners: [Vec2; 4]) -> Probe {
        let center = corners.iter().sum::<Vec2>() / 4.0;
        let mut outline = Vec::new();
        for i in 0..4 {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            let edge = (b - a).normalize();
            let mut normal = Vec2::new(edge.y, -edge.x);
            if normal.dot((a + b) / 2.0 - center) < 0.0 {
                normal = -normal;
            }
            // Skip the corners: both shapes are anti-aliased most there.
            outline.extend((1..8).map(|k| (a.lerp(b, k as f32 / 8.0), normal)));
        }
        let diagonal = (center.lerp(corners[0], 0.7), center.lerp(corners[2], 0.7));
        probe(name, color, &outline, center, diagonal)
    }

    fn close(a: [u8; 4], b: [u8; 3]) -> bool {
        (0..3).all(|c| a[c].abs_diff(b[c]) <= 24)
    }

    /// Pixels within `NEAR_PX` of `p` (a square window), so a point on a
    /// projected path may be off by a few pixels.
    #[allow(clippy::cast_precision_loss)] // pixel offsets are exactly representable
    fn near(bitmap: &Bitmap, p: Vec2) -> Vec<[u8; 4]> {
        const NEAR_PX: i32 = 3;
        (-NEAR_PX..=NEAR_PX)
            .flat_map(|dy| (-NEAR_PX..=NEAR_PX).map(move |dx| (dx, dy)))
            .map(|(dx, dy)| {
                pixel(
                    bitmap,
                    (p.x + dx as f32).max(0.0),
                    (p.y + dy as f32).max(0.0),
                )
            })
            .collect()
    }

    /// Prints and returns (inside pass %, outside pass %) for one probe. An
    /// inside point passes when any near pixel has the shape colour; an
    /// outside point passes when a near pixel is background and none has the
    /// shape colour.
    #[allow(clippy::cast_precision_loss)] // hit count as a percentage
    fn score(
        label: &str,
        bitmap: &Bitmap,
        probe: &Probe,
        background: impl Fn([u8; 4]) -> bool,
    ) -> (f32, f32) {
        let pct = |points: &[Vec2], ok: &dyn Fn(&[[u8; 4]]) -> bool| {
            let hits = points.iter().filter(|p| ok(&near(bitmap, **p))).count();
            hits as f32 * 100.0 / points.len() as f32
        };
        let inside = pct(&probe.inside, &|w| {
            w.iter().any(|px| close(*px, probe.color))
        });
        let outside = pct(&probe.outside, &|w| {
            w.iter().any(|px| background(*px)) && !w.iter().any(|px| close(*px, probe.color))
        });
        eprintln!(
            "{label} {:>6}: inside {inside:5.1}% ({} pts), outside {outside:5.1}% ({} pts)",
            probe.name,
            probe.inside.len(),
            probe.outside.len()
        );
        (inside, outside)
    }

    const SQUARE: ([u8; 3], f32, f32, f32) = ([30, 190, 60], 0.0, 0.9, 1.4);
    #[allow(clippy::cast_precision_loss)] // pixel height to float for the ortho projection
    fn spawn_primitives(world: &mut World, target: Handle<Image>) {
        let mut spawn_flat = |mesh: Mesh, color: [u8; 3], at: Vec3| {
            let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
            let material = world
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial {
                    base_color: Color::srgb_u8(color[0], color[1], color[2]),
                    unlit: true,
                    ..default()
                });
            world.spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_translation(at),
            ));
        };
        let (color, x, y, side) = SQUARE;
        spawn_flat(
            Cuboid::new(side, side, 0.2).into(),
            color,
            Vec3::new(x, y, 0.0),
        );

        world.insert_resource(ClearColor(Color::NONE));
        world.spawn((
            Camera3d::default(),
            bevy::render::view::Tonemapping::None,
            Projection::from(OrthographicProjection {
                scaling_mode: ScalingMode::FixedVertical {
                    viewport_height: SIZE.1 as f32 / 100.0,
                },
                ..OrthographicProjection::default_3d()
            }),
            RenderTarget::Image(target.into()),
            Transform::from_xyz(0.0, 0.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
    }

    #[test]
    fn flat_square_is_cut_out_and_composite_over_backdrop() {
        let _gpu = serialize_gpu();
        let started = Instant::now();
        let Some(bitmap) = or_skip(|| {
            let app = PersistentApp::new(LoadTrace::new("test"));
            app.render_with(SIZE.0, SIZE.1, 1000, spawn_primitives)
        }) else {
            return;
        };
        eprintln!(
            "square render (cold, includes bevy startup): {:?}",
            started.elapsed()
        );
        assert_eq!((bitmap.width, bitmap.height), SIZE);
        assert_eq!(bitmap.pixels.len(), (SIZE.0 * SIZE.1 * 4) as usize);

        let (color, x, y, side) = SQUARE;
        let h = side / 2.0;
        let square = polygon_probe(
            "square",
            color,
            [
                px(x - h, y + h),
                px(x + h, y + h),
                px(x + h, y - h),
                px(x - h, y - h),
            ],
        );
        let probes = [square];

        let transparent = |px: [u8; 4]| px[3] <= 8;
        let backdrop = |px: [u8; 4]| close(px, BACKDROP);
        let composite = over_backdrop(&bitmap);
        save_png(&bitmap, "square.png");
        save_png(&composite, "square-over-backdrop.png");
        for probe in &probes {
            for (label, image, background) in [
                (
                    "cut-out  ",
                    &bitmap,
                    &transparent as &dyn Fn([u8; 4]) -> bool,
                ),
                (
                    "composite",
                    &composite,
                    &backdrop as &dyn Fn([u8; 4]) -> bool,
                ),
            ] {
                let (inside, outside) = score(label, image, probe, background);
                assert!(
                    inside >= 90.0,
                    "{label} {}: only {inside}% inside pass",
                    probe.name
                );
                assert!(
                    outside >= 90.0,
                    "{label} {}: only {outside}% outside pass",
                    probe.name
                );
            }
        }
    }

    #[derive(Resource)]
    struct PerspectiveSquareState {
        camera: Entity,
    }

    fn update_perspective_square(world: &mut World, target: Handle<Image>) {
        if world.get_resource::<PerspectiveSquareState>().is_some() {
            let camera = world.resource::<PerspectiveSquareState>().camera;
            world
                .entity_mut(camera)
                .insert(RenderTarget::Image(target.into()));
            return;
        }

        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(1.0, 1.0, 0.02));
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color: Color::srgb_u8(30, 190, 60),
                unlit: true,
                ..default()
            });
        world.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::IDENTITY));
        world.insert_resource(ClearColor(Color::NONE));
        let camera = world
            .spawn((
                Camera3d::default(),
                bevy::render::view::Tonemapping::None,
                RenderTarget::Image(target.into()),
                Transform::from_xyz(0.0, 0.0, CAMERA_Z).looking_at(Vec3::ZERO, Vec3::Y),
            ))
            .id();
        world.insert_resource(PerspectiveSquareState { camera });
    }

    struct SquareGeometry {
        width: u32,
        height: u32,
        left_drift: u32,
        right_drift: u32,
    }

    fn square_geometry(bitmap: &Bitmap) -> SquareGeometry {
        let mut rows = Vec::new();
        for y in 0..bitmap.height {
            #[allow(
                clippy::cast_precision_loss,
                reason = "pixel coordinates are small and exact in f32"
            )]
            let mut xs = (0..bitmap.width).filter(|&x| pixel(bitmap, x as f32, y as f32)[3] >= 128);
            if let Some(left) = xs.next() {
                let right = xs.next_back().unwrap_or(left);
                rows.push((y, left, right));
            }
        }
        assert!(rows.len() >= 5, "square silhouette is missing or too small");
        let top = rows.first().expect("rows checked above").0;
        let bottom = rows.last().expect("rows checked above").0;
        let left = rows
            .iter()
            .map(|row| row.1)
            .min()
            .expect("rows checked above");
        let right = rows
            .iter()
            .map(|row| row.2)
            .max()
            .expect("rows checked above");
        let core = &rows[rows.len() / 5..rows.len() * 4 / 5];
        let expected_left = core[0].1;
        let expected_right = core[0].2;
        SquareGeometry {
            width: right - left + 1,
            height: bottom - top + 1,
            left_drift: core
                .iter()
                .map(|row| row.1.abs_diff(expected_left))
                .max()
                .unwrap_or(0),
            right_drift: core
                .iter()
                .map(|row| row.2.abs_diff(expected_right))
                .max()
                .unwrap_or(0),
        }
    }

    #[test]
    fn perspective_square_stays_square_when_target_resizes() {
        let _gpu = serialize_gpu();
        let app = PersistentApp::new(LoadTrace::new("test"));
        for (index, (width, height)) in [(640, 480), (322, 482), (655, 320)].into_iter().enumerate()
        {
            let result = app.render_with(width, height, 1000, update_perspective_square);
            let bitmap = if index == 0 {
                let Some(bitmap) = or_skip(|| result) else {
                    return;
                };
                bitmap
            } else {
                result.expect("perspective square render after resize")
            };
            save_png(&bitmap, &format!("skew-{width}x{height}.png"));
            let geometry = square_geometry(&bitmap);
            eprintln!(
                "perspective square {width}x{height}: {}x{} px, left drift {}, right drift {}",
                geometry.width, geometry.height, geometry.left_drift, geometry.right_drift
            );
            assert!(
                geometry.width.abs_diff(geometry.height) <= 2,
                "perspective square skewed at {width}x{height}: {}x{} px",
                geometry.width,
                geometry.height
            );
            assert!(
                geometry.left_drift <= 2 && geometry.right_drift <= 2,
                "perspective square edges shear at {width}x{height}: left drift {}, right drift {}",
                geometry.left_drift,
                geometry.right_drift
            );
        }
    }

    #[test]
    fn perspective_square_stays_square_at_scale_factor() {
        let _gpu = serialize_gpu();
        let app = PersistentApp::new(LoadTrace::new("test"));
        for (index, dpi_milli) in [1000, 2000].into_iter().enumerate() {
            let result = app.render_with(320, 240, dpi_milli, update_perspective_square);
            let bitmap = if index == 0 {
                let Some(bitmap) = or_skip(|| result) else {
                    return;
                };
                bitmap
            } else {
                result.expect("perspective square render at scale 2")
            };
            let expected_size = (320 * dpi_milli / 1000, 240 * dpi_milli / 1000);
            assert_eq!(
                (bitmap.width, bitmap.height),
                expected_size,
                "wrong physical target size at dpi_milli {dpi_milli}"
            );
            save_png(&bitmap, &format!("dpi-{dpi_milli}.png"));
            let geometry = square_geometry(&bitmap);
            eprintln!(
                "perspective square dpi {dpi_milli}: {}x{} px in {:?}",
                geometry.width, geometry.height, expected_size,
            );
            assert!(
                geometry.width.abs_diff(geometry.height) <= 2,
                "perspective square skewed at dpi_milli {dpi_milli}: {}x{} px",
                geometry.width,
                geometry.height
            );
        }
    }

    #[test]
    fn yaw_step_keeps_the_last_frame_while_the_next_render_is_pending() {
        let _gpu = serialize_gpu();
        let scene = Scene3d::from_graph(&ring_with_chords(8));
        let (tx, rx) = mpsc::channel();
        let view = GraphView3d::new(
            scene,
            64 << 20,
            Arc::new(move || {
                let _ = tx.send(());
            }),
            LoadTrace::new("test"),
        );
        assert_eq!(view.slot(SIZE.0, SIZE.1, 1000), Slot::Loading);
        rx.recv_timeout(Duration::from_secs(60))
            .expect("initial render ready");
        assert!(view.poll());
        let Slot::Ready(initial) = view.slot(SIZE.0, SIZE.1, 1000) else {
            panic!("initial slot not ready after poll");
        };
        let clear_pixel = [18, 18, 28, 255];
        assert!(
            initial
                .pixels
                .chunks_exact(4)
                .any(|pixel| pixel != clear_pixel),
            "initial render was blank"
        );

        view.step_yaw();
        let Slot::Stale(stale) = view.slot(SIZE.0, SIZE.1, 1000) else {
            panic!("yaw step did not present the last good frame");
        };
        assert!(Arc::ptr_eq(&stale, &initial));

        rx.recv_timeout(Duration::from_secs(60))
            .expect("yaw render ready");
        assert!(view.poll());
        let Slot::Ready(turned) = view.slot(SIZE.0, SIZE.1, 1000) else {
            panic!("yaw slot not ready after poll");
        };
        assert_ne!(initial.pixels, turned.pixels, "yaw step did not render");
    }

    #[test]
    fn graph_view_renders_orbits_and_caches() {
        let _gpu = serialize_gpu();
        let scene = Scene3d::from_graph(&ring_with_chords(8));
        let started = Instant::now();
        let app = PersistentApp::new(LoadTrace::new("test"));
        let Some(first) =
            or_skip(|| render_scene(&app, &scene, CameraState::default(), SIZE.0, SIZE.1, 1000))
        else {
            return;
        };
        eprintln!("graph render (cold): {:?}", started.elapsed());
        assert_eq!((first.width, first.height), SIZE);
        save_png(&first, "render-0.png");
        save_png(&first, "render.png");

        let started = Instant::now();
        let turned = render_scene(
            &app,
            &scene,
            camera_at_yaw_step(YAW_STEPS / 8),
            SIZE.0,
            SIZE.1,
            1000,
        )
        .expect("second render");
        eprintln!(
            "graph render (persistent app, yaw step): {:?}",
            started.elapsed()
        );
        assert_ne!(
            first.pixels, turned.pixels,
            "yaw step did not change the image"
        );
        save_png(&turned, "render-1.png");
        drop(app);

        let (tx, rx) = mpsc::channel();
        let view = GraphView3d::new(
            scene,
            64 << 20,
            Arc::new(move || {
                let _ = tx.send(());
            }),
            LoadTrace::new("test"),
        );
        for _ in 0..3 {
            view.step_yaw();
        }
        assert_eq!(view.slot(SIZE.0, SIZE.1, 1000), Slot::Loading);
        rx.recv_timeout(Duration::from_secs(60))
            .expect("render ready");
        assert!(view.poll());
        let started = Instant::now();
        let Slot::Ready(bitmap) = view.slot(SIZE.0, SIZE.1, 1000) else {
            panic!("slot not ready after poll");
        };
        eprintln!("cached slot: {:?}", started.elapsed());
        assert_eq!((bitmap.width, bitmap.height), SIZE);
    }

    #[test]
    fn clones_share_one_view_and_retarget_it_together() {
        let _gpu = serialize_gpu();
        let scene = |node_count| Scene3d {
            positions: vec![[0.0; 3]; node_count],
            edges: (1..node_count).map(|index| (index - 1, index)).collect(),
            edge_radii: vec![DEFAULT_EDGE_RADIUS; node_count.saturating_sub(1)],
            node_styles: vec![NodeStyle::default(); node_count],
        };
        let view = GraphView3d::new(scene(2), 64 << 20, Arc::new(|| {}), LoadTrace::new("test"));
        let clone = view.clone();
        assert!(Arc::ptr_eq(&view.inner, &clone.inner));
        assert_eq!(
            (view.node_count(), view.edge_count(), view.yaw_step()),
            (2, 1, 0)
        );
        clone.step_yaw();
        assert_eq!((view.yaw_step(), clone.yaw_step()), (1, 1));
        clone.orbit(30.0, 40.0);
        clone.zoom(100.0);
        assert_eq!(view.camera(), clone.camera());

        let app = view.inner().app.clone();
        clone.retarget(scene(3), Arc::new(|| {}));

        assert!(Arc::ptr_eq(&app, &view.inner().app));
        assert_eq!(
            (view.node_count(), view.edge_count(), view.yaw_step()),
            (3, 2, 0)
        );
        assert_eq!(
            (clone.node_count(), clone.edge_count(), clone.yaw_step()),
            (3, 2, 0)
        );
        assert_eq!(view.camera(), CameraState::default());
    }

    #[test]
    fn persistent_app_makes_successive_orbit_renders_fast() {
        let _gpu = serialize_gpu();
        let scene = Scene3d::from_graph(&ring_with_chords(8));
        let started = Instant::now();
        let app = PersistentApp::new(LoadTrace::new("test"));
        let Some(first) =
            or_skip(|| render_scene(&app, &scene, CameraState::default(), SIZE.0, SIZE.1, 1000))
        else {
            return;
        };
        let first_elapsed = started.elapsed();

        let started = Instant::now();
        let second = render_scene(
            &app,
            &scene,
            camera_at_yaw_step(YAW_STEPS / 8),
            SIZE.0,
            SIZE.1,
            1000,
        )
        .expect("second persistent render");
        let second_elapsed = started.elapsed();
        let speedup = first_elapsed.as_secs_f64() / second_elapsed.as_secs_f64().max(f64::EPSILON);
        eprintln!(
            "persistent app renders: first {first_elapsed:?}, second {second_elapsed:?}, speedup {speedup:.1}x"
        );
        assert_ne!(
            first.pixels, second.pixels,
            "yaw step did not change the image on the persistent app"
        );
        assert!(
            speedup >= 5.0,
            "second render was only {speedup:.1}x faster; first {first_elapsed:?}, second {second_elapsed:?}"
        );
    }
}
