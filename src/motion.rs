//! One replayable, fixed-step movement trial. No wall clock, RNG or renderer.
use crate::{Hit, World, geometry, in_bounds};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const TICK_HZ: u32 = 60;

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Waypoint {
    pub at: [f64; 2],
    /// Omit only at an unambiguous point.
    pub level: Option<String>,
}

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
    On {
        level: String,
        points: Vec<[f64; 2]>,
    },
    /// Mixed levels. Adjacent waypoints can switch only via stair landings.
    Via(Vec<Waypoint>),
}

impl Route {
    fn requested(&self, index: usize) -> Option<&str> {
        match self {
            Self::On { level, .. } => Some(level),
            Self::Via(points) => points[index].level.as_deref(),
            _ => None,
        }
    }

    fn custom_points(
        &self,
        world: &World,
        lift: f64,
        points: impl ExactSizeIterator<Item = [f64; 2]>,
    ) -> Result<Vec<DVec3>, String> {
        const LIMIT: &str = "travel requires 2..4096 points within +/-10000 m";
        if !(2..=4096).contains(&points.len()) {
            return Err(LIMIT.into());
        }
        points
            .enumerate()
            .map(|(i, at)| {
                if !in_bounds(at.into()) {
                    return Err(LIMIT.into());
                }
                let h = world.surface_at(at.into(), self.requested(i))?.elevation;
                Ok(DVec3::new(at[0], lift + h, at[1]))
            })
            .collect()
    }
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
    pub level: Option<String>,
    #[serde(skip)]
    levels: Levels,
    pub distance: f64,
    #[serde(flatten)]
    pub status: MotionStatus,
    #[serde(skip)]
    next: usize,
    #[serde(skip)]
    leg_start: f64,
}

// Changes are keyed by waypoint, not by elevation. Two disjoint spans
// can have exactly the same height. A shared forecast keeps this list
// once per lane; walkers only copy an ID when they actually change level.
#[derive(Clone, Debug, Default, PartialEq)]
struct Levels(Vec<(usize, String)>);

impl Levels {
    fn at(&self, next: usize, points: &[DVec3], position: DVec3) -> Option<&str> {
        let n = self.0.partition_point(|(start, _)| *start < next);
        let (start, id) = self.0[..n].last()?;
        // The foot of an ascending riser is still the lower landing.
        // Change owner as soon as the walker actually starts to rise.
        if *start != 0 && id != crate::terrain::GROUND && position == points[*start] {
            return Some(crate::terrain::GROUND);
        }
        Some(id)
    }

