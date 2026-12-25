//! What sites use up. A process waits for its inputs; a need does not wait.
//! On its tick it takes what its bin holds, and what lacks goes on record
//! with the order that should have brought it. Nothing is ordered here.
use super::{Candidate, MAX_FLOWS, Request, Supply, bin, production::Does};
#[cfg(feature = "viewer")]
use super::{Station, Stock};
use crate::{
    script::UnmetNeed,
    traffic::{Agent, Traffic},
};
use arrayvec::ArrayVec;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The latest unmet needs a delivery keeps.
pub(crate) const MISSES: usize = 256;

/// So many units, every so many ticks.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    #[schemars(range(min = 1))]
    pub units: u32,
    #[schemars(range(min = 1))]
    pub ticks: u32,
}

/// A good that a site uses up. It takes the first units one period after it
/// is set, and a change of schedule does not start that wait again.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Need {
    pub site: String,
    pub good: String,
    pub schedule: Schedule,
    /// The units it keeps there or on the way, and never less than it takes
    /// at once.
    #[serde(default, skip_serializing_if = "none")]
    pub keeps: u32,
}

fn none(units: &u32) -> bool {
    *units == 0
}

/// A need under way. One that ended keeps its place and its counts.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Use {
    pub site: String,
    pub good: String,
    pub schedule: Option<Schedule>,
    /// The tick it takes the next units on, while it has a schedule.
    pub due: u64,
    /// How many times it got all it takes, and how many times it did not.
    pub met: u32,
    pub missed: u32,
    /// The units it took.
    pub used: u64,
    /// Whether it went short the last time.
    pub lacked: bool,
    /// The units it asks to have there or on the way, or what it takes at
    /// once if that is more.
    #[serde(skip_serializing_if = "none")]
    pub(super) keeps: u32,
    /// The tick it is counted from: when it last took any, or was set.
    #[serde(skip)]
    since: u64,
    #[serde(skip)]
    pub(in crate::traffic) bin: usize,
}

crate::state::state!(plain Schedule, Cause);
crate::state::state!(Use {
    kept: site, good, schedule, due, met, missed, used, lacked, since, bin, keeps = 0;
});
crate::state::state!(Miss { kept: tick, bin, units, order, stopped, at, cause; });

/// What a missing good was waiting for.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// No open order brings it and nothing makes it.
    NothingComing,
    /// It lies there and no carrier has taken it.
    NoCarrier,
    /// A carrier has it, or has set out for it.
    OnTheWay,
    /// It is being made there.
    Making,
    /// Everything to make it is there but whoever does it.
    NoWorker,
    /// It lies there and no way leads from there to where it is to go.
    NoWay,
}

/// Units that a need did not get. Sites and goods go by their bin.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Miss {
    pub tick: u64,
    pub bin: usize,
    pub units: u32,
    /// The order that brings the good there, as `bringing` picks it.
    pub order: Option<usize>,
    /// The order where the goods stood still, up the chain from there.
    pub stopped: Option<usize>,
    /// What they stood still for: which good, and where.
    pub at: usize,
    pub cause: Cause,
}

crate::fingerprint::record!(Schedule: units, ticks);
crate::fingerprint::record!(Use: site, good, schedule, due, met, missed, used, lacked, since, bin; skip keeps);
crate::fingerprint::record!(Miss: tick, bin, units, order, stopped, at, cause);

impl crate::fingerprint::Canonical for Cause {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        let tag: u8 = match self {
            Self::NothingComing => 0,
            Self::NoCarrier => 1,
            Self::OnTheWay => 2,
            Self::Making => 3,
            Self::NoWorker => 4,
            Self::NoWay => 5,
        };
        tag.feed(out);
    }
}

/// What each need that was due got, by its place.
pub(super) type Taken = ArrayVec<(usize, u32), MAX_FLOWS>;

impl Schedule {
    fn check(self) -> Result<(), String> {
        if self.units == 0 || self.ticks == 0 {
            return Err("a need takes at least one unit, at least one tick apart".into());
        }
        Ok(())
    }
}

#[cfg(feature = "viewer")]
impl Use {
    /// Whether it went short the last time and what it takes is still not
    /// there.
    fn short(&self, stock: &[Stock]) -> bool {
        self.lacked && (self.schedule).is_some_and(|s| stock[self.bin].units < s.units)
    }
}

impl Request {
    /// Units ordered and not yet there.
    fn coming(&self) -> u32 {
        self.demand.units - self.delivered
    }
}

impl Candidate {
    /// Take what is due at this tick from what is there.
    pub(super) fn use_up(&mut self, tick: u64, needs: &[Use]) {
        for (id, need) in needs.iter().enumerate() {
            if let Some(schedule) = need.schedule.filter(|_| need.due == tick) {
                let n = schedule.units.min(self.free[need.bin]);
                self.free[need.bin] -= n;
                self.total -= n;
                self.taken.push((id, n));
            }
        }
    }
}

