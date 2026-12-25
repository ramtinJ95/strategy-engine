//! One replayable, fixed-step movement trial. No wall clock, RNG or renderer.
#[cfg(test)]
pub(crate) mod fingerprint_tests;
mod pose;
pub(crate) use pose::{BOOT_HALF, Footing};
pub use pose::{Foot, Pose};

use crate::network::Routing;
use crate::routes::Ribbon;
use crate::{
    Hit, RoutePoint, World, geometry, in_bounds,
    spatial::Bounds,
    terrain::{GROUND, Transition},
};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const TICK_HZ: u32 = 60;

#[cfg(test)]
thread_local! { pub(crate) static LEG_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Waypoint {
    pub at: [f64; 2],
    /// Omit only at an unambiguous point.
    pub level: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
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
    /// Mixed levels. Switch only via paired stair or grade landings.
    Via(Vec<Waypoint>),
    /// Along the roads from any end to any other, with the way solved.
    #[serde(skip)]
    Walk { from: End, to: End },
}

/// Where a walk along the roads starts or ends.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// Inside a building's door.
    Door(String),
    /// On the ground beside a point of a road.
    Beside { road: DVec2, side: DVec2 },
    /// On open ground, off every road.
    At(DVec2),
    /// In the middle of a way.
    Here(DVec2),
}

impl End {
    /// Where someone stands who has come here, if it is out of doors.
    pub(crate) fn spot(&self) -> Option<DVec2> {
        match self {
            Self::Beside { side, .. } | Self::At(side) => Some(*side),
            Self::Door(_) | Self::Here(_) => None,
        }
    }

    // What they stand on off the road's own line, if they do.
    fn resolve<'a>(
        &self,
        read: &mut impl Reads<'a>,
        y: f64,
    ) -> Result<Option<Resolved<'a>>, String> {
        let (pos, level, ribbon) = match self {
            Self::Door(id) => {
                let (_, inside, level) = read.entry(id, y)?;
                (inside, level, Ribbon::Graded)
            }
            Self::Beside { side, .. } | Self::At(side) => {
                let support = read.support(*side, None)?;
                let at = DVec3::new(side.x, y + support.elevation, side.y);
                (at, support.level, Ribbon::Native)
            }
            Self::Here(_) => return Ok(None),
        };
        Ok(Some(Resolved {
            pos,
            level,
            ribbon,
            fitted: false,
        }))
    }
}

// A caller may already have the layout or the exact door-to-door solve.
pub(crate) enum Between<'s, 'a> {
    Read,
    Session(&'a crate::Session),
    Map(&'s crate::Snapshot<'a>),
    // Only candidate::trip supplies a solved path, shared with the wire itinerary.
    Solved(Vec<(RoutePoint<'a>, Ribbon)>),
}

#[derive(Clone, Copy)]
struct Resolved<'a> {
    pos: DVec3,
    level: &'a str,
    // What the leg ending here rides on.
    ribbon: Ribbon,
    fitted: bool,
}

// Only preparation reads geometry. The resulting Motion owns its whole
// profile and stop, and uses the same clock for both sources.
pub(crate) trait Reads<'a> {
    fn layers(&self) -> Option<&'a World> {
        None
    }

