//! Stage one edit against a held tick on the exclusive storage owner.
//! Neither camera eviction nor a refused route can publish half a layout.
use super::{Cost, Map, Navigation, Owners, Prepared, Profiles, Request, Simulation, Store};
use crate::{
    Command, Recipe, RoadClosure, Session, Trial,
    motion::Reads,
    regions::{Action, RefitSite, SitePreview, check_point, owner, storage::Plot},
    routes,
    traffic::SupplyMap,
};
use glam::DVec2;
use std::{collections::BTreeMap, sync::Arc};

const MAX_PARCEL: f64 = 6.;

pub(in crate::regions) enum SiteChange {
    Refit {
        door: crate::Side,
        size: [f64; 2],
        shell: crate::Archetype,
    },
    Move([f64; 2]),
    Place(crate::Archetype, [f64; 2]),
    Vacate,
}

pub(in crate::regions) enum Update {
    Delivery(Prepared),
    Preview(Box<SitePreview>),
    Site {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        id: String,
        change: SiteChange,
    },
    Edit {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        report: RoadClosure,
        added: bool,
        gate_owner: Option<crate::regions::Key>,
    },
}

impl Map<'_> {
    /// The ground this package was baked on after its road beds were dug:
    /// the same final ground the resident world judges edits against.
    fn dug(&mut self, recipe: Recipe) -> Result<Option<Arc<crate::terrain::Field>>, String> {
        if let Some(ground) = &self.sim.ground {
            return Ok(ground.clone());
        }
        let roads = self.nav.layout();
        let races = self.store.baked_races();
        // Beds and races are derived again from the base land, which only
        // a resident-supported side can build.
        let ground = if !races.is_empty() || roads.values().any(crate::Road::shapes_ground) {
            if Recipe::bake_only(recipe.side) {
                return Err("dug ground needs a resident-supported side".into());
            }
            let mut world = recipe.build()?;
            world.roads = roads;
            // The package's races are the ones it baked, never what today's
            // kit would dig; only a site's race shapes the ground.
            world.sites.retain(|id, _| races.contains(id));
            if let Some(id) = races.iter().find(|id| {
                !world
                    .sites
                    .get(*id)
                    .is_some_and(crate::PlacedSite::shapes_ground)
            }) {
                return Err(format!(
                    "baked race of {id} is not in its recipe; bake again"
                ));
            }
            world.reshape()?;
            Some(Arc::new(world.relief.ok_or("road beds need relief")?))
        } else {
            None
        };
        self.sim.ground = Some(ground.clone());
        Ok(ground)
    }

    // Refuse a streamed edit standing on ground a road bed moved.
    fn on_dug(
        &mut self,
        recipe: Recipe,
        what: &str,
        line: &[DVec2],
        reach: f64,
    ) -> Result<(), String> {
        match self
            .dug(recipe)?
            .and_then(|f| f.moved_near(line, reach).cloned())
        {
            Some(bed) => Err(crate::admission::moved_under(&bed, what)),
            None => Ok(()),
        }
    }

    fn bench(&self, recipe: Recipe) -> Option<crate::Bench> {
        self.nav
            .roads()
            .find(|(name, _)| *name == "pass")
            .and_then(|(_, pass)| recipe.baked_bench(pass))
    }

    fn refit_site(
        &mut self,
        recipe: Recipe,
        id: &str,
        center: DVec2,
        preview: Option<&mut SitePreview>,
    ) -> Result<Navigation, String> {
        use crate::network::Routing;
        let side = self.sim.side;
        let key = owner(side, center);
        let mut world = crate::World {
            roads: self.nav.layout(),
            ..Default::default()
        };
        world.on_graded_plan(recipe.highland_relief(), self.bench(recipe));
        // Keep a full parcel of neighbours beyond the local approach search.
        // Include adjacent owners even though the move itself cannot change one.
        let [x0, z0] = owner(side, center - 24.);
        let [x1, z1] = owner(side, center + 24.);
        for x in x0..=x1 {
            for z in z0..=z1 {
                for (name, site) in &self.page([x, z])?.sites {
                    if (site.center - center).abs().max_element() <= 24. {
                        world.sites.insert(name.clone(), site.clone());
                    }
                }
            }
        }
        let site = &world.sites[id];
        // The baked side-owner index is immutable. No new roof or wheel
        // overhang may need a neighbour to discover this building.
        let bounds = routes::projection(site.model.bounds).expanded(crate::network::EPS);
        for p in [bounds.min, bounds.max] {
            check_point(side, p)?;
            if owner(side, p) != key {
                return Err("keep the entire building within one region".into());
            }
        }
        if recipe.highland_relief().conflicts(site, self.bench(recipe)) {
            return Err("building requires graded ground".into());
        }
        let plot = site.setback();
        let mid = (plot.min + plot.max) * 0.5;
        if (&mut *self).wet(mid, mid, plot.max - plot.min)? {
            return Err("building would overlap water".into());
        }
        world.replacement(id, site.plan.clone())?;
        for (other, _, _, path) in self.nav.paths() {
            if other != id && path.is_some_and(|p| site.obstructs(p, routes::PATH_RADIUS)) {
                return Err(format!("building would block the approach to {other}"));
            }
        }
        let path = routes::connect_where(&world, &[], |name| name == id)
            .remove(id)
            .flatten()
            .ok_or("no road approach for this building")?;
        if let Some(p) = preview {
            p.path = path.to_vec();
        }
        if path.iter().any(|p| p.distance(center) > 16.) {
            return Err("building needs a nearby road".into());
        }
        let parcel = site.parcel(2.);
        if let Some(bed) = self
            .dug(recipe)?
            .and_then(|f| f.moved_in(parcel, |_| false).cloned())
        {
            return Err(crate::admission::moved_under(&bed, &format!("site {id}")));
        }
        self.on_dug(
            recipe,
            &format!("the road approach to {id}"),
            &path,
            routes::PATH_RADIUS,
        )?;
        let mut paths = self.nav.paths.clone();
        paths.insert(
            id.into(),
            crate::regions::navigation::Entrance::connected(site, path, key),
        );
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

    fn add_road(
        &mut self,
        recipe: Recipe,
        id: &str,
        level: Option<String>,
        points: Vec<[f64; 2]>,
    ) -> Result<Navigation, String> {
        crate::validate_id(id)?;
        if self.nav.roads().any(|(name, _)| name == id) {
            return Err(format!("road {id} already exists"));
        }
        if self.store.has_site(id).map_err(|e| e.to_string())? {
            return Err("id already used by a site".into());
        }
        if !(2..=32).contains(&points.len()) {
            return Err("a streamed road needs 2..32 points".into());
        }
        let line: Vec<DVec2> = points.iter().copied().map(DVec2::from).collect();
        let side = self.sim.side;
        for &p in &line {
            check_point(side, p)?;
        }
        // Plain roads, unlike native ribbons, need a graded strip. Check
        // the same relief plan as the resident editor without baking it.
        if recipe
            .highland_relief()
            .blocks_road(&line, self.bench(recipe))
        {
            return Err("road would enter an ungraded relief band".into());
        }
        self.on_dug(recipe, &format!("road {id}"), &line, routes::ROAD_RADIUS)?;
        let mut edit = Session::default();
        edit.world.roads = self.nav.layout();
        edit.world
            .on_graded_plan(recipe.highland_relief(), self.bench(recipe));

        // An added stroke can only shorten an approach. Bound every possible
        // improvement by the old length; keep more distant paths untouched.
        let mut affected = BTreeMap::new();
        let mut lo = line.iter().copied().reduce(DVec2::min).unwrap();
        let mut hi = line.iter().copied().reduce(DVec2::max).unwrap();
        for (name, entry) in &self.nav.paths {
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
        let pad = MAX_PARCEL * 0.5
            + crate::Site::LOADING_REACH.max(crate::Site::WHEEL_REACH)
            + routes::ROAD_RADIUS;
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
        edit.execute(Command::Road {
            id: id.into(),
            level,
            points,
            earthwork: None,
        })?;
        for pair in line.windows(2) {
            if (&mut *self).wet(pair[0], pair[1], DVec2::splat(2. * routes::ROAD_RADIUS))? {
                return Err("road would cross water".into());
            }
        }
        let mut paths = self.nav.paths.clone();
        if !affected.is_empty() {
            for (name, path) in
                routes::connect_where(&edit.world, &[], |name| affected.contains_key(name))
            {
                if let Some(path) = &path {
                    let what = format!("the road approach to {name}");
                    self.on_dug(recipe, &what, path, routes::PATH_RADIUS)?;
                }
                paths.get_mut(name).expect("known entrance").road = path;
            }
        }
        self.nav
            .rebuild(edit.world.roads, paths, self.nav.closed.clone())
    }
}

pub(in crate::regions) fn prepare(
    action: Action,
    prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
    nav: &Navigation,
    recipe: Recipe,
    revision: i64,
) -> Result<Update, String> {
    let mut stage = Stage {
        nav,
        recipe,
        revision,
        preview: None,
    };
    let action = if let Action::PreviewSite { edit } = action {
        let commit = edit.clone().into();
        stage.preview = Some(Box::new(SitePreview {
            edit,
            plan: None,
            reserved: None,
            path: Vec::new(),
            loaded: None,
            refusal: None,
        }));
        commit
    } else {
        action
    };
    let result = prepare_layout(&mut stage, action, prepared, sim, store);
    if let Some(mut preview) = stage.preview {
        preview.refusal = result.err();
        return Ok(Update::Preview(preview));
    }
    result
}

struct Stage<'a> {
    nav: &'a Navigation,
    recipe: Recipe,
    revision: i64,
    preview: Option<Box<SitePreview>>,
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
        recipe,
        revision,
        ..
    } = *stage;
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
    let (id, key, plot) = match &action {
        Action::GateClosure { id, action } => {
            let mut plan = (**nav.gates.get(id).ok_or("unknown gate")?).clone();
            let key = owner(sim.side, plan.center);
            plan.set_gate_closed(matches!(action, crate::ClosureAction::Close));
            (id.clone(), key, Plot::Gate(Arc::new(plan)))
        }
        Action::PlaceSite { id, role, center } => {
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
            let seed = id
                .bytes()
                .chain(center.iter().flat_map(|x| x.to_le_bytes()))
                .fold(recipe.seed, |seed, byte| {
                    seed.wrapping_mul(16_777_619) ^ u32::from(byte)
                });
            let site = new_building(nav, seed, *role, at)?;
            (id.clone(), owner(sim.side, at), Plot::Placed(site))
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
                if let Action::MoveSite { center, .. } = &action {
                    plan.center = DVec2::from(*center);
                    check_point(sim.side, plan.center)?;
                } else if let Action::RefitSite(edit) = &action {
                    edit.apply(&mut plan, recipe.seed)?;
                }
                if matches!(store.plots.get(id), Some(Plot::Placed(_))) {
                    Plot::Placed(plan)
                } else {
                    Plot::Edited(plan)
                }
            };
            (id.clone(), key, plot)
        }
        _ => return prepare_edit(stage, action, prepared, sim, store),
    };
    if let Plot::Edited(site) | Plot::Placed(site) = &plot {
        if let Some(p) = &mut stage.preview {
            let b = site.setback();
            p.reserved = Some([b.min, b.max]);
            p.plan = Some(site.clone());
        }
        if matches!(trial, Some(Trial::Traffic(t)) if t.site_in_use(&id)) {
            return Err(format!("{id} is occupied by a delivery or production job"));
        }
        if owner(sim.side, site.center) != key {
            return Err("keep the building in its original region".into());
        }
        if let Some(Trial::Traffic(t)) = trial {
            t.check_retained_paths(site)?;
        }
    }
    // Only the storage owner can observe this candidate. Compile every
    // profile against it, then publish once or restore the previous plot.
    let old = store.plots.insert(id.clone(), plot);
    sim.pages.retain(|p| p.key != key);
    let mut result = prepare_edit(stage, action, prepared, sim, store);
    if let Ok(Update::Edit {
        report, gate_owner, ..
    }) = &mut result
        && stage.preview.is_none()
        && report.stranded.is_empty()
    {
        *gate_owner = Some(key);
        if !report.closed {
            store.plots.remove(&id);
        }
    } else if stage.preview.is_some() || !matches!(result, Ok(Update::Site { .. })) {
        store.plots.remove(&id);
        if let Some(old) = old {
            store.plots.insert(id, old);
        }
        sim.pages.retain(|p| p.key != key);
    } else if matches!(old, Some(Plot::Placed(_))) && matches!(store.plots[&id], Plot::Vacant) {
        // Only a baked building needs a tombstone.
        store.plots.remove(&id);
    }
    result
}

