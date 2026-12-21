//! The same recipe is rolled by resident ID on both sides of a stream seam.
//! A carried good is data: a list of parts and the arms that hold them.
use super::{Deserialize, LazyLock, Stream};
use std::collections::BTreeMap;

pub(crate) type Dye = [u8; 3];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VillagerKit {
    tunics: Vec<Dye>,
    caps: Vec<Dye>,
    pub sleeve: Block,
    pub hand: Block,
    pub grip: Vec<Part>,
    pub leg: Block,
    pub outfit: Vec<Part>,
    pub cap: Vec<Part>,
    pub harness: Vec<Part>,
    /// Keyed by good. Any other good shows the unknown load, never nothing.
    pub loads: BTreeMap<String, Recipe>,
    pub unknown: Recipe,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recipe {
    pub arms: Arms,
    pub parts: Vec<Part>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Arms {
    /// Free arms swing with the stride, as on an unladen walk.
    Swing,
    /// Both hands hold the straps (the kit's grip parts).
    Grip,
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Part {
    Block(Block),
    Turned(Turned),
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Block {
    pub at: [f64; 3],
    pub size: [f32; 3],
    pub paint: Swatch,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Turned {
    // Centre (x, height above ground, z), then two horizontal radii.
    pub rings: Vec<[f32; 5]>,
    pub paint: Swatch,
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
    VillagerKit::parse(include_str!("../../assets/villagers.json"))
        .unwrap_or_else(|e| panic!("assets/villagers.json: {e}"))
});

impl VillagerKit {
    pub(crate) fn parse(json: &str) -> Result<Self, String> {
        let kit: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        if kit.tunics.is_empty() || kit.caps.is_empty() {
            return Err("tunics and caps need at least one dye".into());
        }
        let lists = [
            ("grip", &kit.grip),
            ("outfit", &kit.outfit),
            ("cap", &kit.cap),
            ("harness", &kit.harness),
        ];
        let loads = kit.recipes().map(|(good, r)| (good, &r.parts));
        for (name, parts) in lists.into_iter().chain(loads) {
            if parts.is_empty() {
                return Err(format!("{name} has no parts"));
            }
            for part in parts {
                if let Part::Turned(t) = part
                    && t.rings.len() < 2
                {
                    return Err(format!(
                        "{name} has a turned part with fewer than two rings"
                    ));
                }
            }
        }
        Ok(kit)
    }

    /// The unknown load first, then every good in key order.
    pub(crate) fn recipes(&self) -> impl Iterator<Item = (&str, &Recipe)> {
        std::iter::once(("unknown", &self.unknown))
            .chain(self.loads.iter().map(|(good, r)| (good.as_str(), r)))
    }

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
