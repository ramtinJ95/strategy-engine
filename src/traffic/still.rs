//! Which places of work stand still on this tick, and for whom or what. It is
//! the answer that a building's card and pin go by, for all of them at once.
use super::{Traffic, supply::Does};
use crate::PersonId;
use schemars::JsonSchema;
use serde::Serialize;

/// Work that is asked for and does not go on.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Still {
    pub site: String,
    /// The good that is made there. None where a load waits for a carrier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub makes: Option<String>,
    pub why: Why,
    /// The good that is not there, or the one that nobody carries off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub good: Option<String>,
    /// Whom it waits for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub who: Vec<PersonId>,
    /// The part of its building that is down.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
}

/// The first of these that holds. Only for somebody else can a place be given
/// away that is left by who fell.
#[derive(Clone, Copy, Debug, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// A part of the building is down.
    Broken,
    /// Whoever has the work fell.
    Fell,
    /// Nobody has it.
    Nobody,
    /// They were called to a group.
    Called,
    /// They are off the job, or on the way back to it.
    Away,
    /// An input is missing.
    Lacks,
}

impl Traffic {
    pub(crate) fn still(&self) -> Vec<Still> {
        let Some(board) = &self.supply else {
            return Vec::new();
        };
        let makers = board.production.iter().filter_map(|job| {
            let (why, good, who) = match job.does(&board.stock, &self.agents) {
                Does::Lacks(bin) => (Why::Lacks, Some(board.stock[bin].good.clone()), Vec::new()),
                Does::WaitsForHands => {
                    let (why, who) = self.missing(&self.waits_for(job));
                    (why, None, who)
                }
                Does::Broken => (Why::Broken, None, Vec::new()),
                Does::Rests | Does::Starts | Does::Works => return None,
            };
            Some(Still {
                site: job.process.site.clone(),
                makes: Some(job.process.output.good.clone()),
                why,
                good,
                who,
                part: job.down.clone(),
            })
        });
        let mut all: Vec<_> = makers.collect();
        for (_, order, _, off) in self.unstaffed_orders() {
            let (why, who) = self.missing(&off);
            let row = Still {
                site: order.from.clone(),
                makes: None,
                why,
                good: Some(order.good.clone()),
                who,
                part: None,
            };
            // Two orders for one good wait for the same hands.
            if !all.contains(&row) {
                all.push(row);
            }
        }
        all.sort_by_key(|row| row.why);
        all
    }

    /// Why nobody at these seats works, and who they are.
    fn missing(&self, seats: &[usize]) -> (Why, Vec<PersonId>) {
        let why = |&seat: &usize| match &self.agents[seat] {
            a if a.fallen.is_some() => Why::Fell,
            a if a.person.is_none() => Why::Nobody,
            a if a.called.is_some() => Why::Called,
            _ => Why::Away,
        };
        let first = seats.iter().map(why).min().unwrap_or(Why::Nobody);
        let who = seats.iter().filter(|seat| why(seat) == first);
        let who = who.filter_map(|&seat| self.agents[seat].person.clone());
        (first, who.collect())
    }
}
