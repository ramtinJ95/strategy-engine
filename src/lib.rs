//! The same command surface is available in-process and over JSON Lines.
mod admission;
mod barrier;
pub(crate) mod basis;
mod candidate;
mod closure;
#[cfg(feature = "luau-dispatch")]
mod dispatch;
mod dressing;
mod environment;
mod fingerprint;
mod generate;
mod geometry;
pub mod harm;
pub mod journal;
mod kit;
mod motion;
mod network;
mod people;
mod preview;
pub mod regions;
mod render;
mod roles;
mod routes;
pub mod scenario;
mod script;
#[cfg(feature = "viewer")]
mod showcase;
mod sight;
mod sightings;
#[cfg(feature = "viewer")]
mod sound;
mod spatial;
mod state;
mod support;
mod terrain;
#[cfg(test)]
mod test_alloc;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_common;
pub mod traffic;
#[cfg(feature = "viewer")]
pub mod viewer;
mod wall;
mod workers;

pub use barrier::{Barrier, Piece, Top};
pub use candidate::{CandidateEdit, CandidateRoute};
pub use closure::{ClosureAction, RoadClosure};
pub use environment::{Environment, Quantity, RainSample, Weather};
pub use fingerprint::Fingerprint;
pub use generate::{
    Cover, Few, Landscape, Recipe, RecipeBridge, RecipeTerrace, RecipeWall, Siting,
};
pub use geometry::{Doorway, Hit};
use glam::DVec2;
pub use kit::villagers::Kind;
pub use kit::{Archetype, Bay, Construction, CrownClearance, Finish, Roof};
pub use motion::{Foot, Motion, MotionStatus, Pose, Route, TICK_HZ, Waypoint};
pub use network::RoutePoint;
pub use people::{At, Listed, PersonId};
pub use render::{
    AtlasStats, Camera, Capture, DrawStats, PickCamera, SkyDraws, StaticTriangles, StaticUpload,
    finish_code,
};
pub use roles::Role;
pub use routes::Road;
use schemars::JsonSchema;
pub use script::{Rule, Script};
use serde::{Deserialize, Serialize};
pub use sightings::{Known, Moment, Sighting, Told};
use std::{collections::BTreeMap, sync::Arc};
pub use terrain::{
    Bank, Bench, CalmReach, Crossing, DeckPlan, Earthwork, Fill, GradeContact, Hydrology, Incline,
    Masonry, NorthSouthBank, PAINTABLE, Paint, Relief, Span, SpanOrientation, Spillway, Step,
    Stroke, Support, Terrace, Water, WaterInput,
};
use traffic::{Flow, Traffic};

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Replace the scene with a seeded, editable settlement. Returns a map plan.
    Generate {
        recipe: Recipe,
    },
    /// Rebuild one asset in place. Buildings get new wall/roof heights and finish.
    Vary {
        id: String,
        seed: u32,
    },
    /// Validate and replace the entire authored layout in one edit.
    Map {
        plan: Plan,
    },
    /// Change resident time without editing geometry or restarting the trial.
    SetTime {
        #[schemars(range(min = 0, max = 1439))]
        #[serde(deserialize_with = "environment::read_minute")]
        minute: u16,
    },
    /// Let a day last this many minutes at normal speed, or stop the clock
    /// with null. Only the light changes, never the trial.
    SetDayLength {
        #[serde(default, deserialize_with = "environment::read_day")]
        minutes: Option<u16>,
    },
    /// Hold one part of the light or air at a value in percent, or let it
    /// follow the clock again with null.
    Hold {
        quantity: Quantity,
        #[serde(default, deserialize_with = "environment::read_share")]
        value: Option<u16>,
    },
    /// Replace the entire preset on a resident map that opted in.
    SetWeather {
        #[serde(deserialize_with = "environment::read_weather")]
        weather: Weather,
    },
    /// Rebake a pair of ridges, keeping authored plots, roads and prop seeds.
    Relief {
        plan: Relief,
    },
    /// Replace the authored spillway and runoff on an existing relief.
    Hydrology {
        plan: Hydrology,
    },
    /// Paint a local multiplier on one land input of the current water plan,
    /// then rebuild the river as a hydrology edit does.
    Paint {
        #[serde(flatten)]
        stroke: terrain::Stroke,
    },
    /// Validate new relief and drainage together, without fitting either intermediate river.
    /// A bench cuts level parcels into the new land; without one the bench
    /// already there stays.
    Terrain {
        relief: Relief,
        hydrology: Hydrology,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bench: Option<Bench>,
    },
    /// Slide the terrace flight along its edge to this x coordinate.
    MoveStairs {
        x: f64,
    },
    /// Add or replace a major road. Points are [x, z] in metres.
    Road {
        id: String,
        /// "ground", a span ID, or "native" for a 1.2 m cart road on relief (10% max grade).
        level: Option<String>,
        points: Vec<[f64; 2]>,
        /// Cut and fill a bed for a native cart road within these limits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        earthwork: Option<Earthwork>,
        /// Carry a native road on a crossing kit: over water on a deck, or
        /// up a bank on steps, which only walkers take.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deck: Option<DeckPlan>,
    },
    /// Legacy straight foot road on relief. Use road with level "native" for carts.
    NativeRoad {
        id: String,
        native_width: f64,
        points: [[f64; 2]; 2],
    },
    /// Close or reopen one authored road, rerouting live crews up to the fork.
    RoadClosure {
        id: String,
        action: ClosureAction,
    },
    /// Change one gate's leaves and the crossing under its arch.
    GateClosure {
        id: String,
        action: ClosureAction,
    },
    /// Two cardinal runs in metres: end, watchtower centre, end.
    /// Adds the tower under id, wall panels under id-a1, id-b1, ...
    /// and a gate under id-gate1, id-gate2, ... at each opening.
    Wall {
        id: String,
        points: [[i32; 2]; 3],
        /// Gate centres on the arms, clear of the tower and of the arm's end
        /// by the kit's tower and opening sizes.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        openings: Vec<[i32; 2]>,
        /// A kit from assets/barriers.json; defaults to stone.
        #[serde(
            default = "barrier::default_kit",
            skip_serializing_if = "barrier::is_default_kit"
        )]
        kit: String,
        /// The tower's top; defaults to the kit's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top: Option<barrier::Top>,
    },
    /// Fit one more opening into the line laid under a tower id, at a whole
    /// metre on one of its arms. Existing openings keep their ids and poses.
    FitOpening {
        wall: String,
        at: [i32; 2],
    },
    /// Break one standing part of a building or wall piece, by the name its
    /// kit gives it. All that rested on it comes down with it.
    Break {
        id: String,
        part: String,
    },
    /// Add or replace a rectangular footprint. Omit door for an obstacle.
    Site {
        id: String,
        #[serde(flatten)]
        site: Site,
    },
    Remove {
        id: String,
    },
    Reset {},
    /// Return all authored geometry and derived paths.
    Inspect {},
    /// Return the door-to-door road itinerary as [x,z] waypoints with
    /// explicit levels, ready for a travel or forecast via route.
    Route {
        from: String,
        to: String,
    },
    /// Preview a new trip after replacing one site or removing one road, without editing the session.
    CandidateRoute {
        edit: CandidateEdit,
        from: String,
        to: String,
        speed: f64,
        width: f64,
        height: f64,
    },
    /// Compare active legs with one hypothetical edit. Each affected group
    /// reports its exact count and the first 256 resident IDs in ascending order.
    CandidateImpact {
        edit: CandidateEdit,
    },
    /// Return a top-down SVG of the same geometry used by inspect.
    Preview {},
    /// Terrain height and support at [x,z], excluding buildings.
    Surface {
        at: [f64; 2],
        /// Required where two surfaces overlap.
        level: Option<String>,
    },
    /// Sample the channel and bank at world [x,z], in metres.
    Water {
        at: [f64; 2],
    },
    /// Survey wet neighbours inside an inclusive resident relief box (integer [x,z] metres).
    CalmReach {
        min: [i32; 2],
        max: [i32; 2],
    },
    /// Sweep an axis-aligned box between two centre positions [x,y,z] in metres.
    Sweep {
        from: [f64; 3],
        to: [f64; 3],
        size: [f64; 3],
    },
    /// Check cover at [x,y,z]. Drift is horizontal [x,z] travel per metre of fall.
    Shelter {
        at: [f64; 3],
        #[serde(default)]
        drift: [f64; 2],
    },
    /// Whether the rain falling now, slanted by the wind, reaches [x,y,z].
    RainSample {
        at: [f64; 3],
    },
    /// Test a straight entry and cover just inside a building. Dimensions in metres.
    Doorway {
        id: String,
        width: f64,
        height: f64,
    },
    /// Begin a fresh movement trial. Speed in m/s, width and height in metres.
    Travel {
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
    },
    /// Send up to 16,384 walkers between buildings, sharing the same clock.
    Traffic {
        #[schemars(length(min = 1, max = 256))]
        flows: Vec<Flow>,
    },
    /// Assign idle crews to delivery requests using finite inventory.
    Supply {
        plan: traffic::SupplyPlan,
    },
    /// Add goods to a site without interrupting active deliveries.
    Restock {
        stock: traffic::Stock,
    },
    /// Increase demand on one existing request by zero-based index.
    Reorder {
        request: usize,
        units: u32,
    },
    /// Before pickup, switch the crew's sole active carrier to a different
    /// request at home, or omit request to sit out this trip. IDs start at zero.
    Reassign {
        resident: usize,
        request: Option<usize>,
    },
    /// Export inventory and remaining jobs when crews are home and machines idle.
    SupplyPlan {},
    /// Active supply tickets and the newest custody events, or a page starting at since (inclusive).
    CustodyTrace {
        since: Option<u64>,
        /// Defaults to 64.
        #[schemars(range(min = 1, max = 256))]
        limit: Option<usize>,
    },
    /// Hold, divert or release a zero-based traffic lane without discarding cargo.
    Convoy {
        lane: usize,
        action: traffic::Control,
    },
    /// Read population and worker counts without serializing every person.
    Census {},
    /// Read cumulative micrometres for single-trip or tracked traffic.
    LaneDistance {},
    /// At tick zero, retain completed traversals for surface and lane totals.
    TrackDistance {},
    /// Read accepted travel per direction and one-metre surface cell.
    SurfaceDistance {},
    /// Step traffic by 0..3600 ticks and return only the census.
    StepCensus {
        ticks: u32,
    },
    /// Inspect one person by zero-based index in this traffic trial.
    Resident {
        id: usize,
    },
    /// Inspect body and foot contacts for a resident, or id 0 for solo travel.
    Pose {
        id: usize,
    },
    /// Predict the terminal motion on this layout without starting or changing a trial.
    Forecast {
        route: Route,
        speed: f64,
        width: f64,
        height: f64,
    },
    /// Advance up to 3600 fixed ticks. Zero observes without advancing.
    Step {
        ticks: u32,
    },
    /// Remove the trial, leaving the authored layout untouched.
    ClearMotion {},
    /// Render this layout to an offscreen 3D PNG. The camera applies to this request only.
    Capture {
        #[serde(default)]
        camera: Camera,
        /// Hide a building roof or span cap by ID in the camera only.
        cutaway: Option<String>,
    },
    /// Hit-test visible site geometry at a pixel measured from the top left.
    Pick {
        #[serde(default)]
        camera: PickCamera,
        pixel: [f64; 2],
        /// Match the cutaway used by the capture being queried.
        cutaway: Option<String>,
    },
    /// Compare resident traffic state at this stop without advancing the trial.
    Fingerprint {},
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    North,
    East,
    South,
    West,
}

