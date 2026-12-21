//! Stage one edit against a held tick on the exclusive storage owner.
//! Neither camera eviction nor a refused route can publish half a layout.
use super::{Cost, Map, Navigation, Owners, Prepared, Profiles, Request, Simulation, Store};
use crate::{
    Command, Recipe, RoadClosure, Session, Trial,
    motion::Reads,
    regions::{Action, check_point, owner},
    routes,
    traffic::SupplyMap,
};
use glam::DVec2;
use std::{collections::BTreeMap, sync::Arc};

pub(in crate::regions) enum Update {
    Delivery(Prepared),
    Move {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        id: String,
        center: [f64; 2],
    },
    Edit {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        report: RoadClosure,
        added: bool,
    },
}

impl Map<'_> {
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
    ) -> Result<Navigation, String> {
        use crate::network::Routing;
        let side = self.sim.side;
        let key = self.nav.paths[id].owner;
        let mut world = crate::World {
            roads: self.nav.layout(),
            ..Default::default()
        };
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
                return Err("keep the entire building inside its original region".into());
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
        if path.iter().any(|p| p.distance(center) > 16.) {
            return Err("building needs a nearby road".into());
        }
        let mut paths = self.nav.paths.clone();
        let entry = paths.get_mut(id).expect("known building");
        entry.line = site.entrance().expect("building");
        entry.road = Some(path);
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
        let mut edit = Session::default();
        edit.world.roads = self.nav.layout();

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
        // Include owners across the seam even if only a mill wheel or
        // setback reaches the stroke. Site::blocks checks the actual side.
        let pad = crate::regions::storage::MAX_PARCEL * 0.5
            + crate::Site::WHEEL_REACH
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
    if let Action::MoveSite { ref id, center } = action {
        let center = DVec2::from(center);
        check_point(sim.side, center)?;
        let key = nav
            .paths
            .get(id)
            .ok_or("choose a building with a door")?
            .owner;
        if owner(sim.side, center) != key {
            return Err("keep the building in its original region".into());
        }
        if matches!(trial, Some(Trial::Traffic(t)) if t.site_in_use(id)) {
            return Err(format!("{id} is occupied by a delivery or production job"));
        }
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
        plan.center = center;
        // Only this worker can read the overlay. Stage before compiling
        // physical profiles; a refused migration rolls back even a second move.
        let id = id.clone();
        let old = store.moved.insert(id.clone(), plan);
        sim.pages.retain(|p| p.key != key);
        let result = prepare_edit(action, prepared, sim, store, nav, recipe, revision);
        if result.is_err() {
            store.moved.remove(&id);
            if let Some(old) = old {
                store.moved.insert(id, old);
            }
            sim.pages.retain(|p| p.key != key);
        }
        return result;
    }
    prepare_edit(action, prepared, sim, store, nav, recipe, revision)
}

fn prepare_edit(
    action: Action,
    mut prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &Store,
    nav: &Navigation,
    recipe: Recipe,
    revision: i64,
) -> Result<Update, String> {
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
    let mut moved = None;
    let (navigation, mut report, added) = match action {
        Action::MoveSite { id, center } => {
            moved = Some(center);
            (
                map.refit_site(recipe, &id, center.into())?,
                RoadClosure::new(id, false),
                false,
            )
        }
        Action::Road { id, level, points } => (
            map.add_road(recipe, &id, level, points)?,
            RoadClosure::new(id, false),
            true,
        ),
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
    if moved.is_some() {
        crate::traffic::check_loaded_approach(&mut map, &report.id)?;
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
        report.accepted(nav.closed.as_deref());
    }
    if let Some(center) = moved {
        if let Some(no) = report.stranded.first() {
            return Err(format!("cannot move {}: {}", report.id, no.error));
        }
        return Ok(Update::Move {
            navigation: Arc::new(navigation),
            prepared,
            id: report.id,
            center,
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
    })
}
