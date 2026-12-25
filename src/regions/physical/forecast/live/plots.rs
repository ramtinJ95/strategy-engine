//! One layout edit over several plots. Whatever lays them, the storage
//! owner stages every plot, compiles the delivery against all of them at
//! once and publishes all or none, with a single inverse.
use super::{
    Arc, DoorPath, Map, Navigation, Owners, Plot, Prepared, RoadClosure, Simulation, Stage, Store,
    Trial, Undo, Update, cannot_edit, migrate, owner,
};
use crate::{regions::Key, traffic::Denied};
use std::collections::{BTreeMap, BTreeSet};

/// Each plot an edit replaces, with what it becomes: a plot, or None to
/// drop its session overlay and show the package's row again.
pub(in crate::regions) type Plots = Vec<(String, Option<Plot>)>;

/// An edit planned on a candidate layout, before anything is staged.
pub(super) struct Planned {
    pub id: String,
    pub plots: Plots,
    /// Every piece that can bar a road after the edit, by id.
    pub passages: BTreeMap<String, Arc<crate::Site>>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub broken: Option<super::Broken>,
    /// A prop and everything broken of it after the edit.
    pub prop: Option<(String, Vec<String>)>,
}

impl Planned {
    fn standing(&self) -> impl Iterator<Item = &crate::Site> {
        self.plots
            .iter()
            .filter_map(|(_, plot)| plot.as_ref()?.site())
    }

    /// An edit that is not whole yet and lays nothing.
    pub(super) fn nothing(id: &str, passages: &BTreeMap<String, Arc<crate::Site>>) -> Self {
        Self {
            id: id.into(),
            plots: Vec::new(),
            passages: passages.clone(),
            added: Vec::new(),
            removed: Vec::new(),
            broken: None,
            prop: None,
        }
    }
}

/// The plots of an edit in place on the storage owner, and what they
/// replaced. Nobody else sees them until the edit is published.
struct Staged {
    previous: Plots,
    dirty: Vec<Key>,
}

impl Staged {
    fn put(plots: &Plots, sim: &mut Simulation, store: &mut Store) -> Result<Self, String> {
        let dirty = store.plot_owners(sim.side, plots)?;
        let previous = store.swap_plots(plots);
        sim.pages.retain(|p| !dirty.contains(&p.key));
        Ok(Self { previous, dirty })
    }

    fn restore(self, sim: &mut Simulation, store: &mut Store) {
        store.swap_plots(&self.previous);
        sim.pages.retain(|p| !self.dirty.contains(&p.key));
    }
}

impl Store {
    /// Put every plot in place and return what each replaced.
    pub(super) fn swap_plots(&mut self, plots: &Plots) -> Plots {
        plots
            .iter()
            .map(|(id, plot)| {
                let old = match plot {
                    Some(plot) => self.plots.insert(id.clone(), plot.clone()),
                    None => self.plots.remove(id),
                };
                (id.clone(), old)
            })
            .collect()
    }

    /// The regions whose pages show any of these plots before or after.
    pub(super) fn plot_owners(&self, side: i32, plots: &Plots) -> Result<Vec<Key>, String> {
        let mut keys = BTreeSet::new();
        for (id, plot) in plots {
            let now = self.site_owner(id).map_err(|e| e.to_string())?;
            let baked = self.baked_owner(id).map_err(|e| e.to_string())?;
            let next = plot
                .as_ref()
                .and_then(Plot::site)
                .map(|s| owner(side, s.center));
            keys.extend([now, baked, next].into_iter().flatten());
        }
        Ok(keys.into_iter().collect())
    }
}

/// Whether a site that an edit or its undo puts up is clear of a delivery
/// already migrated to it: of the whole way of every carrier that keeps an
/// old route, and of whoever is there while its damage changes. An open gate
/// admits the road they are on, and damage stops them only where something
/// still stands or lies. What falls in a building stays on its plot and off
/// the way to its door.
pub(super) fn keeps_clear(
    prepared: Option<&Prepared>,
    site: &crate::Site,
    was: Option<&crate::Site>,
) -> Result<(), String> {
    let Some(Prepared {
        trial: Trial::Traffic(t),
        ..
    }) = prepared
    else {
        return Ok(());
    };
    let damaged = was.map_or(&[][..], |was| &was.broken) != site.broken;
    let blocked = match site.wreckage() {
        None if damaged && !site.defence() => Vec::new(),
        Some(left) => left.into_iter().map(Into::into).collect(),
        None if site.gate() && !site.gate_closed() => Vec::new(),
        None => vec![site.padded(0.)],
    };
    let falls = was.is_some_and(|was| site.broken.len() > was.broken.len());
    for area in blocked {
        if falls {
            t.check_ways(area).map_err(Denied::in_full)?;
        } else {
            t.check_retained_paths(area).map_err(Denied::in_full)?;
        }
    }
    if damaged {
        t.check_fall(site.parcel(0.).bounds())
            .map_err(Denied::in_full)?;
    }
    Ok(())
}

