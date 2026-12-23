//! Yard dressing in assets/props.json: stalls, trade signs, barrels and
//! woodpiles set out beside buildings. `crate::dressing` derives where each
//! stands, so nothing of one is ever kept but its damage.
//!
//! Each prop is one recipe from assets/parts.json at a size, with the paint
//! for its placed slot, drawn as one instance while it is whole. Its named
//! parts say what holds each of them up, as those of a wall or a building do.
use super::Archetype;
use super::parts::{PartId, parts};
use crate::{
    barrier::{Rubble, check_rubble},
    support::{Parts, WALL},
};
use serde::Deserialize;
use std::{collections::BTreeMap, ops::Range, sync::LazyLock};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    name: String,
    part: String,
    size: [f32; 3],
    placed: [u8; 3],
    #[serde(default)]
    hangs: f32,
    parts: Parts,
}

/// A shared part at a size, with the paint for its placed slot.
#[derive(Debug)]
pub(crate) struct Prop {
    /// What a player calls it.
    #[cfg_attr(not(feature = "viewer"), expect(dead_code))]
    pub name: String,
    pub part: PartId,
    /// Width along the wall, height, depth away from it; metres.
    pub size: [f32; 3],
    pub placed: [u8; 3],
    /// How high its lowest point hangs over the ground, for one on a wall.
    pub hangs: f32,
    /// What holds up each of its parts.
    pub parts: Parts,
}

impl Prop {
    /// The runs of its recipe's shapes, by the part each belongs to.
    pub(crate) fn runs(&'static self) -> impl Iterator<Item = (&'static str, Range<usize>)> {
        let only = self.parts.names().find(|n| *n != WALL).unwrap_or_default();
        let runs = parts().runs(self.part).iter();
        runs.map(move |(of, run)| (of.as_deref().unwrap_or(only), run.clone()))
    }

    /// The heights it reaches from and to over the ground.
    pub(crate) fn span(&self) -> [f64; 2] {
        [self.hangs, self.hangs + self.size[1]].map(f64::from)
    }
}

/// One prop of the kit, by its place in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KitProp(u16);

impl KitProp {
    pub(crate) fn find(name: &str) -> Self {
        let place = DRESSING.props.keys().position(|n| n == name);
        Self(place.expect("a prop the kit names") as u16)
    }

    pub(crate) fn kit(self) -> &'static Prop {
        let mut props = DRESSING.props.values();
        props.nth(self.0.into()).expect("a prop of the kit")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    props: BTreeMap<String, Item>,
    rubble: BTreeMap<String, Rubble>,
    commons: Vec<String>,
    yards: BTreeMap<Archetype, Vec<Vec<String>>>,
}

pub(crate) struct DressingKit {
    pub props: BTreeMap<String, Prop>,
    /// What a broken part of any prop leaves on the ground.
    pub rubble: BTreeMap<String, Rubble>,
    /// Props set out on open ground at road junctions, one per junction,
    /// picked by its seed.
    pub commons: Vec<String>,
    /// Each group stands side by side along one wall; groups take
    /// different walls, in order, while there is room.
    pub yards: BTreeMap<Archetype, Vec<Vec<String>>>,
}

pub(crate) static DRESSING: LazyLock<DressingKit> = LazyLock::new(|| {
    DressingKit::parse(include_str!("../../assets/props.json"))
        .unwrap_or_else(|e| panic!("assets/props.json: {e}"))
});

impl DressingKit {
    pub(crate) fn parse(json: &str) -> Result<Self, String> {
        let source: Source = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let mut props = BTreeMap::new();
        for (name, item) in source.props {
            // It names a site beside its building's.
            crate::validate_id(&name).map_err(|e| format!("{name}: {e}"))?;
            let part = (parts().find(&item.part))
                .ok_or_else(|| format!("{name} uses an unknown part {}", item.part))?;
            if !item.size.iter().all(|s| *s > 0.) || !(0. ..=4.).contains(&item.hangs) {
                return Err(format!("{name} needs a positive size and a height to hang at"));
            }
            let held = item.parts.hung();
            let hung = held.names().any(|n| n == WALL);
            let only = held.names().find(|n| *n != WALL).unwrap_or_default();
            let runs = parts().runs(part).iter();
            let mut draws: Vec<&str> = runs.map(|(of, _)| of.as_deref().unwrap_or(only)).collect();
            draws.extend(hung.then_some(WALL));
            held.check(&draws).map_err(|e| format!("{name}: {e}"))?;
            check_rubble(&held, &source.rubble).map_err(|e| format!("{name}: {e}"))?;
            if hung != (item.hangs > 0.) {
                return Err(format!("{name} hangs if and only if it rests on a wall"));
            }
            let prop = Prop {
                name: item.name,
                part,
                size: item.size,
                placed: item.placed,
                hangs: item.hangs,
                parts: held,
            };
            props.insert(name, prop);
        }
        for groups in source.yards.values() {
            for name in groups.iter().flatten() {
                if !props.contains_key(name) {
                    return Err(format!("a yard lists an unknown prop {name}"));
                }
            }
        }
        if let Some(name) = source.commons.iter().find(|n| !props.contains_key(*n)) {
            return Err(format!("the commons list an unknown prop {name}"));
        }
        Ok(Self {
            props,
            rubble: source.rubble,
            commons: source.commons,
            yards: source.yards,
        })
    }
}
