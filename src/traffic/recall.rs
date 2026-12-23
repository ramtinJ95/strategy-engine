//! A carrier taken off the job, at any point of a trip. Whoever carries a
//! load keeps it and brings it home: the source has it again at its own
//! door, never on the road. The rest of the crew goes on. A road carries one
//! file, so where others still come up behind, the carrier first walks on to
//! a spot with room beside the road and lets them by.
use super::{
    Agent, HEIGHT, LOADED_WIDTH, LOOK, Lane, Leg, SPEED, State, Traffic, TrafficStatus, custody,
    gap, priority,
};
use crate::{Motion, MotionStatus, Route, motion::Between};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::Serialize;

/// Standing to take the load over, before the first step out of the file.
const HANDOVER: u16 = 90;
/// From the middle of the road to where a file and its cart pass, at any
/// angle of the road: bodies keep apart along the map's axes.
const SIDESTEP: f64 = 1.25;
const CLEAR: u16 = HANDOVER + (SIDESTEP / SPEED * crate::TICK_HZ as f64) as u16 + 1;
/// How far apart the spots tried along the road are, in ticks of walking.
const TRY: usize = 15;
/// The most the ground may rise or fall on the way out of the file.
const STEP: f64 = 0.3;

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Recall {
    #[serde(flatten)]
    pub phase: Phase,
    /// How many directly ahead in the crew had left the file before them,
    /// and how many places behind them someone still walked in it. The next
    /// at a vehicle takes it over; with nobody left it goes home with them.
    #[serde(skip)]
    pub(super) left: u16,
    #[serde(skip)]
    pub(super) heir: Option<u16>,
    /// How far they had come when they left the file.
    #[serde(skip)]
    pub(super) from: u64,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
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

/// What became of the work of a carrier who was taken off the job.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// They had no load. On the way home from a delivery they walk on.
    Unladen,
    /// The load set aside for them is free for another carrier.
    Unreserved,
    /// They bring the load back to where it came from.
    CarriesBack,
    /// Nowhere on the way is there room to turn back: they deliver this load.
    Delivers,
    BackToWork,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"duty"}}}]))]
pub struct Duty {
    pub tick: u64,
    pub resident: usize,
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
            left: 0,
            heir: None,
            from: 0,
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

    /// Where on the leg someone is who still walks it to its end: None for
    /// one still behind the door, who comes after everyone out on the road.
    fn coming(&self) -> Option<Option<u64>> {
        (matches!(self.state, State::Queued | State::Walking | State::Waiting) && !self.withdrawn())
            .then(|| self.position.map(|_| self.elapsed))
    }

    /// The last one of a crew still on the way out, if anyone withdraws.
    /// Settles who takes over from those who have just left the file.
    pub(super) fn last_coming(people: &mut [Self]) -> Option<Option<u64>> {
        if !people.iter().any(Self::withdrawn) {
            return None;
        }
        for i in 0..people.len() {
            let (ahead, rest) = people.split_at_mut(i);
            let Some((a, behind)) = rest.split_first_mut() else {
                break;
            };
            if let Some(recall) = a.recall.as_deref_mut()
                && let Phase::Aside { stepped: 0, .. } = recall.phase
            {
                recall.left = ahead.iter().rev().take_while(|b| b.withdrawn()).count() as u16;
                recall.heir = (behind.iter().position(|b| b.coming().is_some()))
                    .map(|places| places as u16 + 1);
            }
        }
        people.iter().filter_map(Self::coming).min()
    }

