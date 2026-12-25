//! What people and sites use up. A process waits for its inputs; a need does
//! not wait. On its tick it takes what its bin holds, and what lacks goes on
//! record with the order that should have brought it. Nothing is ordered here.
//!
//! A need is a person's: their kind says what, how much and how often, and the
//! place they live in serves it. What that place asks for is the sum of theirs.
//! A site that houses nobody can use something up by itself, as nobody in
//! particular would there.
#[cfg(feature = "viewer")]
use super::Station;
use super::{Candidate, MAX_BINS, MAX_FLOWS, Request, Supply, bin, production::Does};
use crate::{
    PersonId,
    script::UnmetNeed,
    traffic::{Agent, Traffic},
};
use arrayvec::ArrayVec;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

/// A good that a site uses up, or in a house everyone who lives there. The
/// first units go within one period, and a change of schedule does not start
/// that wait again.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Need {
    pub site: String,
    pub good: String,
    /// None in a house: each who lives there takes what their kind needs. Only
    /// in a plan that feeds people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Schedule>,
    /// The units it keeps there or on the way, and never less than it takes
    /// at once.
    #[serde(default, skip_serializing_if = "none")]
    pub keeps: u32,
}

fn none(units: &u32) -> bool {
    *units == 0
}

/// A good that is used up at a site, and how it fared there. One that ended
/// keeps its place and its counts.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Use {
    pub site: String,
    pub good: String,
    /// What was set here: for the site, or in a house for each who lives there.
    pub schedule: Option<Schedule>,
    /// Whether it is for the people of a house. Nobody else uses it up then,
    /// also once the house is gone or something else.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub homes: bool,
    /// Whether that goes for them, and not what their kind needs. It holds
    /// for whoever moves in, too.
    #[serde(skip)]
    pub(super) set: bool,
    /// The tick the next units are taken on, or 0 while none are.
    pub due: u64,
    /// How many times someone got all they take, and how many times not.
    pub met: u32,
    pub missed: u32,
    /// The units taken.
    pub used: u64,
    /// Whether it went short the last time.
    pub lacked: bool,
    /// The units a site asks to have there or on the way for its own use, or
    /// what it takes at once if that is more.
    #[serde(skip_serializing_if = "none")]
    pub(super) keeps: u32,
    #[serde(skip)]
    pub(in crate::traffic) bin: usize,
}

/// Whoever uses a good up, by a clock of their own. It goes with them
/// wherever they live. Nobody's place here is given to another.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Eater {
    /// None for a site that uses it up by itself.
    pub person: Option<PersonId>,
    pub good: String,
    /// Where it comes from, by its place among the uses. None: they have no
    /// home, and nothing serves them.
    pub at: Option<usize>,
    /// None while they need none.
    pub schedule: Option<Schedule>,
    /// The units asked for ahead.
    pub keeps: u32,
    pub due: u64,
    pub met: u32,
    pub missed: u32,
    /// The tick they went short on, until they get all they take.
    pub short: Option<u64>,
}

crate::state::state!(plain Schedule, Cause);
crate::state::state!(Use {
    kept: site, good, schedule, due, met, missed, used, lacked, bin, keeps = 0, homes = false,
        set = true;
    gone: since;
});
crate::state::state!(Eater {
    kept: person, good, at, schedule, keeps, due, met, missed, short;
});
crate::state::state!(Miss {
    kept: tick, bin, units, order, stopped, at, cause, by = None;
});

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
    /// Whoever needs it lives nowhere, so that nothing is brought for them.
    NoHome,
}

/// Units that somebody did not get. Sites and goods go by their bin.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Miss {
    pub tick: u64,
    /// Who, by their place among the eaters. Not known in an older save.
    pub by: Option<usize>,
    /// None for whoever has no home.
    pub bin: Option<usize>,
    pub units: u32,
    /// The order that brings the good there, as `bringing` picks it.
    pub order: Option<usize>,
    /// The order where the goods stood still, up the chain from there.
    pub stopped: Option<usize>,
    /// What they stood still for: which good, and where.
    pub at: Option<usize>,
    pub cause: Cause,
}

