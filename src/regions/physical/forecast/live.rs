//! Stage one edit against a held tick on the exclusive storage owner.
//! Neither camera eviction nor a refused route can publish half a layout.
mod ground;
use super::{Cost, Map, Navigation, Owners, Prepared, Profiles, Request, Simulation, Store};
use crate::{
    Command, RoadClosure, Session, Trial,
    admission::Footing,
    motion::Reads,
    regions::{
        Action, Carried, Crossing, DoorPath, RefitSite, SitePreview, WallPreview, check_point,
        owner,
        storage::{Header, Plot},
    },
    routes,
    traffic::SupplyMap,
};
use glam::DVec2;
use std::{collections::BTreeMap, sync::Arc};

mod barrier;
mod plots;
mod undo;
use plots::Plots;
pub(in crate::regions) use undo::Undo;

const MAX_PARCEL: f64 = 6.;
const ROAD_PAD: f64 = crate::MAX_BAKED_PARCEL * 0.5
    + crate::Site::LOADING_REACH.max(crate::Site::WHEEL_REACH)
    + routes::ROAD_RADIUS;

pub(in crate::regions) enum SiteChange {
    Refit {
        door: crate::Side,
        size: [f64; 2],
        shell: crate::Archetype,
        /// The walls whose wings the refit took off.
        wings_removed: Vec<crate::Side>,
    },
    Move([f64; 2]),
    Place(crate::Archetype, [f64; 2]),
    Vacate,
}

