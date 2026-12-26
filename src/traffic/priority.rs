//! Grant one convoy at a time on shared single-file segments. Even two
//! groups going the same way can interleave and steal each other's turning
//! space. Arbitrate only when legs change, never per person or per step.
//!
//! A crew whose way is shut while it is out holds the road only where it
//! stands. Once it has a way it asks for the road again, and waits there.
use super::{
    Agent, Lane, Leg, State,
    walk::{PAST, passes},
};
use glam::{DVec2, DVec3, Vec3Swizzles};

impl Leg {
    // Look for a common line segment walked in either direction.
    // Different routes may split the same road at different junctions.
    pub(super) fn shares_road(&self, other: &Self) -> bool {
        let (lo, hi) = self.bounds;
        let (min, max) = other.bounds;
        if lo.cmpgt(max).any() || min.cmpgt(hi).any() {
            return false;
        }
        let a = &self.forecast.points;
        let b = &other.forecast.points;
        a.windows(2).any(|s| {
            let axis = s[1] - s[0];
            let length = axis.length();
            let unit = axis / length;
            b.windows(2)
                .any(|t| overlap(s[0], unit, length, t[0], t[1]))
        })
    }
}

fn overlap(origin: DVec3, unit: DVec3, length: f64, start: DVec3, end: DVec3) -> bool {
    const EPS: f64 = 1e-7;
    let a = start - origin;
    let b = end - origin;
    let s = a.dot(unit);
    let t = b.dot(unit);
    s.max(t).min(length) - s.min(t).max(0.) > EPS
        && (a - s * unit).length_squared() < EPS * EPS
        && (b - t * unit).length_squared() < EPS * EPS
}

// Legs in progress keep their grant. Waiting groups are ordered by the
// tick they first requested passage, then by crew ID. A later departure
// cannot keep joining a stream and starve an older opposing request.
// Someone walking alone makes way for a crew. One they would meet on the
// stretch they are on, up to the next place with room, sets out after it.
pub(super) fn admit(lanes: &mut [Lane], agents: &[Agent], started_now: Option<u64>) {
    arbitrate(lanes, agents, |_, l| Some(l.started_at) == started_now);
}

// An order between ticks cannot revoke a grant from someone who
// already stepped onto the street this tick.
pub(super) fn reassign(lanes: &mut [Lane], agents: &[Agent], crew: usize) {
    arbitrate(lanes, agents, |i, _| i == crew);
}

// An edit gave crews that stood on the road a way again.
pub(super) fn ask_anew(lanes: &mut [Lane], agents: &[Agent], rested: &PerLane<bool>) {
    arbitrate(lanes, agents, |i, _| rested[i]);
}

// At most one entry per validated flow (one per crew in supply).
pub(super) type PerLane<T> = arrayvec::ArrayVec<T, { super::MAX_FLOWS }>;

/// Which crews stand where their way is shut.
pub(super) fn resting(lanes: &[Lane], agents: &[Agent]) -> PerLane<bool> {
    let crews = crews(lanes, agents);
    lanes.iter().zip(crews).map(|(l, c)| l.rests(c)).collect()
}

fn crews<'a>(lanes: &[Lane], mut agents: &'a [Agent]) -> PerLane<&'a [Agent]> {
    let crew = |l: &Lane| {
        agents
            .split_off(..usize::from(l.flow.count))
            .expect("its crew")
    };
    lanes.iter().map(crew).collect()
}

