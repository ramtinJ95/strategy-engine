//! Read-only contacts at the last committed distance. No tick or gait history.
use super::{Boundary, DVec3, GROUND, Motion, Serialize, Vec3Swizzles, World};

// Provisional metres. Scale horizontal distances down below 0.6 m width.
const STEP: f64 = 0.24;
const LIFT: f64 = 0.07;
const BOOT_HALF: f64 = 0.045;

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

impl Motion {
    pub(crate) fn solo_pose(&self, world: &World) -> Pose {
        // Only on inspection. Stop at first contact, even for an anchor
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
            self.moving(),
            point,
        )
    }

    pub(crate) fn foot_pose(
        &self,
        world: &World,
        position: Option<DVec3>,
        distance: f64,
        walking: bool,
        point: impl Fn(f64) -> (DVec3, usize),
    ) -> Pose {
        let scale = (self.size.x / 0.6).min(1.);
        let step = STEP * scale;
        let phase = distance / step;
        let k = phase.floor();
        let t = phase - k;
        let foot = |side: f64, stance: bool| {
            // Derive both the sample and its heading from the anchor, not
            // the moving centre. A stance can straddle a facet or a turn.
            let d = if stance {
                (k + 0.5) * step
            } else {
                (k - 0.5 + 2. * t) * step
            };
            // A terminal forecast ends at the exact sweep stop, which
            // can be short of its final waypoint.
            let (mut p, next) = if !self.moving() && d >= self.distance {
                (self.position, self.next.min(self.points.len() - 1))
            } else {
                point(d.max(0.))
            };
            let h = self.heading_at(next);
            p += DVec3::new(-h.z, 0., h.x) * (side * 0.16 * self.size.x);
            self.seat(world, next, &mut p, (BOOT_HALF + 0.005) * scale);
            let planted = stance || !walking || t == 0.;
            if !planted {
                p.y += LIFT * 4. * t * (1. - t);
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

    fn seat(&self, world: &World, next: usize, p: &mut DVec3, inset: f64) {
        // The span owns the flight even when the sample is on its ground
        // approach. A descending link records the change *to* ground.
        let changes = &self.levels.changes;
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
                world.spans.get(name)?.flight()
            })
            .or_else(|| world.terrace.map(crate::Terrace::flight));
        if !flight.is_some_and(|f| f.seat_foot(p, inset)) {
            let level = self.level_at(next, *p).unwrap_or(GROUND);
            p.y = world.road_height(p.xz(), level);
        }
    }
}