    fn entry(&mut self, id: &str, y: f64) -> Result<(DVec3, DVec3, &'a str), String>;
    fn path(&self, id: &str) -> Result<Vec<RoutePoint<'a>>, String>;
    /// Already split at treads and terrain facets, from the sill out.
    fn approach(&self, _id: &str, _door_only: bool) -> Option<&[DVec3]> {
        None
    }
    fn between(
        &mut self,
        from: &str,
        to: &str,
        width: f64,
    ) -> Result<Vec<(RoutePoint<'a>, Ribbon)>, String>;
    fn support(&mut self, p: DVec2, level: Option<&str>) -> Result<crate::Support<'a>, String>;
    fn road_height(&mut self, p: RoutePoint<'a>) -> Result<f64, String>;
    fn wet(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String>;
    fn profile(&mut self, points: Vec<DVec3>, lift: f64, size: DVec2)
    -> Result<Vec<DVec3>, String>;
    fn sweep(&mut self, cast: geometry::Cast) -> Result<Option<(f64, Hit)>, String>;
}

impl<'a> Reads<'a> for &'a World {
    fn layers(&self) -> Option<&'a World> {
        Some(*self)
    }
    fn entry(&mut self, id: &str, y: f64) -> Result<(DVec3, DVec3, &'a str), String> {
        let (from, to) = self.entry_line(id, y)?;
        Ok((from, to, self.sites[id].owner()))
    }
    fn path(&self, id: &str) -> Result<Vec<RoutePoint<'a>>, String> {
        Ok(self.snapshot().path(id)?.tagged(self).collect())
    }
    fn between(
        &mut self,
        from: &str,
        to: &str,
        width: f64,
    ) -> Result<Vec<(RoutePoint<'a>, Ribbon)>, String> {
        self.snapshot()
            .between_with(from, to, width, |p, native| (p, native))
    }
    fn support(&mut self, p: DVec2, level: Option<&str>) -> Result<crate::Support<'a>, String> {
        self.surface_at(p, level)
    }
    fn road_height(&mut self, p: RoutePoint<'a>) -> Result<f64, String> {
        Ok(World::road_height(self, p.at, p.level))
    }
    fn wet(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String> {
        match &self.relief {
            Some(field) => Ok(field.wet_uncarried(a, b, size)?),
            None => Ok(false),
        }
    }
    fn profile(
        &mut self,
        points: Vec<DVec3>,
        lift: f64,
        size: DVec2,
    ) -> Result<Vec<DVec3>, String> {
        match &self.relief {
            Some(field) => field.profile(points, lift, size),
            None => Ok(points),
        }
    }
    fn sweep(&mut self, cast: geometry::Cast) -> Result<Option<(f64, Hit)>, String> {
        Ok(self.sweep_cast(cast))
    }
}

/// For a route off the streets, past whatever is set out beside them.
impl<'a> Reads<'a> for &crate::world::Standing<'a> {
    fn layers(&self) -> Option<&'a World> {
        Reads::layers(&self.world)
    }
    fn entry(&mut self, id: &str, y: f64) -> Result<(DVec3, DVec3, &'a str), String> {
        Reads::entry(&mut { self.world }, id, y)
    }
    fn path(&self, id: &str) -> Result<Vec<RoutePoint<'a>>, String> {
        Reads::path(&self.world, id)
    }
    fn between(
        &mut self,
        from: &str,
        to: &str,
        width: f64,
    ) -> Result<Vec<(RoutePoint<'a>, Ribbon)>, String> {
        let mut world = self.world;
        Reads::between(&mut world, from, to, width)
    }
    fn support(&mut self, p: DVec2, level: Option<&str>) -> Result<crate::Support<'a>, String> {
        Reads::support(&mut { self.world }, p, level)
    }
    fn road_height(&mut self, p: RoutePoint<'a>) -> Result<f64, String> {
        Reads::road_height(&mut { self.world }, p)
    }
    fn wet(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String> {
        Reads::wet(&mut { self.world }, a, b, size)
    }
    fn profile(
        &mut self,
        points: Vec<DVec3>,
        lift: f64,
        size: DVec2,
    ) -> Result<Vec<DVec3>, String> {
        Reads::profile(&mut { self.world }, points, lift, size)
    }
    fn sweep(&mut self, cast: geometry::Cast) -> Result<Option<(f64, Hit)>, String> {
        Ok(self.first_met(cast))
    }
}

impl<'a> RoutePoint<'a> {
    fn lift(
        self,
        read: &mut impl Reads<'a>,
        lift: f64,
        ribbon: Ribbon,
    ) -> Result<Resolved<'a>, String> {
        let y = read.road_height(self)? + lift;
        Ok(Resolved {
            pos: DVec3::new(self.at.x, y, self.at.y),
            level: self.level,
            ribbon,
            fitted: false,
        })
    }
}