crate::fingerprint::record!(Schedule: units, ticks);
crate::fingerprint::record!(Use: site, good, schedule, homes, set, due, met, missed, used, lacked, bin, keeps);
crate::fingerprint::record!(Eater: person, good, at, schedule, keeps, due, met, missed, short);
crate::fingerprint::record!(Miss: tick, by, bin, units, order, stopped, at, cause);

impl crate::fingerprint::Canonical for Cause {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        let tag: u8 = match self {
            Self::NothingComing => 0,
            Self::NoCarrier => 1,
            Self::OnTheWay => 2,
            Self::Making => 3,
            Self::NoWorker => 4,
            Self::NoWay => 5,
            Self::NoHome => 6,
        };
        tag.feed(out);
    }
}

impl Schedule {
    fn check(self) -> Result<(), String> {
        if self.units == 0 || self.ticks == 0 {
            return Err("a need takes at least one unit, at least one tick apart".into());
        }
        Ok(())
    }
}

impl Eater {
    /// They take this from now on. A change of how often scales the wait they
    /// have left, so that no number of changes puts the next one off, and
    /// those of one house do not all come at once.
    fn follow(&mut self, tick: u64, to: Schedule) {
        if let Some(was) = self.schedule.filter(|was| was.ticks != to.ticks) {
            let left = u128::from(self.due.saturating_sub(tick));
            let left = left * u128::from(to.ticks) / u128::from(was.ticks);
            let left = u64::try_from(left).unwrap_or(u64::MAX).max(1);
            self.due = tick.saturating_add(left);
        }
        self.schedule = Some(to);
    }
}

/// What somebody is to take, or a site by itself.
struct Takes {
    person: Option<PersonId>,
    good: String,
    at: Option<usize>,
    schedule: Schedule,
    keeps: u32,
}

impl Request {
    /// Units ordered and not yet there.
    fn coming(&self) -> u32 {
        self.demand.units - self.delivered
    }
}

impl Candidate {
    /// Take what is due at this tick from what is there.
    pub(super) fn use_up(&mut self, tick: u64, board: &Supply) {
        if board.next_need != Some(tick) {
            return;
        }
        let due = board.eating().filter(|(eater, _)| eater.due == tick);
        for (schedule, bin) in due.filter_map(|(e, bin)| e.schedule.zip(bin)) {
            let n = schedule.units.min(self.free[bin]);
            self.free[bin] -= n;
            self.eaten[bin] += n;
            self.total -= n;
        }
    }
}

impl Supply {
    /// Set what a site uses up from this tick on, or end it. In a house it is
    /// what each who lives there takes. `houses` says whether a building
    /// houses people, or None if there is none. It may be a good that the
    /// plan did not name.
    pub(crate) fn set_need(
        &mut self,
        tick: u64,
        site: &str,
        good: &str,
        schedule: Option<Schedule>,
        houses: &dyn Fn(&str) -> Option<bool>,
        people: &[Agent],
    ) -> Result<(), String> {
        if let Some(schedule) = schedule {
            schedule.check()?;
        } else if !(self.needs.iter())
            .any(|n| n.site == site && n.good == good && self.eats(n).next().is_some())
        {
            return Err(format!("{site} does not use up {good}"));
        }
        let homes = houses(site);
        if homes.is_none() && schedule.is_some() {
            return Err(format!("no building at {site} to use up {good}"));
        }
        crate::validate_id(site)?;
        crate::validate_id(good)?;
        let at = self
            .row(site, good)
            .ok_or_else(|| format!("a delivery keeps count of at most {MAX_FLOWS} needs"))?;
        let row = &mut self.needs[at];
        (row.schedule, row.set) = (schedule, true);
        row.homes = homes.unwrap_or(row.homes);
        self.follow(tick, people);
        Ok(())
    }

