//! A carrier taken off the job, at any point of a trip. Whoever carries a
//! load keeps it and brings it home: the source has it again at its own
//! door, never on the road. The rest of the crew goes on. A road carries one
//! file, so where others still come up behind, the carrier first walks on to
//! a spot with room beside the road and lets them by.
use super::{
    Agent, Denied, HEIGHT, LOADED_WIDTH, LOOK, Lane, Leg, SPEED, State, Traffic, TrafficStatus,
    custody, gap, priority,
    walk::{Ways, passes},
};
use crate::{Motion, MotionStatus, Route, motion::Between};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Standing to take the load over, before the first step out of the file.
const HANDOVER: u16 = 90;
/// From the middle of the road to where a file and its cart pass, at any
/// angle of the road: bodies keep apart along the map's axes.
pub(crate) const SIDESTEP: f64 = 1.25;
const CLEAR: u16 = HANDOVER + (SIDESTEP / SPEED * crate::TICK_HZ as f64) as u16 + 1;
/// How far apart the spots tried along the road are, in ticks of walking.
const TRY: usize = 15;
/// The most the ground may rise or fall on the way out of the file.
pub(crate) const STEP: f64 = 0.3;

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Recall {
    #[serde(flatten)]
    pub phase: Phase,
    /// They were the nth of the crew to leave the file, from 1. All there is
    /// to know of who has a vehicle: see `Member::shafts`.
    #[serde(skip)]
    pub(super) order: u16,
    /// How far they had come when they left the file.
    #[serde(skip)]
    pub(super) from: u64,
    /// Whether someone out alone still comes up behind them, or one of the
    /// crew is yet to clear the ground they come back over, by the tick.
    #[serde(skip)]
    pub(super) trailed: bool,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Phase {
    /// In the file still, as far as the spot with room.
    On { turn: u64, side: DVec3 },
    /// Out of the file, or stepping out of it or back onto the road.
    Aside { side: DVec3, stepped: u16 },
    /// Back the way they came.
    Home,
    /// Home, their load in the source. The crew's trip is not over.
    Back,
}

crate::state::state!(plain Phase);
crate::state::state!(Recall { kept: phase, order, from, trailed; });

/// What became of the work of a carrier who was taken off the job.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// They had no load. On the way home from a delivery they walk on.
    Unladen,
    /// Their work at a building waits for them.
    LeavesWork,
    /// The load set aside for them is free for another carrier.
    Unreserved,
    /// They bring the load back to where it came from.
    CarriesBack,
    /// Nowhere on the way is there room to turn back: they deliver this load.
    Delivers,
    BackToWork,
    /// Nothing holds them any more, and they go to their place.
    GoesHome,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"duty"}}}]))]
pub struct Duty {
    pub tick: u64,
    pub on: bool,
    pub outcome: Outcome,
    /// The ticket they held when asked.
    pub ticket: Option<custody::Ticket>,
}

/// Someone standing where they left the file, for whoever draws them and the
/// next in it.
#[derive(Clone, Copy)]
pub(super) struct Turn {
    /// How far along the leg.
    pub at: f64,
    pub side: DVec3,
    /// How far the load and the shafts have changed hands, and how far they
    /// have turned round, from 0 to 1.
    pub done: f64,
    pub swung: f64,
    /// Off the middle of the road.
    pub out: bool,
}

impl Recall {
    pub(super) fn new(phase: Phase) -> Box<Self> {
        Box::new(Self {
            phase,
            order: 0,
            from: 0,
            trailed: false,
        })
    }

    pub(super) fn side(&self) -> Option<DVec3> {
        match self.phase {
            Phase::On { side, .. } | Phase::Aside { side, .. } => Some(side),
            Phase::Home | Phase::Back => None,
        }
    }
}

impl Agent {
    /// Whether they no longer walk in the crew's file.
    pub(super) fn withdrawn(&self) -> bool {
        (self.recall.as_ref()).is_some_and(|r| !matches!(r.phase, Phase::On { .. }))
    }

