//! Where everyone in a crew is seen. The road kind is all the simulation
//! knows of a vehicle: a crew with cargo tows the one its road kind names,
//! on that road's trail. Whoever has the shafts leaves them to the next at
//! the same bed, or takes the vehicle home if nobody is left there.
use super::{Agent, Lane, Leg, State, Trail, recall::Turn, walk::Walk};
use crate::{Pose, motion::Footing};
use glam::DVec3;
use std::f64::consts::{PI, TAU};

/// How wide of the vehicle someone walks round it to the shafts.
const ROUND: f64 = 1.;
/// How far from the middle of a doorstep, and from its door, someone stands
/// whose work is in the building: clear of whoever goes in and out.
const BESIDE_DOOR: [f64; 2] = [0.95, 0.75];

/// Someone's place in their crew, counted in departure order.
#[derive(Clone, Copy, Default)]
pub(super) struct Member<'a> {
    pub number: usize,
    /// The whole crew. Empty while nobody left its file: the first at each
    /// vehicle has it.
    crew: &'a [Agent],
}

/// What someone has to do with the vehicle their place in the crew is at.
pub(super) struct Shafts<'a> {
    /// The place they fill in the file: the first from when they had it.
    pub seat: usize,
    /// Whether it is theirs now.
    pub has: bool,
    /// Who had it before them, if it was handed over.
    pub from: Option<&'a Agent>,
}

impl<'a> Member<'a> {
    pub fn first(crew: &'a [Agent]) -> Self {
        let whole = !crew.iter().any(Agent::withdrawn);
        Self {
            number: 0,
            crew: if whole { &[] } else { crew },
        }
    }

    /// Whether someone has a place in the crew's trip.
    pub fn counts(a: &Agent) -> bool {
        a.state != State::Idle || a.recall.is_some()
    }

    /// Follow a vehicle that takes this many from hand to hand. The first at
    /// it has it. Whoever leaves the file hands it to the next at it who is
    /// still in the file at that moment, and with nobody left keeps it. So it
    /// is always with exactly one, whatever the order they left in.
    pub fn shafts(&self, most: usize) -> Shafts<'a> {
        let nth = |n: usize| self.crew.iter().filter(|a| Self::counts(a)).nth(n);
        let first = self.number - self.number % most;
        let (mut has, mut from, mut held) = (first, None, first == self.number);
        while let Some(a) = nth(has)
            && let Some(order) = a.left_as()
            && let Some(next) = (has + 1..first + most)
                .find(|&n| nth(n).is_some_and(|b| b.left_as().is_none_or(|o| o > order)))
        {
            (has, from) = (next, Some(a));
            held |= next == self.number;
        }
        let has = has == self.number;
        Shafts {
            seat: if held { first } else { self.number },
            has,
            from: from.filter(|_| has),
        }
    }
}

pub(super) struct Stand {
    pub at: DVec3,
    pub facing: DVec3,
    pub cart: Option<Cart>,
    /// Whether they have the shafts of that cart in hand.
    pub pulls: bool,
    /// Whether their load rides in a cart ahead.
    pub follows: bool,
    line: Line,
    pub walked: f64,
    walking: Option<u64>,
}

pub(super) struct Cart {
    pub vehicle: usize,
    pub reach: f32,
    pub grip: DVec3,
    pub axle: DVec3,
    pub rolled: f64,
}

/// What the feet follow.
enum Line {
    /// The leg, or beside it by this much.
    Leg(DVec3),
    /// The leg from its end to its start.
    Back,
    Straight,
}

impl Stand {
    /// Someone on foot with empty hands.
    pub fn alone(at: DVec3, facing: DVec3, walked: f64, walking: Option<u64>) -> Self {
        Self {
            at,
            facing,
            cart: None,
            pulls: false,
            follows: false,
            line: walking.map_or(Line::Straight, |_| Line::Leg(DVec3::ZERO)),
            walked,
            walking,
        }
    }

    /// Someone on foot with empty hands who steps off the road or back.
    pub fn aside(at: DVec3, facing: DVec3, walked: f64, walking: Option<u64>) -> Self {
        Self {
            line: Line::Straight,
            ..Self::alone(at, facing, walked, walking)
        }
    }

