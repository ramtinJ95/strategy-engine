//! A crew whose way was cut while it was out on it, and what two crews do off
//! the roads. A crew stays one file: whoever is behind the cut follows the
//! front one of them, who turns off where they are.
use super::{Agent, LOOK, Lane, Leg, State, migration::Tail, passes_crew, walk::PAST};
use crate::{Motion, routes::Ribbon};
use glam::{DVec2, Vec3Swizzles};
use std::sync::Arc;

/// What the land after an edit has to say about the ways of crews.
pub(crate) trait Relay {
    /// The way between the ends of a leg, as anyone who sets out now takes it.
    fn leg(&mut self, leg: &Leg, avoid: Option<&str>) -> Result<Arc<Leg>, String>;
    /// Whether the last refusal was for want of any way.
    fn shut(&self) -> bool {
        false
    }
    /// The shut gate that keeps whoever goes this leg from its end.
    fn gate(&mut self, _: &Leg) -> Option<String> {
        None
    }
    /// Whom the ways asked for from here on go past.
    fn past(&mut self, _: Vec<DVec2>) {}
    /// How far along a leg something now stops whoever has come so far.
    fn cut(&mut self, _: &Leg, _from: f64) -> Result<Option<f64>, String> {
        Ok(None)
    }
    /// This leg as far as `at`, and from there the best way to its end,
    /// beside the file that comes after from `rear` on. None if only that
    /// file leaves no room for it.
    fn round(&mut self, _: &Leg, _at: f64, _rear: f64) -> Result<Option<Arc<Leg>>, String> {
        Err("a crew keeps to its way here".into())
    }
}

impl<F: FnMut(&Leg, Option<&str>) -> Result<Arc<Leg>, String>> Relay for F {
    fn leg(&mut self, leg: &Leg, avoid: Option<&str>) -> Result<Arc<Leg>, String> {
        self(leg, avoid)
    }
}

/// A leg on the map, in as few pieces as it has turns: each with whether it
/// goes over open ground.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
pub(super) struct Course {
    pieces: Vec<([DVec2; 2], bool)>,
    pub open: bool,
}

impl Course {
    pub fn new(trip: &Motion) -> Self {
        let mut pieces: Vec<([DVec2; 2], bool)> = Vec::new();
        for (i, p) in trip.points.windows(2).enumerate() {
            let [a, b] = [p[0].xz(), p[1].xz()];
            let Some(way) = (b - a).try_normalize() else {
                continue;
            };
            let open = trip.ribbon_at(i + 1) == Ribbon::Open;
            match pieces.last_mut() {
                Some(([from, to], was))
                    if *was == open && (*to - *from).normalize().dot(way) > 1. - 1e-12 =>
                {
                    *to = b;
                }
                _ => pieces.push(([a, b], open)),
            }
        }
        Self {
            open: pieces.iter().any(|p| p.1),
            pieces,
        }
    }

    /// The parts over open ground.
    fn off_road(&self) -> impl Iterator<Item = [DVec2; 2]> {
        self.pieces.iter().filter(|p| p.1).map(|p| p.0)
    }

    /// Whether two files on these ways could stand in each other's way for
    /// good, off the roads. Where they only cross one goes on after the
    /// other: bodies keep apart along the map's axes, and as long as neither
    /// comes towards the other along one of them somebody can always go.
    pub fn conflicts(&self, other: &Self) -> bool {
        let clash = |a: [DVec2; 2], b: [DVec2; 2]| {
            let [u, v] = [a, b].map(|p| (p[1] - p[0]).normalize());
            let towards = (u * v).min_element() < -1e-9;
            (towards || u.dot(v) > 0.5) && touch(a, b)
        };
        (self.open || other.open)
            && self.pieces.iter().any(|&(a, open)| {
                (other.pieces.iter()).any(|&(b, off)| (open || off) && clash(a, b))
            })
    }
}

/// Whether bodies in the middle of these lines come to touch: whether the
/// ways from one line to the other meet the box that two of them need.
fn touch(a: [DVec2; 2], b: [DVec2; 2]) -> bool {
    let (from, u, v) = (a[0] - b[0], a[1] - a[0], b[1] - b[0]);
    [DVec2::X, DVec2::Y, u.perp(), v.perp()].iter().all(|n| {
        let [at, u, v] = [from, u, -v].map(|d| d.dot(*n));
        let reach = PAST * (n.x.abs() + n.y.abs());
        at + u.min(0.) + v.min(0.) < reach && at + u.max(0.) + v.max(0.) > -reach
    })
}

impl Leg {
    pub(super) fn off_road(&self) -> impl Iterator<Item = [DVec2; 2]> {
        self.course.off_road()
    }

