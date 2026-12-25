//! Stage one edit against a held tick on the exclusive storage owner.
//! Neither camera eviction nor a refused route can publish half a layout.
mod ground;
use super::{Map, Navigation, Owners, Prepared, Profiles, Simulation, Store};
use crate::{
    Command, PersonId, RoadClosure, Session, Trial,
    admission::Footing,
    motion::Reads,
    regions::{
        Action, Carried, Crossing, DoorPath, RefitSite, SitePreview, WallPreview, check_point,
        owner,
        storage::{Header, Plot},
        worker::Hearing,
    },
    routes,
    traffic::{
        Bound, Denied, SupplyMap,
        build::Job,
        group::{GroupOrder, GroupOutlook, Grouped, Refused, WayThere},
        join::Joins,
        strike::Wait,
    },
};
use glam::DVec2;
use std::{collections::BTreeMap, sync::Arc};

mod barrier;
mod bend;
mod build;
mod crews;
mod join;
mod plots;
pub(super) mod strike;
mod town;
mod undo;
mod valley;
mod ways;
pub(in crate::regions) use build::stand;
use plots::Plots;
pub(in crate::regions) use town::{Stood, Town};
pub(in crate::regions) use undo::Undo;
pub(in crate::regions) use valley::Heard;
pub(crate) use valley::{Asker, Doing, Known, Tried, Valley, Voice, Whereabouts};

const MAX_PARCEL: f64 = 6.;
const ROAD_PAD: f64 = crate::MAX_BAKED_PARCEL * 0.5
    + crate::Site::LOADING_REACH.max(crate::Site::WHEEL_REACH)
    + *crate::Road::WIDTHS.end() * 0.5;
/// The longest door path, from the middle of its building.
const APPROACH: f64 = 16.;

pub(in crate::regions) enum SiteChange {
    Refit {
        door: crate::Side,
        turn: f64,
        size: [f64; 2],
        shell: crate::Archetype,
        /// The walls whose wings the refit took off.
        wings_removed: Vec<crate::Side>,
    },
    /// Where it stands now, and how far turned.
    Move([f64; 2], f64),
    Place(crate::Role, [f64; 2], f64),
    Vacate,
    Connect(bool),
}

pub(in crate::regions) enum RoadChange {
    Closure,
    Added,
    Width(f64),
    Pinned(bool),
}

pub(in crate::regions) enum Update {
    Delivery(Prepared),
    /// The delivery with one carrier taken off the job or put back.
    Duty(Prepared, PersonId, crate::traffic::recall::Duty),
    /// The delivery with one of them at another job, or about to be.
    Employed(Prepared, PersonId, crate::traffic::employ::Employed),
    /// The delivery with one of those off the job sent somewhere.
    Send(Prepared, PersonId, crate::traffic::walk::Sent),
    /// The delivery with an order for work taken.
    Ordered(Prepared, crate::traffic::build::Taken),
    /// The delivery with this order for work ended.
    Cancelled(Prepared, String),
    /// The delivery with a piece of work that is done but cannot stand yet.
    Held(Prepared),
    /// The delivery with one of them ordered to strike, or to stop.
    Strike(Prepared, PersonId, crate::traffic::strike::Order),
    TakeLoad(Prepared, PersonId, crate::traffic::haul::Taking),
    OrderedGood(Prepared),
    /// The delivery with one order given to these people.
    Group(Prepared, Vec<PersonId>, crate::traffic::group::Grouped),
    GroupPreview(Box<crate::traffic::group::GroupOutlook>),
    /// The delivery with somebody new of a kind on the ground, and where.
    Put(Prepared, crate::Kind, crate::motion::End),
    /// The way someone would take, or why they would not.
    SendPreview(Box<crate::traffic::walk::Outlook>),
    PutPreview(Box<crate::traffic::walk::Landing>),
    Preview(Box<SitePreview>),
    RoadPreview {
        points: Vec<[f64; 2]>,
        width: Option<f64>,
        deck: Option<Crossing>,
        crossing: Option<Carried>,
        refusal: Option<String>,
    },
    WidthPreview {
        id: String,
        width: f64,
        refusal: Option<String>,
    },
    WallPreview(Box<WallPreview>),
    Undone {
        id: String,
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        dirty: Vec<crate::regions::Key>,
        removed: Vec<String>,
        rebuilt: Vec<String>,
        remaining: usize,
    },
    Site {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        id: String,
        change: SiteChange,
        /// Itself, if it no longer stands or was built anew.
        rebuilt: Vec<String>,
        plot_reach: f32,
        /// Why the site's wheel runs without the race its kit cuts, if so.
        dry: Option<String>,
    },
    Edit {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        report: RoadClosure,
        change: RoadChange,
        /// Regions that draw a gate, road or deck differently now.
        dirty: Vec<crate::regions::Key>,
    },
    /// One edit over several plots, published together.
    Plots {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        added: Vec<String>,
        removed: Vec<String>,
        /// The part a break took out and what came down with it.
        broken: Option<Broken>,
        /// The carriers the edit sent another way.
        report: RoadClosure,
        dirty: Vec<crate::regions::Key>,
        plot_reach: f32,
    },
}

/// What the worker made of an action, with the action as it was asked.
pub(in crate::regions) struct Answer {
    pub action: Action,
    pub update: Update,
}

/// What the session does by itself, never a command: for whoever is out of
/// reach of what they strike or has come to a load, for everyone free and
/// not at their place, for places at work that nobody had yet, and for
/// everyone who stands where a part of a site comes down.
pub(in crate::regions) enum FollowUp {
    Seek { seat: usize },
    Disperse,
    Staff,
    StandClear { id: String },
}

/// The delivery after a follow-up, with whoever it put to work.
pub(in crate::regions) struct Followed {
    pub prepared: Prepared,
    pub hired: Vec<(PersonId, crate::people::Job)>,
}

/// One part lost to a break command or put up again by a repair, and the
/// parts that rest on it.
#[derive(Clone, Debug)]
pub(in crate::regions) struct Broken {
    pub part: String,
    pub dropped: Vec<String>,
    pub mended: bool,
}

impl Update {
    /// The layout this publishes, when any region draws it differently.
    pub(in crate::regions) fn repaints(&self) -> Option<&Arc<Navigation>> {
        match self {
            Self::Site { navigation, .. }
            | Self::Undone { navigation, .. }
            | Self::Plots { navigation, .. } => Some(navigation),
            Self::Edit {
                navigation, dirty, ..
            } => (!dirty.is_empty()).then_some(navigation),
            _ => None,
        }
    }
}

