//! Somebody is given a job here: a place at a process, or a seat among the
//! carriers. The places stay as they are and people change them, so whoever
//! leaves one leaves it free, and it is short of a hand by the rule that
//! counts whoever is off the job. An order is given to a copy of the
//! delivery, and the copy is dropped on a refusal.
use super::{
    Agent, Denied, State, Traffic, TrafficStatus, priority, recall,
    walk::{Phase, Place, Walk, Ways},
};
use crate::{
    Kind,
    motion::End,
    people::{Job, PersonId},
    state::state,
};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::VecDeque;

/// How many of those who left a place are kept by name.
const HISTORY: usize = 256;

/// What the register knows of somebody.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub(crate) id: PersonId,
    pub(crate) kind: Kind,
    pub(crate) home: Option<String>,
}

/// Who is to have which job, and whoever has to leave it for them.
#[derive(Clone, Debug, PartialEq)]
pub struct Hire {
    pub(crate) who: Known,
    pub(crate) job: Job,
    pub(crate) instead_of: Option<Known>,
}

/// What came of an order to give somebody a job.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"employed"}}}]))]
pub struct Employed {
    pub tick: u64,
    pub site: String,
    /// The good they make there. None for a carrier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub makes: Option<String>,
    /// The work they left, which is free now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
    /// Who had the place before them, if somebody did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instead_of: Option<PersonId>,
    /// They finish the trip they are on first.
    pub home_first: bool,
}

/// A job somebody left, and what became of the load they had.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Left {
    pub site: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub makes: Option<String>,
    /// None if they were off the job already.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<recall::Outcome>,
}

/// Somebody left a place. What it did up to this tick was theirs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Handed {
    pub tick: u64,
    pub seat: usize,
    pub who: PersonId,
}

/// Who left which place, the latest last. Who had one before the last that
/// was dropped is not known any more.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Handovers {
    pub(super) kept: VecDeque<Handed>,
    pub(super) dropped: Option<u64>,
}

state!(Handed { kept: tick, seat, who; });
state!(Handovers { kept: kept, dropped; });

impl Handovers {
    pub(super) fn note(&mut self, handed: Handed) {
        if self.kept.len() == HISTORY {
            self.dropped = self.kept.pop_front().map(|old| old.tick);
        }
        self.kept.push_back(handed);
    }
}

/// One place at a job here.
#[cfg_attr(
    not(any(feature = "viewer", feature = "luau-dispatch")),
    allow(dead_code)
)]
pub(crate) struct Opening {
    pub job: Job,
    /// Nobody has it, and nobody comes to it.
    pub free: bool,
    /// Who has it. None if it is free, also of somebody who fell.
    pub holder: Option<PersonId>,
    /// Who comes to it once they are home from their trip.
    pub comer: Option<PersonId>,
    /// Whether its holder can be told to leave it for somebody else.
    pub yields: bool,
    /// Whether it is free once its holder is home from their trip.
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    pub leaves: bool,
}

impl Traffic {
    /// What the work at a seat is.
    pub(crate) fn job(&self, seat: usize) -> Option<Job> {
        Some(Job {
            site: self.lanes[self.agents[seat].lane?].flow.from.clone(),
            makes: (self.works_on(seat)).map(|job| job.process.output.good.clone()),
        })
    }

    /// Who comes to this seat as soon as they are home from a trip.
    pub(super) fn comer(&self, seat: usize) -> Option<usize> {
        self.agents.iter().position(|a| a.moves == Some(seat))
    }

    /// Why somebody follows no order until their trip is over: they are about
    /// to change jobs.
    pub(crate) fn changes_job(&self, seat: usize) -> Option<String> {
        let to = self.job(self.agents[seat].moves?)?.site;
        let who = self.agents[seat].who(seat);
        Some(format!(
            "{who} finishes a trip first, and then works at {to}"
        ))
    }

    /// Why somebody can neither leave their job nor get another now: which
    /// order they are under, and what frees them.
    pub(crate) fn held(&self, seat: usize) -> Option<String> {
        let a = &self.agents[seat];
        let who = a.who(seat);
        if let Some(called) = &a.called {
            let group = called.group;
            return Some(format!("{who} is of group {group}: stand it down first"));
        }
        if let Some(build) = self.builds_on(a.person.as_ref()?) {
            let order = &self.builds()[build].id;
            return Some(format!("{who} has {order} to do: cancel it first"));
        }
        self.changes_job(seat)
    }