pub(in crate::regions) enum Update {
    Delivery(Prepared),
    Preview(Box<SitePreview>),
    RoadPreview {
        points: Vec<[f64; 2]>,
        deck: Option<Crossing>,
        crossing: Option<Carried>,
        refusal: Option<String>,
    },
    WallPreview(Box<WallPreview>),
    Undone {
        id: String,
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        dirty: Vec<crate::regions::Key>,
        removed: Vec<String>,
        remaining: usize,
    },
    Site {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        id: String,
        change: SiteChange,
        plot_reach: f32,
        /// Why the site's wheel runs without the race its kit cuts, if so.
        dry: Option<String>,
    },
    Edit {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        report: RoadClosure,
        added: bool,
        /// Regions that draw a gate, road or deck differently now.
        dirty: Vec<crate::regions::Key>,
    },
    /// One edit over several plots, published together.
    Plots {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        added: Vec<String>,
        removed: Vec<String>,
        dirty: Vec<crate::regions::Key>,
        plot_reach: f32,
    },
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
        use crate::network::Routing;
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
        if !natural && (&mut *self).wet(center, center, plan.size)? {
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
        let placed = world.replacement(id, plan.clone())?;
        world.sites.insert(id.into(), placed);
        for (other, _, _, path) in self.nav.paths() {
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
        let path = routes::connect_with_landing(&world, &[], |name| name == id, straight)
            .remove(id)
            .flatten()
            .ok_or("no road approach for this building")?;
        if let Some(p) = preview {
            p.foundation = foundation.clone();
            p.path = path.to_vec();
        }
        if walled(&path) {
            return Err("the path to the road would cross a retaining wall".into());
        }
        if path.iter().any(|p| p.distance(center) > 16.) {
            return Err("building needs a nearby road".into());
        }
        for footing in Footing::site(id, plan)
            .into_iter()
            .chain(supports().map(Footing::area))
        {
            self.on_dug(header, &format!("site {id}"), footing)?;
        }
        self.on_dug(
            header,
            &format!("the road approach to {id}"),
            Footing::path(&path),
        )?;
        let approach = foundation
            .map(|base| self.approach(base, &path).map(Arc::new))
            .transpose()?;
        let mut entry = crate::regions::navigation::Entrance::connected(plan, path, key);
        entry.approach = approach;
        let mut paths = self.nav.paths.clone();
        paths.insert(id.into(), entry);
        let next = self
            .nav
            .rebuild(world.roads, paths, self.nav.closed.clone())?;
        self.nav.check_refits(&next.graph, &next.paths)?;
        if !next
            .paths
            .keys()
            .any(|other| other != id && next.route(id, other).is_ok())
        {
            return Err(format!("{id} would have no route to another building"));
        }
        Ok(next)
    }

    /// Judge a road's name and ground. True when it meets water, which only
    /// a crossing carries it over.
    fn road_ground(&mut self, header: &Header, id: &str, line: &[DVec2]) -> Result<bool, String> {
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
        for &p in line {
            check_point(self.sim.side, p)?;
        }
        for pair in line.windows(2) {
            if (&mut *self).wet(pair[0], pair[1], DVec2::splat(2. * routes::ROAD_RADIUS))? {
                return Ok(true);
            }
        }
        if header.relief().blocks_road(line, self.nav.bench) {
            return Err("road would enter an ungraded relief band".into());
        }
        self.on_dug(header, &format!("road {id}"), Footing::road(line))?;
        Ok(false)
    }

    fn road_start(&mut self, header: &Header, id: &str, at: DVec2) -> Result<(), String> {
        // A zero-length footprint checks the first cap without inventing
        // a direction or adding a degenerate edge to the network.
        let cap = crate::Road::Plain(vec![at, at]);
        if self.road_ground(header, id, &cap)? {
            return Err(WET.into());
        }
        let lo = owner(self.sim.side, at - ROAD_PAD);
        let hi = owner(self.sim.side, at + ROAD_PAD);
        for x in lo[0]..=hi[0] {
            for z in lo[1]..=hi[1] {
                if let Some((name, _)) = self
                    .page([x, z])?
                    .sites
                    .iter()
                    .find(|(_, site)| site.bars(&cap))
                {
                    return Err(format!("road would cross site {name}"));
                }
            }
        }
        Ok(())
    }

    fn add_road(
        &mut self,
        header: &Header,
        id: &str,
        level: Option<String>,
        points: Vec<[f64; 2]>,
        deck: Option<Crossing>,
    ) -> Result<Navigation, String> {
        if !(2..=32).contains(&points.len()) {
            return Err("a streamed road needs 2..32 points".into());
        }
        let relief = header.relief();
        let line: Vec<DVec2> = points.iter().copied().map(DVec2::from).collect();
        let side = self.sim.side;
        let kit = match (self.road_ground(header, id, &line)?, deck) {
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
                    match self.add_road(header, id, level.clone(), points.clone(), deck) {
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
        // Include projecting attachments across the seam. Site::blocks
        // checks the exact reservation on the fitted side.
        let pad = ROAD_PAD;
        let [x0, z0] = owner(side, lo - pad);
        let [x1, z1] = owner(side, hi + pad);
        for x in x0..=x1 {
            for z in z0..=z1 {
                for (name, site) in &self.page([x, z])?.sites {
                    if site.blocks(&line)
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
                edit.execute(Command::Road {
                    id: id.into(),
                    level,
                    points,
                    earthwork: None,
                    deck: None,
                })?;
                let laid = self.nav.laid.ground.clone();
                laid.filter(|f| !f.decks.is_empty())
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
        let closed = self.nav.closed.clone();
        let Some(ground) = ground else {
            return self.nav.rebuild(edit.world.roads, paths, closed);
        };
        // Closed pavement reopens as it is, so its legs are judged too.
        let open = (self.nav)
            .rebuild(edit.world.roads, paths, None)?
            .on(ground)?;
        if closed.is_none() {
            return Ok(open);
        }
        let mut next = self.nav.rebuild(open.layout(), open.paths, closed)?;
        next.laid = open.laid;
        Ok(next)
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
    let mut stage = Stage {
        nav,
        header,
        revision,
        preview: None,
        fitted: None,
    };
    if matches!(action, Action::UndoLayout {}) {
        return Undo::apply(store, sim, nav, revision, prepared);
    }
    if let Action::PreviewRoad { id, points, deck } = action {
        let mut crossing = None;
        let fit = if let [point] = points.as_slice() {
            stage
                .map(sim, store)
                .road_start(header, &id, DVec2::from(*point))
        } else {
            // Validate every prefix exactly like a finished stroke, including
            // door paths and active loads. Never publish its tentative routes.
            let stroke = Action::Road {
                id: id.clone(),
                points: points.clone(),
                level: None,
                deck: deck.clone(),
            };
            prepare_layout(&mut stage, stroke, prepared, sim, store).and_then(|result| {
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
        };
        return Ok(Update::RoadPreview {
            points,
            deck,
            crossing,
            refusal: fit.err(),
        });
    }
    let preview = if let Action::PreviewWall { edit } = &action {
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
        let fit = planned
            .and_then(|plan| plots::preview(&stage, &plan, prepared, sim, store, &mut doors));
        return Ok(Update::WallPreview(Box::new(WallPreview {
            edit: edit.clone(),
            refusal: fit.err(),
            doors,
            roads,
        })));
    }
    let inverse = Undo::capture(&action, nav, store, revision);
    let action = if let Action::PreviewSite { edit } = action {
        let commit = edit.clone().into();
        stage.preview = Some(Box::new(SitePreview::new(edit)));
        commit
    } else {
        action
    };
    let result = prepare_layout(&mut stage, action, prepared, sim, store);
    if let Some(mut preview) = stage.preview {
        preview.refusal = result.err();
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
        undo.record(store);
    }
    result
}

struct Stage<'a> {
    nav: &'a Navigation,
    /// The package's source and the land under it now.
    header: &'a Header,
    revision: i64,
    preview: Option<Box<SitePreview>>,
    fitted: Option<Navigation>,
}

impl<'a> Stage<'a> {
    /// Reads of the live layout, with no path or page charged to it yet.
    fn map<'m>(&self, sim: &'m mut Simulation, store: &'m Store) -> Map<'m>
    where
        'a: 'm,
    {
        Map {
            sim,
            store,
            nav: self.nav,
            revision: self.revision,
            cost: Cost::default(),
            owners: Owners([0; 64]),
        }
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
) -> Result<Update, String> {
    let Stage {
        nav,
        header,
        revision,
        ..
    } = *stage;
    let recipe = header.recipe;
    if let Action::Supply { plan } = action {
        return Request::Supply(plan)
            .run(sim, store, nav, revision)
            .map(Update::Delivery);
    }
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
            let mut plan = (**nav.gates.get(id).ok_or("unknown gate")?).clone();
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
        } => {
            crate::validate_id(id)?;
            let at = DVec2::from(*center);
            check_point(sim.side, at)?;
            if store.has_site(id).map_err(|e| e.to_string())?
                || nav.roads().any(|(name, _)| name == id)
            {
                return Err(format!("{id} is already in use"));
            }
            if nav.paths.len() >= 16 {
                return Err("at most 16 streamed buildings".into());
            }
            let site = nav.new_building(id, recipe.seed, *role, at, *door)?;
            let plot = stage.building(sim, store, id, site, None, true)?;
            (id.clone(), owner(sim.side, at), plot)
        }
        Action::MoveSite { id, .. }
        | Action::VacateSite { id }
        | Action::RefitSite(RefitSite { id, .. }) => {
            let key = nav
                .paths
                .get(id)
                .ok_or("choose a building with a door")?
                .owner;
            let plot = if matches!(action, Action::VacateSite { .. }) {
                if matches!(trial, Some(Trial::Traffic(t)) if t.site_in_use(id)) {
                    return Err(format!("{id} is occupied by a delivery or production job"));
                }
                if matches!(trial, Some(Trial::Traffic(t)) if t.references_site(id)) {
                    return Err(format!("{id} is still part of the current trial"));
                }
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
                if let Action::MoveSite { center, door, .. } = &action {
                    check_point(sim.side, (*center).into())?;
                    wings_removed = plan.relocate(*center, *door, recipe.seed)?;
                } else if let Action::RefitSite(edit) = &action {
                    wings_removed = edit.apply(&mut plan, recipe.seed)?;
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
            return Err(format!("{id} is occupied by a delivery or production job"));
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
            Err(e) => result = Err(e.to_string()),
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
        if !report.closed && store.plots[&id].baked().is_some() {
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
        }
    }

    pub(in crate::regions) fn fit(&mut self, site: crate::Site) {
        let b = site.setback();
        self.reserved = Some([b.min, b.max]);
        self.plan = Some(site);
    }
}

impl crate::Site {
    pub(in crate::regions) fn relocate(
        &mut self,
        center: [f64; 2],
        door: Option<crate::Side>,
        seed: u32,
    ) -> Result<Vec<crate::Side>, String> {
        let removed = if door.is_some() && self.door != door {
            RefitSite {
                id: String::new(),
                door,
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
        if self.door.is_none() && self.size.is_none() && self.role.is_none() {
            return Err("choose a door side, size or shell".into());
        }
        let old = std::mem::replace(site, site.body().into_owned());
        if let Some(side) = self.door {
            site.door = Some(side);
        }
        if let Some(size) = self.size {
            if !size.iter().all(|v| (4.0..=MAX_PARCEL).contains(v)) {
                return Err("streamed buildings require 4..6 m on each side".into());
            }
            site.size = size.into();
        }
        if let Some(role) = self.role {
            fit_shell(site, role, seed)?;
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

// Fit the river kit before any footprint or loaded-path check. The lantern
// belongs to the loading store, not to the underlying plot.
fn fit_shell(site: &mut crate::Site, role: crate::Archetype, seed: u32) -> Result<(), String> {
    let kit = crate::kit::kit()?;
    let seed = site.asset_seed.unwrap_or(seed);
    if role == crate::Archetype::Store {
        site.landmark = Some(crate::Landmark::Lantern);
        kit.loading_store(site, seed);
    } else {
        site.landmark = None;
        kit.roll(site, role, seed);
    }
    Ok(())
}

impl Navigation {
    pub(in crate::regions) fn new_building(
        &self,
        id: &str,
        seed: u32,
        role: crate::Archetype,
        at: DVec2,
        facing: Option<crate::Side>,
    ) -> Result<crate::Site, String> {
        use crate::Side;
        // Roll once per identity: a hovering shell must not change style each metre.
        let seed = id.bytes().fold(seed, |seed, byte| {
            seed.wrapping_mul(16_777_619) ^ u32::from(byte)
        });
        let nearest = self
            .roads()
            .map(|(_, road)| routes::closest(at, road))
            .min_by(|a, b| at.distance(*a).total_cmp(&at.distance(*b)))
            .ok_or("place a road first")?;
        let d = nearest - at;
        let door = if d.x.abs() >= d.y.abs() {
            if d.x < 0. { Side::West } else { Side::East }
        } else if d.y < 0. {
            Side::North
        } else {
            Side::South
        };
        let mut site = crate::Site::new(at.to_array(), [5., 5.], Some(facing.unwrap_or(door)));
        site.door_angle = Some(90.);
        fit_shell(&mut site, role, seed)?;
        crate::validate_site(&site)?;
        Ok(site)
    }
}

fn migrate(
    map: &mut Map<'_>,
    prepared: &mut Option<Prepared>,
    report: &mut RoadClosure,
    nav: &Navigation,
) {
    let navigation = map.nav;
    if let Some(Prepared {
        trial: Trial::Traffic(t),
        owners,
    }) = prepared
    {
        let mut profiles = Profiles::new(map);
        t.migrate(navigation.closed.as_deref(), report, |leg, avoid| {
            if avoid.is_some() {
                return Err("per-crew road avoidance is unavailable".into());
            }
            let (from, to, width) = leg.endpoints();
            profiles.leg(from, to, width)
        });
        *owners = map.owners.clone().into();
        if report.closed
            && let Some(gate) = navigation.gates.get(&report.id)
        {
            t.check_gate(gate, report);
        }
        let previous = nav.gates.get(&report.id).map_or_else(
            || nav.closed.as_ref() == Some(&report.id),
            |g| g.gate_closed(),
        );
        report.accepted(previous);
    }
}

fn prepare_edit(
    stage: &mut Stage<'_>,
    action: Action,
    mut prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &Store,
) -> Result<Update, String> {
    let Stage {
        nav,
        header,
        revision,
        ..
    } = *stage;
    let trial = prepared.as_ref().map(|p| &p.trial);
    let mut map = Map {
        sim,
        store,
        nav,
        revision,
        cost: Cost::default(),
        // Past-fork tails still use their old profiles and save guards.
        owners: prepared
            .as_ref()
            .map_or(Owners([0; 64]), |p| (*p.owners).clone()),
    };
    let site_change = match &action {
        Action::RefitSite(edit) => {
            let Plot::Building { site, .. } = &store.plots[&edit.id] else {
                unreachable!("staged building")
            };
            Some(SiteChange::Refit {
                door: site.door.expect("building"),
                // The body's size, as the refit sets it.
                size: site.body().size.to_array(),
                shell: site
                    .construction
                    .map_or(crate::Archetype::House, |c| c.archetype),
                wings_removed: Vec::new(),
            })
        }
        Action::MoveSite { id, .. } | Action::PlaceSite { id, .. } => {
            let at = stage.fitted.as_ref().expect("fitted plot").paths[id]
                .center
                .to_array();
            Some(match &action {
                Action::PlaceSite { role, .. } => SiteChange::Place(*role, at),
                _ => SiteChange::Move(at),
            })
        }
        Action::VacateSite { .. } => Some(SiteChange::Vacate),
        _ => None,
    };
    let (navigation, mut report, added) = match action {
        Action::VacateSite { id } => {
            let mut paths = nav.paths.clone();
            paths.remove(&id);
            (
                nav.rebuild(nav.layout(), paths, nav.closed.clone())?,
                RoadClosure::new(id, false),
                false,
            )
        }
        Action::RefitSite(RefitSite { id, .. })
        | Action::MoveSite { id, .. }
        | Action::PlaceSite { id, .. } => (
            stage.fitted.take().expect("fitted plot"),
            RoadClosure::new(id, false),
            false,
        ),
        Action::Road {
            id,
            level,
            points,
            deck,
        } => (
            map.add_road(header, &id, level, points, deck)?,
            RoadClosure::new(id, false),
            true,
        ),
        Action::GateClosure { id, action } => {
            let Plot::Barrier { site: gate, .. } = &store.plots[&id] else {
                unreachable!("staged gate")
            };
            let report = RoadClosure::gate(trial, id.clone(), action, &nav.gates[&id])?;
            let mut gates = nav.gates.clone();
            gates.insert(id, gate.clone());
            (
                nav.rebuild_with_gates(nav.layout(), nav.paths.clone(), nav.closed.clone(), gates)?,
                report,
                false,
            )
        }
        Action::RoadClosure { id, action } => {
            let known = nav.roads().any(|(name, _)| name == id);
            let report = RoadClosure::plan(trial, nav.closed.as_deref(), known, id, action)?;
            let closed = report.closed.then(|| report.id.clone());
            (
                nav.rebuild(nav.layout(), nav.paths.clone(), closed)?,
                report,
                false,
            )
        }
        _ => return Err("not a layout edit".into()),
    };
    map.nav = &navigation;
    if matches!(
        site_change,
        Some(SiteChange::Move(_) | SiteChange::Place(..) | SiteChange::Refit { .. })
    ) {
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
            return Err(error);
        }
    }
    migrate(&mut map, &mut prepared, &mut report, nav);
    if let Some(change) = site_change {
        if let Some(no) = report.stranded.first() {
            return Err(format!("cannot edit {}: {}", report.id, no.error));
        }
        let plot_reach = match &store.plots[&report.id] {
            Plot::Building { site, cover, .. } => (cover.max - site.center)
                .max(site.center - cover.min)
                .max_element() as f32,
            _ => 0.,
        };
        return Ok(Update::Site {
            plot_reach,
            navigation: Arc::new(navigation),
            prepared,
            id: report.id,
            change,
            dry: None,
        });
    }
    let mut dirty = Vec::new();
    if added && report.stranded.is_empty() {
        nav.check_refits(&navigation.graph, &navigation.paths)?;
        dirty = nav.laid.repainted(&navigation.laid, map.sim.side);
        if let Some(Trial::Traffic(t)) = prepared.as_ref().map(|p| &p.trial) {
            t.check_decks(nav.laid.changed(&navigation.laid))?;
        }
    }
    Ok(Update::Edit {
        navigation: Arc::new(navigation),
        prepared,
        report,
        added,
        dirty,
    })
}
