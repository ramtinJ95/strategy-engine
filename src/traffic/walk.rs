//! Someone off the job who walks alone to a place the player names, waits
//! there and is still themselves. To their crew they are not there: it sees
//! someone idle at home, and all there is to know of the way is here.
//!
//! People on foot share a road. They take it a stretch at a time, from one
//! place with room beside it to the next, unless someone comes the other way
//! along it: then they step aside there and let them by. So nobody is ever
//! on a bridge, in a gate or on a stair with someone coming at them.
use super::{
    Agent, Denied, Lane, Leg, State, Traffic, TrafficStatus, build, gap, priority,
    recall::{self, SIDESTEP},
    stand::Stand,
};
use crate::{Kind, motion::End, people::PersonId, regions::Doing, state::state};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc};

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
    /// A point of the ground, [x,z]: beside the road if there is one.
    #[serde(alias = "road")]
    Ground([f64; 2]),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Still on the way home with the crew. They set out from there.
    Pending,
    /// Off the road until those who asked for it before them are through.
    Waits,
    Walks,
    /// There, or as far as they can go: see `Walk::barred`.
    Stands,
}

/// A way along the roads and over open ground, where on it those start and
/// end (before and after that they are on a door path or step aside), and
/// where along it there is room to step aside, by the tick they get there.
/// Who stood about when it was looked for says whether an edit changed it.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
pub(crate) struct Way {
    pub(super) leg: Arc<Leg>,
    road: (f64, f64),
    room: Arc<[(u64, DVec3)]>,
    past: Arc<[DVec2]>,
    /// Where it turns, how far along that is, and whether they come there
    /// over open ground.
    turns: Arc<[(f64, DVec2, bool)]>,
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
    pub(crate) way: Way,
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
    /// An edit left them no way to where they were sent. They stop where they
    /// are, and go on once another edit opens one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub barred: bool,
}

state!(plain Place, Phase);
state!(Way { kept: leg, road, room, past, turns; });
state!(Aside { kept: side, stepped, back; });
state!(Next { kept: to, goal, way, at, then; });
state!(Former { kept: way, from, goal, at, former; });
state!(Walk {
    kept: phase, to, waits_for, position, from, goal, way, elapsed, next, until, aside, asked,
        then, stuck, former, barred;
});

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

/// The way someone would take to a place: what an order to go there does,
/// before it is given.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Outlook {
    pub resident: crate::people::PersonId,
    pub to: Place,
    /// From where they set out to where they stop, on the ground.
    #[schemars(with = "Vec<[f64; 3]>")]
    pub points: Vec<DVec3>,
    pub refusal: Option<String>,
}

/// Where somebody would be put, by the same command given to a copy of the
/// trial, or why nobody would be.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Landing {
    pub kind: Kind,
    /// Where they were to be put.
    pub at: [f64; 2],
    /// Where they would stand.
    pub spot: Option<[f64; 2]>,
    pub refusal: Option<String>,
}

/// How near someone's middle comes to another's as they pass where that one
/// stands.
pub(crate) const PAST: f64 = super::LOADED_WIDTH + super::RESERVE;

/// The ground others stand on or are to stand on, and the ways they have yet
/// to go. Nobody is to stand on the one or walk over the other: off the roads
/// nothing else keeps them apart.
#[derive(Default)]
pub(crate) struct Claims {
    pub spots: Vec<DVec2>,
    ways: Vec<Ahead>,
    /// Where crews leave the roads, now or on a later trip.
    crews: Vec<[DVec2; 2]>,
    /// Who is not to be walked into by somebody who asks for no way.
    pub bodies: Vec<DVec2>,
}

/// The way someone has yet to go, and the box round it.
struct Ahead {
    line: Vec<DVec2>,
    bounds: (DVec2, DVec2),
}

impl Ahead {
    fn new(line: Vec<DVec3>) -> Self {
        let line: Vec<_> = line.into_iter().map(|p| p.xz()).collect();
        let none = (DVec2::INFINITY, DVec2::NEG_INFINITY);
        let grow = |(lo, hi): (DVec2, DVec2), p: &DVec2| (lo.min(*p), hi.max(*p));
        Self {
            bounds: line.iter().fold(none, grow),
            line,
        }
    }

    /// Whether whoever goes this way runs into someone who stands here.
    fn meets(&self, p: DVec2) -> bool {
        let (lo, hi) = self.bounds;
        (p - lo).min_element() > -PAST
            && (hi - p).min_element() > -PAST
            && self.line.windows(2).any(|l| passes([l[0], l[1]], p, PAST))
    }
}

/// What one person needs of the ground, see [`Claims`].
struct Need {
    spots: Vec<DVec2>,
    way: Ahead,
}

impl Claims {
    /// Whether someone can stand here for as long as they like, this far from
    /// anyone else who stands.
    pub fn leave(&self, p: DVec2, room: f64) -> bool {
        apart(&self.spots, p, room)
            && !self.ways.iter().any(|way| way.meets(p))
            && !crossed(&self.crews, p)
    }

    /// Whether someone who goes straight from here to there runs into
    /// somebody. Away from whom they stand close to they do not.
    pub fn bumps(&self, from: DVec2, to: DVec2) -> bool {
        let nearer = |p: DVec2| {
            let along = (p - from).dot(to - from) / from.distance_squared(to).max(1e-9);
            from.lerp(to, along.clamp(0., 1.)).distance(p) < from.distance(p) - 1e-6
        };
        self.bodies
            .iter()
            .any(|&p| passes([from, to], p, PAST) && nearer(p))
    }

    /// The same for someone who steps aside to here from their way at `road`.
    pub fn aside(&self, road: DVec3, side: DVec3) -> bool {
        self.leave(side.xz(), SIDESTEP) && steps_to(&self.spots, road.xz(), side.xz())
    }
}

/// Whether someone on their way at `road` can step aside to here and back
/// past everybody who stands.
fn steps_to(spots: &[DVec2], road: DVec2, side: DVec2) -> bool {
    apart(spots, side, SIDESTEP) && !spots.iter().any(|&p| passes([road, side], p, PAST))
}

/// Whether a crew on one of these ways runs into whoever stands here.
fn crossed(crews: &[[DVec2; 2]], p: DVec2) -> bool {
    crews.iter().any(|&leg| passes(leg, p, PAST))
}

fn apart(spots: &[DVec2], p: DVec2, room: f64) -> bool {
    (spots.iter()).all(|q| (p - q).abs().max_element() >= room)
}

/// Whether someone who walks from `a` to `b` comes nearer than this to whoever
/// stands at `p`.
pub(crate) fn passes([a, b]: [DVec2; 2], p: DVec2, room: f64) -> bool {
    let (from, line) = (a - p, b - a);
    let mut t = (0_f64, 1_f64);
    for axis in 0..2 {
        if line[axis].abs() < 1e-9 {
            if from[axis].abs() >= room {
                return false;
            }
            continue;
        }
        let [u, v] = [-room, room].map(|edge| (edge - from[axis]) / line[axis]);
        t = (t.0.max(u.min(v)), t.1.min(u.max(v)));
    }
    t.0 < t.1
}

/// What the land has to say about a walk.
pub(crate) trait Ways {
    /// The cheapest open way, along the roads or off them, past those who
    /// stand.
    fn way(&mut self, kind: Kind, from: &End, to: &End, others: &Claims) -> Result<Way, String>;
    /// The same way on the land as it is now, if they can still go there.
    fn again(&mut self, kind: Kind, ends: [&End; 2], old: &Way) -> Option<Way>;
    /// Whether they can still go this part of a way, between two distances
    /// along it.
    fn still(&mut self, kind: Kind, ends: [&End; 2], old: &Way, part: (f64, f64)) -> bool;
    /// The next question is about someone else, and may cost as much again.
    fn anew(&mut self);
    /// Somewhere to stand by a place, in nobody's way.
    fn stop(&mut self, kind: Kind, place: &Place, others: &Claims) -> Result<End, String>;
    /// Whether someone who stands at `side` of a point of their way still can,
    /// and get there and back.
    fn holds(&mut self, kind: Kind, road: DVec2, side: DVec2) -> bool;
    /// Whether someone can stand here, off every road.
    fn stands(&mut self, kind: Kind, at: DVec2) -> bool;
    /// Whether the land leaves someone who is here any way off.
    fn leaves(&mut self, kind: Kind, at: DVec2) -> bool;
    /// Whether a building stands over this place.
    fn within_walls(&mut self, kind: Kind, at: DVec2) -> bool;
    /// The nearest place off everything where someone can stand, as the crow
    /// flies: one with a way `to` there, if there is any.
    fn off(&mut self, kind: Kind, at: DVec2, to: Option<&End>, others: &Claims) -> Option<End>;
    /// The way of a crew, for one of them who goes on alone.
    fn crew(&mut self, kind: Kind, leg: &Arc<Leg>) -> Option<Way>;
    /// The middle of a body that stands here.
    fn ground(&mut self, at: DVec2) -> Result<DVec3, String>;
    /// The ground beside someone in the middle of a road, if they can step
    /// onto it.
    fn roadside(&mut self, road: DVec3, side: DVec2) -> Option<DVec3>;
}