fn arbitrate(lanes: &mut [Lane], agents: &[Agent], new: impl Fn(usize, &Lane) -> bool) {
    let crews = crews(lanes, agents);
    let rests = resting(lanes, agents);
    let mut order: PerLane<_> = (0..lanes.len())
        .filter(|&i| lanes[i].active > lanes[i].arrived)
        .collect();
    let mut asks: PerLane<_> = (lanes.iter().enumerate())
        .map(|(i, l)| !rests[i] && (l.waits() || new(i, l)))
        .collect();
    // Whoever is out on the road and does not go on.
    let spots = |i: usize| -> Vec<DVec2> {
        crews[i]
            .iter()
            .filter_map(|a| Some(a.position?.xz()))
            .collect()
    };
    let mut stood: PerLane<_> = (0..lanes.len())
        .map(|i| {
            if rests[i] || asks[i] {
                spots(i)
            } else {
                Vec::new()
            }
        })
        .collect();
    let in_way = |stood: &PerLane<Vec<_>>, j: usize, i: usize| {
        i != j && !stood[j].is_empty() && lanes[i].comes_past(crews[i], &stood[j])
    };
    // An edit may have led someone who goes on to where others stand.
    for &i in &order {
        if !rests[i] && !asks[i] && order.iter().any(|&j| in_way(&stood, j, i)) {
            (asks[i], stood[i]) = (true, spots(i));
        }
    }
    order.sort_unstable_by_key(|&i| (asks[i], stood[i].is_empty(), lanes[i].started_at, i));
    // Whoever stands in another's way goes first.
    for at in order.partition_point(|&i| !asks[i])..order.len() {
        let rest = &order[at..];
        let next = (rest.iter()).position(|&i| !rest.iter().any(|&j| in_way(&stood, j, i)));
        order[at..=at + next.unwrap_or(0)].rotate_right(1);
    }
    let mut yields: PerLane<_> = lanes.iter().map(|l| (l.yield_to, l.yield_walker)).collect();
    for (rank, &i) in order.iter().enumerate() {
        if rests[i] {
            yields[i] = (None, None);
        }
        if !asks[i] {
            continue;
        }
        let first = order[..rank]
            .iter()
            .copied()
            .find(|&j| !rests[j] && lanes[i].conflicts(&lanes[j]) || in_way(&stood, j, i));
        let blocks = |a: &Agent| a.walk.as_ref().is_some_and(|w| w.blocks(&lanes[i]));
        // Whoever is out already is walked round, like any crew.
        let walker = (stood[i].is_empty()).then(|| agents.iter().position(blocks));
        yields[i] = (first, walker.flatten());
    }
    for (lane, yields) in lanes.iter_mut().zip(yields) {
        (lane.yield_to, lane.yield_walker) = yields;
    }
}

// A carrier already on the road cannot be sent back to the queue. A
// waiting crew, however, can change its request and arbitrate again.
pub(super) fn check_detour(lanes: &[Lane], i: usize, next: &Leg) -> Result<(), String> {
    if !lanes[i].waits()
        && let Some((j, _)) = lanes.iter().enumerate().find(|(j, l)| {
            i != *j
                && l.active > l.arrived
                && !l.waits()
                && l.active_legs().any(|old| next.shares_road(old))
        })
    {
        return Err(format!("detour conflicts with lane {j} right of way"));
    }
    Ok(())
}

impl Lane {
    /// Whether the crew lets someone else use the road first.
    pub(super) fn waits(&self) -> bool {
        self.yield_to.is_some() || self.yield_walker.is_some()
    }

    /// Whether nobody of the crew goes on before an edit opens a way: they
    /// stand where they are, or beside the road until the others are by.
    fn rests(&self, people: &[Agent]) -> bool {
        let last = Agent::last_coming(people);
        self.active > self.arrived
            && (people.iter())
                .filter(|a| !matches!(a.state, State::Idle | State::Arrived))
                .all(|a| match a.withdrawn() {
                    true => {
                        a.turned_aside()
                            && (last.is_some_and(|at| at < Some(a.elapsed))
                                || self.keeps_out(a, people))
                    }
                    false => self.stops(a),
                })
    }

    /// Whether someone of the crew has yet to come past any of these spots.
    fn comes_past(&self, people: &[Agent], spots: &[DVec2]) -> bool {
        let under_way = |a: &&Agent| !matches!(a.state, State::Idle | State::Arrived);
        people.iter().filter(under_way).any(|a| {
            let trip = &self.leg_for(a).forecast;
            let walked = (a.position).map_or(0., |_| trip.goal(a.elapsed).min(trip.distance));
            let (from, to) = match a.withdrawn() {
                true => (0., walked),
                false => (walked, trip.distance),
            };
            let line = self.leg_for(a).between_places(from, to);
            (line.windows(2))
                .any(|p| (spots.iter()).any(|&at| passes([p[0].xz(), p[1].xz()], at, PAST)))
        })
    }

    pub(super) fn conflicts(&self, other: &Self) -> bool {
        self.active_legs().any(|a| {
            other
                .active_legs()
                .any(|b| a.shares_road(b) || a.course.conflicts(&b.course))
        })
    }
}

#[test]
fn shared_road_requires_more_than_a_crossing_or_touch() {
    let check = |a, b| overlap(DVec3::ZERO, DVec3::X, 4., a, b);
    let x = DVec3::X;
    let y = DVec3::Y;
    assert!(check(x * 5., x * 3.));
    assert!(check(x * 3., -x));
    assert!(check(x, x * 3.));
    assert!(!check(x * 5., x * 4.));
    assert!(!check(x * 3. + y, x - y));
    assert!(!check(x * 3. + y, x + y));
}
