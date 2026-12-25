//! A bounded working set over existing Highlands recipes. Baking and explicit
//! save/settle are barriers; focus and pump never wait for the storage worker.
mod decode;
mod harm;
mod large;
mod navigation;
mod physical;
mod rules;
mod saves;
pub(crate) mod sight;
pub use sight::Viewer;
pub(crate) mod sightings;
mod storage;
#[cfg(feature = "viewer")]
pub(crate) use storage::Overview;
pub(crate) use storage::identity;
#[cfg(feature = "viewer")]
pub(crate) mod view;
mod worker;

#[cfg(test)]
thread_local! {
    // Test drivers can choose exact delivery paints without changing the worker.
    pub(crate) static STAGED_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

use crate::{
    Camera, Capture, PlacedSite, Recipe, Site, Trial,
    dressing::Clearance,
    people::{At, Listed, Moved, People, Person, PersonId},
    render::{Frame, Page, Renderer, Scene, StaticUpload},
    state::state,
    terrain::Lattice,
    traffic,
};
use glam::DVec2;
pub use navigation::Navigation;
pub(crate) use physical::{Asker, Doing, Known, Tried, Valley, Voice, Whereabouts};
pub use physical::{CrossingStream, Forecast, Impact, Probe, Reading, import_crossing};
#[cfg(feature = "viewer")]
pub(crate) use saves::Retake;
pub use saves::SlotReport;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use worker::Worker;

pub(crate) const SIDE: i32 = 48;
const PREFETCH_LIMIT: f32 = (2 * SIDE - 1) as f32;
pub(crate) const SURVEY_TILT: f32 = 60.;
/// Views up to this span keep their tilt and fit the two retained rings.
/// A wider one retains the ground it shows as well.
pub(crate) const SURVEY_NEAR_SPAN: f32 = 72.;
type Key = [i32; 2];

fn start(side: i32, [x, z]: Key) -> DVec2 {
    DVec2::new((x * SIDE - side / 2).into(), (z * SIDE - side / 2).into())
}

/// The ground a view needs: what it shows and what can shadow it under the
/// current light, within the two retained rings around the target or, for
/// a view wider than those, within the ground it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    min: DVec2,
    max: DVec2,
}

impl Area {
    fn around(at: DVec2, [lo, hi]: [DVec2; 2]) -> Self {
        Self {
            min: at - lo,
            max: at + hi,
        }
    }

    fn view(camera: Camera, window: &Window, sun: glam::Vec3) -> Self {
        let limit = DVec2::splat(Self::limit(camera, window));
        let at = DVec2::from(camera.target.map(f64::from));
        let reach = camera.region_reach(window.bounds, window.plot, sun);
        Self::around(at, reach.map(|r| r.as_dvec2().min(limit)))
    }

    /// How far a view may ask for ground. What the eye sees always fits; a
    /// long low-sun shadow is cut here.
    fn limit(camera: Camera, window: &Window) -> f64 {
        let [lo, hi] = camera.region_reach(window.bounds, window.plot, glam::Vec3::Y);
        lo.max(hi).max_element().max(PREFETCH_LIMIT).into()
    }

    #[cfg(feature = "viewer")]
    fn grow(self, by: f64) -> Self {
        Self {
            min: self.min - by,
            max: self.max + by,
        }
    }

    #[cfg(feature = "viewer")]
    fn within(self, limit: Self) -> Self {
        Self {
            min: self.min.max(limit.min),
            max: self.max.min(limit.max),
        }
    }

    /// The first and last region keys this area touches, each region owning
    /// its half-open span. Requesting and drawing both use this one range,
    /// so a drawn region is always a requested one.
    fn keys(self, side: i32) -> [Key; 2] {
        [owner(side, self.min), owner(side, self.max)]
    }

    fn holds(self, side: i32, key: Key) -> bool {
        let [lo, hi] = self.keys(side);
        (0..2).all(|i| (lo[i]..=hi[i]).contains(&key[i]))
    }
}

// Generated scenery can extend onto the level ground just beyond the
// lattice. The nearest edge chunk owns those plots; queries stay in bounds.
pub(crate) fn owner(side: i32, at: DVec2) -> Key {
    at.to_array()
        .map(|n| ((n.floor() as i32 + side / 2) / SIDE).clamp(0, side / SIDE - 1))
}

fn check_point(side: i32, p: DVec2) -> Result<(), &'static str> {
    if !p.is_finite() || p.abs().max_element() > f64::from(side / 2) {
        return Err("point outside baked terrain");
    }
    Ok(())
}

pub fn bake(recipe: Recipe, path: &Path) -> Result<usize, String> {
    storage::bake(recipe, &[], path, false).map_err(|e| e.to_string())
}

pub fn bake_with_navigation(recipe: Recipe, path: &Path) -> Result<usize, String> {
    storage::bake(recipe, &[], path, true).map_err(|e| e.to_string())
}

const LAYERS: &str = "a bake scene adds only land, site, wall and road lines after generate";

/// Bake a scene: one highlands generate line, an optional land line
/// (terrain for a river recipe, relief for a dry one), sites and walls,
/// then road lines of any kind (plain or native). Each line is a layer laid
/// on the generated world exactly as a resident edit.
pub fn bake_scene(scene: &str, path: &Path, navigation: bool) -> Result<usize, String> {
    let (recipe, layers) = scene_source(scene)?;
    storage::bake(recipe, &layers, path, navigation).map_err(|e| e.to_string())
}

pub(crate) fn scene_source(scene: &str) -> Result<(Recipe, Vec<crate::Command>), String> {
    let mut lines = scene.lines().filter(|line| !line.trim().is_empty());
    let first = lines
        .next()
        .ok_or("expected one highlands generate command")?;
    let Ok(crate::Command::Generate { recipe }) = serde_json::from_str(first) else {
        return Err("expected one highlands generate command".into());
    };
    let layers = lines
        .map(|line| match serde_json::from_str(line) {
            Ok(
                layer @ (crate::Command::Road { .. }
                | crate::Command::Terrain { .. }
                | crate::Command::Relief { .. }
                | crate::Command::Site { .. }
                | crate::Command::Wall { .. }),
            ) => Ok(layer),
            _ => Err(LAYERS.to_owned()),
        })
        .collect::<Result<_, _>>()?;
    Ok((recipe, layers))
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Door { id: String, angle: f32 },
    Prop { id: String, removed: bool },
}

impl Change {
    fn id(&self) -> &str {
        match self {
            Self::Door { id, .. } | Self::Prop { id, .. } => id,
        }
    }

    fn apply(&self, site: &mut Site) -> Result<bool, String> {
        match self {
            Self::Door { angle, .. } if site.door.is_some() && (0.0..=90.0).contains(angle) => {
                site.door_angle = Some(*angle);
                Ok(true)
            }
            Self::Prop { removed, .. } if site.prop.is_some() => Ok(!removed),
            _ => Err(format!("invalid change for {}", self.id())),
        }
    }
}

/// Apply only the specified changes, as a single session edit.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RefitSite {
    pub id: String,
    pub door: Option<crate::Side>,
    /// Degrees the whole building stands turned, -180..180.
    pub turn: Option<f64>,
    /// Width (X) and depth (Z) in metres before its turn, 4..6 each.
    pub size: Option<[f64; 2]>,
    /// Fit the building for another role, in that role's shape. What it did
    /// in a running delivery ends.
    pub role: Option<crate::Role>,
}

#[derive(Debug, Serialize)]
pub struct RefittedSite {
    pub id: String,
    pub door: crate::Side,
    #[serde(skip_serializing_if = "crate::upright")]
    pub turn: f64,
    pub size: [f64; 2],
    pub shell: crate::Archetype,
    pub production_changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dry: Option<String>,
    /// The walls whose wings no longer fit and came off.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub wings_removed: Vec<crate::Side>,
}

const LAYOUT_HISTORY: usize = 16;

/// Only edits that fit a building can be staged. The embedded operation
/// is also the command to submit after inspection, not a cached approval.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum SiteEdit {
    PlaceSite {
        id: String,
        role: crate::Role,
        center: [f64; 2],
        door: Option<crate::Side>,
        turn: Option<f64>,
    },
    MoveSite {
        id: String,
        center: [f64; 2],
        door: Option<crate::Side>,
        turn: Option<f64>,
    },
    RefitSite(RefitSite),
    ConnectSite {
        id: String,
        connected: bool,
    },
}

impl SiteEdit {
    pub fn id(&self) -> &str {
        match self {
            Self::PlaceSite { id, .. }
            | Self::MoveSite { id, .. }
            | Self::ConnectSite { id, .. }
            | Self::RefitSite(RefitSite { id, .. }) => id,
        }
    }
}

impl From<SiteEdit> for Action {
    fn from(edit: SiteEdit) -> Self {
        match edit {
            SiteEdit::PlaceSite {
                id,
                role,
                center,
                door,
                turn,
            } => Self::PlaceSite {
                id,
                role,
                center,
                door,
                turn,
            },
            SiteEdit::MoveSite {
                id,
                center,
                door,
                turn,
            } => Self::MoveSite {
                id,
                center,
                door,
                turn,
            },
            SiteEdit::RefitSite(change) => Self::RefitSite(change),
            SiteEdit::ConnectSite { id, connected } => Self::ConnectSite { id, connected },
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SitePreview {
    pub edit: SiteEdit,
    pub plan: Option<Site>,
    /// The corners of the plot with its setback, in order round it.
    pub reserved: Option<[DVec2; 4]>,
    pub path: Vec<DVec2>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) foundation: Option<crate::geometry::Foundation>,
    pub loaded: Option<crate::Motion>,
    pub refusal: Option<String>,
    /// The walls whose wings a refit would take off.
    pub wings_removed: Vec<crate::Side>,
    /// Unpinned roads that would bend round the plot, as they would lie.
    pub bent: BTreeMap<String, Vec<DVec2>>,
    /// Other buildings a carrier could walk to from the door.
    pub reaches: usize,
    pub goods: Option<GoodsAhead>,
}

/// The answer to an aim that left off for what waited for the land.
pub(crate) const GAVE_WAY: &str = "the aim gave way";

/// Before the site that shuts off a place where goods are to go, at the end
/// of a refusal.
pub(crate) const SHUT_BY: &str = "Shut off by ";

/// The goods of work that is only aimed at yet.
#[derive(Clone, Debug, Serialize)]
pub struct GoodsAhead {
    /// Where they would lie.
    pub at: DVec2,
    pub goods: Vec<crate::traffic::Amount>,
    /// The way that each of them would come, on the ground.
    pub ways: Vec<Vec<glam::DVec3>>,
}

/// Why a damaged building is neither moved nor refitted.
pub(crate) fn built_anew(id: &str) -> String {
    format!("{id} is broken and cannot be built anew")
}

/// A part broken out of a standing site.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Broken {
    pub id: String,
    pub part: String,
    /// The parts that rested on it, now rubble too.
    pub dropped: Vec<String>,
    /// The carriers that took another way at once.
    pub rerouted: Vec<crate::closure::Carriers>,
}

/// A broken part that stands again.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Repaired {
    pub id: String,
    pub part: String,
    /// The parts that rest on it and came up with it.
    pub raised: Vec<String>,
    /// The carriers that took another way at once.
    pub rerouted: Vec<crate::closure::Carriers>,
}

/// A wall or gate a tool is aiming, judged as the finished edit would be.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum WallEdit {
    /// A line as far as it is drawn: an end, then its tower, then the
    /// other end.
    Wall {
        id: String,
        #[schemars(length(min = 1, max = 3))]
        points: Vec<[i32; 2]>,
        #[serde(default)]
        openings: Vec<[i32; 2]>,
        /// A kit from assets/barriers.json; defaults to stone.
        #[serde(default = "crate::barrier::default_kit")]
        kit: String,
        top: Option<crate::barrier::Top>,
    },
    FitOpening {
        wall: String,
        at: [i32; 2],
    },
    Break {
        id: String,
        part: String,
    },
}

impl WallEdit {
    /// The edit to submit, or None while the line lacks a point.
    pub(crate) fn commit(&self) -> Option<Action> {
        Some(match self {
            Self::Wall {
                id,
                points,
                openings,
                kit,
                top,
            } => Action::Wall {
                id: id.clone(),
                points: points.as_slice().try_into().ok()?,
                openings: openings.clone(),
                kit: kit.clone(),
                top: *top,
            },
            Self::FitOpening { wall, at } => Action::FitOpening {
                wall: wall.clone(),
                at: *at,
            },
            Self::Break { id, part } => Action::Break {
                id: id.clone(),
                part: part.clone(),
            },
        })
    }

    /// The pieces the drawn part of a line lays. A gate's line is known
    /// only where it stands.
    pub(crate) fn pieces(&self) -> Result<Vec<(String, Site)>, String> {
        match self {
            Self::Wall {
                id,
                points,
                openings,
                kit,
                top,
            } if points.len() > 1 => crate::wall::lay(kit, *top, id, points, openings),
            _ => Ok(Vec::new()),
        }
    }
}