    /// Take up a need of the plan. Who lives there is told once the delivery
    /// has its people.
    pub(super) fn plan_need(&mut self, need: Need, stands: bool) -> Result<(), String> {
        let Need {
            site,
            good,
            schedule,
            keeps,
        } = need;
        if schedule.is_none() && self.unfed.is_none() {
            return Err(format!("the need of {good} at {site} has no schedule"));
        }
        if schedule.is_some() {
            self.set_need(0, &site, &good, schedule, &|_| stands.then_some(false), &[])?;
        }
        let at = self.row(&site, &good).ok_or("too many needs")?;
        (self.needs[at].homes, self.needs[at].keeps) = (schedule.is_none(), keeps);
        self.follow(0, &[]);
        Ok(())
    }

    /// The place of a good used up at a site, a new one if there is none yet.
    /// None once there is no room.
    pub(super) fn row(&mut self, site: &str, good: &str) -> Option<usize> {
        let at = (self.needs.iter()).position(|n| n.site == site && n.good == good);
        if at.is_some() || self.needs.len() == MAX_FLOWS {
            return at;
        }
        self.needs.push(Use {
            site: site.into(),
            good: good.into(),
            schedule: None,
            homes: false,
            set: false,
            due: 0,
            met: 0,
            missed: 0,
            used: 0,
            lacked: false,
            keeps: 0,
            bin: bin(&mut self.stock, site, good),
        });
        Some(self.needs.len() - 1)
    }

    /// Everyone who takes something, each with the bin it comes from.
    pub(super) fn eating(&self) -> impl Iterator<Item = (&Eater, Option<usize>)> {
        let eats = self.eaters.iter().filter(|e| e.schedule.is_some());
        eats.map(|e| (e, e.at.map(|at| self.needs[at].bin)))
    }

    /// Those who use up this.
    pub(super) fn eats(&self, of: &Use) -> impl Iterator<Item = &Eater> {
        let bin = of.bin;
        (self.eating()).filter_map(move |(e, from)| (from == Some(bin)).then_some(e))
    }

    /// These are the houses. What was set at one is for its people. A plan by
    /// hand and an older save say of nobody that they eat by their kind:
    /// whoever lives somewhere is given nothing there.
    pub(in crate::traffic) fn house(&mut self, houses: impl Fn(&str) -> bool, people: &[Agent]) {
        self.unfed.get_or_insert_with(|| {
            let lives = |a: &Agent| Some((a.person.clone()?, a.home.clone()?));
            people.iter().filter_map(lives).collect()
        });
        for row in self.needs.iter_mut().filter(|row| !row.homes) {
            if houses(&row.site) {
                (row.homes, row.set) = (true, row.schedule.is_some());
            }
        }
        if let Some(site) = self.reopened.take().filter(|site| houses(site)) {
            self.drop_orders_for_nobody(&site, people);
        }
    }

    /// An order does not outlast the people it is for. It stays open for
    /// whoever lives there next.
    fn drop_orders_for_nobody(&mut self, site: &str, people: &[Agent]) {
        let lives = |a: &Agent| a.fallen.is_none() && a.home.as_deref() == Some(site);
        if people.iter().any(lives) {
            return;
        }
        for id in 0..self.requests.len() {
            if self.requests[id].demand.to == site && self.takes_more(id) {
                self.requests[id].drop_unclaimed();
            }
        }
    }

