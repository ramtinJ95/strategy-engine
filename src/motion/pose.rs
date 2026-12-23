//! Read-only contacts at the last committed distance. No tick or gait history.
use super::{Boundary, DVec3, GROUND, Motion, Serialize, TICK_HZ, Vec3Swizzles, World};

// Provisional metres. Scale horizontal distances down below 0.6 m width.
const STEP: f64 = 0.24;
const LIFT: f64 = 0.07;
pub(crate) const BOOT_HALF: f64 = 0.045;

#[derive(Debug, Serialize)]
pub struct Foot {
    pub position: DVec3,
    pub planted: bool,
}

#[derive(Debug, Serialize)]
pub struct Pose {
    pub position: Option<DVec3>,
    pub left: Foot,
    pub right: Foot,
}

// A step is 2/5 of the walker's width, capped at 0.6 m wide. Use the
// distance ledger's micrometres only if both inputs round-trip exactly:
// never round a slightly different speed into a contact. The largest
// product is at most u64::MAX ticks × 120,000,000 µm/s × 5.
fn step_boundary(ticks: u64, speed: f64, width: f64) -> bool {
    let exact = |metres: f64| {
        let um = (metres * 1_000_000.).round();
        (um / 1_000_000. == metres).then_some(um as u128)
    };
    let (Some(rate), Some(span)) = (exact(speed), exact(width.min(0.6))) else {
        return false;
    };
    (u128::from(ticks) * rate * 5).is_multiple_of(u128::from(TICK_HZ) * span * 2)
}

impl Motion {
    pub(crate) fn solo_pose(&self, world: &World) -> Pose {
        // Stop at first contact, even for an anchor
        // ahead of a still-moving body. Traffic already has indexed offsets.
        let point = |d: f64| {
            let mut start = 0.;
            for (i, pair) in self.points.windows(2).enumerate() {
                let next = i + 1;
                if let Some(stop) = &self.stop
                    && stop.next == next
                    && d >= start + stop.hit.distance
                {
                    return (stop.hit.position, next);
                }
                let end = start + pair[0].distance(pair[1]);
                if d < end {
                    return (self.sample_leg(next, d, start, end), next);
                }
                start = end;
            }
            let last = self.points.len() - 1;
            (self.points[last], last)
        };
        self.foot_pose(
            world,
            Some(self.position),
            self.distance,
            self.moving().then_some(self.tick),
            point,
            |next| self.heading_at(next),
        )
    }

    pub(crate) fn foot_pose(
        &self,
        ground: &impl Footing,
        position: Option<DVec3>,
        distance: f64,
        walking_ticks: Option<u64>,
        point: impl Fn(f64) -> (DVec3, usize),
        heading: impl Fn(usize) -> DVec3,
    ) -> Pose {
        let scale = (self.size.x / 0.6).min(1.);
        let step = STEP * scale;
        let phase = distance / step;
        let k = phase.floor();
        // Keep the accepted horizontal sample bit-for-bit, even when the
        // quotient rounds to just before or after a transfer of support.
        let reach = phase - k;
        let swing = match walking_ticks {
            Some(ticks) if !step_boundary(ticks, self.speed, self.size.x) => reach,
            _ => 0.,
        };
        let foot = |side: f64, stance: bool| {
            // Derive both the sample and its heading from the anchor, not
            // the moving centre. A stance can straddle a facet or a turn.
            let d = if stance {
                (k + 0.5) * step
            } else {
                (k - 0.5 + 2. * reach) * step
            };
            // A terminal forecast ends at the exact sweep stop, which
            // can be short of its final waypoint.
            let (mut p, next) = if !self.moving() && d >= self.distance {
                (self.position, self.next.min(self.points.len() - 1))
            } else {
                point(d.max(0.))
            };
            let h = heading(next);
            p += DVec3::new(-h.z, 0., h.x) * (side * 0.16 * self.size.x);
            ground.seat(self, next, &mut p, (BOOT_HALF + 0.005) * scale);
            let planted = stance || swing == 0.;
            if !planted {
                p.y += LIFT * 4. * swing * (1. - swing);
            }
            Foot {
                position: p,
                planted,
            }
        };
        let left = (k as u64).is_multiple_of(2);
        Pose {
            position,
            left: foot(-1., left),
            right: foot(1., !left),
        }
    }
}

pub(crate) trait Footing {
    fn seat(&self, trip: &Motion, next: usize, p: &mut DVec3, inset: f64);
}

impl Footing for World {
    fn seat(&self, trip: &Motion, next: usize, p: &mut DVec3, inset: f64) {
        // The span owns the flight even when the sample is on its ground
        // approach. A descending link records the change *to* ground.
        let changes = &trip.levels.changes;
        let n = changes.partition_point(|c| c.start <= next);
        let flight = changes[..n]
            .last()
            .and_then(|c| {
                let name = if matches!(c.boundary, Boundary::Stairs { up: false })
                    && next <= c.start + 1
                {
                    &changes[n - 2].level
                } else {
                    &c.level
                };
                self.spans.get(name)?.flight()
            })
            .or_else(|| self.terrace.map(crate::Terrace::flight));
        if flight.is_some_and(|f| f.seat_foot(p, inset)) {
            return;
        }
        let level = trip.level_at(next, *p).unwrap_or(GROUND);
        // A foot on a deck stands on the deck the body rides, by the same
        // rule that carries the body's leg.
        if level == GROUND
            && next > 0
            && let Some(field) = &self.relief
        {
            let leg = [next - 1, next].map(|i| trip.points[i].xz());
            if field.seat_foot(leg, trip.size.xz(), p, inset) {
                return;
            }
        }
        p.y = self.road_height(p.xz(), level);
    }
}
