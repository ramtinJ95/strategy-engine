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
    Edit {
        navigation: Arc<Navigation>,
        prepared: Option<Prepared>,
        report: RoadClosure,
        added: bool,
    },
}

impl Map<'_> {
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
        let bench = self
            .nav
            .roads()
            .find(|(name, _)| *name == "pass")
            .and_then(|(_, pass)| recipe.baked_bench(pass));
        if recipe.highland_relief().blocks_road(&line, bench) {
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
    mut prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &Store,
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
        return Err("clear the solo walk before editing roads".into());
    }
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
    let (navigation, mut report, added) = match action {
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
    if let Some(Prepared {
        trial: Trial::Traffic(t),
        owners,
    }) = &mut prepared
    {
        map.nav = &navigation;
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