/// What a wall edit would do. Nothing of it is published.
#[derive(Debug, Serialize)]
pub struct WallPreview {
    pub edit: WallEdit,
    pub refusal: Option<String>,
    /// The door paths near the line, and whether a loaded cart still gets in.
    pub doors: Vec<DoorPath>,
    /// Roads the line would cut without a gate.
    pub roads: Vec<String>,
    /// The parts that would come down with a broken one.
    pub dropped: Vec<String>,
    pub goods: Option<GoodsAhead>,
}

#[derive(Debug, Serialize)]
pub struct DoorPath {
    pub id: String,
    pub path: Vec<DVec2>,
    pub blocked: bool,
}

/// Carry a drawn road over any water it meets.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Crossing {
    /// A kit from assets/crossings.json. Without one the settlement builds
    /// the best that it can and that fits the banks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kit: Option<String>,
}

/// The crossing of a previewed road: its kit and the top of each deck.
#[derive(Debug, Serialize)]
pub struct Carried {
    pub kit: String,
    pub decks: Vec<Vec<glam::DVec3>>,
}

/// Serialized by a save, which keeps no queries.
#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(
    remote = "Self",
    tag = "op",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Action {
    /// Replace the focus and up to four independent actor pins.
    Focus {
        at: [f64; 2],
        #[serde(default)]
        pins: Vec<[f64; 2]>,
    },
    /// Nonblocking. Publish at most one finished chunk.
    Pump {},
    /// Wait for all requested chunks. For tools, never a frame update.
    Settle {},
    Inspect {},
    Surface {
        at: [f64; 2],
    },
    Water {
        at: [f64; 2],
    },
    /// Commit all changes together, including changes to absent chunks.
    Save {
        changes: Vec<Change>,
    },
    Capture {},
    /// One terminal motion, without starting a trial. Requires --navigation.
    #[serde(skip_serializing, deserialize_with = "decode::unrouted")]
    Forecast(Forecast),
    /// Prepare a complete solo walk before accepting its first tick.
    #[serde(skip_serializing, deserialize_with = "decode::unrouted")]
    Travel(Forecast),
    /// Stage a building edit without publishing its layout or traffic.
    PreviewSite {
        edit: SiteEdit,
        /// It would be ordered as work: whoever is there now is not in its
        /// way.
        #[serde(default)]
        ordered: bool,
    },
    /// Fit a new 5 m building. Without a door or turn it faces the closest
    /// road squarely; a door alone faces its side of the grid.
    PlaceSite {
        id: String,
        role: crate::Role,
        center: [f64; 2],
        door: Option<crate::Side>,
        turn: Option<f64>,
    },
    VacateSite {
        id: String,
    },
    RefitSite(RefitSite),
    /// Move an idle building; the new centre owns its entire assembly. It
    /// keeps the door and turn it is not given.
    MoveSite {
        id: String,
        center: [f64; 2],
        door: Option<crate::Side>,
        turn: Option<f64>,
    },
    /// Take up a building's path to the road, or lay it again. The building
    /// stays; nothing can be delivered to a disconnected door.
    ConnectSite {
        id: String,
        connected: bool,
    },
    /// Revert the latest accepted layout edit without rewinding the delivery.
    UndoLayout {},
    /// Check the first road point or a proposed polyline without publishing it.
    PreviewRoad {
        id: String,
        #[schemars(length(min = 1, max = 32))]
        points: Vec<[f64; 2]>,
        width: Option<f64>,
        deck: Option<Crossing>,
    },
    /// Add a session road to the graded ground. With a deck, one that meets
    /// water becomes a cart road carried over it. Requires --navigation.
    Road {
        id: String,
        level: Option<String>,
        #[schemars(length(min = 2, max = 32))]
        points: Vec<[f64; 2]>,
        /// Paved width in metres, 1.2 to 4; defaults to 2. A road carried
        /// over water is a cart road and takes the cart's width instead.
        width: Option<f64>,
        deck: Option<Crossing>,
    },
    /// Pave a session road wider or narrower along the same line.
    RoadWidth {
        id: String,
        width: f64,
    },
    /// Check a width without publishing it.
    PreviewRoadWidth {
        id: String,
        width: f64,
    },
    /// A pinned road keeps its line. An unpinned one bends round a building
    /// placed on it, and only the door paths it served are laid again.
    PinRoad {
        id: String,
        pinned: bool,
    },
    /// Change admission without removing the pavement or moving the door paths.
    RoadClosure {
        id: String,
        action: crate::ClosureAction,
    },
    /// Open or close just the crossing under this gatehouse.
    GateClosure {
        id: String,
        action: crate::ClosureAction,
    },
    /// Lay a wall line as the resident wall command does: end, tower centre,
    /// end, cardinal arms of 4–82 m, openings on whole metres. Every piece
    /// is published in one layout edit. Requires --navigation.
    Wall {
        id: String,
        points: [[i32; 2]; 3],
        #[serde(default)]
        openings: Vec<[i32; 2]>,
        /// A kit from assets/barriers.json; defaults to stone.
        #[serde(default = "crate::barrier::default_kit")]
        kit: String,
        top: Option<crate::barrier::Top>,
    },
    /// Fit one more opening into the line under this tower at a whole metre
    /// on an arm. Its panels are laid again; other openings keep their ids.
    FitOpening {
        wall: String,
        at: [i32; 2],
    },
    /// Check a wall as far as it is drawn, or a gate, without publishing it.
    PreviewWall {
        edit: WallEdit,
        /// As for a building.
        #[serde(default)]
        ordered: bool,
    },
    /// Take down one wall piece or opening, or with line every piece of the
    /// line it belongs to.
    RemoveBarrier {
        id: String,
        #[serde(default)]
        line: bool,
    },
    /// Break one standing part of a site by the name its kit gives it. All
    /// that rested on it comes down with it, and the routes follow at once.
    Break {
        id: String,
        part: String,
    },
    /// Put a broken part of a site up again at once, with all that rests on
    /// it, whoever or whatever broke it.
    Repair {
        id: String,
        part: String,
    },
    /// Compile every lane before replacing the current trial. Requires --navigation.
    Traffic {
        #[schemars(length(min = 1, max = 256))]
        flows: Vec<traffic::Flow>,
    },
    /// Start the work that the buildings have for each other by their roles
    /// and the roads between them, as a supply plan. Requires --navigation.
    #[serde(skip_serializing)]
    StartWork {},
    /// Assign idle crews to delivery requests using finite inventory. Requires --navigation.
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
    /// Order units of a good for a site: more of the order that brings it, or
    /// a new one from the nearest place that has the good or makes it.
    OrderGood {
        site: String,
        good: String,
        units: u32,
    },
    /// Let a site use up a good on a schedule from now on, or no longer with
    /// a null schedule. What it does not find on its tick goes on record.
    SetNeed {
        site: String,
        good: String,
        schedule: Option<traffic::Schedule>,
    },
    /// Take a carrier off the job at any point of a trip, or put them back
    /// to work. They bring a load they carry back to where it came from.
    Duty {
        resident: PersonId,
        on: bool,
    },
    /// Give somebody a job: a place where a good is made at a site, or without
    /// one a seat among those who carry from it. They leave the work they have
    /// as by `duty` and walk to the new one. The place has to be free, or of
    /// somebody off the job whom `instead_of` names and who loses it.
    Employ {
        resident: PersonId,
        site: String,
        makes: Option<String>,
        instead_of: Option<PersonId>,
    },
    /// Send a carrier who is off the job to a place, where they wait beside
    /// the road until they are sent on or put back to work.
    Send {
        resident: PersonId,
        to: traffic::walk::Place,
    },
    /// The way they would take there, by the same order given to a copy of
    /// the delivery, or why they would not go.
    PreviewSend {
        resident: PersonId,
        to: traffic::walk::Place,
    },
    /// Have something built or repaired by the delivery that runs: goods come
    /// from who has them, and somebody goes there to work. It stands once
    /// both have come and the work is done.
    OrderWork {
        work: traffic::build::Job,
        /// Without one it is the nearest who can work and has nothing to do.
        worker: Option<PersonId>,
        /// Without it, what the parts take by their kit.
        takes: Option<crate::barrier::Takes>,
        /// Where each of the goods comes from, if not from the nearest.
        from: Option<Vec<String>>,
    },
    /// End an order for work that does not stand yet.
    CancelWork {
        order: String,
    },
    /// Order somebody to strike a person or a part of a site until they are
    /// told otherwise, or to stop with a null target. They walk to where they
    /// reach it. A part that takes no more breaks as by `break`, and whoever
    /// takes no more falls.
    Strike {
        resident: PersonId,
        target: Option<crate::harm::Target>,
    },
    /// Order somebody who is off the job to take up a load that lies where its
    /// carrier fell. `load` is whom it fell from first, as the custody trace
    /// has it. They bring it to its order if that still wants one, else back
    /// to where it came from.
    TakeLoad {
        resident: PersonId,
        load: PersonId,
    },
    /// What the session does by itself for whoever is out of reach of what
    /// they strike, or has come to a load. It is no command.
    #[serde(skip)]
    #[schemars(skip)]
    Follow {
        seat: usize,
    },
    /// The same for everyone who is free and not at their place.
    #[serde(skip)]
    #[schemars(skip)]
    Disperse {},
    /// The same for places at work that nobody had yet.
    #[serde(skip)]
    #[schemars(skip)]
    Staff {},
    /// The same for everyone who stands where a part of a site comes down.
    #[serde(skip)]
    #[schemars(skip)]
    StandClear {
        id: String,
    },
    /// Give several people one order: to a place, to hold, or to stand down.
    /// If one of them cannot follow it, it is refused with everyone who
    /// cannot, and nothing changes. Undo takes back layout edits alone;
    /// standing down takes back this.
    Group {
        people: Vec<PersonId>,
        order: traffic::group::GroupOrder,
    },
    /// The ways they would take, by the same order given to a copy of the
    /// delivery, or everyone who cannot follow it.
    PreviewGroup {
        people: Vec<PersonId>,
        order: traffic::group::GroupOrder,
    },
    /// Every group, with who left which work for it and what waits for them.
    Groups {},
    /// Put somebody new of a kind on the ground at a point, [x,z], or as near
    /// to it as there is room. They belong to no house and no crew, and can
    /// be sent anywhere their kind can walk.
    PutPerson {
        kind: crate::Kind,
        at: [f64; 2],
    },
    /// Where they would stand, by the same command given to a copy of the
    /// trial, or why nobody would be put there.
    PreviewPut {
        kind: crate::Kind,
        at: [f64; 2],
    },
    /// Take somebody who was put on the ground away again, as if they had
    /// never been there. Whoever has a house by now stays.
    RemovePerson {
        resident: PersonId,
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
    /// Hold or release a lane. Diversions require a resident session.
    Convoy {
        lane: usize,
        action: traffic::Control,
    },
    /// The last known place of everyone the valley was told of, newest
    /// first, and of `at` whether that ground was told of and how long ago.
    /// With a person, what they have seen and not told yet.
    /// Requires --navigation.
    Sightings {
        person: Option<PersonId>,
        at: Option<[f64; 2]>,
    },
    /// Everyone who lives or works here, and the totals of the trial if there
    /// is one. Whoever has no part in it is not walked, and listed at home.
    Census {},
    /// One person, with their part in the trial.
    Resident {
        id: PersonId,
    },
    LaneDistance {},
    StepCensus {
        ticks: u32,
    },
    ClearMotion {},
    /// Lay new land and river under the package, as the resident terrain
    /// command does: bake the edited source, replay this session's edits on
    /// it and switch only if every one still fits. Ends the trial.
    /// Requires --navigation.
    Terrain {
        relief: crate::Relief,
        hydrology: crate::Hydrology,
    },
    /// Let another rule decide how many units each crew loads, from the next
    /// tick on. A script is checked first; a refusal keeps the rule in
    /// force. Requires --navigation.
    ApplyScript {
        script: crate::Script,
    },
    /// Save this session under a name, over what the slot held: its clock,
    /// layout edits, delivery and rule, and the plan revision it runs on. The
    /// package is not written. Requires --navigation.
    SaveSlot {
        slot: String,
    },
    /// Put back a session saved on this plan. It is rebuilt beside this one
    /// first, so a refusal leaves this one as it is. Requires --navigation.
    LoadSlot {
        slot: String,
    },
    /// Change the session clock without touching pages or the trial.
    SetTime {
        #[schemars(range(min = 0, max = 1439))]
        #[serde(deserialize_with = "crate::environment::read_minute")]
        minute: u16,
    },
    /// Let a day last this many minutes at normal speed, or stop the clock
    /// with null. Only the light changes, never the trial.
    SetDayLength {
        #[serde(default, deserialize_with = "crate::environment::read_day")]
        minutes: Option<u16>,
    },
    /// Hold one part of the light or air at a value in percent, or let it
    /// follow the clock again with null.
    Hold {
        quantity: crate::Quantity,
        #[serde(default, deserialize_with = "crate::environment::read_share")]
        value: Option<u16>,
    },
    /// Let time pass, without reading any region pages: the time of day, and
    /// the prepared trial if there is one.
    Step {
        ticks: u32,
    },
    /// Headless physical read barrier. Requires --navigation.
    #[serde(skip_serializing)]
    Probe {
        query: Probe,
    },
    /// Door-to-door itinerary only; no physical clearance check. Requires --navigation.
    Route {
        #[schemars(length(min = 1, max = 64))]
        #[serde(deserialize_with = "route_id")]
        from: String,
        #[schemars(length(min = 1, max = 64))]
        #[serde(deserialize_with = "route_id")]
        to: String,
    },
}

fn route_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    struct Id<'a>(#[serde(borrow)] std::borrow::Cow<'a, str>);
    let Id(id) = Id::deserialize(d)?;
    crate::validate_id(&id).map_err(serde::de::Error::custom)?;
    Ok(id.into_owned())
}