    /// This leg as far as `at`, and `next` from there on.
    pub(crate) fn turned_off(&self, at: f64, next: &Motion) -> Arc<Self> {
        Self::compiled(self.forecast.turned_off(&self.offsets, at, next))
    }

    /// What took whoever is to walk this off the roads, if they walked the
    /// `old` one until this edit.
    pub(crate) fn cause_after(&self, old: &Self, edit: &str) -> Option<String> {
        match &old.cause {
            _ if !self.course.open => None,
            _ if !old.course.open => Some(edit.to_owned()),
            // That is out of the way again, but not all of it.
            cause => cause.clone().filter(|id| id != edit),
        }
    }

    pub(crate) fn caused(self: Arc<Self>, cause: Option<String>) -> Arc<Self> {
        if self.cause == cause {
            return self;
        }
        let leg = Self::clone(&self);
        Arc::new(Self { cause, ..leg })
    }

    /// Where along it somebody comes to the road from the door, and where
    /// they leave it.
    pub(crate) fn passes(&self, p: DVec2) -> Option<f64> {
        let points = self.forecast.points.iter().zip(&self.offsets);
        (points.filter(|(q, _)| q.xz().distance(p) < 1e-3))
            .map(|(_, &d)| d)
            .next()
    }

    pub(crate) fn trip(&self) -> &Motion {
        &self.forecast
    }

    /// Points along it from one distance to another, half a metre apart.
    pub(crate) fn file(&self, from: f64, to: f64) -> Vec<DVec2> {
        let steps = ((to - from) * 2.).floor().max(-1.) as i32;
        let at = |i| self.point(from + f64::from(i) * 0.5).0.xz();
        (0..=steps).map(at).collect()
    }
}

impl Agent {
    /// Still to come to the end of the trip, in the file.
    fn follows(&self) -> bool {
        !matches!(self.state, State::Idle | State::Arrived) && !self.withdrawn()
    }
}

impl Lane {
    /// Everyone out keeps the leg they are on: there is no other from their
    /// door. Nobody sets out.
    pub(super) fn shut(&mut self, people: &mut [Agent], traversal: Option<usize>) -> Option<usize> {
        self.barred = true;
        let leg = self.leg.clone();
        let out = |a: &Agent| a.position.is_some() && a.tail.is_none();
        let n = people.iter().filter(|a| out(a)).count() as u16;
        if n == 0 {
            return None;
        }
        for a in people.iter_mut().filter(|a| out(a)) {
            a.tail = Some(self.tails.len());
        }
        self.tails.push(Tail {
            distance_um: leg.prefix_um(leg.forecast.tick),
            leg: Some(leg),
            remaining: n,
            count: n,
            traversal,
            barred: false,
        });
        Some(self.tails.len() - 1)
    }

    /// See to everyone who keeps an old leg that the edit has cut. `fresh` is
    /// the cohort it made: whoever set out behind it, or is to, had the same
    /// leg until now. With no way round for them they stop if they `must`, or
    /// did already.
    pub(super) fn go_round(
        &mut self,
        (first_seat, people): (usize, &mut [Agent]),
        fresh: Option<usize>,
        relay: &mut impl Relay,
        must: bool,
    ) -> Result<Vec<usize>, String> {
        let mut turned = Vec::new();
        for i in 0..self.tails.len() {
            let Some(leg) = self.tails[i].leg.clone() else {
                continue;
            };
            let far = |a: &Agent| match a.position {
                Some(_) => leg.forecast.goal(a.elapsed).min(leg.forecast.distance),
                None => -1.,
            };
            let mut file: Vec<(f64, usize)> = (people.iter().enumerate())
                .filter(|(_, a)| a.tail == Some(i) && a.follows())
                .map(|(k, a)| (far(a), k))
                .collect();
            file.sort_by(|a, b| a.0.total_cmp(&b.0));
            let must = std::mem::take(&mut self.tails[i].barred) || must;
            let mut first = true;
            while let Some(&(rear, _)) = file.iter().find(|f| f.0 >= 0.) {
                let Some(cut) = relay.cut(&leg, rear)? else {
                    break;
                };
                let later = file.split_off(file.partition_point(|f| f.0 <= cut.max(rear)));
                let mut now = std::mem::replace(&mut file, later);
                if self.tails[i].traversal.is_some() {
                    return Err("distances walked are being tracked".into());
                }
                let (front, leader) = *now.last().expect("the rear one");
                let who = people[leader].who(first_seat + leader);
                let next = relay.round(&leg, front, rear).and_then(|next| {
                    let turns = |next: &Arc<Leg>| {
                        let line = next.between_places((rear - 1.).max(0.), front + LOOK);
                        let line: Vec<_> = line.iter().map(|p| p.xz()).collect();
                        let length = line.windows(2).map(|p| p[0].distance(p[1])).sum();
                        now.len() == 1 || passes_crew(&line, [0., length])
                    };
                    next.filter(turns)
                        .ok_or_else(|| format!("wait for {who} to pass"))
                });
                let (next, barred) = match next {
                    Ok(next) => (next, false),
                    Err(_) if must && relay.shut() => (leg.clone(), true),
                    Err(e) => return Err(e),
                };
                self.tails[i].remaining -= now.len() as u16;
                self.tails[i].count -= now.len() as u16;
                if std::mem::take(&mut first) && fresh == Some(i) {
                    let behind = people.iter().enumerate();
                    let behind = behind.filter(|(_, a)| a.tail.is_none() && a.follows());
                    now.extend(behind.map(|(k, a)| (far(a), k)));
                }
                for &(_, k) in &now {
                    people[k].tail = Some(self.tails.len());
                    if people[k].position.is_some() {
                        people[k].next = next.sample(people[k].elapsed).1;
                    }
                    if !barred {
                        turned.push(k);
                    }
                }
                self.tails.push(Tail {
                    distance_um: next.prefix_um(next.forecast.tick),
                    leg: Some(next),
                    remaining: now.len() as u16,
                    count: now.len() as u16,
                    traversal: None,
                    barred,
                });
            }
        }
        for tail in &mut self.tails {
            if tail.remaining == 0 {
                tail.leg = None;
            }
        }
        Ok(turned)
    }

