//! Whoever strikes, and whoever falls. An order to strike stands until it is
//! taken back: they walk to where they can reach the target, and a blow lands
//! every so many ticks while they do. What a blow does to the condition of
//! its target is for the valley to say, which has the land and the register.
use super::{
    Agent, SPEED, State, Traffic, TrafficStatus,
    haul::{Bound, Known, Loss, Now},
    priority,
    stand::Stand,
    walk::Phase,
};
use crate::{harm::Target, people::PersonId, state::state};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

/// How often someone out of reach looks where their target is going.
const LOOK: u64 = 15;
/// How long after one search for a way to a target the valley makes the next,
/// whoever it is for: a search can cost as much as many ticks.
const PAUSE: u64 = 30;
/// The first and the longest wait after a search that found no way. Room
/// comes free sooner, and is asked for as often as at first.
const RETRY: [u64; 2] = [60, 600];
/// How far apart the places are at which someone on the move could be met.
const MEET: f64 = 2.;
/// How many of those places in a row somebody may choose from.
const LINE: usize = 12;

/// The place on a part that blows land on, and what the part takes.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Hit {
    pub at: DVec3,
    #[serde(skip)]
    pub takes: NonZeroU32,
}

/// An order to strike, for as long as it stands.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Strike {
    pub target: Target,
    /// None for a person, who is where they are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) hit: Option<Hit>,
    /// When they may look for a way next, and how many times in a row there
    /// was none.
    pub(super) look: u64,
    pub(super) lost: u32,
    /// Why they only wait close by for now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) waits: Option<Wait>,
}

/// Why somebody who strikes has no place in reach of their target.
#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Wait {
    /// Others stand or walk wherever there is one.
    Room,
    /// No way leads to one.
    Way,
}

/// How far along somebody is who strikes, the furthest first.
#[cfg(feature = "viewer")]
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Closing {
    Strikes,
    Goes,
    /// They are to go on once their target comes out.
    Indoors,
    Waits(Wait),
}

/// How somebody lies who fell, in this delivery and after it. They are in
/// nobody's way.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fallen {
    pub at: DVec3,
    pub(super) facing: DVec3,
    /// What their clothes are picked by.
    pub(super) look: usize,
    /// The good they carried, which lies beside them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<String>,
    /// What the next delivery has to know of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) known: Option<Known>,
}

/// A blow on its way to its target, by the seat of whoever strikes.
#[derive(Clone, Debug)]
pub(crate) struct Swing {
    pub by: usize,
    pub target: Target,
    pub takes: Option<NonZeroU32>,
    pub force: u32,
}

/// What a tick left for the valley to do.
#[derive(Clone, Debug, Default)]
pub(super) struct Strikes {
    swings: Vec<Swing>,
    /// Whoever needs another way to their target the most.
    seeks: Option<usize>,
    /// When somebody last looked for one.
    pub(super) sought: u64,
}

state!(plain Wait, Fallen);
state!(Hit { kept: at, takes; });
state!(Strike { kept: target, hit, look, lost, waits; });
state!(Strikes { kept: sought; passing: swings, seeks; });

/// Whether somebody never struck.
pub(super) fn never(ready: &u64) -> bool {
    *ready == 0
}

impl Agent {
    /// Whether they strike or are on their way to it.
    pub(crate) fn strikes(&self) -> bool {
        self.strike.is_some()
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn strikes_at(&self) -> Option<&Target> {
        self.strike.as_ref().map(|s| &s.target)
    }
}

impl Fallen {
    pub(super) fn stand(&self) -> Stand {
        Stand::alone(self.at, self.facing, 0., None)
    }
}

impl Traffic {
    /// Where someone's body is, on their feet or not.
    pub(crate) fn body(&self, id: usize) -> Option<DVec3> {
        let a = &self.agents[id];
        a.at().or_else(|| Some(a.fallen.as_ref()?.at))
    }

    /// Where a target that can be struck is by now.
    fn aim(&self, target: &Target, hit: Option<Hit>) -> Option<DVec3> {
        match target {
            Target::Person(who) => self.agents[self.seat(who)?].at(),
            Target::Part { .. } => hit.map(|h| h.at),
        }
    }