    /// Follow the people: everybody on their feet takes what their kind needs
    /// from where they live, or what was set there. Without crews nothing is
    /// brought to anyone, and nobody is counted.
    pub(in crate::traffic) fn follow(&mut self, tick: u64, people: &[Agent]) {
        let was = (self.eaters.clone(), self.needs.clone());
        let older = self.shared_out(people);
        let mut takes = Vec::new();
        for (at, row) in self.needs.iter().enumerate().filter(|(_, row)| !row.homes) {
            takes.extend(row.schedule.map(|schedule| Takes {
                person: None,
                good: row.good.clone(),
                at: Some(at),
                schedule,
                keeps: row.keeps.max(schedule.units),
            }));
        }
        let up = people.iter().filter(|a| a.fallen.is_none());
        let up: BTreeMap<_, _> = up.filter_map(|a| Some((a.person.as_ref()?, a))).collect();
        let brings = !self.choices.is_empty();
        for (person, a) in up.into_iter().filter(|_| brings) {
            let unfed = self.unfed.as_ref().and_then(|all| all.get(person));
            let unfed = unfed.is_some_and(|there| a.home.as_ref() == Some(there));
            let by_kind = a.kind.needs().iter().filter(|_| !unfed);
            let mut needs: BTreeMap<&str, (Option<Schedule>, u32)> = by_kind
                .map(|need| (&*need.good, (Some(need.schedule()), need.ahead.get())))
                .collect();
            let there = |n: &&Use| n.homes && n.set && Some(&n.site) == a.home.as_ref();
            let set: Vec<_> = (self.needs.iter().filter(there))
                .map(|n| (n.good.clone(), n.schedule))
                .collect();
            for (good, schedule) in &set {
                needs.entry(good).or_insert((None, 1)).0 = *schedule;
            }
            for (good, (schedule, ahead)) in needs {
                let Some(schedule) = schedule else { continue };
                let at = a.home.as_ref().and_then(|home| self.row(home, good));
                if let Some(at) = at {
                    self.needs[at].homes = true;
                }
                takes.push(Takes {
                    person: Some(person.clone()),
                    good: good.into(),
                    at,
                    schedule,
                    keeps: schedule.units.saturating_mul(ahead),
                });
            }
        }
        self.seat_eaters(tick, takes);
        // Whoever moved out left a house that has another use now, or none.
        let ate = |a: &&Agent| {
            let mut ate = was.0.iter().filter(|e| e.schedule.is_some());
            a.fallen.is_some() && ate.any(|e| e.person.is_some() && e.person == a.person)
        };
        for home in people.iter().filter(ate).filter_map(|a| a.home.as_ref()) {
            self.drop_orders_for_nobody(home, people);
        }
        for (at, due, ticks) in older {
            let theirs = (self.eaters.iter_mut()).filter(|e| e.at == Some(at));
            for (turn, eater) in (0..).zip(theirs) {
                eater.due = due.saturating_add(turn * ticks).max(tick + 1);
            }
        }
        // A load finds them as they were, and wakes nobody.
        if was != (self.eaters.clone(), self.needs.clone()) {
            self.plan_needs();
        }
    }

    /// In a save from before a need was a person's, a house used something up
    /// as one. Those who live there share it out: together they take as much
    /// as it did. Returns each such place with its clock.
    fn shared_out(&mut self, people: &[Agent]) -> Vec<(usize, u64, u64)> {
        let mut clocks = Vec::new();
        // A need that is new has no tick yet, and then come its eaters.
        let new = self.eaters.is_empty();
        let older = self.needs.iter_mut().enumerate();
        for (at, row) in older.filter(|(_, row)| new && row.due != 0) {
            let clock = row.schedule.map(|was| (at, row.due, was.ticks.into()));
            if row.homes {
                let lives = |a: &&Agent| a.fallen.is_none() && a.home.as_ref() == Some(&row.site);
                let n = people.iter().filter(lives).count() as u32;
                if let Some(schedule) = &mut row.schedule {
                    schedule.ticks = schedule.ticks.saturating_mul(n.max(1));
                }
                if n == 0 {
                    (row.schedule, row.set) = (None, false);
                }
            }
            clocks.extend(clock);
        }
        clocks
    }