/// Compile the delivery and the nearby doors against the staged plots.
/// Every door looked at is reported, also when it is the one that refuses.
fn check(
    stage: &Stage<'_>,
    planned: &Planned,
    previous: &Plots,
    prepared: &mut Option<Prepared>,
    sim: &mut Simulation,
    store: &Store,
    doors: &mut Vec<DoorPath>,
) -> Result<(Arc<Navigation>, RoadClosure), String> {
    let nav = stage.nav;
    let mut next = nav.rebuild_with(
        nav.layout(),
        nav.paths.clone(),
        nav.closed.clone(),
        planned.passages.clone(),
    )?;
    next.props.extend(planned.prop.clone());
    let next = Arc::new(next);
    let standing: Vec<&crate::Site> = planned.standing().collect();
    let owners = (prepared.as_ref()).map_or(Owners([0; 64]), |p| (*p.owners).clone());
    let mut map = Map::new(sim, store, &next, stage.revision, owners);
    // A loaded cart must still reach every door beside the new plots.
    for (name, entry) in &next.paths {
        let near = standing
            .iter()
            .any(|s| (s.center - entry.center).abs().max_element() <= NEAR);
        if !near || entry.road.is_none() {
            continue;
        }
        let loaded = crate::traffic::loaded_approach(&mut map, name)?;
        let hit = match &loaded.status {
            crate::MotionStatus::Blocked { hit } => Some(hit),
            _ => None,
        };
        doors.push(DoorPath {
            id: name.clone(),
            path: entry.road.iter().flat_map(|r| r.iter().copied()).collect(),
            blocked: hit.is_some(),
        });
        if let Some(hit) = hit {
            return Err(format!(
                "loaded approach to {name} blocked by {} / {:?}",
                hit.site, hit.part
            ));
        }
    }
    let mut report = RoadClosure::new(planned.id.clone(), false);
    // What is struck down comes down, whatever is ordered there.
    if (planned.broken.as_ref()).is_none_or(|b| b.mended) {
        stage.keeps_orders(&mut map)?;
    }
    migrate(&mut map, prepared, &mut report, nav, Some(&next), None)
        .map_err(|e| format!("cannot edit {}: {}", planned.id, e.in_full()))?;
    if let Some(no) = report.stranded.first() {
        return Err(cannot_edit(&planned.id, no).in_full());
    }
    for ((_, plot), (_, was)) in planned.plots.iter().zip(previous) {
        if let Some(site) = plot.as_ref().and_then(Plot::site) {
            keeps_clear(prepared.as_ref(), site, was.as_ref().and_then(Plot::site))
                .map_err(|e| format!("cannot edit {}: {e}", planned.id))?;
        }
    }
    Ok((next, report))
}

/// Stage and check a planned edit exactly as publishing it would, then
/// always put everything back. Records no undo.
pub(super) fn preview(
    stage: &Stage<'_>,
    planned: &Planned,
    mut prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
    doors: &mut Vec<DoorPath>,
) -> Result<(), String> {
    let staged = Staged::put(&planned.plots, sim, store)?;
    let result = check(
        stage,
        planned,
        &staged.previous,
        &mut prepared,
        sim,
        store,
        doors,
    );
    staged.restore(sim, store);
    result.map(drop)
}

/// Stage a planned edit, compile the delivery against it and publish it,
/// or restore every plot and every page it touched.
pub(super) fn publish(
    stage: &Stage<'_>,
    before: &Arc<Navigation>,
    planned: Planned,
    mut prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<(Update, Undo), String> {
    let staged = Staged::put(&planned.plots, sim, store)?;
    let result = check(
        stage,
        &planned,
        &staged.previous,
        &mut prepared,
        sim,
        store,
        &mut Vec::new(),
    );
    let (navigation, report) = match result {
        Ok(made) => made,
        Err(error) => {
            staged.restore(sim, store);
            return Err(error);
        }
    };
    let reach = planned
        .standing()
        .map(|s| 0.5 * s.size.max_element() as f32)
        .fold(0., f32::max);
    let Staged { previous, dirty } = staged;
    let Planned {
        id,
        added,
        removed,
        broken,
        ..
    } = planned;
    let mut undo = Undo::plots(id, before, previous, dirty.clone(), stage.revision);
    undo.damage = broken.is_some();
    Ok((
        Update::Plots {
            navigation,
            prepared,
            added,
            removed,
            broken,
            report,
            dirty,
            plot_reach: reach,
        },
        undo,
    ))
}

/// How far from a door a new plot can stand in the way of its loaded cart.
const NEAR: f64 = 16.;
