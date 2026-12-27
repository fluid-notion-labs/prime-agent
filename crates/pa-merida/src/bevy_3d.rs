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
/// Frames drawn before the screenshot is requested: a capture on the first
/// frame reads back the still-empty target.
const WARMUP_FRAMES: usize = 3;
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
    let yaw = yaw_step as f32 / YAW_STEPS as f32 * std::f32::consts::TAU;
    render_with(width, height, |world, target| {
        spawn_scene(world, scene, target, yaw);
    })
}

/// Builds a headless bevy app, lets `spawn` fill the world (one camera
/// drawing into the given target) and reads the frame back.
fn render_with(
    width: u32,
    height: u32,
    spawn: impl FnOnce(&mut World, Handle<Image>),
) -> Result<Bitmap, String> {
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

    let target = Image::new_target_texture(width, height, TextureFormat::Rgba8UnormSrgb, None);
    let target = sub_apps
        .main
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(target);

    spawn(sub_apps.main.world_mut(), target.clone());

    let (tx, rx) = mpsc::channel();
    for frame in 0..MAX_FRAMES {
        if frame == WARMUP_FRAMES {
            let tx = tx.clone();
            sub_apps
                .main
                .world_mut()
                .spawn(Screenshot::image(target.clone()))
                .observe(move |captured: On<ScreenshotCaptured>| {
                    let _ = tx.send(captured.image.clone());
                });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spring_graph::{Edge, EdgeKind, Graph, GraphNode};
    use bevy::camera::ScalingMode;
    use std::time::{Duration, Instant};

    const SIZE: (u32, u32) = (640, 480);
    const CAMERA_Z: f32 = 4.0;
    const BACKDROP: [u8; 3] = [230, 230, 230];
    /// Pixels this close to a shape outline are anti-aliased: not sampled.
    const BAND_PX: f32 = 4.0;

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
    fn or_skip(
        render: impl FnOnce() -> Result<Bitmap, String> + std::panic::UnwindSafe,
    ) -> Option<Bitmap> {
        match std::panic::catch_unwind(render) {
            Ok(result) => Some(result.expect("render")),
            Err(panic) => {
                let message = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string))
                    .unwrap_or_default();
                if message.contains("adapter") || message.contains("GPU") {
                    eprintln!("SKIPPED bevy 3D render: no GPU adapter ({message})");
                    None
                } else {
                    std::panic::resume_unwind(panic)
                }
            }
        }
    }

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
    fn over_backdrop(bitmap: &Bitmap) -> Bitmap {
        let mut pixels = bitmap.pixels.to_vec();
        for px in pixels.chunks_exact_mut(4) {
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
        let started = Instant::now();
        let Some(bitmap) = or_skip(|| render_with(SIZE.0, SIZE.1, spawn_primitives)) else {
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

    #[test]
    fn yaw_step_keeps_the_last_frame_while_the_next_render_is_pending() {
        let scene = Scene3d::from_graph(&ring_with_chords(8));
        let (tx, rx) = mpsc::channel();
        let mut view = GraphView3d::new(
            scene,
            64 << 20,
            Arc::new(move || {
                let _ = tx.send(());
            }),
        );
        assert_eq!(view.slot(SIZE.0, SIZE.1, 1000, 0), Slot::Loading);
        rx.recv_timeout(Duration::from_secs(60))
            .expect("initial render ready");
        assert!(view.poll());
        let Slot::Ready(initial) = view.slot(SIZE.0, SIZE.1, 1000, 0) else {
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

        let Slot::Stale(stale) = view.slot(SIZE.0, SIZE.1, 1000, 1) else {
            panic!("yaw step did not present the last good frame");
        };
        assert!(Arc::ptr_eq(&stale, &initial));

        rx.recv_timeout(Duration::from_secs(60))
            .expect("yaw render ready");
        assert!(view.poll());
        let Slot::Ready(turned) = view.slot(SIZE.0, SIZE.1, 1000, 1) else {
            panic!("yaw slot not ready after poll");
        };
        assert_ne!(initial.pixels, turned.pixels, "yaw step did not render");
    }

    #[test]
    fn graph_view_renders_orbits_and_caches() {
        let scene = Scene3d::from_graph(&ring_with_chords(8));
        let started = Instant::now();
        let Some(first) = or_skip(|| render_scene(&scene, 0, SIZE.0, SIZE.1)) else {
            return;
        };
        eprintln!("graph render (cold): {:?}", started.elapsed());
        assert_eq!((first.width, first.height), SIZE);
        save_png(&first, "render-0.png");
        save_png(&first, "render.png");

        let started = Instant::now();
        let turned = render_scene(&scene, YAW_STEPS / 8, SIZE.0, SIZE.1).expect("second render");
        eprintln!(
            "graph render (second app, yaw step): {:?}",
            started.elapsed()
        );
        assert_ne!(
            first.pixels, turned.pixels,
            "yaw step did not change the image"
        );
        save_png(&turned, "render-1.png");

        let (tx, rx) = mpsc::channel();
        let mut view = GraphView3d::new(
            scene,
            64 << 20,
            Arc::new(move || {
                let _ = tx.send(());
            }),
        );
        assert_eq!(view.slot(SIZE.0, SIZE.1, 1000, 3), Slot::Loading);
        rx.recv_timeout(Duration::from_secs(60))
            .expect("render ready");
        assert!(view.poll());
        let started = Instant::now();
        let Slot::Ready(bitmap) = view.slot(SIZE.0, SIZE.1, 1000, 3) else {
            panic!("slot not ready after poll");
        };
        eprintln!("cached slot: {:?}", started.elapsed());
        assert_eq!((bitmap.width, bitmap.height), SIZE);
    }
}