impl Action {
    /// Whether it only looks at what the player aims at.
    pub(crate) fn aims(&self) -> bool {
        matches!(
            self,
            Self::PreviewSite { .. }
                | Self::PreviewRoad { .. }
                | Self::PreviewRoadWidth { .. }
                | Self::PreviewWall { .. }
                | Self::PreviewSend { .. }
                | Self::PreviewPut { .. }
                | Self::PreviewGroup { .. }
        )
    }

    /// All that was worked out of an order for work goes on record, whatever
    /// the kits say by then.
    pub(crate) fn settle(&mut self, taken: &traffic::build::Taken) {
        if let Self::OrderWork {
            work,
            worker,
            takes,
            from,
        } = self
        {
            work.clone_from(&taken.work);
            worker.clone_from(&taken.worker);
            (*takes, *from) = (Some(taken.takes.clone()), Some(taken.from.clone()));
        }
    }

    /// Whom an order gives which job, and who leaves it to them.
    pub(crate) fn job(&self) -> Option<(&PersonId, crate::people::Job, Option<&PersonId>)> {
        let Self::Employ {
            resident,
            site,
            makes,
            instead_of,
        } = self
        else {
            return None;
        };
        let (site, makes) = (site.clone(), makes.clone());
        let job = crate::people::Job { site, makes };
        Some((resident, job, instead_of.as_ref()))
    }

    /// Everyone an order is about: one person, a group, whoever gets a job and
    /// whoever loses it to them, or nobody.
    pub(crate) fn told(&self) -> Vec<&PersonId> {
        match self {
            Self::Employ {
                resident,
                instead_of,
                ..
            } => std::iter::once(resident).chain(instead_of).collect(),
            Self::Duty { resident, .. }
            | Self::Send { resident, .. }
            | Self::Strike { resident, .. }
            | Self::TakeLoad { resident, .. } => vec![resident],
            Self::Group { people, .. } => people.iter().collect(),
            _ => Vec::new(),
        }
    }

    /// The gate or the road that it closes or opens.
    pub(crate) fn closes(&self) -> Option<&String> {
        match self {
            Self::GateClosure { id, .. } | Self::RoadClosure { id, .. } => Some(id),
            _ => None,
        }
    }

