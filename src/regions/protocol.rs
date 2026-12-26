use super::{Forecast, Key, Probe, Reading, SlotReport, decode};
use crate::{
    Capture, Site, Trial,
    people::{Listed, PersonId},
    traffic,
};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

crate::state::state!(plain Action);

impl From<crate::script::ScriptOrder> for Action {
    fn from(order: crate::script::ScriptOrder) -> Self {
        use crate::script::ScriptOrder;
        match order {
            ScriptOrder::RoadClosure { id, action } => Self::RoadClosure { id, action },
            ScriptOrder::GateClosure { id, action } => Self::GateClosure { id, action },
            ScriptOrder::Reorder { request, units } => Self::Reorder { request, units },
            ScriptOrder::OrderGood { site, good, units } => Self::OrderGood { site, good, units },
            ScriptOrder::SetNeed {
                site,
                good,
                schedule,
            } => Self::SetNeed {
                site,
                good,
                schedule,
            },
            ScriptOrder::Duty { resident, on } => Self::Duty { resident, on },
            ScriptOrder::Employ {
                resident,
                site,
                makes,
                instead_of,
            } => Self::Employ {
                resident,
                site,
                makes,
                instead_of,
            },
            ScriptOrder::Send { resident, to } => Self::Send { resident, to },
            ScriptOrder::OrderWork {
                work,
                worker,
                takes,
                from,
            } => Self::OrderWork {
                work,
                worker,
                takes,
                from,
            },
            ScriptOrder::CancelWork { order } => Self::CancelWork { order },
            ScriptOrder::Strike { resident, target } => Self::Strike { resident, target },
            ScriptOrder::Group { people, order } => Self::Group { people, order },
            ScriptOrder::Mark {
                mark,
                set,
                people,
                sites,
            } => Self::Mark {
                mark,
                set,
                people,
                sites,
            },
            ScriptOrder::ShowLosses { since } => Self::ShowLosses { since: Some(since) },
        }
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Door { id: String, angle: f32 },
    Prop { id: String, removed: bool },
}

impl Change {
    pub(super) fn id(&self) -> &str {
        match self {
            Self::Door { id, .. } | Self::Prop { id, .. } => id,
        }
    }

