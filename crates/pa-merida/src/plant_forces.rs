//! Plant growth forces on top of the 3D spring layout: tropism toward the
//! growth axis (sunlight) and gravity droop scaled by reach from the anchor.
//!
//! One vector, two names: `+growth_axis` is sunlight (growth direction),
//! `-growth_axis` is gravity (droop direction). Pure and deterministic:
//! same positions, anchor and forces give the same output. No renderer code.

use crate::spring_layout_3d::spring_layout_3d;

/// Golden angle in radians (about 137.5 degrees), used by phyllotaxis.
const GOLDEN_ANGLE: f32 = 2.399_963;

/// Named knobs for the plant force pass. All strengths zero leaves the
/// positions untouched; the anchor node never moves.
///
/// One vector, two names: `growth_axis` is the sunlight axis (growth) and
/// its negation is gravity (droop). Per-node sunlight directions come from
/// `apply_plant_forces`'s `growth_dirs`, so a later L-system growth driver
/// can bend each branch its own way; gravity always pulls along `-growth_axis`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlantForces {
    /// Uniform displacement strength along each node's growth direction
    /// (tropism).
    pub growth_strength: f32,
    /// Droop strength toward `-growth_axis`, scaled by each node's reach
    /// (distance) from the anchor. Zero gravity means no droop.
    pub gravity_strength: f32,
    /// Sunlight/gravity axis, a unit vector. Gravity is its negation.
    pub growth_axis: [f32; 3],
}

impl Default for PlantForces {
    fn default() -> Self {
        Self {
            growth_strength: 0.0,
            gravity_strength: 0.0,
            growth_axis: [0.0, 1.0, 0.0],
        }
    }
}

/// Settled 3D spring layout, then bent by `forces` around `anchor`.
/// `growth_dirs[i]` is node `i`'s sunlight direction (unit vector); pass the
/// same axis for every node for the uniform one-vector model. Seeded like
/// `spring_layout_3d`: one input gives one output.
#[must_use]
pub fn spring_layout_3d_planted(
    node_count: usize,
    edges: &[(usize, usize)],
    anchor: usize,
    forces: &PlantForces,
    growth_dirs: &[[f32; 3]],
) -> Vec<[f32; 3]> {
    let mut pos = spring_layout_3d(node_count, edges);
    apply_plant_forces(&mut pos, anchor, forces, growth_dirs);
    pos
}

/// Bend every node except `anchor` toward its own growth direction
/// (`growth_dirs[i]`, tropism) by `growth_strength`, and droop it toward
/// `-growth_axis` by `gravity_strength * reach`, where reach is the node's
/// distance from the anchor: farther nodes droop more. Zero gravity droops
/// nothing. `growth_dirs` has one entry per node.
pub fn apply_plant_forces(
    pos: &mut [[f32; 3]],
    anchor: usize,
    forces: &PlantForces,
    growth_dirs: &[[f32; 3]],
) {
    let anchor_pos = pos[anchor];
    for (index, p) in pos.iter_mut().enumerate() {
        if index == anchor {
            continue;
        }
        let reach = length(sub(*p, anchor_pos));
        let droop = forces.gravity_strength * reach;
        for k in 0..3 {
            p[k] += forces.growth_strength * growth_dirs[index][k] - droop * forces.growth_axis[k];
        }
    }
}

/// Leaf positions around `anchor` on the plane perpendicular to `axis`, by
/// phyllotaxis: leaf `n` sits at angle `n * GOLDEN_ANGLE` and radius
/// `scale * sqrt(n)`, giving the even organic spread of a plant tip.
#[must_use]
pub fn phyllotaxis_leaves(
    anchor: [f32; 3],
    axis: [f32; 3],
    count: usize,
    scale: f32,
) -> Vec<[f32; 3]> {
    let (u, v) = plane_basis(axis);
    (0..count)
        .map(|n| {
            #[allow(clippy::cast_precision_loss)] // leaf index: small, exactly representable in f32
            let radius = scale * (n as f32).sqrt();
            #[allow(clippy::cast_precision_loss)] // leaf index: small, exactly representable in f32
            let angle = n as f32 * GOLDEN_ANGLE;
            let mut p = anchor;
            for k in 0..3 {
                p[k] += radius * (u[k] * angle.cos() + v[k] * angle.sin());
            }
            p
        })
        .collect()
}

