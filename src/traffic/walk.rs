//! Someone off the job who walks alone to a place the player names, waits
//! there and is still themselves. To their crew they are not there: it sees
//! someone idle at home, and all there is to know of the way is here.
//!
//! People on foot share a road. They take it a stretch at a time, from one
//! place with room beside it to the next, unless someone comes the other way
//! along it: then they step aside there and let them by. So nobody is ever
//! on a bridge, in a gate or on a stair with someone coming at them.
use super::{
    Agent, Lane, Leg, State, Traffic, TrafficStatus, priority, recall::SIDESTEP, stand::Stand,
};
use crate::motion::End;
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// How far apart to look for somewhere to stand along a road.
pub(crate) const STATION: f64 = 0.5;
/// How far apart to look for room to step aside, in ticks of walking.
const STRIDE: usize = 30;
/// How long someone takes to step off the road.
const OUT: u16 = (SIDESTEP / super::SPEED * crate::TICK_HZ as f64) as u16 + 1;
/// How far someone keeps from whoever comes at them, beyond what both walk.
const MARGIN: f64 = 2.;
/// How far behind someone else to come onto a road.
const BEHIND: f64 = 1.;
/// A stretch this long has no room beside it on the way.
const NARROW: f64 = 3.;

/// A place as the player names it.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// By the door of a building.
    Site(String),
    /// By a point of a road, [x,z].
    Road([f64; 2]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Still on the way home with the crew. They set out from there.
    Pending,
    /// Off the road until those who asked for it before them are through.
    Waits,
    Walks,
    /// There, beside the road.
    Stands,
}

/// A way along the roads, where on it the road itself starts and ends (before
/// and after that they are on a door path or step aside), and where along it
/// there is room to step aside, by the tick they get there.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
pub(crate) struct Way {
    pub(super) leg: Arc<Leg>,
    road: (f64, f64),
    room: Arc<[(u64, DVec3)]>,
}

/// Off the road beside their way, or stepping off it or back.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
pub(super) struct Aside {
    pub side: DVec3,
    pub stepped: u16,
    pub back: bool,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
pub(super) struct Next {
    to: Option<Place>,
    pub(super) goal: End,
    way: Way,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Walk {
    pub phase: Phase,
    /// Where they were sent. None on the way home.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Place>,
    /// Whom they let by first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<usize>,
    /// None behind a door.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<DVec3>,
    #[serde(skip)]
    pub(super) from: End,
    #[serde(skip)]
    pub(super) goal: End,
    #[serde(skip)]
    pub(super) way: Way,
    #[serde(skip)]
    pub(super) elapsed: u64,
    #[serde(skip)]
    pub(super) next: usize,
    /// The end of the stretch they have taken.
    #[serde(skip)]
    pub(super) until: u64,
    #[serde(skip)]
    pub(super) aside: Option<Aside>,
    /// When they were sent: of two who meet, the later one steps aside.
    #[serde(skip)]
    pub(super) asked: u64,
    /// Sent elsewhere on the way: where they go from the end of the stretch.
    #[serde(skip)]
    pub(super) then: Option<Box<Next>>,
}

/// What someone does first about an order to go somewhere.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// They walk home with their crew first.
    HomeFirst,
    /// Someone is in their way right now.
    WaitsForRoad,
    SetsOut,
    /// They turn to the new place now, or as soon as they are past the narrow
    /// part they are on.
    TurnsOff,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"send"}}}]))]
pub struct Sent {
    pub tick: u64,
    pub resident: usize,
    pub to: Place,
    pub outcome: Outcome,
}

/// What the land has to say about a walk.
pub(crate) trait Ways {
    /// The way along the open roads.
    fn way(&mut self, from: &End, to: &End) -> Result<Way, String>;
    /// Somewhere to stand by a place, clear of those who stand elsewhere.
    fn stop(&mut self, place: &Place, taken: &[DVec2]) -> Result<End, String>;
    /// Somewhere to stand on this side of a point of a road.
    fn beside(&mut self, road: DVec2, out: DVec2, taken: &[DVec2]) -> Option<End>;
    /// The ground beside someone in the middle of a road, if they can step
    /// onto it.
    fn roadside(&mut self, road: DVec3, side: DVec2) -> Option<DVec3>;
}