    pub(super) fn apply(&self, site: &mut Site) -> Result<bool, String> {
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
    pub reserved: Option<[DVec2; 4]>,
    pub path: Vec<DVec2>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) foundation: Option<crate::geometry::Foundation>,
    pub loaded: Option<crate::Motion>,
    pub refusal: Option<String>,
    pub wings_removed: Vec<crate::Side>,
    pub bent: BTreeMap<String, Vec<DVec2>>,
    pub reaches: usize,
    pub goods: Option<GoodsAhead>,
}

pub(crate) const WORKER_STOPPED: &str = "the region worker stopped";
pub(crate) const STALE_READ: &str = "stale physical read";
pub(crate) const STALE_EDIT: &str = "stale layout edit";
pub(crate) const FORECAST_BUDGET: &str = "forecast exceeds page budget";
pub(crate) const GAVE_WAY: &str = "the aim gave way";
pub(crate) const NOTHING_TO_UNDO: &str = "Nothing to undo";

/// Whether `why` is a transient worker, revision, budget, or aim-yield failure
/// that must propagate rather than be treated as a domain refusal.
pub(crate) fn is_system_error(why: &str) -> bool {
    matches!(
        why,
        WORKER_STOPPED | STALE_READ | STALE_EDIT | FORECAST_BUDGET | GAVE_WAY
    )
}

pub(crate) const SHUT_BY: &str = "Shut off by ";

#[derive(Clone, Debug, Serialize)]
pub struct GoodsAhead {
    pub at: DVec2,
    pub goods: Vec<crate::traffic::Amount>,
    pub ways: Vec<Vec<glam::DVec3>>,
}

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

#[derive(Debug, Serialize)]
pub struct WallPreview {
    pub edit: WallEdit,
    pub refusal: Option<String>,
    pub doors: Vec<DoorPath>,
    pub roads: Vec<String>,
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
    /// Put a mark that assets/marks.json declares on people or on buildings,
    /// or take it off with `set: false`. All of them get it, or nothing
    /// changes. A rule reads marks and sets them by this same command.
    Mark {
        mark: String,
        set: bool,
        #[serde(default)]
        people: Vec<PersonId>,
        #[serde(default)]
        sites: Vec<String>,
    },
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
    /// Open the answer to what was lost since then for the player, or with no
    /// `since` close it: who fell, what broke and whether its repair is
    /// ordered, and which work stands still now. `since` is in minutes of the
    /// valley's time, as a script reads it from `event.time`. It goes on
    /// across deliveries, so a night that saw a new one is still a whole one.
    /// Requires --navigation.
    ShowLosses {
        since: Option<f64>,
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

pub(super) fn route_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    struct Id<'a>(#[serde(borrow)] std::borrow::Cow<'a, str>);
    let Id(id) = Id::deserialize(d)?;
    crate::validate_id(&id).map_err(serde::de::Error::custom)?;
    Ok(id.into_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveKind {
    Layout,
    Order,
    Aim,
}

impl Action {
    pub(crate) fn live(&self) -> Option<LiveKind> {
        match self {
            Self::PlaceSite { .. }
            | Self::RefitSite(_)
            | Self::VacateSite { .. }
            | Self::MoveSite { .. }
            | Self::ConnectSite { .. }
            | Self::UndoLayout {}
            | Self::Road { .. }
            | Self::RoadWidth { .. }
            | Self::PinRoad { .. }
            | Self::RoadClosure { .. }
            | Self::GateClosure { .. }
            | Self::Wall { .. }
            | Self::FitOpening { .. }
            | Self::RemoveBarrier { .. }
            | Self::Break { .. }
            | Self::Repair { .. } => Some(LiveKind::Layout),
            Self::OrderGood { .. }
            | Self::Duty { .. }
            | Self::Employ { .. }
            | Self::Send { .. }
            | Self::OrderWork { .. }
            | Self::CancelWork { .. }
            | Self::Strike { .. }
            | Self::TakeLoad { .. }
            | Self::Group { .. }
            | Self::PutPerson { .. } => Some(LiveKind::Order),
            Self::PreviewSite { .. }
            | Self::PreviewRoad { .. }
            | Self::PreviewRoadWidth { .. }
            | Self::PreviewWall { .. }
            | Self::PreviewSend { .. }
            | Self::PreviewGroup { .. }
            | Self::PreviewPut { .. } => Some(LiveKind::Aim),
            Self::Focus { .. }
            | Self::Pump {}
            | Self::Settle {}
            | Self::Inspect {}
            | Self::Surface { .. }
            | Self::Water { .. }
            | Self::Save { .. }
            | Self::Capture {}
            | Self::Forecast(_)
            | Self::Travel(_)
            | Self::Traffic { .. }
            | Self::StartWork {}
            | Self::Supply { .. }
            | Self::Restock { .. }
            | Self::Reorder { .. }
            | Self::SetNeed { .. }
            | Self::Groups {}
            | Self::Mark { .. }
            | Self::RemovePerson { .. }
            | Self::SupplyPlan {}
            | Self::CustodyTrace { .. }
            | Self::Convoy { .. }
            | Self::Sightings { .. }
            | Self::ShowLosses { .. }
            | Self::Census {}
            | Self::Resident { .. }
            | Self::LaneDistance {}
            | Self::StepCensus { .. }
            | Self::ClearMotion {}
            | Self::Terrain { .. }
            | Self::ApplyScript { .. }
            | Self::SaveSlot { .. }
            | Self::LoadSlot { .. }
            | Self::SetTime { .. }
            | Self::SetDayLength { .. }
            | Self::Hold { .. }
            | Self::Step { .. }
            | Self::Probe { .. }
            | Self::Route { .. } => None,
        }
    }

    pub(crate) fn aims(&self) -> bool {
        self.live() == Some(LiveKind::Aim)
    }

    /// Whether it changes the layout.
    pub(crate) fn edits(&self) -> bool {
        self.live() == Some(LiveKind::Layout)
    }

    pub(crate) fn logged(&self) -> bool {
        self.live() == Some(LiveKind::Order)
            || self.closes().is_some()
            || matches!(
                self,
                Self::Restock { .. }
                    | Self::Reorder { .. }
                    | Self::SetNeed { .. }
                    | Self::Convoy { .. }
                    | Self::RemovePerson { .. }
                    | Self::Mark { .. }
            )
    }

    pub(crate) fn seats(&self) -> bool {
        matches!(
            self,
            Self::Duty { .. }
                | Self::Send { .. }
                | Self::Strike { .. }
                | Self::Group { .. }
                | Self::Employ { .. }
                | Self::PutPerson { .. }
                | Self::PreviewSend { .. }
                | Self::PreviewGroup { .. }
        )
    }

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
        generator.subschema_for::<traffic::custody::Trace<Action>>();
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
    /// Every mark of the valley after a change.
    Marked(crate::marks::Marks),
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
    CustodyTrace(traffic::custody::Trace<'a, Action>),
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
    Losses(super::Losses),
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
    pub(super) fn trial(trial: &'a Trial) -> Self {
        match trial {
            Trial::Solo(m) => Self::Motion(m),
            Trial::Traffic(t) => Self::Traffic(t),
        }
    }
}