impl Map<'_> {
    /// The ground under the package now with its road beds dug: the same
    /// final ground the resident world judges edits against.
    fn dug(&mut self, header: &Header) -> Result<Option<Arc<crate::terrain::Field>>, String> {
        if let Some(ground) = &self.sim.ground {
            return Ok(ground.clone());
        }
        let ground = header.ground().map_err(|e| e.to_string())?.map(Arc::new);
        self.sim.ground = Some(ground.clone());
        Ok(ground)
    }

    // Refuse a streamed edit standing on ground a road bed moved, by the
    // same footing the resident rule reads.
    fn on_dug(&mut self, header: &Header, what: &str, footing: Footing) -> Result<(), String> {
        match self.dug(header)?.and_then(|f| footing.moved(&f).cloned()) {
            Some(bed) => Err(crate::admission::moved_under(&bed, what)),
            None => Ok(()),
        }
    }

    // A natural plot can approach a road beyond the bench, but the
    // deck remains an obstacle to every door path, graded or not.
    fn edit_world(&self) -> crate::World {
        crate::World {
            roads: self.nav.layout(),
            streamed_decks: self.nav.laid.ground.as_ref().map(|f| f.decks.clone()),
            ..Default::default()
        }
    }

    fn refit_site(
        &mut self,
        header: &Header,
        id: &str,
        plan: &mut crate::Site,
        snap: bool,
        mut preview: Option<&mut SitePreview>,
    ) -> Result<Navigation, String> {
        let relief = header.relief();
        let side = self.sim.side;
        let mut world = self.edit_world();
        // Include a full parcel beyond the approach search and snap range.
        let aim = plan.center;
        let [x0, z0] = owner(side, aim - 28.);
        let [x1, z1] = owner(side, aim + 28.);
        for x in x0..=x1 {
            for z in z0..=z1 {
                for (name, site) in &self.page([x, z])?.sites {
                    if name != id && (site.center - aim).abs().max_element() <= 28. {
                        world.sites.insert(name.clone(), site.clone());
                    }
                }
            }
        }
        if snap {
            self.nav
                .snap_site(plan, world.sites.values().map(|s| &s.plan));
        }
        if let Some(p) = preview.as_deref_mut() {
            p.fit(plan.clone());
        }
        let center = plan.center;
        let key = owner(side, center);
        let bench = self.nav.bench;
        let natural = relief.conflicts(plan, bench);
        if !natural && self.wet_plot(plan.parcel(0.))? {
            return Err("site footprint would enter the river".into());
        }
        // Graded plots keep to one level of the plan by its own rule.
        let parcel = plan.parcel(0.);
        let walls = match bench {
            // A door path reaches 16 m, and the wall 4 m past the step.
            Some(b) if natural && b.step_within(28., center) => b.retained(|p| self.height(p))?,
            _ => Vec::new(),
        };
        let walled = |path: &[DVec2]| crate::Bench::walls_off(&walls, parcel, path);
        if walled(&[]) {
            return Err("building would stand on a retaining wall".into());
        }
        let bends = {
            let mut world = world.clone();
            world.graded = Some((relief, bench));
            let placed = world.assemble(id, plan.clone());
            world.sites.insert(id.into(), placed);
            self.bends(header, &world, id)?
        };
        world
            .roads
            .extend(bends.iter().map(|(id, b)| (id.clone(), b.road.clone())));
        if let Some(p) = preview.as_deref_mut() {
            p.bent = (bends.iter())
                .map(|(id, b)| (id.clone(), b.road.to_vec()))
                .collect();
        }
        let placed = world.replacement(id, plan.clone())?;
        world.sites.insert(id.into(), placed);
        let mut paths = self.reconnect(header, &world, &bends, id)?;
        for (other, entry) in &paths {
            let path = entry.road.as_deref();
            if other != id && path.is_some_and(|p| plan.obstructs(p, routes::PATH_RADIUS)) {
                return Err(format!("building would block the approach to {other}"));
            }
        }
        let foundation = if natural {
            Some(self.foundation(&world.sites[id])?)
        } else {
            world.graded = Some((relief, bench));
            None
        };
        // Check both placement orders: a new pier beside an existing
        // building, and a new setback over an existing pier or flight.
        let line = plan.entrance().expect("building");
        let supports = || foundation.iter().flat_map(|base| base.footprints(line));
        for (name, other) in &world.sites {
            if name == id {
                continue;
            }
            let mut old = self.nav.paths.get(name).into_iter().flat_map(|entry| {
                entry
                    .approach
                    .iter()
                    .flat_map(|a| a.base.footprints(entry.line))
            });
            if supports().any(|pad| pad.crowds(other.setback()))
                || old
                    .any(|pad| pad.crowds(plan.setback()) || supports().any(|new| pad.crowds(new)))
            {
                return Err(format!("sites require 1.5 m of clearance from {name}"));
            }
        }
        let straight = foundation.as_ref().map_or(0., |f| f.landing(f.steps));
        let path = (!plan.disconnected)
            .then(|| {
                routes::connect_with_landing(&world, &[], |name| name == id, straight)
                    .remove(id)
                    .flatten()
                    .ok_or("no road approach for this building")
            })
            .transpose()?;
        if let Some(p) = preview.as_deref_mut() {
            p.foundation = foundation.clone();
            // What a disconnected door gives up, so the player sees it go.
            let shown = path
                .as_ref()
                .or_else(|| self.nav.paths.get(id)?.road.as_ref())
                .filter(|p| plan.entrance().is_some_and(|(door, _)| p[0] == door));
            p.path = shown.map(|p| p.to_vec()).unwrap_or_default();
        }
        if path.as_ref().is_some_and(|p| walled(p)) {
            return Err("the path to the road would cross a retaining wall".into());
        }
        if (path.iter().flat_map(|p| p.iter())).any(|p| p.distance(center) > APPROACH) {
            return Err("building needs a nearby road".into());
        }
        for footing in Footing::site(id, plan)
            .into_iter()
            .chain(supports().map(Footing::area))
        {
            self.on_dug(header, &format!("site {id}"), footing)?;
        }
        if let Some(path) = &path {
            let what = format!("the road approach to {id}");
            self.on_dug(header, &what, Footing::path(path))?;
        }
        let approach = foundation
            .map(|base| self.approach(base, line, path.as_deref()).map(Arc::new))
            .transpose()?;
        let mut entry = crate::regions::navigation::Entrance::fitted(plan, path, key);
        entry.approach = approach;
        paths.insert(id.into(), entry);
        let decked = self.nav.decked().filter(|_| !bends.is_empty());
        let next = self.nav.relaid(world.roads, paths, decked)?;
        self.nav.check_refits(&next.graph, &next.paths)?;
        let reaches = next.reaches(id);
        if let Some(p) = preview {
            p.reaches = reaches;
        }
        if reaches == 0 && !plan.disconnected {
            return Err(format!("{id} would have no route to another building"));
        }
        Ok(next)
    }

    /// Judge a road's name and ground. True when it meets water, which only
    /// a crossing carries it over.
    fn road_ground(
        &mut self,
        header: &Header,
        id: &str,
        road: &crate::Road,
    ) -> Result<bool, String> {
        crate::validate_id(id)?;
        if self.nav.roads().any(|(name, _)| name == id) {
            return Err(format!("road {id} already exists"));
        }
        if self.store.has_site(id).map_err(|e| e.to_string())? {
            return Err("id already used by a site".into());
        }
        if self.nav.roads().count() >= 16 {
            return Err("at most 16 streamed roads".into());
        }
        for &p in road.iter() {
            check_point(self.sim.side, p)?;
        }
        if self.road_wet(road)? {
            return Ok(true);
        }
        self.road_land(header, id, road)?;
        Ok(false)
    }

    fn road_wet(&mut self, road: &crate::Road) -> Result<bool, String> {
        for pair in road.windows(2) {
            if (&mut *self).wet(pair[0], pair[1], DVec2::splat(road.width()))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn road_land(&mut self, header: &Header, id: &str, road: &crate::Road) -> Result<(), String> {
        let relief = header.relief();
        if relief.blocks_strip(road, self.nav.bench, road.radius()) {
            return Err("road would enter an ungraded relief band".into());
        }
        self.on_dug(header, &format!("road {id}"), Footing::road(road))
    }

    /// Ground that can carry a level road as wide as this one. The water
    /// query also keeps its pavement off every deck.
    fn road_bed(&mut self, header: &Header, id: &str, road: &crate::Road) -> Result<(), String> {
        if self.road_wet(road)? {
            return Err(WET.into());
        }
        self.road_land(header, id, road)
    }

    /// No site stands on the road, and any gate over it is wide enough.
    fn road_clear(&mut self, road: &crate::Road) -> Result<(), String> {
        let side = self.sim.side;
        let lo = road.iter().copied().reduce(DVec2::min).expect("a line");
        let hi = road.iter().copied().reduce(DVec2::max).expect("a line");
        let [x0, z0] = owner(side, lo - ROAD_PAD);
        let [x1, z1] = owner(side, hi + ROAD_PAD);
        for x in x0..=x1 {
            for z in z0..=z1 {
                let page = self.page([x, z])?;
                if let Some((name, site)) = page.sites.iter().find(|(_, s)| s.bars(road)) {
                    return Err(if site.gate() && !road.supports_gate() {
                        format!("gate {name} passes a road up to 2 m wide")
                    } else {
                        format!("road would cross site {name}")
                    });
                }
            }
        }
        Ok(())
    }

    fn road_start(
        &mut self,
        header: &Header,
        id: &str,
        at: DVec2,
        width: Option<f64>,
    ) -> Result<(), String> {
        // A zero-length footprint checks the first cap without inventing
        // a direction or adding a degenerate edge to the network.
        let cap = crate::Road::level_ground(vec![at, at], check_width(width)?);
        if self.road_ground(header, id, &cap)? {
            return Err(WET.into());
        }
        self.road_clear(&cap)
    }

    /// Lay a standing road again at another width. Its line, and so every
    /// door path and junction on it, stays.
    fn widen_road(&mut self, header: &Header, id: &str, width: f64) -> Result<Navigation, String> {
        let mut roads = self.nav.layout();
        let road = roads.get_mut(id).ok_or("unknown road")?;
        if matches!(road, crate::Road::Native { .. }) || road.level() != crate::terrain::GROUND {
            return Err("a road fitted to the land keeps its width".into());
        }
        *road = crate::Road::level_ground(road.to_vec(), check_width(Some(width))?);
        let road = road.clone();
        // A gate it no longer fits is a plainer reason than the ground.
        self.road_clear(&road)?;
        self.road_bed(header, id, &road)?;
        self.nav
            .relaid(roads, self.nav.paths.clone(), self.nav.decked())
    }

    fn add_road(
        &mut self,
        header: &Header,
        id: &str,
        level: Option<String>,
        points: Vec<[f64; 2]>,
        width: Option<f64>,
        deck: Option<Crossing>,
    ) -> Result<Navigation, String> {
        let width = check_width(width)?;
        if !(2..=32).contains(&points.len()) {
            return Err("a streamed road needs 2..32 points".into());
        }
        let relief = header.relief();
        let line: Vec<DVec2> = points.iter().copied().map(DVec2::from).collect();
        let side = self.sim.side;
        let road = crate::Road::level_ground(line.clone(), width);
        let kit = match (self.road_ground(header, id, &road)?, deck) {
            (false, _) => None,
            (true, Some(Crossing { kit: Some(kit) })) => Some(kit),
            (true, Some(Crossing { kit: None })) => {
                // The first kit whose whole edit holds. The last asks the
                // least of the banks: its refusal is the one to act on.
                let mut refusal = "no crossing kit carries a cart road".to_owned();
                for kit in crate::DeckPlan::over_water(true) {
                    let deck = Some(Crossing {
                        kit: Some(kit.into()),
                    });
                    match self.add_road(
                        header,
                        id,
                        level.clone(),
                        points.clone(),
                        Some(width),
                        deck,
                    ) {
                        Ok(next) => return Ok(next),
                        Err(e) => refusal = e,
                    }
                }
                return Err(refusal);
            }
            (true, None) => return Err(WET.into()),
        };
        let mut edit = Session {
            world: self.edit_world(),
            ..Default::default()
        };
        edit.world.graded = Some((relief, self.nav.bench));

        // An added stroke can only shorten an approach. Bound every possible
        // improvement by the old length; keep more distant paths untouched.
        let mut affected = BTreeMap::new();
        let mut lo = line.iter().copied().reduce(DVec2::min).unwrap();
        let mut hi = line.iter().copied().reduce(DVec2::max).unwrap();
        for (name, entry) in &self.nav.paths {
            // A fitted approach includes its own physical treads and
            // relief profile. A new graded road cannot move that flight.
            if entry.approach.is_some() {
                continue;
            }
            let Some(path) = &entry.road else { continue };
            let start = entry.line.1;
            let reach = path.windows(2).map(|p| p[0].distance(p[1])).sum::<f64>();
            if start.distance(routes::closest(start, &line)) <= reach {
                affected.insert(name.as_str(), (start, reach));
                lo = lo.min(start - reach);
                hi = hi.max(start + reach);
            }
        }
        // A crossing carries a cart road, whatever width was chosen.
        let reach = match kit {
            Some(_) => routes::ROAD_RADIUS,
            None => road.radius(),
        };
        // Include projecting attachments across the seam. Site::blocks
        // checks the exact reservation on the fitted side.
        let pad = ROAD_PAD;
        let [x0, z0] = owner(side, lo - pad);
        let [x1, z1] = owner(side, hi + pad);
        for x in x0..=x1 {
            for z in z0..=z1 {
                for (name, site) in &self.page([x, z])?.sites {
                    if site.obstructs(&line, reach)
                        || affected.values().any(|&(start, reach)| {
                            (site.center - start).abs().max_element() <= reach + pad
                        })
                    {
                        edit.world.sites.insert(name.clone(), site.clone());
                    }
                }
            }
        }
        let ground = match kit {
            Some(kit) => {
                if level.is_some_and(|l| l != crate::terrain::GROUND) {
                    return Err("a crossing carries a ground road".into());
                }
                let ground = self.carry(header, &mut edit.world, id, line, &kit)?;
                edit.world.streamed_decks = Some(ground.decks.clone());
                Some(ground)
            }
            None => {
                if matches!(road, crate::Road::Sized { .. }) {
                    if level.is_some_and(|level| level != crate::terrain::GROUND) {
                        return Err("only a road on the ground has its own width".into());
                    }
                    edit.world.place_sized(id.into(), line, width)?;
                } else {
                    edit.execute(Command::Road {
                        id: id.into(),
                        level,
                        points,
                        earthwork: None,
                        deck: None,
                    })?;
                }
                self.nav.decked()
            }
        };
        let mut paths = self.nav.paths.clone();
        if !affected.is_empty() {
            for (name, path) in
                routes::connect_where(&edit.world, &[], |name| affected.contains_key(name))
            {
                if let Some(path) = &path {
                    let what = format!("the road approach to {name}");
                    self.on_dug(header, &what, Footing::path(path))?;
                }
                paths.get_mut(name).expect("known entrance").road = path;
            }
        }
        self.nav.relaid(edit.world.roads, paths, ground)
    }

    /// The whole ground under the package, as `dug`, for a package that has
    /// no bed or deck to keep it for.
    fn land(&mut self, header: &Header) -> Result<Arc<crate::terrain::Field>, String> {
        if let Some(ground) = self.dug(header)? {
            return Ok(ground);
        }
        if crate::Recipe::bake_only(header.recipe.side) {
            return Err("a crossing needs a resident-supported side".into());
        }
        let races = Some(&header.races);
        let world = crate::regions::storage::scene_world(header.recipe, &header.scene, races)
            .map_err(|e| e.to_string())?;
        let ground = Arc::new(world.relief.ok_or("a crossing needs relief")?);
        self.sim.ground = Some(Some(ground.clone()));
        Ok(ground)
    }

    /// Lay `line` as a cart road that `kit` carries over the water it meets,
    /// and return the ground with every deck on it.
    fn carry(
        &mut self,
        header: &Header,
        world: &mut crate::World,
        id: &str,
        line: Vec<DVec2>,
        kit: &str,
    ) -> Result<Arc<crate::terrain::Field>, String> {
        if !crate::DeckPlan::over_water(true).contains(&kit) {
            return Err(format!(
                "no crossing kit {kit} carries a cart road over water"
            ));
        }
        let road = crate::Road::Native {
            native_width: routes::CART_WIDTH,
            cart: true,
            points: line,
            earthwork: None,
            deck: Some(crate::DeckPlan { kit: kit.into() }),
        };
        world.check_barred(&road)?;
        world.roads.insert(id.into(), road);
        let mut ground = (*self.land(header)?).clone();
        ground.lay_decks(&world.roads)?;
        world.check_carried(&ground.decks)?;
        Ok(Arc::new(ground))
    }
}

const WET: &str = "road would cross water";

impl Navigation {
    /// The ground with decks on it, if any stand.
    fn decked(&self) -> Option<Arc<crate::terrain::Field>> {
        self.laid.ground.clone().filter(|f| !f.decks.is_empty())
    }

    /// This layout with other roads and door paths, every leg judged against
    /// the decks on `ground`. Any edit that moves a road goes through here.
    fn relaid(
        &self,
        roads: BTreeMap<String, crate::Road>,
        paths: BTreeMap<String, crate::regions::navigation::Entrance>,
        ground: Option<Arc<crate::terrain::Field>>,
    ) -> Result<Self, String> {
        let closed = self.closed.clone();
        let Some(ground) = ground else {
            return self.rebuild(roads, paths, closed);
        };
        // Closed pavement reopens as it is, so its legs are judged too.
        let open = self.rebuild(roads, paths, None)?.on(ground)?;
        if closed.is_none() {
            return Ok(open);
        }
        let mut next = self.rebuild(open.layout(), open.paths, closed)?;
        next.laid = open.laid;
        Ok(next)
    }

    /// What carries this road over water, once it is laid.
    fn carried(&self, id: &str) -> Option<Carried> {
        let (_, road) = self.roads().find(|(name, _)| *name == id)?;
        let crate::Road::Native {
            deck: Some(plan), ..
        } = road
        else {
            return None;
        };
        let on = |p: DVec2| routes::closest(p, road).distance(p) < 1e-6;
        let decks = self.laid.decks().iter();
        Some(Carried {
            kit: plan.kit.clone(),
            decks: decks
                .filter(|d| on(d.a) && on(d.b))
                .map(|d| d.samples().collect())
                .collect(),
        })
    }
}

pub(in crate::regions) fn prepare(
    action: Action,
    prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
    nav: &Arc<Navigation>,
    header: &Header,
    revision: i64,
) -> Result<Update, String> {
    let mut stage = Stage::new(nav, header, revision);
    match action {
        Action::UndoLayout {} => {
            stage.mind_orders(prepared.as_ref(), sim, store);
            Undo::apply(&stage, store, sim, prepared)
        }
        Action::PreviewSend { resident, to } => {
            let send = Action::Send {
                resident: resident.clone(),
                to: to.clone(),
            };
            let sent = prepare(send, prepared, sim, store, nav, header, revision);
            let way = sent.map(|update| match update {
                Update::Send(
                    Prepared {
                        trial: Trial::Traffic(t),
                        ..
                    },
                    ..,
                ) => t.line_ahead(t.seat(&resident).expect("whoever was sent")),
                _ => unreachable!("a delivery with them sent"),
            });
            let (points, refusal) = match way {
                Ok(points) => (points, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            let outlook = crate::traffic::walk::Outlook {
                resident,
                to,
                points,
                refusal,
            };
            Ok(Update::SendPreview(Box::new(outlook)))
        }
        Action::PreviewPut { kind, at } => {
            let put = Action::PutPerson { kind, at };
            let put = prepare(put, prepared, sim, store, nav, header, revision).map(|u| match u {
                Update::Put(.., end) => crate::people::Out::at(end),
                _ => unreachable!("put"),
            });
            let spot = (put.as_ref().ok()).and_then(|out| Some(out.point()?.to_array()));
            let landing = crate::traffic::walk::Landing {
                kind,
                at,
                spot,
                refusal: put.err(),
            };
            Ok(Update::PutPreview(Box::new(landing)))
        }
        Action::PreviewGroup { people, order } => {
            // Many ask for one place: only the first without a way is dear.
            super::Closed::keep(&mut sim.closed, nav, revision);
            preview_group(people, order, prepared, &stage, sim, store)
                .map(|look| Update::GroupPreview(Box::new(look)))
        }
        Action::Group { people, order } => {
            super::Closed::keep(&mut sim.closed, nav, revision);
            let given = group_order(&people, &order, prepared, &stage, sim, store)?;
            let (prepared, given) = given.map_err(|no| crate::traffic::group::refusal(&no))?;
            Ok(Update::Group(prepared, people, given))
        }
        Action::Duty { .. }
        | Action::Employ { .. }
        | Action::Send { .. }
        | Action::PutPerson { .. }
        | Action::CancelWork { .. }
        | Action::Strike { .. }
        | Action::TakeLoad { .. }
        | Action::OrderGood { .. } => {
            let seeks = matches!(action, Action::Strike { .. }).then_some(nav);
            let given = on_delivery(prepared, &stage, sim, store, seeks, |t, map| {
                carrier_order(t, map, &action)
            });
            let (prepared, given) = given?;
            Ok(match given {
                Given::Duty(who, duty) => Update::Duty(prepared, who, duty),
                Given::Employed(who, employed) => Update::Employed(prepared, who, employed),
                Given::Send(who, sent) => Update::Send(prepared, who, sent),
                Given::Put(kind, at) => Update::Put(prepared, kind, at),
                Given::Cancelled(order) => Update::Cancelled(prepared, order),
                Given::Strike(who, order) => Update::Strike(prepared, who, order),
                Given::TakeLoad(who, taking) => Update::TakeLoad(prepared, who, taking),
                Given::OrderedGood => Update::OrderedGood(prepared),
            })
        }
        action => layout_edit(stage, action, prepared, sim, store, nav),
    }
}

/// An edit of the layout, an order for work, or a look at either.
fn layout_edit(
    mut stage: Stage<'_>,
    action: Action,
    prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
    nav: &Arc<Navigation>,
) -> Result<Update, String> {
    let (header, revision) = (stage.header, stage.revision);
    stage.mind_orders(prepared.as_ref(), sim, store);
    // Whoever is in the place of an order holds it once it is to stand.
    let ordered = matches!(
        action,
        Action::PreviewSite { ordered: true, .. } | Action::PreviewWall { ordered: true, .. }
    );
    let (carried, prepared) = match ordered {
        true => (prepared, None),
        false => (None, prepared),
    };
    if ordered || matches!(action, Action::OrderWork { .. }) {
        super::Closed::keep(&mut sim.closed, nav, revision);
    }
    if let Action::OrderWork {
        work,
        worker,
        takes,
        from,
    } = action
    {
        if sim.revision != revision {
            return Err("stale physical read".into());
        }
        let mut prepared = prepared.ok_or("Nobody carries goods now · Start work first")?;
        let people = (prepared.hired.take()).expect("everyone here comes with an order");
        let asked = build::Asked {
            work,
            worker,
            takes,
            from,
        };
        return build::order(&stage, asked, &people, prepared, sim, store)
            .map(|(prepared, taken)| Update::Ordered(prepared, taken));
    }
    if let Action::PreviewRoadWidth { id, width } = action {
        let edit = Action::RoadWidth {
            id: id.clone(),
            width,
        };
        let refusal = prepare_layout(&mut stage, edit, prepared, sim, store);
        let refusal = refusal.err().map(Denied::in_full);
        return Ok(Update::WidthPreview { id, width, refusal });
    }
    if let Action::PreviewRoad {
        id,
        points,
        width,
        deck,
    } = action
    {
        let mut crossing = None;
        let fit = if let [point] = points.as_slice() {
            // A bridge may start where the chosen width finds no room: it
            // carries a narrower road. The next point judges the real one.
            let common = 2. * routes::ROAD_RADIUS;
            let start = width.map(|w| if deck.is_some() { w.min(common) } else { w });
            stage
                .map(sim, store)
                .road_start(header, &id, DVec2::from(*point), start)
        } else {
            // Validate every prefix exactly like a finished stroke, including
            // door paths and active loads. Never publish its tentative routes.
            let stroke = Action::Road {
                id: id.clone(),
                points: points.clone(),
                level: None,
                width,
                deck: deck.clone(),
            };
            prepare_layout(&mut stage, stroke, prepared, sim, store)
                .and_then(|result| {
                    let Update::Edit {
                        report, navigation, ..
                    } = result
                    else {
                        unreachable!()
                    };
                    crossing = navigation.carried(&id);
                    report
                        .stranded
                        .into_iter()
                        .next()
                        .map_or(Ok(()), |no| Err(no.error))
                })
                .map_err(Denied::in_full)
        };
        return Ok(Update::RoadPreview {
            points,
            width,
            deck,
            crossing,
            refusal: fit.err(),
        });
    }
    let preview = if let Action::PreviewWall { edit, .. } = &action {
        Some(edit)
    } else {
        None
    };
    if let Some(edit) = preview
        .map(barrier::Edit::from)
        .or_else(|| barrier::Edit::of(&action))
    {
        let mut plan = || {
            if sim.revision != revision {
                return Err("stale layout edit".into());
            }
            if matches!(prepared.as_ref().map(|p| &p.trial), Some(Trial::Solo(_))) {
                return Err("clear the solo walk before editing the layout".into());
            }
            stage.map(&mut *sim, &*store).plan_barriers(header, edit)
        };
        let planned = plan();
        let Some(edit) = preview else {
            let (update, undo) = plots::publish(&stage, nav, planned?, prepared, sim, store)?;
            undo.record(store);
            return Ok(update);
        };
        let pieces = edit.pieces().unwrap_or_default();
        let (mut doors, roads) = stage.map(&mut *sim, &*store).cut_off(&pieces);
        let dropped = (planned.as_ref().ok())
            .and_then(|plan| Some(plan.broken.as_ref()?.dropped.clone()))
            .unwrap_or_default();
        let fit = planned
            .and_then(|plan| plots::preview(&stage, &plan, prepared, sim, store, &mut doors));
        let goods = fit.and_then(|()| match edit.commit() {
            Some(action) => build::outlook(&stage, &action, carried, sim, store),
            None => Ok(None),
        });
        let (goods, refusal) = goods.map_or_else(|why| (None, Some(why)), |goods| (goods, None));
        return Ok(Update::WallPreview(Box::new(WallPreview {
            edit: edit.clone(),
            refusal,
            doors,
            roads,
            dropped,
            goods,
        })));
    }
    let inverse = Undo::capture(&action, nav, store, revision);
    let action = if let Action::PreviewSite { edit, .. } = action {
        let commit = edit.clone().into();
        stage.preview = Some(Box::new(SitePreview::new(edit)));
        commit
    } else {
        action
    };
    let aimed = ordered.then(|| action.clone());
    let mut result = prepare_layout(&mut stage, action, prepared, sim, store);
    if let Some(mut preview) = stage.preview.take() {
        let goods = result.map_err(Denied::in_full).and_then(|_| match &aimed {
            Some(action) => build::outlook(&stage, action, carried, sim, store),
            None => Ok(None),
        });
        match goods {
            Ok(goods) => preview.goods = goods,
            Err(why) => preview.refusal = Some(why),
        }
        if preview.refusal.is_some() {
            preview.wings_removed.clear();
        }
        return Ok(Update::Preview(preview));
    }
    if let Some(undo) = inverse
        && match &result {
            Ok(Update::Site { .. }) => true,
            Ok(Update::Edit { report, .. }) => report.stranded.is_empty(),
            _ => false,
        }
    {
        if let Ok(Update::Site { rebuilt, .. }) = &mut result {
            *rebuilt = store.rebuilt(&undo.plots)?;
        }
        undo.record(store);
    }
    result.map_err(Denied::in_full)
}

/// A road or a gate that a rule closed or opened on a copy of the delivery.
/// Nothing of it is in the store until the session takes it.
#[derive(Clone)]
pub(in crate::regions) struct Closure {
    pub navigation: Arc<Navigation>,
    pub report: RoadClosure,
    /// Regions that draw it differently now.
    pub dirty: Vec<crate::regions::Key>,
    /// What stands after it, and the edit's inverse.
    plots: Plots,
    undo: Undo,
}

impl Closure {
    /// Put it in the store, as the player's own edit is.
    pub(in crate::regions) fn publish(self, sim: &mut Simulation, store: &mut Store) {
        self.lay(sim, store);
        self.undo.record(store);
    }

    fn lay(&self, sim: &mut Simulation, store: &mut Store) {
        store.swap_plots(&self.plots);
        sim.pages.retain(|p| !self.dirty.contains(&p.key));
    }
}

/// Why nothing comes of an edit that somebody is in the way of.
fn cannot_edit(id: &str, no: &crate::closure::Stranded) -> Denied {
    (no.error.clone()).within(|why| format!("cannot edit {id}: {why}"))
}

/// Close or open a road or a gate as the player would, and leave the store
/// with what it had: whoever calls puts that back.
fn closure(
    stage: &mut Stage<'_>,
    nav: &Arc<Navigation>,
    action: &Action,
    prepared: Prepared,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<(Prepared, Closure), Denied> {
    stage.mind_orders(Some(&prepared), sim, store);
    let undo = Undo::capture(action, nav, store, stage.revision).expect("a closure has an inverse");
    let update = prepare_layout(stage, action.clone(), Some(prepared), sim, store)?;
    let Update::Edit {
        navigation,
        prepared: Some(prepared),
        report,
        dirty,
        ..
    } = update
    else {
        unreachable!("a closure under a delivery")
    };
    if let Some(no) = report.stranded.first() {
        return Err(cannot_edit(&report.id, no));
    }
    let plots = vec![(report.id.clone(), store.plots.get(&report.id).cloned())];
    let closure = Closure {
        navigation,
        report,
        dirty,
        plots,
        undo,
    };
    Ok((prepared, closure))
}

/// Why an order to several people without any is refused.
const NOBODY: &str = "Choose somebody first";

/// An order to several people on this copy of the delivery, or everyone who
/// cannot follow it.
fn group_order(
    people: &[crate::PersonId],
    order: &GroupOrder,
    prepared: Option<Prepared>,
    stage: &Stage<'_>,
    sim: &mut Simulation,
    store: &Store,
) -> Result<Result<(Prepared, Grouped), Vec<Refused>>, String> {
    if sim.revision != stage.revision {
        return Err("stale physical read".into());
    }
    if people.is_empty() {
        return Err(NOBODY.into());
    }
    let mut prepared = prepared.ok_or("start a supply trial first")?;
    let Trial::Traffic(t) = &mut prepared.trial else {
        return Err("start a supply trial first".into());
    };
    let mut map = stage.map(sim, store);
    map.owners = (*prepared.owners).clone();
    let given = t.order_group(people, order, &mut map);
    prepared.owners = map.owners.into();
    let in_full = |(resident, why): (_, Denied)| Refused {
        resident,
        why: why.in_full(),
    };
    Ok((given.map(|given| (prepared, given)))
        .map_err(|cannot| cannot.into_iter().map(in_full).collect()))
}

fn preview_group(
    people: Vec<crate::PersonId>,
    order: GroupOrder,
    prepared: Option<Prepared>,
    stage: &Stage<'_>,
    sim: &mut Simulation,
    store: &Store,
) -> Result<GroupOutlook, String> {
    let given = group_order(&people, &order, prepared, stage, sim, store)?;
    let (ways, were_off, refused) = match given {
        Ok((prepared, given)) => {
            let Trial::Traffic(t) = &prepared.trial else {
                unreachable!("a delivery")
            };
            let way = |resident: &crate::PersonId| WayThere {
                resident: resident.clone(),
                points: t.line_ahead(t.seat(resident).expect("whoever was ordered")),
            };
            (people.iter().map(way).collect(), given.were_off, Vec::new())
        }
        Err(refused) => (Vec::new(), Vec::new(), refused),
    };
    Ok(GroupOutlook {
        people,
        order,
        ways,
        were_off,
        refused,
    })
}

/// Take what follows from a tick on the delivery, as the session does.
pub(in crate::regions) fn follow_up(
    follow: FollowUp,
    prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
    nav: &Arc<Navigation>,
    header: &Header,
    revision: i64,
) -> Result<Followed, String> {
    let stage = Stage::new(nav, header, revision);
    let seeks = matches!(follow, FollowUp::Seek { .. }).then_some(nav);
    let (prepared, hired) = on_delivery(prepared, &stage, sim, store, seeks, |t, map| {
        follow_order(t, map, &follow)
    })?;
    Ok(Followed { prepared, hired })
}

/// Give an order on the running delivery with the owners it keeps. One that
/// `seeks` a way keeps the closed places of this layout.
fn on_delivery<T>(
    prepared: Option<Prepared>,
    stage: &Stage<'_>,
    sim: &mut Simulation,
    store: &Store,
    seeks: Option<&Arc<Navigation>>,
    order: impl FnOnce(&mut crate::traffic::Traffic, &mut Map<'_>) -> Result<T, Denied>,
) -> Result<(Prepared, T), String> {
    if sim.revision != stage.revision {
        return Err("stale physical read".into());
    }
    let mut prepared = prepared.ok_or("start a supply trial first")?;
    let Trial::Traffic(t) = &mut prepared.trial else {
        return Err("start a supply trial first".into());
    };
    if let Some(nav) = seeks {
        // Many ask again and again for one place: only the first without
        // a way is dear.
        super::Closed::keep(&mut sim.closed, nav, stage.revision);
    }
    let mut map = stage.map(sim, store);
    map.owners = (*prepared.owners).clone();
    let given = order(t, &mut map).map_err(Denied::in_full)?;
    prepared.owners = map.owners.into();
    Ok((prepared, given))
}

/// What became of an order to one person.
enum Given {
    Duty(PersonId, crate::traffic::recall::Duty),
    Employed(PersonId, crate::traffic::employ::Employed),
    Send(PersonId, crate::traffic::walk::Sent),
    /// Somebody new of a kind on the ground, and where.
    Put(crate::Kind, crate::motion::End),
    /// This order for work is over.
    Cancelled(String),
    Strike(PersonId, crate::traffic::strike::Order),
    TakeLoad(PersonId, crate::traffic::haul::Taking),
    OrderedGood,
}

/// Take an order to one person, whoever gives it.
fn carrier_order(
    t: &mut crate::traffic::Traffic,
    map: &mut Map<'_>,
    order: &Action,
) -> Result<Given, Denied> {
    let seat = |t: &crate::traffic::Traffic, id| {
        let seat = (t.seat(id)).ok_or_else(|| format!("{id} has no work in this delivery"))?;
        if t.agents[seat].fallen.is_some() {
            return Err(format!("{id} has fallen"));
        }
        if let Some(why) = t.changes_job(seat).or_else(|| t.hands_full(seat)) {
            return Err(why);
        }
        Ok(seat)
    };
    let given = match order {
        // Either one ends an order to strike, and one with others.
        Action::Duty { resident, on } => {
            use crate::traffic::recall::{Duty, Outcome};
            let seat = seat(t, resident)?;
            let outcome = if let Some(build) = t.builds_on(resident) {
                t.rest(build, *on, map)?;
                Some(if *on {
                    Outcome::BackToWork
                } else {
                    Outcome::LeavesWork
                })
            } else if *on && t.may_free(seat)? {
                t.set_free(seat, map);
                Some(Outcome::GoesHome)
            } else {
                None
            };
            let duty = match outcome {
                Some(outcome) => Duty {
                    tick: t.tick,
                    on: *on,
                    outcome,
                    ticket: None,
                },
                None => t.duty(seat, *on, map)?,
            };
            t.hold(seat);
            t.leave_group(seat);
            Given::Duty(resident.clone(), duty)
        }
        Action::OrderGood { site, good, units } => {
            crate::roles::good(good)?;
            let door = map.nav.paths.get(site).map(|door| door.center);
            let door = door.ok_or_else(|| format!("no building at {site}"))?;
            let takes = crate::traffic::Amount {
                good: good.clone(),
                units: *units,
            };
            // From where the good is, whether an order comes from there or
            // not. One waits at an empty place only if there is none anywhere.
            let brings = t.brings(site, good);
            let from = match brings {
                Some(true) => None,
                _ => {
                    let from = build::source_for(map, t, &takes, (site, door));
                    let has = |id: &String| t.spares(id, good).is_some_and(|n| n != 0);
                    if !from.as_ref().is_ok_and(has) {
                        build::out_of_reach(map.nav, t, good, site)?;
                    }
                    match brings {
                        Some(_) => from.ok().filter(has),
                        None => Some(from?),
                    }
                }
            };
            let Some(from) = from else {
                t.order_more(site, good, *units)?;
                return Ok(Given::OrderedGood);
            };
            let demand = crate::traffic::Demand {
                from,
                to: site.clone(),
                good: takes.good,
                units: takes.units,
            };
            t.order_good(demand, &mut Profiles::new(map))?;
            Given::OrderedGood
        }
        Action::CancelWork { order } => {
            t.cancel_build(order, map)?;
            Given::Cancelled(order.clone())
        }
        Action::Send { resident, .. }
            if (t.builds_on(resident)).is_some_and(|b| !t.builds()[b].resting) =>
        {
            return Err("Take them off the job first".into());
        }
        Action::Employ {
            resident,
            site,
            makes,
            instead_of,
        } => {
            if let Some(why) = (t.seat(resident)).and_then(|seat| t.hands_full(seat)) {
                return Err(why.into());
            }
            let (site, makes) = (site.clone(), makes.clone());
            let job = crate::people::Job { site, makes };
            let employed = t.employ(resident, &job, instead_of.as_ref(), map)?;
            Given::Employed(resident.clone(), employed)
        }
        Action::Send { resident, to } => {
            let seat = seat(t, resident)?;
            let sent = t.send(seat, to.clone(), map)?;
            t.hold(seat);
            t.leave_group(seat);
            Given::Send(resident.clone(), sent)
        }
        Action::Strike { resident, target } => {
            let seat = seat(t, resident)?;
            let order = map.strike(t, seat, target.clone())?;
            t.leave_group(seat);
            t.agents[seat].free = false;
            Given::Strike(resident.clone(), order)
        }
        Action::TakeLoad { resident, load } => {
            let seat = seat(t, resident)?;
            let taking = t.take_load(seat, load, map)?;
            t.hold(seat);
            t.leave_group(seat);
            Given::TakeLoad(resident.clone(), taking)
        }
        Action::PutPerson { kind, at } => Given::Put(*kind, t.put(*kind, *at, map)?),
        _ => unreachable!("an order to one person"),
    };
    within_budget(map)?;
    Ok(given)
}

/// Whom a follow-up put to work, if anybody.
fn follow_order(
    t: &mut crate::traffic::Traffic,
    map: &mut Map<'_>,
    follow: &FollowUp,
) -> Result<Vec<(PersonId, crate::people::Job)>, Denied> {
    let hired = match follow {
        FollowUp::Seek { seat } if !t.agents[*seat].strikes() => {
            t.lift(*seat, map);
            map.cost.visits = 0;
            Vec::new()
        }
        FollowUp::Seek { seat } => {
            if !t.gives_up(*seat, map) {
                let found = map.reach_for(t, *seat);
                let (sent, waits) = found.unwrap_or((None, Some(Wait::Way)));
                t.sought(*seat, sent.is_some(), waits);
            }
            map.cost.visits = 0;
            Vec::new()
        }
        FollowUp::StandClear { id } => {
            map.stand_clear(t, id)?;
            Vec::new()
        }
        FollowUp::Disperse => {
            let nav = map.nav;
            t.disperse(|site| nav.stands(site), map);
            map.cost.visits = 0;
            Vec::new()
        }
        FollowUp::Staff => map.staff(t),
    };
    within_budget(map)?;
    Ok(hired)
}

fn within_budget(map: &Map<'_>) -> Result<(), Denied> {
    if map.cost.visits == super::VISITS {
        return Err("forecast exceeds page budget".into());
    }
    Ok(())
}

/// Let the rule hear what the last tick brought.
pub(in crate::regions) fn hear(
    hearing: Hearing,
    sim: &mut Simulation,
    store: &mut Store,
    header: &Header,
) -> Result<Heard, String> {
    valley::hear(hearing, sim, store, header)
}

/// How many buildings a streamed town has room for.
const MOST_BUILDINGS: usize = 16;

struct Stage<'a> {
    nav: &'a Navigation,
    /// The package's source and the land under it now.
    header: &'a Header,
    revision: i64,
    preview: Option<Box<SitePreview>>,
    fitted: Option<Navigation>,
    /// What is ordered to be built, and has to have room after the edit.
    orders: Vec<Job>,
    /// How many buildings are ordered, each of which has its place in the
    /// town.
    buildings: usize,
    /// The place of a building was settled when it was ordered. It stands
    /// there or not at all.
    settled: bool,
}

impl<'a> Stage<'a> {
    fn new(nav: &'a Navigation, header: &'a Header, revision: i64) -> Self {
        Self {
            nav,
            header,
            revision,
            preview: None,
            fitted: None,
            orders: Vec::new(),
            buildings: 0,
            settled: false,
        }
    }

    /// Reads of the live layout, with no path or page charged to it yet.
    fn map<'m>(&self, sim: &'m mut Simulation, store: &'m Store) -> Map<'m>
    where
        'a: 'm,
    {
        Map::new(sim, store, self.nav, self.revision, Owners([0; 64]))
    }

    fn building(
        &mut self,
        sim: &mut Simulation,
        store: &Store,
        id: &str,
        mut plan: crate::Site,
        baked: Option<crate::regions::Key>,
        snap: bool,
    ) -> Result<Plot, String> {
        let nav = self.map(sim, store).refit_site(
            self.header,
            id,
            &mut plan,
            snap,
            self.preview.as_deref_mut(),
        )?;
        let base = nav.paths[id].approach.as_ref().map(|a| a.base.clone());
        self.fitted = Some(nav);
        Ok(Plot::building(id, plan, baked, base))
    }
}

fn prepare_layout(
    stage: &mut Stage<'_>,
    action: Action,
    prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<Update, Denied> {
    let Stage {
        nav,
        header,
        revision,
        ..
    } = *stage;
    let recipe = header.recipe;
    if sim.revision != revision {
        return Err("stale layout edit".into());
    }
    let trial = prepared.as_ref().map(|p| &p.trial);
    if matches!(trial, Some(Trial::Solo(_))) {
        return Err("clear the solo walk before editing the layout".into());
    }
    let mut wings_removed = Vec::new();
    let (id, previous, plot) = match &action {
        Action::GateClosure { id, action } => {
            let mut plan = (**(nav.passages.get(id).filter(|site| site.gate()))
                .ok_or_else(|| format!("unknown gate {id}"))?)
            .clone();
            let key = owner(sim.side, plan.center);
            plan.set_gate_closed(matches!(action, crate::ClosureAction::Close));
            // A baked opening's pose is only an override; a laid one is its plot.
            let baked = store.plots.get(id).map_or(Some(key), Plot::baked);
            (id.clone(), key, Plot::barrier(id, plan, baked))
        }
        Action::PlaceSite {
            id,
            role,
            center,
            door,
            turn,
        } => {
            crate::validate_id(id)?;
            let at = DVec2::from(*center);
            check_point(sim.side, at)?;
            if store.has_site(id).map_err(|e| e.to_string())?
                || nav.roads().any(|(name, _)| name == id)
            {
                return Err(format!("{id} is already in use").into());
            }
            if nav.paths.len() >= MOST_BUILDINGS {
                return Err("at most 16 streamed buildings".into());
            }
            let site = nav.new_building(id, recipe.seed, *role, at, *door, *turn)?;
            let plot = stage.building(sim, store, id, site, None, !stage.settled)?;
            (id.clone(), owner(sim.side, at), plot)
        }
        Action::MoveSite { id, .. }
        | Action::VacateSite { id }
        | Action::ConnectSite { id, .. }
        | Action::RefitSite(RefitSite { id, .. }) => {
            let key = nav
                .paths
                .get(id)
                .ok_or("choose a building with a door")?
                .owner;
            // The delivery was planned for what these edits take away.
            if takes_out(&action)
                && let Some(trial) = trial
            {
                keeps_use(trial, id)?;
            }
            let plot = if matches!(action, Action::VacateSite { .. }) {
                if nav.paths.len() <= 1 {
                    return Err("keep one building to connect future deliveries".into());
                }
                Plot::Vacant
            } else {
                let mut plan = sim
                    .page(store, key, revision)
                    .map_err(|e| e.to_string())?
                    .sites
                    .iter()
                    .find(|(name, _)| name == id)
                    .ok_or("missing building")?
                    .1
                    .plan
                    .clone();
                // Its parts are named by the side its door is on.
                if !plan.broken.is_empty()
                    && matches!(action, Action::MoveSite { .. } | Action::RefitSite(_))
                {
                    return Err(crate::regions::built_anew(id).into());
                }
                if let Action::MoveSite {
                    center, door, turn, ..
                } = &action
                {
                    check_point(sim.side, (*center).into())?;
                    wings_removed = plan.relocate(*center, *door, *turn, recipe.seed)?;
                } else if let Action::RefitSite(edit) = &action {
                    wings_removed = edit.apply(&mut plan, recipe.seed)?;
                } else if let Action::ConnectSite { connected, .. } = action {
                    if plan.disconnected != connected {
                        let state = if connected {
                            "connected"
                        } else {
                            "disconnected"
                        };
                        return Err(format!("{id} is already {state}").into());
                    }
                    plan.disconnected = !connected;
                }
                let baked = match store.plots.get(id) {
                    Some(Plot::Building { baked, .. }) => *baked,
                    _ => Some(key),
                };
                stage.building(
                    sim,
                    store,
                    id,
                    plan,
                    baked,
                    matches!(action, Action::MoveSite { .. }),
                )?
            };
            (id.clone(), key, plot)
        }
        _ => return prepare_edit(stage, action, prepared, sim, store),
    };
    let mut key = previous;
    if let Plot::Building {
        site,
        cover,
        foundation,
        ..
    } = &plot
    {
        if let Some(p) = &mut stage.preview {
            p.wings_removed = wings_removed.clone();
        }
        if matches!(trial, Some(Trial::Traffic(t)) if t.site_in_use(&id)) {
            return Err(format!("{id} is occupied by a delivery or production job").into());
        }
        for p in [cover.min, cover.max] {
            check_point(sim.side, p)?;
        }
        key = owner(sim.side, site.center);
        if let Some(Trial::Traffic(t)) = trial {
            t.check_retained_paths(site.padded(0.))?;
            if let Some(base) = foundation {
                for pad in base.footprints(site.entrance().expect("building")) {
                    t.check_retained_paths(pad)?;
                }
            }
        }
    }
    // Only the storage owner can observe this candidate. Compile every
    // profile against it, then publish once or restore the previous plot.
    let old = store.plots.insert(id.clone(), plot);
    sim.pages.retain(|p| p.key != key && p.key != previous);
    let mut result = prepare_edit(stage, action, prepared, sim, store);
    // The streamed ground stays as baked: say so when the edit leaves a
    // wheel that runs on a race with no water to turn it, as built.
    if matches!(result, Ok(Update::Site { .. })) {
        match sim.stands_still(store, key, revision, &id) {
            Err(e) => result = Err(e.to_string().into()),
            Ok(still) => {
                if let Ok(Update::Site { dry, change, .. }) = &mut result {
                    if let SiteChange::Refit {
                        wings_removed: w, ..
                    } = change
                    {
                        *w = std::mem::take(&mut wings_removed);
                    }
                    *dry = still.then(|| {
                        format!(
                            "the wheel of {id} stands still: streamed ground stays as \
                             baked, so no race is dug where it now stands; bake the \
                             recipe with it to dig one"
                        )
                    });
                }
            }
        }
    }
    if let Ok(Update::Edit { report, dirty, .. }) = &mut result
        && stage.preview.is_none()
        && report.stranded.is_empty()
    {
        dirty.push(key);
        let plan = store.plots[&id].site().expect("a gate");
        if (store.as_baked(&id)).map_err(|e| e.to_string())?.as_ref() == Some(plan) {
            store.plots.remove(&id);
        }
    } else if stage.preview.is_some() || !matches!(result, Ok(Update::Site { .. })) {
        store.plots.remove(&id);
        if let Some(old) = old {
            store.plots.insert(id, old);
        }
        sim.pages.retain(|p| p.key != key && p.key != previous);
    } else if matches!(old, Some(Plot::Building { baked: None, .. }))
        && matches!(store.plots[&id], Plot::Vacant)
    {
        // Only a baked building needs a tombstone.
        store.plots.remove(&id);
    }
    result
}

impl SitePreview {
    pub(in crate::regions) fn new(edit: crate::regions::SiteEdit) -> Self {
        Self {
            edit,
            plan: None,
            reserved: None,
            path: Vec::new(),
            foundation: None,
            loaded: None,
            refusal: None,
            wings_removed: Vec::new(),
            bent: BTreeMap::new(),
            reaches: 0,
            goods: None,
        }
    }

    pub(in crate::regions) fn fit(&mut self, site: crate::Site) {
        self.reserved = Some(site.setback().corners());
        self.plan = Some(site);
    }
}

impl crate::Site {
    pub(in crate::regions) fn relocate(
        &mut self,
        center: [f64; 2],
        door: Option<crate::Side>,
        turn: Option<f64>,
        seed: u32,
    ) -> Result<Vec<crate::Side>, String> {
        let door = door.filter(|&d| self.door != Some(d));
        let turn = turn.filter(|&t| self.turn != t);
        let removed = if door.is_some() || turn.is_some() {
            RefitSite {
                id: String::new(),
                door,
                turn,
                role: None,
                size: None,
            }
            .apply(self, seed)?
        } else {
            Vec::new()
        };
        // Refitting may have changed the parcel. The requested centre
        // belongs to the final footprint, including any remaining wings.
        self.center = center.into();
        Ok(removed)
    }
}

impl RefitSite {
    /// Fit the new door, size or shell to the building's body. Each wing
    /// stays on the wall it stands on; a new size or shell fits it to that
    /// wall's bays again. Returns the walls whose wings no longer fit and
    /// came off.
    pub(in crate::regions) fn apply(
        &self,
        site: &mut crate::Site,
        seed: u32,
    ) -> Result<Vec<crate::Side>, String> {
        if self.door.is_none() && self.turn.is_none() && self.size.is_none() && self.role.is_none()
        {
            return Err("choose a door side, turn, size or shell".into());
        }
        let old = std::mem::replace(site, site.body().into_owned());
        if let Some(side) = self.door {
            site.door = Some(side);
        }
        if let Some(turn) = self.turn {
            site.turn = turn;
        }
        if let Some(size) = self.size {
            if !size.iter().all(|v| (4.0..=MAX_PARCEL).contains(v)) {
                return Err("streamed buildings require 4..6 m on each side".into());
            }
            site.size = size.into();
        }
        if let Some(role) = self.role {
            // Before any footprint or loaded-path check.
            crate::kit::kit()?.fit(site, role, site.asset_seed.unwrap_or(seed));
        }
        crate::validate_site(site)?;
        let resized = self.size.is_some() || self.role.is_some();
        let mut removed = Vec::new();
        for &wing in old.construction.map(|c| c.wings).unwrap_or_default().iter() {
            let n = wing.side().normal(old.door.expect("a building"));
            match crate::kit::rejoin(site, wing, n, resized) {
                Some(grown) => *site = grown,
                None => removed.push(crate::Side::facing(n)),
            }
        }
        Ok(removed)
    }
}

impl Navigation {
    /// How the street nearest to `at` runs, as the least turn from the grid
    /// that lines a building up with it, and the way to it.
    fn street(&self, at: DVec2) -> Option<(f64, DVec2)> {
        self.street_by(at, at)
    }

    /// The street nearest to `join`, as a building at `at` stands to it.
    fn street_by(&self, at: DVec2, join: DVec2) -> Option<(f64, DVec2)> {
        let off = |leg: &[DVec2], p: DVec2| routes::closest(p, leg).distance(p);
        (self.roads().flat_map(|(_, road)| road.windows(2)))
            .filter(|leg| leg[0] != leg[1])
            // Two legs meet at a corner: take the one the building is by.
            .min_by(|a, b| {
                (off(a, join).total_cmp(&off(b, join))).then(off(a, at).total_cmp(&off(b, at)))
            })
            .map(|leg| {
                let along = (leg[1] - leg[0]).to_angle().to_degrees();
                (within(along, 90.), routes::closest(at, leg) - at)
            })
    }

    /// The street a door at `at` can reach, if there is one.
    fn within_reach(&self, at: DVec2) -> Option<(f64, DVec2)> {
        const REACH: f64 = 16.;
        self.street(at).filter(|(_, to)| to.length() <= REACH)
    }

    /// The least turn from the grid that stands square to the street by
    /// `at`, if there is one.
    pub(in crate::regions) fn squared(&self, at: DVec2) -> Option<f64> {
        Some(self.within_reach(at)?.0)
    }

    /// The turn at which a building moved to `at` stands to the street
    /// there as it stands to its own: a door that faces the road still
    /// does. Its own is the one its path joins, or without a path the
    /// nearest. None if it stands askew, or either place has no street.
    pub(in crate::regions) fn restood(
        &self,
        id: &str,
        site: &crate::Site,
        at: DVec2,
    ) -> Option<f64> {
        let path = self.paths.get(id).and_then(|e| e.road.as_ref());
        let own = match path.and_then(|path| path.last()) {
            Some(&join) => self.street_by(site.center, join),
            None => self.within_reach(site.center),
        };
        let door = site.door?;
        let off = within(site.turn - faced(own?, door), 360.);
        let there = faced(self.within_reach(at)?, door);
        (off % 90. == 0.).then_some(within(there + off, 360.))
    }

    /// The turn that brings a building's door round to the road nearest
    /// to `at`, every wall staying where it is on the building.
    pub(in crate::regions) fn facing(&self, at: DVec2, door: crate::Side) -> Option<f64> {
        Some(faced(self.street(at)?, door))
    }

    pub(in crate::regions) fn new_building(
        &self,
        id: &str,
        seed: u32,
        role: crate::Role,
        at: DVec2,
        facing: Option<crate::Side>,
        turn: Option<f64>,
    ) -> Result<crate::Site, String> {
        // Roll once per identity: a hovering shell must not change style each metre.
        let seed = id.bytes().fold(seed, |seed, byte| {
            seed.wrapping_mul(16_777_619) ^ u32::from(byte)
        });
        let (street, to) = self.street(at).ok_or("place a road first")?;
        // A door named alone faces its side of the grid.
        let turn = turn.unwrap_or(if facing.is_none() { street } else { 0. });
        let door = facing.unwrap_or_else(|| front(turn, to));
        let kit = crate::kit::kit()?;
        let size = kit.plot(role.entry().shape, door);
        let mut site = crate::Site::new(at.to_array(), size, Some(door));
        site.turn = turn;
        site.door_angle = Some(90.);
        kit.fit(&mut site, role, seed);
        crate::validate_site(&site)?;
        Ok(site)
    }
}

/// The turn that brings `door` round to a street that runs and lies so.
fn faced((street, to): (f64, DVec2), door: crate::Side) -> f64 {
    let quarters = door.normal().angle_to(front(street, to).normal());
    within(street + quarters.to_degrees(), 360.)
}

/// The wall of a building standing at `turn` that looks the way of `to`.
fn front(turn: f64, to: DVec2) -> crate::Side {
    use crate::Side;
    let d = DVec2::from_angle(-turn.to_radians()).rotate(to);
    if d.x.abs() >= d.y.abs() {
        if d.x < 0. { Side::West } else { Side::East }
    } else if d.y < 0. {
        Side::North
    } else {
        Side::South
    }
}

/// An angle in degrees, to a tenth, brought within half of `span` to either
/// side of none.
fn within(angle: f64, span: f64) -> f64 {
    let half = span * 5.;
    (((angle * 10.).round() + half).rem_euclid(2. * half) - half) / 10.
}

/// Whether an edit ends what a building does in a delivery.
fn takes_out(action: &Action) -> bool {
    match action {
        Action::VacateSite { .. } => true,
        Action::ConnectSite { connected, .. } => !connected,
        Action::RefitSite(edit) => edit.role.is_some(),
        _ => false,
    }
}

/// The delivery was planned for what each of its buildings does now.
fn keeps_use(trial: &Trial, id: &str) -> Result<(), String> {
    let Trial::Traffic(t) = trial else {
        return Ok(());
    };
    t.keeps(id).map_err(|why| kept(id, why))
}

fn kept(id: &str, why: Bound) -> String {
    match why {
        Bound::Busy => format!("{id} is occupied by a delivery or production job"),
        Bound::Assigned => format!("{id} is still part of the current trial"),
    }
}

/// How many people live in a building of this layout.
fn household(nav: &Navigation, header: &Header, id: &str) -> u16 {
    let door = nav.paths.get(id);
    door.map_or(0, |door| door.role.household(header.recipe.seed, id))
}

/// Let a building go from the delivery before its routes are made anew, for
/// the edit that comes after so many, and whether it still `stands` then.
/// Returns whether the delivery had to do with it.
fn let_go(
    prepared: &mut Option<Prepared>,
    id: &str,
    edit: usize,
    stays: bool,
) -> Result<bool, String> {
    match prepared {
        Some(Prepared {
            trial: Trial::Traffic(t),
            ..
        }) => t.release(id, edit, stays).map_err(|why| kept(id, why)),
        _ => Ok(false),
    }
}

/// The width asked for, or the common 2 m, as the paving rules allow it.
fn check_width(width: Option<f64>) -> Result<f64, String> {
    let width = width.unwrap_or(2. * routes::ROAD_RADIUS);
    if crate::Road::WIDTHS.contains(&width) {
        Ok(width)
    } else {
        Err("road width must be 1.2–4 m".into())
    }
}

/// Take a delivery over to the layout of the map from the one before it. `next`
/// is that layout, unless it is the same.
fn migrate(
    map: &mut Map<'_>,
    prepared: &mut Option<Prepared>,
    report: &mut RoadClosure,
    nav: &Navigation,
    next: Option<&Arc<Navigation>>,
    joins: Option<Joins<'_>>,
) -> Result<(), Denied> {
    let navigation = map.nav;
    if let Some(Prepared {
        trial: Trial::Traffic(t),
        owners,
        must,
        ..
    }) = prepared
    {
        // A gate shuts whoever needs the way through it: they wait.
        let gate = (navigation.passages.get(&report.id)).filter(|_| report.closed);
        let must = std::mem::take(must) || gate.is_some();
        // What is known of the land before an edit outlives one that fails.
        let before = next.and_then(|next| {
            let before = map.sim.closed.take();
            super::Closed::keep(&mut map.sim.closed, next, map.revision);
            before
        });
        map.drops = t.drops();
        map.stand = t.standing().collect();
        map.edit.clone_from(&report.id);
        map.sim.hold(super::super::WAY);
        let mut relay = Profiles::new(map);
        let joined = joins.map_or(Ok(()), |joins| join::follow(&mut relay, t, nav, joins));
        if let Err(why) = joined {
            map.sim.hold(super::super::ENTRIES);
            if before.is_some() {
                map.sim.closed = before;
            }
            return Err(why.into());
        }
        let crews = t.crew_legs();
        t.migrate(navigation.closed.as_deref(), report, must, relay);
        if let Some(gate) = gate {
            t.check_gate(gate, report);
        }
        if report.stranded.is_empty() {
            t.turn_anew(map);
            if let Err((id, error)) = t.rewalk(&crews, map) {
                report.stranded.push(t.left_out(id, error));
            }
        }
        *owners = map.owners.clone().into();
        let previous = nav.passages.get(&report.id).map_or_else(
            || nav.closed.as_ref() == Some(&report.id),
            |g| g.gate_closed(),
        );
        report.accepted(previous);
        let yards = match report.stranded.is_empty() {
            true => map.check_yards(t),
            false => Ok(()),
        };
        map.sim.hold(super::super::ENTRIES);
        if before.is_some() {
            map.sim.closed = before;
        }
        yards?;
    }
    Ok(())
}

fn prepare_edit(
    stage: &mut Stage<'_>,
    action: Action,
    mut prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &Store,
) -> Result<Update, Denied> {
    let Stage {
        nav,
        header,
        revision,
        ..
    } = *stage;
    if takes_out(&action)
        && let Action::VacateSite { id }
        | Action::ConnectSite { id, .. }
        | Action::RefitSite(RefitSite { id, .. }) = &action
    {
        let stands = !matches!(action, Action::VacateSite { .. });
        let_go(&mut prepared, id, store.edits, stands)?;
    }
    let trial = prepared.as_ref().map(|p| &p.trial);
    // Past-fork tails still use their old profiles and save guards.
    let owners = (prepared.as_ref()).map_or(Owners([0; 64]), |p| (*p.owners).clone());
    let mut map = Map::new(sim, store, nav, revision, owners);
    let site_change = match &action {
        Action::RefitSite(edit) => {
            let Plot::Building { site, .. } = &store.plots[&edit.id] else {
                unreachable!("staged building")
            };
            Some(SiteChange::Refit {
                door: site.door.expect("building"),
                turn: site.turn,
                // The body's size, as the refit sets it.
                size: site.body().size.to_array(),
                shell: site.shape(),
                wings_removed: Vec::new(),
            })
        }
        Action::MoveSite { id, .. } | Action::PlaceSite { id, .. } => {
            let at = stage.fitted.as_ref().expect("fitted plot").paths[id]
                .center
                .to_array();
            let turn = store.plots[id].site().expect("staged building").turn;
            Some(match &action {
                Action::PlaceSite { role, .. } => SiteChange::Place(*role, at, turn),
                _ => SiteChange::Move(at, turn),
            })
        }
        Action::VacateSite { .. } => Some(SiteChange::Vacate),
        Action::ConnectSite { connected, .. } => Some(SiteChange::Connect(*connected)),
        _ => None,
    };
    let (navigation, mut report, change) = match action {
        Action::VacateSite { id } => {
            let mut paths = nav.paths.clone();
            paths.remove(&id);
            (
                nav.rebuild(nav.layout(), paths, nav.closed.clone())?,
                RoadClosure::new(id, false),
                RoadChange::Closure,
            )
        }
        Action::RefitSite(RefitSite { id, .. })
        | Action::MoveSite { id, .. }
        | Action::ConnectSite { id, .. }
        | Action::PlaceSite { id, .. } => (
            stage.fitted.take().expect("fitted plot"),
            RoadClosure::new(id, false),
            RoadChange::Closure,
        ),
        Action::Road {
            id,
            level,
            points,
            width,
            deck,
        } => (
            map.add_road(header, &id, level, points, width, deck)?,
            RoadClosure::new(id, false),
            RoadChange::Added,
        ),
        Action::RoadWidth { id, width } => {
            let closed = nav.closed.as_ref() == Some(&id);
            (
                map.widen_road(header, &id, width)?,
                RoadClosure::new(id, closed),
                RoadChange::Width(width),
            )
        }
        Action::PinRoad { id, pinned } => {
            let (_, road) = (nav.roads().find(|(name, _)| *name == id)).ok_or("unknown road")?;
            if matches!(road, crate::Road::Native { .. }) {
                return Err("a road fitted to the land always keeps its line".into());
            }
            let mut next = nav.rebuild(nav.layout(), nav.paths.clone(), nav.closed.clone())?;
            if pinned {
                next.pinned.insert(id.clone());
            } else {
                next.pinned.remove(&id);
            }
            let closed = nav.closed.as_ref() == Some(&id);
            (
                next,
                RoadClosure::new(id, closed),
                RoadChange::Pinned(pinned),
            )
        }
        Action::GateClosure { id, action } => {
            let Plot::Barrier { site: gate, .. } = &store.plots[&id] else {
                unreachable!("staged gate")
            };
            let report = RoadClosure::gate(trial, id.clone(), action, &nav.passages[&id])?;
            let mut passages = nav.passages.clone();
            passages.insert(id, gate.clone());
            (
                nav.rebuild_with(
                    nav.layout(),
                    nav.paths.clone(),
                    nav.closed.clone(),
                    passages,
                )?,
                report,
                RoadChange::Closure,
            )
        }
        Action::RoadClosure { id, action } => {
            let known = nav.roads().any(|(name, _)| name == id);
            let report = RoadClosure::plan(trial, nav.closed.as_deref(), known, id, action)?;
            let closed = report.closed.then(|| report.id.clone());
            (
                nav.rebuild(nav.layout(), nav.paths.clone(), closed)?,
                report,
                RoadChange::Closure,
            )
        }
        _ => return Err("not a layout edit".into()),
    };
    let navigation = Arc::new(navigation);
    map.nav = &navigation;
    if matches!(
        site_change,
        Some(
            SiteChange::Move(..)
                | SiteChange::Place(..)
                | SiteChange::Refit { .. }
                | SiteChange::Connect(true)
        )
    ) && navigation.paths[&report.id].road.is_some()
    {
        let loaded = crate::traffic::loaded_approach(&mut map, &report.id)?;
        let blocked = match &loaded.status {
            crate::MotionStatus::Blocked { hit } => Some(format!(
                "loaded approach to {} blocked by {} / {:?}",
                report.id, hit.site, hit.part
            )),
            _ => None,
        };
        if let Some(p) = &mut stage.preview {
            p.loaded = Some(loaded);
        }
        if let Some(error) = blocked {
            return Err(error.into());
        }
    }
    stage.keeps_orders(&mut map)?;
    let id = report.id.clone();
    let comes = site_change.is_some() && stage.preview.is_none();
    let joins = (comes && join::comes(nav, &navigation, &id)).then_some(Joins {
        id: &id,
        people: household(&navigation, stage.header, &id),
        returns: None,
    });
    migrate(
        &mut map,
        &mut prepared,
        &mut report,
        nav,
        Some(&navigation),
        joins,
    )?;
    if let Some(change) = site_change {
        if let Some(no) = report.stranded.first() {
            return Err(cannot_edit(&report.id, no));
        }
        let plot_reach = match &store.plots[&report.id] {
            Plot::Building { site, cover, .. } => {
                // A road that bent round the plot leaves nobody walking its
                // old line through the walls.
                if let Some(Prepared {
                    trial: Trial::Traffic(t),
                    ..
                }) = &prepared
                {
                    t.check_retained_paths(site.padded(0.))?;
                }
                (cover.max - site.center)
                    .max(site.center - cover.min)
                    .max_element() as f32
            }
            _ => 0.,
        };
        return Ok(Update::Site {
            plot_reach,
            navigation,
            prepared,
            id: report.id,
            change,
            rebuilt: Vec::new(),
            dry: None,
        });
    }
    if matches!(change, RoadChange::Width(_) | RoadChange::Pinned(_))
        && let Some(no) = report.stranded.first()
    {
        return Err(cannot_edit(&report.id, no));
    }
    let mut dirty = Vec::new();
    if matches!(change, RoadChange::Added | RoadChange::Width(_)) && report.stranded.is_empty() {
        nav.check_refits(&navigation.graph, &navigation.paths)?;
        dirty = nav.laid.repainted(&navigation.laid, map.sim.side);
        if let Some(Trial::Traffic(t)) = prepared.as_ref().map(|p| &p.trial) {
            t.check_decks(nav.laid.changed(&navigation.laid))?;
        }
    }
    Ok(Update::Edit {
        navigation,
        prepared,
        report,
        change,
        dirty,
    })
}
