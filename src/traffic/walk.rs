//! Someone off the job who walks alone to a place the player names, waits
//! there and is still themselves. To their crew they are not there: it sees
//! someone idle at home, and all there is to know of the way is here.
//!
//! The rules of the road are the crews' own. One person is a file of one:
//! they ask for the whole way, let those who asked before them through, and
//! keep the road until they are off it. Nobody ever stops on a road.
use super::{Agent, Lane, Leg, State, Traffic, TrafficStatus, priority, stand::Stand};
use crate::motion::End;
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// How far apart to look for somewhere to stand along a road.
pub(crate) const STATION: f64 = 0.5;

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

/// A way along the roads, and where on it the road itself starts and ends:
/// before and after that they are on a door path or step aside.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
pub(crate) struct Way {
    pub(super) leg: Arc<Leg>,
    road: (f64, f64),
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
    /// When they asked for the road.
    #[serde(skip)]
    pub(super) asked: u64,
    /// Sent elsewhere on the way: where they go from the goal.
    #[serde(skip)]
    pub(super) then: Option<Box<Next>>,
}

/// What someone does first about an order to go somewhere.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// They walk home with their crew first.
    HomeFirst,
    /// They wait until the road is free.
    WaitsForRoad,
    SetsOut,
    /// They turn to the new place where there is room, on the way they walk.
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
    pub(crate) fn new(leg: Arc<Leg>, [on, off]: [DVec2; 2]) -> Result<Self, String> {
        let at = |p: DVec2| move |q: &DVec3| q.xz().distance(p) < 1e-3;
        let points = &leg.forecast.points;
        let (first, last) = (points.iter().position(at(on)))
            .zip(points.iter().rposition(at(off)))
            .ok_or("the way misses its road")?;
        let road = (leg.offsets[first], leg.offsets[last]);
        Ok(Self { leg, road })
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
        let elapsed = self.elapsed + u64::from(self.position.is_some());
        let (at, next, _) = self.way.leg.sample(elapsed);
        if occupied(at) {
            return false;
        }
        (self.elapsed, self.next, self.position) = (elapsed, next, Some(at));
        true
    }

    fn there(&self) -> bool {
        self.phase == Phase::Walks
            && self.position.is_some()
            && self.elapsed >= self.way.leg.forecast.tick
    }

    pub(super) fn stand(&self) -> Option<Stand> {
        let trip = &self.way.leg.forecast;
        let walks = self.phase == Phase::Walks;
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

impl Lane {
    fn holds(&self, leg: &Leg) -> bool {
        self.active > self.arrived
            && !self.waits()
            && self.active_legs().any(|l| leg.shares_road(l))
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
        let taken: Vec<_> = (self.agents.iter().enumerate())
            .filter(|(i, _)| *i != id)
            .filter_map(|(_, a)| a.walk.as_ref())
            .flat_map(|w| w.spots().map(|s| s.1))
            .collect();
        let goal = ways.stop(&to, &taken)?;
        self.head_for(id, Some(to.clone()), goal, &taken, ways)?;
        let walk = self.agents[id].walk.as_ref().expect("sent");
        Ok(Sent {
            tick: self.tick,
            resident: id,
            to,
            outcome: match walk.phase {
                Phase::Pending => Outcome::HomeFirst,
                Phase::Waits => Outcome::WaitsForRoad,
                _ if walk.then.is_some() => Outcome::TurnsOff,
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
            self.head_for(id, None, home, &[], ways)?;
        }
        Ok(true)
    }

    fn head_for(
        &mut self,
        id: usize,
        to: Option<Place>,
        goal: End,
        taken: &[DVec2],
        ways: &mut impl Ways,
    ) -> Result<(), String> {
        let a = &self.agents[id];
        let old = a.walk.as_deref();
        let walk = if let Some(walk) = old.filter(|w| w.phase == Phase::Walks) {
            self.turn_to(id, walk, to, goal, taken, ways)?
        } else {
            let home = End::Door(self.lanes[a.lane].flow.from.clone());
            let out = old.filter(|w| w.phase != Phase::Pending);
            let from = out.map_or(&home, |w| w.here()).clone();
            if from == goal {
                let mut walk = out.expect("nobody is sent home from there").clone();
                walk.to = to;
                if walk.phase == Phase::Waits {
                    // They stay after all, and look at the road again.
                    walk.way = ways.way(&home, &goal)?;
                    walk.elapsed = walk.way.leg.forecast.tick;
                    walk.next = walk.way.leg.forecast.points.len() - 1;
                    (walk.phase, walk.goal, walk.from) = (Phase::Stands, goal, home);
                }
                walk
            } else {
                Walk {
                    phase: if a.state == State::Idle {
                        Phase::Waits
                    } else {
                        Phase::Pending
                    },
                    to,
                    position: out.and_then(|w| w.position),
                    way: ways.way(&from, &goal)?,
                    from,
                    goal,
                    elapsed: 0,
                    next: 1,
                    // Whoever waits already keeps their turn.
                    asked: (old.filter(|w| w.phase == Phase::Waits)).map_or(self.tick, |w| w.asked),
                    then: None,
                }
            }
        };
        self.agents[id].walk = Some(Box::new(walk));
        self.settle_roads();
        self.status = TrafficStatus::Running;
        Ok(())
    }

    /// Someone on a road is told to go elsewhere. They turn where they are if
    /// that meets nobody who has the road. Otherwise they step aside at the
    /// next place on their own way, which they have to themselves, and ask
    /// from there. With no such place they first walk to its end.
    fn turn_to(
        &self,
        id: usize,
        walk: &Walk,
        to: Option<Place>,
        goal: End,
        taken: &[DVec2],
        ways: &mut impl Ways,
    ) -> Result<Walk, String> {
        let done = walk.travelled();
        let (on, off) = walk.way.road;
        let aside = done < on;
        let ground = |d: f64| walk.way.leg.point(d).0.xz();
        // Whoever has not reached the road yet comes the same way to it.
        let origin = if aside {
            walk.from.clone()
        } else {
            End::Here(ground(done))
        };
        let start = Walk {
            from: origin.clone(),
            elapsed: if aside { walk.elapsed } else { 0 },
            next: if aside { walk.next } else { 1 },
            then: None,
            ..walk.clone()
        };
        if done < off {
            if origin != goal {
                let way = ways.way(&origin, &goal)?;
                if self.free(id, &way.leg) {
                    return Ok(Walk {
                        to,
                        goal,
                        way,
                        ..start
                    });
                }
            } else {
                // Back in at the door they are coming out of: they turn round
                // on reaching the road.
                let turn = End::Here(ground(on));
                return Ok(Walk {
                    way: ways.way(&origin, &turn)?,
                    then: Some(Box::new(Next {
                        way: ways.way(&turn, &goal)?,
                        to: to.clone(),
                        goal,
                    })),
                    goal: turn,
                    to,
                    ..start
                });
            }
            let mut d = done.max(on);
            while d < off {
                let (at, next) = walk.way.leg.point(d);
                let out = walk.way.leg.forecast.heading_at(next).xz().perp();
                let spot = [out, -out]
                    .iter()
                    .find_map(|&out| ways.beside(at.xz(), out, taken));
                if let Some(spot) = spot {
                    return Ok(Walk {
                        way: ways.way(&origin, &spot)?,
                        then: Some(Box::new(Next {
                            way: ways.way(&spot, &goal)?,
                            to: to.clone(),
                            goal,
                        })),
                        goal: spot,
                        to,
                        ..start
                    });
                }
                d += STATION;
            }
        }
        if matches!(walk.goal, End::Here(_)) {
            return Err("There is no room to turn here · Try again farther on".into());
        }
        let then = if walk.goal == goal {
            None
        } else {
            Some(Box::new(Next {
                way: ways.way(&walk.goal, &goal)?,
                to: to.clone(),
                goal,
            }))
        };
        Ok(Walk {
            to,
            then,
            ..walk.clone()
        })
    }

    /// Whether nobody else who has the road now is on any of this way.
    fn free(&self, id: usize, leg: &Leg) -> bool {
        !self.lanes.iter().any(|l| l.holds(leg))
            && !(self.agents.iter().enumerate())
                .filter(|(i, _)| *i != id)
                .filter_map(|(_, a)| a.walk.as_ref())
                .any(|w| w.phase == Phase::Walks && w.way.leg.shares_road(leg))
    }

    /// Someone's way starts or ends. Who has the road, and who moves together.
    fn settle_roads(&mut self) {
        let out = |a: &Agent| (a.walk.as_ref()).is_some_and(|w| w.phase != Phase::Pending);
        self.districts
            .join(self.agents.iter().any(out), &self.lanes);
        if self.supply.as_ref().is_some_and(|b| b.right_of_way) {
            priority::admit(&mut self.lanes, &mut self.agents, None);
        }
    }

    /// Before a tick: whoever is home now asks for the road.
    pub(super) fn set_out(&mut self) {
        let mut any = false;
        for a in &mut self.agents {
            if a.state == State::Idle
                && let Some(walk) = &mut a.walk
                && walk.phase == Phase::Pending
            {
                (walk.phase, walk.asked, any) = (Phase::Waits, self.tick, true);
            }
        }
        if any {
            self.settle_roads();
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
                // On the road still, they turn round on what they have.
                walk.phase = match walk.goal {
                    End::Here(_) => Phase::Walks,
                    _ => Phase::Waits,
                };
                walk.from = std::mem::replace(&mut walk.goal, next.goal);
                (walk.to, walk.way) = (next.to, next.way);
                (walk.elapsed, walk.next, walk.asked) = (0, 1, self.tick);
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
                && !self.free(id, &walk.way.leg)
            {
                return Err((id, format!("wait for carrier {id} to pass")));
            }
        }
        if self.agents.iter().any(|a| a.walk.is_some()) {
            self.settle_roads();
        }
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
        let mut walk = old.clone();
        let lost = |_| format!("carrier {id} would have no way");
        match old.phase {
            Phase::Stands => {
                let home = End::Door(self.lanes[self.agents[id].lane].flow.from.clone());
                ways.way(&old.goal, &home).map_err(lost)?;
            }
            Phase::Pending | Phase::Waits => {
                walk.way = ways.way(&old.from, &old.goal).map_err(lost)?;
            }
            Phase::Walks => {
                let done = old.travelled();
                let leg = &old.way.leg;
                let ahead = |way: &Way| {
                    (leg.divergence(&way.leg.forecast, true)).is_none_or(|fork| done <= fork)
                };
                let same = ways.way(&old.from, &old.goal).ok().filter(ahead);
                if let Some(way) = same {
                    walk.next = way.leg.sample(old.elapsed).1;
                    walk.way = way;
                } else if (old.way.road.0..old.way.road.1).contains(&done) {
                    walk.from = End::Here(leg.point(done).0.xz());
                    walk.way = ways.way(&walk.from, &old.goal).map_err(lost)?;
                    (walk.elapsed, walk.next) = (0, 1);
                } else {
                    return Err(format!("wait for carrier {id} to pass"));
                }
            }
        }
        if let Some(next) = &mut walk.then {
            next.way = ways.way(&old.goal, &next.goal).map_err(lost)?;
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