impl Route {
    /// Whether it follows points of its own, not the streets that everything
    /// set out beside them keeps clear of.
    fn off_street(&self) -> bool {
        matches!(self, Self::Points(_) | Self::On { .. } | Self::Via(_))
    }

    fn requested(&self, index: usize) -> Option<&str> {
        match self {
            Self::On { level, .. } => Some(level),
            Self::Via(points) => points[index].level.as_deref(),
            _ => None,
        }
    }

    pub(crate) const POINT_COUNTS: std::ops::RangeInclusive<usize> = 2..=4096;
    pub(crate) const LIMIT: &str = "travel requires 2..4096 points within +/-10000 m";

    fn custom_points<'a>(
        &self,
        read: &mut impl Reads<'a>,
        lift: f64,
        points: impl ExactSizeIterator<Item = [f64; 2]>,
    ) -> Result<Vec<Resolved<'a>>, String> {
        if !Self::POINT_COUNTS.contains(&points.len()) {
            return Err(Self::LIMIT.into());
        }
        points
            .enumerate()
            .map(|(i, at)| {
                if !in_bounds(at.into()) {
                    return Err(Self::LIMIT.into());
                }
                let support = read.support(at.into(), self.requested(i))?;
                Ok(Resolved {
                    pos: DVec3::new(at[0], lift + support.elevation, at[1]),
                    level: support.level,
                    ribbon: Ribbon::Native,
                    fitted: false,
                })
            })
            .collect()
    }
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Deserialize, Serialize)]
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
    #[serde(skip)]
    stop: Option<Box<Stop>>,
    // What the segment ending at each point rides on. The route and
    // world it comes from are already in the fingerprint.
    #[serde(skip)]
    ribbons: Vec<Ribbon>,
}

// Layout edits clear the trial. The first blocked segment and its exact
// contact therefore suffice for the lifetime of a walker or traffic lane.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
struct Stop {
    next: usize,
    hit: Hit,
}

fn unsupported(level: &str) -> String {
    format!("leg lacks full-width support on {level}; use both stair landings to change elevation")
}

fn sweep_legs<'a>(
    read: &mut impl Reads<'a>,
    path: &[DVec3],
    first: usize,
    size: DVec3,
    support: Option<(&World, &str)>,
) -> Result<Option<Stop>, String> {
    for next in first..path.len() {
        let cast = geometry::Cast::segment(path[next - 1], path[next], size);
        let contact = read.sweep(cast)?;
        if let Some((world, level)) = support
            && !world.supports_leg(level, cast, path[next], contact.as_ref())
        {
            return Err(unsupported(level));
        }
        if let Some((_, hit)) = contact {
            return Ok(Some(Stop { next, hit }));
        }
    }
    Ok(None)
}

// Changes are keyed by waypoint, not by elevation. Two disjoint spans
// can have exactly the same height. A shared forecast keeps this list
// once per lane; walkers only copy an ID when they actually change level.
#[derive(Clone, Debug, Default, PartialEq)]
struct Levels {
    changes: Vec<Change>,
    has_grade: bool,
}

// The path, what the segment ending at each point rides on, and any stop.
type Profile = (Vec<DVec3>, Vec<Ribbon>, Option<Stop>);

#[derive(Clone, Debug, PartialEq)]
struct Change {
    start: usize,
    level: String,
    boundary: Boundary,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
enum Boundary {
    Start,
    Stairs { up: bool },
    Grade(Bounds),
}

crate::state::state!(Motion {
    kept: tick, speed, size, between, points, position, level, levels, distance, status, next,
        leg_start, stop, ribbons;
});
crate::state::state!(Stop { kept: next, hit; });
crate::state::state!(Levels { kept: changes, has_grade; });
crate::state::state!(Change { kept: start, level, boundary; });
crate::state::state!(plain Boundary, End, MotionStatus);

// Immutable lane forecasts include the exact level transitions and collision cursor.
crate::fingerprint::record!(Motion: tick, speed, size, between, points, position, level, levels,
    distance, status, next, leg_start, stop; skip ribbons);
crate::fingerprint::record!(Stop: next, hit);
crate::fingerprint::record!(Levels: changes, has_grade);
crate::fingerprint::record!(Change: start, level, boundary);

impl crate::fingerprint::Canonical for Boundary {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        match self {
            Self::Start => 0u8.feed(out),
            Self::Stairs { up } => {
                1u8.feed(out);
                up.feed(out);
            }
            Self::Grade(bounds) => {
                2u8.feed(out);
                bounds.feed(out);
            }
        }
    }
}

