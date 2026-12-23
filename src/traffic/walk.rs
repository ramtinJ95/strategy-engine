//! Someone off the job who walks alone to a place the player names, waits
//! there and is still themselves. To their crew they are not there: it sees
//! someone idle at home, and all there is to know of the way is here.
//!
//! People on foot share a road. They take it a stretch at a time, from one
//! place with room beside it to the next, unless someone comes the other way
//! along it: then they step aside there and let them by. So nobody is ever
//! on a bridge, in a gate or on a stair with someone coming at them.
use super::{
    Agent, Lane, Leg, State, Traffic, TrafficStatus, gap, priority, recall::SIDESTEP, stand::Stand,
};
use crate::{motion::End, people::PersonId};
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
/// Two people closer than this on both axes are in each other's way.
const ABREAST: f64 = 1.;
/// How many ticks someone stands before a person in their way until they go
/// back to where there is room.
const PATIENCE: u16 = 60;
/// Neither they nor whoever stands before them can make way.
const LOST: u16 = u16::MAX;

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
    /// Where on the way before this one it starts, by the tick.
    at: u64,
    then: Option<Box<Next>>,
}

/// The way someone was on when they turned off it in the middle of a stretch.
/// The place with room they passed last, or came to next, is on it.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
pub(super) struct Former {
    way: Way,
    from: End,
    goal: End,
    pub(super) at: u64,
    former: Option<Box<Former>>,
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
    /// How many ticks someone has stood in their way, or that nobody can get
    /// out of it.
    #[serde(skip)]
    pub(super) stuck: u16,
    /// Until they come to a place with room on this way.
    #[serde(skip)]
    pub(super) former: Option<Box<Former>>,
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

impl End {
    fn off_road(&self) -> bool {
        !matches!(self, End::Here(_))
    }
}

impl Walk {
    /// Someone about to set out.
    fn new(phase: Phase, [from, goal]: [End; 2], way: Way, asked: u64) -> Self {
        Self {
            phase,
            to: None,
            waits_for: None,
            position: None,
            way,
            from,
            goal,
            elapsed: 0,
            next: 1,
            until: 0,
            aside: None,
            asked,
            then: None,
            stuck: 0,
            former: None,
        }
    }

    fn travelled(&self) -> f64 {
        let trip = &self.way.leg.forecast;
        trip.goal(self.elapsed).min(trip.distance)
    }

    /// Where they set out from the next time.
    pub(super) fn here(&self) -> &End {
        match self.phase {
            Phase::Stands => &self.goal,
            _ => &self.from,
        }
    }