impl RefitSite {
    fn apply(&self, site: &mut crate::Site, seed: u32) -> Result<(), String> {
        if self.door.is_none() && self.size.is_none() && self.role.is_none() {
            return Err("choose a door side, size or shell".into());
        }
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
        crate::validate_site(site)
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

fn new_building(
    nav: &Navigation,
    seed: u32,
    role: crate::Archetype,
    at: DVec2,
) -> Result<crate::Site, String> {
    use crate::Side;
    let nearest = nav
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
    let mut site = crate::Site::new(at.to_array(), [5., 5.], Some(door));
    site.door_angle = Some(90.);
    fit_shell(&mut site, role, seed)?;
    crate::validate_site(&site)?;
    Ok(site)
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
        recipe,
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
            let (Plot::Edited(site) | Plot::Placed(site)) = &store.plots[&edit.id] else {
                unreachable!("staged building")
            };
            Some(SiteChange::Refit {
                door: site.door.expect("building"),
                size: site.size.to_array(),
                shell: site
                    .construction
                    .map_or(crate::Archetype::House, |c| c.archetype),
            })
        }
        Action::MoveSite { center, .. } => Some(SiteChange::Move(*center)),
        Action::PlaceSite { role, center, .. } => Some(SiteChange::Place(*role, *center)),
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
        Action::RefitSite(RefitSite { id, .. }) => (
            map.refit_site(
                recipe,
                &id,
                nav.paths[&id].center,
                stage.preview.as_deref_mut(),
            )?,
            RoadClosure::new(id, false),
            false,
        ),
        Action::MoveSite { id, center } | Action::PlaceSite { id, center, .. } => (
            map.refit_site(recipe, &id, center.into(), stage.preview.as_deref_mut())?,
            RoadClosure::new(id, false),
            false,
        ),
        Action::Road { id, level, points } => (
            map.add_road(recipe, &id, level, points)?,
            RoadClosure::new(id, false),
            true,
        ),
        Action::GateClosure { id, action } => {
            let Plot::Gate(gate) = &store.plots[&id] else {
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
    if let Some(Prepared {
        trial: Trial::Traffic(t),
        owners,
    }) = &mut prepared
    {
        let mut profiles = Profiles::new(&mut map);
        t.migrate(navigation.closed.as_deref(), &mut report, |leg, avoid| {
            if avoid.is_some() {
                return Err("per-crew road avoidance is unavailable".into());
            }
            let (from, to, width) = leg.endpoints();
            profiles.leg(from, to, width)
        });
        *owners = map.owners.into();
        if report.closed
            && let Some(gate) = navigation.gates.get(&report.id)
        {
            t.check_gate(gate, &mut report);
        }
        let previous = nav.gates.get(&report.id).map_or_else(
            || nav.closed.as_ref() == Some(&report.id),
            |g| g.gate_closed(),
        );
        report.accepted(previous);
    }
    if let Some(change) = site_change {
        if let Some(no) = report.stranded.first() {
            return Err(format!("cannot edit {}: {}", report.id, no.error));
        }
        return Ok(Update::Site {
            navigation: Arc::new(navigation),
            prepared,
            id: report.id,
            change,
        });
    }
    if added && report.stranded.is_empty() {
        nav.check_refits(&navigation.graph, &navigation.paths)?;
    }
    Ok(Update::Edit {
        navigation: Arc::new(navigation),
        prepared,
        report,
        added,
        gate_owner: None,
    })
}