impl Way {
    /// A compiled leg that comes onto the road and leaves it at these points.
    pub(crate) fn new(
        leg: Arc<Leg>,
        [on, off]: [DVec2; 2],
        mut beside: impl FnMut(DVec2, DVec2) -> Option<DVec3>,
    ) -> Result<Self, String> {
        let at = |p: DVec2| move |q: &DVec3| q.xz().distance(p) < 1e-3;
        let points = &leg.forecast.points;
        let (first, last) = (points.iter().position(at(on)))
            .zip(points.iter().rposition(at(off)))
            .ok_or("the way misses its road")?;
        let road = (leg.offsets[first], leg.offsets[last]);
        let room = (0..leg.forecast.tick)
            .step_by(STRIDE)
            .filter_map(|tick| {
                let d = leg.forecast.goal(tick);
                if !(road.0..=road.1).contains(&d) {
                    return None;
                }
                let (at, next) = leg.point(d);
                let out = leg.forecast.heading_at(next).xz().perp();
                let mut sides = [out, -out].into_iter();
                let side = sides.find_map(|out| {
                    beside(at.xz(), out).filter(|side| leg.lets_out(d, side.xz()))
                })?;
                Some((tick, side))
            })
            .collect();
        Ok(Self { leg, road, room })
    }
}

impl Walk {
    fn travelled(&self) -> f64 {
        let trip = &self.way.leg.forecast;
        trip.goal(self.elapsed).min(trip.distance)
    }

    /// Where they set out from the next time.
    fn here(&self) -> &End {
        match self.phase {
            Phase::Stands => &self.goal,
            _ => &self.from,
        }
    }

    /// The places beside a road they stand at or are to stand at.
    fn spots(&self) -> impl Iterator<Item = (DVec2, DVec2)> {
        let from = (self.phase == Phase::Waits).then_some(&self.from);
        (from.into_iter().chain([&self.goal]))
            .chain(self.then.iter().map(|n| &n.goal))
            .filter_map(|end| match end {
                End::Beside { road, side } => Some((*road, *side)),
                _ => None,
            })
    }

    /// One tick of the way. Whether they moved.
    pub(super) fn step(&mut self, occupied: impl Fn(DVec3) -> bool) -> bool {
        if self.phase != Phase::Walks {
            return false;
        }
        if let Some(aside) = &mut self.aside {
            let next = if aside.back {
                aside.stepped - 1
            } else {
                aside.stepped + 1
            };
            let road = self.way.leg.sample(self.elapsed).0;
            let at = road + (aside.side - road) * (f64::from(next) / f64::from(OUT));
            if occupied(at) {
                return false;
            }
            (aside.stepped, self.position) = (next, Some(at));
            if next == 0 {
                self.aside = None;
            } else if next == OUT {
                self.phase = Phase::Waits;
            }
            return true;
        }
        let elapsed = self.elapsed + u64::from(self.position.is_some());
        let (at, next, _) = self.way.leg.sample(elapsed);
        if elapsed > self.until || occupied(at) {
            return false;
        }
        (self.elapsed, self.next, self.position) = (elapsed, next, Some(at));
        true
    }

    /// Where the stretch they have taken ends.
    fn stretch_end(&self) -> End {
        if self.until >= self.way.leg.forecast.tick {
            self.goal.clone()
        } else {
            End::Here(self.way.leg.sample(self.until).0.xz())
        }
    }

    /// Whether they are on the road or have stepped aside from it.
    fn on_road(&self) -> bool {
        let (on, off) = self.way.road;
        self.aside.is_some()
            || self.phase == Phase::Walks
                && self.position.is_some()
                && (on..=off).contains(&self.travelled())
    }

    /// Whether they come at a crew through a narrow part of its way.
    pub(super) fn blocks(&self, lane: &Lane) -> bool {
        let leg = &self.way.leg;
        let from = self.travelled();
        let to = leg.forecast.goal(self.until).min(leg.forecast.distance);
        self.phase == Phase::Walks
            && to - from > NARROW
            && lane.active_legs().any(|l| {
                let at = |d| l.locate(leg.point(d).0);
                at(from).zip(at(to)).is_some_and(|(a, b)| a > b)
            })
    }