impl Supply {
    /// Set what a site uses up from this tick on, or end it. Only a building
    /// that `stands` uses anything up. It may start to use a good that the
    /// plan did not name.
    pub(crate) fn set_need(
        &mut self,
        tick: u64,
        site: &str,
        good: &str,
        schedule: Option<Schedule>,
        stands: &dyn Fn(&str) -> bool,
    ) -> Result<(), String> {
        let place = (self.needs.iter()).position(|n| n.site == site && n.good == good);
        let Some(schedule) = schedule else {
            let place = place.filter(|&i| self.needs[i].schedule.is_some());
            let place = place.ok_or_else(|| format!("{site} does not use up {good}"))?;
            // It keeps its place, so that no number of ended needs is without
            // a bound.
            (self.needs[place].schedule, self.needs[place].lacked) = (None, false);
            self.plan_needs();
            return Ok(());
        };
        schedule.check()?;
        if !stands(site) {
            return Err(format!("no building at {site} to use up {good}"));
        }
        // A change counts on from the last time it took any, so that no
        // number of changes puts the next one off.
        let on = place.filter(|&i| self.needs[i].schedule.is_some());
        let since = on.map_or(tick, |i| self.needs[i].since);
        let due = since
            .checked_add(u64::from(schedule.ticks))
            .ok_or("the need would never be due")?
            .max(tick + 1);
        if let Some(place) = place {
            let need = &mut self.needs[place];
            need.lacked &= need.schedule.is_some();
            (need.schedule, need.since, need.due) = (Some(schedule), since, due);
        } else {
            if self.needs.len() == MAX_FLOWS {
                return Err(format!(
                    "a delivery keeps count of at most {MAX_FLOWS} needs"
                ));
            }
            crate::validate_id(site)?;
            crate::validate_id(good)?;
            self.needs.push(Use {
                site: site.into(),
                good: good.into(),
                schedule: Some(schedule),
                due,
                met: 0,
                missed: 0,
                used: 0,
                lacked: false,
                keeps: 0,
                since,
                bin: bin(&mut self.stock, site, good),
            });
        }
        self.plan_needs();
        Ok(())
    }

    /// End what a site uses up. An undo that gives it back later gives it back
    /// as it is now, whatever was so when the edit took it out.
    pub(super) fn end_needs(&mut self, site: &str, tick: u64) {
        let ends = |n: &&mut Use| n.site == site && n.schedule.is_some();
        for need in self.needs.iter_mut().filter(ends) {
            for gone in &mut self.released {
                let mut kept = gone.needs.iter_mut().map(|(_, kept)| kept);
                if let Some(kept) = kept.find(|n| n.site == site && n.good == need.good) {
                    (*kept, gone.tick) = (need.clone(), tick);
                }
            }
            need.schedule = None;
        }
        self.plan_needs();
    }

    /// Go on with an ended need where it stood: by the schedule it had, if an
    /// edit ended it, and due when it was, or at once if that is past.
    pub(super) fn resume_need(&mut self, place: usize, role: Schedule, tick: u64) {
        let mut kept = self.released.iter().rev().flat_map(|gone| &gone.needs);
        let had = kept.find(|(id, _)| *id == place);
        let had = had.and_then(|(_, need)| need.schedule);
        let need = &mut self.needs[place];
        need.schedule = had.or(Some(role));
        need.due = need.due.max(tick + 1);
        self.plan_needs();
    }

    /// Take up needs again at this tick as they were `since` then: each goes
    /// on with the wait it had left, and what was used up meanwhile stays
    /// counted.
    pub(super) fn resume_needs(&mut self, needs: Vec<(usize, Use)>, since: u64, tick: u64) {
        let away = tick - since;
        for (id, mut need) in needs {
            need.due = (need.due + away).max(tick + 1);
            need.since += away;
            let now = &self.needs[id];
            (need.met, need.missed, need.used) = (now.met, now.missed, now.used);
            self.needs[id] = need;
        }
        self.plan_needs();
    }

    /// The needs are others than they were: so is what is asked for.
    fn plan_needs(&mut self) {
        self.wake = true;
        let due = self.needs.iter().filter(|n| n.schedule.is_some());
        self.next_need = due.map(|n| n.due).min();
    }

