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
use glam::Vec2;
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

    /// How high it reaches over the ground. Nothing else stands under one
    /// that hangs: it needs that ground to fall on.
    pub(crate) fn top(&self) -> f64 {
        f64::from(self.hangs + self.size[1])
    }
}

/// One prop of the kit where it is set out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KitProp {
    /// Its place in the kit.
    place: u16,
    /// How far past its plot what falls of it may lie, in centimetres: along
    /// and across from its first corner, then the same from its last. Less
    /// than none keeps it off a part of the plot.
    room: [i8; 4],
}

impl KitProp {
    pub(crate) fn find(name: &str) -> Self {
        let place = DRESSING.props.keys().position(|n| n == name);
        Self {
            place: place.expect("a prop the kit names") as u16,
            room: [0; 4],
        }
    }

    pub(crate) fn with_room(self, room: [i8; 4]) -> Self {
        Self { room, ..self }
    }

    /// The ground it may fall on, about the middle of its plot.
    pub(crate) fn room(self) -> [Vec2; 2] {
        let [w, _, d] = self.kit().size;
        let half = Vec2::new(w, d) * 0.5;
        let [left, back, right, front] = self.room.map(|cm| f32::from(cm) * 0.01);
        [
            -half - Vec2::new(left, back),
            half + Vec2::new(right, front),
        ]
    }

    pub(crate) fn kit(self) -> &'static Prop {
        let mut props = DRESSING.props.values();
        props.nth(self.place.into()).expect("a prop of the kit")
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
            if name.contains('-') {
                return Err(format!("{name}: a hyphen numbers a prop of a yard"));
            }
            let part = (parts().find(&item.part))
                .ok_or_else(|| format!("{name} uses an unknown part {}", item.part))?;
            if !item.size.iter().all(|s| *s > 0.) || !(0. ..=4.).contains(&item.hangs) {
                return Err(format!(
                    "{name} needs a positive size and a height to hang at"
                ));
            }
            let held = item.parts.hung();
            let hung = held.names().any(|n| n == WALL);
            let only = held.names().find(|n| *n != WALL).unwrap_or_default();
            let runs = parts().runs(part).iter();
            let mut draws: Vec<&str> = runs.map(|(of, _)| of.as_deref().unwrap_or(only)).collect();
            draws.extend(hung.then_some(WALL));
            held.check(&draws).map_err(|e| format!("{name}: {e}"))?;
            let mut goes = (parts().lights(part).iter()).filter_map(|l| l.of.as_deref());
            if let Some(of) = goes.find(|of| !held.names().any(|n| n == *of)) {
                return Err(format!("{name}: a light burns in an unknown part {of}"));
            }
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
