//! Rig-local shapes. X and Z are fractions of body width (+Z faces
//! forward), Y is a fraction of height, measured from the ground.
use super::{BodyVertex, Mesh, Paint, Socket, Vec3, Walker, finish};
use crate::kit::villagers::{Block, Swatch, Turned, VILLAGERS};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Load {
    Crate,
    Grain,
    Flour,
    Bread,
    Timber,
    Empty,
}

impl Load {
    pub(in crate::render) const ALL: [Self; 6] = [
        Self::Crate,
        Self::Grain,
        Self::Flour,
        Self::Bread,
        Self::Timber,
        Self::Empty,
    ];

    pub(crate) fn for_good(good: &str) -> Self {
        match good {
            "grain" => Self::Grain,
            "flour" => Self::Flour,
            "bread" => Self::Bread,
            "timber" => Self::Timber,
            _ => Self::Crate,
        }
    }
}

impl Walker {
    // Bake once. Repeating the body in the static buffer keeps each run
    // (including its attachments) to a single draw and a 32-byte instance.
    pub(in crate::render) fn templates() -> (Vec<BodyVertex>, [Range<u32>; Load::ALL.len()]) {
        let mut rig = Rig::default();
        // The low chest leaves arms free, so its prefix doubles as the
        // unladen walk. High loads need both hands on the straps.
        rig.dress(false);
        let empty = 0..rig.vertices.len() as u32;
        rig.pack(Load::Crate);
        let chest = 0..rig.vertices.len() as u32;
        let ranges = Load::ALL.map(|load| match load {
            Load::Empty => empty.clone(),
            Load::Crate => chest.clone(),
            _ => {
                let start = rig.vertices.len() as u32;
                rig.dress(true);
                rig.pack(load);
                start..rig.vertices.len() as u32
            }
        });
        (rig.vertices, ranges)
    }
}

#[derive(Default)]
struct Rig {
    mesh: Mesh<'static>,
    vertices: Vec<BodyVertex>,
}

// Reserve two high bits in the walker template only, after validating
// the underlying atlas finish. Both GPU passes use the same cap marker.
fn pigment(swatch: Swatch) -> (Paint, u8) {
    let (rgb, finish, tag) = match swatch {
        Swatch::Tunic => ([0; 3], finish::PLASTER, 64),
        Swatch::Cap => ([0; 3], finish::PLASTER, 128),
        Swatch::Leather => ([71, 44, 35], finish::PLAIN, 0),
        Swatch::Linen => ([244, 224, 181], finish::PLASTER, 0),
        Swatch::Plain(rgb) => (rgb, finish::PLAIN, 0),
        Swatch::Wash(rgb) => (rgb, finish::PLASTER, 0),
        Swatch::Timber(rgb) => (rgb, finish::TIMBER, 0),
        Swatch::Oak(rgb) => (rgb, finish::OAK, 0),
    };
    ([rgb[0], rgb[1], rgb[2], finish], tag)
}

impl Rig {
    fn block(&mut self, socket: Socket, part: &Block) {
        let (paint, tag) = pigment(part.paint);
        let start = self.vertices.len();
        socket.block(
            &mut self.mesh,
            &mut self.vertices,
            part.at,
            part.size,
            paint,
        );
        for v in &mut self.vertices[start..] {
            v.vertex.paint[3] |= tag;
        }
    }

    fn blocks(&mut self, parts: &[Block]) {
        for part in parts {
            self.block(Socket::Torso, part);
        }
    }

    fn profile(&mut self, part: &Turned) {
        let (paint, tag) = pigment(part.paint);
        self.mesh.turned(-0.5 * Vec3::Y, &part.rings, paint);
        self.vertices.extend(self.mesh.indices.drain(..).map(|i| {
            let mut vertex = self.mesh.vertices[i as usize];
            vertex.paint[3] |= tag;
            BodyVertex {
                vertex,
                ankle: 0.,
                arm: 0.,
            }
        }));
        self.mesh.vertices.clear();
    }

    fn dress(&mut self, braced: bool) {
        let kit = &*VILLAGERS;
        for side in [-1., 1.] {
            Socket::Boot(side).block(
                &mut self.mesh,
                &mut self.vertices,
                [0., 0.044, 0.],
                [0.23, 0.088, 2. * crate::motion::BOOT_HALF as f32],
                [47, 33, 30, finish::PLAIN],
            );
            if braced {
                for mut block in kit.grip.iter().copied() {
                    block.at[0] *= f64::from(side);
                    self.block(Socket::Torso, &block);
                }
            } else {
                self.block(Socket::Sleeve(side), &kit.sleeve);
            }
        }
        self.blocks(&kit.outfit);
        for side in [-1., 1.] {
            if !braced {
                self.block(Socket::Hand(side), &kit.hand);
            }
            self.block(Socket::Leg(side), &kit.leg);
        }
        for part in &kit.cap {
            self.profile(part);
        }
    }

    fn pack(&mut self, load: Load) {
        let kit = &*VILLAGERS;
        match load {
            Load::Grain | Load::Flour => {
                let sack = if load == Load::Grain {
                    &kit.grain
                } else {
                    &kit.flour
                };
                self.profile(&sack.bag);
                self.block(Socket::Torso, &sack.knot);
            }
            Load::Bread => {
                for part in &kit.basket {
                    self.profile(part);
                }
            }
            Load::Timber => self.blocks(&kit.timber),
            Load::Crate => self.blocks(&kit.chest),
            Load::Empty => unreachable!(),
        }
        self.blocks(&kit.harness);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_fit_the_loaded_door_clearance_even_while_turning() {
        for load in Load::ALL.into_iter().filter(|l| *l != Load::Empty) {
            let mut rig = Rig::default();
            rig.pack(load);
            assert!(!rig.vertices.is_empty());
            for v in rig.vertices {
                let [x, y, z] = v.vertex.position;
                assert!(x.hypot(z) * 0.6 <= 0.4 && y.abs() <= 0.5);
            }
        }
    }
}