    pub fn schema() -> schemars::Schema {
        let mut generator = schemars::SchemaGenerator::default();
        generator.subschema_for::<NavigationReply>();
        generator.subschema_for::<crate::RoadClosure>();
        generator.subschema_for::<traffic::LaneDistance>();
        generator.subschema_for::<traffic::custody::Trace>();
        generator.root_schema_for::<Self>()
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum NavigationReply {
    Route {
        via: Vec<crate::RoutePoint<'static>>,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply<'a> {
    SlotSaved(SlotReport),
    SlotLoaded(SlotReport),
    ScriptApplied(crate::Rule),
    Regions {
        side: i32,
        revision: i64,
        focus: Option<DVec2>,
        pins: Vec<Key>,
        pending: Option<Key>,
        missing: Vec<Key>,
        ready: bool,
        resident: Vec<Key>,
        published: u64,
        evicted: u64,
        discarded: u64,
        gpu_bytes: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        sites: Option<BTreeMap<String, Site>>,
    },
    Surface {
        at: DVec2,
        elevation: f64,
        gradient: [f64; 2],
        owner: Key,
    },
    Water {
        owner: Key,
        #[serde(flatten)]
        sample: crate::terrain::Water,
    },
    Probe {
        revision: i64,
        reading: Reading,
    },
    Forecast(Box<crate::Motion>),
    Motion(&'a crate::Motion),
    Traffic(&'a traffic::Traffic),
    SupplyPlan {
        plan: traffic::SupplyPlan,
    },
    CustodyTrace(traffic::custody::Trace<'a>),
    Census {
        #[serde(flatten)]
        trial: Option<traffic::Census>,
        /// Left out by step_census.
        #[serde(skip_serializing_if = "Option::is_none")]
        people: Option<Vec<Listed>>,
    },
    Resident {
        #[serde(flatten)]
        person: Listed,
        /// None while they have no part in a trial.
        job: Option<traffic::Resident<'a>>,
    },
    Sightings(crate::sightings::Told),
    LaneDistance(traffic::LaneDistance),
    Applied,
    /// `dry` says why a wheel stands without the race its kit cuts.
    SitePlaced {
        id: String,
        role: crate::Role,
        center: [f64; 2],
        #[serde(skip_serializing_if = "crate::upright")]
        turn: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        dry: Option<String>,
    },
    SiteVacated {
        id: String,
        center: [f64; 2],
    },
    SiteRefitted(RefittedSite),
    SitePreview(Box<SitePreview>),
    SiteMoved {
        id: String,
        center: [f64; 2],
        #[serde(skip_serializing_if = "crate::upright")]
        turn: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        dry: Option<String>,
    },
    LayoutUndone {
        id: String,
        /// Sites that the undone edit had put there.
        removed: Vec<String>,
        remaining: usize,
    },
    /// `reaches` counts the other buildings a carrier can walk to from it.
    SiteConnected {
        id: String,
        connected: bool,
        reaches: usize,
    },
    RoadPreview {
        points: Vec<[f64; 2]>,
        width: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        deck: Option<Crossing>,
        /// What would carry it over water, and where.
        #[serde(skip_serializing_if = "Option::is_none")]
        crossing: Option<Carried>,
        refusal: Option<String>,
    },
    RoadWidthPreview {
        id: String,
        width: f64,
        refusal: Option<String>,
    },
    RoadWidth {
        id: String,
        width: f64,
    },
    RoadPinned {
        id: String,
        pinned: bool,
    },
    WallPreview(Box<WallPreview>),
    Road(crate::RoadClosure),
    RoadClosure(crate::RoadClosure),
    GateClosure(crate::RoadClosure),
    /// One layout edit over several plots: the pieces it laid or re-laid,
    /// and the pieces it took down.
    Plots {
        added: Vec<String>,
        removed: Vec<String>,
    },
    Broken(Broken),
    Repaired(Repaired),
    SendPreview(Box<traffic::walk::Outlook>),
    PutPreview(Box<traffic::walk::Landing>),
    Duty {
        resident: PersonId,
        name: String,
        #[serde(flatten)]
        duty: traffic::recall::Duty,
    },
    Employed {
        resident: PersonId,
        name: String,
        #[serde(flatten)]
        employed: traffic::employ::Employed,
    },
    Send {
        resident: PersonId,
        name: String,
        #[serde(flatten)]
        sent: traffic::walk::Sent,
    },
    WorkOrdered(traffic::build::Taken),
    WorkCancelled {
        order: String,
    },
    Strike {
        resident: PersonId,
        name: String,
        #[serde(flatten)]
        order: traffic::strike::Order,
    },
    TakeLoad {
        resident: PersonId,
        name: String,
        #[serde(flatten)]
        taking: traffic::haul::Taking,
    },
    Group(traffic::group::Grouped),
    GroupPreview(Box<traffic::group::GroupOutlook>),
    Groups {
        groups: Vec<traffic::group::Group>,
    },
    /// Who was put on the ground, and where they stand.
    PersonPut {
        resident: PersonId,
        name: String,
        kind: crate::Kind,
        at: [f64; 2],
    },
    PersonRemoved {
        resident: PersonId,
        name: String,
    },
    Capture(Box<Capture>),
    #[serde(untagged)]
    Navigation(NavigationReply),
}

impl<'a> Reply<'a> {
    fn trial(trial: &'a Trial) -> Self {
        match trial {
            Trial::Solo(m) => Self::Motion(m),
            Trial::Traffic(t) => Self::Traffic(t),
        }
    }
}

struct Chunk {
    grid: Lattice,
    sites: BTreeMap<String, PlacedSite>,
}
struct Resident {
    chunk: Chunk,
    pages: Vec<Page>,
    /// Yard props, derived from this region's sites and the current
    /// navigation, by id. Replaced on every navigation change.
    props: BTreeMap<String, PlacedSite>,
    dressing: Option<Page>,
}

impl Resident {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        self.pages.iter().chain(&self.dressing)
    }

    /// Everything that stands here: the package's sites and what is set out
    /// beside them.
    fn sites(&self) -> impl Iterator<Item = (&String, &PlacedSite)> {
        self.chunk.sites.iter().chain(&self.props)
    }

    fn site(&self, id: &str) -> Option<&PlacedSite> {
        (self.chunk.sites.get(id)).or_else(|| self.props.get(id))
    }
}

/// Every road, door path and doorstep a yard keeps clear of. Live navigation
/// carries the session's edits; a package without it keeps its baked lines.
fn clearance<'a>(worker: &'a Worker, baked: &'a Baked) -> Clearance<'a> {
    if let Ok(nav) = worker.navigation() {
        return nav.clearance();
    }
    let mut clear = Clearance::default();
    let inputs = crate::network::Inputs {
        roads: baked.roads.clone(),
        terrace: None,
        spans: Vec::new(),
    };
    if let Ok(network) = crate::network::Network::build(&inputs, |id| id) {
        clear.junctions(&network.junctions());
    }
    for road in &baked.roads {
        clear.road(road);
    }
    for path in &baked.paths {
        clear.path(path);
    }
    worker.laid.light(&mut clear);
    clear
}

/// The package's own roads and door paths, as baked.
struct Baked {
    roads: Vec<crate::Road>,
    paths: Vec<Vec<DVec2>>,
    bench: Option<crate::Bench>,
}

impl Chunk {
    /// Everything set out in this region, with what `worker`'s layout says is
    /// broken of it.
    fn props(&self, clear: &Clearance, worker: &Worker) -> BTreeMap<String, PlacedSite> {
        let whole = crate::dressing::Damage::new();
        let damage = worker.navigation().map_or(&whole, |nav| &nav.props);
        let props = crate::dressing::region_props(self.sites.iter(), &self.grid, clear, damage);
        props.into_iter().collect()
    }
}
struct Window {
    residents: BTreeMap<Key, Resident>,
    fixed: Vec<Page>,
    /// Metres along one side of the package's land.
    side: i32,
    bounds: [f32; 2],
    /// The package's longest plot, which can straddle a region edge.
    plot: f32,
    upload: StaticUpload,
    /// Draw only regions the current view needs, so a retained region
    /// beyond a clipped shadow reach never makes the picture depend on
    /// where the camera has been.
    shown: Option<BTreeSet<Key>>,
}

impl Window {
    /// The residents this view draws; picking sees exactly these too.
    fn drawn(&self) -> impl Iterator<Item = &Resident> {
        self.residents
            .iter()
            .filter(|(key, _)| self.draws(**key))
            .map(|(_, r)| r)
    }

    fn draws(&self, key: Key) -> bool {
        self.residents.contains_key(&key) && self.shown.as_ref().is_none_or(|s| s.contains(&key))
    }

    fn bytes(&self) -> u64 {
        let residents = self.residents.values().flat_map(Resident::pages);
        self.fixed.iter().chain(residents).map(Page::bytes).sum()
    }
}

impl Scene for Window {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        self.fixed
            .iter()
            .chain(self.drawn().flat_map(Resident::pages))
    }
    fn height_bounds(&self) -> [f32; 2] {
        self.bounds
    }
    fn land(&self) -> f32 {
        0.5 * self.side as f32
    }
    fn last_upload(&self) -> StaticUpload {
        self.upload
    }
    // Memory counts every resident page, drawn or not.
    fn sizes(&self) -> (u64, u64) {
        let residents = self.residents.values().flat_map(Resident::pages);
        self.fixed
            .iter()
            .chain(residents)
            .fold((0, 0), |(v, i), p| {
                (v + p.vertex_bytes(), i + p.index_bytes())
            })
    }
}

pub struct Stream {
    cache: Cache,
    renderer: Option<Renderer>,
}

/// A package baked on new land, owned until a session takes it.
pub(crate) struct Land(storage::Temporary);

impl Land {
    /// Bake a recipe with these layers laid on it, with routes over its
    /// roads and doors when `navigation` is set.
    pub(crate) fn bake(
        recipe: Recipe,
        scene: &[crate::Command],
        navigation: bool,
    ) -> Result<Self, String> {
        let scratch = storage::Temporary::new().map_err(|e| e.to_string())?;
        let path = scratch.0.join("regions.sqlite");
        storage::bake(recipe, scene, &path, navigation).map_err(|e| e.to_string())?;
        // Read every region now: new land never replaces the live
        // package and then fails when a far region loads.
        let (store, _) = storage::Store::open(&path).map_err(|e| e.to_string())?;
        let count = i32::from(recipe.side) / SIDE;
        for z in 0..count {
            for x in 0..count {
                store.load([x, z]).map_err(|e| e.to_string())?;
            }
        }
        Ok(Self(scratch))
    }

    /// A session of its own on this land.
    #[cfg(feature = "viewer")]
    pub(crate) fn open(self, renderer: Option<&Renderer>) -> Result<Cache, String> {
        let mut cache = Cache::open(&self.0.0.join("regions.sqlite"), renderer)?;
        cache.scratch = Some(self.0);
        Ok(cache)
    }
}

pub(crate) struct Cache {
    worker: Worker,
    baked: Baked,
    navigation_enabled: bool,
    prepared: Option<physical::Prepared>,
    /// Everyone registered in this valley.
    people: People,
    /// What is left of the parts that were hit.
    harm: harm::Harm,
    /// Whether what is done now follows from an order on record.
    derives: bool,
    /// How `prepared` was played, unless it is a solo walk.
    played: Option<saves::Played>,
    /// Decides what every crew loads. Not part of the delivery itself, so
    /// it changes between two ticks and outlives a delivery.
    slot: crate::script::Slot,
    /// A part is put up on the tick the delivery is at, or the rule hears
    /// the news of it. It goes on from there with what comes back, and until
    /// then nothing changes it.
    awaited: Option<rules::Awaited>,
    /// What the clock put up, until whoever shows it has taken note.
    stood: Vec<Reply<'static>>,
    following: Option<harm::Following>,
    /// Nobody has told yet what they saw by the last tick, nor has the rule
    /// heard of it.
    untold: bool,
    /// How long a step waits for that before it leaves the rest to a later
    /// one. None is until it is there: only a window has frames to draw.
    pub(crate) patience: Option<std::time::Duration>,
    /// Frames for which a rule's answer is left alone. 0 takes it once it is
    /// there.
    pub(crate) held_frames: u32,
    /// Whom a delivery took out of their group as it ended or began.
    parted: Vec<traffic::group::Parted>,
    /// Who gives the orders taken now, when it is not the player.
    giver: Option<crate::script::Giver>,
    /// Where this valley's named saves are kept.
    pub(crate) saves: Option<std::path::PathBuf>,
    /// Session lighting. The package stays read only; reopening starts at noon.
    pub(crate) environment: crate::Environment,
    /// The valley's own time, what its people saw and what it was told.
    sightings: sightings::Sightings,
    #[cfg(feature = "viewer")]
    overview: storage::Overview,
    #[cfg(feature = "viewer")]
    reserved_ids: BTreeSet<String>,
    #[cfg(feature = "viewer")]
    pub(crate) spillway: Option<[i32; 2]>,
    window: Window,
    side: i32,
    revision: i64,
    focus: Option<DVec2>,
    pins: Vec<Key>,
    wanted: Vec<Key>,
    published: u64,
    evicted: u64,
    discarded: u64,
    layout: u64,
    /// Unique per opened cache; a replacement's counters start at zero.
    #[cfg(feature = "viewer")]
    id: u64,
    /// The package source: its recipe and the layers laid on it.
    source: (Recipe, Vec<crate::Command>),
    /// The relief and river under the package, when it has a river.
    pub(crate) land: Option<(crate::Relief, crate::Hydrology)>,
    /// That land with its trees and rocks, by what it is.
    digest: Option<String>,
    /// Committed session edits in order, taken again by new land, each with
    /// what it changed in the register.
    edits: Vec<(Action, Moved)>,
    /// Every gate and road that an edit closed or opened, by id.
    turned: BTreeMap<String, Turned>,
    /// What a live request will commit if the worker accepts it.
    requested: Option<Action>,
    /// Overrides saved in the opened package file. New land takes them
    /// again before this session's edits.
    persisted: Vec<Change>,
    // Last: an edited package's directory outlives the worker reading it.
    scratch: Option<storage::Temporary>,
}

/// What a gate or a road has been through.
#[derive(Clone, Debug, Default)]
struct Turned {
    /// The valley's time when it last closed or opened, also by an Undo.
    since: f64,
    /// Who gave each order for it that no Undo took back, the oldest first.
    by: Vec<Option<crate::script::Giver>>,
}

state!(Turned { kept: since, by; });

// The root of a save. What is made is the package, open, and the view.
state!(over Cache {
    kept: prepared, people, harm, played, parted, environment, sightings, edits,
        slot = Default::default(), turned = Default::default();
    held: town by worker;
    made: baked, navigation_enabled, patience, held_frames, saves, stood,
        #[cfg(feature = "viewer")] overview, #[cfg(feature = "viewer")] reserved_ids,
        #[cfg(feature = "viewer")] spillway, window, side, revision, focus, pins, wanted,
        published, evicted, discarded, layout, #[cfg(feature = "viewer")] id, source, land,
        digest, persisted, scratch;
    passing: derives, awaited, following, untold, giver, requested;
});

impl Stream {
    pub fn open(path: &Path, render: bool) -> Result<Self, String> {
        let renderer = render.then(Renderer::new).transpose()?;
        let cache = Cache::open(path, renderer.as_ref())?;
        Ok(Self { cache, renderer })
    }

    pub fn navigation(&self) -> Result<&Navigation, String> {
        self.cache.worker.navigation()
    }

    pub fn open_with_navigation(path: &Path) -> Result<Self, String> {
        let mut stream = Self::open(path, false)?;
        stream.navigation()?;
        stream.cache.navigation_enabled = true;
        Ok(stream)
    }

    pub fn execute(&mut self, action: Action) -> Result<Reply<'_>, String> {
        self.cache.execute(action, self.renderer.as_mut())
    }
}

impl AsMut<Cache> for Cache {
    fn as_mut(&mut self) -> &mut Cache {
        self
    }
}

/// Sorts generated ids by their number: plot10 must not come before plot2.
fn numbered(id: &str) -> (&str, usize) {
    let prefix = id.trim_end_matches(|c: char| c.is_ascii_digit());
    (prefix, id[prefix.len()..].len())
}

impl Cache {
    pub(crate) fn open(path: &Path, renderer: Option<&Renderer>) -> Result<Self, String> {
        let (store, header) = storage::Store::open(path).map_err(|e| e.to_string())?;
        let mut cache = Self::from_store(store, header, renderer.is_some())?;
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        cache.saves = path.parent().map(|dir| dir.join("saves"));
        if let Some(renderer) = renderer {
            cache.lay_base(renderer)?;
        }
        Ok(cache)
    }

    /// The pages every view shares, which only the renderer's owner makes.
    pub(crate) fn lay_base(&mut self, renderer: &Renderer) -> Result<(), String> {
        let (recipe, _) = &self.source;
        let pages = renderer.region_base(
            &self.baked.roads,
            &self.baked.paths,
            std::iter::empty(),
            recipe.hydrology.map(|_| recipe.side),
            self.baked.bench,
        )?;
        self.window.upload.terrain_bytes = pages[0].bytes();
        self.window.upload.ribbon_bytes = pages[1].bytes();
        self.window.fixed = pages;
        Ok(())
    }

    fn from_store(
        store: storage::Store,
        header: storage::Header,
        render: bool,
    ) -> Result<Self, String> {
        let mut cache = Self {
            harm: Default::default(),
            derives: false,
            #[cfg(feature = "viewer")]
            overview: render
                .then(|| store.overview().map_err(|e| e.to_string()))
                .transpose()?
                .unwrap_or_default(),
            #[cfg(feature = "viewer")]
            reserved_ids: store.viewer_ids().map_err(|e| e.to_string())?,
            #[cfg(feature = "viewer")]
            // Bake-only packages keep no editable land but still open on
            // their recipe's spillway.
            spillway: header
                .land
                .map_or(header.recipe.hydrology, |(_, h)| Some(h))
                .map(|h| h.spillway.at),
            navigation_enabled: false,
            prepared: None,
            people: People::default(),
            played: None,
            slot: Default::default(),
            awaited: None,
            stood: Vec::new(),
            following: None,
            untold: false,
            patience: None,
            held_frames: 0,
            parted: Vec::new(),
            giver: None,
            saves: None,
            environment: crate::Environment::default(),
            sightings: Default::default(),
            window: Window {
                residents: BTreeMap::new(),
                fixed: Vec::new(),
                bounds: header.bounds,
                side: header.recipe.side.into(),
                plot: header.plot,
                upload: StaticUpload::default(),
                shown: None,
            },
            side: header.recipe.side.into(),
            revision: header.revision,
            baked: Baked {
                roads: header.roads.clone(),
                paths: header.paths.clone(),
                bench: header.bench,
            },
            source: (header.recipe, header.scene.clone()),
            land: header.land,
            digest: header.digest.clone(),
            edits: Vec::new(),
            turned: BTreeMap::new(),
            requested: None,
            persisted: store.saved().map_err(|e| e.to_string())?,
            scratch: None,
            worker: Worker::spawn(store, render, header)?,
            focus: None,
            pins: Vec::new(),
            wanted: Vec::new(),
            published: 0,
            evicted: 0,
            discarded: 0,
            layout: 0,
            #[cfg(feature = "viewer")]
            id: {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            },
        };
        cache.settle_people()?;
        Ok(cache)
    }

    /// Bring the register in line with the buildings that stand now.
    fn settle_people(&mut self) -> Result<(), String> {
        let Some(nav) = self.worker.navigation.as_deref() else {
            return Ok(());
        };
        let seed = self.source.0.seed;
        self.people.settle(&Self::housing(nav, seed), seed);
        Ok(())
    }

    /// Take a register as it was, with these edits just taken again. What
    /// they change in a new one is not what they changed in this one.
    fn populate(&mut self, people: People, edits: Vec<(Action, Moved)>) -> Result<(), String> {
        (self.people, self.edits) = (people, edits);
        self.settle_people()
    }

    /// Every building with its role, in the order of their numbered names.
    pub(crate) fn roles(&self) -> Vec<(&str, crate::Role)> {
        let nav = self.worker.navigation.as_deref();
        let mut all: Vec<_> = (nav.into_iter().flat_map(|nav| &nav.paths))
            .map(|(id, door)| (id.as_str(), door.role))
            .collect();
        all.sort_by_key(|(id, _)| numbered(id));
        all
    }

    /// The work this layout has.
    pub(crate) fn work(&self) -> Result<traffic::SupplyPlan, String> {
        let nav = self.worker.navigation()?;
        crate::roles::plan(&self.roles(), &self.people.asked(), |from, to| {
            nav.far(from, to)
        })
    }

    /// The first good a building needs and no other here has or makes.
    #[cfg(feature = "viewer")]
    pub(crate) fn unsupplied(&self, id: &str) -> Option<&'static crate::roles::Good> {
        crate::roles::unsupplied(id, &self.roles(), &self.people.asked())
    }

    /// Every building, and how many people it has room for.
    fn housing(nav: &Navigation, seed: u32) -> BTreeMap<&str, u16> {
        (nav.paths.iter())
            .map(|(id, door)| (id.as_str(), door.role.household(seed, id)))
            .collect()
    }

    /// Everyone, where they are by now.
    fn everyone(&self) -> People {
        let mut people = self.people.clone();
        if let Some(t) = self.walked().filter(|t| t.supply.is_some()) {
            people.note(|id| t.out(id));
            for a in &t.agents {
                // Somebody may have taken up the load beside them.
                if let Some(id) = a.person.as_ref().filter(|id| self.people.get(id).is_some()) {
                    people.lie_as(id, a.fallen.as_deref());
                }
            }
        }
        people
    }

    /// Everybody in the register has a seat in the delivery that runs.
    pub(super) fn settle_in(&mut self) {
        if let Some(nav) = self.worker.navigation.as_deref()
            && let Some(Trial::Traffic(t)) = self.prepared.as_mut().map(|p| &mut p.trial)
        {
            physical::settle_in(t, &self.people, nav);
        }
    }

    /// Everybody has a seat, also with nothing going on.
    pub(crate) fn seat_all(&mut self) -> Result<(), String> {
        if self.prepared.is_none() {
            let plan = traffic::SupplyPlan::nobody();
            let slot = Box::new(self.slot.again()?);
            let request = physical::Request::Supply(plan, slot, self.folk()?);
            let prepared = self.worker.prepare(self.revision, request)?;
            self.begin(prepared);
        }
        Ok(())
    }

    /// Whoever is ordered about has a seat first.
    fn begin_for(&mut self, action: &Action) -> Result<(), String> {
        let orders = matches!(
            action,
            Action::Duty { .. }
                | Action::Send { .. }
                | Action::Strike { .. }
                | Action::Group { .. }
                | Action::Employ { .. }
                | Action::PutPerson { .. }
                | Action::PreviewSend { .. }
                | Action::PreviewGroup { .. }
        );
        if orders { self.seat_all() } else { Ok(()) }
    }

    /// Refuse to end a delivery while somebody has a load in hand that lay on
    /// the ground. It is in no stock, and who is on a crew leaves the ground
    /// with the delivery: the load would be gone.
    pub(crate) fn hands_free(&self) -> Result<(), String> {
        let full =
            (self.walked()).and_then(|t| (0..t.agents.len()).find_map(|seat| t.hands_full(seat)));
        full.map_or(Ok(()), Err)
    }

    /// Who the next trial starts with.
    fn folk(&self) -> Result<physical::Folk, String> {
        self.hands_free()?;
        let walks = self.prepared.as_ref().and_then(|p| match &p.trial {
            Trial::Traffic(t) => Some(physical::Walks {
                walkers: t.going_on()?,
                owners: p.owners.clone(),
            }),
            Trial::Solo(_) => None,
        });
        Ok(physical::Folk {
            people: self.everyone(),
            seed: self.source.0.seed,
            walks,
            comers: (self.walked()).map_or_else(Vec::new, traffic::Traffic::comers),
        })
    }

    /// What goes on when a delivery ends: a trial with no crews. Everybody
    /// keeps a seat in it, be they on their way home or there already.
    pub(crate) fn after_delivery(&self) -> Option<Action> {
        let plan = traffic::SupplyPlan::nobody();
        let away = |p: &Person| p.out.is_some() || p.home.is_none();
        let mut people = self.people.iter();
        let goes_on = match self.walked() {
            Some(_) => people.next().is_some(),
            None => people.any(|(_, p)| away(p)),
        };
        goes_on.then_some(Action::Supply { plan })
    }

    fn listed(
        id: &PersonId,
        person: &Person,
        seat: Option<(&traffic::Traffic, usize)>,
    ) -> Result<Listed, String> {
        let Person {
            kind,
            name,
            home,
            work,
            out,
            hurt,
            struck_by,
            lies: _,
        } = person.clone();
        let condition = (hurt > 0).then(|| person.condition());
        let (work, makes) = work.map(|job| (job.site, job.makes)).unzip();
        let at = match seat {
            Some((t, seat)) => t.whereabouts(seat)?,
            None => match (
                out.and_then(|out| out.point()),
                home.clone().or(work.clone()),
            ) {
                (Some(at), _) => At::Ground(at.to_array()),
                (None, Some(site)) => At::Site(site),
                (None, None) => return Err(format!("{id} is nowhere yet")),
            },
        };
        Ok(Listed {
            id: id.clone(),
            kind,
            name,
            home,
            work,
            makes: makes.flatten(),
            at,
            condition,
            struck_by,
        })
    }

    /// The census: everyone who lives or works here, by id.
    pub(crate) fn listing(&self) -> Result<Vec<Listed>, String> {
        Self::census(&self.people, self.walked())
    }

    /// Where everybody is.
    #[cfg(feature = "viewer")]
    pub(crate) fn whereabouts(&self) -> impl Iterator<Item = At> {
        let t = self.walked();
        (self.people.iter()).filter_map(move |(id, person)| {
            let seat = t.and_then(|t| Some((t, t.seat(id)?)));
            Self::listed(id, person, seat).ok().map(|listed| listed.at)
        })
    }

    fn census(people: &People, walked: Option<&traffic::Traffic>) -> Result<Vec<Listed>, String> {
        let seats: BTreeMap<_, _> = (walked.into_iter())
            .flat_map(|t| t.agents.iter().enumerate().map(move |(i, a)| (i, a, t)))
            .filter_map(|(i, a, t)| Some((a.person.as_ref()?, (t, i))))
            .collect();
        (people.iter())
            .map(|(id, person)| Self::listed(id, person, seats.get(id).copied()))
            .collect()
    }

    pub(crate) fn trial(&self) -> Option<&Trial> {
        self.prepared.as_ref().map(|p| &p.trial)
    }

    fn walked(&self) -> Option<&traffic::Traffic> {
        match &self.prepared.as_ref()?.trial {
            Trial::Traffic(t) => Some(t),
            Trial::Solo(_) => None,
        }
    }

    /// What to call a person wherever a player reads of them.
    pub(crate) fn name(&self, id: &PersonId) -> Option<&str> {
        self.people.name(id)
    }

    /// Whether [`Action::RemovePerson`] would take them away.
    #[cfg(feature = "viewer")]
    pub(crate) fn can_leave(&self, id: &PersonId) -> bool {
        self.people.can_leave(id).is_ok()
    }

    /// What someone is who is only out on the ground, and has nothing to do.
    #[cfg(feature = "viewer")]
    pub(crate) fn out_as(&self, id: &PersonId) -> Option<crate::Kind> {
        let t = self.walked()?;
        let a = &t.agents[t.seat(id)?];
        (a.lane.is_none() && t.builds_on(id).is_none()).then_some(a.kind)
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn names(&self) -> impl Iterator<Item = (String, String)> {
        (self.people.names().into_iter()).map(|(id, name)| (id.to_string(), name.into()))
    }

    pub(crate) fn person(&self, id: &PersonId) -> Result<Listed, String> {
        let person = (self.people.get(id)).ok_or_else(|| format!("nobody here is {id}"))?;
        let seat = (self.walked()).and_then(|t| Some((t, t.seat(id)?)));
        Self::listed(id, person, seat)
    }

    fn key(&self, p: DVec2) -> Result<Key, String> {
        check_point(self.side, p)?;
        Ok(owner(self.side, p))
    }

    fn pin_keys(&self, pins: Vec<[f64; 2]>) -> Result<BTreeSet<Key>, String> {
        pins.into_iter().map(|p| self.key(p.into())).collect()
    }

    /// `ahead` is where a moving view is going: loaded after what it shows
    /// now, so that a pull back or a glide arrives on loaded ground.
    fn focus(
        &mut self,
        at: DVec2,
        pins: BTreeSet<Key>,
        area: Area,
        ahead: Option<Area>,
    ) -> Result<(), String> {
        let center = self.key(at)?;
        // Rank actor chunks ahead of the visible centre and its neighbours.
        // A wider lens can also request part of the second ring.
        let wanted = &mut self.wanted;
        wanted.clear();
        wanted.extend(pins.iter().copied());
        let [x, z] = center;
        let edge = 0..self.side / SIDE;
        let ring = |key: &Key| (key[0] - x).abs().max((key[1] - z).abs());
        // Nearest first, so a view that pulls back widens over loaded ground.
        let outward = |area: Area| {
            let [[left, north], [right, south]] = area.keys(self.side);
            let mut keys: Vec<Key> = (north..=south)
                .flat_map(|j| (left..=right).map(move |i| [i, j]))
                .collect();
            keys.sort_by_key(ring);
            keys
        };
        for key in std::iter::once(center)
            .chain((z - 1..=z + 1).flat_map(|j| (x - 1..=x + 1).map(move |i| [i, j])))
            .chain(outward(area))
            .chain(ahead.map(outward).into_iter().flatten())
        {
            if edge.contains(&key[0]) && edge.contains(&key[1]) && !wanted.contains(&key) {
                wanted.push(key);
            }
        }
        // Retain the full second ring even when not requested.
        let side = self.side;
        self.retain(|key| {
            pins.contains(key)
                || ring(key) <= 2
                || area.holds(side, *key)
                || ahead.is_some_and(|a| a.holds(side, *key))
        });
        self.pins = pins.into_iter().collect();
        self.focus = Some(at);
        self.schedule()
    }

    fn retain(&mut self, keep: impl Fn(&Key) -> bool) {
        let residents = &mut self.window.residents;
        let n = residents.len();
        residents.retain(|key, _| keep(key));
        self.evicted += (n - residents.len()) as u64;
    }

    fn show(&mut self, area: Area) {
        let side = self.side;
        let shown = self.window.residents.keys().copied();
        self.window.shown = Some(shown.filter(|&key| area.holds(side, key)).collect());
    }

    fn missing(&self) -> impl Iterator<Item = Key> + '_ {
        self.wanted
            .iter()
            .copied()
            .filter(|key| !self.window.residents.contains_key(key))
    }

    fn schedule(&mut self) -> Result<(), String> {
        if self.worker.pending.is_none() {
            let next = self.missing().next();
            if let Some(key) = next {
                self.worker.request(key, self.revision)?;
            }
        }
        Ok(())
    }

    fn pump(
        &mut self,
        renderer: Option<&Renderer>,
        region_bytes: Option<&mut u64>,
    ) -> Result<(), String> {
        self.schedule()?;
        if let Some((key, revision, (layout, result))) = self.worker.take()? {
            if layout != self.layout || revision != self.revision || !self.wanted.contains(&key) {
                self.discarded += 1;
            } else {
                let (chunk, meshes) = result?;
                let clear = clearance(&self.worker, &self.baked);
                let props = chunk.props(&clear, &self.worker);
                let (pages, dressing) = if let Some(renderer) = renderer {
                    let (pages, upload) = renderer.region_pages(
                        meshes.expect("worker stages graphics for a rendering stream"),
                    )?;
                    let dressing = renderer.dressing_page(&props)?;
                    if let Some(bytes) = region_bytes {
                        *bytes +=
                            upload.geometry_bytes() + dressing.as_ref().map_or(0, Page::bytes);
                    }
                    self.window.upload = upload;
                    (pages, dressing)
                } else {
                    (Vec::new(), None)
                };
                self.window.residents.insert(
                    key,
                    Resident {
                        chunk,
                        pages,
                        props,
                        dressing,
                    },
                );
                self.published += 1;
            }
            self.schedule()?;
        }
        Ok(())
    }

    fn grid(&self, at: DVec2) -> Result<(Key, &Lattice), String> {
        let key = self.key(at)?;
        let resident = self
            .window
            .residents
            .get(&key)
            .ok_or_else(|| format!("region {key:?} not resident"))?;
        Ok((key, &resident.chunk.grid))
    }

    /// Each resident region's grid with the square of metre points it
    /// owns: its first point and side, halo excluded.
    #[cfg(any(feature = "viewer", test))]
    pub(crate) fn owned_grids(&self) -> impl Iterator<Item = (DVec2, usize, &Lattice)> {
        self.window
            .residents
            .iter()
            .map(|(&key, resident)| (start(self.side, key), SIDE as usize, &resident.chunk.grid))
    }

    /// The river's peak discharge in litres a second over the vertices
    /// owned by resident regions, halo excluded.
    #[cfg(feature = "viewer")]
    pub(crate) fn river_lps(&self) -> f64 {
        self.window
            .residents
            .iter()
            .flat_map(|(&key, resident)| {
                let origin = start(self.side, key);
                (0..SIDE * SIDE).filter_map(move |i| {
                    let p = origin + DVec2::new(f64::from(i % SIDE), f64::from(i / SIDE));
                    let water = resident.chunk.grid.sample(p).1?;
                    (water.depth > 0.).then_some(f64::from(water.discharge_lps))
                })
            })
            .fold(0., f64::max)
    }

    /// The seat a barrier piece would take on the loaded land. None where
    /// some of the ground under it is not loaded.
    #[cfg(feature = "viewer")]
    pub(crate) fn seat(&self, site: &crate::Site) -> Option<crate::barrier::seat::Seat> {
        let height = |p| {
            let (_, grid) = self.grid(p)?;
            Ok(grid.height(p))
        };
        crate::barrier::seat::Seat::on(site, height).ok()?
    }

    /// A line `lift` metres above the resident ground, split at every grid
    /// line and diagonal like a native ribbon's paint. A point over a page
    /// that is not resident has no height: callers draw only the runs that
    /// have one and never guess the rest.
    #[cfg(any(feature = "viewer", test))]
    pub(crate) fn ground_line(&self, line: &[DVec2], lift: f64) -> Vec<(DVec2, Option<f64>)> {
        use glam::Vec3Swizzles;
        let height = |p: DVec2| Ok(self.grid(p).map_or(f64::NAN, |(_, g)| g.height(p)));
        let knots: Vec<_> = line
            .iter()
            .map(|&p| glam::DVec3::new(p.x, lift + height(p).unwrap_or(f64::NAN), p.y))
            .collect();
        if knots.is_empty() {
            return Vec::new();
        }
        // An over-long line has no overlay rather than a partial one.
        crate::terrain::Field::profile_with(knots, lift, self.side / 2, height)
            .unwrap_or_default()
            .into_iter()
            .map(|v| (v.xz(), v.y.is_finite().then_some(v.y)))
            .collect()
    }

    fn settled(&self) -> bool {
        self.worker.pending.is_none() && self.missing().next().is_none()
    }

    fn request_live(
        &mut self,
        action: Action,
    ) -> Result<std::sync::mpsc::Receiver<worker::LiveResult>, String> {
        if !self.navigation_enabled {
            return Err("live edits require --regions --navigation".into());
        }
        if !action.aims() {
            self.await_look()?;
        }
        self.begin_for(&action)?;
        let requested = action.clone();
        let pending = match action {
            Action::OrderWork { .. } => {
                let mut prepared = self.prepared.clone();
                if let Some(p) = &mut prepared {
                    p.hired = Some(Box::new(self.everyone()));
                }
                self.worker.live(self.revision, action, prepared.as_ref())
            }
            Action::Supply { plan } => {
                let request =
                    physical::Request::Supply(plan, Box::new(self.slot.again()?), self.folk()?);
                self.worker.start(self.revision, request)
            }
            edit => (self.worker).live(self.revision, edit, self.prepared.as_ref()),
        }?;
        self.requested = Some(requested);
        Ok(pending)
    }

    /// Take over what came of a live request. Whoever an edit left without
    /// their house, or gave one, goes to their place at once.
    fn apply_live(&mut self, answer: worker::LiveResult) -> Result<Option<Reply<'static>>, String> {
        let layout = self.layout;
        let reply = self.publish(answer);
        if self.layout != layout {
            self.send_strays();
        }
        reply
    }

    /// The delivery gave somebody a job, by an order of the player or a rule.
    fn job_given(&mut self, order: &Action) {
        if let Some((who, job, instead_of)) = order.job() {
            self.people.job_given(who, job, instead_of);
            self.edits.iter_mut().for_each(|(_, m)| m.forget_work());
        }
    }

    /// Both the CLI barrier and viewer poll publish a complete snapshot. None
    /// if the delivery itself is all there is to tell.
    fn publish(&mut self, answer: worker::LiveResult) -> Result<Option<Reply<'static>>, String> {
        let mut action = self.requested.take().expect("a live request");
        Ok(Some(match answer? {
            physical::Update::Delivery(p) => {
                self.begin(p);
                return Ok(None);
            }
            physical::Update::Duty(p, duty) => {
                self.prepared = Some(p);
                self.ordered(&action);
                let Action::Duty { resident, .. } = action else {
                    unreachable!("the answer to a duty order")
                };
                Reply::Duty {
                    name: self.name(&resident).expect("a carrier").into(),
                    resident,
                    duty,
                }
            }
            physical::Update::Send(p, sent) => {
                self.prepared = Some(p);
                self.ordered(&action);
                let Action::Send { resident, .. } = action else {
                    unreachable!("the answer to a send order")
                };
                Reply::Send {
                    name: self.name(&resident).expect("a carrier").into(),
                    resident,
                    sent,
                }
            }
            physical::Update::Employed(p, employed) => {
                self.prepared = Some(p);
                self.ordered(&action);
                self.job_given(&action);
                let Action::Employ { resident, .. } = action else {
                    unreachable!("the answer to an order about work")
                };
                Reply::Employed {
                    name: self.name(&resident).expect("somebody here").into(),
                    resident,
                    employed,
                }
            }
            physical::Update::Ordered(p, taken) => {
                self.prepared = Some(p);
                action.settle(&taken);
                self.ordered(&action);
                Reply::WorkOrdered(taken)
            }
            physical::Update::Cancelled(p) => {
                self.prepared = Some(p);
                self.ordered(&action);
                let Action::CancelWork { order } = action else {
                    unreachable!("the answer to a cancelled order")
                };
                Reply::WorkCancelled { order }
            }
            physical::Update::OrderedGood(p) => {
                self.prepared = Some(p);
                self.ordered(&action);
                return Ok(None);
            }
            physical::Update::Held(p) | physical::Update::Moved(p) => {
                self.prepared = Some(p);
                return Ok(None);
            }
            physical::Update::Staffed(p, hired) => {
                self.prepared = Some(p);
                if !hired.is_empty() {
                    self.edits.iter_mut().for_each(|(_, m)| m.forget_work());
                }
                for (who, job) in hired {
                    self.people.employ(&who, job);
                }
                return Ok(None);
            }
            physical::Update::Strike(p, order) => {
                self.prepared = Some(p);
                self.ordered(&action);
                let Action::Strike { resident, .. } = action else {
                    unreachable!("the answer to an order to strike")
                };
                Reply::Strike {
                    name: self.name(&resident).expect("somebody here").into(),
                    resident,
                    order,
                }
            }
            physical::Update::TakeLoad(p, taking) => {
                self.prepared = Some(p);
                self.ordered(&action);
                let Action::TakeLoad { resident, .. } = action else {
                    unreachable!("the answer to an order to take up a load")
                };
                Reply::TakeLoad {
                    name: self.name(&resident).expect("somebody here").into(),
                    resident,
                    taking,
                }
            }
            physical::Update::Group(p, given) => {
                let before = self.group_numbers();
                self.prepared = Some(p);
                self.ordered(&action);
                let Action::Group { people, .. } = action else {
                    unreachable!("the answer to a group order")
                };
                self.regrouped(&before, &people);
                Reply::Group(given)
            }
            physical::Update::GroupPreview(p) => Reply::GroupPreview(p),
            physical::Update::Put(mut p, at) => {
                let Action::PutPerson { kind, .. } = action else {
                    unreachable!("the answer to putting somebody down")
                };
                let Trial::Traffic(t) = &mut p.trial else {
                    unreachable!("a trial with people")
                };
                let spot = at.spot().expect("out on the ground").to_array();
                let resident = self.people.put(kind, at, self.source.0.seed);
                t.introduce(resident.clone());
                let at = spot;
                self.prepared = Some(p);
                self.ordered(&action);
                Reply::PersonPut {
                    name: self.name(&resident).expect("just put").into(),
                    resident,
                    kind,
                    at,
                }
            }
            physical::Update::Preview(p) => Reply::SitePreview(p),
            physical::Update::RoadPreview {
                points,
                width,
                deck,
                crossing,
                refusal,
            } => Reply::RoadPreview {
                points,
                width,
                deck,
                crossing,
                refusal,
            },
            physical::Update::WidthPreview { id, width, refusal } => {
                Reply::RoadWidthPreview { id, width, refusal }
            }
            physical::Update::WallPreview(p) => Reply::WallPreview(p),
            physical::Update::SendPreview(p) => Reply::SendPreview(p),
            physical::Update::PutPreview(p) => Reply::PutPreview(p),
            physical::Update::Undone {
                id,
                navigation,
                prepared,
                dirty,
                removed,
                rebuilt,
                remaining,
            } => {
                self.commit(navigation, prepared, action, &rebuilt);
                self.retain(|key| !dirty.contains(key));
                self.layout += 1;
                Reply::LayoutUndone {
                    id,
                    removed,
                    remaining,
                }
            }
            physical::Update::Site {
                navigation,
                prepared,
                id,
                change,
                rebuilt,
                plot_reach,
                dry,
            } => {
                use physical::SiteChange;
                let previous = self
                    .worker
                    .navigation
                    .as_ref()
                    .and_then(|n| n.paths.get(&id))
                    .map(|e| e.owner);
                // Replay the accepted plot, not a cursor position that
                // could snap somewhere else on different terrain.
                if let Action::PlaceSite {
                    center, door, turn, ..
                }
                | Action::MoveSite {
                    center, door, turn, ..
                } = &mut action
                    && let SiteChange::Place(_, _, stands) | SiteChange::Move(_, stands) = change
                {
                    let entry = &navigation.paths[&id];
                    *center = entry.center.to_array();
                    *door = Some(entry.side);
                    *turn = Some(stands);
                }
                let (key, reply) = match change {
                    SiteChange::Vacate => {
                        let previous =
                            &self.worker.navigation.as_ref().expect("live layout").paths[&id];
                        (
                            previous.owner,
                            Reply::SiteVacated {
                                id,
                                center: previous.center.to_array(),
                            },
                        )
                    }
                    SiteChange::Place(role, center, turn) => (
                        navigation.paths[&id].owner,
                        Reply::SitePlaced {
                            id,
                            role,
                            center,
                            turn,
                            dry,
                        },
                    ),
                    SiteChange::Connect(connected) => (
                        navigation.paths[&id].owner,
                        Reply::SiteConnected {
                            reaches: navigation.reaches(&id),
                            id,
                            connected,
                        },
                    ),
                    SiteChange::Move(center, turn) => (
                        navigation.paths[&id].owner,
                        Reply::SiteMoved {
                            id,
                            center,
                            turn,
                            dry,
                        },
                    ),
                    SiteChange::Refit {
                        door,
                        turn,
                        size,
                        shell,
                        wings_removed,
                    } => (
                        navigation.paths[&id].owner,
                        Reply::SiteRefitted(RefittedSite {
                            id,
                            door,
                            turn,
                            size,
                            shell,
                            production_changed: false,
                            dry,
                            wings_removed,
                        }),
                    ),
                };
                self.commit(navigation, prepared, action, &rebuilt);
                self.retain(|k| *k != key && Some(*k) != previous);
                // Region reach already pads for eaves; keep it conservative
                // for attachments projecting beyond a session building.
                self.window.plot = self.window.plot.max(2. * plot_reach);
                self.layout += 1;
                reply
            }
            physical::Update::Edit {
                navigation,
                prepared,
                report,
                change,
                dirty,
            } => {
                let gate = navigation.passages.contains_key(&report.id);
                if report.stranded.is_empty() {
                    self.commit(navigation, prepared, action, &[]);
                    if !dirty.is_empty() {
                        self.retain(|k| !dirty.contains(k));
                        self.layout += 1;
                    }
                }
                use physical::RoadChange;
                let id = report.id.clone();
                match change {
                    RoadChange::Added => Reply::Road(report),
                    RoadChange::Width(width) => Reply::RoadWidth { id, width },
                    RoadChange::Pinned(pinned) => Reply::RoadPinned { id, pinned },
                    RoadChange::Closure if gate => Reply::GateClosure(report),
                    RoadChange::Closure => Reply::RoadClosure(report),
                }
            }
            physical::Update::Plots {
                navigation,
                prepared,
                added,
                removed,
                broken,
                report,
                dirty,
                plot_reach,
            } => {
                // A break or a repair leaves the rest of it as it was.
                let rebuilt: Vec<_> = (added.iter().chain(&removed))
                    .filter(|_| broken.is_none())
                    .cloned()
                    .collect();
                self.commit(navigation, prepared, action, &rebuilt);
                self.retain(|key| !dirty.contains(key));
                self.window.plot = self.window.plot.max(2. * plot_reach);
                self.layout += 1;
                if let Some(broken) = &broken {
                    self.mend_broken(&report.id, broken);
                }
                match broken {
                    Some(b) if b.mended => Reply::Repaired(Repaired {
                        id: report.id,
                        part: b.part,
                        raised: b.dropped,
                        rerouted: report.rerouted,
                    }),
                    Some(b) => Reply::Broken(Broken {
                        id: report.id,
                        part: b.part,
                        dropped: b.dropped,
                        rerouted: report.rerouted,
                    }),
                    None => Reply::Plots { added, removed },
                }
            }
        }))
    }

    /// Publish a layout edit, or the undo of the last one, with what it
    /// made of the delivery. `rebuilt` names every building and piece that no
    /// longer stands or stands anew.
    fn commit(
        &mut self,
        navigation: std::sync::Arc<Navigation>,
        prepared: Option<physical::Prepared>,
        action: Action,
        rebuilt: &[String],
    ) {
        let seed = self.source.0.seed;
        let undo = matches!(action, Action::UndoLayout {});
        let housing = Self::housing(&navigation, seed);
        let before = self.worker.navigation.as_deref();
        let refitted: Vec<_> = (navigation.paths.iter())
            .filter(|(id, now)| {
                let was = before.and_then(|nav| nav.paths.get(*id));
                was.is_some_and(|was| was.role != now.role)
            })
            .map(|(id, now)| (id.as_str(), now.role))
            .collect();
        self.prepared = prepared;
        self.ordered(&action);
        let had = (self.prepared.is_none()).then(|| self.people.homes());
        let now = self.now().minutes();
        if undo {
            let (undone, moved) = self.edits.pop().expect("undo of a published layout");
            self.worker.undos -= 1;
            if let Some(id) = undone.closes() {
                let turned = self.turned.entry(id.clone()).or_default();
                turned.by.pop();
                turned.since = now;
            }
            let t = match self.prepared.as_ref().map(|p| &p.trial) {
                Some(Trial::Traffic(t)) => Some(t),
                _ => None,
            };
            let leisure = |id: &PersonId| {
                let seat = t.and_then(|t| Some(&t.agents[t.seat(id)?]));
                seat.is_none_or(|a| a.rests_indoors())
            };
            (self.people).undo(moved, &housing, &refitted, leisure, seed);
        } else {
            if let Some(id) = action.closes() {
                let turned = self.turned.entry(id.clone()).or_default();
                turned.by.push(self.giver.clone());
                turned.since = now;
            }
            let moved = self.people.edit(&housing, &refitted, seed);
            self.edits.push((action, moved));
            self.worker.undos = (self.worker.undos + 1).min(LAYOUT_HISTORY);
        }
        if let Some(had) = had {
            let before = self.worker.navigation.as_deref();
            let door = |site: &str| Some(before?.paths.get(site)?.line.0);
            self.people.turn_out(&had, door);
        }
        self.worker.navigation = Some(navigation);
        self.settle_in();
        self.rebuilt(rebuilt, self.edits.len() + usize::from(undo), undo);
        self.strike();
    }

    /// These people had one order: news of a group that stood down, or whose
    /// number another one has now, is old.
    fn regrouped(&mut self, before: &BTreeSet<u16>, people: &[PersonId]) {
        let now = self.group_numbers();
        self.parted.retain(|p| {
            before.contains(&p.group) == now.contains(&p.group) && !people.contains(&p.resident)
        });
    }

    fn group_numbers(&self) -> BTreeSet<u16> {
        let called = self.walked().into_iter().flat_map(|t| t.called());
        called.map(|(_, group, _)| group).collect()
    }

    /// Every group, also one that a delivery took everyone out of.
    pub(crate) fn groups(&self) -> Vec<traffic::group::Group> {
        let mut groups = self.walked().map_or_else(Vec::new, |t| t.groups());
        for parted in &self.parted {
            let at = groups.binary_search_by_key(&parted.group, |g| g.group);
            let at = at.unwrap_or_else(|at| {
                let group = traffic::group::Group {
                    group: parted.group,
                    people: Vec::new(),
                    parted: Vec::new(),
                };
                groups.insert(at, group);
                at
            });
            groups[at].parted.push(parted.clone());
        }
        groups
    }

    /// Note who is in a group now and not in the trial after this one: their
    /// seat was in the delivery that ends.
    fn part(&mut self, next: Option<&traffic::Traffic>) {
        let stay: BTreeSet<_> = (next.into_iter().flat_map(|t| t.called()))
            .map(|(who, ..)| who)
            .collect();
        let begins = next.is_some_and(|t| !t.crews().is_empty());
        let gone: Vec<_> = (self.walked().into_iter().flat_map(|t| t.called()))
            .filter(|(who, ..)| !stay.contains(who))
            .map(|(who, group, site)| traffic::group::Parted {
                group,
                resident: who.clone(),
                site: site.map(Into::into),
                next: begins,
            })
            .collect();
        self.parted
            .retain(|old| !gone.iter().any(|new| new.resident == old.resident));
        self.parted.extend(gone);
    }

    /// Note a command the delivery took, on the tick it took it.
    fn ordered(&mut self, action: &Action) {
        if self.derives {
            return;
        }
        match (self.trial_tick(), &mut self.played) {
            (Some(tick), Some(played)) => played.order(tick, action.clone(), self.giver.clone()),
            _ => self.played = None,
        }
    }

    fn begin(&mut self, mut prepared: physical::Prepared) {
        match &prepared.hired {
            // They went on since it was asked for, and it has them back there.
            Some(people) => self.people.note_as_in(people),
            None => self.people = self.everyone(),
        }
        if let Trial::Traffic(t) = &prepared.trial {
            self.part(Some(t));
        }
        self.played = Some(Default::default());
        self.untold = false;
        if let Some(people) = prepared.hired.take() {
            self.people = *people;
        }
        if let Trial::Traffic(t) = &prepared.trial {
            // With no crews, everyone keeps the work they had.
            if t.supply.is_some() && !t.crews().is_empty() {
                self.edits.iter_mut().for_each(|(_, m)| m.forget_work());
            }
            self.slot.opened(t);
        }
        self.harm.restart();
        self.prepared = Some(prepared);
        self.gather(true);
    }

    /// Load by another rule from the next tick on, or from the start of the
    /// next delivery. The one way a session's rule changes.
    pub(crate) fn apply_rule(&mut self, rule: traffic::Dispatcher) -> crate::Rule {
        let now = self.trial_tick();
        if self.slot.apply(rule, now) {
            self.rule_changed();
        }
        self.rule()
    }

    fn rule_changed(&mut self) {
        if let Some(Trial::Traffic(t)) = self.prepared.as_mut().map(|p| &mut p.trial) {
            t.rule_changed();
        }
    }

    /// The scripts of a loaded save that were refused, until another rule is
    /// applied.
    #[cfg(feature = "viewer")]
    pub(crate) fn rules_unfit(&self) -> &[crate::script::Unfit] {
        self.slot.unfit()
    }

    /// The last script that failed, until another rule is applied or a
    /// delivery starts.
    #[cfg(feature = "viewer")]
    pub(crate) fn rule_failed(&self) -> Option<&crate::script::Failed> {
        self.slot.failed()
    }

    /// The last orders of the running script that were refused.
    #[cfg(feature = "viewer")]
    pub(crate) fn order_refused(&self) -> Option<&crate::script::Refused> {
        self.slot.refused()
    }

    /// What there is to try a script on before it is applied.
    pub(crate) fn tryout(&self) -> Option<traffic::Tryout> {
        Some(traffic::Tryout {
            traffic: Box::new(self.walked()?.clone()),
            people: self.people.clone(),
            book: self.sightings.book.clone(),
            navigation: self.worker.navigation.clone()?,
            side: self.side,
        })
    }

    /// The rule in force, with the text it was applied from.
    pub(crate) fn rule(&self) -> crate::Rule {
        let mut rule = self.slot.rule();
        rule.tick = rule.tick.filter(|_| self.prepared.is_some());
        rule
    }

    /// New land under the package as one session edit. The edited source is
    /// baked and this session's edits replayed on it before anything here
    /// changes, so a refusal leaves the session exactly as it was.
    fn terrain(
        &mut self,
        relief: crate::Relief,
        hydrology: crate::Hydrology,
        renderer: Option<&Renderer>,
    ) -> Result<(), String> {
        let land = self.bake_land(relief, hydrology)?()?;
        *self = self.on_land(land, renderer)?;
        Ok(())
    }

    /// The land a terrain edit can replace: a river package's relief and
    /// water, when this session routes on it.
    #[cfg(feature = "viewer")]
    pub(crate) fn editable_land(&self) -> Option<(crate::Relief, crate::Hydrology)> {
        self.land.filter(|_| self.navigation_enabled)
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn crossing_fallback(&self) -> Option<crate::Siting> {
        self.source.0.crossing?;
        let nav = self.worker.navigation().ok()?;
        if nav
            .roads()
            .any(|(id, road)| id == crate::generate::BRIDGE && road.decked())
        {
            None
        } else if nav.bench.is_some() {
            Some(crate::Siting::Riverside)
        } else {
            Some(crate::Siting::Pass)
        }
    }

    /// The bake of new land under this package's source, for any thread.
    pub(crate) fn bake_land(
        &self,
        relief: crate::Relief,
        hydrology: crate::Hydrology,
    ) -> Result<impl FnOnce() -> Result<Land, String> + Send + 'static, String> {
        if !self.navigation_enabled {
            return Err("terrain requires --regions --navigation".into());
        }
        if self.land.is_none() {
            return Err("terrain requires a river package with resident relief".into());
        }
        let (mut recipe, mut scene) = self.source.clone();
        // A new landscape needs its own banks, not a deck pinned to the
        // old river. Other terrain edits still keep the built town.
        if recipe.crossing.is_some() && self.land.is_some_and(|(r, _)| r.seed != relief.seed) {
            recipe.seed = relief.seed;
        }
        // The level parcels cut into the old land are cut into the new.
        let bench = match scene.first() {
            Some(&crate::Command::Terrain { bench, .. }) => bench,
            _ => None,
        };
        scene.retain(|layer| !matches!(layer, crate::Command::Terrain { .. }));
        let land = crate::Command::Terrain {
            relief,
            hydrology,
            bench,
        };
        scene.insert(0, land);
        Ok(move || Land::bake(recipe, &scene, true))
    }

    /// This session on baked land: its view and clock kept, its trial
    /// ended, and its edits taken again in order, the way the session
    /// finishes any edit. Fails if any edit no longer fits, or while somebody
    /// has a load in hand, which would end with the trial.
    pub(crate) fn on_land<S: saves::Retake>(
        &self,
        land: Land,
        renderer: Option<&Renderer>,
    ) -> Result<S, String> {
        self.hands_free()?;
        let mut next = Self::open(&land.0.0.join("regions.sqlite"), renderer)?;
        next.navigation_enabled = true;
        if let Some(at) = self.focus {
            let pins = self.pins.iter().copied().collect();
            next.focus(at, pins, Area::around(at, [DVec2::ZERO; 2]), None)?;
        }
        next.environment = self.environment;
        // Its time goes on. What was seen was seen on other land.
        next.sightings = self.sightings.elsewhere();
        next.saves.clone_from(&self.saves);
        next.slot = self.slot.again()?;
        // What the package file saved, then what this session did.
        next.persisted = self.persisted.clone();
        for changes in self.persisted.chunks(308) {
            let (revision, _) = next
                .worker
                .save(changes.to_vec(), None)
                .map_err(|e| format!("a saved change no longer fits: {e}"))?;
            next.revision = revision;
        }
        let mut next = S::over(next);
        saves::retake(&mut next, self.edits.iter().map(|(edit, _)| edit))?;
        // The same valley on other ground keeps its people.
        let cache = next.as_mut();
        if cache.source.0.seed == self.source.0.seed {
            cache.populate(self.everyone(), self.edits.clone())?;
            cache.turned = self.turned.clone();
            if let Some(rest) = cache.after_delivery() {
                next.take(rest)?;
            }
        }
        // From here saves would go to a temporary package, not the file.
        next.as_mut().scratch = Some(land.0);
        Ok(next)
    }

    fn start_trial(&mut self, request: physical::Request) -> Result<Reply<'_>, String> {
        let prepared = self.worker.prepare(self.revision, request)?;
        self.begin(prepared);
        Ok(Reply::trial(self.trial().expect("just begun")))
    }

