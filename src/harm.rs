//! What can be hurt and by how much. A body takes what its kind says and a
//! part what its material says, both in the kits. Only the harm done is ever
//! kept: whoever and whatever has none is whole.
use crate::{
    Kind,
    fingerprint::{Canonical, Section},
    people::PersonId,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

/// How much more someone or something takes, of what it took when whole.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct Condition {
    pub left: u32,
    pub of: u32,
}

impl Condition {
    pub(crate) fn after(harm: u32, takes: NonZeroU32) -> Self {
        let of = takes.get();
        Self {
            left: of.saturating_sub(harm),
            of,
        }
    }

    /// What was done to it.
    #[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
    pub(crate) fn harm(self) -> u32 {
        self.of - self.left
    }

    pub(crate) fn spent(self) -> bool {
        self.left == 0
    }

    /// The share of it that is gone, for whoever draws it.
    #[cfg(feature = "viewer")]
    pub(crate) fn worn(self) -> f32 {
        1. - self.left as f32 / self.of as f32
    }
}

/// Whom or what somebody strikes.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Person(PersonId),
    /// A part of a wall piece, a building or a prop, by the name `break` has
    /// for it.
    Part {
        site: String,
        part: String,
    },
    /// Whoever of these kinds they see for themselves, the nearest first. No
    /// blow has this for its target: it lands on somebody.
    Kinds(Vec<Kind>),
}

impl Canonical for Target {
    fn feed(&self, out: &mut Section) {
        match self {
            Self::Person(who) => {
                0u8.feed(out);
                who.feed(out);
            }
            Self::Part { site, part } => {
                1u8.feed(out);
                site.feed(out);
                part.feed(out);
            }
            Self::Kinds(kinds) => {
                2u8.feed(out);
                kinds.as_slice().feed(out);
            }
        }
    }
}

/// What a blow did besides the harm.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// It stands, or they do.
    Holds,
    /// Down by the same rules as a part broken by hand.
    Breaks,
    /// It can take no more, and comes down once nobody is under it.
    Gives,
    /// They fell, and lie there.
    Falls,
}

/// A blow that landed.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct Blow {
    pub tick: u64,
    pub by: PersonId,
    pub target: Target,
    pub harm: u32,
    /// What it left of them.
    pub condition: Condition,
    pub outcome: Outcome,
}

crate::state::state!(plain Blow, Condition, Target);