impl Side {
    /// The side whose outward normal is the axis vector `n`.
    pub(crate) fn facing(n: DVec2) -> Self {
        ([Side::North, Side::East, Side::South, Side::West].into_iter())
            .find(|s| s.normal() == n)
            .expect("an axis normal")
    }

    /// Outward unit normal on the ground plane, as (x, z).
    pub(crate) fn normal(self) -> DVec2 {
        match self {
            Side::North => DVec2::new(0., -1.),
            Side::East => DVec2::new(1., 0.),
            Side::South => DVec2::new(0., 1.),
            Side::West => DVec2::new(-1., 0.),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Floor,
    Wall,
    Roof,
    Door,
    Interior,
    Basin,
    Trunk,
    Foliage,
    Rock,
    /// What a broken part left on the ground.
    Rubble,
    /// A stall, a barrel, a trade sign: whatever stands beside a building.
    Prop,
    Relief,
    Terrace,
    Span,
    Stairs,
}

/// Architectural kit, independent of the site's name or simulation role.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Landmark {
    Sails,
    TwinStacks,
    Lantern,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Prop {
    Oak,
    Fir,
    Boulder,
    /// One set out beside a building or a street by its kit. It is worked
    /// out from the plan around it, and never part of one.
    #[serde(skip)]
    Kit(kit::dressing::KitProp),
}

/// No site is narrower than this on either side.
pub(crate) const MIN_SITE: f64 = 1.0;
/// No baked site is longer than this on either side: a streamed region
/// reads back only plots this small. A 5 m plot with a 2 m wing fits;
/// half of it more and the view's reach would leave its two prefetch rings.
pub(crate) const MAX_BAKED_PARCEL: f64 = 7.;

#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    /// Dry span support: ground or a span ID for boulders; ground for a house inside an opening.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[schemars(with = "[f64; 2]")]
    pub center: DVec2,
    #[schemars(with = "[f64; 2]")]
    pub size: DVec2,
    pub door: Option<Side>,
    /// Degrees a whole building stands turned about its centre, clockwise
    /// from above: a north door at 30 faces 30 east of north. The door,
    /// size and wings keep their walls. In -180..180.
    #[serde(default, skip_serializing_if = "upright")]
    pub turn: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disconnected: bool,
    /// Wall height in metres (2.6..6); defaults to 3.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wall_height: Option<f32>,
    /// Ridge height above the walls (0.5..4 m); defaults to fitting the depth.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roof_rise: Option<f32>,
    /// Hinge angle (0 closed, 90 fully open). Paired leaves swing inward;
    /// the original single leaf swings outward.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub door_angle: Option<f32>,
    /// Optional roof kit, for buildings at least 4 m on both sides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landmark: Option<Landmark>,
    /// Resolved street kit. Requires a door, wall height and a 4 m minimum side.
    /// Supply roof_rise unless the roof is open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub construction: Option<Construction>,
    /// What the building does, from assets/roles.json. Without one it does
    /// what its shape is made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Outdoor assembly instead of a basin. Incompatible with a door.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prop: Option<Prop>,
    /// One piece of a defensive line. Incompatible with a door or prop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub barrier: Option<Barrier>,
    /// The parts a break command took out, by the names its kit gives
    /// them. What rested on them is lost too, and is worked out, not kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broken: Vec<String>,
    /// Raise the branches over traffic and reserve only the trunk at ground level.
    /// Omit for the original full-parcel oak or fir.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub high_crown: bool,
    /// Local variation, independent of placement and other assets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_seed: Option<u32>,
}

pub(crate) fn upright(turn: &f64) -> bool {
    *turn == 0.
}

// Read every site through one shim so plans saved before barrier kits
// open as stone lines. Only the current form is ever written.
impl<'de> Deserialize<'de> for Site {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> serde::de::Visitor<'de> for Fields {
            type Value = serde_json::Value;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a site")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some((key, value)) = map.next_entry()? {
                    fields.insert(key, value);
                }
                Ok(fields.into())
            }
        }
        // Name the fields so a site flattened into a command claims them.
        const FIELDS: &[&str] = &[
            "level",
            "center",
            "size",
            "door",
            "turn",
            "disconnected",
            "wall_height",
            "roof_rise",
            "door_angle",
            "landmark",
            "construction",
            "role",
            "prop",
            "barrier",
            "broken",
            "high_crown",
            "asset_seed",
            "gate_closed",
        ];
        let mut value = d.deserialize_struct("Site", FIELDS, Fields)?;
        barrier::upgrade_site(&mut value);
        SiteFields::deserialize(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize)]
#[serde(remote = "Site", deny_unknown_fields)]
struct SiteFields {
    level: Option<String>,
    center: DVec2,
    size: DVec2,
    door: Option<Side>,
    #[serde(default)]
    turn: f64,
    #[serde(default)]
    disconnected: bool,
    wall_height: Option<f32>,
    roof_rise: Option<f32>,
    door_angle: Option<f32>,
    landmark: Option<Landmark>,
    construction: Option<Construction>,
    #[serde(default)]
    role: Option<Role>,
    prop: Option<Prop>,
    barrier: Option<Barrier>,
    #[serde(default)]
    broken: Vec<String>,
    #[serde(default)]
    high_crown: bool,
    asset_seed: Option<u32>,
}

impl Site {
    pub fn new(center: [f64; 2], size: [f64; 2], door: Option<Side>) -> Self {
        Self {
            level: None,
            center: center.into(),
            size: size.into(),
            door,
            turn: 0.,
            disconnected: false,
            wall_height: None,
            roof_rise: None,
            door_angle: None,
            landmark: None,
            construction: None,
            role: None,
            prop: None,
            barrier: None,
            broken: Vec::new(),
            high_crown: false,
            asset_seed: None,
        }
    }

    fn supports_cutaway(&self) -> bool {
        self.door.is_some()
            || self
                .barrier
                .as_ref()
                .is_some_and(|b| b.piece == Piece::Tower)
    }

    /// An open hall and an open fighting top have no roof to lift.
    fn open_roof(&self) -> bool {
        self.construction.is_some_and(|c| c.roof == Roof::Open)
            || self
                .barrier
                .as_ref()
                .is_some_and(|b| b.piece == Piece::Tower && b.top() == Top::Crenellated)
    }

    /// What the building is built as; a plain shell is the first shape.
    pub(crate) fn shape(&self) -> Archetype {
        self.construction.map(|c| c.archetype).unwrap_or_default()
    }

    /// What the building does.
    pub(crate) fn role(&self) -> Role {
        self.role.unwrap_or_else(|| Role::of(self.shape()))
    }