impl crate::fingerprint::Canonical for MotionStatus {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        match self {
            Self::Moving => 0u8.feed(out),
            Self::Arrived => 1u8.feed(out),
            Self::Blocked { hit } => {
                2u8.feed(out);
                hit.feed(out);
            }
        }
    }
}

impl Levels {
    fn at(&self, next: usize, points: &[DVec3], position: DVec3) -> Option<&str> {
        // Include the end of the current leg: a blocked sweep can reach
        // the boundary before the cursor advances.
        let n = self.changes.partition_point(|c| c.start <= next);
        let change = self.changes[..n].last()?;
        let previous = match change.boundary {
            // On either half of a grade link use the same closed footprint
            // as surface_at. One axis can round onto the rim before the other.
            Boundary::Grade(deck) if next <= change.start + 1 => {
                let entering = change.level != GROUND;
                deck.contains(position.xz()) != entering
            }
            // The foot of the lowest riser stays on ground.
            Boundary::Stairs { up: true } => {
                next == change.start || position == points[change.start]
            }
            Boundary::Stairs { up: false } => {
                next == change.start && position != points[change.start]
            }
            _ => false,
        };
        Some(if previous {
            &self.changes[n - 2].level
        } else {
            &change.level
        })
    }

    fn profile<'a>(
        &mut self,
        read: &mut impl Reads<'a>,
        input: Vec<Resolved<'a>>,
        lift: f64,
        size: DVec3,
    ) -> Result<Profile, String> {
        let Some(second) = input.get(1) else {
            return Err("a walk needs two places".into());
        };
        let ribbon = second.ribbon;
        // A retained edge is a discontinuity, not a steep profile
        // segment. Check the original legs before splitting at grid lines.
        if let Some(field) = read.layers().and_then(|w| w.relief.as_ref())
            && !field.fills.is_empty()
            && input.windows(2).any(|p| {
                field
                    .fills
                    .iter()
                    .any(|f| f.crosses(p[0].pos.xz(), p[1].pos.xz(), size.x * 0.5))
            })
        {
            return Err("walking footprint crosses a retained side".into());
        }
        // A resident itinerary that changes ribbon takes the per-leg walk
        // below; a region map walks its legs here with one ground level.
        let follow = ribbon.follows_relief();
        let Some(world) = read.layers().filter(|world| {
            !world.spans.is_empty()
                || world.terrace.is_some()
                || input[1..]
                    .iter()
                    .any(|p| p.ribbon.follows_relief() != follow)
        }) else {
            let (path, ribbons) = if input[1..].iter().any(|p| p.ribbon != ribbon) {
                // A region map has one ground level. Follow relief only on
                // native legs, under the same rule as the resident walk.
                let mut path = vec![input[0].pos];
                let mut ribbons = vec![Ribbon::Graded];
                for leg in input.windows(2) {
                    let pair = [leg[0].pos, leg[1].pos];
                    let mut end = pair[1];
                    if leg[1].ribbon.follows_relief() {
                        let leg = read.profile(pair.to_vec(), lift, size.xz())?;
                        seat_junction(&mut path, &leg);
                        path.extend_from_slice(&leg[1..]);
                        end = path.pop().unwrap();
                    } else if !leg[1].fitted && pair[0].y != pair[1].y {
                        return Err(unsupported(GROUND));
                    }
                    path.push(end);
                    ribbons.resize(path.len(), leg[1].ribbon);
                    if path.len() > *Route::POINT_COUNTS.end() {
                        return Err("terrain profile exceeds 4096 points".into());
                    }
                }
                (path, ribbons)
            } else {
                let path: Vec<_> = if follow {
                    read.profile(input.into_iter().map(|p| p.pos).collect(), lift, size.xz())?
                } else {
                    input.into_iter().map(|p| p.pos).collect()
                };
                let ribbons = vec![ribbon; path.len()];
                (path, ribbons)
            };
            let stop = sweep_legs(read, &path, 1, size, None)?;
            return Ok((path, ribbons, stop));
        };
        let mut path = vec![input[0].pos];
        let mut ribbons = vec![Ribbon::Graded];
        let mut owner = input[0].level;
        if let Some(owner) = world.level_tag(owner) {
            self.changes.push(Change {
                start: 0,
                level: owner.into(),
                boundary: Boundary::Start,
            });
        }
        let mut stop = None;
        for leg in input.windows(2) {
            let pair = [leg[0].pos, leg[1].pos];
            let mut end = pair[1];
            let (a, b) = (pair[0].xz(), pair[1].xz());
            let next = leg[1].level;
            let first = path.len();
            let link = world.transition([owner, next], [a, b], size.x * 0.5)?;
            if let Some(Transition::Stairs { flight, up }) = link {
                flight.append(&mut path, lift, size.x, up);
                if owner != next {
                    // The span owns the risers but not the foot of the lowest one.
                    self.changes.push(Change {
                        start: if up { first } else { path.len() - 1 },
                        level: next.into(),
                        boundary: Boundary::Stairs { up },
                    });
                }
            } else if let Some(Transition::Grade { rim, deck }) = link {
                // Split at the declared link: a full-width body has no slack
                // in the declared strip, even for near-coincident landings.
                path.push(DVec3::new(rim.x, pair[0].y, rim.y));
                self.has_grade = true;
                self.changes.push(Change {
                    start: first,
                    level: next.into(),
                    boundary: Boundary::Grade(deck),
                });
            } else if owner == GROUND
                && let Some(field) = &world.relief
                && leg[1].ribbon.follows_relief()
                && world.bank_at(a).is_none()
                && world.bank_at(b).is_none()
            {
                let leg = field.profile(pair.to_vec(), lift, size.xz())?;
                if path.len() + leg.len() - 1 > *Route::POINT_COUNTS.end() {
                    return Err("terrain profile exceeds 4096 points".into());
                }
                seat_junction(&mut path, &leg);
                path.extend_from_slice(&leg[1..leg.len() - 1]);
                end = leg[leg.len() - 1];
            } else if pair[0].y != pair[1].y {
                // Only a flight or a relief profile may change height.
                // Never turn a stair or a cliff into a sloping approach.
                return Err(unsupported(owner));
            }
            owner = next;
            path.push(end);
            ribbons.resize(path.len(), leg[1].ribbon);
            if path.len() > *Route::POINT_COUNTS.end() {
                return Err("terrain profile exceeds 4096 points".into());
            }
            // A layout edit ends the trial. Sweep this fixed profile up to
            // its first contact, including relief facets and stair links.
            // Later waypoints still have to name valid levels and links.
            if stop.is_none() {
                stop = sweep_legs(
                    read,
                    &path,
                    first,
                    size,
                    link.is_none().then_some((world, owner)),
                )?;
            }
        }
        Ok((path, ribbons, stop))
    }
}

