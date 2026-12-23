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
    /// Arm poses that hold something: straps, or a cart's shafts.
    pub holds: BTreeMap<String, Vec<Part>>,
    pub leg: Block,
    pub outfit: Vec<Part>,
    pub cap: Vec<Part>,
    pub harness: Vec<Part>,
    /// Keyed by good. Any other good shows the unknown load, never nothing.
    pub loads: BTreeMap<String, Recipe>,
    pub unknown: Recipe,
    pub gaits: Gaits,
}

/// How people of this kit get about, by what they are out for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Gaits {
    /// Out alone with nothing to carry.
    pub alone: Gait,
    /// With their crew, and with a load or a cart.
    pub crew: Gait,
    pub laden: Gait,
}

/// What ground a body crosses, and at what price. A metre of road is 1.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Gait {
    /// The steepest open ground they take, as rise per metre.
    pub slope: f64,
    /// A metre of open ground. None: they keep to the roads.
    pub open: Option<f64>,
    /// A metre of steps on a road.
    pub steps: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recipe {
    pub arms: Arms,
    pub parts: Vec<Part>,
    /// In a cart bed the load rests on its back, along the bed.
    #[serde(default)]
    pub lie: bool,
}

/// "swing" for free arms that swing with the stride, otherwise a hold.
#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(from = "String")]
pub(crate) enum Arms {
    Swing,
    Hold(String),
}

impl From<String> for Arms {
    fn from(name: String) -> Self {
        if name == "swing" {
            Self::Swing
        } else {
            Self::Hold(name)
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Part {
    Block(Block),
    Turned(Turned),
    Beam(Beam),
    Wheel(Wheel),
}

/// A squared timber between two points, e.g. a shaft or a strut.
#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Beam {
    pub from: [f32; 3],
    pub to: [f32; 3],
    /// Width, then depth, across the beam.
    pub size: [f32; 2],
    pub paint: Swatch,
}

/// A spoked wheel turning about the X axis through `hub`. It rolls on
/// the ground, so its radius is the hub height.
#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Wheel {
    pub hub: [f32; 3],
    pub width: f32,
    pub rim: f32,
    pub spokes: u8,
    pub paint: Swatch,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Block {
    pub at: [f64; 3],
    pub size: [f32; 3],
    pub paint: Swatch,
    /// Cloth that hangs from its top edge, on a person, moves in the wind.
    #[serde(default)]
    pub hangs: bool,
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
        let Gaits { alone, crew, laden } = &kit.gaits;
        if [alone, crew, laden]
            .iter()
            .any(|g| g.slope < 0. || g.steps < 1. || g.open.is_some_and(|price| price < 1.))
        {
            return Err("no ground is cheaper than a road, and no slope below level".into());
        }
        // Lanes, carts and the right of way of a crew follow roads.
        if crew.open.or(laden.open).is_some() {
            return Err("a crew keeps to the roads".into());
        }
        let lists = [
            ("outfit", &kit.outfit),
            ("cap", &kit.cap),
            ("harness", &kit.harness),
        ];
        let holds = kit.holds.iter().map(|(name, parts)| (name.as_str(), parts));
        let loads = kit.recipes().map(|(good, r)| (good, &r.parts));
        for (name, parts) in lists.into_iter().chain(holds).chain(loads) {
            check_parts(name, parts)?;
        }
        for (good, recipe) in kit.recipes() {
            kit.check_arms(good, &recipe.arms)?;
        }
        Ok(kit)
    }

    pub(crate) fn check_arms(&self, user: &str, arms: &Arms) -> Result<(), String> {
        match arms {
            Arms::Hold(hold) if !self.holds.contains_key(hold) => {
                Err(format!("{user} uses an unknown hold {hold}"))
            }
            _ => Ok(()),
        }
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

/// Every list of parts must draw something, and every shape must close.
pub(crate) fn check_parts(name: &str, parts: &[Part]) -> Result<(), String> {
    if parts.is_empty() {
        return Err(format!("{name} has no parts"));
    }
    for part in parts {
        match part {
            Part::Turned(t) if t.rings.len() < 2 => {
                return Err(format!(
                    "{name} has a turned part with fewer than two rings"
                ));
            }
            Part::Wheel(w) if w.spokes < 3 || w.rim <= 0. || w.rim >= w.hub[1] => {
                return Err(format!(
                    "{name} has a wheel without spokes or a rim inside its hub"
                ));
            }
            _ => {}
        }
    }
    Ok(())
}