    /// The far end of the vehicle at this place, if there is one.
    pub fn rear(&self) -> Option<DVec3> {
        let cart = self.cart.as_ref()?;
        Some(cart.grip + (cart.axle - cart.grip).normalize() * f64::from(cart.reach))
    }

    pub fn pose(&self, leg: &Leg, ground: &impl Footing, next: usize) -> Pose {
        let trip = &leg.forecast;
        let point = |d: f64| match self.line {
            Line::Leg(beside) => {
                let (p, next) = leg.point(d);
                (p + beside, next)
            }
            Line::Back => leg.point((trip.distance - d).max(0.)),
            Line::Straight => (self.at + self.facing * (d - self.walked), next),
        };
        let heading = |next| match self.line {
            Line::Leg(_) => trip.heading_at(next),
            Line::Back => -trip.heading_at(next),
            Line::Straight => self.facing,
        };
        let at = Some(self.at);
        trip.foot_pose(ground, at, self.walked, self.walking, point, heading)
    }
}

fn smooth(t: f64) -> f64 {
    t * t * (3. - 2. * t)
}

fn level(mut v: DVec3) -> Option<DVec3> {
    v.y = 0.;
    v.try_normalize()
}

impl Lane {
    /// Where someone of this crew is seen. None while they are still behind
    /// the door they walk out of, or in a building.
    pub(super) fn stands(&self, a: &Agent, m: Member<'_>) -> Option<Stand> {
        if let Some(stand) = a.alone().and_then(Walk::stand) {
            return Some(stand);
        }
        if self.stays() && !a.away() {
            return Some(self.at_work(m));
        }
        let sim = a.position?;
        if a.withdrawn() {
            return Some(self.stands_apart(a, m, sim));
        }
        let leg = self.leg_for(a);
        let trip = &leg.forecast;
        let travelled = trip.goal(a.elapsed).min(trip.distance);
        let mut stand = Stand {
            at: sim,
            facing: trip.heading_at(a.next),
            cart: None,
            pulls: false,
            follows: false,
            line: Line::Leg(DVec3::ZERO),
            walked: travelled,
            walking: (a.state == State::Walking).then_some(a.elapsed),
        };
        if self.flow.cargo.is_none() {
            return Some(stand);
        }
        let on = |at| leg.trails.iter().find(|t| t.covers(at));
        let taking = (leg.trails.iter()).find_map(|t| {
            let turn = self.turning(m.shafts(t.most).from?)?;
            (travelled < turn.at && t.covers(turn.at)).then_some((t, turn))
        });
        if let Some((trail, turn)) = taking {
            // The vehicle stands where it was left. They walk round it on
            // the side its last puller does not step out to.
            let own = Member {
                number: m.number,
                ..Member::default()
            };
            let from = leg.drawn(own, travelled).max(0.);
            let t = smooth(turn.done);
            let at = from + (turn.at - from) * t;
            let grip = leg.point(turn.at).0;
            let (p, next) = leg.point(at);
            let beside = level(grip - turn.side).unwrap_or_default() * (ROUND * (PI * t).sin());
            stand.at = p + beside;
            stand.facing = trip.heading_at(next);
            stand.line = Line::Leg(beside);
            stand.walked = at;
            stand.walking = (turn.done > 0. && turn.done < 1.).then_some(a.wait_ticks);
            stand.cart = Some(trail.cart(turn.at, grip));
            stand.pulls = turn.done >= 1.;
            return Some(stand);
        }
        let at = leg.drawn(m, travelled);
        if at < 0. {
            return None;
        }
        if at != travelled {
            let (p, next) = leg.point(at);
            (stand.at, stand.facing, stand.walked) = (p, trip.heading_at(next), at);
        }
        if let Some(trail) = on(at) {
            stand.pulls = m.shafts(trail.most).has;
            stand.follows = !stand.pulls;
            if stand.pulls {
                let cart = trail.cart(at, stand.at);
                stand.facing = level(cart.grip - cart.axle).unwrap_or(stand.facing);
                stand.cart = Some(cart);
            }
        }
        Some(stand)
    }

