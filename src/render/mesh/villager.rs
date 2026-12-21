//! Rig-local shapes. X and Z are fractions of body width (+Z faces
//! forward), Y is a fraction of height, measured from the ground.
use super::{BodyVertex, Mesh, Paint, Socket, Vec3, Vertex, Walker, finish, quad_indices};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Load {
    Crate,
    Grain,
    Flour,
    Bread,
    Empty,
}

impl Load {
    pub(in crate::render) const ALL: [Self; 5] = [
        Self::Crate,
        Self::Grain,
        Self::Flour,
        Self::Bread,
        Self::Empty,
    ];

    pub(crate) fn for_good(good: &str) -> Self {
        match good {
            "grain" => Self::Grain,
            "flour" => Self::Flour,
            "bread" => Self::Bread,
            _ => Self::Crate,
        }
    }
}

impl Walker {
    // Bake once. Repeating the body in the static buffer keeps each run
    // (including its attachments) to a single draw and a 32-byte instance.
    pub(in crate::render) fn templates() -> (Vec<BodyVertex>, [Range<u32>; Load::ALL.len()]) {
        let mut rig = Rig::default();
        rig.dress();
        let body = rig.vertices.len();
        let ranges = Load::ALL.map(|load| {
            if load == Load::Empty {
                return 0..body as u32;
            }
            let start = if rig.vertices.len() == body {
                0
            } else {
                let start = rig.vertices.len();
                rig.vertices.extend_from_within(..body);
                start
            };
            rig.pack(load);
            start as u32..rig.vertices.len() as u32
        });
        (rig.vertices, ranges)
    }
}

#[derive(Default)]
struct Rig {
    mesh: Mesh<'static>,
    vertices: Vec<BodyVertex>,
}

const BELT: Paint = [71, 44, 35, finish::PLAIN];
const LINEN: Paint = [244, 224, 181, finish::PLASTER];

impl Rig {
    fn block(&mut self, local: [f64; 3], size: [f32; 3], paint: Paint) {
        Socket::Torso.block(&mut self.mesh, &mut self.vertices, local, size, paint);
    }

    // Join clipped-corner sections with quads, like the faces of a kit
    // block. Each row gives elevation and horizontal half extents.
    fn turned(&mut self, x: f32, z: f32, rows: &[[f32; 3]], paint: Paint) {
        let ring = |[y, w, d]: [f32; 3]| {
            [
                (-0.55, -1.),
                (0.55, -1.),
                (1., -0.55),
                (1., 0.55),
                (0.55, 1.),
                (-0.55, 1.),
                (-1., 0.55),
                (-1., -0.55),
            ]
            .map(|(u, v)| Vec3::new(x + u * w, y - 0.5, z + v * d))
        };
        let mut face = |points: [Vec3; 4]| {
            self.vertices
                .extend(quad_indices([0, 1, 2, 3]).map(|i| BodyVertex {
                    vertex: Vertex {
                        position: points[i as usize].to_array(),
                        paint,
                    },
                    ankle: 0.,
                    arm: 0.,
                }));
        };
        let mut lower = ring(rows[0]);
        for row in &rows[1..] {
            let upper = ring(*row);
            for i in 0..8 {
                let j = (i + 1) % 8;
                face([lower[i], lower[j], upper[j], upper[i]]);
            }
            lower = upper;
        }
        for cap in [ring(rows[0]), lower] {
            for i in [1, 3, 5] {
                face([cap[0], cap[i], cap[i + 1], cap[i + 2]]);
            }
        }
    }