    /// Whether somebody of this crew has no way on, and stays where they are.
    pub(super) fn stops(&self, a: &Agent) -> bool {
        a.tail.map_or(self.barred, |i| self.tails[i].barred)
    }
}

/// The rest of the way of somebody out with their crew.
#[cfg(feature = "viewer")]
pub(crate) struct Ahead {
    /// Along the ground.
    pub line: Vec<glam::DVec3>,
    /// It leaves the roads still.
    pub open: bool,
    /// One end of it is where goods for work lie, off the roads.
    pub work: bool,
    /// The edit that took them off the roads, by what that was made to.
    pub cause: Option<String>,
    /// Their crew sets out by road the next time.
    pub once: bool,
    /// They stay where they are: there is none.
    pub stopped: bool,
}

#[cfg(feature = "viewer")]
impl super::Traffic {
    pub(crate) fn crew_ahead(&self, id: usize) -> Option<Ahead> {
        let a = self.agents.get(id)?;
        a.position.filter(|_| a.follows())?;
        let lane = &self.lanes[a.lane?];
        let leg = lane.leg_for(a);
        let trip = &leg.forecast;
        let walked = trip.goal(a.elapsed).min(trip.distance);
        let (from, to, _) = leg.endpoints();
        let to_come = trip.points.len().min(a.next.max(1))..trip.points.len();
        Some(Ahead {
            line: leg.on_ground(walked, trip.distance),
            open: to_come
                .into_iter()
                .any(|i| trip.ribbon_at(i) == Ribbon::Open),
            work: [from, to]
                .iter()
                .any(|id| id.starts_with(super::build::ORDER)),
            cause: leg.cause.clone(),
            once: !lane.leg.course.open,
            stopped: lane.stops(a),
        })
    }

    /// Whom the crew of somebody lets through before it sets out, if either
    /// leaves the roads: the first one of those.
    pub(crate) fn lets_through(&self, lane: usize) -> Option<usize> {
        let other = self.lanes[lane].yield_to?;
        let open = |l: usize| self.lanes[l].active_legs().any(|leg| leg.course.open);
        (open(lane) || open(other)).then(|| self.first_of(other))?
    }

    /// The first one of a crew who is on its trip.
    pub(crate) fn first_of(&self, lane: usize) -> Option<usize> {
        (self.agents.iter()).position(|a| a.lane == Some(lane) && a.follows())
    }

    /// The first one of each crew that waits at its door for one of another.
    pub(crate) fn let_through(&self) -> impl Iterator<Item = (usize, usize)> {
        (0..self.lanes.len()).filter_map(|l| Some((self.first_of(l)?, self.lets_through(l)?)))
    }
}

#[test]
fn files_off_the_road_give_way_unless_they_only_cross() {
    let course = |a: [f64; 2], b: [f64; 2]| Course {
        pieces: vec![([a.into(), b.into()], true)],
        open: true,
    };
    let east = course([0., 0.], [10., 0.]);
    // Head on half a metre beside it, along it, and slanting towards it.
    for (a, b) in [
        ([10., 0.5], [0., 0.5]),
        ([2., 0.5], [9., 0.5]),
        ([9., 5.], [3., -5.]),
    ] {
        assert!(east.conflicts(&course(a, b)), "{a:?} {b:?}");
    }
    // Square across it, and past it with room for both.
    for (a, b) in [([5., -5.], [5., 5.]), ([10., 1.], [0., 1.])] {
        assert!(!east.conflicts(&course(a, b)), "{a:?} {b:?}");
    }
}