    /// Why somebody cannot be given this job, whether or not it is free.
    pub(crate) fn bars(&self, who: &PersonId, kind: Kind, job: &Job) -> Option<String> {
        let (able, what) = match job.makes {
            Some(_) => (kind.works(), "work"),
            None => (kind.carries(), "carry"),
        };
        if !able {
            return Some(format!("{who} cannot {what}"));
        }
        let seat = self.seat(who)?;
        if self.agents[seat].fallen.is_some() {
            return Some(format!("{who} has fallen"));
        }
        let has = || format!("{who} has that job already");
        (self.held(seat)).or_else(|| (self.job(seat).as_ref() == Some(job)).then(has))
    }

    /// How many carriers a site is short of.
    #[cfg(feature = "viewer")]
    pub(crate) fn carriers_short(&self, site: &str) -> usize {
        let here = |a: &Agent| {
            a.lane
                .is_some_and(|lane| self.lanes[lane].flow.from == site)
        };
        (self.agents.iter().enumerate())
            .filter(|(seat, a)| here(a) && self.works_on(*seat).is_none() && self.free(*seat))
            .count()
    }

    /// Whether a place is nobody's, or of somebody who fell.
    fn free(&self, seat: usize) -> bool {
        let a = &self.agents[seat];
        (a.person.is_none() || a.fallen.is_some()) && self.comer(seat).is_none()
    }

    /// Why somebody cannot leave their place for another person, if so.
    fn stays_on(&self, seat: usize) -> Option<String> {
        let a = &self.agents[seat];
        let who = a.who(seat);
        if a.fallen.is_some() {
            None
        } else if let Some(why) = self.held(seat) {
            Some(why)
        } else if !a.off {
            Some(format!(
                "{who} is at work there: take them off the job first"
            ))
        } else if a.state != State::Idle {
            Some(format!("{who} is still on a trip"))
        } else {
            None
        }
    }

    /// Which place at a job is to be filled.
    fn place(&self, job: &Job, instead_of: Option<&PersonId>) -> Result<usize, String> {
        let seats: Vec<_> = (0..self.agents.len())
            .filter(|&seat| self.job(seat).as_ref() == Some(job))
            .collect();
        if seats.is_empty() {
            return Err(format!("no such work at {} in this delivery", job.site));
        }
        if let Some(who) = instead_of {
            let seat = (seats.into_iter())
                .find(|&seat| self.agents[seat].person.as_ref() == Some(who))
                .ok_or_else(|| format!("{who} does not work there"))?;
            return self.stays_on(seat).map_or(Ok(seat), Err);
        }
        (seats.iter().copied().find(|&seat| self.free(seat))).ok_or_else(|| {
            let who = |seat: &usize| self.agents[*seat].who(*seat);
            let off = seats.iter().find(|&&seat| self.stays_on(seat).is_none());
            let leaves = seats
                .iter()
                .find(|&&seat| self.agents[seat].moves.is_some());
            match (off, leaves) {
                (Some(seat), _) => format!(
                    "it is still the job of {}, who is off it: say that they lose it",
                    who(seat)
                ),
                (_, Some(seat)) => format!(
                    "{} has that place until their trip ends, and then it is free",
                    who(seat)
                ),
                _ => format!("every place at {} is taken", job.site),
            }
        })
    }

    /// Give somebody a job. They leave the one they have by the rules for
    /// whoever is taken off it, and walk to the new one from where they are.
    /// After a refusal the delivery is not to be used any more.
    pub(crate) fn employ(
        &mut self,
        order: &Hire,
        ways: &mut impl Ways,
    ) -> Result<Employed, Denied> {
        let Hire {
            who,
            job,
            instead_of,
        } = order;
        let board = self.supply.as_ref().ok_or("start a supply trial first")?;
        if !board.right_of_way {
            return Err("people do not give way to each other in this trial".into());
        }
        if self.distance.is_some() {
            return Err("nobody changes jobs while distance is tracked".into());
        }
        if let Some(why) = self.bars(&who.id, who.kind, job) {
            return Err(why.into());
        }
        let seat = self.seat(&who.id);
        let old = seat.and_then(|seat| self.job(seat));
        let place = self.place(job, instead_of.as_ref().map(|k| &k.id))?;
        let before = self.agents[place].person.clone();
        // What they built is over, and has no claim on them any more.
        self.drop_work(&who.id);
        ways.anew();
        self.displace(place, instead_of.as_ref(), ways)?;
        ways.anew();
        let mut outcome = None;
        match seat {
            None => {
                let home = (who.home.clone())
                    .ok_or_else(|| format!("{} has no house to come from", who.id))?;
                let walk = (home != job.site)
                    .then(|| self.between_doors(who.kind, place, [home, job.site.clone()], ways))
                    .transpose()?;
                let mut comes = Agent::loose(who.kind, walk);
                comes.person = Some(who.id.clone());
                self.sit(place, comes);
            }
            Some(seat) => {
                self.hold(seat);
                let lane = self.agents[seat].lane;
                if !self.agents[seat].off {
                    outcome = Some(if self.lanes[lane.expect("a crew")].stays() {
                        recall::Outcome::LeavesWork
                    } else {
                        self.duty(seat, false, ways)?.outcome
                    });
                    self.agents[seat].off = true;
                }
                self.set_off_for(seat, &job.site, ways)?;
                if lane.is_none() {
                    self.change(seat, place, self.tick);
                    self.take_away(seat);
                } else if self.agents[seat].state == State::Idle {
                    self.change(seat, place, self.tick);
                } else {
                    self.agents[seat].moves = Some(place);
                }
            }
        }
        self.places_changed();
        Ok(Employed {
            tick: self.tick,
            site: job.site.clone(),
            makes: job.makes.clone(),
            left: old.map(|Job { site, makes }| Left {
                site,
                makes,
                outcome,
            }),
            instead_of: before,
            home_first: seat.is_some() && self.comer(place).is_some(),
        })
    }