    /// The main body of a building with wings: the parcel less the strip
    /// each wing stands on, without the wings. The front stays on the
    /// parcel's front; a side wing moves the door along it. Everything
    /// that finds the door reads it here. Otherwise the parcel itself.
    pub(crate) fn body(&self) -> std::borrow::Cow<'_, Site> {
        let wings = self.construction.map(|c| c.wings).unwrap_or_default();
        let Some(door) = self.door.filter(|_| !wings.is_empty()) else {
            return std::borrow::Cow::Borrowed(self);
        };
        let mut body = self.clone();
        let frame = self.frame();
        for wing in wings.iter() {
            let strip = f64::from(wing.depth());
            let out = wing.side().normal(door);
            body.center -= frame.turn(out * (strip * 0.5));
            body.size -= out.abs() * strip;
        }
        if let Some(c) = body.construction.as_mut() {
            c.wings = Default::default();
        }
        std::borrow::Cow::Owned(body)
    }

    pub fn rise(&self) -> f32 {
        if self.open_roof() {
            return 0.;
        }
        // A landmark's ridge follows the facade through a quarter turn.
        let depth = match (self.landmark, self.door) {
            (Some(_), Some(Side::East | Side::West)) => self.size.x,
            _ => self.size.y,
        };
        self.roof_rise
            .unwrap_or_else(|| (depth as f32 * 0.42).clamp(0.65, 3.))
    }
}

/// Unvalidated input. Never contains the generated network or walking paths.
#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[serde(default)]
    pub environment: Environment,
    #[serde(default)]
    pub spans: BTreeMap<String, Span>,
    pub terrace: Option<Terrace>,
    pub relief: Option<Relief>,
    /// A dry, level building terrace cut after drainage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bench: Option<Bench>,
    /// Retained dry approaches on native relief. At most 16 non-touching rectangles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub fills: Vec<Fill>,
    pub hydrology: Option<Hydrology>,
    #[serde(default)]
    pub auto_roads: bool,
    #[serde(default)]
    pub roads: BTreeMap<String, Road>,
    pub sites: BTreeMap<String, Site>,
    /// The broken parts of what is set out beside buildings and streets, by
    /// its id there. Its place follows from the rest of the plan.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, Vec<String>>,
    /// Generated trees and rocks, re-derived after land and water edits.
    /// Sites not owned here are authored and never regenerated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<Box<Cover>>,
}

/// Publish validated plan and derived geometry together. Only the plan is
/// exported. Cloned editor states share the immutable geometry until an edit.
#[derive(Clone, Debug, Serialize)]
#[serde(transparent)]
struct PlacedSite {
    plan: Site,
    #[serde(skip)]
    model: Arc<geometry::Model>,
    #[serde(skip)]
    support: Option<Arc<SiteSupport>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SiteSupport {
    pub level: String,
    pub elevation: f64,
    /// Ordered span slot for eye-only removal with the supporting cap.
    #[serde(skip)]
    cap: Option<usize>,
}

impl PlacedSite {
    /// A site whose rotor runs on a race cuts that race into the ground.
    fn shapes_ground(&self) -> bool {
        self.model.rotors.iter().any(|r| r.race.is_some())
    }

    /// A water drive needs moving water at its paddles, not just a
    /// nearby river. Use the same immersion and current as the renderer.
    fn stalled(&self, water: impl Fn(DVec2) -> Option<terrain::Water>) -> bool {
        let mut wheels = self.model.rotors.iter().filter(|r| r.race.is_some());
        wheels.clone().next().is_some() && wheels.all(|r| r.rate(&water) == 0.)
    }

    /// Stand each rotor that runs on a race on the `water` under it, or
    /// at its built height where there is none.
    fn seat(&mut self, water: impl Fn(DVec2) -> Option<terrain::Water>) {
        let hubs: Vec<_> = self
            .model
            .rotors
            .iter()
            .map(|r| {
                let surface = water(r.bottom())?.surface_elevation?;
                r.race.map(|_| surface as f32 - r.dip + r.radius)
            })
            .collect();
        let moved = |(r, hub): (&geometry::Rotor, &Option<f32>)| {
            r.race.is_some() && r.hub.y != hub.unwrap_or(r.rest)
        };
        if self.model.rotors.iter().zip(&hubs).any(moved) {
            let model = Arc::make_mut(&mut self.model);
            for (index, hub) in hubs.into_iter().enumerate() {
                if model.rotors[index].race.is_some() {
                    model.seat(index, hub);
                }
            }
        }
    }

    /// Build a site on `grid`, its rotors standing on the water there:
    /// every consumer that loads a site sees the same seat.
    fn assemble(id: &str, plan: Site, elevation: f32, grid: Option<&terrain::Lattice>) -> Self {
        let rise = grid.map_or(0., |g| g.crown_rise(&plan, elevation));
        let seat = grid.and_then(|g| g.seat(&plan, elevation));
        let model = Arc::new(match (&plan.barrier, seat) {
            (Some(barrier), Some(seat)) => geometry::Model::barrier(&plan, barrier, &seat),
            _ => {
                let holds = |g: &&terrain::Lattice| g.holds(plan.parcel(2.).bounds());
                let land = grid.filter(holds);
                let height = |p| land.map_or(elevation, |g| g.height(p) as f32);
                geometry::Model::on_land(id, &plan, elevation, rise, &height)
            }
        });
        let mut site = Self {
            plan,
            model,
            support: None,
        };
        if let Some(grid) = grid {
            site.seat(|p| grid.water_within(p));
        }
        site
    }

    fn owner(&self) -> &str {
        self.support.as_ref().map_or(terrain::GROUND, |s| &s.level)
    }

    // Legacy plots keep their 2D reservation. Explicit plots can overlap
    // a different walk surface only at a clear, validated opening.
    fn obstacle_on(&self, level: &str) -> bool {
        self.level.is_none() || self.owner() == level
    }

    /// Whether this site stands in the way of a resolved road, whichever
    /// of the two was placed first.
    fn bars(&self, road: &Road) -> bool {
        self.obstacle_on(road.level()) && self.crosses(road)
    }
}

impl std::ops::Deref for PlacedSite {
    type Target = Site;

    fn deref(&self) -> &Site {
        &self.plan
    }
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct World {
    #[serde(skip_serializing_if = "Environment::is_default")]
    pub environment: Environment,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    spans: terrain::Spans,
    #[serde(flatten)]
    relief: Option<terrain::Field>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hydrology: Option<Hydrology>,
    #[serde(skip_serializing_if = "Option::is_none")]
    terrace: Option<Terrace>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    auto_roads: bool,
    roads: BTreeMap<String, Road>,
    sites: BTreeMap<String, PlacedSite>,
    /// What is broken of the props set out beside buildings and streets.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    props: dressing::Damage,
    #[serde(skip_serializing_if = "Option::is_none")]
    cover: Option<Box<Cover>>,
    /// A region map's relief plan and bench, when the baked field itself is
    /// not resident. Door approaches keep off the same ungraded ground.
    #[serde(skip)]
    graded: Option<(Relief, Option<terrain::Bench>)>,
    /// Deck obstacles in a local edit without a resident field.
    #[serde(skip)]
    streamed_decks: Option<Arc<Vec<terrain::Deck>>>,
}

#[derive(Clone, Debug)]
enum Trial {
    Solo(Motion),
    Traffic(Traffic),
}

fn check_step_ticks(ticks: u32) -> Result<(), String> {
    if ticks > 3600 {
        return Err("step requires 0..3600 ticks".into());
    }
    Ok(())
}

/// One rule for every scene: only a building or tower with a closed roof can lift it.
pub(crate) fn check_roof_lift(id: &str, site: Option<&Site>) -> Result<(), String> {
    let Some(site) = site.filter(|s| s.supports_cutaway()) else {
        return Err(format!("cutaway requires a building: {id}"));
    };
    if site.open_roof() {
        return Err(format!("no roof to lift: {id}"));
    }
    Ok(())
}

impl Trial {
    fn check_destination_move(&self, id: &str, from: DVec2, to: DVec2) -> Result<(), String> {
        if from != to
            && let Self::Traffic(t) = self
            && t.destination_occupied(id)
        {
            return Err(format!("cannot move destination {id} until crews are home"));
        }
        Ok(())
    }

    fn tick(&self) -> u64 {
        match self {
            Self::Solo(m) => m.tick,
            Self::Traffic(t) => t.tick,
        }
    }

    /// Whether a load is under way or there is work to do.
    fn busy(&self) -> bool {
        match self {
            Self::Solo(m) => m.moving(),
            Self::Traffic(t) => t.busy(),
        }
    }

    /// How far a step of `ticks` moved the time of day: as far as the delivery
    /// got before it refused a tick, or all the way. A walk that is over
    /// holds nothing up.
    fn passed(&self, before: u64, ticks: u32, refused: bool) -> u32 {
        match self {
            Self::Solo(_) if !refused => ticks,
            _ => (self.tick() - before) as u32,
        }
    }

    /// What the surface clock reads in any capture of this tick, so one tick
    /// is one picture however it was reached and shown.
    fn seconds(&self) -> f64 {
        self.tick() as f64 / f64::from(TICK_HZ)
    }

    fn advance(
        &mut self,
        ticks: u32,
        compact: bool,
        dispatcher: &mut traffic::Dispatcher,
    ) -> Result<Option<traffic::Census>, String> {
        match self {
            Self::Solo(_) if compact => return Err("start a traffic trial first".into()),
            Self::Solo(m) => {
                m.advance(ticks);
            }
            Self::Traffic(t) => {
                t.advance_using(ticks, dispatcher)?;
                if compact {
                    return Ok(Some(t.census()));
                }
            }
        }
        Ok(None)
    }

