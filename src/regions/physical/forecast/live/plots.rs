//! One layout edit over several plots. Whatever lays them, the storage
//! owner stages every plot, compiles the delivery against all of them at
//! once and publishes all or none, with a single inverse.
use super::{
    Arc, Cost, Map, Navigation, Owners, Plot, Prepared, RoadClosure, Simulation, Stage, Store,
    Trial, Undo, Update, migrate, owner,
};
use crate::regions::Key;
use std::collections::{BTreeMap, BTreeSet};

/// Each plot an edit replaces, with what it becomes: a plot, or None to
/// drop its session overlay and show the package's row again.
pub(in crate::regions) type Plots = Vec<(String, Option<Plot>)>;

/// An edit planned on a candidate layout, before anything is staged.
pub(super) struct Planned {
    pub id: String,
    pub plots: Plots,
    /// Every opening after the edit, by id.
    pub gates: BTreeMap<String, Arc<crate::Site>>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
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
    let nav = stage.nav;
    let Planned {
        id,
        plots,
        gates,
        added,
        removed,
    } = planned;
    let dirty = store.plot_owners(sim.side, &plots)?;
    let previous = store.swap_plots(&plots);
    sim.pages.retain(|p| !dirty.contains(&p.key));
    let result = (|| {
        let next =
            nav.rebuild_with_gates(nav.layout(), nav.paths.clone(), nav.closed.clone(), gates)?;
        let standing: Vec<&crate::Site> = plots
            .iter()
            .filter_map(|(_, plot)| plot.as_ref()?.site())
            .collect();
        if let Some(Prepared {
            trial: Trial::Traffic(t),
            ..
        }) = &prepared
        {
            // An open gate admits the road its carriers are on.
            for site in standing.iter().filter(|s| !s.gate() || s.gate_closed()) {
                t.check_retained_paths(site.padded(0.))?;
            }
        }
        let mut map = Map {
            sim: &mut *sim,
            store: &*store,
            nav: &next,
            revision: stage.revision,
            cost: Cost::default(),
            owners: prepared
                .as_ref()
                .map_or(Owners([0; 64]), |p| (*p.owners).clone()),
        };
        // A loaded cart must still reach every door beside the new plots.
        for (name, entry) in &next.paths {
            let near = standing
                .iter()
                .any(|s| (s.center - entry.center).abs().max_element() <= NEAR);
            if !near {
                continue;
            }
            let loaded = crate::traffic::loaded_approach(&mut map, name)?;
            if let crate::MotionStatus::Blocked { hit } = &loaded.status {
                return Err(format!(
                    "loaded approach to {name} blocked by {} / {:?}",
                    hit.site, hit.part
                ));
            }
        }
        let mut report = RoadClosure::new(id.clone(), false);
        migrate(&mut map, &mut prepared, &mut report, nav);
        if let Some(no) = report.stranded.first() {
            return Err(format!("cannot edit {id}: {}", no.error));
        }
        Ok(next)
    })();
    let navigation = match result {
        Ok(next) => Arc::new(next),
        Err(error) => {
            store.swap_plots(&previous);
            sim.pages.retain(|p| !dirty.contains(&p.key));
            return Err(error);
        }
    };
    let reach = plots
        .iter()
        .filter_map(|(_, plot)| plot.as_ref()?.site())
        .map(|s| 0.5 * s.size.max_element() as f32)
        .fold(0., f32::max);
    let undo = Undo::plots(id, before, previous, dirty.clone(), stage.revision);
    Ok((
        Update::Plots {
            navigation,
            prepared,
            added,
            removed,
            dirty,
            plot_reach: reach,
        },
        undo,
    ))
}

/// How far from a door a new plot can stand in the way of its loaded cart.
const NEAR: f64 = 16.;
