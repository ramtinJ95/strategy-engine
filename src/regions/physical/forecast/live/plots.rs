//! One layout edit over several plots. Whatever lays them, the storage
//! owner stages every plot, compiles the delivery against all of them at
//! once and publishes all or none, with a single inverse.
use super::{
    Arc, DoorPath, Map, Navigation, Owners, Plot, Prepared, RoadClosure, Simulation, Stage, Store,
    Trial, Undo, Update, cannot_edit, migrate, owner,
};
use crate::{closure::Carriers, regions::Key, traffic::Denied};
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

/// Staged plot overlay layers on `(Store, Simulation)` with page-cache eviction
/// and LIFO rollback.
pub(super) struct LayoutTx {
    layers: Vec<Plots>,
    dirty: Vec<Key>,
}

impl LayoutTx {
    pub(super) fn empty() -> Self {
        Self {
            layers: Vec::new(),
            dirty: Vec::new(),
        }
    }

    pub(super) fn stage(
        sim: &mut Simulation,
        store: &mut Store,
        plots: &Plots,
    ) -> Result<Self, String> {
        let dirty = store.plot_owners(sim.side, plots)?;
        Ok(Self::stage_dirty(sim, store, plots, dirty))
    }

    pub(super) fn stage_dirty(
        sim: &mut Simulation,
        store: &mut Store,
        plots: &Plots,
        dirty: Vec<Key>,
    ) -> Self {
        let mut tx = Self::empty();
        tx.push(sim, store, plots, &dirty);
        tx
    }

    pub(super) fn push(
        &mut self,
        sim: &mut Simulation,
        store: &mut Store,
        plots: &Plots,
        dirty: &[Key],
    ) {
        let previous = store.swap_plots(plots);
        sim.pages.retain(|p| !dirty.contains(&p.key));
        self.layers.push(previous);
        self.dirty.extend_from_slice(dirty);
    }

    pub(super) fn previous(&self) -> &Plots {
        self.layers.first().expect("staged layer")
    }

    pub(super) fn commit(mut self) -> (Plots, Vec<Key>) {
        let previous = if self.layers.is_empty() {
            Vec::new()
        } else {
            self.layers.remove(0)
        };
        (previous, self.dirty)
    }

    pub(super) fn rollback(self, sim: &mut Simulation, store: &mut Store) {
        for layer in self.layers.into_iter().rev() {
            store.swap_plots(&layer);
        }
        sim.pages.retain(|p| !self.dirty.contains(&p.key));
    }

    pub(super) fn rollback_layer(
        sim: &mut Simulation,
        store: &mut Store,
        previous: &Plots,
        dirty: &[Key],
    ) {
        store.swap_plots(previous);
        sim.pages.retain(|p| !dirty.contains(&p.key));
    }
}

/// RAII guard around `LayoutTx`: rolls back automatically on drop unless committed.
pub(super) struct LayoutGuard<'a> {
    tx: Option<LayoutTx>,
    pub(super) sim: &'a mut Simulation,
    pub(super) store: &'a mut Store,
}

impl<'a> LayoutGuard<'a> {
    pub(super) fn stage(
        sim: &'a mut Simulation,
        store: &'a mut Store,
        plots: &Plots,
    ) -> Result<Self, String> {
        let tx = LayoutTx::stage(sim, store, plots)?;
        Ok(Self {
            tx: Some(tx),
            sim,
            store,
        })
    }

    pub(super) fn stage_dirty(
        sim: &'a mut Simulation,
        store: &'a mut Store,
        plots: &Plots,
        dirty: Vec<Key>,
    ) -> Self {
        let tx = LayoutTx::stage_dirty(sim, store, plots, dirty);
        Self {
            tx: Some(tx),
            sim,
            store,
        }
    }

    pub(super) fn previous(&self) -> &Plots {
        self.tx.as_ref().expect("active tx").previous()
    }

    pub(super) fn commit(mut self) -> (Plots, Vec<Key>) {
        self.tx.take().expect("active tx").commit()
    }
}

impl Drop for LayoutGuard<'_> {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            tx.rollback(self.sim, self.store);
        }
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
/// old route, and is not among those `turned` by what falls, and of whoever is
/// there while its damage changes. An open gate
/// admits the road they are on, and damage stops them only where something
/// still stands or lies. What falls in a building stays on its plot and off
/// the way to its door.
pub(super) fn keeps_clear(
    prepared: Option<&Prepared>,
    site: &crate::Site,
    was: Option<&crate::Site>,
    turned: &[Carriers],
) -> Result<(), String> {
    let Some(Prepared {
        trial: Trial::Traffic(t),
        ..
    }) = prepared
    else {
        return Ok(());
    };
    // A piece that no edit touched yet has nothing before it, and is whole.
    let before = was.map_or(&[][..], |was| &was.broken);
    let damaged = before != site.broken;
    let blocked = match site.wreckage() {
        None if damaged && !site.defence() => Vec::new(),
        Some(left) => left.into_iter().map(Into::into).collect(),
        None if site.gate() && !site.gate_closed() => Vec::new(),
        None => vec![site.padded(0.)],
    };
    let falls = site.broken.len() > before.len();
    for area in blocked {
        if falls {
            t.check_ways(area, turned).map_err(Denied::in_full)?;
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
            let was = was.as_ref().and_then(Plot::site);
            keeps_clear(prepared.as_ref(), site, was, &report.rerouted)
                .map_err(|e| format!("cannot edit {}: {e}", planned.id))?;
        }
    }
    Ok((next, report))
}

pub(super) fn preview(
    stage: &Stage<'_>,
    planned: &Planned,
    mut prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
    doors: &mut Vec<DoorPath>,
) -> Result<(), String> {
    let tx = LayoutGuard::stage(sim, store, &planned.plots)?;
    let previous = tx.previous().clone();
    check(
        stage,
        planned,
        &previous,
        &mut prepared,
        tx.sim,
        tx.store,
        doors,
    )
    .map(drop)
}

pub(super) fn publish(
    stage: &Stage<'_>,
    before: &Arc<Navigation>,
    planned: Planned,
    mut prepared: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<(Update, Undo), String> {
    let tx = LayoutGuard::stage(sim, store, &planned.plots)?;
    let previous = tx.previous().clone();
    let (navigation, report) = check(
        stage,
        &planned,
        &previous,
        &mut prepared,
        tx.sim,
        tx.store,
        &mut Vec::new(),
    )?;
    let reach = planned
        .standing()
        .map(|s| 0.5 * s.size.max_element() as f32)
        .fold(0., f32::max);
    let (previous, dirty) = tx.commit();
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