    fn reply(&self) -> Reply<'_> {
        match self {
            Self::Solo(m) => Reply::Motion(m),
            Self::Traffic(t) => Reply::Traffic(t),
        }
    }
}

/// One isolated command stream. Layout queries never require an adapter.
#[derive(Default)]
pub struct Session {
    pub world: World,
    // Admission policy belongs to this session, not the plan or a trial.
    closed_road: Option<String>,
    trial: Option<Trial>,
    renderer: Option<render::Renderer>,
    recorder: Option<Box<journal::Recorder>>,
    dispatcher: traffic::Dispatcher,
}

#[derive(Debug, Serialize)]
pub struct Snapshot<'a> {
    #[serde(skip)]
    network: std::sync::OnceLock<Result<network::Network<'a>, String>>,
    #[serde(skip)]
    avoid_road: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_road: Option<&'a str>,
    #[serde(flatten)]
    pub world: &'a World,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub generated_roads: Vec<Road>,
    pub paths: BTreeMap<&'a str, Option<Road>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stair_link: Option<[DVec2; 2]>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub crossings: BTreeMap<&'a str, Crossing>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub site_supports: BTreeMap<&'a str, &'a SiteSupport>,
}

impl Snapshot<'_> {
    fn roads(&self) -> impl Iterator<Item = &Road> {
        self.world
            .roads
            .iter()
            .filter(|(id, _)| {
                Some(id.as_str()) != self.closed_road && Some(id.as_str()) != self.avoid_road
            })
            .map(|(_, road)| road)
            .chain(&self.generated_roads)
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply<'a> {
    Applied,
    Generated {
        plan: &'a World,
    },
    Surface {
        elevation: f64,
        part: Option<Part>,
        #[serde(skip_serializing_if = "Option::is_none")]
        level: Option<&'a str>,
    },
    Water(Water),
    CalmReach(CalmReach),
    Snapshot(Snapshot<'a>),
    /// The part that broke, and those that rested on it.
    Broken {
        id: String,
        part: String,
        dropped: Vec<String>,
    },
    Route {
        via: Vec<RoutePoint<'a>>,
    },
    CandidateRoute(CandidateRoute),
    CandidateImpact(traffic::impact::CandidateImpact),
    RoadClosure(RoadClosure),
    GateClosure(RoadClosure),
    /// The id of a newly fitted opening.
    Opening {
        id: String,
    },
    Preview {
        svg: String,
    },
    Sweep {
        hit: Option<Hit>,
    },
    Shelter {
        cover: Option<Hit>,
    },
    RainSample(RainSample),
    Doorway(Box<Doorway>),
    Motion(&'a Motion),
    Traffic(&'a Traffic),
    Fingerprint(Fingerprint),
    CustodyTrace(traffic::custody::Trace<'a>),
    Reassigned(traffic::custody::Reassignment),
    SupplyPlan {
        plan: traffic::SupplyPlan,
    },
    Census(traffic::Census),
    LaneDistance(traffic::LaneDistance),
    SurfaceDistance(traffic::SurfaceDistance),
    Resident(traffic::Resident<'a>),
    Pose(Pose),
    Forecast(Box<Motion>),
    Capture(Capture),
    Pick {
        site: Option<String>,
        part: Option<Part>,
        ground: [f64; 2],
        elevation: f64,
        terrain: Option<Part>,
        #[serde(skip_serializing_if = "Option::is_none")]
        level: Option<&'a str>,
    },
}

impl Command {
    /// Include the embedded asset format and reply schemas in $defs, not as commands.
    pub fn schema() -> schemars::Schema {
        let mut generator = schemars::SchemaGenerator::default();
        generator.subschema_for::<kit::BuildingKit>();
        generator.subschema_for::<traffic::LaneDistance>();
        generator.subschema_for::<traffic::SurfaceDistance>();
        generator.subschema_for::<traffic::custody::Trace>();
        generator.subschema_for::<traffic::custody::Reassignment>();
        generator.subschema_for::<RoadClosure>();
        generator.root_schema_for::<Self>()
    }
}

const MAX_ID_LEN: usize = 64;

fn validate_id(id: &str) -> Result<(), &'static str> {
    if id.is_empty()
        || id.len() > MAX_ID_LEN
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err("id must be 1..64 ASCII letters, digits, underscores or hyphens");
    }
    Ok(())
}

fn in_bounds(point: DVec2) -> bool {
    point.is_finite() && point.abs().max_element() <= 10_000.0
}

// Name the road a refusal is about, once: judging every road on the
// finished ground already names the one it refuses.
fn about_road(id: &str, e: String) -> String {
    if e.starts_with(&format!("road {id}: ")) {
        e
    } else {
        format!("road {id}: {e}")
    }
}

fn validate_site(site: &Site) -> Result<(), String> {
    if site.defence() {
        site.validate_defence()?;
        site.validate_damage()?;
    }
    if site.high_crown && !matches!(site.prop, Some(Prop::Oak | Prop::Fir)) {
        return Err("high_crown requires an oak or fir".into());
    }
    if site.prop.is_some() && site.door.is_some() {
        return Err("outdoor props cannot have a door".into());
    }
    if site.barrier.is_some() && (site.prop.is_some() || site.door.is_some()) {
        return Err("a barrier piece cannot also be a prop or have a door".into());
    }
    if site.asset_seed.is_some() && site.prop.is_none() && site.door.is_none() {
        return Err("asset_seed requires a building or outdoor prop".into());
    }
    if site.door.is_none()
        && (site.disconnected
            || site.landmark.is_some()
            || site.construction.is_some()
            || site.role.is_some()
            || site.wall_height.is_some()
            || site.roof_rise.is_some()
            || site.door_angle.is_some())
    {
        return Err("building settings require a door".into());
    }
    if site.landmark.is_some() && site.size.min_element() < 4. {
        return Err("roof landmarks need at least 4 m of width and depth".into());
    }
    if site
        .door_angle
        .is_some_and(|angle| !(0.0..=90.0).contains(&angle))
    {
        return Err("door angle must be 0..90 degrees".into());
    }
    if site.wall_height.is_some_and(|h| !(2.6..=6.).contains(&h))
        || site.roof_rise.is_some_and(|h| !(0.5..=4.).contains(&h))
    {
        return Err("wall height must be 2.6..6 m and roof rise 0.5..4 m".into());
    }
    if !in_bounds(site.center) || !in_bounds(site.size) || site.size.min_element() < MIN_SITE {
        return Err("site center must be within +/-10000 m and dimensions in 1..10000 m".into());
    }
    if !(-180.0..180.).contains(&site.turn) || (site.turn != 0. && site.door.is_none()) {
        return Err("only a building turns, by -180..180 degrees".into());
    }
    if let Some(door) = site.door {
        let kit = kit::kit()?;
        if let Some(construction) = site.construction {
            kit.validate(site, door, construction)?;
        }
    }
    Ok(())
}

impl World {
    fn assemble(&self, id: &str, site: Site) -> PlacedSite {
        let elevation = self.surface(site.center).0 as f32;
        PlacedSite::assemble(
            id,
            site,
            elevation,
            self.relief.as_ref().map(|f| f.grid.as_ref()),
        )
    }

    fn place_road(
        &mut self,
        id: String,
        level: Option<String>,
        points: Vec<DVec2>,
        native: Option<(f64, bool)>,
    ) -> Result<(), String> {
        self.place_bed(id, level, points, native, None, None)
    }

    // A road with earthwork reshapes the ground, so its edits re-derive
    // the whole land from the base and refit every road and site.
    fn place_bed(
        &mut self,
        id: String,
        level: Option<String>,
        points: Vec<DVec2>,
        native: Option<(f64, bool)>,
        earthwork: Option<Earthwork>,
        deck: Option<DeckPlan>,
    ) -> Result<(), String> {
        self.check_line(&id, &points)?;
        if self.terrace.is_some_and(|t| t.blocks_road(&points)) {
            return Err("road would cross the terrace edge or stairs".into());
        }
        // Existing maps can have a deck named "native". A cart ribbon
        // follows the ground; it is not a new navigation level.
        let native = if level.as_deref() == Some("native") && !self.spans.contains_key("native") {
            // The kit decides what the ribbon carries: steps make a footway.
            let cart = deck.as_ref().is_none_or(DeckPlan::takes_carts);
            Some((routes::CART_WIDTH, cart))
        } else {
            native
        };
        let level = self.road_level(
            &points,
            if native.is_some() {
                Some(terrain::GROUND)
            } else {
                level.as_deref()
            },
        )?;
        if let Some(limits) = earthwork {
            if native != Some((routes::CART_WIDTH, true)) {
                return Err("earthwork requires a native cart road".into());
            }
            limits.check()?;
        }
        if deck.is_some() && native.is_none() {
            return Err("only a native road can be carried on a deck".into());
        }
        let reshape = earthwork.is_some() || self.roads.get(&id).is_some_and(Road::shapes_ground);
        let relay = deck.is_some() || self.decked();
        if let Some((width, cart)) = native {
            let field = self.relief.as_ref().ok_or("native road requires relief")?;
            if !reshape && !relay {
                field.check_native(&points, width, cart, deck.is_some())?;
            }
            if self.bank_at(points[0]).is_some() {
                return Err("native road cannot lie on a span bank".into());
            }
        } else if self
            .relief
            .as_ref()
            .is_some_and(|f| f.blocks_road(&points, routes::ROAD_RADIUS))
        {
            return Err("road would enter an ungraded relief band".into());
        }
        let road = match native {
            Some((native_width, cart)) => Road::Native {
                points,
                native_width,
                cart,
                earthwork,
                deck,
            },
            None => self.polyline(level, points),
        };
        self.insert_road(id, road, reshape, relay)
    }

    /// Lay a road of its own width on level ground, by the same rules as
    /// one of the common width.
    pub(crate) fn place_sized(
        &mut self,
        id: String,
        points: Vec<DVec2>,
        width: f64,
    ) -> Result<(), String> {
        self.check_line(&id, &points)?;
        if !Road::WIDTHS.contains(&width) {
            return Err("road width must be 1.2–4 m".into());
        }
        if !self.spans.is_empty() || self.terrace.is_some() {
            return Err("a road beside a span or terrace is 2 m wide".into());
        }
        let road = Road::level_ground(points, width);
        if (self.grading())
            .is_some_and(|(plan, bench)| plan.blocks_strip(&road, bench, road.radius()))
        {
            return Err("road would enter an ungraded relief band".into());
        }
        let reshape = self.roads.get(&id).is_some_and(Road::shapes_ground);
        let relay = self.decked();
        self.insert_road(id, road, reshape, relay)
    }

    fn check_line(&self, id: &str, points: &[DVec2]) -> Result<(), String> {
        validate_id(id)?;
        if self.spans.contains_key(id) {
            return Err("id already used by a span".into());
        }
        if self.sites.contains_key(id) {
            return Err("id already used by a site".into());
        }
        if points.len() < 2 || !points.iter().copied().all(in_bounds) {
            return Err("road requires at least two points within +/-10000 m".into());
        }
        if points.windows(2).any(|p| p[0].distance(p[1]) < 0.01) {
            return Err("road segments must be at least 0.01 m long".into());
        }
        Ok(())
    }

    fn insert_road(
        &mut self,
        id: String,
        road: Road,
        reshape: bool,
        relay: bool,
    ) -> Result<(), String> {
        // The resolved road, as placing a site judges it. An open or closed
        // gate frees a straight ground crossing; its leaves cut the routing
        // graph, never the pavement.
        self.check_barred(&road)?;
        // A bed reshapes the ground from the base land, and a deck carries
        // whatever rides it, so their candidates are always staged: a
        // refusal leaves the current world untouched.
        self.stage(reshape || relay, |next| {
            next.roads.insert(id, road);
            if reshape {
                next.reshape()?;
            } else if relay {
                next.refit_decks()?;
            }
            Ok(())
        })
    }

    /// Refuse a road through a wall, a building, a tree or its setback.
    pub(crate) fn check_barred(&self, road: &Road) -> Result<(), String> {
        match self.sites.values().find(|s| s.bars(road)) {
            None => Ok(()),
            Some(site) if !site.defence() => {
                Err("road would intersect a site or its setback".into())
            }
            Some(_) => Err("a road can cross a wall only straight through a gate".into()),
        }
    }

    pub(crate) fn decked(&self) -> bool {
        self.relief.as_ref().is_some_and(|f| !f.decks.is_empty())
    }

    // Lay every deck again for the current roads. Admission then judges
    // every leg against them: removing or moving a deck can strand a road
    // that rode it.
    fn refit_decks(&mut self) -> Result<(), String> {
        match self.relief.as_mut() {
            Some(field) => field.lay_decks(&self.roads),
            None => Ok(()),
        }
    }

    fn reshape(&mut self) -> Result<(), String> {
        let plan = self
            .relief
            .as_ref()
            .ok_or("earthwork requires relief")?
            .plan;
        self.set_terrain(plan, self.hydrology)
    }

    fn remove(&mut self, id: &str) -> Result<(), String> {
        if self.sites.contains_key(id) {
            return self.edit_site(id.to_owned(), None);
        }
        let Some(road) = self.roads.get(id) else {
            return Err("unknown id".into());
        };
        let reshape = road.shapes_ground();
        let relay = self.decked();
        self.stage(reshape || relay, |next| {
            next.roads.remove(id);
            if reshape {
                next.reshape()?;
            } else if relay {
                next.refit_decks()?;
            }
            Ok(())
        })
    }

    /// Keep the earlier geometry of every site that was rebuilt to the
    /// same model, so the renderer reuploads only what actually changed.
    fn share_models(&mut self, before: &World) {
        for (id, site) in &mut self.sites {
            if let Some(old) = before.sites.get(id)
                && !Arc::ptr_eq(&old.model, &site.model)
                && old.model == site.model
            {
                site.model = old.model.clone();
            }
        }
    }

    fn place(&mut self, id: String, site: Site) -> Result<(), String> {
        let placed = self.replacement(&id, site)?;
        self.edit_site(id, Some(placed))
    }

    fn edit_site(&mut self, id: String, placed: Option<PlacedSite>) -> Result<(), String> {
        let defence = placed.as_ref().is_some_and(|s| s.defence());
        // A race reshapes the ground from the base land, like a road bed.
        let reshape = self.relief.is_some()
            && (placed.as_ref().is_some_and(PlacedSite::shapes_ground)
                || self.sites.get(&id).is_some_and(PlacedSite::shapes_ground));
        self.stage(defence || reshape, |next| {
            if let Some(site) = placed {
                next.sites.insert(id, site);
            } else {
                next.sites.remove(&id);
                (next.props).retain(|prop, _| dressing::host(prop) != Some(&*id));
            }
            if reshape {
                next.reshape()?;
            }
            Ok(())
        })
    }

    /// Break one part of a building, a wall piece or a prop. Returns what
    /// comes down with it.
    fn break_part(&mut self, id: &str, part: &str) -> Result<Vec<String>, String> {
        let yards = dressing::resident(&self.snapshot());
        if dressing::is_prop(id) {
            let prop = yards.iter().find(|(name, _)| name == id);
            let (_, prop) = prop.ok_or_else(|| dressing::unknown(id))?;
            let (dropped, broken) = dressing::break_part(prop, part)?;
            self.stage(false, |next| {
                next.props.insert(id.into(), broken);
                Ok(())
            })?;
            return Ok(dropped);
        }
        let was = &self.sites.get(id).ok_or("unknown site")?.plan;
        let mut now = was.clone();
        let mut dropped = now.break_part(part)?;
        let yards = yards.iter().map(|(id, prop)| (id, prop));
        dropped.extend(dressing::dropped(id, [was, &now], yards));
        self.place(id.into(), now)?;
        Ok(dropped)
    }

    fn replacement(&self, id: &str, site: Site) -> Result<PlacedSite, String> {
        let name_error = site.level.is_some();
        self.prepare_site(id, site).map_err(|e| {
            if name_error {
                format!("site {id}: {e}")
            } else {
                e
            }
        })
    }

    fn prepare_site(&self, id: &str, site: Site) -> Result<PlacedSite, String> {
        validate_id(id)?;
        if self.spans.contains_key(id) {
            return Err("id already used by a span".into());
        }
        if self.roads.contains_key(id) {
            return Err("id already used by a road".into());
        }
        if let Some(level) = site.level.as_deref() {
            if site.door.is_some() && level != terrain::GROUND {
                return Err("doors on explicit site levels are not supported yet".into());
            }
            if site.door.is_none() && site.prop != Some(Prop::Boulder) {
                return Err("explicit site levels support only boulders".into());
            }
            if self.spans.is_empty() || self.terrace.is_some() || self.relief.is_some() {
                return Err(
                    "explicit site levels require dry spans without terrace or relief".into(),
                );
            }
        }
        validate_site(&site)?;
        if self.relief.as_ref().is_some_and(|field| {
            field
                .fills
                .iter()
                .any(|f| site.setback().overlaps(f.bounds()))
        }) {
            return Err("retained fill would displace a plot".into());
        }
        let placed = if self.spans.is_empty() {
            self.assemble(id, site)
        } else {
            let support = self.surface_at(site.center, site.level.as_deref());
            if support.is_err() && site.level.is_none() {
                // Ambiguous legacy centre: report plot conflicts (including
                // roads) before the span opening, as on any other plot.
                self.check_plot(id, &site)?;
            }
            let support = support?;
            let mut placed = PlacedSite::assemble(
                id,
                site,
                support.elevation as f32,
                self.relief.as_ref().map(|f| f.grid.as_ref()),
            );
            // Implicit ground is the default, including props that can
            // be refitted by a later relief edit.
            if placed.level.is_some() || support.level != terrain::GROUND {
                placed.support = Some(Arc::new(SiteSupport {
                    level: support.level.into(),
                    elevation: support.elevation,
                    cap: self.check_support(&placed, support.level)?,
                }));
            }
            placed
        };
        if placed.level.is_some() && placed.owner() == terrain::GROUND {
            self.check_door_aprons(id, &placed)?;
        }
        self.check_plot_with_model(id, &placed, Some(&placed))?;
        if placed.door.is_some() || placed.defence() {
            let building = routes::projection(placed.model.bounds);
            if self.sites.iter().any(|(key, tree)| {
                key != id && tree.high_crown && building.overlaps(tree.crown_envelope())
            }) {
                return Err("building or its attachments would intersect a tree".into());
            }
        }
        Ok(placed)
    }

    fn check_plot(&self, id: &str, site: &Site) -> Result<(), String> {
        self.check_plot_with_model(id, site, None)
    }

    fn check_plot_with_model(
        &self,
        id: &str,
        site: &Site,
        placed: Option<&PlacedSite>,
    ) -> Result<(), String> {
        let setback = site.setback();
        let crown = site.high_crown.then(|| site.crown_envelope());
        let mut crowded = None;
        for (key, other) in &self.sites {
            if key == id {
                continue;
            }
            if setback.crowds(other.setback()) {
                // Masonry may meet at joints. Keep the full padded
                // obstacles for traffic, roads and all other plots.
                if site.defence() && other.defence() && !site.parcel(0.).crowds(other.parcel(0.)) {
                    continue;
                }
                if site.level.is_some()
                    && other.level.is_some()
                    && site.level != other.level
                    && let Some(m) = placed.map(|p| &p.model)
                    && (m.bounds[1].y < other.model.bounds[0].y
                        || other.model.bounds[1].y < m.bounds[0].y)
                {
                    continue;
                }
                // Prefer the obstruction under the cursor to a neighbouring
                // setback that just happened to sort first by name.
                if other.parcel(0.).contains(site.center) {
                    crowded = Some(key);
                    break;
                }
                crowded.get_or_insert(key);
                continue;
            }
            // Always check the actual roof and attachments. A setback
            // reservation also leaves space for future sails, regardless
            // of the current eave dimension.
            if (site
                .construction
                .is_some_and(|c| c.crown_clearance == CrownClearance::Setback)
                && other.high_crown
                && setback.overlaps(other.crown_envelope()))
                || (other
                    .construction
                    .is_some_and(|c| c.crown_clearance == CrownClearance::Setback)
                    && crown.is_some_and(|c| other.setback().overlaps(c)))
            {
                return Err(format!(
                    "tree would intersect the building's kit setback at {key}"
                ));
            }
            if (other.door.is_some() || other.defence())
                && crown.is_some_and(|c| c.overlaps(routes::projection(other.model.bounds)))
            {
                return Err("tree would intersect a building or its attachments".into());
            }
        }
        if let Some(key) = crowded {
            return Err(format!("sites require 1.5 m of clearance from {key}"));
        }
        if let Some((name, road)) = self
            .roads
            .iter()
            .find(|(_, road)| placed.map_or(site.crosses(road), |s| s.bars(road)))
        {
            if site.defence() {
                if road.level() == terrain::GROUND && !road.supports_gate() {
                    return Err(format!(
                        "wall crosses road {name}, which is too wide for a gate"
                    ));
                }
                return Err(format!(
                    "wall crosses road {name}: fit a gate at a perpendicular crossing"
                ));
            }
            return Err(format!("site would overlap a road or its setback: {name}"));
        }
        if self.terrace.is_some_and(|t| t.conflicts(site)) {
            return Err("site too close to the terrace edge, stairs or landing".into());
        }
        if self.spans.values().any(|r| r.conflicts(site)) {
            return Err("site too close to a span edge, crossing or stairs".into());
        }
        if let Some(field) = &self.relief {
            if field.conflicts(site) {
                return Err("rigid plots require level ground outside the relief bands".into());
            }
            field.check_barrier(id, site)?;
        }
        // A site that cuts a race stands beside water it let in itself;
        // its replacement reshapes, and the reshape judges the footprint
        // on the ground the candidate digs.
        let reshapes = self.sites.get(id).is_some_and(PlacedSite::shapes_ground);
        if !reshapes
            && self
                .relief
                .as_ref()
                .is_some_and(|f| f.grid.wet_footprint(site.center, site.center, site.size))
        {
            return Err("site footprint would enter the river".into());
        }
        Ok(())
    }

    fn validate_cutaway(&self, id: Option<&str>) -> Result<(), String> {
        match id {
            Some(id) if !self.spans.contains_key(id) => {
                check_roof_lift(id, self.sites.get(id).map(|s| &s.plan))
            }
            _ => Ok(()),
        }
    }

    // The camera must already be resolved: PickCamera::ray unwraps tilt.
    // Navigation and public commands enforce different size limits, but
    // both pick in actual image coordinates without rounding to a new grid.
    fn pick_resolved(
        &self,
        camera: PickCamera,
        pixel: [f64; 2],
        cutaway: Option<&str>,
    ) -> Result<Reply<'_>, String> {
        self.validate_cutaway(cutaway)?;
        if !pixel
            .iter()
            .zip(camera.size)
            .all(|(&p, limit)| (0.0..f64::from(limit)).contains(&p))
        {
            return Err("pixel is outside the camera image".into());
        }
        let pixel = pixel.into();
        let (ground, ray, terrain, level) = camera.terrain(self, pixel, cutaway);
        let (site, part) = render::pick(self, ray, cutaway).unzip();
        let level = site
            .as_ref()
            .map(|id| &self.sites[id])
            .filter(|s| s.level.is_some())
            .map_or(level, PlacedSite::owner);
        Ok(Reply::Pick {
            site,
            part,
            ground: [ground.x, ground.z],
            elevation: ground.y,
            terrain,
            level: self.level_tag(level),
        })
    }

    pub fn snapshot(&self) -> Snapshot<'_> {
        self.snapshot_with(None)
    }

    fn snapshot_with<'a>(&'a self, closed_road: Option<&'a str>) -> Snapshot<'a> {
        #[cfg(test)]
        candidate::tests::SNAPSHOTS.set(candidate::tests::SNAPSHOTS.get() + 1);
        // Generate streets and attach doors to the unmodified layout.
        let generated_roads = routes::generate(self);
        let paths = routes::connect(self, &generated_roads);
        Snapshot {
            network: Default::default(),
            avoid_road: None,
            closed_road,
            world: self,
            stair_link: self.terrace.map(Terrace::landings),
            crossings: self
                .spans
                .keys()
                .map(|id| (id.as_str(), self.spans.links(id)))
                .collect(),
            generated_roads,
            paths,
            site_supports: self
                .sites
                .iter()
                .filter(|(_, s)| s.level.is_some())
                .filter_map(|(id, s)| Some((id.as_str(), s.support.as_deref()?)))
                .collect(),
        }
    }
}

/// What an edit invalidates once committed: every edit ends the running
/// trial, and a replaced map also drops the road closure.
#[derive(Clone, Copy)]
struct Settle {
    closure: bool,
}

impl Settle {
    /// `None` for commands that are not edits of the world.
    fn of(command: &Command) -> Option<Self> {
        let closure = match command {
            Command::Generate { .. } | Command::Map { .. } | Command::Reset {} => true,
            Command::Relief { .. }
            | Command::Terrain { .. }
            | Command::Road { .. }
            | Command::NativeRoad { .. }
            | Command::Remove { .. }
            | Command::Site { .. }
            | Command::Vary { .. }
            | Command::Break { .. }
            | Command::Hydrology { .. }
            | Command::MoveStairs { .. }
            | Command::Wall { .. }
            | Command::FitOpening { .. }
            | Command::ClearMotion {} => false,
            _ => return None,
        };
        Some(Self { closure })
    }
}

/// What a committed edit tells: the id of a piece it named for itself, or
/// what broke and what came down with it.
enum Made {
    Edit,
    Opening(String),
    Break(String, String, Vec<String>),
}

impl Session {
    fn prepare_frame(&self, frame: &mut render::Frame, camera: Camera, floor: f32) {
        // Resolve light once, before traffic decides which casters to submit.
        frame.prepare(self.world.environment.sample());
        let seconds = self.trial.as_ref().map_or(0., Trial::seconds);
        frame.seconds = (seconds % render::MOTION_PERIOD) as f32;
        match &self.trial {
            Some(Trial::Solo(m)) => {
                frame.push(m.pose(&self.world), Default::default(), render::Load::EMPTY)
            }
            Some(Trial::Traffic(t)) => t.poses(&self.world, frame, camera, floor),
            None => {}
        }
    }

    pub fn motion(&self) -> Option<&Motion> {
        match self.trial.as_ref()? {
            Trial::Solo(m) => Some(m),
            Trial::Traffic(_) => None,
        }
    }

    pub fn traffic(&self) -> Option<&Traffic> {
        match self.trial.as_ref()? {
            Trial::Traffic(t) => Some(t),
            Trial::Solo(_) => None,
        }
    }

    fn step(&mut self, ticks: u32, compact: bool) -> Result<Reply<'_>, String> {
        let trial = self
            .trial
            .as_mut()
            .ok_or("start a travel or traffic trial first")?;
        // Count the accepted prefix even if production refuses the next
        // tick. Traffic commits its tick only after dispatch succeeds.
        let before = trial.tick();
        let result = trial.advance(ticks, compact, &mut self.dispatcher);
        let passed = trial.passed(before, ticks, result.is_err());
        self.world.environment.advance(passed);
        Ok(match result? {
            Some(census) => Reply::Census(census),
            None => trial.reply(),
        })
    }

    /// Validate the complete edit before replacing any existing geometry.
    pub fn execute(&mut self, command: Command) -> Result<Reply<'_>, String> {
        if self.recorder.is_some() {
            return self.execute_recorded(command);
        }
        self.apply(command)
    }

    /// The layer rule: the world is always its layers evaluated in order.
    /// An edit to land, water or an authored place lifts the generated
    /// cover, applies, and plants the cover again. An imported plan is
    /// evaluated the same way, so it equals the world its edits produce,
    /// and a candidate preview runs this very path on a scratch session.
    ///
    /// The session rule: an edit is built and admitted in full before it
    /// touches anything else in the session. Only a committed edit settles
    /// what it invalidates (closure, the running trial), so a refused
    /// command leaves the whole session exactly as it was.
    pub(crate) fn apply(&mut self, command: Command) -> Result<Reply<'_>, String> {
        // A stroke is the hydrology edit it makes.
        let command = match command {
            Command::Paint { stroke } => {
                let relief = self
                    .world
                    .relief
                    .as_ref()
                    .ok_or("paint requires relief")?
                    .plan;
                let mut plan = self.world.hydrology.ok_or("paint requires hydrology")?;
                stroke.apply(&mut plan, relief.side)?;
                Command::Hydrology { plan }
            }
            command => command,
        };
        let Some(settle) = Settle::of(&command) else {
            return self.apply_edit(command);
        };
        let generated = matches!(command, Command::Generate { .. });
        let made = self.build(command)?;
        self.settle(settle);
        Ok(match made {
            _ if generated => Reply::Generated { plan: &self.world },
            Made::Edit => Reply::Applied,
            Made::Opening(id) => Reply::Opening { id },
            Made::Break(id, part, dropped) => Reply::Broken { id, part, dropped },
        })
    }

    /// Commit an edit to the world alone, or refuse it with the world as it
    /// was. Returns what the edit has to tell beyond that.
    fn build(&mut self, command: Command) -> Result<Made, String> {
        let made = |reply: Reply| match reply {
            Reply::Opening { id } => Made::Opening(id),
            Reply::Broken { id, part, dropped } => Made::Break(id, part, dropped),
            _ => Made::Edit,
        };
        let named = match &command {
            Command::Site { id, .. } | Command::Vary { id, .. } | Command::Remove { id } => {
                Some(id.clone())
            }
            Command::Map { .. }
            | Command::Relief { .. }
            | Command::Terrain { .. }
            | Command::Hydrology { .. }
            | Command::MoveStairs { .. }
            | Command::Road { .. }
            | Command::NativeRoad { .. }
            | Command::Wall { .. }
            | Command::Break { .. }
            | Command::FitOpening { .. } => None,
            _ => return self.apply_edit(command).map(made),
        };
        let import = matches!(&command, Command::Map { plan } if plan.cover.is_some());
        if self.world.cover.is_none() && !import {
            return self.apply_edit(command).map(made);
        }
        // Build the candidate in place: lift the cover, apply the edit (an
        // imported plan's cover arrives lifted from the map arm), plant.
        let current = self.world.clone();
        self.world.lift_cover(named.as_deref());
        let built = self
            .apply_edit(command)
            .map(made)
            .and_then(|made| self.world.plant_cover().map(|()| made));
        let mut candidate = std::mem::replace(&mut self.world, current);
        let made = built?;
        // Admission judges the finished candidate before it is published.
        candidate.share_models(&self.world);
        self.world.commit(candidate).map(|()| made)
    }

    /// What a committed edit invalidates beyond the world it replaced. A
    /// trial cannot outlive the geometry and derived paths it was built on.
    fn settle(&mut self, settle: Settle) {
        if settle.closure {
            self.closed_road = None;
        }
        self.end_trial();
    }

    fn apply_edit(&mut self, command: Command) -> Result<Reply<'_>, String> {
        if let Command::Road { id, .. } | Command::NativeRoad { id, .. } | Command::Remove { id } =
            &command
        {
            self.check_road_edit(id)?;
        }
        // Borrow returned data from self.world directly so this mutable
        // borrow need not span the session's read-only frame preparation.
        let world = &mut self.world;
        if let Command::Hydrology { plan }
        | Command::Terrain {
            hydrology: plan, ..
        } = &command
            && world
                .hydrology
                .is_some_and(|h| h.spillway.id != plan.spillway.id)
        {
            return Err("spillway id does not match the current control".into());
        }
        match command {
            Command::Generate { recipe } => world.commit(recipe.build()?)?,
            Command::Map { plan } => {
                let mut next = Session::default();
                if let Some(t) = plan.terrace {
                    t.validate()?;
                    next.world.terrace = Some(t);
                }
                next.world.environment = plan.environment;
                next.world.spans = terrain::Spans::new(plan.spans, plan.terrace)?;
                next.world.auto_roads = plan.auto_roads;
                if let Some(relief) = plan.relief {
                    next.world.set_terrain_with_fills(
                        relief,
                        plan.hydrology,
                        plan.fills,
                        plan.bench,
                    )?;
                } else if plan.bench.is_some() {
                    return Err("a bench requires relief".into());
                } else if !plan.fills.is_empty() {
                    return Err("retained fill requires dry relief".into());
                } else if plan.hydrology.is_some() {
                    return Err("hydrology requires relief".into());
                }
                // Beds first, then decks: every other road is then checked on
                // the final ground and decks, whatever order the exported
                // layout was built in.
                let (beds, rest): (Vec<_>, Vec<_>) =
                    plan.roads.into_iter().partition(|(_, r)| r.shapes_ground());
                let (decks, rest): (Vec<_>, Vec<_>) =
                    rest.into_iter().partition(|(_, r)| r.decked());
                for (id, road) in beds.into_iter().chain(decks).chain(rest) {
                    if let Road::Sized { width, points } = road {
                        next.world
                            .place_sized(id.clone(), points, width)
                            .map_err(|e| about_road(&id, e))?;
                        continue;
                    }
                    let (level, points, width, earthwork, deck) = match road {
                        Road::Plain(points) => (None, points, None, None, None),
                        Road::On { level, points } => (Some(level), points, None, None, None),
                        Road::Native {
                            native_width,
                            cart,
                            points,
                            earthwork,
                            deck,
                        } => (None, points, Some((native_width, cart)), earthwork, deck),
                        Road::Sized { .. } => unreachable!("placed above"),
                    };
                    next.world
                        .place_bed(id.clone(), level, points, width, earthwork, deck)
                        .map_err(|e| about_road(&id, e))?;
                }
                let mut sites = plan.sites;
                let cover = plan.cover.map(|mut cover| {
                    cover.lift_plan(&mut sites);
                    cover
                });
                for (id, site) in sites {
                    let placed = next
                        .world
                        .prepare_site(&id, site)
                        .map_err(|e| format!("site {id}: {e}"))?;
                    next.world.sites.insert(id, placed);
                }
                // Races are cut once every site stands, as a live edit cuts
                // them; the reshape then checks each site on the dug ground.
                if next.world.relief.is_some()
                    && next.world.sites.values().any(PlacedSite::shapes_ground)
                {
                    next.world.reshape()?;
                }
                if let Some(cover) = cover {
                    cover.check(&next.world)?;
                    next.world.cover = Some(cover);
                }
                for (id, broken) in &plan.props {
                    let host = dressing::host(id);
                    if host.is_some_and(|host| !next.world.sites.contains_key(host)) {
                        return Err(dressing::unknown(id));
                    }
                    dressing::validate(id, broken)?;
                }
                next.world.props = plan.props;
                world.commit(next.world)?;
            }
            Command::SetTime { minute } => {
                world.environment.set_minute(minute)?;
                return Ok(Reply::Applied);
            }
            Command::SetDayLength { minutes } => {
                world.environment.set_day_length(minutes)?;
                return Ok(Reply::Applied);
            }
            Command::Hold { quantity, value } => {
                world.environment.hold(quantity, value)?;
                return Ok(Reply::Applied);
            }
            Command::SetWeather { weather } => {
                if world.environment.weather.is_none() {
                    return Err("set_weather requires a map with environment.weather".into());
                }
                world.environment.set_weather(Some(weather));
                return Ok(Reply::Applied);
            }
            Command::Relief { plan } => {
                world.stage(false, |next| next.set_terrain(plan, next.hydrology))?;
            }
            Command::Terrain {
                relief,
                hydrology,
                bench,
            } => {
                world.stage(false, |next| match bench {
                    None => next.set_terrain(relief, Some(hydrology)),
                    Some(_) => {
                        let fills = next.relief.as_ref().map(|f| f.fills.clone());
                        let fills = fills.unwrap_or_default();
                        next.set_terrain_with_fills(relief, Some(hydrology), fills, bench)
                    }
                })?;
            }
            // `apply` turns a stroke into the hydrology edit it makes.
            Command::Paint { .. } => return Err("paint is applied as a hydrology edit".into()),
            Command::Hydrology { plan } => {
                let relief = world
                    .relief
                    .as_ref()
                    .ok_or("hydrology requires relief")?
                    .plan;
                world.stage(false, |next| next.set_terrain(relief, Some(plan)))?;
            }
            Command::MoveStairs { x } => {
                let mut next = world.terrace.ok_or("moving stairs requires a terrace")?;
                next.stair_x = x;
                next.validate()?;
                terrain::Spans::check(&world.spans, Some(next))?;
                for (id, site) in &world.sites {
                    if next.conflicts(site) {
                        return Err(format!("stairs too close to {id}"));
                    }
                }
                for (id, road) in &world.roads {
                    if next.blocks_road(road) {
                        return Err(format!("stairs would cross road {id}"));
                    }
                }
                // Sites remain on their original level. Only the derived
                // roads, paths and terrain change, not the site assemblies.
                world.stage(false, |candidate| {
                    candidate.terrace = Some(next);
                    Ok(())
                })?;
            }
            Command::Road {
                id,
                level,
                points,
                earthwork,
                deck,
            } => {
                world.place_bed(
                    id,
                    level,
                    points.into_iter().map(DVec2::from).collect(),
                    None,
                    earthwork,
                    deck,
                )?;
            }
            Command::NativeRoad {
                id,
                native_width,
                points,
            } => {
                world
                    .place_road(
                        id.clone(),
                        Some(terrain::GROUND.into()),
                        points.map(DVec2::from).to_vec(),
                        Some((native_width, false)),
                    )
                    .map_err(|e| about_road(&id, e))?;
            }
            Command::RoadClosure { id, action } => {
                return self.road_closure(id, action).map(Reply::RoadClosure);
            }
            Command::GateClosure { id, action } => {
                return self.gate_closure(id, action).map(Reply::GateClosure);
            }
            Command::Wall {
                id,
                points,
                openings,
                kit,
                top,
            } => world.wall(&kit, top, id, points, &openings)?,
            Command::FitOpening { wall, at } => {
                let id = world.fit_opening(&wall, at)?;
                return Ok(Reply::Opening { id });
            }
            Command::Site { id, site } => {
                // Preserve validation errors and hypothetical previews. Only a
                // valid commit that actually moves the destination is new.
                let placed = world.replacement(&id, site)?;
                if let (Some(old), Some(trial)) = (world.sites.get(&id), &self.trial) {
                    trial.check_destination_move(&id, old.center, placed.center)?;
                }
                world.edit_site(id, Some(placed))?;
            }
            Command::Vary { id, seed } => {
                let mut site = world.sites.get(&id).ok_or("unknown site")?.plan.clone();
                if site.prop.is_some() {
                    site.asset_seed = Some(seed);
                } else {
                    site.vary_building(seed)?;
                }
                world.place(id, site)?;
            }
            Command::Break { id, part } => {
                let dropped = world.break_part(&id, &part)?;
                return Ok(Reply::Broken { id, part, dropped });
            }
            Command::Remove { id } => world.remove(&id)?,
            Command::Reset {} => world.commit(World::default())?,
            Command::Inspect {} => return Ok(Reply::Snapshot(self.snapshot())),
            Command::Route { from, to } => {
                use network::Routing;
                let via = self.snapshot().route(&from, &to)?;
                return Ok(Reply::Route { via });
            }
            Command::CandidateRoute {
                edit,
                from,
                to,
                speed,
                width,
                height,
            } => {
                return self
                    .candidate_route(edit, from, to, speed, width, height)
                    .map(Reply::CandidateRoute);
            }
            Command::CandidateImpact { edit } => {
                let Some(Trial::Traffic(t)) = &self.trial else {
                    return Err("start a traffic trial first".into());
                };
                return t.candidate_impact(self, edit).map(Reply::CandidateImpact);
            }
            Command::Surface { at, level } => {
                if !in_bounds(at.into()) {
                    return Err("surface query outside +/-10000 m".into());
                }
                let Support {
                    elevation,
                    part,
                    level,
                } = self.world.surface_at(at.into(), level.as_deref())?;
                return Ok(Reply::Surface {
                    elevation,
                    part,
                    level: self.world.level_tag(level),
                });
            }
            Command::Preview {} => {
                return Ok(Reply::Preview {
                    svg: world.snapshot().svg(),
                });
            }
            Command::Water { at } => {
                if !in_bounds(at.into()) {
                    return Err("water query outside +/-10000 m".into());
                }
                return Ok(Reply::Water(world.water(at.into())));
            }
            Command::CalmReach { min, max } => {
                return world.calm_reach(min, max).map(Reply::CalmReach);
            }
            Command::Sweep { from, to, size } => {
                return Ok(Reply::Sweep {
                    hit: world.sweep(from, to, size)?,
                });
            }
            Command::Shelter { at, drift } => {
                return Ok(Reply::Shelter {
                    cover: world.shelter(at, drift)?,
                });
            }
            Command::RainSample { at } => return world.rain_sample(at).map(Reply::RainSample),
            Command::Doorway { id, width, height } => {
                return Ok(Reply::Doorway(Box::new(world.doorway(&id, width, height)?)));
            }
            Command::Travel {
                route,
                speed,
                width,
                height,
            } => {
                let motion = Motion::start(self, route, speed, width, height)?;
                self.end_trial();
                return Ok(self.trial.insert(Trial::Solo(motion)).reply());
            }
            Command::Traffic { flows } => {
                let traffic = Traffic::start(self, flows)?;
                return Ok(self.trial.insert(Trial::Traffic(traffic)).reply());
            }
            Command::Supply { plan } => {
                let traffic = Traffic::supply(self, plan)?;
                return Ok(self.trial.insert(Trial::Traffic(traffic)).reply());
            }
            Command::SupplyPlan {} => {
                let Some(Trial::Traffic(t)) = &self.trial else {
                    return Err("start a supply trial first".into());
                };
                return Ok(Reply::SupplyPlan {
                    plan: t.supply_plan()?,
                });
            }
            Command::CustodyTrace { since, limit } => {
                let Some(Trial::Traffic(t)) = &self.trial else {
                    return Err("start a supply trial first".into());
                };
                return t.custody_trace(since, limit).map(Reply::CustodyTrace);
            }
            Command::Restock { stock } => {
                let Some(Trial::Traffic(t)) = &mut self.trial else {
                    return Err("start a supply trial first".into());
                };
                let units = stock.units;
                let bin = t.restock(stock, false)?;
                if let Some(folds) = self.recorder.as_mut().and_then(|r| r.folds_mut()) {
                    folds.restocked[bin] += u128::from(units);
                }
                return Ok(Reply::Traffic(t));
            }
            Command::Reorder { request, units } => {
                let Some(Trial::Traffic(t)) = &mut self.trial else {
                    return Err("start a supply trial first".into());
                };
                t.reorder(request, units)?;
                if let Some(folds) = self.recorder.as_mut().and_then(|r| r.folds_mut()) {
                    folds.reordered[request] += units;
                }
                return Ok(Reply::Traffic(t));
            }
            Command::Reassign { resident, request } => {
                let Some(Trial::Traffic(t)) = &mut self.trial else {
                    return Err("start a supply trial first".into());
                };
                return t.reassign(resident, request).map(Reply::Reassigned);
            }
            Command::Convoy { lane, action } => {
                let Some(Trial::Traffic(t)) = &mut self.trial else {
                    return Err("start a traffic trial first".into());
                };
                t.control(Some((world, self.closed_road.as_deref())), lane, action)?;
                return Ok(Reply::Traffic(t));
            }
            Command::Resident { id } => {
                let Some(Trial::Traffic(t)) = &self.trial else {
                    return Err("start a traffic trial first".into());
                };
                return t.resident(id).map(Reply::Resident);
            }
            Command::Pose { id } => {
                return match &self.trial {
                    Some(Trial::Solo(m)) if id == 0 => Ok(Reply::Pose(m.solo_pose(world))),
                    Some(Trial::Solo(_)) => Err("solo travel has only walker 0".into()),
                    Some(Trial::Traffic(t)) => t.resident_pose(world, id).map(Reply::Pose),
                    None => Err("start a movement trial first".into()),
                };
            }
            Command::Fingerprint {} => {
                let Some(Trial::Traffic(t)) = &self.trial else {
                    return Err("fingerprint unsupported without resident traffic or supply".into());
                };
                return Ok(Reply::Fingerprint(t.fingerprint_using(
                    world,
                    &self.dispatcher,
                    self.closed_road.as_deref(),
                )));
            }
            Command::LaneDistance {} => {
                let Some(Trial::Traffic(t)) = &self.trial else {
                    return Err("lane_distance requires a resident traffic trial".into());
                };
                return t.lane_distance().map(Reply::LaneDistance);
            }
            Command::TrackDistance {} | Command::SurfaceDistance {} => {
                let Some(Trial::Traffic(t)) = &mut self.trial else {
                    return Err(
                        "distance tracking requires a resident traffic or supply trial".into(),
                    );
                };
                if matches!(command, Command::TrackDistance {}) {
                    let policy = world.route_policy(self.closed_road.as_deref());
                    t.track_distance(policy.as_deref())?;
                }
                return t.surface_distance().map(Reply::SurfaceDistance);
            }
            Command::Census {} => {
                let Some(Trial::Traffic(t)) = &self.trial else {
                    return Err("start a traffic trial first".into());
                };
                return Ok(Reply::Census(t.census()));
            }
            Command::Forecast {
                route,
                speed,
                width,
                height,
            } => {
                return self
                    .forecast(route, speed, width, height)
                    .map(Box::new)
                    .map(Reply::Forecast);
            }
            Command::Step { ticks } | Command::StepCensus { ticks } => {
                check_step_ticks(ticks)?;
                return self.step(ticks, matches!(command, Command::StepCensus { .. }));
            }
            Command::ClearMotion {} => {}
            Command::Pick {
                camera,
                pixel,
                cutaway,
            } => {
                return self
                    .world
                    .pick_resolved(camera.resolve()?, pixel, cutaway.as_deref());
            }
            Command::Capture { camera, cutaway } => {
                let world = &self.world;
                let camera = camera.resolve()?;
                world.validate_cutaway(cutaway.as_deref())?;
                let mut frame = render::Frame::default();
                self.prepare_frame(&mut frame, camera, world.height_bounds()[0]);
                let renderer = match &mut self.renderer {
                    Some(renderer) => renderer,
                    None => self.renderer.insert(render::Renderer::new()?),
                };
                return renderer
                    .capture(world, camera, cutaway, &frame)
                    .map(Reply::Capture);
            }
        }
        // Only edits reach here; `apply` settles the session once admitted.
        Ok(Reply::Applied)
    }
}
