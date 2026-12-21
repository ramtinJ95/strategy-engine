//! The same recipe is rolled by resident ID on both sides of a stream seam.
use super::{Deserialize, LazyLock, Stream};

pub(crate) type Dye = [u8; 3];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VillagerKit {
    tunics: Vec<Dye>,
    caps: Vec<Dye>,
    pub sleeve: Block,
    pub hand: Block,
    pub grip: Vec<Block>,
    pub leg: Block,
    pub outfit: Vec<Block>,
    pub cap: Vec<Turned>,
    pub harness: Vec<Block>,
    pub grain: Sack,
    pub flour: Sack,
    pub basket: Vec<Turned>,
    pub timber: Vec<Block>,
    pub chest: Vec<Block>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Block {
    pub at: [f64; 3],
    pub size: [f32; 3],
    pub paint: Swatch,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Turned {
    // Centre (x, height above ground, z), then two horizontal radii.
    pub rings: Vec<[f32; 5]>,
    pub paint: Swatch,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sack {
    pub bag: Turned,
    pub knot: Block,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Swatch {
    Tunic,
    Cap,
    Leather,
    Linen,
    Plain(Dye),
    Wash(Dye),
    Timber(Dye),
    Oak(Dye),
}

pub(crate) static VILLAGERS: LazyLock<VillagerKit> = LazyLock::new(|| {
    let kit: VillagerKit = serde_json::from_str(include_str!("../../assets/villagers.json"))
        .expect("assets/villagers.json");
    assert!(!kit.tunics.is_empty() && !kit.caps.is_empty());
    kit
});

impl VillagerKit {
    // Two RGB555 dyes and a two-bit brim cut fit beside the foot contacts.
    pub(crate) fn roll_outfit(&self, id: usize) -> u32 {
        let mut roll = Stream::new(id as u32, 0);
        let mut pick = |dyes: &[Dye]| {
            let [r, g, b] = dyes[roll.pick(dyes.len() as u32) as usize].map(|c| u32::from(c) >> 3);
            r | g << 5 | b << 10
        };
        pick(&self.tunics) | pick(&self.caps) << 15 | roll.pick(4) << 30
    }
}