    /// The places beside a road they stand at or are to stand at.
    fn spots(&self) -> impl Iterator<Item = (DVec2, DVec2)> {
        let from = (self.phase == Phase::Waits).then_some(&self.from);
        (from.into_iter().chain([&self.goal]))
            .chain([self.last_goal()])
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
                self.stuck = self
                    .stuck
                    .max((self.stuck.saturating_add(1)).min(PATIENCE + 1));
                return false;
            }
            (aside.stepped, self.position, self.stuck) = (next, Some(at), 0);
            if next == 0 {
                self.aside = None;
            } else if next == OUT {
                self.phase = Phase::Waits;
            }
            return true;
        }
        let elapsed = if self.backs() {
            self.elapsed - 1
        } else {
            self.elapsed + u64::from(self.position.is_some())
        };
        if elapsed > self.until && !self.backs() {
            return false;
        }
        let (at, next, _) = self.way.leg.sample(elapsed);
        if occupied(at) {
            self.stuck = self
                .stuck
                .max((self.stuck.saturating_add(1)).min(PATIENCE + 1));
            return false;
        }
        (self.elapsed, self.next, self.position) = (elapsed, next, Some(at));
        self.stuck = 0;
        true
    }

    /// Whether they go back to where there is room.
    fn backs(&self) -> bool {
        self.until < self.elapsed
    }

    /// Send them back to the last place behind them with room to step aside,
    /// or to where they set out from. If they turned off another way since,
    /// that place is on it. Whether there is one.
    fn back_up(&mut self, free: impl Fn(DVec3) -> bool) -> bool {
        let room = |way: &Way, before: u64| {
            let mut rooms = way.room.iter().rev();
            rooms.find(|r| r.0 < before && free(r.1)).map(|r| r.0)
        };
        if let Some(tick) = room(&self.way, self.elapsed) {
            self.until = tick;
            return true;
        }
        let starts = match self.from {
            End::Door(_) => true,
            End::Beside { .. } => free(self.way.leg.forecast.points[0]),
            End::Here(_) => self.former.is_some(),
        };
        if self.elapsed > 0 || !starts || self.from.off_road() {
            self.until = 0;
            return starts;
        }
        let old = *self.former.take().expect("another way");
        let heading = |way: &Way, tick| way.leg.forecast.heading_at(way.leg.sample(tick).1);
        // Whoever turned round has it ahead on the old way.
        let ahead = heading(&self.way, 0).dot(heading(&old.way, old.at)) < 0.;
        let until = if ahead {
            (old.way.room.iter())
                .find(|r| r.0 >= old.at && free(r.1))
                .map(|r| r.0)
        } else {
            (room(&old.way, old.at + 1))
                .or((old.from.off_road() || old.former.is_some()).then_some(0))
        };
        let Some(until) = until else {
            self.former = Some(Box::new(old));
            return false;
        };
        let way = std::mem::replace(&mut self.way, old.way);
        self.then = Some(Box::new(Next {
            to: self.to.clone(),
            goal: std::mem::replace(&mut self.goal, old.goal),
            way,
            at: old.at,
            then: self.then.take(),
        }));
        (self.from, self.former) = (old.from, old.former);
        (self.elapsed, self.until) = (old.at, until);
        self.next = self.way.leg.sample(old.at).1;
        true
    }

    /// Take the next way from here on.
    fn turn_off(&mut self, next: Next) {
        let from = self.stretch_end();
        let way = std::mem::replace(&mut self.way, next.way);
        self.former = Some(Box::new(Former {
            way,
            from: std::mem::replace(&mut self.from, from),
            goal: std::mem::replace(&mut self.goal, next.goal),
            at: self.elapsed,
            former: self.former.take(),
        }));
        (self.to, self.then) = (next.to, next.then);
        (self.elapsed, self.next) = (0, 1);
    }

    /// Where they go in the end.
    pub(super) fn last_goal(&self) -> &End {
        let mut goal = &self.goal;
        let mut then = &self.then;
        while let Some(next) = then {
            (goal, then) = (&next.goal, &next.then);
        }
        goal
    }

    /// Where the next step takes them, and which way they walk there.
    fn next_step(&self) -> Option<(DVec3, DVec3)> {
        if self.phase != Phase::Walks {
            return None;
        }
        let leg = &self.way.leg;
        let here = leg.sample(self.elapsed).0;
        if let Some(aside) = &self.aside {
            let out = aside.side - here;
            let next = if aside.back {
                aside.stepped.saturating_sub(1)
            } else {
                aside.stepped + 1
            };
            let at = here + out * (f64::from(next) / f64::from(OUT));
            return Some((at, out.normalize_or_zero()));
        }
        let elapsed = if self.backs() {
            self.elapsed - 1
        } else {
            self.elapsed + u64::from(self.position.is_some())
        };
        let (at, next, _) = leg.sample(elapsed);
        let facing = leg.forecast.heading_at(next);
        Some((at, if self.backs() { -facing } else { facing }))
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

    /// What they walk from where they are to this tick of their way, onwards
    /// or back.
    fn stretch(&self, until: u64) -> Stretch<'_> {
        let leg = &*self.way.leg;
        let from = self.travelled();
        let length = leg.forecast.goal(until).min(leg.forecast.distance) - from;
        let back = length < 0.;
        let step = if self.aside.is_some() { SIDESTEP } else { 0. };
        let parts = (length.abs() * 4.).ceil().max(1.);
        let points: Vec<_> = (0..=parts as usize)
            .map(|i| length * i as f64 / parts)
            .map(|d| {
                let (p, next) = leg.point(from + d);
                let facing = leg.forecast.heading_at(next);
                (step + d.abs(), p, if back { -facing } else { facing })
            })
            .collect();
        let at = points[0].1;
        let grow = |(lo, hi): (DVec3, DVec3), p: DVec3| (lo.min(p), hi.max(p));
        Stretch {
            leg,
            back,
            bounds: points.iter().map(|p| p.1).fold((at, at), grow),
            points,
            enters: self.phase == Phase::Waits,
        }
    }

    /// Whether a crew that sets out now would meet them before they are
    /// through with the stretch they are on.
    pub(super) fn blocks(&self, lane: &Lane) -> bool {
        if self.phase != Phase::Walks {
            return false;
        }
        let stretch = self.stretch(self.until);
        lane.active_legs().any(|leg| {
            let crew = Other {
                who: 0,
                leg,
                at: 0.,
                back: false,
                rear: 0.,
                alone: None,
            };
            crew.meets(&stretch)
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
    /// The walk they are out on alone. None while they are still with their
    /// crew, on the way home before a walk too.
    pub(super) fn alone(&self) -> Option<&Walk> {
        self.walk.as_deref().filter(|w| w.position.is_some())
    }

    /// Whether they are out alone and not there yet.
    pub(super) fn under_way(&self) -> bool {
        (self.walk.as_ref()).is_some_and(|w| matches!(w.phase, Phase::Waits | Phase::Walks))
    }

    /// Whether they stand before someone and there may still be a way out.
    pub(super) fn hesitates(&self) -> bool {
        (self.walk.as_ref()).is_some_and(|w| w.phase == Phase::Walks && w.stuck != LOST)
    }

    /// Whether their crew has to do without them.
    pub(super) fn away(&self) -> bool {
        self.off || self.walk.is_some()
    }

    /// What a refusal calls them: who they are, or else their seat.
    pub(crate) fn who(&self, seat: usize) -> String {
        (self.person.as_ref()).map_or_else(|| format!("resident {seat}"), ToString::to_string)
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

/// A stretch someone wants to take: points of it, each with how far it is for
/// them and where they face there.
struct Stretch<'a> {
    leg: &'a Leg,
    back: bool,
    points: Vec<(f64, DVec3, DVec3)>,
    bounds: (DVec3, DVec3),
    /// If they are not on the road yet.
    enters: bool,
}

/// A straight piece of a leg: how far along it starts, its ends, and which way
/// it goes on the map. A riser goes nowhere.
type Piece = (f64, DVec3, DVec3, DVec3);

impl Leg {
    fn pieces(&self) -> impl Iterator<Item = Piece> {
        (self.forecast.points.windows(2).zip(&self.offsets)).map(|(s, &start)| {
            let line = s[1] - s[0];
            let facing = DVec3::new(line.x, 0., line.z).normalize_or_zero();
            (start, s[0], s[1], facing)
        })
    }

    /// How far along this leg a point of a road is, if it is on it.
    fn locate(&self, p: DVec3) -> Option<f64> {
        self.on_line(p, |_| true)
    }

    /// Whether this leg goes through here the way they face: whoever walks
    /// it is in one file with them.
    fn in_file(&self, p: DVec3, facing: DVec3, back: bool) -> bool {
        let facing = if back { -facing } else { facing };
        self.on_line(p, |f| f.dot(facing) > 0.99).is_some()
    }

    fn on_line(&self, p: DVec3, faces: impl Fn(DVec3) -> bool) -> Option<f64> {
        const NEAR: f64 = 0.3;
        let (lo, hi) = self.bounds;
        if (p - lo).cmplt(DVec3::splat(-1.)).any() || (p - hi).cmpgt(DVec3::splat(1.)).any() {
            return None;
        }
        self.pieces().find_map(|(start, a, b, facing)| {
            let t = ((p - a).dot(b - a) / a.distance_squared(b)).clamp(0., 1.);
            let gap = p - a.lerp(b, t);
            (gap.xz().length() < NEAR && gap.y.abs() < 1. && faces(facing))
                .then(|| start + a.distance(b) * t)
        })
    }
}

impl Other<'_> {
    /// Whether they are in the way of someone who takes this stretch. No two
    /// people are let into a place where neither could get past the other:
    /// anywhere their ways touch, be it a road one comes down as the other
    /// goes up, a junction or the turn to where they wait. One file is fine.
    fn meets(&self, mine: &Stretch) -> bool {
        let total = self.leg.forecast.distance;
        let along = |d: f64| if self.back { total - d } else { d };
        let at = along(self.at);
        let tail = at - self.rear - BEHIND;
        let (Some(&(start, here, facing)), Some(&(end, ..))) =
            (mine.points.first(), mine.points.last())
        else {
            return false;
        };
        // Whoever comes onto a road leaves those who are on it their place.
        if mine.enters
            && let Some((far, d)) = (mine.points.iter())
                .find_map(|&(far, p, _)| Some((far, along(self.leg.locate(p)?))))
            && tail < d
            && d - at < far + MARGIN
        {
            return true;
        }
        // How far they get before I am through, if they go first at all.
        let reach = end - start + SIDESTEP + MARGIN;
        let last = match self.alone {
            Some((until, false)) => along(until) + BEHIND,
            Some((until, true)) => (along(until) + BEHIND).max(at + reach),
            None => at + reach,
        };
        let close = |a: DVec3, b: DVec3| {
            let (lo, hi) = (a.min(b) - ABREAST, a.max(b) + ABREAST);
            mine.bounds.0.cmple(hi).all() && lo.cmple(mine.bounds.1).all()
        };
        let mut pieces = (self.leg.pieces())
            .filter(|&(first, a, b, _)| {
                let ends = (along(first), along(first + a.distance(b)));
                ends.0.max(ends.1) >= tail && ends.0.min(ends.1) <= last && close(a, b)
            })
            .peekable();
        if pieces.peek().is_none() {
            return false;
        }
        let there = self.leg.point(self.at.max(0.));
        let ahead = self.leg.forecast.heading_at(there.1);
        let ahead = if self.back { -ahead } else { ahead };
        // Two who are in one file part without getting in each other's way,
        // unless one turns round on the other.
        let file = self.leg.in_file(here, facing, self.back)
            || mine.leg.in_file(there.0, ahead, mine.back);
        // How far it is for me until I am through, and for them to get there.
        let mut touch: Option<(f64, f64)> = None;
        for (first, a, b, facing) in pieces {
            let length = a.distance(b);
            let facing = if self.back { -facing } else { facing };
            for &(far, p, heading) in &mine.points {
                let t = ((p - a).dot(b - a) / (length * length)).clamp(0., 1.);
                let q = a.lerp(b, t);
                let d = along(first + length * t);
                let gap = (p - q).abs();
                let apart = gap.x.max(gap.z) >= ABREAST || gap.y >= 1.;
                if apart
                    || !(tail..=last).contains(&d)
                    || file && heading.dot(facing) > -0.1
                    || touch.is_some_and(|t| far <= t.0 && d >= t.1)
                    || self.leg.in_file(p, heading, self.back)
                    || mine.leg.in_file(q, facing, mine.back)
                {
                    continue;
                }
                let (through, until) = touch.unwrap_or((far, d));
                touch = Some((through.max(far), until.min(d)));
            }
        }
        touch.is_some_and(|(through, d)| {
            let near = d - at < through + SIDESTEP + MARGIN;
            match self.alone {
                Some((until, goes_first)) => along(until) > d - BEHIND || goes_first && near,
                None => near,
            }
        })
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
            return Err("people do not give way to each other in this trial".into());
        }
        let a = (self.agents.get(id)).ok_or_else(|| format!("unknown resident {id}"))?;
        if !a.off {
            return Err("Take them off the job first".into());
        }
        let taken: Vec<_> = self.claimed(id).collect();
        let goal = ways.stop(&to, &taken)?;
        self.head_for(id, Some(to.clone()), goal, ways)?;
        let walk = self.agents[id].walk.as_ref().expect("sent");
        Ok(Sent {
            tick: self.tick,
            to,
            outcome: match walk.phase {
                Phase::Pending => Outcome::HomeFirst,
                Phase::Waits if walk.waits_for.is_some() => Outcome::WaitsForRoad,
                Phase::Walks => Outcome::TurnsOff,
                _ => Outcome::SetsOut,
            },
        })
    }

    /// Before the first tick: whoever has their work at a building and lives
    /// in another sets out from home. Those without a house are there.
    pub(crate) fn come_to_work(
        &mut self,
        home: impl Fn(&PersonId) -> Option<String>,
        ways: &mut impl Ways,
    ) -> Result<(), String> {
        let board = self.supply.as_ref().ok_or("start a supply trial first")?;
        if !board.right_of_way {
            return Ok(());
        }
        let carriers = board.choices.len();
        for a in self.agents.iter_mut().filter(|a| a.lane >= carriers) {
            let site = &self.lanes[a.lane].flow.from;
            let Some((who, home)) = a.person.as_ref().and_then(|p| Some((p, home(p)?))) else {
                continue;
            };
            if home == *site {
                continue;
            }
            let ends = [home, site.clone()].map(End::Door);
            let way = (ways.way(&ends[0], &ends[1]))
                .map_err(|why| format!("{who} cannot come to work: {why}"))?;
            a.walk = Some(Box::new(Walk::new(Phase::Waits, ends, way, self.tick)));
        }
        self.settle_roads();
        Ok(())
    }

    /// Someone taken off the job on the way to it stays by the road where
    /// they are, or by the house they have not left yet. Where there is no
    /// room to stand they walk on, and are at their work without doing it.
    pub(super) fn stop_short(&mut self, id: usize, ways: &mut impl Ways) {
        let walk = self.agents[id].walk.as_deref().filter(|w| w.to.is_none());
        let to = match walk.map(|w| (w.position, w.here())) {
            Some((Some(p), _)) => Place::Road([p.x, p.z]),
            Some((None, End::Door(house))) => Place::Site(house.clone()),
            _ => return,
        };
        let _no_room = self.send(id, to, ways);
    }

    /// Back home, to the crew. Whether they are out and have to walk.
    pub(super) fn call_home(&mut self, id: usize, ways: &mut impl Ways) -> Result<bool, String> {
        let a = &mut self.agents[id];
        let Some(walk) = &a.walk else {
            return Ok(false);
        };
        let home = End::Door(self.lanes[a.lane].flow.from.clone());
        // Not out of the door yet. It may be the one of their own house.
        if walk.position.is_none() && *walk.here() == home {
            a.walk = None;
            self.settle_roads();
            return Ok(false);
        }
        if *walk.last_goal() != home {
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
                let phase = if a.state == State::Idle {
                    Phase::Waits
                } else {
                    Phase::Pending
                };
                let way = ways.way(&from, &goal)?;
                // Whoever waits already keeps their turn.
                let asked =
                    (old.filter(|w| w.phase == Phase::Waits)).map_or(self.tick, |w| w.asked);
                Walk {
                    to,
                    position: old.and_then(|w| w.position),
                    ..Walk::new(phase, [from, goal], way, asked)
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
                stuck: 0,
                former: Some(Box::new(Former {
                    way: old.way.clone(),
                    from: old.from.clone(),
                    goal: old.goal.clone(),
                    at: old.elapsed,
                    former: old.former.clone(),
                })),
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
            at: old.until,
            then: None,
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
                        back: walk.backs(),
                        rear: 0.,
                        alone: Some((
                            walk.way.leg.forecast.goal(walk.until),
                            (walk.asked, who) < (asked, id),
                        )),
                    });
                }
                let lane = &self.lanes[a.lane];
                // A crew that lets another through is not on its way yet. One
                // that only waits for someone alone is next.
                let stays = lane.yield_to.is_some() || lane.held && a.position.is_none();
                if matches!(a.state, State::Idle | State::Arrived) || stays {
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
        let stretch = walk.stretch(until);
        let here = walk.position.unwrap_or(stretch.points[0].1);
        (self.others(id, walk.asked))
            .filter(|other| other.meets(&stretch))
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
        let mut blocked = Vec::new();
        for (id, a) in self.agents.iter_mut().enumerate() {
            let Some(walk) = &mut a.walk else { continue };
            if walk.phase == Phase::Pending && a.state == State::Idle {
                (walk.phase, any) = (Phase::Waits, true);
            }
            let at_end =
                walk.phase == Phase::Walks && walk.aside.is_none() && walk.elapsed == walk.until;
            if walk.stuck > PATIENCE {
                blocked.push((walk.asked, id));
            } else if at_end && walk.elapsed == 0 && walk.former.is_some() {
                // Back where they turned off: the room is further on.
                blocked.push((walk.asked, id));
            } else if walk.phase == Phase::Waits || at_end {
                looks.push((walk.asked, id));
            }
        }
        if any {
            self.settle_roads();
        }
        // The rule lets no two people come at each other. Should they stand
        // face to face all the same, whoever is off the job makes way, the
        // one sent last first.
        blocked.sort_unstable();
        for (_, id) in blocked.into_iter().rev() {
            self.make_way(id);
        }
        for id in 0..self.agents.len() {
            if self.agents[id].recall.is_some() {
                let trailed = self.trailed(id);
                self.agents[id].recall.as_mut().expect("some").trailed = trailed;
            }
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

    /// Whether someone out alone is on a stretch of the road that this one
    /// would come back over, now that they turn round.
    pub(super) fn trailed(&self, id: usize) -> bool {
        let a = &self.agents[id];
        if a.position.is_none() {
            return false;
        }
        let leg = self.lanes[a.lane].leg_for(a);
        let trip = &leg.forecast;
        let turned = Other {
            who: id,
            leg,
            at: trip.goal(a.elapsed).min(trip.distance),
            back: true,
            rear: 0.,
            alone: None,
        };
        (self.agents.iter())
            .filter_map(|a| a.walk.as_deref())
            .any(|w| w.phase == Phase::Walks && turned.meets(&w.stretch(w.until)))
    }

    /// Who stands where someone's next step would take them.
    fn before(&self, id: usize) -> Option<usize> {
        let a = &self.agents[id];
        let lane = &self.lanes[a.lane];
        let at = match a.walk.as_deref().filter(|w| w.position.is_some()) {
            Some(walk) => walk.next_step()?.0,
            None => {
                let on = u64::from(a.position.is_some());
                let step = if a.withdrawn() {
                    a.elapsed.saturating_sub(1)
                } else {
                    a.elapsed + on
                };
                lane.leg_for(a).sample(step).0
            }
        };
        let room = gap(lane.leg.forecast.size);
        (self.agents.iter().enumerate())
            .filter(|(who, _)| *who != id)
            .filter_map(|(who, b)| Some((who, b.at()?)))
            .filter(|(_, p)| (*p - at).abs().cmplt(room).all())
            .min_by(|a, b| a.1.distance(at).total_cmp(&b.1.distance(at)))
            .map(|(who, _)| who)
    }

    /// Someone has stood before another for too long. Either they or the
    /// other goes back to where there is room.
    fn make_way(&mut self, id: usize) {
        let walk = self.agents[id].walk.as_mut().expect("on the way");
        if let Some(aside) = &mut walk.aside {
            // Not this way out, or not back onto the road yet.
            if aside.stepped == 0 {
                walk.aside = None;
            } else {
                aside.back = !aside.back;
            }
            walk.stuck = 0;
            return;
        }
        let onward = walk.stuck <= PATIENCE;
        let (_, facing) = walk.next_step().expect("walks");
        let other = self.before(id);
        let turns = |a: &Agent| match a.walk.as_deref() {
            Some(w) => w.next_step().map(|(_, d)| d),
            None if a.position.is_some() => {
                let lane = &self.lanes[a.lane];
                let ahead = lane.leg_for(a).forecast.heading_at(a.next);
                Some(if a.withdrawn() { -ahead } else { ahead })
            }
            None => None,
        };
        let done = match other {
            _ if onward => self.retreat(id, &mut Vec::new()),
            // They are gone, or on their way out of it.
            None => true,
            Some(who)
                if (self.agents[who].walk.as_deref()).is_some_and(|w| {
                    w.phase == Phase::Walks && (w.backs() || w.aside.is_some())
                }) =>
            {
                true
            }
            // In one file: whoever stops the other sees to it.
            Some(who) if turns(&self.agents[who]).is_some_and(|d| d.dot(facing) > 0.5) => false,
            Some(who) => self.retreat(id, &mut Vec::new()) || self.retreat(who, &mut Vec::new()),
        };
        let walk = self.agents[id].walk.as_mut().expect("on the way");
        if walk.backs() {
            walk.waits_for = other.or(walk.waits_for);
        }
        walk.stuck = if done { 0 } else { LOST };
    }

    /// Send someone back to where there is room, and first whoever comes up
    /// behind them, however many. Whether they all can.
    fn retreat(&mut self, id: usize, asked: &mut Vec<usize>) -> bool {
        if asked.contains(&id) {
            return true;
        }
        asked.push(id);
        let Some(walk) = self.agents[id].walk.clone() else {
            return false;
        };
        if walk.phase != Phase::Walks || walk.aside.is_some() || walk.backs() {
            // Off the road, or soon.
            return true;
        }
        loop {
            let mut walk = walk.clone();
            let taken: Vec<_> = self.claimed(id).collect();
            let free = |side: DVec3| {
                (taken.iter()).all(|p| (p - side.xz()).abs().max_element() >= SIDESTEP)
            };
            if !walk.back_up(free) {
                return false;
            }
            let stretch = walk.stretch(walk.until);
            let behind = (self.others(id, walk.asked))
                .filter(|o| !asked.contains(&o.who) && o.meets(&stretch))
                .map(|o| o.who)
                .next();
            let Some(who) = behind else {
                walk.stuck = 0;
                self.agents[id].walk = Some(walk);
                return true;
            };
            // They choose their place first.
            if !self.retreat(who, asked) {
                return false;
            }
        }
    }

    fn go_on(&self, id: usize, walk: &mut Walk) {
        let room = walk.way.room.iter().find(|r| r.0 == walk.elapsed);
        let side = room.map(|r| r.1);
        if walk.phase == Phase::Walks
            && let Some(next) = walk.then.take_if(|n| n.at == walk.elapsed)
        {
            walk.turn_off(*next);
        } else if side.is_some() {
            walk.former = None;
        }
        if walk.phase == Phase::Walks && walk.elapsed == 0 && side.is_none() && walk.from.off_road()
        {
            // Back where they set out from.
            walk.phase = Phase::Waits;
            if matches!(walk.from, End::Door(_)) {
                walk.position = None;
            }
        }
        let mut until = self.next_room(id, walk);
        if let Some(next) = &walk.then {
            until = until.min(next.at);
        }
        walk.waits_for = self.in_the_way(id, walk, until);
        if walk.waits_for.is_none() {
            (walk.until, walk.phase) = (until, Phase::Walks);
            if let Some(aside) = &mut walk.aside {
                aside.back = true;
            }
        } else if walk.phase == Phase::Walks {
            // Back at a turning in the middle of a stretch there is no room:
            // `former` tells where the nearest is.
            walk.until = walk.elapsed;
            walk.aside = side.map(|side| Aside {
                side,
                stepped: 0,
                back: false,
            });
            debug_assert!(side.is_some() || walk.former.is_some());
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
                (walk.to, walk.way, walk.then) = (next.to, next.way, next.then);
                walk.former = None;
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
                return Err((id, format!("wait for {} to pass", a.who(id))));
            }
        }
        self.settle_roads();
        Ok(())
    }

    fn keep(&self, id: usize, old: Walk, ways: &mut impl Ways) -> Result<Walk, String> {
        let who = self.agents[id].who(id);
        for (road, side) in old.spots() {
            let same = |end| matches!(end, End::Beside { side: s, .. } if s.distance(side) < 1e-6);
            let out = (side - road).normalize_or_zero();
            if !ways.beside(road, out, &[]).is_some_and(same) {
                let there = old.position.is_some_and(|p| p.xz().distance(side) < 1e-6);
                let verb = if there { "stands" } else { "is to stand" };
                return Err(format!("{who} {verb} there"));
            }
        }
        if let Some(aside) = &old.aside {
            let road = old.way.leg.sample(old.elapsed).0;
            let out = (aside.side - road).xz().normalize_or_zero();
            let same = |end| matches!(end, End::Beside { side, .. } if side.distance(aside.side.xz()) < 1e-6);
            if !ways.beside(road.xz(), out, &[]).is_some_and(same) {
                return Err(format!("{who} stands there"));
            }
        }
        let mut walk = old.clone();
        let lost = |_| format!("{who} would have no way");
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
                return Err(format!("wait for {who} to pass"));
            }
            if walk.phase == Phase::Walks {
                walk.until = self.next_room(id, &walk);
            }
        }
        // The way they turned off may be gone.
        walk.former = None;
        if walk.then.is_some() {
            let goal = walk.last_goal().clone();
            walk.then = Some(Box::new(Next {
                to: walk.to.clone(),
                way: ways.way(&walk.stretch_end(), &goal).map_err(lost)?,
                goal,
                at: walk.until,
                then: None,
            }));
        }
        Ok(walk)
    }

    /// Who stands in someone's way, when nobody can move.
    #[cfg(feature = "viewer")]
    pub(crate) fn held_up_by(&self, id: usize) -> Option<usize> {
        self.before(id)
    }

    /// Someone off the job whom others hold up, when nobody can move.
    #[cfg(feature = "viewer")]
    pub(crate) fn holds_up(&self) -> Option<usize> {
        let lost = |a: &Agent| a.walk.as_ref().is_some_and(|w| w.stuck == LOST);
        (self.status == TrafficStatus::Stalled).then(|| self.agents.iter().position(lost))?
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