impl Way {
    /// A compiled leg that comes onto the road and leaves it at these points.
    pub(crate) fn new(
        leg: Arc<Leg>,
        turns: impl Iterator<Item = (DVec2, bool)>,
        past: &[DVec2],
        mut beside: impl FnMut(DVec2, DVec2) -> Option<DVec3>,
    ) -> Result<Self, String> {
        let mut points = leg.forecast.points.iter().zip(&leg.offsets);
        let mut turned = |(at, open): (DVec2, bool)| {
            let (_, &far) = points.clone().find(|(p, _)| p.xz().distance(at) < 1e-3)?;
            points.find(|(_, d)| **d >= far);
            Some((far, at, open))
        };
        let turns: Arc<[_]> =
            (turns.map(&mut turned).collect::<Option<_>>()).ok_or("the way misses its road")?;
        let (Some(first), Some(last)) = (turns.first(), turns.last()) else {
            return Err("a way needs ends".into());
        };
        let road = (first.0, last.0);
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
        Ok(Self {
            leg,
            road,
            room,
            past: past.into(),
            turns,
        })
    }

    pub(crate) fn turns(&self) -> impl Iterator<Item = (DVec2, bool)> {
        self.turns.iter().map(|t| (t.1, t.2))
    }

    pub(crate) fn past(&self) -> &[DVec2] {
        &self.past
    }

    /// The places it turns at between two distances along it, and those two.
    pub(crate) fn part(&self, (from, to): (f64, f64)) -> Vec<(DVec2, bool)> {
        let (from, to) = (from.max(self.road.0), to.min(self.road.1));
        let end = |d: f64| self.leg.point(d).0.xz();
        let mut part = vec![(end(from), false)];
        for turn in self.turns.iter().skip_while(|t| t.0 <= from) {
            if turn.0 >= to {
                part.push((end(to), turn.2));
                break;
            }
            part.push((turn.1, turn.2));
        }
        part
    }

    /// Where there is room to step aside at this tick.
    fn room_at(&self, tick: u64) -> Option<DVec3> {
        self.room.iter().find(|r| r.0 == tick).map(|r| r.1)
    }

    pub(crate) fn metres(&self) -> f64 {
        self.leg.forecast.distance
    }

    /// Of someone who stands here and came from nowhere.
    fn none(at: DVec3) -> Self {
        Self {
            leg: Leg::compiled(crate::Motion::standing(at, super::SPEED, super::BODY)),
            road: (0., 0.),
            room: Arc::new([]),
            past: Arc::new([]),
            turns: Arc::new([]),
        }
    }

    /// Straight from here to there, whatever stands between.
    pub(super) fn straight(ends: [DVec3; 2]) -> Self {
        let leg = Leg::compiled(crate::Motion::straight(ends, super::SPEED, super::BODY));
        let far = leg.forecast.distance;
        Self {
            road: (0., far),
            turns: Arc::new([(0., ends[0].xz(), true), (far, ends[1].xz(), true)]),
            room: Arc::new([]),
            past: Arc::new([]),
            leg,
        }
    }

    /// A crew's, of which nobody has asked yet where there is room by it.
    fn unknown(leg: Arc<Leg>) -> Self {
        Self {
            leg,
            road: (0., 0.),
            room: Arc::new([]),
            past: Arc::new([]),
            turns: Arc::new([]),
        }
    }

    /// The way of someone who is to go where they are.
    pub(crate) fn here(at: DVec3) -> Self {
        Self {
            turns: Arc::new([(0., at.xz(), true)]),
            ..Self::none(at)
        }
    }
}

/// Whether someone who stands here still can.
pub(crate) fn holds(kind: Kind, at: &End, ways: &mut impl Ways) -> bool {
    match at {
        End::Beside { road, side } => ways.holds(kind, *road, *side),
        End::At(at) => ways.stands(kind, *at),
        End::Here(_) | End::Door(_) => false,
    }
}

/// Why an edit waits for someone whose stretch runs through it, however far
/// off they are.
fn on_the_way(who: &str) -> String {
    format!("{who} is still on the old route there")
}

impl End {
    fn off_road(&self) -> bool {
        !matches!(self, End::Here(_))
    }
}

impl Walk {
    /// Someone who stands on the ground and was sent nowhere yet.
    pub(super) fn standing(at: DVec3, end: End, asked: u64) -> Self {
        let way = Way::none(at);
        let there = way.leg.forecast.tick;
        Self {
            position: Some(at),
            elapsed: there,
            until: there,
            ..Self::new(Phase::Stands, [end.clone(), end], way, asked)
        }
    }