    /// Whether they stand beside the file, or step out of it or back in.
    pub(super) fn turned_aside(&self) -> bool {
        (self.recall.as_ref()).is_some_and(|r| matches!(r.phase, Phase::Aside { .. }))
    }

    /// Where on the leg someone is who still walks it to its end: None for
    /// one still behind the door, who comes after everyone out on the road.
    fn coming(&self) -> Option<Option<u64>> {
        (matches!(self.state, State::Queued | State::Walking | State::Waiting) && !self.withdrawn())
            .then(|| self.position.map(|_| self.elapsed))
    }

    /// The last one of a crew still on the way out, if anyone withdraws.
    pub(super) fn last_coming(people: &[Self]) -> Option<Option<u64>> {
        if !people.iter().any(Self::withdrawn) {
            return None;
        }
        people.iter().filter_map(Self::coming).min()
    }

    /// Which one of their crew they were to leave the file, if they did.
    pub(super) fn left_as(&self) -> Option<u16> {
        (self.recall.as_ref().filter(|_| self.withdrawn())).map(|r| r.order)
    }

    /// Which one the next of this crew to leave the file will be.
    pub(super) fn next_to_leave(people: &[Self]) -> u16 {
        people.iter().filter_map(Self::left_as).max().unwrap_or(0) + 1
    }

    pub(super) fn turning(&self, leg: &Leg) -> Option<Turn> {
        let Phase::Aside { side, stepped } = self.recall.as_ref()?.phase else {
            return None;
        };
        Some(Turn {
            at: leg.forecast.goal(self.elapsed).min(leg.forecast.distance),
            side,
            done: f64::from(stepped) / f64::from(CLEAR),
            swung: (f64::from(stepped) / f64::from(HANDOVER)).min(1.),
            out: stepped > HANDOVER,
        })
    }

    /// Leave the file on reaching the spot to turn at, as the nth of the
    /// crew to do so. Whether they did.
    pub(super) fn step_out(&mut self, order: u16) -> bool {
        if let Some(recall) = self.recall.as_deref_mut()
            && let Phase::On { turn, side } = recall.phase
            && self.elapsed >= turn
        {
            recall.phase = Phase::Aside { side, stepped: 0 };
            recall.from = self.elapsed;
            recall.order = order;
            return true;
        }
        false
    }

    /// One tick of someone who has left the file. Whether they moved.
    pub(super) fn withdraw(
        &mut self,
        leg: &Leg,
        last: Option<Option<u64>>,
        occupied: impl Fn(DVec3) -> bool,
    ) -> bool {
        let recall = self.recall.as_deref_mut().expect("withdrawn");
        let behind = recall.trailed || last.is_some_and(|at| at < Some(self.elapsed));
        let next_to_road =
            matches!(recall.phase, Phase::Aside { stepped, .. } if stepped >= HANDOVER);
        let step = match recall.phase {
            Phase::Aside { side, stepped } => {
                let next = if stepped < HANDOVER || behind {
                    (stepped + 1).min(CLEAR)
                } else {
                    stepped - 1
                };
                if stepped == HANDOVER && !behind {
                    None
                } else {
                    let out = f64::from(next.saturating_sub(HANDOVER));
                    let road = leg.sample(self.elapsed).0;
                    // Not a weighted sum: that can wobble one ulp into the
                    // gap to whoever has closed up behind.
                    let at = road + (side - road) * (out / f64::from(CLEAR - HANDOVER));
                    let moved = next != stepped && !occupied(at);
                    if moved {
                        recall.phase = Phase::Aside {
                            side,
                            stepped: next,
                        };
                        self.position = Some(at);
                    }
                    Some(moved)
                }
            }
            Phase::Home => None,
            Phase::On { .. } | Phase::Back => unreachable!("in the file or home"),
        };
        if let Some(moved) = step {
            self.state = if moved && next_to_road {
                State::Walking
            } else {
                State::Waiting
            };
            return moved;
        }
        recall.phase = Phase::Home;
        let Some(elapsed) = self.elapsed.checked_sub(1) else {
            // In at the door. The board takes the load after this tick.
            self.position = None;
            return true;
        };
        let (at, next, _) = leg.sample(elapsed);
        if occupied(at) {
            self.state = State::Waiting;
            return false;
        }
        self.state = State::Walking;
        (self.elapsed, self.next, self.position) = (elapsed, next, Some(at));
        if leg.forecast.changes_level()
            && let Some(id) = leg.forecast.level_at(next, at)
            && let Some(level) = &mut self.level
        {
            id.clone_into(level);
        }
        true
    }
}