#[test]
fn a_crew_with_no_way_left_stops_and_goes_on_once_one_opens() {
    use crate::{
        RoadClosure, Session, Trial,
        traffic::{TrafficStatus, walk::Nowhere},
    };
    /// Land that is shut between these pairs of houses, just ahead of whoever
    /// is out.
    struct Land(&'static [[&'static str; 2]]);
    const ALL: &[[&str; 2]] = &[["mill", "store"], ["mill", "bakery"]];
    impl Land {
        fn keeps(&self, leg: &Leg) -> bool {
            let (from, to, _) = leg.endpoints();
            self.0.contains(&[from, to]) || self.0.contains(&[to, from])
        }
    }
    impl Relay for Land {
        fn leg(&mut self, leg: &Leg, _: Option<&str>) -> Result<Arc<Leg>, String> {
            if self.keeps(leg) {
                return Err("no way".into());
            }
            Ok(Leg::compiled(leg.forecast.clone()))
        }
        fn shut(&self) -> bool {
            !self.0.is_empty()
        }
        fn cut(&mut self, leg: &Leg, from: f64) -> Result<Option<f64>, String> {
            Ok(self.keeps(leg).then_some(from + 2.))
        }
    }
    let play = |scene: &str| {
        let mut s = Session::default();
        for line in scene.lines().take(2) {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        let Some(Trial::Traffic(t)) = s.trial.take() else {
            unreachable!()
        };
        t
    };
    let mut t = play(include_str!("../../scenes/supply.jsonl"));
    let edit = |t: &mut super::Traffic, must, shut| {
        let mut reply = RoadClosure {
            id: "wall".into(),
            closed: false,
            rerouted: vec![],
            past_fork: vec![],
            stranded: vec![],
        };
        t.migrate(None, &mut reply, must, Land(shut));
        t.turn_anew(&mut Nowhere);
        reply.stranded.len()
    };
    let out = |t: &super::Traffic| -> Vec<_> { t.agents.iter().map(|a| a.position).collect() };
    t.advance(300).unwrap();
    assert!(out(&t).iter().flatten().count() > 0);
    // The player's own edit is refused, and so changes nothing for them.
    assert!(edit(&mut t.clone(), false, ALL) > 0);
    // What cannot be refused stops them where they are, with what they carry.
    assert_eq!(edit(&mut t, true, ALL), 0);
    let stopped = out(&t);
    t.advance(600).unwrap();
    assert_eq!(out(&t), stopped);
    assert_eq!(edit(&mut t, false, &[]), 0);
    for _ in 0..40 {
        t.advance(500).unwrap();
    }
    assert_eq!(t.status, TrafficStatus::Shortage);

    // Two crews stop, one after the other, while a third goes on, and the
    // front one of the first is off the job for a while. Whenever that is,
    // the way opens to them at once and as much gets delivered.
    const TO: [[&str; 2]; 4] = [
        ["store", "mill"],
        ["mill", "bakery"],
        ["bakery", "store"],
        ["store", "mill"],
    ];
    let mut t = play(include_str!("../../scenes/production.jsonl"));
    let end = |t: &mut super::Traffic| {
        for _ in 0..80 {
            t.advance(500).unwrap();
        }
        let board = t.supply.as_ref().unwrap();
        let there = board.requests.iter().map(|r| r.delivered);
        (t.status, there.collect::<Vec<_>>())
    };
    let whole = end(&mut t.clone());
    assert!(whole.1.iter().all(|&units| units > 0), "{whole:?}");
    while t.status == TrafficStatus::Running {
        for i in 0..3 {
            let (one, both) = (&TO[i..=i], &TO[i..i + 2]);
            let (mut t, at) = (t.clone(), t.tick);
            assert_eq!(edit(&mut t, true, one), 0);
            t.advance(400).unwrap();
            assert_eq!(edit(&mut t, true, both), 0);
            let front = (t.agents.iter())
                .position(|a| a.lane == Some(i) && a.position.is_some() && t.lanes[i].stops(a));
            if let Some(front) = front {
                t.duty(front, false, &mut Nowhere).unwrap();
            }
            t.advance(1200).unwrap();
            assert_eq!(edit(&mut t, false, &[]), 0, "{both:?} at {at}");
            t.advance(3000).unwrap();
            assert_ne!(t.status, TrafficStatus::Stalled, "{both:?} at {at}");
            if let Some(front) = front {
                t.duty(front, true, &mut Nowhere).unwrap();
            }
            assert_eq!(end(&mut t), whole, "{both:?} at {at}");
        }
        t.advance(250).unwrap();
    }
}
