//! Whoever strikes, and whoever falls. An order to strike stands until it is
//! taken back: they walk to where they can reach the target, and a blow lands
//! every so many ticks while they do. What a blow does to the condition of
//! its target is for the valley to say, which has the land and the register.
#[cfg(feature = "viewer")]
pub(crate) use super::survey::Closing;
use super::{
    Agent, SPEED, Traffic, TrafficStatus,
    haul::{Bound, Loss},
    priority,
    stand::Stand,
    walk::{Phase, Place, Ways},
};
pub use crate::people::Fallen;
use crate::{harm::Target, people::PersonId, state::state};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

const LOOK: u64 = 15;
const PAUSE: u64 = 30;
const RETRY: [u64; 2] = [60, 600];
const MEET: f64 = 2.;
const LINE: usize = 12;

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Hit {
    pub at: DVec3,
    #[serde(skip)]
    pub takes: NonZeroU32,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Default, Serialize)]
pub struct Prey {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) who: Option<Target>,
    /// True while chasing prey; ending the chase stops only chase walks, not prior orders.
    pub(super) chase: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) last: Option<[f64; 2]>,
}

impl Prey {
    fn none(&self) -> bool {
        self.who.is_none() && !self.chase
    }

    fn lost(&self) -> bool {
        self.who.is_none() && self.chase
    }

    fn stops(&self) -> bool {
        self.lost() && self.last.is_none()
    }
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Strike {
    pub target: Target,
    #[serde(skip_serializing_if = "Prey::none")]
    pub(crate) prey: Prey,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) hit: Option<Hit>,
    pub(super) look: u64,
    pub(super) lost: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) waits: Option<Wait>,
    /// Where somebody who strikes at sight was to be when told to: they go
    /// back there once whom they went for is down or out of sight.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) post: Option<Place>,
    /// What they struck at before they were sent at a part: once the part is
    /// down they strike at it again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) then: Option<Target>,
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

#[derive(Clone, Debug)]
pub(crate) struct Swing {
    pub by: usize,
    pub target: Target,
    pub takes: Option<NonZeroU32>,
    pub force: u32,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Strikes {
    swings: Vec<Swing>,
    seeks: Option<usize>,
    pub(super) sought: u64,
}

state!(plain Wait);
state!(Hit { kept: at, takes; });
state!(Prey { kept: who, chase, last = None; });
state!(Strike { kept: target, prey = Prey::default(), hit, look, lost, waits, post = None, then = None; });
state!(Strikes { kept: sought; passing: swings, seeks; });

pub(super) fn never(ready: &u64) -> bool {
    *ready == 0
}

/// How long until somebody looks again who found no way so many times in a row.
fn again(lost: u32) -> u64 {
    (RETRY[0] << (lost - 1).min(8)).min(RETRY[1])
}

impl Strike {
    #[cfg(feature = "viewer")]
    pub(crate) fn contact(&self) -> Option<DVec3> {
        self.hit.map(|hit| hit.at)
    }

    pub fn now(&self) -> Option<&Target> {
        match &self.target {
            Target::Kinds(_) => self.prey.who.as_ref(),
            target => Some(target),
        }
    }
}

impl Agent {
    pub(crate) fn seeks(&self) -> &[crate::Kind] {
        match self.strike.as_deref().map(|s| &s.target) {
            Some(Target::Kinds(kinds)) => kinds,
            _ => &[],
        }
    }

    pub(crate) fn strikes(&self) -> bool {
        self.strike.is_some()
    }
}

impl Fallen {
    pub(super) fn stand(&self) -> Stand {
        Stand::alone(self.at, self.facing, 0., None)
    }
}

impl Traffic {
    pub(crate) fn body(&self, id: usize) -> Option<DVec3> {
        let a = &self.agents[id];
        a.at().or_else(|| Some(a.fallen.as_ref()?.at))
    }

    pub(super) fn aim(&self, strike: &Strike) -> Option<DVec3> {
        match strike.now()? {
            Target::Person(who) => self.agents[self.seat(who)?].at(),
            Target::Part { .. } => strike.hit.map(|h| h.at),
            Target::Kinds(_) => None,
        }
    }

