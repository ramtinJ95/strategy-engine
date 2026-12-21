//! Rig-local shapes. X and Z are fractions of body width (+Z faces
//! forward), Y is a fraction of height, measured from the ground.
use super::{BodyVertex, Mesh, Paint, Socket, Vec3, Walker, finish};
use crate::kit::villagers::{Arms, Block, Part, Recipe, Swatch, VILLAGERS};
use std::ops::Range;

/// A template run: the bare walk, then the kit's recipes in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Load(pub(in crate::render) usize);

impl Load {
    pub(crate) const EMPTY: Self = Self(0);
    pub(crate) const UNKNOWN: Self = Self(1);

    pub(crate) fn for_good(good: &str) -> Self {
        VILLAGERS
            .loads
            .keys()
            .position(|key| key == good)
            .map_or(Self::UNKNOWN, |i| Self(i + 2))
    }

    pub(in crate::render) fn count() -> usize {
        VILLAGERS.loads.len() + 2
    }
}

impl Walker {
    // Bake once. Repeating the body in the static buffer keeps each run
    // (including its attachments) to a single draw and a 32-byte instance.
    pub(in crate::render) fn templates() -> (Vec<BodyVertex>, Vec<Range<u32>>) {
        let mut rig = Rig::default();
        rig.dress(Arms::Swing);
        let bare = rig.vertices.len() as u32;
        let mut ranges = Vec::with_capacity(Load::count());
        ranges.push(0..bare);
        for (_, recipe) in VILLAGERS.recipes() {
            // A swinging load right after the bare walk reuses it as a prefix.
            let start = if recipe.arms == Arms::Swing && rig.vertices.len() as u32 == bare {
                0
            } else {
                let start = rig.vertices.len() as u32;
                rig.dress(recipe.arms);
                start
            };
            rig.pack(recipe);
            ranges.push(start..rig.vertices.len() as u32);
        }
        debug_assert_eq!(ranges.len(), Load::count());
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

    // Torso-fixed parts. `side` mirrors a part authored on the right.
    fn parts(&mut self, parts: &[Part], side: f32) {
        for part in parts {
            match part {
                Part::Block(block) => {
                    let mut block = *block;
                    block.at[0] *= f64::from(side);
                    self.block(Socket::Torso, &block);
                }
                Part::Turned(turned) => {
                    let (paint, tag) = pigment(turned.paint);
                    let mut rings = turned.rings.clone();
                    for ring in &mut rings {
                        ring[0] *= side;
                    }
                    self.mesh.turned(-0.5 * Vec3::Y, &rings, paint);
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
            }
        }
    }

    fn dress(&mut self, arms: Arms) {
        let kit = &*VILLAGERS;
        for side in [-1., 1.] {
            Socket::Boot(side).block(
                &mut self.mesh,
                &mut self.vertices,
                [0., 0.044, 0.],
                [0.23, 0.088, 2. * crate::motion::BOOT_HALF as f32],
                [47, 33, 30, finish::PLAIN],
            );
            match arms {
                Arms::Grip => self.parts(&kit.grip, side),
                Arms::Swing => self.block(Socket::Sleeve(side), &kit.sleeve),
            }
        }
        self.parts(&kit.outfit, 1.);
        for side in [-1., 1.] {
            if arms == Arms::Swing {
                self.block(Socket::Hand(side), &kit.hand);
            }
            self.block(Socket::Leg(side), &kit.leg);
        }
        self.parts(&kit.cap, 1.);
    }

    fn pack(&mut self, recipe: &Recipe) {
        self.parts(&recipe.parts, 1.);
        self.parts(&VILLAGERS.harness, 1.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::villagers::VillagerKit;

    #[test]
    fn packs_fit_the_loaded_door_clearance_even_while_turning() {
        for (good, recipe) in VILLAGERS.recipes() {
            let mut rig = Rig::default();
            rig.pack(recipe);
            for v in rig.vertices {
                let [x, y, z] = v.vertex.position;
                assert!(x.hypot(z) * 0.6 <= 0.4 && y.abs() <= 0.5, "{good}");
            }
        }
    }

    #[test]
    fn a_load_recipe_without_geometry_is_refused() {
        let json = include_str!("../../../assets/villagers.json");
        assert!(VillagerKit::parse(json).is_ok());
        let mut kit: serde_json::Value = serde_json::from_str(json).unwrap();
        kit["loads"]["bread"]["parts"] = serde_json::json!([]);
        assert!(VillagerKit::parse(&kit.to_string()).is_err());
        assert_eq!(Load::for_good("bread"), Load(2));
        assert_eq!(Load::for_good("cheese"), Load::UNKNOWN);
    }
}