    fn there(&self) -> bool {
        self.phase == Phase::Walks
            && self.aside.is_none()
            && self.position.is_some()
            && self.elapsed >= self.way.leg.forecast.tick
    }

    pub(super) fn stand(&self) -> Option<Stand> {
        let trip = &self.way.leg.forecast;
        let walks = self.phase == Phase::Walks;
        if let Some(aside) = &self.aside {
            let road = self.way.leg.sample(self.elapsed).0;
            let mut out = aside.side - road;
            out.y = 0.;
            let out = out.normalize();
            let leaves = walks && !aside.back;
            return Some(Stand::aside(
                self.position?,
                if leaves { out } else { -out },
                SIDESTEP * f64::from(aside.stepped) / f64::from(OUT),
                walks.then_some(u64::from(aside.stepped)),
            ));
        }
        let facing = trip.heading_at(self.next);
        Some(Stand::alone(
            self.position?,
            // Whoever waits looks at the road.
            if self.phase == Phase::Stands {
                -facing
            } else {
                facing
            },
            self.travelled(),
            walks.then_some(self.elapsed),
        ))
    }
}

impl Agent {
    /// Whether their crew has to do without them.
    pub(super) fn away(&self) -> bool {
        self.off || self.walk.is_some()
    }

    /// Where someone's body is, whatever they are out for.
    pub(crate) fn at(&self) -> Option<DVec3> {
        (self.walk.as_ref()).map_or(self.position, |w| w.position.or(self.position))
    }
}

/// Someone else on a road, as whoever wants to walk there sees them.
struct Other<'a> {
    who: usize,
    leg: &'a Leg,
    /// How far along it they are: less than nothing behind their door.
    at: f64,
    /// Whether they walk it back to its start.
    back: bool,
    /// How far what they pull reaches behind them.
    rear: f64,
    /// The end of the stretch they have, if they walk alone, and whether they
    /// go first where two meet.
    alone: Option<(f64, bool)>,
}

impl Leg {
    /// How far along this leg a point of a road is, if it is on it.
    fn locate(&self, p: DVec3) -> Option<f64> {
        const NEAR: f64 = 0.3;
        let (lo, hi) = self.bounds;
        if (p - lo).cmplt(DVec3::splat(-1.)).any() || (p - hi).cmpgt(DVec3::splat(1.)).any() {
            return None;
        }
        (self.forecast.points.windows(2).zip(&self.offsets)).find_map(|(s, start)| {
            let line = s[1] - s[0];
            let t = ((p - s[0]).dot(line) / line.length_squared()).clamp(0., 1.);
            let gap = p - (s[0] + line * t);
            (gap.xz().length() < NEAR && gap.y.abs() < 1.).then(|| start + line.length() * t)
        })
    }
}

impl Other<'_> {
    /// Whether they are in the way of someone who takes these points, each
    /// with how far it is for them. `enters` if they are not on the road yet.
    fn meets(&self, stretch: &[(f64, DVec3)], enters: bool) -> bool {
        let total = self.leg.forecast.distance;
        let along = |d: f64| if self.back { total - d } else { d };
        let mut on =
            (stretch.iter()).filter_map(|&(far, p)| Some((far, along(self.leg.locate(p)?))));
        let Some(first) = on.next() else {
            return false;
        };
        let last = on.next_back().unwrap_or(first);
        let at = along(self.at);
        if first.1 > last.1 + 0.1 {
            // They come the other way, and have not passed yet.
            let ahead = at - self.rear < first.1 + BEHIND;
            let near = last.1 - at < last.0 + SIDESTEP + MARGIN;
            return ahead
                && match self.alone {
                    Some((until, goes_first)) => {
                        along(until) > last.1 - BEHIND || goes_first && near
                    }
                    None => near,
                };
        }
        // The same way or across: whoever is on the road goes on.
        enters && at - self.rear < first.1 + BEHIND && first.1 - at < first.0 + MARGIN
    }
}