    /// Refuse an order to strike that nothing can come of.
    pub(crate) fn may_strike(&self, id: usize, target: &Target) -> Result<(), String> {
        let a = &self.agents[id];
        if a.kind.strike().is_none() {
            return Err(format!("{} has nothing to strike with", a.who(id)));
        }
        if !a.off || self.builds_now(a) {
            return Err("Take them off the job first".into());
        }
        if let Target::Person(who) = target {
            let seat = self.seat(who).ok_or("They are not out here")?;
            if seat == id {
                return Err("Nobody strikes themselves".into());
            }
            if self.agents[seat].fallen.is_some() {
                return Err("They have fallen already".into());
            }
            if self.agents[seat].at().is_none() {
                return Err("They are indoors".into());
            }
        }
        Ok(())
    }

    /// Whether they reach this from where they are and stay there.
    pub(crate) fn in_reach(&self, id: usize, at: DVec3) -> bool {
        let a = &self.agents[id];
        let reach = a.kind.strike().map_or(0., |s| s.reach);
        !a.under_way() && a.at().is_some_and(|p| p.distance(at) <= reach)
    }

    /// Whether nobody and nothing keeps them busy: no work, no load to bring
    /// and no order to strike.
    pub(crate) fn at_ease(&self, seat: usize) -> bool {
        let a = &self.agents[seat];
        let load = self.in_hand(a).is_some() || self.hauls(seat).is_some();
        a.off && !a.strikes() && !self.builds_now(a) && !load
    }

    /// From now on they strike this.
    pub(crate) fn strike(&mut self, id: usize, target: Target, hit: Option<Hit>) {
        self.agents[id].strike = Some(Box::new(Strike {
            target,
            hit,
            look: self.tick + LOOK,
            lost: 0,
            waits: None,
        }));
        self.status = TrafficStatus::Running;
    }

    /// They strike no more. Whether they did.
    pub(crate) fn hold(&mut self, id: usize) -> bool {
        self.agents[id].strike.take().is_some()
    }

    /// Nobody strikes such a target any more.
    pub(crate) fn hold_all(&mut self, gone: impl Fn(&Target) -> bool) {
        for a in &mut self.agents {
            a.strike.take_if(|s| gone(&s.target));
        }
    }

    /// Where someone will be, from here on, with how far off that is.
    fn passes(&self, id: usize) -> Vec<(f64, DVec2)> {
        let a = &self.agents[id];
        let line: Vec<DVec2> = match (a.lane, &a.walk) {
            (_, Some(_)) => self.line_ahead(id).into_iter().map(|p| p.xz()).collect(),
            (Some(lane), None) => {
                let leg = self.lanes[lane].leg_for(a);
                let trip = &leg.forecast;
                let at = trip.goal(a.elapsed).min(trip.distance);
                let (from, to) = if a.withdrawn() {
                    (0., at)
                } else {
                    (at, trip.distance)
                };
                let mut line = leg.between_places(from, to);
                if a.withdrawn() {
                    line.reverse();
                }
                line.into_iter().map(|p| p.xz()).collect()
            }
            (None, None) => Vec::new(),
        };
        let mut places = Vec::new();
        let mut walked = 0.;
        for p in line.windows(2) {
            let length = p[0].distance(p[1]);
            let steps = (length / MEET).ceil().max(1.);
            places.extend((0..steps as usize).map(|i| {
                let t = i as f64 / steps;
                (walked + length * t, p[0].lerp(p[1], t))
            }));
            walked += length;
        }
        places.extend(line.last().map(|&p| (walked, p)));
        places
    }

    /// Where someone can meet a person: the first place where they are before
    /// them, as the crow flies and a little longer, and the next ones on from
    /// it for when others are there. Else where that person will stop, and
    /// the last places before it.
    pub(crate) fn meet(&self, id: usize, who: &PersonId) -> Option<Vec<DVec2>> {
        let seat = self.seat(who)?;
        let (here, there) = (self.agents[id].at()?.xz(), self.agents[seat].at()?.xz());
        let places = self.passes(seat);
        let early = |(far, p): &&(f64, DVec2)| here.distance(*p) * 1.25 + SPEED <= *far;
        let line = match places.iter().position(|p| early(&p)) {
            Some(first) => places[first..].iter().take(LINE).map(|p| p.1).collect(),
            // The end of it first.
            None => places.iter().rev().take(LINE).map(|p| p.1).collect(),
        };
        Some(if places.is_empty() { vec![there] } else { line })
    }