    /// Whoever is in this place leaves it for good, and is on no crew.
    fn displace(
        &mut self,
        seat: usize,
        known: Option<&Known>,
        ways: &mut impl Ways,
    ) -> Result<(), Denied> {
        if self.agents[seat].person.is_none() {
            return Ok(());
        }
        if self.agents.len() == super::MAX_AGENTS {
            return Err(super::loose::TOO_MANY.into());
        }
        let site = self.job(seat).expect("a place at a job").site;
        let mut gone = self.rise(seat, self.tick);
        if gone.fallen.is_none() {
            let home = known.and_then(|k| k.home.clone());
            let sent = gone.walk.as_ref().is_some_and(|w| w.to.is_some());
            let inside = match gone.walk.as_deref() {
                None => Some(site),
                Some(w) => match (w.position, w.here()) {
                    (None, End::Door(house)) => Some(house.clone()),
                    _ => None,
                },
            };
            match inside.filter(|_| !sent) {
                Some(house) if home.as_ref() == Some(&house) => return Ok(()),
                Some(house) => {
                    let goes = home.map(|home| {
                        self.between_doors(gone.kind, seat, [house.clone(), home], ways)
                    });
                    let walk = match goes {
                        Some(Ok(walk)) => walk,
                        _ => self.out_of_doors(gone.kind, seat, house, ways)?,
                    };
                    gone.walk = Some(Box::new(walk));
                    self.stand_loose(seat, gone);
                }
                None => {
                    let id = self.stand_loose(seat, gone);
                    if !sent {
                        let goes = home.map(|home| self.head_for(id, None, End::Door(home), ways));
                        if !matches!(goes, Some(Ok(()))) {
                            self.stop_short(id, ways);
                        }
                    }
                }
            }
            return Ok(());
        }
        self.stand_loose(seat, gone);
        Ok(())
    }

    /// Off to the door of their new work, unless they are behind it.
    fn set_off_for(&mut self, seat: usize, site: &str, ways: &mut impl Ways) -> Result<(), Denied> {
        let door = End::Door(site.into());
        let a = &self.agents[seat];
        let out = (a.walk.as_deref()).filter(|w| w.phase != Phase::Pending);
        let there = match out {
            Some(walk) => walk.position.is_none() && *walk.here() == door,
            None => (a.lane).is_some_and(|lane| self.lanes[lane].flow.from == site),
        };
        if there {
            self.agents[seat].walk = None;
            return Ok(());
        }
        self.head_for(seat, None, door, ways)
    }

    /// Someone comes out of a house and stays by its door.
    fn out_of_doors(
        &self,
        kind: Kind,
        id: usize,
        house: String,
        ways: &mut impl Ways,
    ) -> Result<Walk, Denied> {
        let to = Place::Site(house.clone());
        let goal = ways.stop(kind, &to, &self.claims(id))?;
        let ends = [End::Door(house), goal];
        let way = self.way_of(kind, id, [&ends[0], &ends[1]], ways)?;
        Ok(Walk {
            to: Some(to),
            ..Walk::new(Phase::Waits, ends, way, self.tick)
        })
    }

    /// Whoever has this seat gets up from it, as one who is on no crew.
    fn rise(&mut self, seat: usize, until: u64) -> Agent {
        let a = &mut self.agents[seat];
        debug_assert!(a.lane.is_none() || a.state == State::Idle);
        let mut gone = Agent {
            walk: a.walk.take(),
            person: a.person.take(),
            ready: std::mem::take(&mut a.ready),
            fallen: a.fallen.take(),
            called: a.called.take(),
            ..Agent::loose(std::mem::take(&mut a.kind), None)
        };
        (a.off, a.moves, a.strike) = (true, None, None);
        if let Some(walk) = &mut gone.walk
            && walk.phase == Phase::Pending
        {
            walk.phase = Phase::Waits;
        }
        if let (Some(_), Some(who)) = (a.lane, &gone.person) {
            self.handed.note(Handed {
                tick: until,
                seat,
                who: who.clone(),
            });
        }
        gone
    }

