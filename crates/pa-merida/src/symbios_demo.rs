//! The symbios tree demo scene: a 3D L-system tree grown with symbios, bent by
//! gravity tropism, drawn with branches tapering from trunk to tips and discs
//! for leaves at the tips.

use bevy::math::Vec3;
use symbios::System;
use symbios_turtle_3d::TurtleConfig;

use crate::graph_3d::{normalize_positions, NodeShape, NodeStyle, Scene3d};
use crate::symbios_branches::interpret_branches;

const WOOD: [u8; 3] = [140, 98, 57];
const LEAF: [u8; 3] = [92, 184, 92];
const LEAF_RADIUS: f32 = 0.07;
const TRUNK_WIDTH: f32 = 0.12;
const DERIVATIONS: usize = 6;
/// Rolling 137 degrees between the two sub-branches spreads them around the stem.
const RULE: &str =
    "A(l,w) -> !(w) F(l) /(137) [ +(35) A(l*0.8,w*0.7) ] /(137) [ -(35) A(l*0.8,w*0.7) ]";

/// The fixed tree: wood spheres sized by their incoming branch, green discs on the tips.
pub(crate) fn tree_scene() -> Scene3d {
    let mut system = System::new();
    system.add_rule(RULE).expect("fixed rule parses");
    system
        .set_axiom(&format!("A(1,{TRUNK_WIDTH})"))
        .expect("fixed axiom parses");
    system.derive(DERIVATIONS).expect("fixed grammar derives");
    let config = TurtleConfig {
        tropism: Some(-Vec3::Y),
        elasticity: 0.1,
        ..TurtleConfig::default()
    };
    let mut branches = interpret_branches(&mut system, config);
    let scale = normalize_positions(&mut branches.positions);

    let mut node_radii = vec![branches.radii[0] * scale; branches.positions.len()];
    let mut is_tip = vec![true; branches.positions.len()];
    for (&(from, to), radius) in branches.edges.iter().zip(&branches.radii) {
        node_radii[to] = radius * scale;
        is_tip[from] = false;
    }
    let node_styles = node_radii
        .iter()
        .zip(&is_tip)
        .map(|(&radius, &tip)| {
            if tip {
                NodeStyle {
                    radius: LEAF_RADIUS,
                    color: LEAF,
                    shape: NodeShape::Disc,
                }
            } else {
                NodeStyle {
                    radius,
                    color: WOOD,
                    shape: NodeShape::Sphere,
                }
            }
        })
        .collect();
    Scene3d {
        positions: branches.positions,
        edge_radii: branches.radii.iter().map(|radius| radius * scale).collect(),
        edges: branches.edges,
        node_styles,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_scene_tapers_from_trunk_to_tips() {
        let scene = tree_scene();
        let trunk = scene.edge_radii[0];
        let tip = *scene.edge_radii.last().unwrap();
        assert!(!scene.edges.is_empty());
        assert!(scene.edge_radii.iter().all(|&radius| radius <= trunk));
        assert!(tip < trunk, "tip {tip} trunk {trunk}");
    }
}