impl Leg {
    /// Whether someone at this place can always step out to `side` past the
    /// next one closed up behind, and back in past another closed up on the
    /// way home. On a slanted road or a bend one of the two sides leads
    /// towards them along the map's axes, and both would wait for good.
    pub(super) fn lets_out(&self, at: f64, side: DVec2) -> bool {
        const STEPS: usize = 10;
        let room = gap(self.forecast.size).x;
        let road = self.point(at).0.xz();
        let steps: [_; STEPS + 1] =
            std::array::from_fn(|i| road + (side - road) * (i as f64 / STEPS as f64));
        let apart = |p: DVec2, q: DVec2| (p - q).abs().max_element() >= room - 1e-9;
        // Where someone who comes up along the road has to stop for a person
        // standing at this step, if they have to.
        let stop = |step: usize, way: f64| {
            let mut last = None;
            for i in (-20..=60).rev() {
                let d = at + way * f64::from(i) * 0.05;
                if (0. ..=self.forecast.distance).contains(&d) {
                    let q = self.point(d).0.xz();
                    if !apart(steps[step], q) {
                        return last;
                    }
                    last = Some(q);
                }
            }
            None
        };
        (0..=STEPS).all(|i| {
            let clear = |q: Option<DVec2>, rest: &[DVec2]| {
                q.is_none_or(|q| rest.iter().all(|&p| apart(p, q)))
            };
            clear(stop(i, -1.), &steps[i..]) && clear(stop(i, 1.), &steps[..=i])
        })
    }
}

impl Lane {
    /// Whether one of the file, however far along, is where someone who let
    /// them by comes back onto the road. A way that turns back on itself
    /// there leads past them twice, and each would wait for the other.
    pub(super) fn keeps_out(&self, a: &Agent, people: &[Agent]) -> bool {
        let Some(Phase::Aside { side, .. }) = a.recall.as_ref().map(|r| &r.phase) else {
            return false;
        };
        let leg = self.leg_for(a);
        let back = [side.xz(), leg.sample(a.elapsed).0.xz()];
        let room = gap(leg.forecast.size).x;
        (people.iter().filter(|b| b.coming().is_some()))
            .filter_map(|b| b.position)
            .any(|at| passes(back, at.xz(), room))
    }

    /// The trip is over with nobody left on it. Whether the lane is routed
    /// another way now.
    pub(super) fn disband(&mut self, tick: u64) -> bool {
        self.delivery = None;
        self.manifest = None;
        (self.yield_to, self.yield_walker) = (None, None);
        self.held = false;
        // Sit out the dispatch caused by this release. Other crews
        // can claim the unit before this crew rejoins the pool.
        self.ready_at = tick + 1;
        if let Some(detour) = self.detour.take() {
            self.leg = detour.original;
            return true;
        }
        false
    }
}

/// Where someone in the middle of the road can stand beside it: the ground
/// there, if they can walk to it.
pub(crate) fn roadside<'a>(
    read: impl crate::motion::Reads<'a>,
    road: DVec3,
    side: DVec2,
) -> Option<DVec3> {
    let way = Route::Points(vec![road.xz().to_array(), side.to_array()]);
    let walk = Motion::forecast_on(read, way, SPEED, LOADED_WIDTH, HEIGHT, Between::Read).ok()?;
    let level = |p: DVec3| (p.y - road.y).abs() <= STEP;
    (matches!(walk.status, MotionStatus::Arrived) && walk.points.iter().all(|&p| level(p)))
        .then_some(walk.position)
}