    /// Whether they get into reach of the target the way they go now.
    fn closes_in(&self, id: usize, strike: &Strike, at: DVec3) -> bool {
        let a = &self.agents[id];
        let (Some(walk), Some(kind)) = (&a.walk, a.kind.strike()) else {
            return false;
        };
        if walk.barred || !a.under_way() {
            return false;
        }
        let Some(stop) = walk.last_goal().spot() else {
            return false;
        };
        match &strike.target {
            Target::Part { .. } => true,
            Target::Person(who) => {
                let passes = self.seat(who).map(|seat| self.passes(seat));
                (passes.into_iter().flatten().map(|p| p.1).chain([at.xz()]))
                    .any(|p| p.distance(stop) <= kind.reach)
            }
        }
    }

    /// After everyone has moved: whose blow lands now, in the order of their
    /// seats, and who needs another way to do it.
    pub(super) fn swing(&mut self) {
        let mut found = Strikes {
            sought: self.strikes.sought,
            ..Default::default()
        };
        let mut seeks: Option<(u64, usize)> = None;
        for id in 0..self.agents.len() {
            let a = &self.agents[id];
            let (Some(strike), Some(kind), Some(from)) =
                (a.strike.as_deref(), a.kind.strike(), a.at())
            else {
                continue;
            };
            // Whoever is indoors is out of reach until they come out.
            let Some(at) = self.aim(&strike.target, strike.hit) else {
                continue;
            };
            if from.distance(at) <= kind.reach {
                if self.tick >= a.ready {
                    found.swings.push(Swing {
                        by: id,
                        target: strike.target.clone(),
                        takes: strike.hit.map(|h| h.takes),
                        force: kind.force.get(),
                    });
                    let ready = self.tick + u64::from(kind.ticks.get());
                    let a = &mut self.agents[id];
                    a.ready = ready;
                    let strike = a.strike.as_mut().expect("some");
                    (strike.lost, strike.waits) = (0, None);
                }
            } else if self.tick >= strike.look {
                if self.closes_in(id, strike, at) {
                    let look = self.tick + LOOK;
                    self.agents[id].strike.as_mut().expect("some").look = look;
                } else {
                    seeks = seeks
                        .min(Some((strike.look, id)))
                        .or(Some((strike.look, id)));
                }
            }
        }
        if self.tick >= found.sought + PAUSE {
            found.seeks = seeks.map(|(_, id)| id);
        }
        self.strikes = found;
    }

    /// Somebody else needs a way before whoever strikes.
    pub(super) fn asks_for_way(&mut self, seat: Option<usize>) {
        self.strikes.seeks = seat;
    }

    /// Whether the valley has to look at this tick before the next one.
    pub(super) fn struck(&self) -> bool {
        !self.strikes.swings.is_empty() || self.strikes.seeks.is_some()
    }

    /// The blows of the last tick, once.
    pub(crate) fn swings(&mut self) -> Vec<Swing> {
        std::mem::take(&mut self.strikes.swings)
    }

    /// Who is to look for a way to their target now, once.
    pub(crate) fn seeks(&mut self) -> Option<usize> {
        let who = self.strikes.seeks.take()?;
        self.strikes.sought = self.tick;
        Some(who)
    }

    /// They looked for a way to their target, and why they have to wait if
    /// they do.
    pub(crate) fn sought(&mut self, id: usize, waits: Option<Wait>) {
        let tick = self.tick;
        if let Some(strike) = &mut self.agents[id].strike {
            (strike.waits, strike.lost) = match waits {
                Some(Wait::Way) => (waits, strike.lost + 1),
                _ => (waits, 0),
            };
            strike.look = tick
                + match strike.lost {
                    0 if waits.is_none() => LOOK,
                    0 => RETRY[0],
                    n => (RETRY[0] << (n - 1).min(8)).min(RETRY[1]),
                };
        }
    }