    /// Count what was taken, and keep each lack with what it waited for.
    pub(super) fn record_needs(&mut self, tick: u64, taken: &Taken, people: &[Agent]) {
        for &(id, n) in taken {
            let need = &mut self.needs[id];
            let schedule = need.schedule.expect("a due need");
            need.since = tick;
            need.due = tick.saturating_add(u64::from(schedule.ticks));
            need.used += u64::from(n);
            need.lacked = n != schedule.units;
            if !need.lacked {
                need.met = need.met.saturating_add(1);
                continue;
            }
            need.missed = need.missed.saturating_add(1);
            let bin = need.bin;
            let miss = self.trace(tick, bin, schedule.units - n, people);
            if self.misses.is_full() {
                self.misses.remove(0);
                self.misses_dropped += 1;
            }
            self.misses.push(miss);
        }
        if !taken.is_empty() {
            self.plan_needs();
        }
    }

    /// The open order that brings goods to a bin: the first in the plan with a
    /// carrier on it, or else the first with units to come, or else the last.
    fn bringing(&self, bin: usize) -> Option<usize> {
        let open = |r: &Request| r.target == bin && !r.closed;
        let to = || (self.requests.iter().enumerate()).filter(|(_, r)| open(r));
        (to().find(|(_, r)| r.coming() > r.unclaimed))
            .or_else(|| to().find(|(_, r)| r.coming() != 0))
            .or_else(|| to().next_back())
            .map(|(i, _)| i)
    }

    /// Follow a lack from an empty bin to the one before it, up to where
    /// goods stand still. With no `people` named everyone counts as there.
    pub(super) fn trace(&self, tick: u64, bin: usize, units: u32, people: &[Agent]) -> Miss {
        let mut miss = Miss {
            tick,
            bin,
            units,
            order: self.bringing(bin),
            stopped: None,
            at: bin,
            cause: Cause::NothingComing,
        };
        // Each step goes over an order or a process, and a ring of them
        // brings nothing.
        for _ in 0..self.requests.len() + self.production.len() {
            let order = self.bringing(miss.at);
            if let Some(order) = order.filter(|&i| self.requests[i].coming() != 0) {
                let r = &self.requests[order];
                miss.stopped = Some(order);
                if r.coming() > r.unclaimed {
                    miss.cause = Cause::OnTheWay;
                    return miss;
                }
                miss.at = r.source;
                if self.stock[r.source].units != 0 {
                    miss.cause = match r.route.barred {
                        true => Cause::NoWay,
                        false => Cause::NoCarrier,
                    };
                    return miss;
                }
                continue;
            }
            let makers = self.production.iter().filter(|p| p.output == miss.at);
            let mut lacks = None;
            let mut waits = false;
            for maker in makers {
                match maker.does(&self.stock, people) {
                    Does::Works | Does::Starts => {
                        miss.cause = Cause::Making;
                        return miss;
                    }
                    Does::WaitsForHands => waits = true,
                    Does::Lacks(input) => lacks = lacks.or(Some(input)),
                    Does::Rests => {}
                }
            }
            match lacks.filter(|_| !waits) {
                Some(input) => miss.at = input,
                None => {
                    if waits {
                        miss.cause = Cause::NoWorker;
                    }
                    return miss;
                }
            }
        }
        miss
    }

    /// What a process lacks for its next batch, if none of it is coming.
    #[cfg(feature = "viewer")]
    pub(crate) fn runs_out_of<'a>(&self, tick: u64, job: &'a Station) -> Option<&'a super::Amount> {
        job.missing(&self.stock)?;
        let inputs = job.process.inputs.iter().zip(&job.inputs);
        let mut short = inputs.filter(|(item, bin)| self.stock[**bin].units < item.units);
        let dry = |bin, units| self.trace(tick, bin, units, &[]).cause == Cause::NothingComing;
        short
            .find(|(item, bin)| dry(**bin, item.units))
            .map(|(item, _)| item)
    }

    /// The needs that went short on this tick.
    fn missed(&self, tick: u64) -> &[Miss] {
        &self.misses[self.misses.partition_point(|m| m.tick < tick)..]
    }

    pub(super) fn missed_on(&self, tick: u64) -> bool {
        !self.missed(tick).is_empty()
    }

    /// Units ordered to a bin and not yet there.
    fn coming_to(&self, bin: usize) -> u32 {
        let to = self.requests.iter().filter(|r| r.target == bin);
        to.fold(0, |n, r| n.saturating_add(r.coming()))
    }

    fn unmet(&self, tick: u64, bin: usize, units: u32, request: Option<usize>) -> UnmetNeed {
        UnmetNeed {
            tick,
            site: self.stock[bin].site.clone(),
            good: self.stock[bin].good.clone(),
            units,
            coming: self.coming_to(bin),
            request,
        }
    }
}