impl Traffic {
    /// An order with stock to load that nobody at work takes from there, how
    /// much of it waits, and by seat whoever would take it but is off the job.
    pub(crate) fn unstaffed(&self) -> Option<(&super::Demand, u32, Vec<usize>)> {
        let first = self.unstaffed_orders().into_iter().next()?;
        Some((first.1, first.2, first.3))
    }

    /// The same for every such order, by its place in the plan.
    pub(super) fn unstaffed_orders(&self) -> Vec<(usize, &super::Demand, u32, Vec<usize>)> {
        let Some(board) = &self.supply else {
            return Vec::new();
        };
        let mut people = self.agents.as_slice();
        let crews: Vec<_> = (self.lanes.iter())
            .map(|l| l.hands(people.split_off(..usize::from(l.flow.count)).unwrap()))
            .collect();
        let waits = (board.requests.iter().enumerate()).filter_map(|(id, r)| {
            let units = r.unclaimed.min(board.stock[r.source].units);
            let served =
                || (board.choices.iter().zip(&crews)).any(|(c, &n)| n > 0 && c.contains(&id));
            (units > 0 && !served()).then(|| {
                let takes = |lane: usize| board.choices.get(lane).is_some_and(|c| c.contains(&id));
                let off = (self.agents.iter().enumerate())
                    .filter(|(_, a)| a.off && a.lane.is_some_and(takes));
                (id, &r.demand, units, off.map(|(seat, _)| seat).collect())
            })
        });
        waits.collect()
    }

    /// The units on the way, of one good or of all.
    #[cfg(feature = "viewer")]
    pub(crate) fn carried(&self, good: Option<&str>) -> u32 {
        let Some(board) = &self.supply else {
            return 0;
        };
        let of = |l: &&super::Lane| {
            let load = l.delivery.as_ref().map(|d| &board.requests[d.request]);
            good.is_none_or(|good| load.is_some_and(|r| r.demand.good == good))
        };
        let loads = self.lanes.iter().filter(of).flat_map(|l| &l.manifest);
        loads.map(|m| m.carried).sum()
    }

    /// Whether an order's goods lie ready and nobody at work takes from there.
    #[cfg(feature = "viewer")]
    pub(crate) fn nobody_takes(&self, request: usize) -> bool {
        (self.unstaffed_orders().iter()).any(|(id, ..)| *id == request)
    }

    /// Everyone a process waits for, by their seat.
    pub(crate) fn waits_for(&self, job: &super::Station) -> Vec<usize> {
        let does = (self.supply.as_ref()).map(|board| job.does(&board.stock, &self.agents));
        if does != Some(super::supply::Does::WaitsForHands) {
            return Vec::new();
        }
        // A free place waits for whoever comes to it.
        (self.agents.iter().enumerate())
            .filter(|(_, a)| a.lane == job.crew && a.away())
            .map(|(seat, _)| self.comer(seat).unwrap_or(seat))
            .collect()
    }

    /// The process someone has their work at, if they do not carry.
    pub(crate) fn works_on(&self, id: usize) -> Option<&super::Station> {
        let lane = self.agents.get(id)?.lane?;
        (self.supply.as_ref()?.production.iter()).find(|job| job.crew == Some(lane))
    }

    /// The earliest `id` can turn back. Someone about to take the vehicle
    /// over from one who stands aside first draws it clear of them: turned
    /// any sooner, it would come round onto them. None if the leg ends first.
    fn past_the_last(&self, id: usize) -> Option<u64> {
        let (_, member, a) = self.members().nth(id)?;
        let lane = &self.lanes[a.lane?];
        let leg = lane.leg_for(a);
        let Some(turn) = (leg.trails.iter())
            .filter_map(|t| member.shafts(t.most).from)
            .find_map(|before| lane.turning(before))
        else {
            return Some(a.elapsed);
        };
        let reach = (leg.trails.iter().map(|t| f64::from(t.reach))).fold(0., f64::max);
        let clear = turn.at + reach + gap(leg.forecast.size).x;
        (a.elapsed..leg.forecast.tick).find(|&tick| leg.forecast.goal(tick) >= clear)
    }

