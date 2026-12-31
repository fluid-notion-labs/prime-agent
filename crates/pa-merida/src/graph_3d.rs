//! Renderer-neutral 3D scene data for the graph view: settled node positions
//! and edges, scaled into the unit ball. No gpui, no bevy, no GPU.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::spring_graph::Graph;
use crate::spring_layout_3d::spring_layout_3d;

#[derive(Clone, Debug, PartialEq)]
pub struct Scene3d {
    /// One position per graph node, all within distance 1 of the origin.
    pub positions: Vec<[f32; 3]>,
    pub edges: Vec<(usize, usize)>,
}

impl Scene3d {
    /// Lays the graph out with the 3D spring layout, centres it on the
    /// origin and scales the farthest node to distance 1.
    #[must_use]
    pub fn from_graph(graph: &Graph) -> Self {
        let edges: Vec<(usize, usize)> = graph.edges.iter().map(|e| (e.from, e.to)).collect();
        let mut positions = spring_layout_3d(graph.nodes.len(), &edges);
        let count = positions.len().max(1) as f32;
        let centre = positions
            .iter()
            .fold([0.0f32; 3], |sum, p| {
                [sum[0] + p[0], sum[1] + p[1], sum[2] + p[2]]
            })
            .map(|sum| sum / count);
        for p in &mut positions {
            for k in 0..3 {
                p[k] -= centre[k];
            }
        }
        let radius = positions
            .iter()
            .map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt())
            .fold(0.0f32, f32::max);
        if radius > 0.0 {
            for p in &mut positions {
                for k in 0..3 {
                    p[k] /= radius;
                }
            }
        }
        Self { positions, edges }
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
