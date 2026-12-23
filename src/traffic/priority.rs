//! Grant one convoy at a time on shared single-file segments. Even two
//! groups going the same way can interleave and steal each other's turning
//! space. Arbitrate only when legs change, never per person or per step.
use super::{Agent, Lane, Leg, walk::Phase};
use glam::DVec3;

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
// Someone walking alone asks and waits like a crew of one.
pub(super) fn admit(lanes: &mut [Lane], agents: &mut [Agent], started_now: Option<u64>) {
    arbitrate(lanes, agents, |_, l| Some(l.started_at) == started_now);
}

// An order between ticks cannot revoke a grant from someone who
// already stepped onto the street this tick.
pub(super) fn reassign(lanes: &mut [Lane], agents: &mut [Agent], crew: usize) {
    arbitrate(lanes, agents, |i, _| i == crew);
}

// Who comes first: the lowest.
type Turn = (bool, u64, usize);

fn arbitrate(lanes: &mut [Lane], agents: &mut [Agent], new: impl Fn(usize, &Lane) -> bool) {
    let n = lanes.len();
    // At most one entry per validated flow (one per crew in supply).
    let mut crews: arrayvec::ArrayVec<(Turn, usize), { super::MAX_FLOWS }> =
        (lanes.iter().enumerate())
            .filter(|(_, l)| l.active > l.arrived)
            .map(|(i, l)| ((l.waits() || new(i, l), l.started_at, i), i))
            .collect();
    crews.sort_unstable();
    let mut alone: Vec<(Turn, usize)> = (agents.iter().enumerate())
        .filter_map(|(id, a)| {
            let walk = a.walk.as_ref()?;
            let pending = match walk.phase {
                Phase::Waits => true,
                Phase::Walks => false,
                Phase::Pending | Phase::Stands => return None,
            };
            Some(((pending, walk.asked, n + id), id))
        })
        .collect();
    alone.sort_unstable();
    let leg = |id: usize| &agents[id].walk.as_ref().expect("a walker").way.leg;
    let before = |turn: Turn, conflicts: &dyn Fn(&Leg) -> bool| {
        let crew = (crews.iter().take_while(|c| c.0 < turn).map(|c| c.1))
            .find(|&j| lanes[j].active_legs().any(|l| conflicts(l)));
        let walker =
            (alone.iter().take_while(|w| w.0 < turn).map(|w| w.1)).find(|&id| conflicts(leg(id)));
        (crew, walker)
    };
    let yields: arrayvec::ArrayVec<_, { super::MAX_FLOWS }> = (crews.iter())
        .filter(|c| c.0.0)
        .map(|&(turn, i)| {
            let lane = &lanes[i];
            (
                i,
                before(turn, &|l| lane.active_legs().any(|a| a.shares_road(l))),
            )
        })
        .collect();
    let granted: Vec<_> = (alone.iter())
        .filter(|w| w.0.0)
        .filter(|&&(turn, id)| before(turn, &|l| leg(id).shares_road(l)) == (None, None))
        .map(|w| w.1)
        .collect();
    for (i, (crew, walker)) in yields {
        (lanes[i].yield_to, lanes[i].yield_walker) = (crew, walker);
    }
    for id in granted {
        agents[id].walk.as_mut().expect("a walker").phase = Phase::Walks;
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

    pub(super) fn conflicts(&self, other: &Self) -> bool {
        self.active_legs()
            .any(|a| other.active_legs().any(|b| a.shares_road(b)))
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