    /// The land changed for somebody who found no way to their target. If it
    /// let them go on `again` into reach they have one, else they look for
    /// one now, unless they are still stopped.
    pub(super) fn opened(&mut self, id: usize, again: bool) {
        let a = &self.agents[id];
        let Some(strike) = (a.strike.as_deref()).filter(|s| s.waits == Some(Wait::Way)) else {
            return;
        };
        if a.walk.as_ref().is_some_and(|w| w.barred) {
            return;
        }
        let at = self.aim(&strike.target, strike.hit).filter(|_| again);
        if at.is_some_and(|at| self.closes_in(id, strike, at)) {
            self.sought(id, None);
        } else {
            let look = self.tick;
            self.agents[id].strike.as_mut().expect("some").look = look;
        }
    }

    /// Someone falls where they are. They leave the job, and a load they
    /// carry stays there: the unit is lost, and asked for once more.
    pub(crate) fn fall(&mut self, id: usize) {
        let at = self.body(id).expect("someone out of doors");
        let facing = (self.members().nth(id))
            .and_then(|(_, member, a)| self.stands(a, member))
            .map_or(DVec3::Z, |s| s.facing);
        let lane = self.agents[id].lane;
        let first = lane.map(|lane| {
            let crew = |a: &Agent| a.lane == Some(lane);
            self.agents.iter().position(crew).expect("their crew")
        });
        let (load, known) = self.let_fall(id, at).unzip();
        let a = &mut self.agents[id];
        a.fallen = Some(Box::new(Fallen {
            at,
            facing,
            look: a.look(id),
            load,
            known: known.flatten(),
        }));
        (a.off, a.strike, a.walk, a.moves) = (true, None, None, None);
        if let Some(person) = a.person.clone() {
            self.drop_work(&person);
        }
        self.follow_needs();
        let a = &mut self.agents[id];
        let on_trip = a.position.take().is_some();
        if let (Some(lane), Some(first), true) = (lane, first, on_trip) {
            let lane = &mut self.lanes[lane];
            let a = &mut self.agents[id];
            let board = self.supply.as_mut().expect("supply trial");
            let laden = lane.flow.cargo.is_some() && !lane.returning;
            (a.state, a.wait_ticks) = (State::Idle, 0);
            a.recall = None;
            if let Some(name) = a.level.take() {
                lane.level_names[id - first] = name;
            }
            if let Some(tail) = a.tail.take() {
                lane.tails[tail].remaining -= 1;
                lane.tails[tail].count -= 1;
            }
            lane.active -= 1;
            let mut rerouted = false;
            if laden {
                let request = lane.delivery.as_ref().expect("a load").request;
                let demand = &board.requests[request].demand;
                let good = demand.good.clone();
                let bound = Some(Bound {
                    from: demand.from.clone(),
                    to: demand.to.clone(),
                });
                let ticket = (self.custody.as_mut().expect("supply trial")).lose(self.tick, id);
                board.lose(Some(request));
                let fallen = a.fallen.as_mut().expect("they fell");
                fallen.load = Some(good.clone());
                fallen.known = a.person.clone().map(|load| Known {
                    load,
                    bound: bound.clone(),
                    at: None,
                });
                board.lost.push(Loss {
                    tick: self.tick,
                    ticket: Some(ticket),
                    good,
                    at,
                    by: a.person.clone(),
                    bound,
                    now: Now::Lies,
                    look: 0,
                    frees: false,
                });
                lane.manifest.as_mut().expect("a load").carried -= 1;
                if lane.active == 0 {
                    lane.tails.clear();
                    rerouted = lane.disband(self.tick);
                }
            }
            self.release_drained();
            if rerouted {
                self.districts.partition(&self.lanes);
            }
        }
        // Nobody waits for them to come by.
        for walk in self.agents.iter_mut().filter_map(|a| a.walk.as_mut()) {
            walk.waits_for.take_if(|who| *who == id);
        }
        if let Some(board) = &mut self.supply {
            board.wake = true;
            if board.right_of_way {
                priority::admit(&mut self.lanes, &self.agents, None);
            }
        }
        self.settle_roads();
        self.status = TrafficStatus::Running;
    }

