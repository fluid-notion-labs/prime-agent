//! Renderer-neutral 3D scene and orbit camera data for the graph view.
//! Node positions and edges are scaled into the unit ball. No gpui, bevy or GPU.

use std::collections::hash_map::DefaultHasher;
#[cfg(feature = "bevy-3d")]
use std::f32::consts::{FRAC_PI_2, TAU};
use std::hash::{Hash, Hasher};

use crate::spring_graph::Graph;
use crate::spring_layout_3d::spring_layout_3d;

/// Radius of a scene edge drawn without a per-edge override, in scene units.
pub(crate) const DEFAULT_EDGE_RADIUS: f32 = 0.008;

/// Mesh kind for one scene node.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum NodeShape {
    Sphere,
    /// A flat horizontal disc whose face looks up: a leaf surface.
    Disc,
}

/// Visual style for one scene node. Colours are sRGB bytes; radii use scene units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NodeStyle {
    pub(crate) radius: f32,
    pub(crate) color: [u8; 3],
    pub(crate) shape: NodeShape,
}

impl Default for NodeStyle {
    fn default() -> Self {
        Self {
            radius: 0.04,
            color: [138, 181, 250],
            shape: NodeShape::Sphere,
        }
    }
}

#[cfg(feature = "bevy-3d")]
pub(crate) const YAW_STEPS: u32 = 72;
#[cfg(feature = "bevy-3d")]
const PITCH_LIMIT: f32 = FRAC_PI_2 - 0.01;
#[cfg(feature = "bevy-3d")]
const MIN_CAMERA_DISTANCE: f32 = 1.2;
#[cfg(feature = "bevy-3d")]
const MAX_CAMERA_DISTANCE: f32 = 12.0;

/// Orbit camera state shared by every clone of one 3D view.
#[cfg(feature = "bevy-3d")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CameraState {
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) distance: f32,
}

#[cfg(feature = "bevy-3d")]
impl Default for CameraState {
    fn default() -> Self {
        let height: f32 = 0.8;
        let z: f32 = 3.2;
        Self {
            yaw: 0.0,
            pitch: height.atan2(z),
            distance: height.hypot(z),
        }
    }
}

#[cfg(feature = "bevy-3d")]
impl CameraState {
    pub(crate) fn orbit(&mut self, delta_x: f32, delta_y: f32) {
        self.yaw = (self.yaw - delta_x * 0.004).rem_euclid(TAU);
        self.pitch = (self.pitch + delta_y * 0.003).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    }

    pub(crate) fn zoom(&mut self, delta_y: f32) {
        let factor = (-delta_y * 0.01).exp();
        self.distance = (self.distance * factor).clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE);
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "YAW_STEPS is a small constant, exact in f32"
    )]
    pub(crate) fn step_yaw(&mut self) {
        self.yaw = (self.yaw + TAU / YAW_STEPS as f32).rem_euclid(TAU);
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "yaw is finite and wrapped to one positive turn; YAW_STEPS is small and exact in f32"
    )]
    pub(crate) fn yaw_step(&self) -> u32 {
        (self.yaw / TAU * YAW_STEPS as f32).round() as u32 % YAW_STEPS
    }

    pub(crate) fn eye(&self) -> [f32; 3] {
        let horizontal = self.distance * self.pitch.cos();
        [
            horizontal * self.yaw.sin(),
            self.distance * self.pitch.sin(),
            horizontal * self.yaw.cos(),
        ]
    }

    pub(crate) fn content_hash(&self, scene_hash: u64) -> u64 {
        let mut hasher = DefaultHasher::new();
        scene_hash.hash(&mut hasher);
        self.yaw.to_bits().hash(&mut hasher);
        self.pitch.to_bits().hash(&mut hasher);
        self.distance.to_bits().hash(&mut hasher);
        hasher.finish()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scene3d {
    /// One position per graph node, all within distance 1 of the origin.
    pub positions: Vec<[f32; 3]>,
    pub edges: Vec<(usize, usize)>,
    /// One radius per edge, in the same order as `edges`.
    pub(crate) edge_radii: Vec<f32>,
    /// One style per position, in the same order.
    pub(crate) node_styles: Vec<NodeStyle>,
}

/// Centres positions on the origin and scales the farthest to distance 1.
/// Returns the multiplier applied to input distances.
pub(crate) fn normalize_positions(positions: &mut [[f32; 3]]) -> f32 {
    let count = positions.len().max(1) as f32;
    let centre = positions
        .iter()
        .fold([0.0f32; 3], |sum, p| {
            [sum[0] + p[0], sum[1] + p[1], sum[2] + p[2]]
        })
        .map(|sum| sum / count);
    for p in positions.iter_mut() {
        for k in 0..3 {
            p[k] -= centre[k];
        }
    }
    let radius = positions
        .iter()
        .map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt())
        .fold(0.0f32, f32::max);
    if radius > 0.0 {
        for p in positions {
            for k in 0..3 {
                p[k] /= radius;
            }
        }
        1.0 / radius
    } else {
        1.0
    }
}

