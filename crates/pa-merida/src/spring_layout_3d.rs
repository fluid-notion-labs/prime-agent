//! 3D variant of the force-directed layout (Fruchterman-Reingold with a z axis).
//! Pure and seeded: one edge list gives one layout. Quadratic per step, for small graphs.

const REST: f32 = 48.0;
const COOLING: f32 = 0.97;
const FROZEN: f32 = 0.05;
const STEPS: usize = 1000;
const SEED: u64 = 0x5eed_5eed_5eed_5eed;

/// `SplitMix64` unit sample in [0, 1).
fn next_unit(state: &mut u64) -> f32 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u32 << 24) as f32
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// Settled positions for `node_count` nodes joined by `edges`.
/// Start points lie on a seeded Fibonacci sphere, so z is never flat.
#[must_use]
pub fn spring_layout_3d(node_count: usize, edges: &[(usize, usize)]) -> Vec<[f32; 3]> {
    let mut state = SEED;
    let mut pos: Vec<[f32; 3]> = (0..node_count)
        .map(|i| {
            let t = (i as f32 + 0.5) / node_count as f32;
            let z = 1.0 - 2.0 * t;
            let ring = (1.0 - z * z).sqrt();
            let angle = i as f32 * 2.399_963 + next_unit(&mut state);
            let radius = REST * (node_count as f32).cbrt() * (0.8 + 0.2 * next_unit(&mut state));
            [
                radius * ring * angle.cos(),
                radius * ring * angle.sin(),
                radius * z,
            ]
        })
        .collect();
    let mut temp = REST;
    for _ in 0..STEPS {
        if temp <= FROZEN {
            break;
        }
        let mut disp = vec![[0.0f32; 3]; node_count];
        for i in 0..node_count {
            for j in (i + 1)..node_count {
                let d = separation(&pos, i, j);
                let dist = length(d);
                let scale = REST * REST / (dist * dist);
                for k in 0..3 {
                    disp[i][k] += d[k] * scale;
                    disp[j][k] -= d[k] * scale;
                }
            }
        }
        for &(a, b) in edges {
            let d = separation(&pos, a, b);
            let scale = length(d) / REST;
            for k in 0..3 {
                disp[a][k] -= d[k] * scale;
                disp[b][k] += d[k] * scale;
            }
        }
        for (p, d) in pos.iter_mut().zip(&disp) {
            let len = length(*d);
            if len > 0.0 {
                let step = len.min(temp) / len;
                for k in 0..3 {
                    p[k] += d[k] * step;
                }
            }
        }
        temp *= COOLING;
    }
    pos
}

/// `pos[i] - pos[j]`, nudged along an index-derived direction when the points coincide.
fn separation(pos: &[[f32; 3]], i: usize, j: usize) -> [f32; 3] {
    let d = sub(pos[i], pos[j]);
    if length(d) < 1e-3 {
        let a = (i * 31 + j) as f32;
        return [
            a.cos() * 1e-3,
            a.sin() * 1e-3,
            (a * 0.5).cos() * 1e-3 + 1e-3,
        ];
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ring of 5 plus hub 5 joined to nodes 0 and 2; nodes 0 and 3 are not joined.
    const EDGES: [(usize, usize); 7] = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 0), (5, 0), (5, 2)];

    fn mean_distance(pos: &[[f32; 3]], pairs: &[(usize, usize)]) -> f32 {
        pairs
            .iter()
            .map(|&(a, b)| length(sub(pos[a], pos[b])))
            .sum::<f32>()
            / pairs.len() as f32
    }

    #[test]
    fn layout_is_repeatable_close_along_edges_and_not_flat() {
        let pos = spring_layout_3d(6, &EDGES);
        assert_eq!(pos, spring_layout_3d(6, &EDGES));

        let unlinked: Vec<(usize, usize)> = (0..6)
            .flat_map(|a| ((a + 1)..6).map(move |b| (a, b)))
            .filter(|p| !EDGES.contains(p))
            .collect();
        assert!(mean_distance(&pos, &EDGES) < mean_distance(&pos, &unlinked));

        let (lo, hi) = pos.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p[2]), hi.max(p[2]))
        });
        assert!(hi - lo > REST / 4.0, "z spread: {}", hi - lo);
    }
}