    fn traffic(&mut self) -> Result<&mut traffic::Traffic, String> {
        match self.prepared.as_mut().map(|p| &mut p.trial) {
            Some(Trial::Traffic(t)) => Ok(t),
            _ => Err("start a traffic trial first".into()),
        }
    }

    fn supply_trial(&mut self) -> Result<&mut traffic::Traffic, String> {
        self.traffic()
            .ok()
            .filter(|t| !t.crews().is_empty())
            .ok_or_else(|| "start a supply trial first".into())
    }

    fn execute(
        &mut self,
        action: Action,
        renderer: Option<&mut Renderer>,
    ) -> Result<Reply<'_>, String> {
        let inspect = matches!(action, Action::Inspect {});
        // Light changes nothing about a way, and play waits as long as it may.
        if !matches!(
            action,
            Action::Step { .. }
                | Action::SetTime { .. }
                | Action::SetDayLength { .. }
                | Action::Hold { .. }
        ) {
            self.follow_out(None)?;
        }
        match action {
            Action::Focus { at, pins } => {
                if pins.len() > 4 {
                    return Err("at most four actor pins".into());
                }
                let at = at.into();
                self.focus(
                    at,
                    self.pin_keys(pins)?,
                    Area::around(at, [DVec2::ZERO; 2]),
                    None,
                )?;
            }
            Action::Pump {} => self.pump(renderer.as_deref(), None)?,
            Action::Settle {} => {
                if self.focus.is_none() {
                    return Err("choose a focus first".into());
                }
                while !self.settled() {
                    self.worker.stage(None)?;
                    self.pump(renderer.as_deref(), None)?;
                }
            }
            Action::Inspect {} => {}
            Action::Follow { .. }
            | Action::StandClear { .. }
            | Action::Disperse {}
            | Action::Staff {} => {
                return Err("nobody can order this".into());
            }
            Action::Forecast(request) => {
                if !self.navigation_enabled {
                    return Err("forecast requires --regions --navigation".into());
                }
                let prepared = self
                    .worker
                    .prepare(self.revision, physical::Request::Solo(request))?;
                let Trial::Solo(motion) = prepared.trial else {
                    unreachable!()
                };
                return Ok(Reply::Forecast(Box::new(motion.into_forecast())));
            }
            Action::Travel(request) => {
                if !self.navigation_enabled {
                    return Err("travel requires --regions --navigation".into());
                }
                self.hands_free()?;
                let prepared = self
                    .worker
                    .prepare(self.revision, physical::Request::Solo(request))?;
                self.people = self.everyone();
                self.played = None;
                self.prepared = Some(prepared);
                self.gather(false);
                return Ok(Reply::trial(self.trial().expect("just begun")));
            }
            Action::PlaceSite { .. }
            | Action::PreviewSite { .. }
            | Action::PreviewRoad { .. }
            | Action::PreviewWall { .. }
            | Action::UndoLayout {}
            | Action::RefitSite(_)
            | Action::VacateSite { .. }
            | Action::MoveSite { .. }
            | Action::Road { .. }
            | Action::RoadWidth { .. }
            | Action::PreviewRoadWidth { .. }
            | Action::PinRoad { .. }
            | Action::ConnectSite { .. }
            | Action::RoadClosure { .. }
            | Action::GateClosure { .. }
            | Action::Wall { .. }
            | Action::FitOpening { .. }
            | Action::RemoveBarrier { .. }
            | Action::Break { .. }
            | Action::Repair { .. }
            | Action::Duty { .. }
            | Action::Employ { .. }
            | Action::Send { .. }
            | Action::Strike { .. }
            | Action::TakeLoad { .. }
            | Action::OrderGood { .. }
            | Action::Group { .. }
            | Action::PreviewGroup { .. }
            | Action::PutPerson { .. }
            | Action::OrderWork { .. }
            | Action::CancelWork { .. }
            | Action::PreviewPut { .. }
            | Action::PreviewSend { .. } => {
                let answer = loop {
                    let answer = self.request_live(action.clone())?.recv();
                    let answer = answer.map_err(|e| e.to_string()).flatten();
                    // Nobody here moves the aim on, so it is asked again.
                    if !answer.as_ref().is_err_and(|e| e == GAVE_WAY) {
                        break answer;
                    }
                };
                return Ok(match self.apply_live(answer)? {
                    Some(reply) => reply,
                    None => Reply::trial(self.trial().expect("a delivery")),
                });
            }
            Action::Traffic { flows } => {
                if !self.navigation_enabled {
                    return Err("traffic requires --regions --navigation".into());
                }
                self.hands_free()?;
                return self.start_trial(physical::Request::Traffic(flows));
            }
            Action::StartWork {} => {
                if !self.navigation_enabled {
                    return Err("start_work requires --regions --navigation".into());
                }
                let plan = self.work()?;
                return self.execute(Action::Supply { plan }, renderer);
            }
            Action::Supply { plan } => {
                if !self.navigation_enabled {
                    return Err("supply requires --regions --navigation".into());
                }
                let slot = self.slot.again()?;
                let request = physical::Request::Supply(plan, Box::new(slot), self.folk()?);
                return self.start_trial(request);
            }
            Action::RemovePerson { resident } => {
                self.people.can_leave(&resident)?;
                let t = self.traffic()?;
                let seat = (t.seat(&resident)).ok_or("start a supply trial first")?;
                if let Some(why) = t.keeps_load(seat) {
                    return Err(why);
                }
                t.take_away(seat);
                t.hold_all(
                    |target| matches!(target, crate::harm::Target::Person(p) if *p == resident),
                );
                let nobody = t.agents.is_empty();
                let name = self.name(&resident).expect("somebody here").into();
                self.people.remove(&resident);
                self.forget();
                if nobody {
                    // Only the time of day goes on, as before the first.
                    (self.prepared, self.played) = (None, None);
                    self.gather(false);
                } else {
                    let resident = resident.clone();
                    self.ordered(&Action::RemovePerson { resident });
                }
                return Ok(Reply::PersonRemoved { resident, name });
            }
            Action::Restock { stock } => {
                if !self.navigation_enabled {
                    return Err("restock requires --regions --navigation".into());
                }
                let kept = (self.roles().into_iter())
                    .any(|(id, role)| id == stock.site && role.entry().keeps.contains(&stock.good));
                self.supply_trial()?.restock(stock.clone(), kept)?;
                self.ordered(&Action::Restock { stock });
                return Ok(Reply::Traffic(self.traffic()?));
            }
            Action::Reorder { request, units } => {
                if !self.navigation_enabled {
                    return Err("reorder requires --regions --navigation".into());
                }
                self.supply_trial()?.reorder(request, units)?;
                self.ordered(&Action::Reorder { request, units });
                return Ok(Reply::Traffic(self.traffic()?));
            }
            Action::SetNeed {
                site,
                good,
                schedule,
            } => {
                if !self.navigation_enabled {
                    return Err("set_need requires --regions --navigation".into());
                }
                self.supply_trial()?;
                let Some(Trial::Traffic(t)) = self.prepared.as_mut().map(|p| &mut p.trial) else {
                    unreachable!("a supply trial")
                };
                let nav = self.worker.navigation()?;
                t.set_need(&site, &good, schedule, &|id| nav.houses(id))?;
                self.ordered(&Action::SetNeed {
                    site,
                    good,
                    schedule,
                });
                return Ok(Reply::Traffic(self.traffic()?));
            }
            Action::SupplyPlan {} => {
                if !self.navigation_enabled {
                    return Err("supply_plan requires --regions --navigation".into());
                }
                return Ok(Reply::SupplyPlan {
                    plan: self.supply_trial()?.supply_plan()?,
                });
            }
            Action::CustodyTrace { since, limit } => {
                if !self.navigation_enabled {
                    return Err("custody trace unsupported outside a resident session".into());
                }
                return self.custody(since, limit).map(Reply::CustodyTrace);
            }
            Action::Step { ticks } | Action::StepCensus { ticks } => {
                crate::check_step_ticks(ticks)?;
                let compact = matches!(action, Action::StepCensus { .. });
                let traffic = matches!(self.trial(), Some(Trial::Traffic(_)));
                if compact && !traffic {
                    return Err("start a traffic trial first".into());
                }
                self.pass(ticks)?;
                return Ok(match self.trial() {
                    None => Reply::Applied,
                    Some(Trial::Traffic(t)) if compact => Reply::Census {
                        trial: Some(t.census()),
                        people: None,
                    },
                    Some(trial) => Reply::trial(trial),
                });
            }
            Action::Convoy { lane, action } => {
                self.traffic()?.control(None, lane, action.clone())?;
                self.ordered(&Action::Convoy { lane, action });
                return Ok(Reply::Traffic(self.traffic()?));
            }
            Action::Groups {} => {
                return Ok(Reply::Groups {
                    groups: self.groups(),
                });
            }
            Action::Census {} => {
                if !self.navigation_enabled {
                    return Err("census requires --regions --navigation".into());
                }
                return Ok(Reply::Census {
                    people: Some(self.listing()?),
                    trial: self.traffic().ok().map(|t| t.census()),
                });
            }
            Action::Resident { id } => {
                if !self.navigation_enabled {
                    return Err("resident requires --regions --navigation".into());
                }
                let person = self.person(&id)?;
                let job = match self.traffic() {
                    Ok(t) => t.seat(&id).map(|seat| t.resident(seat)).transpose()?,
                    Err(_) => None,
                };
                return Ok(Reply::Resident { person, job });
            }
            Action::Sightings { person, at } => {
                if !self.navigation_enabled {
                    return Err("sightings requires --regions --navigation".into());
                }
                return self.told(person.as_ref(), at).map(Reply::Sightings);
            }
            Action::LaneDistance {} => {
                let t = self
                    .traffic()
                    .map_err(|_| "lane_distance requires a resident traffic trial")?;
                return t.lane_distance().map(Reply::LaneDistance);
            }
            Action::SetTime { minute } => {
                self.environment.set_minute(minute)?;
                return Ok(Reply::Applied);
            }
            Action::SetDayLength { minutes } => {
                self.environment.set_day_length(minutes)?;
                return Ok(Reply::Applied);
            }
            Action::Hold { quantity, value } => {
                self.environment.hold(quantity, value)?;
                return Ok(Reply::Applied);
            }
            Action::ApplyScript { script } => {
                if !self.navigation_enabled {
                    return Err("apply_script requires --regions --navigation".into());
                }
                let rule = script.admit(self.tryout())?;
                return Ok(Reply::ScriptApplied(self.apply_rule(rule)));
            }
            Action::SaveSlot { slot } => return self.save_slot(&slot).map(Reply::SlotSaved),
            Action::LoadSlot { slot } => {
                let load = self.load_slot::<Self>(&slot, renderer.is_some())?;
                let (mut next, report) = load()?;
                if let Some(renderer) = renderer {
                    next.lay_base(renderer)?;
                }
                *self = next;
                return Ok(Reply::SlotLoaded(report));
            }
            Action::Terrain { relief, hydrology } => {
                self.terrain(relief, hydrology, renderer.as_deref())?;
                return Ok(Reply::Applied);
            }
            Action::ClearMotion {} => {
                if !self.navigation_enabled {
                    return Err("clear_motion requires --regions --navigation".into());
                }
                self.hands_free()?;
                if let Some(rest) = self.after_delivery() {
                    return self.execute(rest, renderer).map(|_| Reply::Applied);
                }
                self.let_stand()?;
                self.part(None);
                self.people = self.everyone();
                self.prepared = None;
                self.played = None;
                // Whatever a rule still answers is about a delivery that is over.
                (self.awaited, self.untold) = (None, false);
                self.gather(false);
                return Ok(Reply::Applied);
            }
            Action::Probe { query } => {
                if !self.navigation_enabled {
                    return Err("probe requires --regions --navigation".into());
                }
                self.worker.submit(self.revision, query)?;
                return Ok(Reply::Probe {
                    revision: self.revision,
                    reading: self.worker.finish(self.revision)?,
                });
            }
            Action::Route { from, to } => {
                use crate::network::Routing;
                let nav = self.worker.navigation()?;
                if !self.navigation_enabled {
                    return Err("route requires --regions --navigation".into());
                }
                crate::validate_id(&from)?;
                crate::validate_id(&to)?;
                let via = nav.route(&from, &to)?;
                return Ok(Reply::Navigation(NavigationReply::Route { via }));
            }
            Action::Water { at } => {
                let at = at.into();
                let (owner, grid) = self.grid(at)?;
                return Ok(Reply::Water {
                    owner,
                    sample: grid.water_at(at),
                });
            }
            Action::Surface { at } => {
                let at = at.into();
                let (owner, grid) = self.grid(at)?;
                // Central differences read the halo without requiring a
                // neighbouring page, including at a pinned boundary.
                let gradient =
                    [DVec2::X, DVec2::Y].map(|d| (grid.height(at + d) - grid.height(at - d)) * 0.5);
                return Ok(Reply::Surface {
                    at,
                    owner,
                    elevation: grid.height(at),
                    gradient,
                });
            }
            Action::Save { changes } => {
                if self.scratch.is_some() {
                    return Err(
                        "save writes the opened package, and this session no longer runs on it"
                            .into(),
                    );
                }
                let edit = Action::Save {
                    changes: changes.clone(),
                };
                let active = self
                    .prepared
                    .as_ref()
                    .filter(|p| p.trial.busy())
                    .map(|p| p.owners.clone());
                self.await_look()?;
                let (revision, touched) = self.worker.save(changes, active)?;
                // Any layout edit ends a resident trial. Here the worker refuses
                // saves that overlap pages read by an active trial; disjoint saves
                // let it continue. Only a successful save clears a finished trial.
                if self.prepared.take_if(|p| !p.trial.busy()).is_some() {
                    self.played = None;
                    self.gather(false);
                }
                self.revision = revision;
                self.edits.push((edit, Moved::default()));
                self.retain(|key| !touched.contains(key));
                self.schedule()?;
            }
            Action::Capture {} => {
                let at = self.focus.ok_or("choose a focus first")?;
                if !self.settled() {
                    return Err("waiting for regions; pump or settle first".into());
                }
                let camera = Camera {
                    target: at.as_vec2().to_array(),
                    target_y: self.grid(at)?.1.height(at) as f32,
                    span: 24.,
                    tilt: Some(65.),
                    size: [480, 320],
                    ..Camera::default()
                }
                .resolve()?;
                let renderer = renderer.ok_or("capture requires --regions --render")?;
                let mut frame = Frame::default();
                frame.prepare(self.environment.sample());
                // A low sun can reach past the focus ring: load what can
                // shadow this lens before drawing exactly that.
                let area = Area::view(camera, &self.window, frame.light.direction);
                let pins = self.pins.iter().copied().collect();
                self.focus(at, pins, area, None)?;
                while !self.settled() {
                    self.worker.stage(None)?;
                    self.pump(Some(&*renderer), None)?;
                }
                self.show(area);
                let image = renderer.capture_scene(&self.window, camera, None, &frame)?;
                return Ok(Reply::Capture(Box::new(image)));
            }
        }
        let sites = inspect.then(|| {
            self.window
                .residents
                .values()
                .flat_map(|r| &r.chunk.sites)
                .map(|(id, site)| (id.clone(), site.plan.clone()))
                .collect()
        });
        Ok(Reply::Regions {
            side: self.side,
            revision: self.revision,
            focus: self.focus,
            pins: self.pins.clone(),
            pending: self.worker.pending.map(|(key, _)| key),
            missing: self.missing().collect(),
            ready: self.focus.is_some() && self.settled(),
            resident: self.window.residents.keys().copied().collect(),
            published: self.published,
            evicted: self.evicted,
            discarded: self.discarded,
            gpu_bytes: self.window.bytes(),
            sites,
        })
    }
}
