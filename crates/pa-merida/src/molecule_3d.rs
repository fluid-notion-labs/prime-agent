//! Schematic ball-and-stick molecules for the 3D demo.
//!
//! Coordinates are approximate, idealized geometries in angstrom, not
//! experimental structures. Atom radii use relative covalent radii scaled for
//! ball-and-stick display; colours follow CPK conventions. No extra precision
//! is implied.

use crate::graph_3d::{DEFAULT_EDGE_RADIUS, NodeShape, NodeStyle, Scene3d, normalize_positions};

const ATOM_RADIUS_SCALE: f32 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Element {
    Hydrogen,
    Carbon,
    Nitrogen,
    Oxygen,
}

impl Element {
    fn color(self) -> [u8; 3] {
        match self {
            Self::Hydrogen => [255, 255, 255],
            Self::Carbon => [128, 128, 128],
            Self::Nitrogen => [48, 80, 248],
            Self::Oxygen => [255, 13, 13],
        }
    }

    /// Covalent radius in angstrom, used only for relative atom sizing.
    fn radius(self) -> f32 {
        match self {
            Self::Hydrogen => 0.31,
            Self::Carbon => 0.76,
            Self::Nitrogen => 0.71,
            Self::Oxygen => 0.66,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Atom {
    pub(crate) element: Element,
    pub(crate) position: [f32; 3],
}

#[derive(Debug)]
pub(crate) struct Molecule {
    pub(crate) name: &'static str,
    pub(crate) group: &'static str,
    pub(crate) formula: &'static str,
    pub(crate) atoms: &'static [Atom],
    pub(crate) bonds: &'static [(usize, usize)],
}

impl Molecule {
    pub(crate) fn scene(&self) -> Scene3d {
        let mut positions: Vec<[f32; 3]> = self.atoms.iter().map(|atom| atom.position).collect();
        let scale = normalize_positions(&mut positions);
        let node_styles = self
            .atoms
            .iter()
            .map(|atom| NodeStyle {
                radius: atom.element.radius() * scale * ATOM_RADIUS_SCALE,
                color: atom.element.color(),
                shape: NodeShape::Sphere,
            })
            .collect();
        Scene3d {
            positions,
            edge_radii: vec![DEFAULT_EDGE_RADIUS; self.bonds.len()],
            edges: self.bonds.to_vec(),
            node_styles,
        }
    }
}

const WATER_ATOMS: &[Atom] = &[
    Atom {
        element: Element::Oxygen,
        position: [0.00, 0.00, 0.00],
    },
    Atom {
        element: Element::Hydrogen,
        position: [0.96, 0.00, 0.00],
    },
    Atom {
        element: Element::Hydrogen,
        position: [-0.24, 0.93, 0.00],
    },
];

const AMMONIA_ATOMS: &[Atom] = &[
    Atom {
        element: Element::Nitrogen,
        position: [0.00, 0.00, 0.00],
    },
    Atom {
        element: Element::Hydrogen,
        position: [0.00, 0.94, -0.38],
    },
    Atom {
        element: Element::Hydrogen,
        position: [-0.81, -0.47, -0.38],
    },
    Atom {
        element: Element::Hydrogen,
        position: [0.81, -0.47, -0.38],
    },
];

const ETHANOL_ATOMS: &[Atom] = &[
    Atom {
        element: Element::Carbon,
        position: [0.00, 0.00, 0.00],
    },
    Atom {
        element: Element::Carbon,
        position: [1.54, 0.00, 0.00],
    },
    Atom {
        element: Element::Oxygen,
        position: [2.02, 1.35, 0.00],
    },
    Atom {
        element: Element::Hydrogen,
        position: [-0.36, 0.51, 0.89],
    },
    Atom {
        element: Element::Hydrogen,
        position: [-0.36, -1.03, 0.00],
    },
    Atom {
        element: Element::Hydrogen,
        position: [-0.36, 0.51, -0.89],
    },
    Atom {
        element: Element::Hydrogen,
        position: [1.90, -0.51, 0.89],
    },
    Atom {
        element: Element::Hydrogen,
        position: [1.90, -0.51, -0.89],
    },
    Atom {
        element: Element::Hydrogen,
        position: [2.12, 1.64, 0.92],
    },
];

pub(crate) const MOLECULES: &[Molecule] = &[
    Molecule {
        name: "water",
        group: "molecules",
        formula: "H2O",
        atoms: WATER_ATOMS,
        bonds: &[(0, 1), (0, 2)],
    },
    Molecule {
        name: "ammonia",
        group: "molecules",
        formula: "NH3",
        atoms: AMMONIA_ATOMS,
        bonds: &[(0, 1), (0, 2), (0, 3)],
    },
    Molecule {
        name: "ethanol",
        group: "molecules",
        formula: "C2H6O",
        atoms: ETHANOL_ATOMS,
        bonds: &[
            (0, 1),
            (1, 2),
            (0, 3),
            (0, 4),
            (0, 5),
            (1, 6),
            (1, 7),
            (2, 8),
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn molecule_table_has_valid_bonds_and_matching_formula_counts() {
        // Counts are ordered H, C, N, O and are independent of the table.
        let expected = [
            ("H2O", [2, 0, 0, 1]),
            ("NH3", [3, 0, 1, 0]),
            ("C2H6O", [6, 2, 0, 1]),
        ];
        assert_eq!(MOLECULES.len(), expected.len());
        for (molecule, (formula, expected_counts)) in MOLECULES.iter().zip(expected) {
            let name = molecule.name;
            assert_eq!(molecule.formula, formula);
            let mut actual_counts = [0; 4];
            for atom in molecule.atoms {
                let element_index = match atom.element {
                    Element::Hydrogen => 0,
                    Element::Carbon => 1,
                    Element::Nitrogen => 2,
                    Element::Oxygen => 3,
                };
                actual_counts[element_index] += 1;
            }
            assert_eq!(actual_counts, expected_counts, "{name}");
            assert_eq!(
                molecule.atoms.len(),
                expected_counts.iter().sum::<usize>(),
                "{name}"
            );
            for &(from, to) in molecule.bonds {
                assert!(
                    from < molecule.atoms.len() && to < molecule.atoms.len(),
                    "{name} has invalid bond {from}-{to}"
                );
            }
        }
    }
}