    /// The spot nearest ahead with room beside the road for `id` to stand
    /// while the file passes, from this time along the leg.
    fn spot(
        &self,
        id: usize,
        from: u64,
        mut roadside: impl FnMut(DVec3, DVec2) -> Option<DVec3>,
    ) -> Option<(u64, DVec3)> {
        let a = &self.agents[id];
        let leg = self.lanes[a.lane?].leg_for(a);
        let room = gap(leg.forecast.size).x + 0.01;
        let apart = |p: DVec3, q: DVec2| (p.xz() - q).abs().max_element() >= room;
        let taken: Vec<_> = (self.agents.iter())
            .filter(|b| b.lane == a.lane)
            .filter_map(|b| b.recall.as_ref()?.side())
            .collect();
        (from..leg.forecast.tick).step_by(TRY).find_map(|turn| {
            let (road, next, _) = leg.sample(turn);
            let out = leg.forecast.heading_at(next).xz().perp() * SIDESTEP;
            let at = leg.forecast.goal(turn);
            [out, -out].into_iter().find_map(|out| {
                let side = road.xz() + out;
                // Round a bend the road comes back past its own side.
                let clear = (0..=(20. * LOOK) as usize)
                    .map(|i| (at - LOOK + 0.1 * i as f64).clamp(0., leg.forecast.distance))
                    .all(|d| apart(leg.point(d).0, side));
                (clear && leg.lets_out(at, side) && taken.iter().all(|&p| apart(p, side)))
                    .then(|| roadside(road, side))
                    .flatten()
                    .map(|side| (turn, side))
            })
        })
    }

    /// Whether someone still comes up behind on the way out, of the same crew
    /// or alone.
    pub(crate) fn followed(&self, id: usize) -> bool {
        let a = &self.agents[id];
        (self.agents.iter().filter(|b| b.lane == a.lane))
            .filter_map(Agent::coming)
            .any(|at| at < Some(a.elapsed))
            || self.trailed(id)
    }

    /// Where someone out on the road is to turn back. None without room
    /// anywhere ahead.
    fn turn_back(&self, id: usize, ways: &mut impl Ways) -> Option<Phase> {
        let a = &self.agents[id];
        let (turn, side) = if a.withdrawn() {
            (a.elapsed, a.position?)
        } else {
            let from = self.past_the_last(id)?;
            if self.followed(id) {
                let others = self.claims(id);
                self.spot(id, from, |road, side| {
                    (ways.roadside(road, side)).filter(|&at| others.aside(road, at))
                })?
            } else {
                (from, self.lanes[a.lane?].leg_for(a).sample(from).0)
            }
        };
        Some(Phase::On { turn, side })
    }

    /// An edit changed the ways: whoever walks on to where there is room to
    /// turn back looks for it anew, or delivers if there is none any more.
    pub(crate) fn turn_anew(&mut self, ways: &mut impl Ways) {
        for id in 0..self.agents.len() {
            let a = &self.agents[id];
            if a.recall.is_some() && !a.withdrawn() {
                self.agents[id].recall = None;
                self.agents[id].recall = self.turn_back(id, ways).map(Recall::new);
            }
        }
    }

