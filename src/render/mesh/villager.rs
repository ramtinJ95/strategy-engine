//! Rig-local shapes. X and Z are fractions of body width (+Z faces
//! forward), Y is a fraction of height, measured from the ground.
use super::{BodyVertex, Mesh, Paint, Socket, Vec3, Walker, finish};
use crate::kit::{
    vehicles::VEHICLES,
    villagers::{Arms, Block, Kind, Part, Recipe, Swatch, VILLAGERS},
};
use std::ops::Range;

/// A template run of a kind of body: the bare walk, then the kit's recipes in order. Each
/// vehicle has the same runs. Walkers have one more per vehicle, `hauling`,
/// holding its shafts.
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

    /// The colour a good is told by: that of the first part of its load.
    #[cfg(feature = "viewer")]
    pub(crate) fn dye(good: &str) -> [u8; 3] {
        let recipe = VILLAGERS.loads.get(good).unwrap_or(&VILLAGERS.unknown);
        let paint = match &recipe.parts[0] {
            Part::Block(part) => part.paint,
            Part::Turned(part) => part.paint,
            Part::Beam(part) => part.paint,
            Part::Wheel(part) => part.paint,
        };
        let ([r, g, b, _], _) = pigment(paint);
        [r, g, b]
    }

    /// Hands on a vehicle's shafts. The load rides in the vehicle instead.
    pub(crate) fn hauling(vehicle: usize) -> Self {
        Self(Self::count() + vehicle)
    }

    pub(in crate::render) fn count() -> usize {
        VILLAGERS.loads.len() + 2
    }

    /// How many runs each kind of body has.
    pub(in crate::render) fn worn() -> usize {
        Self::hauling(VEHICLES.len()).0
    }

    /// The run of a kind of body with this load.
    pub(in crate::render) fn on(self, kind: Kind) -> Self {
        Self(kind.index() * Self::worn() + self.0)
    }
}

impl Walker {
    // Bake once. Repeating the body in the static buffer keeps each run
    // (including its attachments) to a single draw and a 32-byte instance.
    pub(in crate::render) fn templates() -> (Vec<BodyVertex>, Vec<Range<u32>>) {
        let mut rig = Rig::default();
        let mut ranges = Vec::with_capacity(Kind::all().count() * Load::worn());
        for kind in Kind::all() {
            rig.runs(kind, &mut ranges);
        }
        (rig.vertices, ranges)
    }
}

#[derive(Default)]
pub(super) struct Rig {
    mesh: Mesh<'static>,
    pub(super) vertices: Vec<BodyVertex>,
}

pub(in crate::render) const TUNIC_TAG: u8 = 64;
pub(in crate::render) const CAP_TAG: u8 = 128;