    /// Someone about to set out.
    pub(super) fn new(phase: Phase, [from, goal]: [End; 2], way: Way, asked: u64) -> Self {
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
            barred: false,
        }
    }

    /// Somebody of a crew who goes on alone from where they are on its way:
    /// on, or back if they had turned round. See [`Traffic::finds_room`].
    pub(super) fn off_crew(a: &Agent, leg: &Leg, asked: u64) -> Option<Self> {
        let [from, to] = leg.forecast.between.as_ref()?.clone().map(End::Door);
        let aside = match a.recall.as_ref().map(|r| &r.phase) {
            Some(&recall::Phase::Aside { side, stepped }) => Some(Aside {
                side,
                stepped: stepped.clamp(1, OUT),
                back: true,
            }),
            _ => None,
        };
        Some(Self {
            position: Some(a.position?),
            elapsed: a.elapsed,
            next: leg.sample(a.elapsed).1,
            until: match a.withdrawn() {
                true if aside.is_none() => 0,
                _ => a.elapsed,
            },
            aside,
            ..Self::new(
                Phase::Walks,
                [from, to],
                Way::unknown(Arc::new(leg.clone())),
                asked,
            )
        })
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

    /// Where the door is of the building they are in: at the end of the way
    /// that brought them, or where the next one begins.
    pub(super) fn door(&self) -> DVec3 {
        let line = &self.way.leg.forecast.points;
        let door = match self.phase {
            Phase::Stands => line.last(),
            _ => line.first(),
        };
        *door.expect("a way has a start")
    }

    /// The places out of doors they stand at or are to stand at.
    fn spots(&self) -> impl Iterator<Item = (&End, DVec2)> {
        let from = (self.phase == Phase::Waits && self.aside.is_none()).then_some(&self.from);
        (from.into_iter().chain([&self.goal]))
            .chain([self.last_goal()])
            .filter_map(|end| Some((end, end.spot()?)))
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
                (aside.stepped + 1).min(OUT)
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
    fn back_up(&mut self, others: &Claims) -> bool {
        let free = |way: &Way, r: &(u64, DVec3)| others.aside(way.leg.sample(r.0).0, r.1);
        let room = |way: &Way, before: u64| {
            let mut rooms = way.room.iter().rev();
            rooms.find(|r| r.0 < before && free(way, r)).map(|r| r.0)
        };
        if let Some(tick) = room(&self.way, self.elapsed) {
            self.until = tick;
            return true;
        }
        let starts = match self.from {
            End::Door(_) => true,
            End::Beside { .. } | End::At(_) => {
                others.leave(self.way.leg.forecast.points[0].xz(), SIDESTEP)
            }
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
                .find(|r| r.0 >= old.at && free(&old.way, r))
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
                (aside.stepped + 1).min(OUT)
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
    pub(super) fn on_road(&self) -> bool {
        let (on, off) = self.way.road;
        self.aside.is_some()
            || self.phase == Phase::Walks
                && self.position.is_some()
                && (on..=off).contains(&self.travelled())
    }

    /// Whether they are on the path between a road and a door.
    pub(super) fn by_door(&self) -> bool {
        let end = match self.travelled() < self.way.road.0 {
            true => &self.from,
            false => &self.goal,
        };
        self.phase == Phase::Walks && !self.on_road() && matches!(end, End::Door(_))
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
                // Back at the start, rounding may end just before it.
                let (p, next) = leg.point((from + d).max(0.));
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

    /// Every spot off the roads they stand on, step to or are to stand on.
    fn spots(&self) -> impl Iterator<Item = DVec2> {
        let walk = (self.walk.as_deref()).filter(|w| w.phase == Phase::Walks);
        let next = walk.and_then(|w| w.way.room.iter().find(|r| r.0 == w.until));
        next.map(|room| room.1.xz()).into_iter().chain(self.lasts())
    }

    /// The same but for where they may have to let someone by further on.
    fn lasts(&self) -> impl Iterator<Item = DVec2> {
        let recalled = self.recall.as_ref().and_then(|r| r.side());
        let aside = (self.walk.as_deref())
            .and_then(|w| w.aside.as_ref())
            .map(|a| a.side);
        ([recalled, aside].into_iter().flatten())
            .map(|p| p.xz())
            .chain(self.stays())
    }

    /// The spots they stand on or are to stand on for as long as they like.
    fn stays(&self) -> impl Iterator<Item = DVec2> {
        // Whoever was stopped on a road stands just where they were.
        let stopped = (self.walk.as_deref())
            .filter(|w| w.phase == Phase::Stands && matches!(w.goal, End::Here(_)))
            .and_then(|w| w.position);
        (self.walk.as_deref().into_iter())
            .flat_map(|w| w.spots().map(|s| s.1))
            .chain(stopped.map(|p| p.xz()))
    }

    /// Where they stand off their way to let someone by.
    fn waits_aside(&self) -> Option<DVec2> {
        let walk = (self.walk.as_deref()).filter(|w| w.phase == Phase::Waits)?;
        Some(walk.aside.as_ref()?.side.xz())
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

/// A straight piece of a leg: how far along it starts, and its ends.
type Piece = (f64, DVec3, DVec3);

/// Which way a piece goes on the map. A riser goes nowhere.
fn heading(a: DVec3, b: DVec3) -> DVec3 {
    let line = b - a;
    DVec3::new(line.x, 0., line.z).normalize_or_zero()
}

/// Whether a point is within this of the box round a piece.
fn by(p: DVec3, a: DVec3, b: DVec3, reach: DVec3) -> bool {
    p.cmpge(a.min(b) - reach).all() && p.cmple(a.max(b) + reach).all()
}

impl Leg {
    fn pieces(&self) -> impl Iterator<Item = Piece> {
        (self.forecast.points.windows(2).zip(&self.offsets)).map(|(s, &start)| (start, s[0], s[1]))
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
        // Nearly every piece is somewhere else altogether.
        let mut near = (self.pieces()).filter(|&(_, a, b)| by(p, a, b, DVec3::new(NEAR, 1., NEAR)));
        near.find_map(|(start, a, b)| {
            let t = ((p - a).dot(b - a) / a.distance_squared(b)).clamp(0., 1.);
            let gap = p - a.lerp(b, t);
            (gap.xz().length() < NEAR && gap.y.abs() < 1. && faces(heading(a, b)))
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
            .filter(|&(first, a, b)| {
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
        // Whether they are in one file with me at each of my points.
        let mut follows = vec![None; mine.points.len()];
        let abreast = DVec3::new(ABREAST, 1., ABREAST);
        for (first, a, b) in pieces {
            let length = a.distance(b);
            let facing = heading(a, b);
            let facing = if self.back { -facing } else { facing };
            for (&(far, p, heading), follows) in mine.points.iter().zip(&mut follows) {
                if !by(p, a, b, abreast) {
                    continue;
                }
                let t = ((p - a).dot(b - a) / (length * length)).clamp(0., 1.);
                let q = a.lerp(b, t);
                let d = along(first + length * t);
                let gap = (p - q).abs();
                let apart = gap.x.max(gap.z) >= ABREAST || gap.y >= 1.;
                if apart
                    || !(tail..=last).contains(&d)
                    || touch.is_some_and(|t| far <= t.0 && d >= t.1)
                {
                    continue;
                }
                // Whoever comes at me here is in no file with me, though they
                // went my way before they turned back.
                let towards = heading.dot(facing) <= -0.1;
                if !towards
                    && (file
                        || *follows.get_or_insert_with(|| self.leg.in_file(p, heading, self.back))
                        || mine.leg.in_file(q, facing, mine.back))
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
    ) -> Result<Sent, Denied> {
        let board = self.supply.as_ref().ok_or("start a supply trial first")?;
        if !board.right_of_way {
            return Err("people do not give way to each other in this trial".into());
        }
        let a = (self.agents.get(id)).ok_or_else(|| format!("unknown resident {id}"))?;
        if !a.off {
            return Err("Take them off the job first".into());
        }
        let goal = ways.stop(a.kind, &to, &self.claims(id))?;
        self.head_for(id, Some(to.clone()), goal, ways)?;
        self.agents[id].free = false;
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

    /// Where someone out alone would set out from if they were sent on now:
    /// from where they stand or are on the road, or from the end of the path
    /// or the crossing they are on.
    pub(crate) fn sets_out_from(&self, id: usize) -> Option<End> {
        let walk = self.agents[id].alone()?;
        Some(if walk.on_road() && walk.aside.is_none() {
            End::Here(walk.way.leg.point(walk.travelled()).0.xz())
        } else if walk.phase == Phase::Walks {
            walk.stretch_end()
        } else {
            walk.here().clone()
        })
    }

    /// What someone with a seat is about.
    pub(crate) fn doing(&self, id: usize) -> Result<Doing, String> {
        let r = self.resident(id)?;
        let walk = r.agent.walk.as_ref().filter(|w| w.phase != Phase::Pending);
        let build =
            (r.agent.person.as_ref()).and_then(|p| Some(&self.builds()[self.builds_on(p)?]));
        let builds = |b: &build::Build| !b.resting && matches!(b.phase, build::Phase::Runs { .. });
        Ok(match walk {
            _ if r.carrying => Doing::Carrying,
            _ if r.agent.rests_indoors() && self.is_home(id) => Doing::Home,
            Some(_) if build.is_some_and(builds) => Doing::Working,
            Some(walk) if walk.barred => Doing::Stopped,
            Some(walk) if walk.phase == Phase::Stands => Doing::Waiting,
            Some(_) => Doing::Walking,
            None => match self.works_on(id) {
                Some(job) if job.batch.is_some() => Doing::Working,
                None if r.agent.state != State::Idle => Doing::Working,
                _ => Doing::Idle,
            },
        })
    }

    /// Before the first tick: whoever has their work at a building and lives
    /// in another sets out from home, and whoever is out comes from where they
    /// are. Those without a house or a way are there.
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
        let crews: usize = self.lanes.iter().map(|l| usize::from(l.flow.count)).sum();
        for id in 0..crews {
            if self.fetch(id, ways) {
                continue;
            }
            let a = &self.agents[id];
            let Some(lane) = a.lane.filter(|&lane| lane >= carriers) else {
                continue;
            };
            let site = &self.lanes[lane].flow.from;
            let Some((who, home)) = a.person.as_ref().and_then(|p| Some((p, home(p)?))) else {
                continue;
            };
            if home == *site {
                continue;
            }
            let walk = (self.between_doors(a.kind, id, [home, site.clone()], ways))
                .map_err(|why| format!("{who} cannot come to work: {}", why.in_full()))?;
            self.agents[id].walk = Some(Box::new(walk));
        }
        self.settle_roads();
        Ok(())
    }

    /// Someone about to walk from one house to another.
    pub(super) fn between_doors(
        &self,
        kind: Kind,
        id: usize,
        houses: [String; 2],
        ways: &mut impl Ways,
    ) -> Result<Walk, Denied> {
        let ends = houses.map(End::Door);
        let way = self.way_of(kind, id, [&ends[0], &ends[1]], ways)?;
        Ok(Walk::new(Phase::Waits, ends, way, self.tick))
    }

    /// Someone taken off the job on the way to it stays by the road where
    /// they are, or by the house they have not left yet. Where there is no
    /// room to stand they walk on, and are at their work without doing it.
    pub(super) fn stop_short(&mut self, id: usize, ways: &mut impl Ways) {
        if (self.agents[id].walk.as_ref()).is_some_and(|w| w.to.is_none()) {
            self.stop_here(id, ways);
        }
    }

    /// The same whatever they are out for. Whether they stop.
    pub(super) fn stop_here(&mut self, id: usize, ways: &mut impl Ways) -> bool {
        let walk = self.agents[id].walk.as_deref();
        let to = match walk.map(|w| (w.position, w.here())) {
            Some((Some(p), _)) => Place::Ground([p.x, p.z]),
            Some((None, End::Door(house))) => Place::Site(house.clone()),
            _ => return true,
        };
        self.send(id, to, ways).is_ok()
    }

    /// The ground someone out alone has yet to cross, from where they are or
    /// set out to where they stop.
    pub(crate) fn line_ahead(&self, id: usize) -> Vec<DVec3> {
        let Some(walk) = self.agents.get(id).and_then(|a| a.walk.as_deref()) else {
            return Vec::new();
        };
        if walk.phase == Phase::Stands {
            return walk.position.into_iter().collect();
        }
        let mut line = Vec::new();
        let mut add = |leg: &Leg, from: f64, to: f64| {
            line.extend(leg.on_ground(from, to));
        };
        let first = &walk.way.leg;
        let turns = (walk.then.as_ref()).map_or(first.forecast.distance, |next| {
            first.forecast.goal(next.at).min(first.forecast.distance)
        });
        add(first, walk.travelled().min(turns), turns);
        let mut then = &walk.then;
        while let Some(next) = then {
            let distance = next.way.leg.forecast.distance;
            let until = (next.then.as_ref())
                .map_or(distance, |n| next.way.leg.forecast.goal(n.at).min(distance));
            add(&next.way.leg, 0., until);
            then = &next.then;
        }
        line
    }

    /// Back home, to the crew. Whether they are out and have to walk.
    pub(super) fn call_home(&mut self, id: usize, ways: &mut impl Ways) -> Result<bool, Denied> {
        let home = self.door(id);
        let a = &mut self.agents[id];
        let Some(walk) = &a.walk else {
            return Ok(false);
        };
        let home = home.ok_or("There is no work for them here")?;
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

    pub(super) fn head_for(
        &mut self,
        id: usize,
        to: Option<Place>,
        goal: End,
        ways: &mut impl Ways,
    ) -> Result<(), Denied> {
        let a = &self.agents[id];
        let door = self.door(id);
        let old = (a.walk.as_deref()).filter(|w| w.phase != Phase::Pending);
        // They go there already, unless an edit has shut the way since.
        // Where it is shut further on, `then` leads round that.
        let mut goes_there = |old: &Walk| {
            *old.last_goal() == goal
                && (old.phase == Phase::Stands
                    || old.then.is_some()
                    || (ways.again(a.kind, [&old.from, &goal], &old.way)).is_some())
        };
        let mut walk = match old {
            Some(old) if goes_there(old) => {
                let mut walk = old.clone();
                (walk.to, walk.barred) = (to, false);
                let mut next = &mut walk.then;
                while let Some(n) = next {
                    n.to = walk.to.clone();
                    next = &mut n.then;
                }
                walk
            }
            Some(old) if old.phase == Phase::Walks || old.aside.is_some() => {
                self.turn_to(id, old, to, goal, ways)?
            }
            Some(old) if *old.here() == goal => {
                // How they would have come here from their door, if they have
                // one: they face the way they came.
                let way = match &door {
                    Some(door) => self.way_for(id, door, &goal, ways)?,
                    None => old.way.clone(),
                };
                Walk {
                    phase: Phase::Stands,
                    to,
                    waits_for: None,
                    from: door.unwrap_or_else(|| old.from.clone()),
                    elapsed: way.leg.forecast.tick,
                    next: way.leg.forecast.points.len() - 1,
                    way,
                    goal,
                    barred: false,
                    ..old.clone()
                }
            }
            _ => {
                let from = (old.map(|w| w.here().clone()).or(door))
                    .expect("a door, or a place on the ground");
                let phase = if a.state == State::Idle {
                    Phase::Waits
                } else {
                    Phase::Pending
                };
                let way = self.way_for(id, &from, &goal, ways)?;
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

    /// Someone's way past everybody who stands. If only they keep it shut,
    /// the refusal says who does.
    fn way_for(
        &self,
        id: usize,
        from: &End,
        to: &End,
        ways: &mut impl Ways,
    ) -> Result<Way, Denied> {
        self.way_of(self.agents[id].kind, id, [from, to], ways)
    }

    /// The same for someone of this kind, who may have no seat here.
    pub(crate) fn way_of(
        &self,
        kind: Kind,
        id: usize,
        [from, to]: [&End; 2],
        ways: &mut impl Ways,
    ) -> Result<Way, Denied> {
        let mut claims = self.claims(id);
        let mut found = ways.way(kind, from, to, &claims);
        // Those who only pass are gone soon, and those who let someone by a
        // little later.
        for aside in [true, false] {
            if found.is_err() {
                let stay: Vec<_> = (self.agents.iter().enumerate())
                    .filter(|(who, _)| *who != id)
                    .flat_map(|(_, a)| a.stays().chain(a.waits_aside().filter(|_| aside)))
                    .collect();
                if stay != claims.spots {
                    claims.spots = stay;
                    found = ways.way(kind, from, to, &claims).or(found);
                }
            }
        }
        found.map_err(|e| {
            let Ok(way) = ways.way(kind, from, to, &Claims::default()) else {
                return e.into();
            };
            let line = way.leg.between_places(0., way.leg.forecast.distance);
            let first = line.windows(2).find_map(|l| {
                let meets = |(who, a): &(usize, &Agent)| {
                    *who != id && a.spots().any(|p| passes([l[0].xz(), l[1].xz()], p, PAST))
                };
                self.agents.iter().enumerate().find(meets)
            });
            match first {
                Some((seat, a)) => {
                    let why = format!("{} stands in the way", a.who(seat));
                    match a.person.clone() {
                        Some(who) => Denied::by(who, why, e),
                        None => why.into(),
                    }
                }
                None => e.into(),
            }
        })
    }

    /// The door someone goes home to: where their crew works from.
    fn door(&self, id: usize) -> Option<End> {
        let lane = &self.lanes[self.agents[id].lane?];
        Some(End::Door(lane.flow.from.clone()))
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
    ) -> Result<Walk, Denied> {
        if old.on_road() {
            let here = End::Here(old.way.leg.point(old.travelled()).0.xz());
            let mut walk = Walk {
                to: to.clone(),
                way: self.way_for(id, &here, &goal, ways)?,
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
                barred: false,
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
        let end = old.stretch_end();
        if end == goal {
            // They are nearly there.
            return Ok(Walk {
                to,
                then: None,
                barred: false,
                ..old.clone()
            });
        }
        let next = Next {
            way: self.way_for(id, &end, &goal, ways)?,
            to: to.clone(),
            goal,
            at: old.until,
            then: None,
        };
        Ok(Walk {
            to,
            then: Some(Box::new(next)),
            barred: false,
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
                let lane = &self.lanes[a.lane?];
                // A crew that lets another through is not on its way yet. One
                // that only waits for someone alone is next.
                let stays = a.position.is_none() && (lane.yield_to.is_some() || lane.held);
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

    /// What everyone but this one needs of the ground.
    pub(crate) fn claims(&self, id: usize) -> Claims {
        let others = (0..self.agents.len()).filter(|&who| who != id);
        Claims {
            spots: self.claimed(id).collect(),
            ways: others.map(|who| self.ahead(who)).collect(),
            crews: self.crews_off_road(),
            bodies: Vec::new(),
        }
    }

    fn need(&self, id: usize) -> Need {
        Need {
            spots: self.agents[id].spots().collect(),
            way: self.ahead(id),
        }
    }

    /// The ground someone has yet to walk over, and whoever stands aside
    /// first comes back onto their way.
    fn ahead(&self, id: usize) -> Ahead {
        let walk = self.agents[id].walk.as_deref();
        let aside = walk.and_then(|w| w.aside.as_ref()).map(|a| a.side);
        Ahead::new(aside.into_iter().chain(self.line_ahead(id)).collect())
    }

    /// Every spot off the roads that anyone stands on or is to stand on: the
    /// way of a crew goes past them.
    pub(crate) fn standing(&self) -> impl Iterator<Item = DVec2> {
        self.agents.iter().flat_map(Agent::spots)
    }

    /// The same for one that has yet to set out: whoever only walks by is
    /// gone by then.
    pub(crate) fn lasting(&self) -> impl Iterator<Item = DVec2> {
        self.agents.iter().flat_map(Agent::lasts)
    }

    /// Every spot off the roads that someone but this one stands on, steps
    /// to or is to stand on.
    fn claimed(&self, id: usize) -> impl Iterator<Item = DVec2> {
        (self.agents.iter().enumerate())
            .filter(move |(i, _)| *i != id)
            .flat_map(|(_, a)| a.spots())
    }

    /// The parts over open ground of every way a crew takes or may take.
    fn crews_off_road(&self) -> Vec<[DVec2; 2]> {
        let board = self.supply.iter().flat_map(|b| &b.requests);
        let next = board.filter(|r| !r.closed).map(|r| &r.route);
        (self.lanes.iter().chain(next))
            .flat_map(|l| l.active_legs().chain([&l.leg]).chain(&l.reverse))
            .flat_map(|leg| leg.off_road())
            .collect()
    }

    /// The next place on someone's way where they can step aside and nobody
    /// else stands or is to stand, or its end.
    fn next_room(&self, id: usize, walk: &Walk) -> u64 {
        let needs: Vec<_> = (0..self.agents.len()).map(|who| self.need(who)).collect();
        Self::room_among(&needs, &self.crews_off_road(), id, walk)
    }

    /// The same, when everyone's needs are known.
    fn room_among(needs: &[Need], crews: &[[DVec2; 2]], id: usize, walk: &Walk) -> u64 {
        let others = || (needs.iter().enumerate()).filter(|(who, _)| *who != id);
        let free = |tick: u64, side: DVec3| {
            let [road, side] = [walk.way.leg.sample(tick).0, side].map(|p| p.xz());
            others().all(|(_, need)| steps_to(&need.spots, road, side))
                && !others().any(|(_, need)| need.way.meets(side))
                && !crossed(crews, side)
        };
        (walk.way.room.iter())
            .find(|(tick, side)| *tick > walk.elapsed && free(*tick, *side))
            .map_or(walk.way.leg.forecast.tick, |r| r.0)
    }

    /// Someone's way starts or ends.
    pub(super) fn settle_roads(&mut self) {
        let out = |a: &Agent| {
            (a.walk.as_ref()).is_some_and(|w| w.phase != Phase::Pending) && !a.rests_indoors()
        };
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
            if walk.phase == Phase::Pending && walk.barred {
                continue;
            }
            if walk.phase == Phase::Pending && a.state == State::Idle {
                (walk.phase, any) = (Phase::Waits, true);
            }
            let at_end =
                walk.phase == Phase::Walks && walk.aside.is_none() && walk.elapsed == walk.until;
            if walk.stuck > PATIENCE {
                blocked.push((walk.asked, id));
            } else if at_end
                && walk.elapsed == 0
                && walk.former.is_some()
                && walk.then.as_ref().is_none_or(|next| next.at != 0)
            {
                // Back where they turned off, and not to turn off here once
                // more: the room is further on.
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
                let a = &self.agents[id];
                let crew = |lane: usize| {
                    let theirs = |b: &Agent| b.lane == Some(lane);
                    let first = self.agents.iter().position(theirs).expect("their crew");
                    let count = usize::from(self.lanes[lane].flow.count);
                    self.lanes[lane].keeps_out(a, &self.agents[first..first + count])
                };
                let trailed = self.trailed(id) || a.lane.is_some_and(crew);
                self.agents[id].recall.as_mut().expect("some").trailed = trailed;
            }
        }
        looks.sort_unstable();
        // Everyone looks past all the others. What those need of the ground
        // is worked out once for the tick, and anew for whoever goes on.
        let mut needs: Vec<_> = (0..self.agents.len())
            .filter(|_| !looks.is_empty())
            .map(|id| self.need(id))
            .collect();
        let crews = match looks.is_empty() {
            true => Vec::new(),
            false => self.crews_off_road(),
        };
        for (_, id) in looks {
            let mut walk = self.agents[id].walk.take().expect("on the way");
            self.go_on(id, &mut walk, &needs, &crews);
            self.agents[id].walk = Some(walk);
            needs[id] = self.need(id);
        }
        if self.lanes.iter().any(|l| l.yield_walker.is_some()) {
            priority::admit(&mut self.lanes, &self.agents, None);
        }
    }

    /// Whether someone out alone is on a stretch of the road that this one
    /// would come back over, now that they turn round.
    pub(super) fn trailed(&self, id: usize) -> bool {
        let a = &self.agents[id];
        let Some(lane) = a.lane.filter(|_| a.position.is_some()) else {
            return false;
        };
        let leg = self.lanes[lane].leg_for(a);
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
        let at = match a.walk.as_deref().filter(|w| w.position.is_some()) {
            Some(walk) => walk.next_step()?.0,
            None => {
                let on = u64::from(a.position.is_some());
                let step = if a.withdrawn() {
                    a.elapsed.saturating_sub(1)
                } else {
                    a.elapsed + on
                };
                self.lanes[a.lane?].leg_for(a).sample(step).0
            }
        };
        let room = gap(self.takes(a));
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
        let stander = (self.before(id)).filter(|&who| self.agents[who].waits_aside().is_some());
        let walk = self.agents[id].walk.as_ref().expect("on the way");
        if walk.aside.as_ref().is_some_and(|aside| aside.back)
            && stander.is_some_and(|who| self.retreat(who, &mut Vec::new()))
        {
            self.agents[id].walk.as_mut().expect("some").stuck = 0;
            return;
        }
        let shut_in = self.before(id).is_some_and(|who| self.stays(who));
        let walk = self.agents[id].walk.as_mut().expect("on the way");
        if let Some(aside) = &mut walk.aside {
            // Not this way out, or not back onto the road yet.
            if aside.stepped == 0 {
                walk.aside = None;
            } else if aside.back && shut_in {
                // They step back the tick whoever stands there goes.
                walk.stuck = LOST;
                return;
            } else if aside.stepped < OUT {
                // From all the way out there is only the way back.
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
            None => a.position.and(a.lane).map(|lane| {
                let ahead = self.lanes[lane].leg_for(a).forecast.heading_at(a.next);
                if a.withdrawn() { -ahead } else { ahead }
            }),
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
            Some(who) => {
                // Whoever goes back already, or meets someone who stands
                // aside, has the other one move.
                let back = self.agents[id].walk.as_ref().is_some_and(|w| w.backs());
                let other_first = back || self.agents[who].waits_aside().is_some();
                other_first && self.retreat(who, &mut Vec::new())
                    || !back && self.retreat(id, &mut Vec::new())
                    || !other_first && self.retreat(who, &mut Vec::new())
            }
        };
        let walk = self.agents[id].walk.as_mut().expect("on the way");
        if walk.backs() {
            walk.waits_for = other.or(walk.waits_for);
        }
        walk.stuck = if done { 0 } else { LOST };
    }

    /// Send someone back to where there is room, and first whoever comes up
    /// behind them, however many. Whoever stands aside goes to other room.
    /// Whether they all can.
    fn retreat(&mut self, id: usize, asked: &mut Vec<usize>) -> bool {
        if asked.contains(&id) {
            return true;
        }
        asked.push(id);
        let Some(mut walk) = self.agents[id].walk.clone() else {
            return false;
        };
        let back = walk.backs();
        match (walk.phase, &mut walk.aside) {
            // Off the road soon.
            (Phase::Walks, Some(_)) => return true,
            (Phase::Walks, None) if back => return true,
            (Phase::Walks, None) => {}
            (Phase::Waits, Some(aside)) => (walk.phase, aside.back) = (Phase::Walks, true),
            _ => return false,
        }
        loop {
            let mut walk = walk.clone();
            let others = self.claims(id);
            if !walk.back_up(&others) {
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

    fn go_on(&self, id: usize, walk: &mut Walk, needs: &[Need], crews: &[[DVec2; 2]]) {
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
        let mut until = Self::room_among(needs, crews, id, walk);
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
            } else if door && a.lane.is_none() {
                (walk.phase, a.free) = (Phase::Stands, a.called.is_none());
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
    /// Everyone goes on as they were along what is still open of their way,
    /// and turns to a better one, or round what was put in it, as if sent
    /// there anew. Whoever has no way left stops, see [`Walk::barred`], and
    /// whoever somebody now comes back at makes way. An edit that lands on
    /// someone under an order, or on the stretch they are on, with no room to
    /// go round or back, is refused with whom. Whoever is free makes room for
    /// it, see [`Traffic::steps_off`].
    pub(crate) fn rewalk(
        &mut self,
        crews: &[Option<Arc<Leg>>],
        ways: &mut impl Ways,
    ) -> Result<(), (usize, Denied)> {
        let mut goes_on: Vec<_> = (self.agents.iter().zip(crews))
            .map(|(a, old)| {
                let now = a.lane.map(|lane| self.lanes[lane].leg_for(a));
                now.zip(old.as_deref()).is_none_or(|(now, old)| {
                    std::ptr::eq(now, old)
                        || now.forecast.tick == old.forecast.tick
                            && old.divergence(&now.forecast, true).is_none()
                })
            })
            .collect();
        let mut again = Vec::new();
        for (id, goes_on) in goes_on.iter_mut().enumerate() {
            if let Some(old) = self.agents[id].walk.clone() {
                ways.anew();
                let stopped = old.barred;
                let kept = self.keep(id, (*old).clone(), ways);
                let kept = match kept {
                    Ok((walk, _)) if self.covered(id, &walk, ways) => Err(self.needs_ground(id)),
                    kept => kept,
                };
                let (walk, keeps) = kept
                    .or_else(|why| Ok((self.steps_off(id, &old, ways).ok_or(why)?, false)))
                    .map_err(|why: Denied| (id, why))?;
                *goes_on = keeps;
                if stopped && !walk.barred {
                    // Out once more, also where nobody else was left moving.
                    self.status = TrafficStatus::Running;
                    again.push(id);
                }
                self.agents[id].walk = Some(Box::new(walk));
            }
        }
        // Whoever was stopped may stand where another was to walk.
        let mut seen = BTreeSet::new();
        while let Some(id) = (0..self.agents.len())
            .find(|id| !seen.contains(id) && self.meets_stopped(*id).is_some())
        {
            seen.insert(id);
            ways.anew();
            let old = *self.agents[id].walk.clone().expect("on the way");
            let goal = old.last_goal().clone();
            let round = if old.phase == Phase::Walks || old.aside.is_some() {
                self.turn_to(id, &old, old.to.clone(), goal, ways)
            } else {
                let way = self.way_for(id, &old.from, &goal, ways);
                way.map(|way| Walk { way, ..old.clone() })
            };
            let walk = match round {
                Ok(walk) => walk,
                Err(_) => self.bar(id, old, true, ways).map_err(|e| (id, e))?.0,
            };
            goes_on[id] = false;
            self.agents[id].walk = Some(Box::new(walk));
            while let Some(who) = self.meets_stopped(id) {
                self.one_steps_off(id, who, ways)?;
            }
        }
        for id in 0..self.agents.len() {
            if self.meets_moving(id, &goes_on).is_some() {
                // Someone turned round on them: they go back to where there is
                // room, as they would had they met.
                let mut asked = Vec::new();
                self.retreat(id, &mut asked);
                for who in asked {
                    goes_on[who] = false;
                }
            }
        }
        for id in 0..self.agents.len() {
            while let Some(who) = self.meets_moving(id, &goes_on) {
                self.one_steps_off(id, who, ways)?;
            }
        }
        for id in 0..self.agents.len() {
            self.opened(id, again.contains(&id));
        }
        self.settle_roads();
        Ok(())
    }

    /// Someone's way after an edit runs into somebody. Whoever of the two is
    /// free makes room, or else the edit is refused.
    fn one_steps_off(
        &mut self,
        id: usize,
        who: usize,
        ways: &mut impl Ways,
    ) -> Result<(), (usize, Denied)> {
        for one in [who, id] {
            if let Some(old) = self.agents[one].walk.clone()
                && let Some(walk) = self.steps_off(one, &old, ways)
            {
                self.agents[one].walk = Some(Box::new(walk));
                return Ok(());
            }
        }
        Err((id, self.agents[id].because(id, on_the_way)))
    }

    /// Who comes at someone on the stretch they are on, unless both go on as
    /// they were: then they have settled who goes first.
    fn meets_moving(&self, id: usize, goes_on: &[bool]) -> Option<usize> {
        let walk = (self.agents[id].walk.as_ref())
            .filter(|w| w.phase == Phase::Walks && w.aside.as_ref().is_none_or(|a| a.back))?;
        let stretch = walk.stretch(walk.until);
        let mut others = self.others(id, walk.asked);
        others
            .find(|o| !(goes_on[id] && goes_on[o.who]) && o.meets(&stretch))
            .map(|o| o.who)
    }

    /// Whose place someone's way runs over who stopped there, or is to stop,
    /// and has no way left.
    fn meets_stopped(&self, id: usize) -> Option<usize> {
        let barred = |a: &Agent| a.walk.as_ref().is_some_and(|w| w.barred);
        if !self.agents[id].under_way() || barred(&self.agents[id]) {
            return None;
        }
        let ahead = self.ahead(id);
        (self.agents.iter().enumerate())
            .filter(|(who, a)| *who != id && barred(a))
            .find(|(_, a)| a.stays().any(|p| ahead.meets(p)))
            .map(|(who, _)| who)
    }

    /// Someone's walk after an edit, and whether they keep to the ground they
    /// have been given on it.
    fn keep(&self, id: usize, old: Walk, ways: &mut impl Ways) -> Result<(Walk, bool), Denied> {
        let (a, kind) = (&self.agents[id], self.agents[id].kind);
        for (end, side) in old.spots() {
            if !holds(kind, end, ways) {
                let there = old.position.is_some_and(|p| p.xz().distance(side) < 1e-6);
                let verb = if there { "stands" } else { "is to stand" };
                return Err(a.because(id, |who| format!("{who} {verb} there")));
            }
        }
        if let Some(aside) = &old.aside {
            let road = old.way.leg.sample(old.elapsed).0;
            if !ways.holds(kind, road.xz(), aside.side.xz()) {
                return Err(match old.phase {
                    Phase::Waits => a.because(id, |who| format!("{who} stands there")),
                    _ => a.because(id, on_the_way),
                });
            }
        }
        if old.barred
            && let Some(walk) = self.unbar(id, &old, ways)
        {
            return Ok((walk, true));
        }
        if old.phase == Phase::Stands || old.phase == Phase::Pending && old.barred {
            // They stay, whatever became of the way home.
            return Ok((old, true));
        }
        if old.phase != Phase::Walks && old.aside.is_none() {
            return match self.way_for(id, &old.from, &old.goal, ways) {
                Ok(way) => Ok((self.then_on(id, Walk { way, ..old }, ways), true)),
                Err(_) => self.bar(id, old, true, ways),
            };
        }
        let done = old.travelled();
        let ends = [&old.from, &old.goal];
        let ahead = |way: &Way| {
            (old.way.leg.divergence(&way.leg.forecast, true)).is_none_or(|fork| done <= fork)
        };
        if let Some(way) = ways.again(kind, ends, &old.way).filter(ahead) {
            let end = way.leg.forecast.tick;
            let mut walk = Walk {
                next: way.leg.sample(old.elapsed).1,
                former: self.formers(id, old.former.as_deref(), ways),
                way,
                ..old.clone()
            };
            let (room, was) = (walk.way.room_at(old.until), old.way.room_at(old.until));
            let mut keeps = true;
            if old.until == old.way.leg.forecast.tick {
                walk.until = end;
            } else if room != was && old.until != old.elapsed {
                (walk.until, keeps) = (self.next_room(id, &walk), false);
            }
            if walk.then.is_some() || walk.barred {
                return Ok((self.then_on(id, walk, ways), keeps));
            }
            // A better one may have opened.
            let past = Claims {
                spots: old.way.past.to_vec(),
                ..Default::default()
            };
            let best = ways.way(kind, &old.from, &old.goal, &past).ok();
            if keeps
                && best.is_some_and(|best| !best.turns().eq(old.way.turns()))
                && let Ok(turned) = self.turn_to(id, &walk, old.to.clone(), old.goal.clone(), ways)
            {
                walk = turned;
            }
            return Ok((walk, keeps));
        }
        if !old.on_road()
            && let Some(way) = (self.way_for(id, &old.from, &old.goal, ways).ok()).filter(ahead)
        {
            // Between the door and the road there is no turning, but the way
            // is another one further on.
            let mut walk = Walk {
                next: way.leg.sample(old.elapsed).1,
                former: None,
                way,
                ..old
            };
            walk.until = self.next_room(id, &walk);
            return Ok((self.then_on(id, walk, ways), false));
        }
        // What they have of it is open: they go round further on.
        let held = (old.way.leg.forecast.goal(old.until)).min(old.way.leg.forecast.distance);
        let (on, off) = old.way.road;
        let here = |d: f64| End::Here(old.way.leg.point(d).0.xz());
        let from = if done < on {
            old.from.clone()
        } else {
            here(done)
        };
        let to = if held > off {
            old.goal.clone()
        } else {
            here(held)
        };
        if held <= done || ways.still(kind, [&from, &to], &old.way, (done, held)) {
            let old = self.uncut(id, old, ways);
            let goal = old.last_goal().clone();
            return match self.turn_to(id, &old, old.to.clone(), goal, ways) {
                Ok(walk) => Ok((walk, true)),
                Err(_) => self.bar(id, old, true, ways),
            };
        }
        if !old.on_road() {
            return Err(a.because(id, on_the_way));
        }
        let from = here(done);
        let Ok(way) = self.way_for(id, &from, &old.goal, ways) else {
            return self.bar(id, old, false, ways);
        };
        let mut walk = Walk {
            from,
            way,
            elapsed: 0,
            next: 1,
            // The way they turned off is cut.
            former: None,
            ..old
        };
        if walk.phase == Phase::Walks {
            walk.until = self.next_room(id, &walk);
        }
        Ok((self.then_on(id, walk, ways), false))
    }

    /// Someone whose way is cut: where they may still go back to, or on to,
    /// on it if they have to make way.
    fn uncut(&self, id: usize, old: Walk, ways: &mut impl Ways) -> Walk {
        let (kind, way) = (self.agents[id].kind, &old.way);
        let trip = &way.leg.forecast;
        let far = |tick: u64| trip.goal(tick).min(trip.distance);
        let mut open = |a: f64, b: f64| {
            let (a, b) = (a.min(b).max(way.road.0), a.max(b).min(way.road.1));
            let ends = [a, b].map(|d| End::Here(way.leg.point(d).0.xz()));
            a >= b || ways.still(kind, [&ends[0], &ends[1]], way, (a, b))
        };
        let (behind, ahead): (Vec<_>, Vec<_>) =
            (way.room.iter().copied()).partition(|r| r.0 <= old.elapsed);
        let mut last = far(old.elapsed);
        let mut room = Vec::new();
        for r in behind.into_iter().rev() {
            if !open(std::mem::replace(&mut last, far(r.0)), far(r.0)) {
                last = f64::INFINITY;
                break;
            }
            room.insert(0, r);
        }
        let back = last.is_finite() && open(0., last);
        last = far(old.elapsed);
        for r in ahead {
            if !open(std::mem::replace(&mut last, far(r.0)), far(r.0)) {
                break;
            }
            room.push(r);
        }
        Walk {
            from: if back {
                old.from.clone()
            } else {
                End::Here(way.leg.point(old.travelled()).0.xz())
            },
            former: self.formers(id, old.former.as_deref(), ways),
            way: Way {
                room: room.into(),
                ..way.clone()
            },
            ..old
        }
    }

    /// Where they go from the end of their stretch, on the land as it is now.
    fn then_on(&self, id: usize, mut walk: Walk, ways: &mut impl Ways) -> Walk {
        if walk.then.is_some() {
            let goal = walk.last_goal().clone();
            let from = walk.stretch_end();
            // With no way on from there they end this one, and stay barred.
            walk.then = (self.way_for(id, &from, &goal, ways).ok()).map(|way| {
                Box::new(Next {
                    to: walk.to.clone(),
                    way,
                    goal,
                    at: walk.until,
                    then: None,
                })
            });
            walk.barred |= walk.then.is_none();
        }
        walk
    }

    /// The ways someone turned off, as far as they can still go back there.
    fn formers(
        &self,
        id: usize,
        former: Option<&Former>,
        ways: &mut impl Ways,
    ) -> Option<Box<Former>> {
        let old = former?;
        let way = ways.again(self.agents[id].kind, [&old.from, &old.goal], &old.way)?;
        (old.way.leg.divergence(&way.leg.forecast, true).is_none()).then(|| {
            Box::new(Former {
                way,
                former: self.formers(id, old.former.as_deref(), ways),
                ..old.clone()
            })
        })
    }

    /// Someone who has no way left stops: where they wait already, or at the
    /// nearest place where they are in nobody's way, at the end of the
    /// stretch they have if that is `open` and others are in between. And
    /// whether they keep to the ground they were given until then.
    fn bar(
        &self,
        id: usize,
        old: Walk,
        open: bool,
        ways: &mut impl Ways,
    ) -> Result<(Walk, bool), Denied> {
        let mut walk = Walk {
            barred: true,
            then: None,
            former: None,
            waits_for: None,
            stuck: 0,
            ..old
        };
        if walk.phase == Phase::Pending {
            return Ok((walk, true));
        }
        let stays = match &walk.aside {
            None if walk.phase == Phase::Waits => Some(walk.from.clone()),
            Some(aside) if walk.phase == Phase::Waits => Some(End::Beside {
                road: walk.way.leg.sample(walk.elapsed).0.xz(),
                side: aside.side.xz(),
            }),
            Some(_) => {
                return Err(self.agents[id].because(id, on_the_way));
            }
            None => None,
        };
        if let Some(end) = stays {
            (walk.phase, walk.goal, walk.aside) = (Phase::Stands, end, None);
            return Ok((walk, true));
        }
        let kind = self.agents[id].kind;
        let here = walk.way.leg.point(walk.travelled()).0.xz();
        if !ways.leaves(kind, here) {
            return Err(self.agents[id].because(id, |who| format!("wait for {who} to pass")));
        }
        let near = ways
            .stop(kind, &Place::Ground(here.to_array()), &self.claims(id))
            .ok();
        let near = near.filter(|end| end.spot().is_none_or(|p| p.distance(here) > 1e-6));
        if open
            && let Some(end) = &near
            && let Ok(turned) = self.turn_to(id, &walk, walk.to.clone(), end.clone(), ways)
        {
            let barred = true;
            return Ok((Walk { barred, ..turned }, true));
        }
        let from = End::Here(here);
        let off = near.and_then(|end| Some((self.way_for(id, &from, &end, ways).ok()?, end)));
        let Some((way, goal)) = off else {
            let stands = ways.stands(kind, here);
            walk.goal = if stands { End::At(here) } else { from };
            walk.phase = Phase::Stands;
            return Ok((walk, true));
        };
        (walk.from, walk.goal, walk.way) = (from, goal, way);
        (walk.elapsed, walk.next) = (0, 1);
        walk.until = self.next_room(id, &walk);
        Ok((walk, false))
    }

    /// Someone who is to come to their crew has no way there. They stop, and
    /// come once an edit opens one.
    pub(super) fn waits_for_way(&mut self, id: usize, ways: &mut impl Ways) {
        let Some(old) = self.agents[id].walk.as_deref().cloned() else {
            return;
        };
        let old = Walk { to: None, ..old };
        let stopped = match (old.phase, old.position) {
            (Phase::Stands, _) => None,
            // With nowhere near to go they stop just where they are.
            (_, at) => match self.bar(id, old.clone(), true, ways) {
                Ok((walk, _)) => Some(walk),
                Err(_) => at.map(|at| Walk::standing(at, End::Here(at.xz()), old.asked)),
            },
        };
        let walk = stopped.unwrap_or(old);
        let barred = true;
        self.agents[id].walk = Some(Box::new(Walk { barred, ..walk }));
        self.settle_roads();
    }

    /// These left a crew where they were on its way, and find out where there
    /// is room by it.
    pub(super) fn finds_room(&mut self, ids: std::ops::Range<usize>, ways: &mut impl Ways) {
        let unknown = |w: &Walk| w.phase == Phase::Walks && w.way.turns.is_empty();
        for id in ids.clone() {
            let kind = self.agents[id].kind;
            let Some(walk) = self.agents[id].walk.as_mut().filter(|w| unknown(w)) else {
                continue;
            };
            ways.anew();
            match (ways.crew(kind, &walk.way.leg), walk.position) {
                (Some(way), _) => walk.way = way,
                // It leads past an edit to a door that is elsewhere by now.
                (None, at) => {
                    let at = at.expect("out on the road");
                    let end = End::Here(at.xz());
                    **walk = Walk::standing(at, end, walk.asked);
                }
            }
        }
        for id in ids {
            let Some(walk) = self.agents[id].walk.clone() else {
                continue;
            };
            if walk.phase == Phase::Walks && walk.until == walk.elapsed && walk.aside.is_none() {
                let until = self.next_room(id, &walk);
                self.agents[id].walk.as_mut().expect("just seen").until = until;
            }
        }
    }

    /// Whether someone who had no way has one again: they set out on it.
    fn unbar(&self, id: usize, old: &Walk, ways: &mut impl Ways) -> Option<Walk> {
        let kind = self.agents[id].kind;
        let goal = match &old.to {
            Some(place) => ways.stop(kind, place, &self.claims(id)).ok()?,
            None => self.door(id)?,
        };
        let (phase, from) = match old.phase {
            Phase::Pending => (Phase::Pending, self.door(id)?),
            Phase::Stands => (Phase::Waits, old.goal.clone()),
            Phase::Waits | Phase::Walks => {
                let walk = self.turn_to(id, old, old.to.clone(), goal, ways).ok()?;
                return Some(Walk {
                    asked: self.tick,
                    ..walk
                });
            }
        };
        let way = self.way_for(id, &from, &goal, ways).ok()?;
        Some(Walk {
            phase,
            from,
            goal,
            way,
            elapsed: 0,
            next: 1,
            until: 0,
            barred: false,
            asked: self.tick,
            ..old.clone()
        })
    }

    /// Who stands in someone's way for good, or until the player acts: when
    /// nobody can move, or when they are shut in by somebody who has arrived.
    #[cfg(feature = "viewer")]
    pub(crate) fn held_up_by(&self, id: usize) -> Option<usize> {
        let stalled = self.status == TrafficStatus::Stalled;
        (stalled || self.lost(id))
            .then(|| self.before(id))?
            .filter(|&who| stalled || self.stays(who))
    }

    /// Someone off the job whom others hold up like that.
    #[cfg(feature = "viewer")]
    pub(crate) fn holds_up(&self) -> Option<usize> {
        let stalled = self.status == TrafficStatus::Stalled;
        (0..self.agents.len())
            .find(|&id| self.lost(id) && (stalled || self.held_up_by(id).is_some()))
    }

    #[cfg(feature = "viewer")]
    fn lost(&self, id: usize) -> bool {
        (self.agents[id].walk.as_ref()).is_some_and(|w| w.stuck == LOST)
    }

    /// Whether they have arrived and only stand there.
    fn stays(&self, id: usize) -> bool {
        (self.agents[id].walk.as_ref()).is_some_and(|w| w.phase == Phase::Stands)
    }

    /// Whoever walks alone or waits somewhere: who, and where they are.
    pub(super) fn walkers(&self) -> impl Iterator<Item = (usize, &Walk, DVec3)> {
        (self.agents.iter().enumerate()).filter_map(|(id, a)| {
            let walk = a.walk.as_deref()?;
            Some((id, walk, walk.position?))
        })
    }
}

#[cfg(test)]
impl Walk {
    /// Stopped where they are, as by an edit that leaves them no way.
    pub(crate) fn cut(&mut self) {
        let here = self.position.expect("out on the ground").xz();
        (self.phase, self.barred, self.goal) = (Phase::Stands, true, End::Here(here));
    }
}

#[test]
fn a_crew_that_turned_back_comes_at_whoever_walks_behind_it() {
    let at = |z: f64| DVec3::new(0., 1., z);
    let line = |from, to| {
        let mut line = crate::Motion::standing(at(to), super::SPEED, super::BODY);
        line.points = vec![at(from), at(to)];
        line
    };
    // Ten metres up the road, and from there on or back.
    let then = |to| Leg::compiled(line(0., 20.)).turned_off(10., &line(10., to));
    let ticks = |d: f64| (d / super::SPEED * f64::from(crate::TICK_HZ)) as u64;
    let way = Way {
        leg: then(20.),
        ..Way::none(at(0.))
    };
    let ends = [0., 20.].map(|z| End::Here(at(z).xz()));
    let behind = Walk {
        elapsed: ticks(4.),
        ..Walk::new(Phase::Walks, ends, way, 0)
    };
    let meets = |leg: &Leg| {
        let crew = Other {
            who: 0,
            leg,
            at: 10.,
            back: false,
            rear: 0.,
            alone: None,
        };
        crew.meets(&behind.stretch(ticks(9.)))
    };
    assert!(!meets(&then(20.)));
    assert!(meets(&then(0.)));
}

/// Somebody all the way aside who is sent elsewhere while they cannot step
/// back stays at that place: no step leads past it.
#[test]
fn whoever_is_all_the_way_aside_steps_no_further() {
    let side = DVec3::new(-SIDESTEP, 0., 0.);
    let ends = [End::Here(DVec2::ZERO), End::Here(DVec2::ZERO)];
    let mut walk = Walk {
        position: Some(side),
        aside: Some(Aside {
            side,
            stepped: OUT,
            back: false,
        }),
        ..Walk::new(Phase::Walks, ends, Way::none(DVec3::ZERO), 0)
    };
    for _ in 0..3 * OUT {
        walk.step(|_| false);
        assert_eq!(walk.position, Some(side));
    }
    assert_eq!(walk.phase, Phase::Waits);
}

/// No land but what lies beside a road, for an order that asks no more of it.
#[cfg(test)]
pub(crate) struct Nowhere;

#[cfg(test)]
impl Ways for Nowhere {
    fn way(&mut self, _: Kind, _: &End, _: &End, _: &Claims) -> Result<Way, String> {
        Err("nowhere".into())
    }
    fn again(&mut self, _: Kind, _: [&End; 2], _: &Way) -> Option<Way> {
        None
    }
    fn still(&mut self, _: Kind, _: [&End; 2], _: &Way, _: (f64, f64)) -> bool {
        false
    }
    fn anew(&mut self) {}
    fn stop(&mut self, _: Kind, _: &Place, _: &Claims) -> Result<End, String> {
        Err("nowhere".into())
    }
    fn holds(&mut self, _: Kind, _: DVec2, _: DVec2) -> bool {
        false
    }
    fn stands(&mut self, _: Kind, _: DVec2) -> bool {
        false
    }
    fn leaves(&mut self, _: Kind, _: DVec2) -> bool {
        false
    }
    fn within_walls(&mut self, _: Kind, _: DVec2) -> bool {
        false
    }
    fn off(&mut self, _: Kind, _: DVec2, _: Option<&End>, _: &Claims) -> Option<End> {
        None
    }
    fn crew(&mut self, _: Kind, _: &Arc<Leg>) -> Option<Way> {
        None
    }
    fn ground(&mut self, _: DVec2) -> Result<DVec3, String> {
        Err("nowhere".into())
    }
    fn roadside(&mut self, road: DVec3, side: DVec2) -> Option<DVec3> {
        Some(DVec3::new(side.x, road.y, side.y))
    }
}
