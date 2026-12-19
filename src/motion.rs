//! One replayable, fixed-step movement trial. No wall clock, RNG or renderer.
use crate::{Hit, Level, World, geometry, in_bounds};
use glam::{DVec2, DVec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const TICK_HZ: u32 = 60;

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Route {
    /// Straight entry using the same endpoints as the doorway probe.
    Doorway(String),
    /// From the road along the inspected path, ending just inside the door.
    Path(String),
    /// Walk from inside one door to the other via the road network.
    Between { from: String, to: String },
    /// Explicit ground waypoints [x,z], in metres.
    Points(Vec<[f64; 2]>),
    /// Explicit waypoints on one level, including inside the overlap.
    On { level: Level, points: Vec<[f64; 2]> },
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MotionStatus {
    Moving,
    Arrived,
    Blocked { hit: Hit },
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Motion {
    pub tick: u64,
    pub speed: f64,
    pub size: DVec3,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub between: Option<[String; 2]>,
    pub points: Vec<DVec3>,
    pub position: DVec3,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<Level>,
    pub distance: f64,
    #[serde(flatten)]
    pub status: MotionStatus,
    #[serde(skip)]
    next: usize,
    #[serde(skip)]
    leg_start: f64,
}

impl Motion {
    pub(crate) fn start(
        world: &World,
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
    ) -> Result<Self, String> {
        Self::start_on(world, route, speed, width, height, None)
    }

    fn start_on(
        world: &World,
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
        map: Option<&crate::Snapshot<'_>>,
    ) -> Result<Self, String> {
        if !(0.1..=120.).contains(&speed) {
            return Err("speed must be 0.1..120 m/s".into());
        }
        let (size, y) = geometry::body(width, height)?;
        let requested = match &route {
            Route::On { level, .. } => Some(*level),
            _ => None,
        };
        let explicit = matches!(route, Route::Points(_) | Route::On { .. });
        let mut between = None;
        let lift = |p: DVec2| {
            let (height, _) = world.surface_at(p, requested)?;
            Ok::<_, String>(DVec3::new(p.x, y + height, p.y))
        };
        let points: Vec<_> = match route {
            Route::Doorway(id) => {
                let (from, to) = world.entry_line(&id, y)?;
                vec![from, to]
            }
            Route::Path(id) => {
                let (_, inside) = world.entry_line(&id, y)?;
                let snapshot = world.snapshot();
                let path = snapshot.path(&id)?;
                path.iter()
                    .rev()
                    .copied()
                    .map(lift)
                    .chain([Ok(inside)])
                    .collect::<Result<_, _>>()?
            }
            Route::Between { from, to } => {
                let (_, origin) = world.entry_line(&from, y)?;
                let (_, destination) = world.entry_line(&to, y)?;
                let route = match map {
                    Some(snapshot) => snapshot.between(&from, &to)?,
                    None => world.snapshot().between(&from, &to)?,
                };
                between = Some([from, to]);
                std::iter::once(Ok(origin))
                    .chain(route.into_iter().map(lift))
                    .chain([Ok(destination)])
                    .collect::<Result<_, _>>()?
            }
            Route::Points(points) | Route::On { points, .. } => {
                if !(2..=4096).contains(&points.len())
                    || !points.iter().all(|&p| in_bounds(p.into()))
                {
                    return Err("travel requires 2..4096 points within +/-10000 m".into());
                }
                points
                    .into_iter()
                    .map(|p| lift(p.into()))
                    .collect::<Result<_, _>>()?
            }
        };
        if points.windows(2).any(|p| p[0] == p[1]) {
            return Err("travel legs must have nonzero length".into());
        }
        // The shelf is convex. A ground leg may run through either mouth;
        // the continuous sweep stops it at solid rock, even at 120 m/s.
        // There is no climb link on this landform.
        if world.ridge.is_some() && points.windows(2).any(|p| p[0].y != p[1].y) {
            return Err("no connection between ground and ridge".into());
        }
        let points = match (&world.relief, world.terrace) {
            (Some(field), _) if explicit => field.profile(points, y)?,
            (_, Some(t)) => t.profile(points, y, width)?,
            _ => points,
        };
        let position = points[0];
        let status = match world.sweep(position.into(), position.into(), size.into())? {
            Some(hit) => MotionStatus::Blocked { hit },
            None => MotionStatus::Moving,
        };
        Ok(Self {
            tick: 0,
            speed,
            size,
            between,
            points,
            position,
            level: world
                .ridge
                .map(|r| r.resolve(DVec2::new(position.x, position.z), requested))
                .transpose()?,
            distance: 0.,
            status,
            next: 1,
            leg_start: 0.,
        })
    }

    pub fn moving(&self) -> bool {
        matches!(self.status, MotionStatus::Moving)
    }

    pub(crate) fn heading_at(&self, next: usize) -> DVec3 {
        let end = next.min(self.points.len() - 1);
        let mut delta = self.points[end] - self.points[end - 1];
        if delta.x == 0. && delta.z == 0. {
            // A vertical riser keeps the heading of the next tread.
            delta = self.points[end + 1] - self.points[end];
        }
        delta.y = 0.;
        delta.normalize()
    }

    // The layout is static during a trial. Sweep each straight leg once,
    // even for very long trips, and invert the same clock used by step.
    pub fn forecast(
        world: &World,
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
    ) -> Result<Self, String> {
        Self::forecast_on(world, route, speed, width, height, None)
    }

    pub(crate) fn forecast_on(
        world: &World,
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
        map: Option<&crate::Snapshot<'_>>,
    ) -> Result<Self, String> {
        let mut trip = Self::start_on(world, route, speed, width, height, map)?;
        if trip.moving() {
            trip.advance_to(world, f64::INFINITY);
            let estimate = (trip.distance * f64::from(TICK_HZ) / speed).ceil() as u64;
            // At a tick boundary the inverse can round either way.
            trip.tick = if estimate > 0 && trip.goal(estimate - 1) >= trip.distance {
                estimate - 1
            } else if trip.goal(estimate) < trip.distance {
                estimate + 1
            } else {
                estimate
            };
        }
        Ok(trip)
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn travelled(&self) -> impl Iterator<Item = DVec3> + '_ {
        self.points[..self.next]
            .iter()
            .copied()
            .chain((self.next < self.points.len()).then_some(self.position))
    }

    pub(crate) fn pose(&self) -> crate::render::Walker {
        crate::render::Walker::pose(
            self.position,
            self.size,
            self.heading_at(self.next),
            self.distance,
            self.moving(),
        )
    }

    pub(crate) fn goal(&self, tick: u64) -> f64 {
        tick as f64 * self.speed / f64::from(TICK_HZ)
    }

    pub(crate) fn advance(&mut self, world: &World, ticks: u32) {
        for _ in 0..ticks {
            if !self.moving() {
                break;
            }
            self.tick += 1;
            // Use the absolute tick, not repeated subtraction of dt. Sweep
            // each sub-leg so even a fast body cannot cut across a corner.
            self.advance_to(world, self.goal(self.tick));
        }
    }

    fn advance_to(&mut self, world: &World, goal: f64) {
        while self.distance < goal {
            let start = self.points[self.next - 1];
            let end = self.points[self.next];
            let length = start.distance(end);
            let leg_end = self.leg_start + length;
            let finish_leg = goal >= leg_end;
            let target = if finish_leg {
                end
            } else {
                start.lerp(end, (goal - self.leg_start) / length)
            };
            if let Some(mut hit) = world
                .sweep(self.position.into(), target.into(), self.size.into())
                .expect("validated body and endpoints")
            {
                hit.distance += self.distance;
                self.distance = hit.distance;
                self.position = hit.position;
                self.status = MotionStatus::Blocked { hit };
                break;
            }
            self.position = target;
            self.distance = goal.min(leg_end);
            if finish_leg {
                self.next += 1;
                self.leg_start = leg_end;
                if self.next == self.points.len() {
                    self.status = MotionStatus::Arrived;
                    break;
                }
            }
        }
    }
}
