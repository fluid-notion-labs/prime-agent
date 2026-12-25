//! Bevy renderer for the 3D graph view (cargo feature `bevy-3d`).
//!
//! Bevy is used for 3D only: it draws the scene offscreen on its own wgpu
//! device and the pixels come back as a [`Bitmap`] through the shared
//! [`ViewSurface`] seam. Layout, labels and everything 2D stay in gpui.
//! Each render builds a short-lived headless bevy app on the worker thread,
//! so paint never waits on it and a cached bitmap is reused until the view
//! key changes.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use bevy::{
    app::{App, PluginsState},
    asset::RenderAssetUsages,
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

use crate::graph_3d::Scene3d;
use crate::view_surface::{Bitmap, Renderer, Slot, ViewKey, ViewSurface};

const NODE_RADIUS: f32 = 0.04;
const EDGE_THICKNESS: f32 = 0.008;
const CAMERA_DISTANCE: f32 = 3.2;
/// Frames pumped before giving up on the screenshot readback.
const MAX_FRAMES: usize = 120;
/// Orbit steps per full turn: yaw is a whole number of steps so the cache
/// key stays discrete.
pub(crate) const YAW_STEPS: u32 = 72;

struct SceneRenderer {
    scene: Scene3d,
    /// Yaw step per content hash, filled by the view before it asks for a slot.
    yaw_steps: Arc<Mutex<HashMap<u64, u32>>>,
}

impl Renderer for SceneRenderer {
    fn render(&self, key: ViewKey) -> Result<Bitmap, String> {
        let yaw_step = self
            .yaw_steps
            .lock()
            .map_err(|_| "orbit table poisoned".to_string())?
            .get(&key.content_hash)
            .copied()
            .ok_or_else(|| "no orbit registered for view".to_string())?;
        render_scene(&self.scene, yaw_step, key.width, key.height)
    }
}

fn render_scene(scene: &Scene3d, yaw_step: u32, width: u32, height: u32) -> Result<Bitmap, String> {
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
            .disable::<PipelinedRenderingPlugin>(),
    );
    while app.plugins_state() == PluginsState::Adding {
        std::thread::yield_now();
    }
    app.finish();
    app.cleanup();
    let mut sub_apps = std::mem::take(app.sub_apps_mut());

    let mut target = Image::new_target_texture(width, height, TextureFormat::Rgba8UnormSrgb, None);
    target.asset_usage = RenderAssetUsages::RENDER_WORLD;
    let target = sub_apps
        .main
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(target);

    let yaw = yaw_step as f32 / YAW_STEPS as f32 * std::f32::consts::TAU;
    spawn_scene(sub_apps.main.world_mut(), scene, target.clone(), yaw);

    let (tx, rx) = mpsc::channel();
    let mut requested = false;
    for _ in 0..MAX_FRAMES {
        if !requested {
            let tx = tx.clone();
            sub_apps
                .main
                .world_mut()
                .spawn(Screenshot::image(target.clone()))
                .observe(move |captured: On<ScreenshotCaptured>| {
                    let _ = tx.send(captured.image.clone());
                });
            requested = true;
        }
        sub_apps.update();
        sub_apps
            .main
            .world()
            .resource::<RenderDevice>()
            .wgpu_device()
            .poll(PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(|e| format!("gpu poll failed: {e}"))?;
        if let Ok(image) = rx.try_recv() {
            let pixels = image.data.ok_or("screenshot has no pixel data")?;
            if pixels.len() != (width * height * 4) as usize {
                return Err(format!(
                    "screenshot has {} bytes, want {}x{}x4",
                    pixels.len(),
                    width,
                    height
                ));
            }
            return Ok(Bitmap {
                width,
                height,
                pixels: pixels.into(),
            });
        }
    }
    Err("3D render produced no frame".to_string())
}

fn spawn_scene(world: &mut World, scene: &Scene3d, target: Handle<Image>, yaw: f32) {
    let node_mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Sphere::new(NODE_RADIUS).mesh().uv(24, 16));
    let edge_mesh =
        world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(EDGE_THICKNESS, EDGE_THICKNESS, 1.0));
    let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
    let node_material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.54, 0.71, 0.98),
        perceptual_roughness: 0.5,
        ..default()
    });
    let edge_material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.42, 0.44, 0.53),
        perceptual_roughness: 0.8,
        ..default()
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
    let eye = Quat::from_rotation_y(yaw) * Vec3::new(0.0, 0.8, CAMERA_DISTANCE);
    world.spawn((
        Camera3d::default(),
        RenderTarget::Image(target.into()),
        Transform::from_translation(eye).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    for p in &scene.positions {
        world.spawn((
            Mesh3d(node_mesh.clone()),
            MeshMaterial3d(node_material.clone()),
            Transform::from_translation(Vec3::from(*p)),
        ));
    }
    for &(a, b) in &scene.edges {
        let (from, to) = (
            Vec3::from(scene.positions[a]),
            Vec3::from(scene.positions[b]),
        );
        let length = from.distance(to);
        if length <= f32::EPSILON {
            continue;
        }
        world.spawn((
            Mesh3d(edge_mesh.clone()),
            MeshMaterial3d(edge_material.clone()),
            Transform::from_translation((from + to) / 2.0)
                .looking_at(to, Vec3::Y)
                .with_scale(Vec3::new(1.0, 1.0, length)),
        ));
    }
}

/// The 3D graph view: a [`Scene3d`] drawn by bevy behind a [`ViewSurface`].
pub(crate) struct GraphView3d {
    surface: ViewSurface,
    content_hash: u64,
    yaw_steps: Arc<Mutex<HashMap<u64, u32>>>,
}

impl GraphView3d {
    /// `on_ready` runs on the worker thread when a render finishes.
    pub(crate) fn new(
        scene: Scene3d,
        budget_bytes: usize,
        on_ready: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let content_hash = scene.content_hash();
        let yaw_steps = Arc::new(Mutex::new(HashMap::new()));
        let renderer = Arc::new(SceneRenderer {
            scene,
            yaw_steps: yaw_steps.clone(),
        });
        Self {
            surface: ViewSurface::new(renderer, budget_bytes, on_ready),
            content_hash,
            yaw_steps,
        }
    }

    /// Non-blocking. `yaw_step` is taken modulo [`YAW_STEPS`].
    pub(crate) fn slot(&mut self, width: u32, height: u32, dpi_milli: u32, yaw_step: u32) -> Slot {
        let yaw_step = yaw_step % YAW_STEPS;
        let content_hash =
            self.content_hash ^ (u64::from(yaw_step) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        if let Ok(mut steps) = self.yaw_steps.lock() {
            steps.insert(content_hash, yaw_step);
        }
        self.surface.slot(ViewKey {
            content_hash,
            width,
            height,
            dpi_milli,
        })
    }

    /// True when a finished render needs one redraw.
    pub(crate) fn poll(&mut self) -> bool {
        self.surface.poll()
    }
}
