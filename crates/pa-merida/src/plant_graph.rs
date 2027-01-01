//! The plant graph demo scene: a fixed small plant whose layout is the plant
//! force model. Leaves are discs hanging in 3D on branch tips; edges get a
//! radius by depth. Positions come from `plant_forces`; the symbios skeleton
//! is not used because it yields one constant radius and no per-node roles.

use crate::graph_3d::{normalize_positions, NodeShape, NodeStyle, Scene3d};
use crate::plant_forces::{spring_layout_3d_planted, PlantForces};

const TRUNK_RADIUS: f32 = 0.03;
const BRANCH_RADIUS: f32 = 0.018;
const TWIG_RADIUS: f32 = 0.011;
const STEM_RADIUS: f32 = 0.006;
const WOOD: [u8; 3] = [140, 98, 57];
const LEAF: [u8; 3] = [92, 184, 92];
/// Growth axis: +Y is sunlight, -Y is gravity.
const GROWTH_AXIS: [f32; 3] = [0.0, 1.0, 0.0];

/// Edges as `(parent, child, radius)`. Node 0 is the trunk base, nodes 8 to 11 are leaves.
const PLANT_EDGES: [(usize, usize, f32); 11] = [
    (0, 1, TRUNK_RADIUS),
    (1, 2, BRANCH_RADIUS),
    (1, 3, BRANCH_RADIUS),
    (1, 4, BRANCH_RADIUS),
    (2, 5, TWIG_RADIUS),
    (2, 6, TWIG_RADIUS),
    (3, 7, TWIG_RADIUS),
    (4, 8, STEM_RADIUS),
    (5, 9, STEM_RADIUS),
    (6, 10, STEM_RADIUS),
    (7, 11, STEM_RADIUS),
];
const NODE_COUNT: usize = 12;
const FIRST_LEAF: usize = 8;

/// The fixed plant: wood spheres for trunk and branches, green discs for leaves.
#[must_use]
pub(crate) fn plant_scene() -> Scene3d {
    let edges: Vec<(usize, usize)> = PLANT_EDGES.iter().map(|&(a, b, _)| (a, b)).collect();
    let forces = PlantForces {
        growth_strength: 0.3,
        gravity_strength: 0.15,
        growth_axis: GROWTH_AXIS,
    };
    let mut positions =
        spring_layout_3d_planted(NODE_COUNT, &edges, 0, &forces, &[GROWTH_AXIS; NODE_COUNT]);
    normalize_positions(&mut positions);
    let node_styles = (0..NODE_COUNT)
        .map(|index| {
            if index < FIRST_LEAF {
                NodeStyle {
                    radius: 0.035,
                    color: WOOD,
                    shape: NodeShape::Sphere,
                }
            } else {
                NodeStyle {
                    radius: 0.16,
                    color: LEAF,
                    shape: NodeShape::Disc,
                }
            }
        })
        .collect();
    Scene3d {
        positions,
        edge_radii: PLANT_EDGES.iter().map(|&(_, _, radius)| radius).collect(),
        edges,
        node_styles,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plant_scene_is_a_deterministic_twelve_node_tree_with_disc_leaves() {
        let scene = plant_scene();
        assert_eq!(scene, plant_scene());
        let expected_styles: Vec<NodeStyle> = (0..NODE_COUNT)
            .map(|index| NodeStyle {
                radius: if index < FIRST_LEAF { 0.035 } else { 0.16 },
                color: if index < FIRST_LEAF { WOOD } else { LEAF },
                shape: if index < FIRST_LEAF {
                    NodeShape::Sphere
                } else {
                    NodeShape::Disc
                },
            })
            .collect();
        assert_eq!(
            (scene.positions.len(), scene.edges.len(), scene.node_styles),
            (NODE_COUNT, PLANT_EDGES.len(), expected_styles)
        );
        assert_eq!(
            scene.edge_radii,
            vec![
                TRUNK_RADIUS,
                BRANCH_RADIUS,
                BRANCH_RADIUS,
                BRANCH_RADIUS,
                TWIG_RADIUS,
                TWIG_RADIUS,
                TWIG_RADIUS,
                STEM_RADIUS,
                STEM_RADIUS,
                STEM_RADIUS,
                STEM_RADIUS,
            ]
        );
    }
}