impl crate::Session {
    pub(crate) fn forecast(
        &self,
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
    ) -> Result<Motion, String> {
        Motion::start(self, route, speed, width, height).map(Motion::into_forecast)
    }
}

impl Motion {
    pub(crate) fn body(speed: f64, width: f64, height: f64) -> Result<(DVec3, f64), String> {
        if !(0.1..=120.).contains(&speed) {
            return Err("speed must be 0.1..120 m/s".into());
        }
        geometry::body(width, height)
    }

    pub(crate) fn start(
        session: &crate::Session,
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
    ) -> Result<Self, String> {
        let source = Between::Session(session);
        Self::start_in(&session.world, route, speed, width, height, source)
    }

    fn start_in<'a>(
        world: &'a World,
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
        source: Between<'_, 'a>,
    ) -> Result<Self, String> {
        if route.off_street() {
            let standing = world.standing();
            return Self::start_on(&standing, route, speed, width, height, source);
        }
        Self::start_on(world, route, speed, width, height, source)
    }

    pub(crate) fn start_on<'a>(
        mut read: impl Reads<'a>,
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
        source: Between<'_, 'a>,
    ) -> Result<Self, String> {
        let (size, y) = Self::body(speed, width, height)?;
        let mut between = None;
        let mut points: Vec<_> = match &route {
            Route::Doorway(id) => {
                let (from, to, level) = read.entry(id, y)?;
                [from, to]
                    .map(|pos| Resolved {
                        pos,
                        level,
                        ribbon: Ribbon::Graded,
                        fitted: false,
                    })
                    .to_vec()
            }
            Route::Path(id) => {
                let (_, inside, _) = read.entry(id, y)?;
                let path = read.path(id)?;
                let level = path[0].level;
                path.into_iter()
                    .rev()
                    .map(|p| p.lift(&mut read, y, Ribbon::Graded))
                    .chain([Ok(Resolved {
                        pos: inside,
                        level,
                        ribbon: Ribbon::Graded,
                        fitted: false,
                    })])
                    .collect::<Result<_, _>>()?
            }
            Route::Between { from, to } => {
                let (_, origin, _) = read.entry(from, y)?;
                let (_, destination, _) = read.entry(to, y)?;
                let route = match source {
                    Between::Read => read.between(from, to, size.x)?,
                    Between::Session(session) => {
                        session
                            .snapshot()
                            .between_with(from, to, size.x, |p, native| (p, native))?
                    }
                    Between::Map(snapshot) => {
                        snapshot.between_with(from, to, size.x, |p, native| (p, native))?
                    }
                    Between::Solved(path) => path,
                };
                between = Some([from.clone(), to.clone()]);
                let start = Resolved {
                    pos: origin,
                    level: route[0].0.level,
                    ribbon: Ribbon::Graded,
                    fitted: false,
                };
                let end = Resolved {
                    pos: destination,
                    level: route.last().unwrap().0.level,
                    ribbon: Ribbon::Graded,
                    fitted: false,
                };
                std::iter::once(Ok(start))
                    .chain(
                        route
                            .into_iter()
                            .map(|(p, native)| p.lift(&mut read, y, native)),
                    )
                    .chain([Ok(end)])
                    .collect::<Result<_, _>>()?
            }
            Route::Walk { from, to } => {
                let Between::Solved(path) = source else {
                    return Err("a walk along the roads needs its way solved".into());
                };
                let mut points = Vec::with_capacity(path.len() + 2);
                points.extend(from.resolve(&mut read, y)?);
                for (p, ribbon) in path {
                    points.push(p.lift(&mut read, y, ribbon)?);
                }
                points.extend(to.resolve(&mut read, y)?);
                points
            }
            Route::Points(points) | Route::On { points, .. } => {
                route.custom_points(&mut read, y, points.iter().copied())?
            }
            Route::Via(points) => route.custom_points(&mut read, y, points.iter().map(|p| p.at))?,
        };
        // A way over open ground has its own ends in it.
        if matches!(route, Route::Between { .. } | Route::Walk { .. }) {
            points.dedup_by(|b, a| a.pos == b.pos);
        }
        // A streamed entrance may already own the complete relief profile.
        // Keep the road junction (and its incoming ribbon) on the graph;
        // replace only the door side. Never interpolate a chord over a hill.
        let mut fit = |id: &str, outgoing: bool, doorway: bool| -> Result<(), String> {
            let Some(walk) = read.approach(id, doorway) else {
                return Ok(());
            };
            let at = walk.last().expect("road landing").xz();
            let joins = |p: &Resolved<'_>| p.pos.xz().distance(at) <= crate::network::EPS;
            let resolved = |&p: &DVec3| Resolved {
                pos: p + DVec3::Y * y,
                level: GROUND,
                ribbon: Ribbon::Graded,
                fitted: true,
            };
            let inner = walk[..walk.len() - 1].iter().map(resolved);
            if outgoing {
                let junction = points
                    .iter()
                    .position(joins)
                    .ok_or("missing departure landing")?;
                points[junction].fitted = true;
                points.splice(1..junction, inner);
            } else {
                let junction = if doorway {
                    points[0] = resolved(walk.last().unwrap());
                    0
                } else {
                    points
                        .iter()
                        .rposition(joins)
                        .ok_or("missing arrival landing")?
                };
                points.splice(junction + 1..points.len() - 1, inner.rev());
            }
            Ok(())
        };
        match &route {
            Route::Doorway(id) => fit(id, false, true)?,
            Route::Path(id) => fit(id, false, false)?,
            Route::Between { from, to } => {
                fit(from, true, false)?;
                fit(to, false, false)?;
            }
            Route::Walk { from, to } => {
                if let End::Door(id) = from {
                    fit(id, true, false)?;
                }
                if let End::Door(id) = to {
                    fit(id, false, false)?;
                }
            }
            _ => {}
        }
        if points.len() > *Route::POINT_COUNTS.end() && points.iter().any(|p| p.fitted) {
            return Err("terrain profile exceeds 4096 points".into());
        }
        if points.windows(2).any(|p| p[0].pos == p[1].pos) {
            return Err("travel legs must have nonzero length".into());
        }
        for p in points.windows(2) {
            if read.wet(p[0].pos.xz(), p[1].pos.xz(), size.xz())? {
                return Err("walking footprint crosses water; no bridge or ford".into());
            }
        }
        let mut levels = Levels::default();
        let (points, ribbons, stop) = levels.profile(&mut read, points, y, size)?;
        let position = points[0];
        let mut trip = Self {
            tick: 0,
            speed,
            size,
            between,
            level: levels.at(1, &points, position).map(str::to_owned),
            points,
            position,
            levels,
            distance: 0.,
            status: MotionStatus::Moving,
            stop: stop.map(Box::new),
            next: 1,
            leg_start: 0.,
            ribbons,
        };
        trip.advance_to(0.); // A contact at spawn blocks at tick zero.
        Ok(trip)
    }

    pub fn moving(&self) -> bool {
        matches!(self.status, MotionStatus::Moving)
    }

    pub(crate) fn changes_level(&self) -> bool {
        self.levels.changes.len() > 1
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
        Self::start_in(world, route, speed, width, height, Between::Read).map(Self::into_forecast)
    }

    pub(crate) fn forecast_on<'a>(
        read: impl Reads<'a>,
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
        source: Between<'_, 'a>,
    ) -> Result<Self, String> {
        Self::start_on(read, route, speed, width, height, source).map(Self::into_forecast)
    }

    /// The walk of someone who came from nowhere and stands: over, and just
    /// long enough to have a heading.
    pub(crate) fn standing(at: DVec3, speed: f64, size: DVec3) -> Self {
        Self::straight([at - DVec3::Z * 0.01, at], speed, size)
    }

    /// The walk of someone who goes straight from here to there, whatever
    /// stands between: over, as a forecast is.
    pub(crate) fn straight([from, at]: [DVec3; 2], speed: f64, size: DVec3) -> Self {
        let points = vec![from, at];
        let distance = from.distance(at);
        Self {
            tick: (distance * f64::from(TICK_HZ) / speed).ceil() as u64,
            speed,
            size,
            between: None,
            ribbons: vec![Ribbon::Graded; points.len()],
            points,
            position: at,
            level: None,
            levels: Levels::default(),
            distance,
            status: MotionStatus::Arrived,
            next: 2,
            leg_start: 0.,
            stop: None,
        }
    }

    pub(crate) fn into_forecast(self) -> Self {
        let mut trip = self;
        if trip.moving() {
            trip.advance_to(f64::INFINITY);
            let estimate = (trip.distance * f64::from(TICK_HZ) / trip.speed).ceil() as u64;
            // At a tick boundary the inverse can round either way.
            trip.tick = if estimate > 0 && trip.goal(estimate - 1) >= trip.distance {
                estimate - 1
            } else if trip.goal(estimate) < trip.distance {
                estimate + 1
            } else {
                estimate
            };
        }
        trip
    }

    /// This trip as far as `at`, by the distances to its points, and from
    /// there on another one that starts there. Up to there nobody moves.
    pub(crate) fn turned_off(&self, offsets: &[f64], at: f64, next: &Self) -> Self {
        let end = offsets
            .partition_point(|&d| d < at)
            .min(offsets.len() - 1)
            .max(1);
        let here = self.sample_leg(end, at, offsets[end - 1], offsets[end]);
        let mut points = self.points[..end].to_vec();
        let mut ribbons = self.ribbons[..end].to_vec();
        let rest = (1..next.points.len()).map(|i| (next.points[i], next.ribbon_at(i)));
        for (p, ribbon) in std::iter::once((here, self.ribbon_at(end))).chain(rest) {
            if points.last() != Some(&p) {
                points.push(p);
                ribbons.push(ribbon);
            }
        }
        Self {
            tick: 0,
            position: points[0],
            points,
            ribbons,
            distance: 0.,
            status: MotionStatus::Moving,
            next: 1,
            leg_start: 0.,
            stop: next.stop.clone(),
            ..self.clone()
        }
        .into_forecast()
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn travelled(&self) -> impl Iterator<Item = DVec3> + '_ {
        self.points[..self.next]
            .iter()
            .copied()
            .chain((self.next < self.points.len()).then_some(self.position))
    }

    pub(crate) fn pose(&self, world: &World) -> crate::render::Walker {
        crate::render::Walker::pose(
            Default::default(),
            0,
            self.position,
            self.size,
            self.heading_at(self.next),
            self.solo_pose(world),
        )
    }

    /// The road kind under the leg ending at `next` is the only vehicle
    /// fact the simulation has.
    pub(crate) fn ribbon_at(&self, next: usize) -> Ribbon {
        self.ribbons.get(next).copied().unwrap_or(Ribbon::Graded)
    }

    pub(crate) fn goal(&self, tick: u64) -> f64 {
        tick as f64 * self.speed / f64::from(TICK_HZ)
    }

    // Preserve constant coordinates exactly. Weighted sums can wobble one
    // ulp into a reserved gap or off a flat crossing.
    pub(crate) fn sample_leg(&self, next: usize, distance: f64, start: f64, end: f64) -> DVec3 {
        let a = self.points[next - 1];
        a + (self.points[next] - a) * ((distance - start) / (end - start))
    }

    pub(crate) fn advance(&mut self, ticks: u32) -> u32 {
        for accepted in 0..ticks {
            if !self.moving() {
                return accepted;
            }
            self.tick += 1;
            self.advance_to(self.goal(self.tick));
        }
        ticks
    }

    fn advance_to(&mut self, goal: f64) {
        loop {
            #[cfg(test)]
            LEG_CHECKS.set(LEG_CHECKS.get() + 1);
            // Never cast a new chord between interpolated tick positions:
            // rounding can move it to the other side of a grazing corner.
            if let Some(stop) = self.stop.take_if(|stop| {
                stop.next == self.next && self.leg_start + stop.hit.distance <= goal
            }) {
                let mut hit = stop.hit;
                hit.distance += self.leg_start;
                self.distance = hit.distance;
                self.position = hit.position;
                self.status = MotionStatus::Blocked { hit };
                break;
            }
            if self.distance >= goal {
                break;
            }
            let start = self.points[self.next - 1];
            let end = self.points[self.next];
            let length = start.distance(end);
            let leg_end = self.leg_start + length;
            let finish_leg = goal >= leg_end;
            self.position = if finish_leg {
                end
            } else if self.levels.has_grade {
                self.sample_leg(self.next, goal, self.leg_start, leg_end)
            } else {
                // Preserve the exact interpolation of pre-grade replays.
                start.lerp(end, (goal - self.leg_start) / length)
            };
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

// A relief profile starts where its leg does, except on a deck, where it
// starts at the deck's top: a junction there stands on the deck.
fn seat_junction(path: &mut [DVec3], leg: &[DVec3]) {
    if let Some(last) = path.last_mut()
        && last.xz() == leg[0].xz()
    {
        *last = leg[0];
    }
}