    /// Somebody who strikes at sight looked, and saw these, also whoever lies
    /// there. They keep to whom they go for while they see them on their feet,
    /// and else take the nearest.
    pub(crate) fn sees(&mut self, by: &PersonId, seen: &[(PersonId, [f64; 2])]) {
        let Some((id, from)) = (self.seat(by)).and_then(|id| Some((id, self.agents[id].at()?)))
        else {
            return;
        };
        let Some(strike) = &self.agents[id].strike else {
            return;
        };
        let kinds = self.agents[id].seeks();
        let stands = |who: &PersonId| {
            (self.seat(who).map(|seat| &self.agents[seat]))
                .is_some_and(|a| a.at().is_some() && kinds.contains(&a.kind))
        };
        let up = || seen.iter().filter(|(who, _)| stands(who));
        let is = |who: &PersonId| matches!(&strike.prey.who, Some(Target::Person(p)) if p == who);
        let far = |at: &[f64; 2]| from.xz().distance_squared(DVec2::from(*at));
        let kept = up().find(|(who, _)| is(who));
        let nearest = || up().min_by(|a, b| far(&a.1).total_cmp(&far(&b.1)));
        let (who, at) = kept.or_else(nearest).cloned().unzip();
        // Nobody walks on after one whom they see lie there.
        let lies = kept.is_none() && seen.iter().any(|(who, _)| is(who));
        let last = at.or(strike.prey.last.filter(|_| strike.prey.chase && !lies));
        let turns = kept.is_none() && (who.is_some() || strike.prey.who.is_some());
        let tick = self.tick;
        let strike = self.agents[id].strike.as_mut().expect("some");
        strike.prey.last = last;
        if turns {
            (strike.prey.who, strike.look) = (who.map(Target::Person), tick);
            (strike.lost, strike.waits) = (0, None);
        }
    }