    /// These are all who take something, and what. Whoever starts at a place
    /// with others takes turns with them, spread over the time each waits.
    fn seat_eaters(&mut self, tick: u64, takes: Vec<Takes>) {
        // Someone is known by who they are, and a site by its place.
        let own = |person: &Option<PersonId>, at| if person.is_none() { at } else { None };
        let mut known: BTreeMap<_, _> = (self.eaters.iter().enumerate())
            .map(|(id, e)| ((e.person.clone(), own(&e.person, e.at), e.good.clone()), id))
            .collect();
        let mut starts: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        for Takes {
            person,
            good,
            at,
            schedule,
            keeps,
        } in takes
        {
            let key = (person.clone(), own(&person, at), good.clone());
            let id = known.remove(&key).unwrap_or(self.eaters.len());
            if id == self.eaters.len() {
                self.eaters.push(Eater {
                    person,
                    good: good.clone(),
                    at,
                    schedule: None,
                    keeps,
                    due: 0,
                    met: 0,
                    missed: 0,
                    short: None,
                });
            }
            let eater = &mut self.eaters[id];
            if eater.schedule.is_none() {
                starts.entry((at, good)).or_default().push(id);
            }
            eater.follow(tick, schedule);
            (eater.at, eater.keeps) = (at, keeps);
        }
        for id in known.into_values() {
            let eater = &mut self.eaters[id];
            (eater.schedule, eater.keeps, eater.short) = (None, 0, None);
            // A site is known by its place.
            eater.at = own(&eater.person, eater.at);
        }
        for start in starts.into_values() {
            let all = start.len() as u64;
            for (turn, id) in (1..).zip(start) {
                let eater = &mut self.eaters[id];
                let ticks = u64::from(eater.schedule.expect("just set").ticks);
                eater.due = tick.saturating_add((ticks * turn / all).max(1));
            }
        }
    }

    /// Whatever a site used up by itself ends. An undo that gives it back later
    /// gives it back as it is now, whatever was so when the edit took it out.
    pub(super) fn end_needs(&mut self, site: &str, tick: u64, people: &[Agent]) {
        let ends = |n: &&mut Use| n.site == site && !n.homes && n.schedule.is_some();
        for need in self.needs.iter_mut().filter(ends) {
            for gone in &mut self.released {
                let mut kept = gone.needs.iter_mut().map(|(_, kept)| kept);
                if let Some(kept) = kept.find(|n| n.site == site && n.good == need.good) {
                    (*kept, gone.tick) = (need.clone(), tick);
                }
            }
            need.schedule = None;
        }
        self.follow(tick, people);
    }

    /// A site takes up what it used up by itself again as it was, `away`
    /// ticks later. People have their own clocks.
    pub(super) fn resume_needs(
        &mut self,
        needs: Vec<(usize, Use)>,
        tick: u64,
        away: u64,
        people: &[Agent],
    ) {
        let own = |(id, _): &(usize, Use)| !self.needs[*id].homes;
        let needs: Vec<_> = needs.into_iter().filter(own).collect();
        for (id, need) in &needs {
            let row = &mut self.needs[*id];
            (row.schedule, row.lacked) = (need.schedule, need.lacked);
        }
        self.follow(tick, people);
        for (id, need) in needs {
            let eater = self.eaters.iter_mut().find(|e| e.at == Some(id));
            if let Some(eater) = eater {
                eater.due = (need.due + away).max(tick + 1);
            }
        }
        self.plan_needs();
    }

    /// The needs are others than they were: so is what is asked for.
    fn plan_needs(&mut self) {
        self.wake = true;
        self.next_need = None;
        self.needs.iter_mut().for_each(|row| row.due = 0);
        for eater in self.eaters.iter().filter(|e| e.schedule.is_some()) {
            let due = eater.due;
            self.next_need = Some(self.next_need.map_or(due, |next| next.min(due)));
            if let Some(at) = eater.at {
                let row = &mut self.needs[at].due;
                *row = if *row == 0 { due } else { due.min(*row) };
            }
        }
        for row in &mut self.needs {
            row.lacked &= row.due != 0;
        }
    }

