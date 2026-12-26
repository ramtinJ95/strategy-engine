use crate::{
    Bench, CalmReach, Camera, CandidateEdit, CandidateRoute, Capture, ClosureAction, DeckPlan,
    Doorway, Earthwork, Fingerprint, Hit, Hydrology, Motion, Part, PickCamera, Plan, Pose,
    Quantity, RainSample, Recipe, Relief, Road, RoadClosure, Route, RoutePoint, Site, Snapshot,
    Support, TICK_HZ, Water, Weather, World, barrier, dressing, environment, in_bounds, journal,
    kit, network, render, terrain, traffic,
    traffic::{Flow, Traffic},
    world::{PlacedSite, about_road},
};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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

#[derive(Clone, Debug)]
pub(crate) enum Trial {
    Solo(Motion),
    Traffic(Traffic),
}

pub fn resident_only(query: &str) -> String {
    format!("{query} unsupported outside a resident session")
}

pub(crate) fn check_step_ticks(ticks: u32) -> Result<(), String> {
    if ticks > 3600 {
        return Err("step requires 0..3600 ticks".into());
    }
    Ok(())
}

impl Trial {
    pub(crate) fn check_destination_move(
        &self,
        id: &str,
        from: DVec2,
        to: DVec2,
    ) -> Result<(), String> {
        if from != to
            && let Self::Traffic(t) = self
            && t.destination_occupied(id)
        {
            return Err(format!("cannot move destination {id} until crews are home"));
        }
        Ok(())
    }

