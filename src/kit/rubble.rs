//! What the parts of a building or a barrier come down as, and what it
//! takes to put them up.
use crate::support::Parts;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a fallen part leaves on the ground, in metres. Its volume heaps up
/// over the piece's plot, against whatever still stands there, and a few
/// chunks roll up to `spread` metres off it.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rubble {
    /// How much harm a part of this takes before it breaks, on the scale of
    /// the force of a strike.
    pub takes: std::num::NonZeroU32,
    /// Length, height and depth of a common chunk.
    pub chunk: [f32; 3],
    /// The share of the fallen volume that lies there.
    pub bulk: f32,
    /// The most chunks one part leaves.
    pub most: u16,
    /// How high they pile up on the plot itself.
    pub height: f32,
    /// The width across the middle of the plot that stays open to a road:
    /// low scree at its edges and nothing on the track bodies take. Zero
    /// leaves no way across.
    pub way: f32,
    pub spread: f32,
    /// How far in the torn ends of a founded part reach, where it was bonded
    /// to its neighbours. Zero breaks clean.
    #[serde(default)]
    pub ragged: f32,
    /// What it takes to put up a part that falls as this, each good that it
    /// is made of. With no goods it takes only the work.
    pub costs: Takes,
}

/// The goods and the ticks of one person's work that something takes to stand.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Takes {
    pub goods: Vec<crate::traffic::Amount>,
    pub ticks: u32,
}

crate::state::state!(plain Takes);

impl Takes {
    pub(crate) fn add(&mut self, other: &Self) -> Result<(), String> {
        const MUCH: &str = "that is too much work for one order";
        for more in &other.goods {
            match self.goods.iter_mut().find(|a| a.good == more.good) {
                Some(a) => a.units = a.units.checked_add(more.units).ok_or(MUCH)?,
                None => self.goods.push(more.clone()),
            }
        }
        self.ticks = self.ticks.checked_add(other.ticks).ok_or(MUCH)?;
        Ok(())
    }

    /// Whether these are goods there are, and some work.
    pub(crate) fn check(&self) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for a in &self.goods {
            crate::roles::good(&a.good)?;
            if a.units == 0 || !seen.insert(&a.good) {
                return Err(format!("name {} once, with some units", a.good));
            }
        }
        if self.ticks == 0 {
            return Err("work takes at least one tick".into());
        }
        Ok(())
    }
}

pub(crate) fn check_rubble(parts: &Parts, rubble: &BTreeMap<String, Rubble>) -> Result<(), String> {
    let unknown = |n: &&str| parts.falls(n).is_some_and(|r| !rubble.contains_key(r));
    if let Some(name) = parts.names().find(unknown) {
        return Err(format!("part {name} falls as unknown rubble"));
    }
    for (name, r) in rubble {
        let sizes = r.chunk.iter().all(|m| (0.05..=2.).contains(m));
        let room = [r.bulk, r.height, r.way, r.spread, r.ragged]
            .iter()
            .all(|m| (0. ..=10.).contains(m));
        if !sizes || !room || r.most > 160 {
            return Err(format!("rubble {name} is out of range"));
        }
        (r.costs.check()).map_err(|e| format!("rubble {name}: {e}"))?;
    }
    Ok(())
}