impl Traffic {
    /// Send someone who is off the job to a place, where they wait.
    pub(crate) fn send(
        &mut self,
        id: usize,
        to: Place,
        ways: &mut impl Ways,
    ) -> Result<Sent, String> {
        let board = self.supply.as_ref().ok_or("start a supply trial first")?;
        if !board.right_of_way {
            return Err("carriers do not give way to each other in this trial".into());
        }
        let a = (self.agents.get(id)).ok_or_else(|| format!("unknown resident {id}"))?;
        if !a.off {
            return Err("Take this carrier off the job first".into());
        }
        let taken: Vec<_> = self.claimed(id).collect();
        let goal = ways.stop(&to, &taken)?;
        self.head_for(id, Some(to.clone()), goal, ways)?;
        let walk = self.agents[id].walk.as_ref().expect("sent");
        Ok(Sent {
            tick: self.tick,
            resident: id,
            to,
            outcome: match walk.phase {
                Phase::Pending => Outcome::HomeFirst,
                Phase::Waits if walk.waits_for.is_some() => Outcome::WaitsForRoad,
                Phase::Walks => Outcome::TurnsOff,
                _ => Outcome::SetsOut,
            },
        })
    }

    /// Back home, to the crew. Whether they are out and have to walk.
    pub(super) fn call_home(&mut self, id: usize, ways: &mut impl Ways) -> Result<bool, String> {
        let a = &mut self.agents[id];
        let Some(walk) = &a.walk else {
            return Ok(false);
        };
        if walk.position.is_none() {
            a.walk = None;
            self.settle_roads();
            return Ok(false);
        }
        let home = End::Door(self.lanes[a.lane].flow.from.clone());
        let last = walk.then.as_ref().map_or(&walk.goal, |n| &n.goal);
        if *last != home {
            self.head_for(id, None, home, ways)?;
        }
        Ok(true)
    }

    fn head_for(
        &mut self,
        id: usize,
        to: Option<Place>,
        goal: End,
        ways: &mut impl Ways,
    ) -> Result<(), String> {
        let a = &self.agents[id];
        let home = End::Door(self.lanes[a.lane].flow.from.clone());
        let old = (a.walk.as_deref()).filter(|w| w.phase != Phase::Pending);
        let mut walk = match old {
            // They stay on their way, or by their place, after all.
            Some(old) if old.goal == goal => Walk {
                to,
                then: None,
                ..old.clone()
            },
            Some(old) if old.phase == Phase::Walks || old.aside.is_some() => {
                self.turn_to(id, old, to, goal, ways)?
            }
            Some(old) if *old.here() == goal => {
                let way = ways.way(&home, &goal)?;
                Walk {
                    phase: Phase::Stands,
                    to,
                    waits_for: None,
                    from: home,
                    elapsed: way.leg.forecast.tick,
                    next: way.leg.forecast.points.len() - 1,
                    way,
                    goal,
                    ..old.clone()
                }
            }
            _ => {
                let from = old.map_or(&home, |w| w.here()).clone();
                Walk {
                    phase: if a.state == State::Idle {
                        Phase::Waits
                    } else {
                        Phase::Pending
                    },
                    to,
                    waits_for: None,
                    position: old.and_then(|w| w.position),
                    way: ways.way(&from, &goal)?,
                    from,
                    goal,
                    elapsed: 0,
                    next: 1,
                    until: 0,
                    aside: None,
                    // Whoever waits already keeps their turn.
                    asked: (old.filter(|w| w.phase == Phase::Waits)).map_or(self.tick, |w| w.asked),
                    then: None,
                }
            }
        };
        if walk.phase == Phase::Waits {
            walk.waits_for = self.in_the_way(id, &walk, self.next_room(id, &walk));
        }
        self.agents[id].walk = Some(Box::new(walk));
        self.settle_roads();
        self.status = TrafficStatus::Running;
        Ok(())
    }