    fn dress(&mut self) {
        let wool = [35, 91, 135, finish::PLASTER];
        let cap = [165, 67, 45, finish::PLASTER];
        let skin = [235, 166, 112, finish::PLAIN];
        for side in [-1., 1.] {
            Socket::Boot(side).block(
                &mut self.mesh,
                &mut self.vertices,
                [0., 0.044, 0.],
                [0.23, 0.088, 2. * crate::motion::BOOT_HALF as f32],
                [47, 33, 30, finish::PLAIN],
            );
            Socket::Sleeve(side).block(
                &mut self.mesh,
                &mut self.vertices,
                [0., 0.15, 0.],
                [0.15, 0.30, 0.22],
                wool,
            );
        }
        self.block([0.; 3], [0.62, 0.42, 0.44], wool);
        self.block([0., -0.06, 0.], [0.65, 0.045, 0.47], BELT);
        self.block([0., 0.18, 0.03], [0.74, 0.08, 0.52], LINEN);
        self.block([0., 0.30, 0.04], [0.50, 0.20, 0.42], BELT);
        self.block([0., 0.33, 0.237], [0.52, 0.13, 0.305], skin);
        self.block(
            [0., 0.31, 0.41],
            [0.13, 0.052, 0.12],
            [212, 130, 86, finish::PLAIN],
        );
        for side in [-1., 1.] {
            self.block(
                [f64::from(side) * 0.17, 0.345, 0.39],
                [0.055, 0.03, 0.022],
                BELT,
            );
            Socket::Hand(side).block(
                &mut self.mesh,
                &mut self.vertices,
                [0., -0.025, 0.025],
                [0.145, 0.077, 0.19],
                skin,
            );
            Socket::Leg(side).block(
                &mut self.mesh,
                &mut self.vertices,
                [0., 0.03, 0.],
                [0.21, 0.30, 0.31],
                [84, 64, 56, finish::PLAIN],
            );
        }
        // Overhanging bill points along the road, clear of the pack.
        self.turned(
            0.,
            0.145,
            &[[0.89, 0.34, 0.34], [0.93, 0.38, 0.37]],
            [108, 48, 34, finish::PLASTER],
        );
        self.turned(
            0.,
            0.085,
            &[[0.92, 0.39, 0.36], [0.969, 0.34, 0.32], [1., 0.22, 0.19]],
            cap,
        );
    }

    fn pack(&mut self, load: Load) {
        match load {
            Load::Grain | Load::Flour => {
                let (sack, tie) = if load == Load::Grain {
                    ([216, 160, 80, finish::PLASTER], BELT)
                } else {
                    (
                        [255, 247, 215, finish::PLASTER],
                        [61, 93, 122, finish::PLAIN],
                    )
                };
                self.turned(
                    0.,
                    -0.395,
                    &[
                        [0.41, 0.29, 0.15],
                        [0.49, 0.405, 0.21],
                        [0.71, 0.38, 0.21],
                        [0.815, 0.115, 0.09],
                        [0.90, 0.24, 0.15],
                    ],
                    sack,
                );
                self.block([0., 0.298, -0.395], [0.33, 0.034, 0.235], tie);
            }
            Load::Bread => {
                self.turned(
                    0.,
                    -0.38,
                    &[[0.40, 0.31, 0.135], [0.64, 0.40, 0.175]],
                    [163, 91, 48, finish::OAK],
                );
                self.turned(
                    0.,
                    -0.38,
                    &[[0.60, 0.41, 0.18], [0.65, 0.41, 0.18]],
                    crate::geometry::TIMBER,
                );
                for (x, top) in [(-0.25, 0.81), (0., 0.875), (0.25, 0.83)] {
                    self.turned(
                        x,
                        -0.395,
                        &[
                            [0.64, 0.105, 0.13],
                            [top - 0.035, 0.105, 0.13],
                            [top, 0.065, 0.085],
                        ],
                        [241, 161, 67, finish::PLASTER],
                    );
                }
            }
            Load::Crate => {
                let red = [193, 46, 31, finish::TIMBER];
                self.block([0., 0.09, -0.35], [0.79, 0.32, 0.25], red);
                self.block([0., 0.255, -0.35], [0.81, 0.035, 0.27], red);
                for side in [-1., 1.] {
                    self.block([side * 0.245, 0.10, -0.35], [0.088, 0.36, 0.29], LINEN);
                }
                self.block([0., 0.11, -0.49], [0.78, 0.032, 0.035], BELT);
                return;
            }
            Load::Empty => unreachable!(),
        }
        for side in [-1., 1.] {
            self.block([side * 0.245, 0.09, 0.234], [0.076, 0.25, 0.055], BELT);
            self.block([side * 0.245, 0.22, -0.035], [0.076, 0.03, 0.67], BELT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_fit_the_loaded_door_clearance_even_while_turning() {
        let (vertices, ranges) = Walker::templates();
        let body = ranges[Load::Empty as usize].len();
        for load in [Load::Crate, Load::Grain, Load::Flour, Load::Bread] {
            let range = &ranges[load as usize];
            let pack = &vertices[range.start as usize + body..range.end as usize];
            assert!(!pack.is_empty());
            for v in pack {
                let [x, y, z] = v.vertex.position;
                assert!(x.hypot(z) * 0.6 <= 0.4 && y.abs() <= 0.5);
            }
        }
    }
}