    fn sit(&mut self, seat: usize, comes: Agent) {
        let a = &mut self.agents[seat];
        debug_assert!(a.person.is_none() && a.state == State::Idle);
        (a.person, a.kind, a.walk) = (comes.person, comes.kind, comes.walk);
        (a.ready, a.off) = (comes.ready, false);
    }

    fn stand_loose(&mut self, seat: usize, gone: Agent) -> usize {
        let id = self.agents.len();
        self.agents.push(gone);
        self.follow(seat, id);
        self.recount();
        id
    }

    fn change(&mut self, from: usize, to: usize, until: u64) {
        let who = self.rise(from, until);
        self.sit(to, who);
        self.follow(from, to);
    }

    /// Whoever waits for someone waits for them in their new place.
    fn follow(&mut self, from: usize, to: usize) {
        for walk in self.agents.iter_mut().filter_map(|a| a.walk.as_mut()) {
            if walk.waits_for == Some(from) {
                walk.waits_for = Some(to);
            }
        }
    }

    fn places_changed(&mut self) {
        priority::admit(&mut self.lanes, &self.agents, None);
        self.settle_roads();
        self.supply.as_mut().expect("supply trial").wake = true;
        self.status = TrafficStatus::Running;
    }

    /// Whether what a save says of changes can be: everybody comes to a place
    /// at a job that is nobody's, and nobody else does.
    pub(super) fn changes_fit(&self) -> bool {
        let place = |seat: usize| self.agents.get(seat).filter(|a| a.lane.is_some());
        let mut to: Vec<_> = self.agents.iter().filter_map(|a| a.moves).collect();
        let vacant = |&seat: &usize| place(seat).is_some_and(|a| a.person.is_none());
        let moves = to.len();
        to.sort_unstable();
        to.dedup();
        to.len() == moves
            && to.iter().all(vacant)
            && self.handed.kept.len() <= HISTORY
            && (self.handed.kept.iter()).all(|h| h.tick <= self.tick && place(h.seat).is_some())
    }

    /// Before a tick: whoever is home from their last trip takes up the work
    /// they were given on it.
    pub(super) fn take_places(&mut self) {
        let mut any = false;
        for seat in 0..self.agents.len() {
            let a = &self.agents[seat];
            if a.state == State::Idle
                && let Some(to) = a.moves
            {
                self.change(seat, to, self.tick - 1);
                any = true;
            }
        }
        if any {
            self.places_changed();
        }
    }

    /// Who had a seat on a tick, if that is still known.
    pub(super) fn who_had(&self, seat: usize, tick: u64) -> Option<&PersonId> {
        if self.handed.dropped.is_some_and(|last| tick <= last) {
            return None;
        }
        let left = (self.handed.kept.iter()).find(|h| h.seat == seat && h.tick >= tick);
        left.map(|h| &h.who).or(self.agents[seat].person.as_ref())
    }

    /// Who left which work in this delivery, the latest first. Nobody is in
    /// it twice, nor whoever has that work again.
    #[cfg(feature = "viewer")]
    pub(crate) fn left_jobs(&self) -> Vec<(u64, PersonId, Job)> {
        let mut left: Vec<(u64, PersonId, Job)> = Vec::new();
        for h in self.handed.kept.iter().rev() {
            let job = self.job(h.seat).expect("a place at a job");
            let again = (self.seat(&h.who)).is_some_and(|now| self.job(now).as_ref() == Some(&job));
            if !again && !left.iter().any(|(_, who, _)| *who == h.who) {
                left.push((h.tick, h.who.clone(), job));
            }
        }
        left
    }

    /// Every place at a job here, in the order of the seats.
    pub(crate) fn openings(&self) -> Vec<Opening> {
        let mut comers = vec![None; self.agents.len()];
        for a in &self.agents {
            if let Some(to) = a.moves {
                comers[to].clone_from(&a.person);
            }
        }
        let one = |seat: usize| {
            let a = &self.agents[seat];
            let comer = comers[seat].take();
            let holder = a.person.clone().filter(|_| a.fallen.is_none());
            Some(Opening {
                job: self.job(seat)?,
                free: holder.is_none() && comer.is_none(),
                holder,
                comer,
                yields: a.person.is_some() && self.stays_on(seat).is_none(),
                leaves: a.moves.is_some(),
            })
        };
        (0..self.agents.len()).filter_map(one).collect()
    }

    /// The work somebody takes up once they are home.
    #[cfg(feature = "viewer")]
    pub(crate) fn next_job(&self, seat: usize) -> Option<Job> {
        self.job(self.agents[seat].moves?)
    }
}
