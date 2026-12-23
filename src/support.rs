//! What holds a part up, as data. A part stands while it is whole and
//! enough of the parts it rests on stand; everything it carried comes down
//! with it, by these links alone and never by nearness.
use schemars::JsonSchema;
use serde::Deserialize;
use std::collections::BTreeMap;

/// Parts of one piece at most: one bit each.
const MAX_PARTS: usize = u64::BITS as usize;

/// What the part of a prop rests on that hangs from the wall it is set out
/// at. The wall belongs to the building there, whose own kit holds it up.
pub(crate) const WALL: &str = "wall";

/// What a part falls as that leaves nothing behind, such as water. Nobody
/// breaks one by itself: it goes with what it rests on.
const NOTHING: &str = "nothing";

/// One part's place in the support graph, by the bits of its parents.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    /// Founded in the ground, whatever else it touches.
    pub root: bool,
    pub on: u64,
    /// How many of those must stand.
    pub needs: u32,
}

/// The parts that stand once those in `gone` are lost: grown from the
/// ground up, so parts that only hold up each other do not stand.
pub(crate) fn standing(links: &[Link], gone: u64) -> u64 {
    let mut up = 0u64;
    loop {
        let next = (links.iter().enumerate())
            .filter(|(i, link)| {
                gone & (1 << i) == 0 && (link.root || (up & link.on).count_ones() >= link.needs)
            })
            .fold(0, |mask, (i, _)| mask | 1 << i);
        if next == up {
            return up;
        }
        up = next;
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Part {
    /// What it rests on. A part on nothing is founded in the ground.
    #[serde(default)]
    on: Vec<String>,
    /// How many of them must stand; one unless given.
    needs: Option<u8>,
    /// The kit's rubble it comes down as, or `nothing`.
    falls: String,
    /// What a player calls it.
    name: String,
    /// Which end of the piece it is at, where both have one.
    #[serde(default)]
    end: Option<End>,
}

/// An end of a piece along its line, in the direction of its axis.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum End {
    First,
    Last,
}

/// The named parts of one piece of a kit. A part's name is its lasting
/// identity within the site that carries the piece.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub(crate) struct Parts(BTreeMap<String, Part>);

impl Parts {
    /// Take in the wall of another piece as one more thing to rest on, if a
    /// part does. It breaks when that wall does, and is never drawn.
    pub(crate) fn hung(mut self) -> Self {
        let from = self
            .0
            .values()
            .find(|part| part.on.iter().any(|on| on == WALL));
        if let Some(part) = from {
            let wall = Part {
                on: Vec::new(),
                needs: None,
                ..part.clone()
            };
            self.0.insert(WALL.into(), wall);
        }
        self
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// The rubble it comes down as, if it leaves any.
    pub(crate) fn falls(&self, name: &str) -> Option<&str> {
        Some(&*self.0[name].falls).filter(|falls| *falls != NOTHING)
    }

    /// Whether it stands on the ground by itself.
    pub(crate) fn founded(&self, name: &str) -> bool {
        self.0[name].on.is_empty()
    }

    /// The parts it rests on.
    #[cfg(test)]
    pub(crate) fn on(&self, name: &str) -> &[String] {
        &self.0[name].on
    }

    /// What a player calls a part, and the end it is at.
    #[cfg(feature = "viewer")]
    pub(crate) fn called(&self, name: &str) -> Option<(&str, Option<End>)> {
        self.0.get(name).map(|part| (part.name.as_str(), part.end))
    }

    fn bit(&self, name: &str) -> Option<u64> {
        let i = self.0.keys().position(|n| n == name)?;
        Some(1 << i)
    }

    fn links(&self) -> Vec<Link> {
        (self.0.values())
            .map(|part| Link {
                root: part.on.is_empty(),
                on: (part.on.iter()).fold(0, |mask, on| mask | self.bit(on).unwrap_or(0)),
                needs: part.needs.unwrap_or(1).into(),
            })
            .collect()
    }

    /// Whether `name` still stands once the `broken` parts are gone.
    pub(crate) fn stands(&self, name: &str, broken: &[String]) -> bool {
        let gone = broken.iter().filter_map(|n| self.bit(n)).sum();
        let up = standing(&self.links(), gone);
        self.bit(name).is_some_and(|bit| up & bit != 0)
    }

    /// Check the links against the parts the geometry `draws`.
    pub(crate) fn check(&self, draws: &[&str]) -> Result<(), String> {
        if self.0.len() > MAX_PARTS {
            return Err(format!("at most {MAX_PARTS} parts in one piece"));
        }
        for (name, part) in &self.0 {
            if !draws.contains(&name.as_str()) {
                return Err(format!("part {name} is never drawn"));
            }
            if let Some(on) = part.on.iter().find(|on| !self.0.contains_key(*on)) {
                return Err(format!("part {name} rests on unknown part {on}"));
            }
            if !self.stands(name, &[]) {
                return Err(format!("part {name} does not stand even when whole"));
            }
        }
        match draws.iter().find(|name| !self.0.contains_key(**name)) {
            Some(name) => Err(format!("drawn part {name} names no support")),
            None => Ok(()),
        }
    }
}