    /// Take a carrier off the job, wherever they are on a trip, or put them
    /// back to work. Off it, they take no further load.
    pub(crate) fn duty(
        &mut self,
        id: usize,
        on: bool,
        ways: &mut impl Ways,
    ) -> Result<Duty, Denied> {
        let custody = self.custody.as_ref().ok_or("start a supply trial first")?;
        let a = (self.agents.get(id)).ok_or_else(|| format!("unknown resident {id}"))?;
        let lane = (a.lane).ok_or_else(|| {
            if a.kind.carries() || a.kind.works() {
                format!("{} has no work here", a.who(id))
            } else {
                format!("{} carries nothing", a.who(id))
            }
        })?;
        if a.off != on {
            let now = if on { "at work" } else { "off the job" };
            return Err(format!("{} is {now} already", a.who(id)).into());
        }
        if self.distance.is_some() {
            return Err("nobody can turn back while distance is tracked".into());
        }
        let ticket = custody.tickets(id..id + 1).pop();
        if on && self.call_home(id, ways)? {
            // They are out alone: the crew has them once they are home.
            self.agents[id].off = false;
            return Ok(Duty {
                tick: self.tick,
                on,
                outcome: Outcome::BackToWork,
                ticket,
            });
        }
        let a = &self.agents[id];
        let (outcome, recall) = if on {
            (Outcome::BackToWork, None)
        } else if a.lane.is_some_and(|lane| self.lanes[lane].stays()) {
            (Outcome::LeavesWork, None)
        } else if ticket.is_none() {
            (Outcome::Unladen, None)
        } else if a.position.is_some() {
            match self.turn_back(id, ways) {
                Some(on) => (Outcome::CarriesBack, Some(on)),
                None if a.state == State::Blocked => {
                    return Err("there is no room to turn back here".into());
                }
                None => (Outcome::Delivers, None),
            }
        } else {
            self.reassign(id, None)?;
            (Outcome::Unreserved, None)
        };
        let first = (self.agents.iter().position(|b| b.lane == Some(lane))).expect("their crew");
        let crew = usize::from(self.lanes[lane].flow.count);
        let order = Agent::next_to_leave(&self.agents[first..first + crew]);
        let a = &mut self.agents[id];
        a.off = !on;
        // Whoever has not left the file yet just walks on with it. While it
        // stands before a shut way, or gives way, the road home may be
        // another crew's.
        if !a.withdrawn() {
            a.recall = recall.map(Recall::new);
            if !self.lanes[lane].stops(a) && !self.lanes[lane].waits() {
                a.step_out(order);
            }
        }
        if a.withdrawn() && a.state == State::Blocked {
            a.state = State::Waiting;
        }
        self.supply.as_mut().expect("custody").wake = true;
        self.status = TrafficStatus::Running;
        if matches!(outcome, Outcome::LeavesWork) {
            self.stop_short(id, ways);
        }
        Ok(Duty {
            tick: self.tick,
            on,
            outcome,
            ticket,
        })
    }

    /// Back to work for someone who is with their crew.
    #[cfg(test)]
    pub(crate) fn back_to_work(&mut self, id: usize) {
        assert!(self.agents[id].walk.is_none());
        self.duty(id, true, &mut crate::traffic::walk::Nowhere)
            .unwrap();
    }

    /// Whoever came home with a load this tick puts it back where it came
    /// from, for the next carrier. Called after the movement barrier.
    pub(super) fn take_back(&mut self) {
        let mut any = false;
        let mut rerouted = false;
        let mut first = 0;
        for lane in &mut self.lanes {
            let n = usize::from(lane.flow.count);
            for (slot, a) in self.agents[first..first + n].iter_mut().enumerate() {
                let Some(recall) = &mut a.recall else {
                    continue;
                };
                if a.position.is_some() || !matches!(recall.phase, Phase::Home) {
                    continue;
                }
                recall.phase = Phase::Back;
                any = true;
                a.state = State::Idle;
                a.wait_ticks = 0;
                if let Some(name) = a.level.take() {
                    lane.level_names[slot] = name;
                }
                if let Some(tail) = a.tail.take() {
                    lane.tails[tail].remaining -= 1;
                    lane.tails[tail].count -= 1;
                }
                let board = self.supply.as_mut().expect("supply trial");
                let request = &mut board.requests[lane.delivery.as_ref().expect("load").request];
                request.unclaimed += 1;
                let bin = request.source;
                board.put_back(bin);
                lane.manifest.as_mut().expect("load").carried -= 1;
                lane.active -= 1;
                if lane.active == 0 {
                    lane.tails.clear();
                    rerouted |= lane.disband(self.tick);
                }
                (self.custody.as_mut().expect("supply trial")).give_back(self.tick, first + slot);
            }
            first += n;
        }
        if !any {
            return;
        }
        self.release_drained();
        if rerouted {
            self.districts.partition(&self.lanes);
        }
        if self.supply.as_ref().is_some_and(|b| b.right_of_way) {
            priority::admit(&mut self.lanes, &self.agents, None);
        }
    }
}

