//! Grant one convoy at a time on shared single-file segments. Even two
//! groups going the same way can interleave and steal each other's turning
//! space. Arbitrate only when legs change, never per person or per step.
use super::{Agent, Lane, Leg};
use glam::DVec3;

impl Leg {
    // Look for a common line segment walked in either direction.
    // Different routes may split the same road at different junctions.
    fn shares_road(&self, other: &Self) -> bool {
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

fn arbitrate(lanes: &mut [Lane], agents: &[Agent], new: impl Fn(usize, &Lane) -> bool) {
    // At most one entry per validated flow (one per crew in supply).
    let mut order: arrayvec::ArrayVec<_, { super::MAX_FLOWS }> = (0..lanes.len())
        .filter(|&i| lanes[i].active > lanes[i].arrived)
        .collect();
    let pending = |i, l: &Lane| l.waits() || new(i, l);
    order.sort_unstable_by_key(|&i| (pending(i, &lanes[i]), lanes[i].started_at, i));
    for (rank, &i) in order.iter().enumerate() {
        if !pending(i, &lanes[i]) {
            continue;
        }
        lanes[i].yield_to = order[..rank]
            .iter()
            .copied()
            .find(|&j| lanes[i].conflicts(&lanes[j]));
        lanes[i].yield_walker =
            (agents.iter()).position(|a| a.walk.as_ref().is_some_and(|w| w.blocks(&lanes[i])));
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