impl Traffic {
    pub(crate) fn set_need(
        &mut self,
        site: &str,
        good: &str,
        schedule: Option<Schedule>,
        stands: &dyn Fn(&str) -> bool,
    ) -> Result<(), String> {
        let tick = self.tick;
        let board = self.supply.as_mut().ok_or("start a supply trial first")?;
        board.set_need(tick, site, good, schedule, stands)
    }

    /// What a script hears of the needs that went short on the last tick.
    pub(super) fn unmet(&self) -> impl Iterator<Item = UnmetNeed> {
        self.supply.iter().flat_map(|board| {
            let missed = board.missed(self.tick).iter();
            missed.map(|m| board.unmet(m.tick, m.bin, m.units, m.order))
        })
    }

    /// Each need as if it went short now, to try a script on.
    #[cfg(feature = "luau-dispatch")]
    pub(super) fn if_unmet(&self) -> impl Iterator<Item = UnmetNeed> {
        self.supply.iter().flat_map(|board| {
            (board.needs.iter()).filter_map(|n| {
                let units = n.schedule?.units;
                Some(board.unmet(self.tick, n.bin, units, board.bringing(n.bin)))
            })
        })
    }
}

/// A lack in the custody trace: an order by its index in the plan, a place
/// by its name.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MissRow<'a> {
    pub tick: u64,
    pub site: &'a str,
    pub good: &'a str,
    /// The units that lacked.
    pub units: u32,
    /// The order that should have brought them, if any does.
    pub order: Option<usize>,
    /// The order where goods stood still: that one, or one before it in the
    /// chain.
    pub stopped: Option<usize>,
    pub cause: Cause,
    /// What stood still or lacked there, and where.
    pub cause_good: &'a str,
    pub cause_site: &'a str,
}

impl Supply {
    /// The latest misses, oldest first, and how many came before them.
    pub(crate) fn miss_rows(&self, limit: usize) -> (u64, Vec<MissRow<'_>>) {
        let skip = self.misses.len().saturating_sub(limit);
        let rows = self.misses[skip..].iter().map(|m| self.row(m));
        (self.misses_dropped + skip as u64, rows.collect())
    }

    fn row(&self, m: &Miss) -> MissRow<'_> {
        MissRow {
            tick: m.tick,
            site: &self.stock[m.bin].site,
            good: &self.stock[m.bin].good,
            units: m.units,
            order: m.order,
            stopped: m.stopped,
            cause: m.cause,
            cause_good: &self.stock[m.at].good,
            cause_site: &self.stock[m.at].site,
        }
    }

    /// What a need waits for at this tick, as if it went short now, and the
    /// units on order for it.
    #[cfg(feature = "viewer")]
    pub(crate) fn lack(&self, t: &Traffic, need: &Use) -> (MissRow<'_>, u32) {
        let takes = need.schedule.map_or(0, |s| s.units);
        let units = takes.saturating_sub(self.stock[need.bin].units);
        let now = self.trace(t.tick, need.bin, units, &t.agents);
        (self.row(&now), self.coming_to(need.bin))
    }

    /// The needs that no open order brings anything for.
    #[cfg(feature = "viewer")]
    pub(crate) fn unserved(&self) -> impl Iterator<Item = &Use> {
        let mut on = self.needs.iter().filter(|n| n.schedule.is_some());
        std::iter::from_fn(move || on.find(|n| self.bringing(n.bin).is_none()))
    }

    /// The first order with units to come, and what those wait for. One for a
    /// site that uses the good up goes before any that feeds a process.
    #[cfg(feature = "viewer")]
    pub(crate) fn waits(&self, t: &Traffic) -> Option<MissRow<'_>> {
        let open = (self.requests.iter()).filter(|r| !r.closed && r.coming() != 0);
        let used = |bin| (self.needs.iter()).any(|n| n.bin == bin && n.schedule.is_some());
        let r = open.min_by_key(|r| !used(r.target))?;
        Some(self.row(&self.trace(t.tick, r.target, r.coming(), &t.agents)))
    }

    /// What the units still to come by an order wait for. None once all came.
    #[cfg(feature = "viewer")]
    pub(crate) fn waits_for(&self, t: &Traffic, order: usize) -> Option<MissRow<'_>> {
        let r = &self.requests[order];
        (r.coming() != 0).then(|| self.row(&self.trace(t.tick, r.target, r.coming(), &t.agents)))
    }

    /// What a site uses up, each with the units it has of it and whether it
    /// is short.
    #[cfg(feature = "viewer")]
    pub(crate) fn uses(&self, site: &str) -> impl Iterator<Item = (&Use, Schedule, u32, bool)> {
        (self.needs.iter().filter(move |n| n.site == site)).filter_map(|n| {
            let short = n.short(&self.stock);
            Some((n, n.schedule?, self.stock[n.bin].units, short))
        })
    }
}