    pub(crate) fn tick(&self) -> u64 {
        match self {
            Self::Solo(m) => m.tick,
            Self::Traffic(t) => t.tick,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        match self {
            Self::Solo(m) => m.moving(),
            Self::Traffic(t) => t.busy(),
        }
    }

    pub(crate) fn passed(&self, before: u64, ticks: u32, refused: bool) -> u32 {
        match self {
            Self::Solo(_) if !refused => ticks,
            _ => (self.tick() - before) as u32,
        }
    }

    pub(crate) fn seconds(&self) -> f64 {
        self.tick() as f64 / f64::from(TICK_HZ)
    }

    pub(crate) fn advance(
        &mut self,
        ticks: u32,
        reply: StepReply,
        dispatcher: &mut traffic::Dispatcher,
    ) -> Result<Option<traffic::Census>, String> {
        match (self, reply) {
            (Self::Solo(_), StepReply::Census) => {
                return Err("start a traffic trial first".into());
            }
            (Self::Solo(m), StepReply::Trial) => {
                m.advance(ticks);
            }
            (Self::Traffic(t), reply) => {
                t.advance_using(ticks, dispatcher)?;
                if let StepReply::Census = reply {
                    return Ok(Some(t.census()));
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn reply(&self) -> Reply<'_> {
        match self {
            Self::Solo(m) => Reply::Motion(m),
            Self::Traffic(t) => Reply::Traffic(t),
        }
    }
}

#[derive(Default)]
pub struct Session {
    pub world: World,
    // Admission policy belongs to this session, not the plan or a trial.
    pub(crate) closed_road: Option<String>,
    pub(crate) trial: Option<Trial>,
    pub(crate) renderer: Option<render::Renderer>,
    #[cfg(any(feature = "viewer", test))]
    pub(crate) geometry: Option<render::Geometry>,
    pub(crate) recorder: Option<Box<journal::Recorder>>,
    pub(crate) dispatcher: traffic::Dispatcher,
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
    CustodyTrace(traffic::custody::Trace<'a, crate::regions::Action>),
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
        generator.subschema_for::<traffic::custody::Trace<crate::regions::Action>>();
        generator.subschema_for::<traffic::custody::Reassignment>();
        generator.subschema_for::<RoadClosure>();
        generator.root_schema_for::<Self>()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Effect {
    Start,
    Step(u32),
    Order(Option<&'static str>),
    Edit(Edit),
    Travel,
    PassThrough,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Edit {
    New,
    Import,
    Layer,
    ClearMotion,
}

impl Edit {
    fn drops_closure(self) -> bool {
        matches!(self, Self::New | Self::Import)
    }

    fn layered(self) -> bool {
        matches!(self, Self::Import | Self::Layer)
    }
}

impl Command {
    pub(crate) fn effect(&self) -> Effect {
        use Command::*;
        match self {
            Traffic { .. } | Supply { .. } => Effect::Start,
            Step { ticks } | StepCensus { ticks } => Effect::Step(*ticks),
            Convoy { .. } | Restock { .. } | Reorder { .. } => Effect::Order(None),
            TrackDistance {} => Effect::Order(Some("checkpoint does not support track_distance")),
            Reassign { .. } => Effect::Order(Some("checkpoint does not support reassign")),
            SetTime { .. } => Effect::Order(Some("checkpoint does not support set_time")),
            SetDayLength { .. } => {
                Effect::Order(Some("checkpoint does not support set_day_length"))
            }
            Hold { .. } => Effect::Order(Some("checkpoint does not support hold")),
            SetWeather { .. } => Effect::Order(Some("checkpoint does not support set_weather")),
            Generate { .. } | Reset {} => Effect::Edit(Edit::New),
            Map { .. } => Effect::Edit(Edit::Import),
            Vary { .. }
            | Relief { .. }
            | Hydrology { .. }
            | Paint { .. }
            | Terrain { .. }
            | MoveStairs { .. }
            | Road { .. }
            | NativeRoad { .. }
            | Wall { .. }
            | FitOpening { .. }
            | Break { .. }
            | Site { .. }
            | Remove { .. } => Effect::Edit(Edit::Layer),
            ClearMotion {} => Effect::Edit(Edit::ClearMotion),
            Travel { .. } => Effect::Travel,
            RoadClosure { .. }
            | GateClosure { .. }
            | Inspect {}
            | Route { .. }
            | CandidateRoute { .. }
            | CandidateImpact { .. }
            | Preview {}
            | Surface { .. }
            | Water { .. }
            | CalmReach { .. }
            | Sweep { .. }
            | Shelter { .. }
            | RainSample { .. }
            | Doorway { .. }
            | SupplyPlan {}
            | CustodyTrace { .. }
            | Census {}
            | LaneDistance {}
            | SurfaceDistance {}
            | Resident { .. }
            | Pose { .. }
            | Forecast { .. }
            | Capture { .. }
            | Pick { .. }
            | Fingerprint {} => Effect::PassThrough,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum StepReply {
    Trial,
    Census,
}

enum Made {
    Edit,
    Opening(String),
    Break(String, String, Vec<String>),
}

impl Session {
    pub(crate) fn prepare_frame(&self, frame: &mut render::Frame, camera: Camera, floor: f32) {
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

    pub(crate) fn step(&mut self, ticks: u32, reply: StepReply) -> Result<Reply<'_>, String> {
        let trial = self
            .trial
            .as_mut()
            .ok_or("start a travel or traffic trial first")?;
        // Count the accepted prefix even if production refuses the next
        // tick. Traffic commits its tick only after dispatch succeeds.
        let before = trial.tick();
        let result = trial.advance(ticks, reply, &mut self.dispatcher);
        let passed = trial.passed(before, ticks, result.is_err());
        self.world.environment.advance(passed);
        Ok(match result? {
            Some(census) => Reply::Census(census),
            None => trial.reply(),
        })
    }

    pub fn execute(&mut self, command: Command) -> Result<Reply<'_>, String> {
        if self.recorder.is_some() {
            return self.execute_recorded(command);
        }
        self.apply(command)
    }

    pub(crate) fn apply(&mut self, command: Command) -> Result<Reply<'_>, String> {
        let Effect::Edit(edit) = command.effect() else {
            return self.apply_edit(command);
        };
        let generated = matches!(command, Command::Generate { .. });
        let made = self.build(command, edit)?;
        self.settle(edit);
        Ok(match made {
            _ if generated => Reply::Generated { plan: &self.world },
            Made::Edit => Reply::Applied,
            Made::Opening(id) => Reply::Opening { id },
            Made::Break(id, part, dropped) => Reply::Broken { id, part, dropped },
        })
    }

    fn build(&mut self, command: Command, edit: Edit) -> Result<Made, String> {
        let made = |reply: Reply| match reply {
            Reply::Opening { id } => Made::Opening(id),
            Reply::Broken { id, part, dropped } => Made::Break(id, part, dropped),
            _ => Made::Edit,
        };
        let import = matches!(&command, Command::Map { plan } if plan.cover.is_some());
        if !edit.layered() || (self.world.cover.is_none() && !import) {
            return self.apply_edit(command).map(made);
        }
        let named = match &command {
            Command::Site { id, .. } | Command::Vary { id, .. } | Command::Remove { id } => {
                Some(id.clone())
            }
            _ => None,
        };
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

    fn invalidate_geometry(&mut self) {
        #[cfg(any(feature = "viewer", test))]
        {
            self.geometry = None;
        }
    }

    fn settle(&mut self, edit: Edit) {
        if edit.drops_closure() {
            self.closed_road = None;
        }
        if !matches!(edit, Edit::ClearMotion) {
            self.invalidate_geometry();
        }
        self.end_trial();
    }

    pub(crate) fn apply_edit(&mut self, command: Command) -> Result<Reply<'_>, String> {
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
                world.amend(|next| next.set_terrain(plan, next.hydrology))?;
            }
            Command::Terrain {
                relief,
                hydrology,
                bench,
            } => {
                world.amend(|next| match bench {
                    None => next.set_terrain(relief, Some(hydrology)),
                    Some(_) => {
                        let fills = next.relief.as_ref().map(|f| f.fills.clone());
                        let fills = fills.unwrap_or_default();
                        next.set_terrain_with_fills(relief, Some(hydrology), fills, bench)
                    }
                })?;
            }
            // A stroke is the hydrology edit it makes.
            Command::Paint { stroke } => {
                let relief = world.relief.as_ref().ok_or("paint requires relief")?.plan;
                let mut plan = world.hydrology.ok_or("paint requires hydrology")?;
                stroke.apply(&mut plan, relief.side)?;
                world.amend(|next| next.set_terrain(relief, Some(plan)))?;
            }
            Command::Hydrology { plan } => {
                let relief = world
                    .relief
                    .as_ref()
                    .ok_or("hydrology requires relief")?
                    .plan;
                world.amend(|next| next.set_terrain(relief, Some(plan)))?;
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
                world.amend(|candidate| {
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
                let reply = self.gate_closure(id, action)?;
                if reply.stranded.is_empty() {
                    self.invalidate_geometry();
                }
                return Ok(Reply::GateClosure(reply));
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
                return t.custody_trace_for(since, limit).map(Reply::CustodyTrace);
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
                let reply = match command {
                    Command::StepCensus { .. } => StepReply::Census,
                    _ => StepReply::Trial,
                };
                return self.step(ticks, reply);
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
                let camera = camera.resolve()?;
                self.world.validate_cutaway(cutaway.as_deref())?;
                let mut frame = render::Frame::default();
                self.prepare_frame(&mut frame, camera, self.world.height_bounds()[0]);
                let renderer = match &mut self.renderer {
                    Some(renderer) => renderer,
                    None => self.renderer.insert(render::Renderer::new()?),
                };
                #[cfg(any(feature = "viewer", test))]
                {
                    let _ = render::Renderer::capture;
                    let geometry = match &self.geometry {
                        Some(geometry) => geometry,
                        None => self.geometry.insert(renderer.upload(&self.world, None)?),
                    };
                    return renderer
                        .capture_scene(geometry, camera, cutaway, &frame)
                        .map(Reply::Capture);
                }
                #[cfg(not(any(feature = "viewer", test)))]
                {
                    return renderer
                        .capture(&self.world, camera, cutaway, &frame)
                        .map(Reply::Capture);
                }
            }
        }
        // Only edits reach here; `apply` settles the session once admitted.
        Ok(Reply::Applied)
    }

    /// Explicitly select a trusted local draft, with no recording or save path.
    /// The caller replays the adjacent .jsonl in this fresh session.
    #[cfg(feature = "luau-dispatch")]
    pub fn dispatch_draft(path: &std::path::Path) -> Result<Self, String> {
        if path.extension().is_none_or(|s| s != "luau") {
            return Err("select a .luau draft beside its .jsonl scene".into());
        }
        let source = crate::slot_store::read_regular(
            path,
            "dispatch script",
            crate::script::MAX_SOURCE as u64,
        )?;
        let draft = crate::dispatch::Draft::stage(path, &source)
            .map_err(|why| rejected_draft(path, &why, &source))?;
        Ok(Self {
            dispatcher: crate::script::Dispatcher::Luau(Box::new(draft)),
            ..Self::default()
        })
    }

    /// The only reread. At this command boundary no tick or VM call is active.
    #[cfg(feature = "luau-dispatch")]
    pub fn reapply_dispatch(&mut self) -> Result<(), String> {
        let crate::script::Dispatcher::Luau(current) = &mut self.dispatcher else {
            return Err("no dispatch draft".into());
        };
        let path = current.path.clone().ok_or("no dispatch draft")?;
        current.rejected = None;
        let source = crate::slot_store::read_regular(
            &path,
            "dispatch script",
            crate::script::MAX_SOURCE as u64,
        )?;
        match crate::dispatch::Draft::stage(&path, &source) {
            Ok(next) => {
                **current = next;
                Ok(())
            }
            Err(why) => {
                let error = rejected_draft(&path, &why, &source);
                current.rejected = Some(source);
                Err(error)
            }
        }
    }
}

#[cfg(feature = "luau-dispatch")]
fn rejected_draft(path: &std::path::Path, reason: &str, source: &str) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!(
        "{} rejected: {reason}: {source:?}",
        name.chars().take(64).collect::<String>()
    )
}