/// Two unit vectors spanning the plane perpendicular to `axis`.
fn plane_basis(axis: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let reference = if axis[0].abs() > 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = normalize(cross(axis, reference));
    let v = normalize(cross(axis, u));
    (u, v)
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = length(v);
    [v[0] / len, v[1] / len, v[2] / len]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: [f32; 3] = [0.0, 1.0, 0.0];

    /// Element-wise closeness for position vectors: the force arithmetic is
    /// exact for these inputs, so the tight epsilon keeps the check
    /// discriminating without strict float equality (`clippy::float_cmp`).
    fn assert_positions_close(actual: &[[f32; 3]], expected: &[[f32; 3]]) {
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(expected) {
            for k in 0..3 {
                assert!(
                    (a[k] - e[k]).abs() < 1e-6,
                    "component {k}: {} != {}",
                    a[k],
                    e[k]
                );
            }
        }
    }

    #[test]
    fn growth_bends_nodes_toward_growth_axis() {
        let forces = PlantForces {
            growth_strength: 2.0,
            gravity_strength: 0.0,
            growth_axis: UP,
        };
        let mut pos = vec![[0.0; 3], [1.0, 2.0, 3.0], [-4.0, 0.5, 2.0]];
        let dirs = vec![UP; pos.len()];
        let anchor = 0;
        let expected = [[0.0; 3], [1.0, 4.0, 3.0], [-4.0, 2.5, 2.0]];
        apply_plant_forces(&mut pos, anchor, &forces, &dirs);
        assert_eq!(pos, expected);
    }

    #[test]
    fn growth_uses_each_nodes_own_direction() {
        let forces = PlantForces {
            growth_strength: 1.0,
            gravity_strength: 0.0,
            growth_axis: UP,
        };
        let mut pos = vec![[0.0; 3], [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]];
        // Node 1 grows along +x, node 2 along +z: an L-system driver can give
        // each branch its own direction.
        let dirs = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        apply_plant_forces(&mut pos, 0, &forces, &dirs);
        assert_eq!(pos, [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
    }

    #[test]
    fn droop_grows_with_reach_from_anchor() {
        let forces = PlantForces {
            growth_strength: 0.0,
            gravity_strength: 1.0,
            growth_axis: UP,
        };
        // Anchor at origin; near node at reach 1, far node at reach 3.
        let mut pos = vec![[0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 3.0]];
        let dirs = vec![UP; pos.len()];
        apply_plant_forces(&mut pos, 0, &forces, &dirs);
        // Anchor stays put; near node droops 1, far node droops 3.
        assert_positions_close(&pos, &[[0.0, 0.0, 0.0], [0.0, -1.0, 1.0], [0.0, -3.0, 3.0]]);
    }

    #[test]
    fn droop_grows_with_gravity_strength() {
        let mut light = vec![[0.0; 3], [0.0, 0.0, 2.0]];
        let mut heavy = vec![[0.0; 3], [0.0, 0.0, 2.0]];
        let dirs = vec![UP; 2];
        let weaker = PlantForces {
            growth_strength: 0.0,
            gravity_strength: 1.0,
            growth_axis: UP,
        };
        let stronger = PlantForces {
            growth_strength: 0.0,
            gravity_strength: 3.0,
            growth_axis: UP,
        };
        apply_plant_forces(&mut light, 0, &weaker, &dirs);
        apply_plant_forces(&mut heavy, 0, &stronger, &dirs);
        assert!(heavy[1][0].abs() < 1e-6);
        assert!((heavy[1][1] - light[1][1] * 3.0).abs() < 1e-6);
        assert!((heavy[1][2] - 2.0).abs() < 1e-6);
    }

    #[test]
    fn zero_gravity_means_no_droop() {
        let forces = PlantForces {
            growth_strength: 0.0,
            gravity_strength: 0.0,
            growth_axis: UP,
        };
        let original = vec![[0.0; 3], [5.0, -2.0, 1.0], [-1.0, 3.0, 7.0]];
        let mut pos = original.clone();
        let dirs = vec![UP; pos.len()];
        apply_plant_forces(&mut pos, 0, &forces, &dirs);
        assert_eq!(pos, original);
    }

    #[test]
    fn phyllotaxis_spacing_is_golden_angle() {
        let anchor = [1.0, 2.0, 3.0];
        let leaves = phyllotaxis_leaves(anchor, UP, 6, 2.0);
        let (u, v) = plane_basis(UP);
        let in_plane_angle = |p: [f32; 3]| {
            let d = sub(p, anchor);
            (d[0] * v[0] + d[2] * v[2]).atan2(d[0] * u[0] + d[2] * u[2])
        };
        // Consecutive leaves differ by exactly the golden angle (mod 2*pi).
        for pair in leaves.windows(2) {
            let step = (in_plane_angle(pair[1]) - in_plane_angle(pair[0]))
                .rem_euclid(2.0 * std::f32::consts::PI);
            assert!((step - GOLDEN_ANGLE).abs() < 1e-4, "step: {step}");
        }
        // Radius grows as scale * sqrt(n), and leaves stay in the anchor plane.
        for (n, leaf) in leaves.iter().enumerate() {
            let d = sub(*leaf, anchor);
            let radius = length(d);
            #[allow(clippy::cast_precision_loss)] // test index: tiny, exact in f32
            let expected_radius = 2.0 * (n as f32).sqrt();
            assert!(
                (radius - expected_radius).abs() < 1e-4,
                "radius n={n}: {radius}"
            );
            assert!(d[1].abs() < 1e-4, "leaf off plane: {leaf:?}");
        }
    }

    #[test]
    fn planted_layout_is_seeded_and_deterministic() {
        let edges = [(0, 1), (1, 2), (2, 3), (3, 0), (4, 0)];
        let forces = PlantForces {
            growth_strength: 1.5,
            gravity_strength: 0.5,
            growth_axis: UP,
        };
        let dirs = vec![UP; 5];
        let first = spring_layout_3d_planted(5, &edges, 0, &forces, &dirs);
        let second = spring_layout_3d_planted(5, &edges, 0, &forces, &dirs);
        assert_eq!(first, second);
        let plain = spring_layout_3d(5, &edges);
        assert_ne!(first, plain, "forces must change the settled layout");
    }
}