    /// Whether a vehicle with this many at its bed goes home with someone
    /// who left the file at this place in the crew.
    pub(super) fn keeps_cart(&self, number: usize, most: usize) -> bool {
        let first = number - number % most;
        self.recall.as_ref().is_some_and(|r| {
            number - usize::from(r.left).min(number) <= first
                && (r.heir).is_none_or(|places| number + usize::from(places) >= first + most)
        })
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

    /// Leave the file on reaching the spot to turn at.
    pub(super) fn step_out(&mut self) {
        if let Some(recall) = self.recall.as_deref_mut()
            && let Phase::On { turn, side } = recall.phase
            && self.elapsed >= turn
        {
            recall.phase = Phase::Aside { side, stepped: 0 };
            recall.from = self.elapsed;
        }
    }

    /// One tick of someone who has left the file. Whether they moved.
    pub(super) fn withdraw(
        &mut self,
        leg: &Leg,
        last: Option<Option<u64>>,
        occupied: impl Fn(DVec3) -> bool,
    ) -> bool {
        let behind = last.is_some_and(|at| at < Some(self.elapsed));
        let recall = self.recall.as_deref_mut().expect("withdrawn");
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
    fn lets_out(&self, at: f64, side: DVec2) -> bool {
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
    /// The trip is over with nobody left on it. Whether the lane is routed
    /// another way now.
    pub(super) fn disband(&mut self, tick: u64) -> bool {
        self.delivery = None;
        self.manifest = None;
        self.yield_to = None;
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
    /// An order with stock to load that nobody at work takes from there, and
    /// how much of it waits.
    #[cfg(feature = "viewer")]
    pub(crate) fn unstaffed(&self) -> Option<(&super::Demand, u32)> {
        let board = self.supply.as_ref()?;
        let mut people = self.agents.as_slice();
        let crews: Vec<_> = (self.lanes.iter())
            .map(|l| l.hands(people.split_off(..usize::from(l.flow.count)).unwrap()))
            .collect();
        (board.requests.iter().enumerate()).find_map(|(id, r)| {
            let units = r.unclaimed.min(board.stock[r.source].units);
            let served =
                || (board.choices.iter().zip(&crews)).any(|(c, &n)| n > 0 && c.contains(&id));
            (units > 0 && !served()).then_some((&r.demand, units))
        })
    }

    /// The earliest `id` can turn back. Someone about to take the vehicle
    /// over from one who stands aside first draws it clear of them: turned
    /// any sooner, it would come round onto them. None if the leg ends first.
    fn past_the_last(&self, id: usize) -> Option<u64> {
        let (_, member, a) = self.members().nth(id)?;
        let leg = self.lanes[a.lane].leg_for(a);
        let Some(turn) = member.taking else {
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
        let leg = self.lanes[a.lane].leg_for(a);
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

    /// Whether someone of the same crew still comes up behind on the way out.
    pub(crate) fn followed(&self, id: usize) -> bool {
        let a = &self.agents[id];
        (self.agents.iter().filter(|b| b.lane == a.lane))
            .filter_map(Agent::coming)
            .any(|at| at < Some(a.elapsed))
    }

    /// Take a carrier off the job, wherever they are on a trip, or put them
    /// back to work. Off it, they take no further load.
    pub(crate) fn duty(
        &mut self,
        id: usize,
        on: bool,
        roadside: impl FnMut(DVec3, DVec2) -> Option<DVec3>,
    ) -> Result<Duty, String> {
        let custody = self.custody.as_ref().ok_or("start a supply trial first")?;
        let a = (self.agents.get(id)).ok_or_else(|| format!("unknown resident {id}"))?;
        if a.off != on {
            return Err(if on {
                "This carrier is at work already"
            } else {
                "This carrier is off the job already"
            }
            .into());
        }
        if self.distance.is_some() {
            return Err("a carrier cannot turn back while distance is tracked".into());
        }
        let ticket = custody.tickets(id..id + 1).pop();
        let (outcome, recall) = if on {
            (Outcome::BackToWork, None)
        } else if ticket.is_none() {
            (Outcome::Unladen, None)
        } else if let Some(at) = a.position {
            let behind = self.followed(id);
            let spot = if a.withdrawn() {
                Some((a.elapsed, at))
            } else {
                self.past_the_last(id).and_then(|from| {
                    if behind {
                        self.spot(id, from, roadside)
                    } else {
                        Some((from, self.lanes[a.lane].leg_for(a).sample(from).0))
                    }
                })
            };
            match spot {
                Some((turn, side)) => (Outcome::CarriesBack, Some(Phase::On { turn, side })),
                None if a.state == State::Blocked => {
                    return Err("there is no room to turn back here".into());
                }
                None => (Outcome::Delivers, None),
            }
        } else {
            self.reassign(id, None)?;
            (Outcome::Unreserved, None)
        };
        let a = &mut self.agents[id];
        a.off = !on;
        // Whoever has not left the file yet just walks on with it.
        if !a.withdrawn() {
            a.recall = recall.map(Recall::new);
            a.step_out();
        }
        if a.withdrawn() && a.state == State::Blocked {
            a.state = State::Waiting;
        }
        self.supply.as_mut().expect("custody").wake = true;
        self.status = TrafficStatus::Running;
        Ok(Duty {
            tick: self.tick,
            resident: id,
            on,
            outcome,
            ticket,
        })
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
                board.stock[request.source].units += 1;
                board.wake = true;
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
            priority::admit(&mut self.lanes, None);
        }
    }
}