    fn profile(
        &mut self,
        world: &World,
        input: Vec<DVec3>,
        route: &Route,
        lift: f64,
        size: DVec3,
    ) -> Result<Vec<DVec3>, String> {
        let explicit = matches!(route, Route::Points(_) | Route::On { .. } | Route::Via(_));
        if world.spans.is_empty() && world.terrace.is_none() {
            if explicit && let Some(field) = &world.relief {
                return field.profile(input, lift);
            }
            return Ok(input);
        }
        let mut path = vec![input[0]];
        let mut owner = world.surface_at(input[0].xz(), route.requested(0))?.level;
        if !world.spans.is_empty() {
            self.0.push((0, owner.into()));
        }
        let flights = || {
            world
                .terrace
                .into_iter()
                .map(crate::Terrace::flight)
                .chain(world.spans.values().filter_map(|s| s.flight()))
        };
        let mut reachable = true;
        let unsupported = |level: &str| {
            format!(
                "leg lacks full-width support on {level}; use both stair landings to change elevation"
            )
        };
        for (i, pair) in input.windows(2).enumerate() {
            let (a, b) = (pair[0].xz(), pair[1].xz());
            let next = world.surface_at(b, route.requested(i + 1))?.level;
            let first = path.len();
            let link = flights().find_map(|f| f.direction(a, b).map(|up| (f, up)));
            if let Some((flight, up)) = link {
                flight.append(&mut path, lift, size.x, up);
                if owner != next {
                    // Treads and vertical risers belong to the span.
                    // The flat approach below the last riser is ground.
                    self.0
                        .push((if up { first } else { path.len() - 1 }, next.into()));
                    owner = next;
                }
            } else if owner != next {
                return Err(format!(
                    "no connection between {owner} and {next} on this leg; use both stair landings"
                ));
            } else if (owner != crate::terrain::GROUND || world.terrace.is_some())
                && pair[0].y != pair[1].y
            {
                // A waypoint partway up a flight is not a landing. Never
                // turn a stair or a cliff into a sloping approach.
                return Err(unsupported(owner));
            } else if explicit
                && owner == crate::terrain::GROUND
                && let Some(field) = &world.relief
            {
                let leg = field.profile(pair.to_vec(), lift)?;
                path.extend_from_slice(&leg[1..leg.len() - 1]);
            }
            path.push(pair[1]);
            if !world.spans.is_empty() && path.len() > 4096 {
                return Err("terrain profile exceeds 4096 points".into());
            }
            // A layout edit ends the trial. Sweep this fixed profile up to
            // its first contact, including relief facets and stair links.
            // Later waypoints still have to name valid levels and links.
            if reachable {
                for segment in path[first - 1..].windows(2) {
                    let cast = geometry::Cast::segment(segment[0], segment[1], size);
                    let stop = world.sweep_time(cast);
                    if link.is_none() && !world.supports_leg(owner, cast, segment[1], stop) {
                        return Err(unsupported(owner));
                    }
                    if stop.is_some() {
                        reachable = false;
                        break;
                    }
                }
            }
        }
        Ok(path)
    }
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
        let mut between = None;
        let lift = |p: DVec2| {
            let height = world.surface_at(p, None)?.elevation;
            Ok::<_, String>(DVec3::new(p.x, y + height, p.y))
        };
        let points: Vec<_> = match &route {
            Route::Doorway(id) => {
                let (from, to) = world.entry_line(id, y)?;
                vec![from, to]
            }
            Route::Path(id) => {
                let (_, inside) = world.entry_line(id, y)?;
                let snapshot = world.snapshot();
                let path = snapshot.path(id)?;
                path.iter()
                    .rev()
                    .copied()
                    .map(lift)
                    .chain([Ok(inside)])
                    .collect::<Result<_, _>>()?
            }
            Route::Between { from, to } => {
                let (_, origin) = world.entry_line(from, y)?;
                let (_, destination) = world.entry_line(to, y)?;
                let route = match map {
                    Some(snapshot) => snapshot.between(from, to)?,
                    None => world.snapshot().between(from, to)?,
                };
                between = Some([from.clone(), to.clone()]);
                std::iter::once(Ok(origin))
                    .chain(route.into_iter().map(lift))
                    .chain([Ok(destination)])
                    .collect::<Result<_, _>>()?
            }
            Route::Points(points) | Route::On { points, .. } => {
                route.custom_points(world, y, points.iter().copied())?
            }
            Route::Via(points) => route.custom_points(world, y, points.iter().map(|p| p.at))?,
        };
        if points.windows(2).any(|p| p[0] == p[1]) {
            return Err("travel legs must have nonzero length".into());
        }
        let mut levels = Levels::default();
        let points = levels.profile(world, points, &route, y, size)?;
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
            level: levels.at(1, &points, position).map(str::to_owned),
            points,
            position,
            levels,
            distance: 0.,
            status,
            next: 1,
            leg_start: 0.,
        })
    }

    pub fn moving(&self) -> bool {
        matches!(self.status, MotionStatus::Moving)
    }

    pub(crate) fn level_at(&self, next: usize, position: DVec3) -> Option<&str> {
        self.levels.at(next, &self.points, position)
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
        let id = self.level_at(self.next, self.position);
        if self.level.as_deref() != id {
            self.level = id.map(str::to_owned);
        }
    }
}
