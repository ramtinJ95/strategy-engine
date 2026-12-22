//! Yard dressing in assets/props.json: barrels, produce crates and
//! woodpiles set out beside buildings. Not sites: nothing is saved,
//! picked or routed around; `crate::dressing` derives every placement.
//!
//! Each prop is a shared part from assets/parts.json at a size, with the
//! paint for its placed slot, drawn as one instance of that part.
use super::Archetype;
use super::parts::{PartId, parts};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    part: String,
    size: [f32; 3],
    placed: [u8; 3],
}

/// A shared part at a size, with the paint for its placed slot.
#[derive(Debug)]
pub(crate) struct Prop {
    pub part: PartId,
    /// Width along the wall, height, depth away from it; metres.
    pub size: [f32; 3],
    pub placed: [u8; 3],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    props: BTreeMap<String, Item>,
    commons: Vec<String>,
    yards: BTreeMap<Archetype, Vec<Vec<String>>>,
}

pub(crate) struct DressingKit {
    pub props: BTreeMap<String, Prop>,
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
            let part = (parts().find(&item.part))
                .ok_or_else(|| format!("{name} uses an unknown part {}", item.part))?;
            if !item.size.iter().all(|s| *s > 0.) {
                return Err(format!("{name} needs a positive size"));
            }
            let (size, placed) = (item.size, item.placed);
            props.insert(name, Prop { part, size, placed });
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
            commons: source.commons,
            yards: source.yards,
        })
    }
}