    /// Someone at work in the building, as they are seen from outside: by its
    /// door, one on each side and further out in turn. They are inside.
    fn at_work(&self, m: Member<'_>) -> Stand {
        let [aside, out] = BESIDE_DOOR;
        // The last point of the way in is behind the door.
        let door = self.leg.offsets[self.leg.offsets.len() - 2];
        let at = (door - out - (m.number / 2) as f64).max(0.);
        let (p, next) = self.leg.point(at);
        let inwards = self.leg.forecast.heading_at(next);
        let side = if m.number.is_multiple_of(2) {
            aside
        } else {
            -aside
        };
        let p = p + DVec3::new(-inwards.z, 0., inwards.x) * side;
        Stand {
            line: Line::Straight,
            ..Stand::alone(p, -inwards, at, None)
        }
    }

    /// Someone who left the file, with what they carry.
    fn stands_apart(&self, a: &Agent, m: Member<'_>, sim: DVec3) -> Stand {
        let leg = self.leg_for(a);
        let trip = &leg.forecast;
        let travelled = trip.goal(a.elapsed).min(trip.distance);
        let ahead = trip.heading_at(a.next);
        let walking = (a.state == State::Walking).then_some(a.elapsed);
        let turn = a.turning(leg);
        // Whoever walked behind the vehicle is seen further back than their
        // own place. They stay there until their way home comes past it.
        let recall = a.recall.as_ref().expect("withdrawn");
        let left_at = trip.goal(recall.from).min(trip.distance);
        let seen = if self.flow.cargo.is_some() {
            travelled.min(leg.drawn(m, left_at).max(0.))
        } else {
            travelled
        };
        let (road, next) = leg.point(seen);
        let ahead = if seen < travelled {
            trip.heading_at(next)
        } else {
            ahead
        };
        let walking = walking.filter(|_| seen == travelled || turn.is_some());
        let mut stand = Stand {
            at: if seen < travelled { road } else { sim },
            facing: -ahead,
            cart: None,
            pulls: false,
            follows: false,
            line: Line::Back,
            walked: trip.distance - seen,
            walking,
        };
        if let Some(turn) = turn {
            let from = leg.point(travelled).0;
            let out = turn.side.distance(from);
            if seen < travelled && out > 0. {
                stand.at = road + (turn.side - road) * (sim.distance(from) / out);
            }
            stand.line = Line::Straight;
            stand.walked = stand.at.distance(turn.side);
            stand.facing = if turn.out {
                level(road - turn.side).unwrap_or(ahead)
            } else {
                ahead
            };
        }
        let keeps = |t: &&Trail| t.covers(travelled) && m.shafts(t.most).has;
        if self.flow.cargo.is_some()
            && let Some(trail) = leg.trails.iter().find(keeps)
        {
            // Homeward the axle follows over the road just walked.
            let behind = leg.point((travelled + trail.hitch).min(trip.distance)).0;
            let back = (behind - sim).try_normalize().unwrap_or(ahead);
            let mut cart = trail.cart(travelled, sim);
            let home = sim + back * trail.hitch;
            if let Some(turn) = turn {
                // The vehicle comes round about whoever holds the shafts.
                let (from, to) = (cart.axle - sim, home - sim);
                let yaw = |v: DVec3| v.z.atan2(v.x);
                let sweep = (yaw(to) - yaw(from)).rem_euclid(TAU);
                let sweep = if sweep > PI + 1e-6 {
                    sweep - TAU
                } else {
                    sweep
                };
                let t = smooth(turn.swung);
                let at = yaw(from) + sweep * t;
                let rise = from.y + (to.y - from.y) * t;
                let flat = (trail.hitch * trail.hitch - rise * rise).max(0.).sqrt();
                cart.axle = sim + DVec3::new(at.cos() * flat, rise, at.sin() * flat);
            } else {
                cart.axle = home;
                cart.rolled = -cart.rolled;
            }
            stand.facing = level(cart.grip - cart.axle).unwrap_or(stand.facing);
            stand.cart = Some(cart);
            stand.pulls = true;
        }
        stand
    }

    /// Where someone who left the file stopped for the next to take over.
    pub(super) fn turning(&self, a: &Agent) -> Option<Turn> {
        a.turning(self.leg_for(a))
    }
}

impl Trail {
    /// The vehicle with its puller's grip at this distance along the leg.
    fn cart(&self, at: f64, grip: DVec3) -> Cart {
        let (rolled, axle) = self.at(at, grip);
        Cart {
            vehicle: self.vehicle,
            reach: self.reach,
            grip,
            axle,
            rolled,
        }
    }
}