// Reserve two high bits in the walker template only, after validating
// the underlying atlas finish. Both GPU passes use the same cap marker.
pub(super) fn pigment(swatch: Swatch) -> (Paint, u8) {
    let (rgb, finish, tag) = match swatch {
        Swatch::Tunic => ([0; 3], finish::PLASTER, TUNIC_TAG),
        Swatch::Cap => ([0; 3], finish::PLASTER, CAP_TAG),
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
        let added = &mut self.vertices[start..];
        let top = (added.iter()).fold(f32::MIN, |top, v| top.max(v.vertex.position[1]));
        for v in added {
            v.vertex.paint[3] |= tag;
            if part.hangs {
                v.hub[0] = top - v.vertex.position[1];
            }
        }
    }

    // Torso-fixed parts. `side` mirrors a part authored on the right.
    // Blocks hang from the torso socket; other shapes stand on the ground.
    pub(super) fn parts(&mut self, parts: &[Part], side: f32) {
        for part in parts {
            if let Part::Block(block) = part {
                let mut block = *block;
                block.at[0] *= f64::from(side);
                self.block(Socket::Torso, &block);
            } else {
                self.shape(-0.5 * Vec3::Y, part, side);
            }
        }
    }

    // Any part but a socket block, from `origin`. A wheel records its hub.
    pub(super) fn shape(&mut self, origin: Vec3, part: &Part, side: f32) {
        let mirror = Vec3::new(side, 1., 1.);
        let (swatch, hub) = match part {
            Part::Block(b) => {
                let at = Vec3::new(b.at[0] as f32, b.at[1] as f32, b.at[2] as f32) * mirror;
                let half = Vec3::from(b.size) * 0.5;
                let (paint, _) = pigment(b.paint);
                self.mesh.oriented_block(
                    origin + at,
                    Vec3::X * half.x,
                    Vec3::Y * half.y,
                    Vec3::Z * half.z,
                    paint,
                );
                (b.paint, [0.; 2])
            }
            Part::Turned(t) => {
                let mut rings = t.rings.clone();
                for ring in &mut rings {
                    ring[0] *= side;
                }
                self.mesh.turned(origin, &rings, pigment(t.paint).0);
                (t.paint, [0.; 2])
            }
            Part::Beam(b) => {
                let [from, to] = [b.from, b.to].map(|p| Vec3::from(p) * mirror);
                self.mesh.beam(origin, from, to, b.size, pigment(b.paint).0);
                (b.paint, [0.; 2])
            }
            Part::Wheel(w) => {
                let hub = Vec3::from(w.hub) * mirror;
                self.mesh
                    .wheel(origin, hub, w.width, w.rim, w.spokes, pigment(w.paint).0);
                (w.paint, [w.hub[1], w.hub[2]])
            }
        };
        let tag = pigment(swatch).1;
        self.vertices.extend(self.mesh.indices.drain(..).map(|i| {
            let mut vertex = self.mesh.vertices[i as usize];
            vertex.paint[3] |= tag;
            BodyVertex {
                vertex,
                ankle: 0.,
                arm: 0.,
                hub,
            }
        }));
        self.mesh.vertices.clear();
    }

    /// Every run of one kind. Whoever carries nothing has the bare walk only.
    fn runs(&mut self, kind: Kind, ranges: &mut Vec<Range<u32>>) {
        let first = self.vertices.len() as u32;
        self.dress(kind, &Arms::Swing);
        let bare = self.vertices.len() as u32;
        ranges.push(first..bare);
        if !kind.carries() {
            ranges.resize(ranges.len() + Load::worn() - 1, bare..bare);
            return;
        }
        for (_, recipe) in VILLAGERS.recipes() {
            // A swinging load right after the bare walk reuses it as a prefix.
            let start = if recipe.arms == Arms::Swing && self.vertices.len() as u32 == bare {
                first
            } else {
                let start = self.vertices.len() as u32;
                self.dress(kind, &recipe.arms);
                start
            };
            self.pack(recipe);
            ranges.push(start..self.vertices.len() as u32);
        }
        for vehicle in VEHICLES.iter() {
            let start = self.vertices.len() as u32;
            self.dress(kind, &Arms::Hold(vehicle.hold.clone()));
            ranges.push(start..self.vertices.len() as u32);
        }
    }

    fn dress(&mut self, kind: Kind, arms: &Arms) {
        let [outfit, cap] = kind.clothes();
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
                Arms::Hold(hold) => self.parts(&kit.holds[hold], side),
                Arms::Swing => self.block(Socket::Sleeve(side), &kit.sleeve),
            }
        }
        self.parts(outfit, 1.);
        for side in [-1., 1.] {
            if *arms == Arms::Swing {
                self.block(Socket::Hand(side), &kit.hand);
            }
            self.block(Socket::Leg(side), &kit.leg);
        }
        self.parts(cap, 1.);
    }

    /// A body flat on its back, in metres: its head to -Z, on the ground.
    pub(super) fn lying(kind: Kind) -> Vec<BodyVertex> {
        let kit = &*VILLAGERS;
        let boot = Block {
            at: [0., -0.136, 0.],
            size: [0.23, 0.088, 2. * crate::motion::BOOT_HALF as f32],
            paint: Swatch::Leather,
            hangs: false,
        };
        let mut rig = Self::default();
        for side in [-1., 1.] {
            rig.block(Socket::Leg(side), &boot);
            rig.block(Socket::Leg(side), &kit.leg);
            rig.block(Socket::Sleeve(side), &kit.sleeve);
            rig.block(Socket::Hand(side), &kit.hand);
        }
        for parts in kind.clothes() {
            rig.parts(parts, 1.);
        }
        grounded(rig.vertices, true)
    }

    /// A load by itself on the ground, as it lies in a vehicle's bed.
    pub(super) fn dropped(recipe: &Recipe) -> Vec<BodyVertex> {
        let mut rig = Self::default();
        rig.parts(&recipe.parts, 1.);
        grounded(rig.vertices, recipe.lie)
    }

    fn pack(&mut self, recipe: &Recipe) {
        self.parts(&recipe.parts, 1.);
        self.parts(&VILLAGERS.harness, 1.);
    }
}