    /// Whom somebody went for is no longer in the valley, so nothing names
    /// them. They go on to where they saw them, as after any other.
    pub(super) fn vanish(&mut self, who: &PersonId) {
        let is = |prey: &mut Target| matches!(prey, Target::Person(p) if p == who);
        for strike in self.agents.iter_mut().filter_map(|a| a.strike.as_mut()) {
            if strike.prey.who.take_if(is).is_some() {
                strike.look = self.tick;
            }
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
        if let Target::Kinds(kinds) = target
            && (kinds.is_empty() || !a.kind.sees())
        {
            return Err(format!("{} looks out for nobody", a.who(id)));
        }
        Ok(())
    }

    pub(crate) fn in_reach(&self, id: usize, at: DVec3) -> bool {
        let a = &self.agents[id];
        let reach = a.kind.strike().map_or(0., |s| s.reach);
        !a.under_way() && a.at().is_some_and(|p| p.distance(at) <= reach)
    }

    pub(crate) fn at_ease(&self, seat: usize) -> bool {
        let a = &self.agents[seat];
        let load = self.in_hand(a).is_some() || self.hauls(seat).is_some();
        a.off && !a.strikes() && !self.builds_now(a) && !load
    }

    pub(crate) fn strike(&mut self, id: usize, target: Target, hit: Option<Hit>) {
        let a = &self.agents[id];
        // Whoever strikes at sight keeps the place they were to be at.
        let post = (matches!(target, Target::Kinds(_)))
            .then(|| a.walk.as_ref()?.to.clone())
            .flatten();
        // A part is an errand within the order they had, which they keep.
        let then = match (&target, a.strike.as_deref()) {
            (Target::Part { .. }, Some(was)) => match &was.target {
                Target::Part { .. } => was.then.clone(),
                other => Some(other.clone()),
            },
            _ => None,
        };
        self.agents[id].strike = Some(Box::new(Strike {
            target,
            prey: Prey::default(),
            hit,
            look: self.tick + LOOK,
            lost: 0,
            waits: None,
            post,
            then,
        }));
        self.status = TrafficStatus::Running;
    }

    pub(crate) fn hold(&mut self, id: usize) -> bool {
        self.agents[id].strike.take().is_some()
    }

    /// Nobody strikes such a target any more. That a person fell whom they go
    /// for at sight they know only once they see it.
    /// Whoever was sent at a part that is gone goes back to what they struck
    /// at before, if anything.
    pub(crate) fn hold_all(&mut self, gone: impl Fn(&Target) -> bool) {
        for id in 0..self.agents.len() {
            let strike = &mut self.agents[id].strike;
            if let Some(s) = strike.as_mut() {
                s.then.take_if(|then| gone(then));
            }
            let ended = strike.take_if(|s| gone(&s.target));
            if let Some(then) = ended.and_then(|s| s.then) {
                self.strike(id, then, None);
            }
        }
    }

    /// Visit every 2D waypoint along `id`'s future path in order without allocating.
    /// Returns `true` if `visit` short-circuits by returning `true`.
    fn visit_future_points(&self, id: usize, mut visit: impl FnMut(DVec2) -> bool) -> bool {
        fn visit_leg(
            leg: &super::Leg,
            from: f64,
            to: f64,
            reverse: bool,
            visit: &mut impl FnMut(DVec2) -> bool,
        ) -> bool {
            if !reverse {
                if visit(leg.point(from).0.xz()) {
                    return true;
                }
                for (&at, &p) in leg.offsets.iter().zip(&leg.forecast.points) {
                    if from < at && at < to && visit(p.xz()) {
                        return true;
                    }
                }
                visit(leg.point(to).0.xz())
            } else {
                if visit(leg.point(to).0.xz()) {
                    return true;
                }
                for (&at, &p) in leg.offsets.iter().zip(&leg.forecast.points).rev() {
                    if from < at && at < to && visit(p.xz()) {
                        return true;
                    }
                }
                visit(leg.point(from).0.xz())
            }
        }
        let a = &self.agents[id];
        match (a.lane, a.walk.as_deref()) {
            (_, Some(_)) => self.visit_line_ahead(id, visit),
            (Some(lane), None) => {
                let leg = self.lanes[lane].leg_for(a);
                let trip = &leg.forecast;
                let at = trip.goal(a.elapsed).min(trip.distance);
                let (from, to) = if a.withdrawn() {
                    (0., at)
                } else {
                    (at, trip.distance)
                };
                visit_leg(leg, from, to, a.withdrawn(), &mut visit)
            }
            (None, None) => false,
        }
    }

    /// Where someone will be, from here on, with how far off that is.
    fn passes(&self, id: usize) -> Vec<(f64, DVec2)> {
        let mut places = Vec::new();
        let mut walked = 0.;
        let mut prev: Option<DVec2> = None;
        self.visit_future_points(id, |cur| {
            if let Some(p0) = prev {
                let length = p0.distance(cur);
                let steps = (length / MEET).ceil().max(1.);
                places.extend((0..steps as usize).map(|i| {
                    let t = i as f64 / steps;
                    (walked + length * t, p0.lerp(cur, t))
                }));
                walked += length;
            }
            prev = Some(cur);
            false
        });
        if let Some(last) = prev {
            places.push((walked, last));
        }
        places
    }

    /// Whether any 2 m sample point along `id`'s future path is within `reach` of `stop`.
    fn passes_within(&self, id: usize, stop: DVec2, reach: f64) -> bool {
        let mut prev: Option<DVec2> = None;
        let hit = self.visit_future_points(id, |cur| {
            if let Some(p0) = prev {
                let length = p0.distance(cur);
                let steps = (length / MEET).ceil().max(1.);
                for i in 0..steps as usize {
                    let t = i as f64 / steps;
                    if p0.lerp(cur, t).distance(stop) <= reach {
                        return true;
                    }
                }
            }
            prev = Some(cur);
            false
        });
        hit || prev.is_some_and(|last| last.distance(stop) <= reach)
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
        match strike.now() {
            None | Some(Target::Kinds(_)) => false,
            Some(Target::Part { .. }) => true,
            Some(Target::Person(who)) => {
                at.xz().distance(stop) <= kind.reach
                    || self
                        .seat(who)
                        .is_some_and(|seat| self.passes_within(seat, stop, kind.reach))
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
        let mut stops = None;
        for id in 0..self.agents.len() {
            let a = &self.agents[id];
            let (Some(strike), Some(kind), Some(from)) =
                (a.strike.as_deref(), a.kind.strike(), a.at())
            else {
                continue;
            };
            if strike.prey.lost() {
                let due = self.tick >= strike.look;
                if let Some(last) = strike.prey.last {
                    let goal = (a.walk.as_ref()).filter(|w| a.under_way() && !w.barred);
                    let stop = goal.and_then(|w| w.last_goal().spot());
                    if stop.is_some_and(|p| p.distance(last.into()) <= kind.reach) {
                        self.sought(id, true, None);
                    } else if due {
                        seeks = seeks
                            .min(Some((strike.look, id)))
                            .or(Some((strike.look, id)));
                    }
                } else if due && (strike.post.is_none() || !a.under_way()) {
                    // Whoever keeps a post looks where they saw them last first.
                    stops = stops.or(Some(id));
                }
                continue;
            }
            // Whoever is indoors is out of reach until they come out.
            let (Some(at), Some(target)) = (self.aim(strike), strike.now()) else {
                continue;
            };
            if from.distance(at) <= kind.reach {
                if self.tick >= a.ready {
                    found.swings.push(Swing {
                        by: id,
                        target: target.clone(),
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
        // To stop takes no search.
        let due = self.tick >= found.sought + PAUSE;
        found.seeks = stops.or(seeks.filter(|_| due).map(|(_, id)| id));
        self.strikes = found;
    }

    pub(super) fn asks_for_way(&mut self, seat: Option<usize>) {
        self.strikes.seeks = seat;
    }

    pub(super) fn struck(&self) -> bool {
        !self.strikes.swings.is_empty() || self.strikes.seeks.is_some()
    }

    pub(crate) fn swings(&mut self) -> Vec<Swing> {
        std::mem::take(&mut self.strikes.swings)
    }

    pub(crate) fn seeks(&mut self) -> Option<usize> {
        let who = self.strikes.seeks.take()?;
        let strike = self.agents[who].strike.as_ref();
        if strike.is_none_or(|s| !s.prey.stops()) {
            self.strikes.sought = self.tick;
        }
        Some(who)
    }

    /// Whoever lost whom they walked after and has nowhere to look for them
    /// goes back to their post, or without one stops where they are, or at
    /// the first place on from there with room to stand. Whether that was all
    /// they had to do.
    pub(crate) fn gives_up(&mut self, id: usize, ways: &mut impl Ways) -> bool {
        let strike = self.agents[id].strike.as_ref();
        if strike.is_none_or(|s| !s.prey.stops()) {
            return false;
        }
        let post = strike.and_then(|s| s.post.clone());
        let posted = post.is_some();
        let stops = match post {
            Some(post) => self.send(id, post, ways).is_ok(),
            None => !self.agents[id].under_way() || self.stop_here(id, ways),
        };
        let strike = self.agents[id].strike.as_mut().expect("some");
        strike.prey.chase = !stops;
        // Whoever finds no way back or no room there stands where they are,
        // so they look again less and less often.
        strike.lost = if posted && !stops { strike.lost + 1 } else { 0 };
        strike.look = self.tick
            + if strike.lost > 0 {
                again(strike.lost)
            } else {
                PAUSE
            };
        true
    }

    /// They looked for a way to their target, whether they set out on it, and
    /// why they have to wait if they do.
    pub(crate) fn sought(&mut self, id: usize, goes: bool, waits: Option<Wait>) {
        let tick = self.tick;
        if let Some(strike) = &mut self.agents[id].strike {
            // Who goes to where they saw them last has done with them, but
            // for going back to their post once there.
            if strike.prey.lost() {
                let back = !goes || strike.post.is_some();
                (strike.prey.last, strike.prey.chase, strike.look) = (None, back, tick);
                return;
            }
            strike.prey.chase |= goes && matches!(strike.target, Target::Kinds(_));
            (strike.waits, strike.lost) = match waits {
                Some(Wait::Way) => (waits, strike.lost + 1),
                _ => (waits, 0),
            };
            strike.look = tick
                + match strike.lost {
                    0 if waits.is_none() => LOOK,
                    0 => RETRY[0],
                    lost => again(lost),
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
        let at = self.aim(strike).filter(|_| again);
        if at.is_some_and(|at| self.closes_in(id, strike, at)) {
            self.sought(id, true, None);
        } else {
            let look = self.tick;
            self.agents[id].strike.as_mut().expect("some").look = look;
        }
    }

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
        let look = self.agents[id].look(id);
        let person = self.agents[id].person.clone();
        self.agents[id].mark_fallen(Fallen {
            at,
            facing,
            look,
            load: None,
            known: None,
        });
        self.let_fall(id, at);
        if let Some(person) = person {
            self.drop_work(&person);
        }
        self.follow_needs();
        let on_trip = self.agents[id].position.take().is_some();
        if let (Some(lane_id), Some(first), true) = (lane, first, on_trip) {
            let laden = self.lanes[lane_id].flow.cargo.is_some() && !self.lanes[lane_id].returning;
            if laden {
                let request = self.lanes[lane_id]
                    .delivery
                    .as_ref()
                    .expect("a load")
                    .request;
                let board = self.supply.as_mut().expect("supply trial");
                let demand = &board.requests[request].demand;
                let good = demand.good.clone();
                let bound = Bound {
                    from: demand.from.clone(),
                    to: demand.to.clone(),
                };
                let ticket = (self.custody.as_mut().expect("supply trial")).lose(self.tick, id);
                board.lose(Some(request));
                self.drop_crew_load(id, ticket, good, at, bound);
            }
            let rerouted =
                self.lanes[lane_id].leave_slot(id - first, &mut self.agents[id], laden, self.tick);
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

    pub(crate) fn losses(&self) -> &[Loss] {
        self.supply.as_ref().map_or(&[], |board| &board.lost)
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
            let strikes = a.strike.as_deref().and_then(|s| self.aim(s));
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
    pub(crate) fn stops_at(&self, id: usize) -> Option<DVec2> {
        self.agents[id].walk.as_ref()?.last_goal().spot()
    }

    pub(crate) fn hit(&mut self, id: usize, at: DVec3) {
        let strike = self.agents[id].strike.as_mut();
        if let Some(hit) = strike.and_then(|s| s.hit.as_mut()) {
            hit.at = at;
        }
    }
}