impl Scene3d {
    /// Lays the graph out with the 3D spring layout, centres it on the
    /// origin and scales the farthest node to distance 1.
    #[must_use]
    pub fn from_graph(graph: &Graph) -> Self {
        let edges: Vec<(usize, usize)> = graph.edges.iter().map(|e| (e.from, e.to)).collect();
        let mut positions = spring_layout_3d(graph.nodes.len(), &edges);
        normalize_positions(&mut positions);
        let node_styles = vec![NodeStyle::default(); graph.nodes.len()];
        Self {
            positions,
            edge_radii: vec![DEFAULT_EDGE_RADIUS; edges.len()],
            edges,
            node_styles,
        }
    }

    /// Stable hash of the scene content, used as the view cache key.
    #[must_use]
    pub fn content_hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for p in &self.positions {
            for v in p {
                v.to_bits().hash(&mut hasher);
            }
        }
        for style in &self.node_styles {
            style.radius.to_bits().hash(&mut hasher);
            style.color.hash(&mut hasher);
            style.shape.hash(&mut hasher);
        }
        for radius in &self.edge_radii {
            radius.to_bits().hash(&mut hasher);
        }
        self.edges.hash(&mut hasher);
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spring_graph::{Edge, EdgeKind, GraphNode};

    fn ring(n: usize) -> Graph {
        Graph {
            nodes: (0..n)
                .map(|i| GraphNode {
                    label: format!("n{i}"),
                    id: None,
                })
                .collect(),
            edges: (0..n)
                .map(|i| Edge {
                    from: i,
                    to: (i + 1) % n,
                    kind: EdgeKind::Child,
                })
                .collect(),
        }
    }

    #[cfg(feature = "bevy-3d")]
    #[test]
    fn camera_orbit_updates_yaw_and_clamps_pitch() {
        let mut camera = CameraState::default();
        let initial = camera;
        camera.orbit(30.0, 40.0);
        assert!((camera.yaw - (TAU - 0.12)).abs() < 1e-5);
        assert!(
            camera.eye()[0] < 0.0,
            "dragging right moves the camera left"
        );
        assert!((camera.pitch - (initial.pitch + 0.12)).abs() < 1e-5);
        assert_eq!(camera.distance, initial.distance);

        camera.orbit(0.0, 10_000.0);
        assert_eq!(camera.pitch, PITCH_LIMIT);
        camera.orbit(0.0, -20_000.0);
        assert_eq!(camera.pitch, -PITCH_LIMIT);
    }

    #[cfg(feature = "bevy-3d")]
    #[test]
    fn camera_zoom_direction_and_distance_clamps() {
        let mut camera = CameraState::default();
        let initial_distance = camera.distance;
        camera.zoom(100.0);
        assert!(camera.distance < initial_distance);
        camera.zoom(-100.0);
        assert!((camera.distance - initial_distance).abs() < 1e-5);

        camera.zoom(100_000.0);
        assert_eq!(camera.distance, MIN_CAMERA_DISTANCE);
        camera.zoom(-100_000.0);
        assert_eq!(camera.distance, MAX_CAMERA_DISTANCE);
    }

    #[cfg(feature = "bevy-3d")]
    #[test]
    fn camera_eye_preserves_the_initial_view_and_keyboard_yaw() {
        let mut camera = CameraState::default();
        let eye = camera.eye();
        assert!(eye[0].abs() < 1e-5);
        assert!((eye[1] - 0.8).abs() < 1e-5);
        assert!((eye[2] - 3.2).abs() < 1e-5);

        camera.step_yaw();
        assert_eq!(camera.yaw_step(), 1);
        #[allow(
            clippy::cast_precision_loss,
            reason = "YAW_STEPS is a small constant, exact in f32"
        )]
        assert!((camera.yaw - TAU / YAW_STEPS as f32).abs() < 1e-5);
    }

    #[test]
    fn scene_is_centred_unit_scaled_and_deterministic() {
        let scene = Scene3d::from_graph(&ring(8));
        assert_eq!(scene, Scene3d::from_graph(&ring(8)));
        assert_eq!(scene.positions.len(), 8);
        assert_eq!(
            scene.edges,
            (0..8).map(|i| (i, (i + 1) % 8)).collect::<Vec<_>>()
        );
        let farthest = scene
            .positions
            .iter()
            .map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt())
            .fold(0.0f32, f32::max);
        assert!((farthest - 1.0).abs() < 1e-5, "farthest = {farthest}");
        assert_ne!(
            scene.content_hash(),
            Scene3d::from_graph(&ring(9)).content_hash()
        );
    }
}