    /// Someone on a road is told to go elsewhere. They turn where they are if
    /// that meets nobody. Otherwise they first walk to the end of the stretch
    /// they are on.
    fn turn_to(
        &self,
        id: usize,
        old: &Walk,
        to: Option<Place>,
        goal: End,
        ways: &mut impl Ways,
    ) -> Result<Walk, String> {
        if old.on_road() {
            let here = End::Here(old.way.leg.point(old.travelled()).0.xz());
            let mut walk = Walk {
                to: to.clone(),
                way: ways.way(&here, &goal)?,
                from: here,
                goal: goal.clone(),
                elapsed: 0,
                next: 1,
                until: 0,
                then: None,
                ..old.clone()
            };
            if let Some(aside) = &mut walk.aside {
                aside.back = false;
                return Ok(walk);
            }
            walk.until = self.next_room(id, &walk);
            if self.in_the_way(id, &walk, walk.until).is_none() {
                return Ok(walk);
            }
        }
        let next = Next {
            way: ways.way(&old.stretch_end(), &goal)?,
            to: to.clone(),
            goal,
        };
        Ok(Walk {
            to,
            then: Some(Box::new(next)),
            ..old.clone()
        })
    }

    /// Everyone on a road or about to come out onto it, but this one.
    fn others(&self, id: usize, asked: u64) -> impl Iterator<Item = Other<'_>> {
        (self.agents.iter().enumerate())
            .filter(move |(who, _)| *who != id)
            .filter_map(move |(who, a)| {
                if let Some(walk) = &a.walk
                    && walk.phase != Phase::Pending
                {
                    return (walk.phase == Phase::Walks).then(|| Other {
                        who,
                        leg: &walk.way.leg,
                        at: walk.travelled(),
                        back: false,
                        rear: 0.,
                        alone: Some((
                            walk.way.leg.forecast.goal(walk.until),
                            (walk.asked, who) < (asked, id),
                        )),
                    });
                }
                let lane = &self.lanes[a.lane];
                if matches!(a.state, State::Idle | State::Arrived) || lane.waits() {
                    return None;
                }
                let back = a.withdrawn();
                if back && a.position.is_none() {
                    return None;
                }
                let leg = lane.leg_for(a);
                let trip = &leg.forecast;
                Some(Other {
                    who,
                    leg,
                    at: match a.position {
                        Some(_) => trip.goal(a.elapsed).min(trip.distance),
                        None => -trip.goal(a.release.saturating_sub(self.tick)),
                    },
                    back,
                    rear: (leg.trails.iter())
                        .map(|t| t.hitch + f64::from(t.reach))
                        .fold(0., f64::max),
                    alone: None,
                })
            })
    }

    /// Who is in someone's way on the stretch from where they are to this
    /// tick of their way, if anyone is: the nearest.
    fn in_the_way(&self, id: usize, walk: &Walk, until: u64) -> Option<usize> {
        let leg = &walk.way.leg;
        let from = walk.travelled();
        let length = leg.forecast.goal(until).min(leg.forecast.distance) - from;
        let enters = walk.phase == Phase::Waits;
        let step = if walk.aside.is_some() { SIDESTEP } else { 0. };
        let parts = length.ceil().max(1.);
        let stretch: Vec<_> = (0..=parts as usize)
            .map(|i| length * i as f64 / parts)
            .map(|d| (step + d, leg.point(from + d).0))
            .collect();
        let here = walk.position.unwrap_or(stretch[0].1);
        (self.others(id, walk.asked))
            .filter(|other| other.meets(&stretch, enters))
            .min_by(|a, b| {
                let far = |o: &Other| o.leg.point(o.at.max(0.)).0.distance(here);
                far(a).total_cmp(&far(b))
            })
            .map(|other| other.who)
    }

    /// Every spot beside a road that someone but this one stands on, steps
    /// to or is to stand on.
    pub(super) fn claimed(&self, id: usize) -> impl Iterator<Item = DVec2> {
        (self.agents.iter().enumerate())
            .filter(move |(i, _)| *i != id)
            .flat_map(|(_, a)| {
                let recalled = a.recall.as_ref().and_then(|r| r.side());
                let walk = a.walk.as_deref();
                let aside = walk.and_then(|w| w.aside.as_ref()).map(|a| a.side);
                let next = walk.filter(|w| w.phase == Phase::Walks).and_then(|w| {
                    let room = w.way.room.iter().find(|r| r.0 == w.until)?;
                    Some(room.1)
                });
                let spots = walk.into_iter().flat_map(|w| w.spots().map(|s| s.1));
                ([recalled, aside, next]
                    .into_iter()
                    .flatten()
                    .map(|p| p.xz()))
                .chain(spots)
            })
    }

    /// The next place on someone's way where they can step aside and nobody
    /// else stands or is to stand, or its end.
    fn next_room(&self, id: usize, walk: &Walk) -> u64 {
        let free = |side: DVec3| {
            (self.claimed(id)).all(|p| (p - side.xz()).abs().max_element() >= SIDESTEP)
        };
        (walk.way.room.iter())
            .find(|(tick, side)| *tick > walk.elapsed && free(*side))
            .map_or(walk.way.leg.forecast.tick, |r| r.0)
    }

    /// Someone's way starts or ends.
    fn settle_roads(&mut self) {
        let out = |a: &Agent| (a.walk.as_ref()).is_some_and(|w| w.phase != Phase::Pending);
        self.districts
            .join(self.agents.iter().any(out), &self.lanes);
    }

    /// Before a tick: everyone out alone who is at the end of their stretch,
    /// or waits, looks at the next one.
    pub(super) fn set_out(&mut self) {
        let mut any = false;
        let mut looks: Vec<(u64, usize)> = Vec::new();
        for (id, a) in self.agents.iter_mut().enumerate() {
            let Some(walk) = &mut a.walk else { continue };
            if walk.phase == Phase::Pending && a.state == State::Idle {
                (walk.phase, any) = (Phase::Waits, true);
            }
            let at_end =
                walk.phase == Phase::Walks && walk.aside.is_none() && walk.elapsed >= walk.until;
            if walk.phase == Phase::Waits || at_end {
                looks.push((walk.asked, id));
            }
        }
        if any {
            self.settle_roads();
        }
        looks.sort_unstable();
        for (_, id) in looks {
            let mut walk = self.agents[id].walk.take().expect("on the way");
            self.go_on(id, &mut walk);
            self.agents[id].walk = Some(walk);
        }
        if self.lanes.iter().any(|l| l.yield_walker.is_some()) {
            priority::admit(&mut self.lanes, &self.agents, None);
        }
    }

    fn go_on(&self, id: usize, walk: &mut Walk) {
        let room = walk.way.room.iter().find(|r| r.0 == walk.elapsed);
        let side = room.map(|r| r.1);
        if walk.phase == Phase::Walks
            && let Some(next) = walk.then.take()
        {
            walk.from = walk.stretch_end();
            (walk.to, walk.goal, walk.way) = (next.to, next.goal, next.way);
            (walk.elapsed, walk.next) = (0, 1);
        }
        let until = self.next_room(id, walk);
        walk.waits_for = self.in_the_way(id, walk, until);
        if walk.waits_for.is_none() {
            (walk.until, walk.phase) = (until, Phase::Walks);
            if let Some(aside) = &mut walk.aside {
                aside.back = true;
            }
        } else if walk.phase == Phase::Walks {
            walk.until = walk.elapsed;
            walk.aside = Some(Aside {
                side: side.expect("a stretch ends where there is room"),
                stepped: 0,
                back: false,
            });
        }
    }

    /// After a tick: whoever reached the end of their way is off the road.
    pub(super) fn walked(&mut self) {
        let mut any = false;
        for a in &mut self.agents {
            let Some(walk) = a.walk.as_mut().filter(|w| w.there()) else {
                continue;
            };
            any = true;
            let door = matches!(walk.goal, End::Door(_));
            if door {
                walk.position = None;
            }
            if let Some(next) = walk.then.take() {
                walk.phase = Phase::Waits;
                walk.from = std::mem::replace(&mut walk.goal, next.goal);
                (walk.to, walk.way) = (next.to, next.way);
                (walk.elapsed, walk.next, walk.until) = (0, 1, 0);
            } else if door {
                a.walk = None;
                if let Some(board) = &mut self.supply {
                    board.wake = true;
                }
            } else {
                walk.phase = Phase::Stands;
            }
        }
        if any {
            self.settle_roads();
        }
    }

    /// The roads or what stands by them changed under those who are out.
    /// Everyone keeps where they are and where they go, or the edit is
    /// refused with whom it would leave without a way.
    pub(crate) fn rewalk(&mut self, ways: &mut impl Ways) -> Result<(), (usize, String)> {
        for id in 0..self.agents.len() {
            if let Some(old) = self.agents[id].walk.clone() {
                let walk = self.keep(id, *old, ways).map_err(|e| (id, e))?;
                self.agents[id].walk = Some(Box::new(walk));
            }
        }
        for (id, a) in self.agents.iter().enumerate() {
            if let Some(walk) = &a.walk
                && walk.phase == Phase::Walks
                && (walk.aside.as_ref()).is_none_or(|aside| aside.back)
                && self.in_the_way(id, walk, walk.until).is_some()
            {
                return Err((id, format!("wait for carrier {id} to pass")));
            }
        }
        self.settle_roads();
        Ok(())
    }

    fn keep(&self, id: usize, old: Walk, ways: &mut impl Ways) -> Result<Walk, String> {
        for (road, side) in old.spots() {
            let same = |end| matches!(end, End::Beside { side: s, .. } if s.distance(side) < 1e-6);
            let out = (side - road).normalize_or_zero();
            if !ways.beside(road, out, &[]).is_some_and(same) {
                let there = old.position.is_some_and(|p| p.xz().distance(side) < 1e-6);
                let verb = if there { "stands" } else { "is to stand" };
                return Err(format!("carrier {id} {verb} there"));
            }
        }
        if let Some(aside) = &old.aside {
            let road = old.way.leg.sample(old.elapsed).0;
            let out = (aside.side - road).xz().normalize_or_zero();
            let same = |end| matches!(end, End::Beside { side, .. } if side.distance(aside.side.xz()) < 1e-6);
            if !ways.beside(road.xz(), out, &[]).is_some_and(same) {
                return Err(format!("carrier {id} stands there"));
            }
        }
        let mut walk = old.clone();
        let lost = |_| format!("carrier {id} would have no way");
        if old.phase == Phase::Stands {
            let home = End::Door(self.lanes[self.agents[id].lane].flow.from.clone());
            ways.way(&old.goal, &home).map_err(lost)?;
        } else if old.phase != Phase::Walks && old.aside.is_none() {
            walk.way = ways.way(&old.from, &old.goal).map_err(lost)?;
        } else {
            let done = old.travelled();
            let leg = &old.way.leg;
            let ahead = |way: &Way| {
                (leg.divergence(&way.leg.forecast, true)).is_none_or(|fork| done <= fork)
            };
            let same = ways.way(&old.from, &old.goal).ok().filter(ahead);
            if let Some(way) = same {
                walk.next = way.leg.sample(old.elapsed).1;
                walk.way = way;
            } else if old.on_road() {
                walk.from = End::Here(leg.point(done).0.xz());
                walk.way = ways.way(&walk.from, &old.goal).map_err(lost)?;
                (walk.elapsed, walk.next) = (0, 1);
            } else {
                return Err(format!("wait for carrier {id} to pass"));
            }
            if walk.phase == Phase::Walks {
                walk.until = self.next_room(id, &walk);
            }
        }
        let end = walk.stretch_end();
        if let Some(next) = &mut walk.then {
            next.way = ways.way(&end, &next.goal).map_err(lost)?;
        }
        Ok(walk)
    }

    /// Whoever walks alone or waits somewhere: who, and where they are.
    pub(super) fn walkers(&self) -> impl Iterator<Item = (usize, &Walk, DVec3)> {
        (self.agents.iter().enumerate()).filter_map(|(id, a)| {
            let walk = a.walk.as_deref()?;
            Some((id, walk, walk.position?))
        })
    }
}

/// No land at all, for an order that asks nothing of it.
#[cfg(test)]
pub(super) struct Nowhere;

#[cfg(test)]
impl Ways for Nowhere {
    fn way(&mut self, _: &End, _: &End) -> Result<Way, String> {
        Err("nowhere".into())
    }
    fn stop(&mut self, _: &Place, _: &[DVec2]) -> Result<End, String> {
        Err("nowhere".into())
    }
    fn beside(&mut self, _: DVec2, _: DVec2, _: &[DVec2]) -> Option<End> {
        None
    }
    fn roadside(&mut self, _: DVec3, _: DVec2) -> Option<DVec3> {
        None
    }
}