    /// Count what was `eaten` out of each bin, and keep each lack with what it
    /// waited for. Whoever comes first among the eaters took theirs first.
    pub(super) fn record_needs(
        &mut self,
        tick: u64,
        mut eaten: ArrayVec<u32, MAX_BINS>,
        people: &[Agent],
    ) {
        if self.next_need != Some(tick) {
            return;
        }
        for id in 0..self.eaters.len() {
            let eater = &mut self.eaters[id];
            let Some(schedule) = eater.schedule.filter(|_| eater.due == tick) else {
                continue;
            };
            let n = eater.at.map_or(0, |at| {
                let left = &mut eaten[self.needs[at].bin];
                let n = schedule.units.min(*left);
                *left -= n;
                n
            });
            let lacked = n != schedule.units;
            eater.due = tick.saturating_add(schedule.ticks.into());
            eater.short = lacked.then_some(tick);
            let count = |met: &mut u32, missed: &mut u32| {
                let count = if lacked { missed } else { met };
                *count = count.saturating_add(1);
            };
            count(&mut eater.met, &mut eater.missed);
            let bin = eater.at.map(|at| {
                let row = &mut self.needs[at];
                row.used += u64::from(n);
                row.lacked = lacked;
                count(&mut row.met, &mut row.missed);
                row.bin
            });
            if !lacked {
                continue;
            }
            let units = schedule.units - n;
            let miss = Miss {
                by: Some(id),
                ..match bin {
                    Some(bin) => self.trace(tick, bin, units, people),
                    None => Miss::homeless(tick, units),
                }
            };
            if self.misses.is_full() {
                self.misses.remove(0);
                self.misses_dropped += 1;
            }
            self.misses.push(miss);
        }
        self.plan_needs();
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
        let mut at = bin;
        let mut miss = Miss {
            tick,
            by: None,
            bin: Some(bin),
            units,
            order: self.bringing(bin),
            stopped: None,
            at: Some(at),
            cause: Cause::NothingComing,
        };
        // Each step goes over an order or a process, and a ring of them
        // brings nothing.
        for _ in 0..self.requests.len() + self.production.len() {
            let order = self.bringing(at);
            if let Some(order) = order.filter(|&i| self.requests[i].coming() != 0) {
                let r = &self.requests[order];
                miss.stopped = Some(order);
                if r.coming() > r.unclaimed {
                    miss.cause = Cause::OnTheWay;
                    return miss;
                }
                (at, miss.at) = (r.source, Some(r.source));
                if self.stock[r.source].units != 0 {
                    miss.cause = match r.route.barred {
                        true => Cause::NoWay,
                        false => Cause::NoCarrier,
                    };
                    return miss;
                }
                continue;
            }
            let makers = self.production.iter().filter(|p| p.output == at);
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
                Some(input) => (at, miss.at) = (input, Some(input)),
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

    /// The good that a lack is of.
    fn lacked_good(&self, m: &Miss) -> &str {
        let theirs = || m.by.map(|id| &*self.eaters[id].good);
        (m.bin.map(|bin| &*self.stock[bin].good))
            .or_else(theirs)
            .expect("somebody's or some site's")
    }

    fn unmet(&self, m: &Miss) -> UnmetNeed {
        UnmetNeed {
            tick: m.tick,
            person: m.by.and_then(|id| self.eaters[id].person.clone()),
            site: m.bin.map(|bin| self.stock[bin].site.clone()),
            good: self.lacked_good(m).into(),
            units: m.units,
            coming: m.bin.map_or(0, |bin| self.coming_to(bin)),
            request: m.order,
        }
    }
}

impl Miss {
    fn homeless(tick: u64, units: u32) -> Self {
        Self {
            tick,
            by: None,
            bin: None,
            units,
            order: None,
            stopped: None,
            at: None,
            cause: Cause::NoHome,
        }
    }
}

impl Traffic {
    pub(crate) fn set_need(
        &mut self,
        site: &str,
        good: &str,
        schedule: Option<Schedule>,
        houses: &dyn Fn(&str) -> Option<bool>,
    ) -> Result<(), String> {
        let tick = self.tick;
        let board = self.supply.as_mut().ok_or("start a supply trial first")?;
        board.set_need(tick, site, good, schedule, houses, &self.agents)
    }

    /// People came, went, fell or live elsewhere: so do their needs.
    pub(in crate::traffic) fn follow_needs(&mut self) {
        if let Some(board) = &mut self.supply {
            board.follow(self.tick, &self.agents);
        }
    }

    /// What somebody uses up, each with where it comes from.
    #[cfg(feature = "viewer")]
    pub(crate) fn needs_of(&self, person: &PersonId) -> impl Iterator<Item = &Eater> {
        let eaters = self.supply.iter().flat_map(|board| &board.eaters);
        eaters.filter(move |e| e.person.as_ref() == Some(person) && e.schedule.is_some())
    }

    /// What a script hears of the needs that went short on the last tick.
    pub(super) fn unmet(&self) -> impl Iterator<Item = UnmetNeed> {
        self.supply.iter().flat_map(|board| {
            let missed = board.missed(self.tick).iter();
            missed.map(|m| board.unmet(m))
        })
    }

    /// One need of each place as if it went short now, to try a script on.
    #[cfg(feature = "luau-dispatch")]
    pub(super) fn if_unmet(&self) -> impl Iterator<Item = UnmetNeed> {
        self.supply.iter().flat_map(move |board| {
            let mut tried = std::collections::BTreeSet::new();
            let eaters = board.eaters.iter().enumerate();
            eaters.filter_map(move |(id, e)| {
                let units = e.schedule?.units;
                let miss = match e.at {
                    _ if !tried.insert((e.at, &e.good)) => return None,
                    Some(at) => board.trace(self.tick, board.needs[at].bin, units, &self.agents),
                    None => Miss::homeless(self.tick, units),
                };
                Some(board.unmet(&Miss {
                    by: Some(id),
                    ..miss
                }))
            })
        })
    }
}

/// A lack in the custody trace: an order by its index in the plan, a place
/// by its name.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MissRow<'a> {
    pub tick: u64,
    /// Who lacked them. None for a site's own use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<&'a PersonId>,
    /// Where they live. None without a home.
    pub site: Option<&'a str>,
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
    pub cause_site: Option<&'a str>,
    /// The shut gate that leaves that order no way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shut_by: Option<&'a str>,
}

#[cfg(feature = "viewer")]
impl Traffic {
    /// A lack as it is once whoever brings the goods has no way on with them.
    pub(crate) fn stopped<'a>(&'a self, mut row: MissRow<'a>) -> MissRow<'a> {
        let Some((order, board)) = row.stopped.zip(self.supply.as_deref()) else {
            return row;
        };
        let stops = |a: &super::super::Agent| {
            let lane = a.lane.map(|lane| &self.lanes[lane]);
            lane.is_some_and(|l| {
                let brings = l.delivery.as_ref().is_some_and(|d| d.request == order);
                brings && !l.returning && l.stops(a)
            })
        };
        if row.cause == Cause::OnTheWay && self.agents.iter().any(stops) {
            row.cause = Cause::NoWay;
            row.cause_site = Some(&board.requests[order].demand.from);
        }
        row
    }
}

impl Supply {
    /// The latest misses, oldest first, and how many came before them.
    pub(crate) fn miss_rows(&self, limit: usize) -> (u64, Vec<MissRow<'_>>) {
        let skip = self.misses.len().saturating_sub(limit);
        let rows = self.misses[skip..].iter().map(|m| self.cited(m));
        (self.misses_dropped + skip as u64, rows.collect())
    }