/// A crew at its first trip, the first of three out of the door.
#[cfg(test)]
fn crew_of_three() -> Traffic {
    use crate::{Session, Trial};
    let mut s = Session::default();
    // Grain only, which takes all of them.
    let scene = include_str!("../../scenes/supply.jsonl")
        .replace(r#"{"site":"mill","good":"timber","units":1},"#, "")
        .replace(
            r#"{"from":"mill","to":"store","good":"timber","units":2},"#,
            "",
        );
    for line in scene.lines().take(2) {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let Some(Trial::Traffic(mut t)) = s.trial.take() else {
        unreachable!()
    };
    while t.agents.iter().all(|a| a.position.is_none()) {
        t.advance(1).unwrap();
    }
    t
}

/// Whether everyone out gets to the end of the way.
#[cfg(test)]
fn gone(t: &mut Traffic) -> bool {
    (0..3000).any(|_| {
        t.advance(1).unwrap();
        t.agents.iter().all(|a| a.position.is_none())
    })
}

#[cfg(test)]
fn along(at: &[[f64; 2]], size: DVec3) -> std::sync::Arc<Leg> {
    let at: Vec<_> = at.iter().map(|&[x, z]| DVec3::new(x, 0., z)).collect();
    let part = |i: usize| Motion::straight([at[i], at[i + 1]], SPEED, size);
    (1..at.len() - 1).fold(Leg::compiled(part(0)), |leg, i| {
        leg.turned_off(leg.forecast.distance, &part(i))
    })
}

#[test]
fn whoever_lets_others_by_leaves_them_room_where_the_way_turns_back() {
    let mut t = crew_of_three();
    // Up a road, round the corner, and there a shut gate had them turn: back
    // past the corner and round over the grass.
    let size = t.lanes[0].leg.forecast.size;
    let at = [[0., -12.], [0., 0.], [-0.66, 0.], [3., 0.1], [3., 12.]];
    t.lanes[0].leg = along(&at, size);
    assert!(gone(&mut t.clone()), "the way itself lets a crew by");
    // Wherever the first one is taken off the job, on the way or while the
    // crew stands before a shut one, all of them get on.
    let mut let_by = 0;
    while let Some(at) = t.agents[0].position {
        for shut in [false, true] {
            let mut t = t.clone();
            t.lanes[0].barred = shut;
            t.advance(60).unwrap();
            let outcome = t.duty(0, false, &mut crate::traffic::walk::Nowhere);
            let_by += u32::from(matches!(outcome.unwrap().outcome, Outcome::CarriesBack));
            t.lanes[0].barred = false;
            assert!(gone(&mut t), "{at:?} {shut}");
        }
        t.advance(5).unwrap();
    }
    assert!(let_by > 20, "{let_by}");
}

#[test]
fn a_crew_gets_on_where_a_way_round_comes_back_to_the_road() {
    let start = crew_of_three();
    let size = start.lanes[0].leg.forecast.size;
    // The gate opened again just as the first one had turned off. The others
    // go by the road, and come to where the ways meet before or after them.
    for on in [[-6., 0.], [0., 6.]] {
        for tenths in 3..40 {
            let mut t = start.clone();
            let wide = f64::from(tenths) * 0.1;
            let turn = [[0., -9.], [wide, -9.], [wide, 0.], [0., 0.], on];
            let round = along(&[&[[0., -12.]], &turn[..]].concat(), size);
            t.lanes[0].leg = along(&[[0., -12.], [0., 0.], on], size);
            t.lanes[0].tails.push(super::migration::Tail {
                distance_um: round.prefix_um(round.forecast.tick),
                leg: Some(round),
                remaining: 1,
                count: 1,
                traversal: None,
                barred: false,
            });
            t.agents[0].tail = Some(0);
            assert!(gone(&mut t), "{on:?} {wide}");
        }
    }
}