    /// Somebody who fell in an earlier delivery lies where they did.
    pub(crate) fn lay(
        &mut self,
        (id, kind): (PersonId, crate::Kind),
        fallen: Fallen,
        called: Option<super::group::Called>,
    ) {
        let mut a = Agent::loose(kind, None);
        a.fallen = Some(Box::new(fallen));
        a.person = Some(id);
        a.called = called.map(Box::new);
        self.agents.push(a);
        self.recall_load(self.agents.len() - 1);
        self.recount();
    }

    /// The loads that fell, wherever they are by now.
    pub(crate) fn losses(&self) -> &[Loss] {
        self.supply.as_ref().map_or(&[], |board| &board.lost)
    }

    /// Where the blows on a part of this land, if somebody strikes it.
    #[cfg(feature = "viewer")]
    pub(crate) fn struck_at(&self, id: &str) -> Option<DVec3> {
        let strikes = self.agents.iter().filter_map(|a| a.strike.as_ref());
        let mut on =
            strikes.filter(|s| matches!(&s.target, Target::Part { site, .. } if site == id));
        on.find_map(|s| self.aim(&s.target, s.hit))
    }

    /// How far along with it somebody who strikes is.
    #[cfg(feature = "viewer")]
    pub(crate) fn closing(&self, id: usize) -> Closing {
        let a = &self.agents[id];
        let strike = a.strike.as_deref().expect("whoever strikes");
        let at = self.aim(&strike.target, strike.hit);
        let reach = a.kind.strike().map_or(0., |s| s.reach);
        match (at, strike.waits) {
            (None, _) => Closing::Indoors,
            (Some(p), _) if a.at().is_some_and(|q| p.distance(q) <= reach) => Closing::Strikes,
            (_, Some(waits)) => Closing::Waits(waits),
            _ => Closing::Goes,
        }
    }

    /// Everyone who stands in this area for as long as they like, and where.
    /// Whoever builds there stays at it.
    pub(crate) fn stand_under(&self, area: crate::spatial::Rect) -> Vec<(usize, DVec2)> {
        let still = |a: &Agent| (a.walk.as_ref()).is_some_and(|w| w.phase == Phase::Stands);
        (self.agents.iter().enumerate())
            .filter(|(_, a)| a.off && still(a) && !self.builds_now(a))
            .filter_map(|(id, a)| Some((id, a.at()?)))
            .map(|(id, p)| (id, p.xz()))
            .filter(|(_, p)| area.contains(*p))
            .collect()
    }

    /// Those of them who make room for somebody who strikes this: all but the
    /// target, whoever has theirs in reach, and a group, which holds there.
    pub(crate) fn idle_in(
        &self,
        area: crate::spatial::Rect,
        seat: usize,
        target: &Target,
    ) -> Vec<(usize, DVec2)> {
        let stays = |id: usize| {
            let a = &self.agents[id];
            let struck = matches!(target, Target::Person(who) if a.person.as_ref() == Some(who));
            let aim = |s: &Strike| self.aim(&s.target, s.hit);
            let strikes = a.strike.as_deref().and_then(aim);
            id == seat
                || struck
                || a.called.is_some()
                || strikes.is_some_and(|at| self.in_reach(id, at))
        };
        let mut idle = self.stand_under(area);
        idle.retain(|(id, _)| !stays(*id));
        idle
    }
}

/// What came of an order to strike.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"strike"}}}]))]
pub struct Order {
    pub tick: u64,
    /// None if they are to stop.
    pub target: Option<Target>,
    /// How they set out for it. None if they stay where they stand.
    pub sets_out: Option<super::walk::Outcome>,
    /// Why they only wait close by for now, if they do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits: Option<Wait>,
}

impl Traffic {
    /// Where someone out alone is to stop.
    pub(crate) fn stops_at(&self, id: usize) -> Option<DVec2> {
        self.agents[id].walk.as_ref()?.last_goal().spot()
    }

    /// Where on a part their blows are to land.
    pub(crate) fn hit(&mut self, id: usize, at: DVec3) {
        let strike = self.agents[id].strike.as_mut();
        if let Some(hit) = strike.and_then(|s| s.hit.as_mut()) {
            hit.at = at;
        }
    }
}