    fn cited(&self, m: &Miss) -> MissRow<'_> {
        let good = self.lacked_good(m);
        MissRow {
            tick: m.tick,
            person: m.by.and_then(|id| self.eaters[id].person.as_ref()),
            site: m.bin.map(|bin| &*self.stock[bin].site),
            good,
            units: m.units,
            order: m.order,
            stopped: m.stopped,
            cause: m.cause,
            cause_good: m.at.map_or(good, |at| &self.stock[at].good),
            cause_site: m.at.map(|at| &*self.stock[at].site),
            shut_by: (m.stopped).and_then(|i| self.requests[i].shut_by.as_deref()),
        }
    }
}

/// What is used up at a site, as its card tells it.
#[cfg(feature = "viewer")]
pub(crate) struct Uses<'a> {
    pub need: &'a Use,
    /// How many people take it. None for the site's own use.
    pub people: Option<usize>,
    /// What each of them takes, if they all take the same.
    pub each: Option<Schedule>,
    /// What it asks to have there or on the way.
    pub asks: u32,
    /// The units there.
    pub units: u32,
    /// Whether it went short the last time and what lacked is still not there.
    pub short: bool,
}

#[cfg(feature = "viewer")]
impl Supply {
    /// What is taken there at once, the most of all who take any.
    fn at_once(&self, need: &Use) -> u32 {
        let takes = self.eats(need).filter_map(|e| e.schedule);
        takes.map(|s| s.units).max().unwrap_or(0)
    }