/// Recipes are authored on the carrier's body: scale them to it and, for a
/// lying load, tip it back. Returns its bounds and the middle of its bottom.
pub(super) fn fit_to_body(vertices: &mut [BodyVertex], lie: bool) -> ([Vec3; 2], Vec3) {
    let body = crate::traffic::BODY.as_vec3();
    let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for v in vertices {
        let p = Vec3::from(v.vertex.position) * body;
        let p = if lie { Vec3::new(p.x, p.z, -p.y) } else { p };
        (lo, hi) = (lo.min(p), hi.max(p));
        v.vertex.position = p.to_array();
    }
    let base = Vec3::new((lo.x + hi.x) * 0.5, lo.y, (lo.z + hi.z) * 0.5);
    ([lo, hi], base)
}

/// What was made to stand on a body as one still thing on the ground, laid on
/// its back or not, about its own middle.
fn grounded(mut vertices: Vec<BodyVertex>, lie: bool) -> Vec<BodyVertex> {
    let (_, base) = fit_to_body(&mut vertices, lie);
    for v in &mut vertices {
        v.vertex.position = (Vec3::from(v.vertex.position) - base).to_array();
        // Nothing of it swings, steps or hangs.
        (v.ankle, v.arm, v.hub) = (0., 0., [0.; 2]);
    }
    vertices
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
        // In the dark only the shape of a mark tells two kinds apart.
        let mut kit: serde_json::Value = serde_json::from_str(json).unwrap();
        kit["kinds"][1]["mark"]["corners"] = kit["kinds"][0]["mark"]["corners"].clone();
        assert!(VillagerKit::parse(&kit.to_string()).is_err());
        // Whoever adds a kind reads which one lacks something.
        let kind = kit["kinds"][1].as_object_mut().unwrap();
        kind.remove("mark");
        let e = VillagerKit::parse(&kit.to_string()).err().unwrap();
        assert!(e.contains("stranger"), "{e}");
        assert_eq!(Load::for_good("bread"), Load(2));
        assert_eq!(Load::for_good("cheese"), Load::UNKNOWN);
        // A second vehicle in data is towed on the road kind it names.
        use crate::{kit::vehicles::Vehicles, routes::Ribbon};
        let json = include_str!("../../../assets/vehicles.json");
        let mut list: serde_json::Value = serde_json::from_str(json).unwrap();
        list["barrow"] = list["hand cart"].clone();
        list["barrow"]["road"] = "native".into();
        let both = Vehicles::parse(&list.to_string()).unwrap();
        let on = |road| both.on(road).map(|(i, _)| i);
        assert_eq!(
            [Ribbon::Native, Ribbon::Cart, Ribbon::Graded].map(on),
            [Some(0), Some(1), None]
        );
        // A vehicle without parts, or a bed too short for a load, is refused.
        let mut bad = list.clone();
        bad["barrow"]["parts"] = serde_json::json!([]);
        assert!(Vehicles::parse(&bad.to_string()).is_err());
        list["barrow"]["bed"]["size"] = serde_json::json!([0.76, 0.9]);
        assert!(Vehicles::parse(&list.to_string()).is_err());
    }
}
