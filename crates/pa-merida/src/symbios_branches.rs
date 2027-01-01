//! Branch geometry from a small Symbios L-system with tropism along the growth axis.
//!
//! Positions and edges follow the `Scene3d` shape (node positions plus index-pair edges), with one radius per edge for tube meshes.

use std::collections::HashMap;

use bevy::math::Vec3;
use symbios::System;
use symbios_turtle_3d::{TurtleConfig, TurtleInterpreter};

/// Branch skeleton: `edges[i]` joins two `positions` and is drawn with `radii[i]`.
#[derive(Debug, Clone, PartialEq)]
pub struct BranchSkeleton {
    pub positions: Vec<[f32; 3]>,
    pub edges: Vec<(usize, usize)>,
    pub radii: Vec<f32>,
}

/// Derives a monopodial branching system `iterations` times and bends it toward `growth_axis` (tropism).
///
/// Positive `elasticity` bends toward the axis (sunlight), negative away (gravity/drag).
pub fn branch_skeleton(
    growth_axis: [f32; 3],
    elasticity: f32,
    iterations: usize,
) -> anyhow::Result<BranchSkeleton> {
    let mut system = System::new();
    system.add_rule("A(l) -> F(l) [ +(30) A(l*0.8) ] [ -(30) A(l*0.8) ]")?;
    system.set_axiom("A(1)")?;
    system.derive(iterations)?;

    let config = TurtleConfig {
        tropism: Some(Vec3::from_array(growth_axis)),
        elasticity,
        ..TurtleConfig::default()
    };
    Ok(interpret_branches(&mut system, config))
}

/// Interprets a derived system with the standard turtle alphabet into one node per distinct point and one edge per segment.
pub fn interpret_branches(system: &mut System, config: TurtleConfig) -> BranchSkeleton {
    let interpreter = TurtleInterpreter::new(config).with_standard_symbols(&mut system.interner);
    let skeleton = interpreter.build_skeleton(&system.state);

    let mut branches = BranchSkeleton {
        positions: Vec::new(),
        edges: Vec::new(),
        radii: Vec::new(),
    };
    let mut node_ids: HashMap<[u32; 3], usize> = HashMap::new();
    for strand in &skeleton.strands {
        let mut previous: Option<usize> = None;
        for point in strand {
            let position = point.position.to_array();
            let id = *node_ids
                .entry(position.map(f32::to_bits))
                .or_insert_with(|| {
                    branches.positions.push(position);
                    branches.positions.len() - 1
                });
            if let Some(from) = previous.filter(|from| *from != id) {
                branches.edges.push((from, id));
                branches.radii.push(point.radius);
            }
            previous = Some(id);
        }
    }
    branches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_derivations_bend_toward_growth_axis() {
        let skeleton = branch_skeleton([1.0, 0.0, 0.0], 0.5, 2).unwrap();
        let rounded = BranchSkeleton {
            positions: skeleton
                .positions
                .iter()
                .map(|position| position.map(|axis| (axis * 1000.0).round() / 1000.0))
                .collect(),
            ..skeleton
        };
        assert_eq!(
            rounded,
            BranchSkeleton {
                positions: vec![
                    [0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [-0.019, 1.8, 0.0],
                    [0.683, 1.416, 0.0],
                ],
                edges: vec![(0, 1), (1, 2), (1, 3)],
                radii: vec![0.05, 0.05, 0.05],
            }
        );
    }
}