    /// What a need waits for at this tick, as if it went short now, and the
    /// units on order for it.
    pub(crate) fn lack(&self, t: &Traffic, need: &Use) -> (MissRow<'_>, u32) {
        let units = (self.at_once(need)).saturating_sub(self.stock[need.bin].units);
        let now = self.trace(t.tick, need.bin, units, &t.agents);
        (self.cited(&now), self.coming_to(need.bin))
    }

    /// Whoever has no house and went without the last time.
    pub(crate) fn unhoused(&self) -> impl Iterator<Item = &Eater> {
        let short = |(e, from): &(&Eater, Option<usize>)| from.is_none() && e.short.is_some();
        self.eating().filter(short).map(|(e, _)| e)
    }

    /// The needs that no open order brings anything for.
    pub(crate) fn unserved(&self) -> impl Iterator<Item = &Use> {
        let mut on = (self.needs.iter()).filter(|n| self.eats(n).next().is_some());
        std::iter::from_fn(move || on.find(|n| self.bringing(n.bin).is_none()))
    }

    /// The first order with units to come, and what those wait for. One for a
    /// site that uses the good up goes before any that feeds a process.
    pub(crate) fn waits(&self, t: &Traffic) -> Option<MissRow<'_>> {
        let open = (self.requests.iter()).filter(|r| !r.closed && r.coming() != 0);
        let r = open.min_by_key(|r| !self.used_up(r.target))?;
        Some(self.cited(&self.trace(t.tick, r.target, r.coming(), &t.agents)))
    }

    /// What the units still to come by an order wait for. None once all came.
    pub(crate) fn waits_for(&self, t: &Traffic, order: usize) -> Option<MissRow<'_>> {
        let r = &self.requests[order];
        (r.coming() != 0).then(|| self.cited(&self.trace(t.tick, r.target, r.coming(), &t.agents)))
    }

    /// What is used up at a site now.
    pub(crate) fn uses(&self, site: &str) -> impl Iterator<Item = Uses<'_>> {
        (self.needs.iter().filter(move |n| n.site == site)).filter_map(|need| {
            let first = self.eats(need).next()?.schedule;
            let units = self.stock[need.bin].units;
            Some(Uses {
                need,
                people: need.homes.then(|| self.eats(need).count()),
                each: first.filter(|_| self.eats(need).all(|e| e.schedule == first)),
                asks: self.eats(need).map(|e| e.keeps).sum(),
                units,
                short: need.lacked && units < self.at_once(need),
            })
        })
    }
}
