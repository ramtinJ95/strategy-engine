//! One inverse per accepted layout edit. The graph and the old plot are
//! immutable, not the clock, stock, custody ledger or the routes in flight.
use super::{
    Action, Cost, Map, Navigation, Owners, Plot, Prepared, RefitSite, RoadClosure, Simulation,
    Store, Trial, Update, migrate, owner,
};
use crate::regions::Key;
use std::sync::Arc;

pub(in crate::regions) struct Undo {
    id: String,
    navigation: Arc<Navigation>,
    plot: Option<Plot>,
    revision: i64,
}

impl Undo {
    pub(super) fn capture(
        action: &Action,
        nav: &Arc<Navigation>,
        store: &Store,
        revision: i64,
    ) -> Option<Self> {
        let id = match action {
            Action::PlaceSite { id, .. }
            | Action::MoveSite { id, .. }
            | Action::VacateSite { id }
            | Action::RefitSite(RefitSite { id, .. })
            | Action::Road { id, .. }
            | Action::RoadClosure { id, .. }
            | Action::GateClosure { id, .. } => id,
            _ => return None,
        };
        Some(Self {
            id: id.clone(),
            navigation: nav.clone(),
            plot: store.plots.get(id).cloned(),
            revision,
        })
    }

    pub(super) fn record(self, store: &mut Store) {
        // Graphs have a bounded preflight. Never keep an unbounded chain.
        if store.undo.len() == crate::regions::LAYOUT_HISTORY {
            store.undo.pop_front();
        }
        store.undo.push_back(self);
    }

    pub(super) fn apply(
        store: &mut Store,
        sim: &mut Simulation,
        current: &Navigation,
        revision: i64,
        mut prepared: Option<Prepared>,
    ) -> Result<Update, String> {
        let edit = store.undo.back().ok_or("Nothing to undo")?;
        if revision != edit.revision || revision != sim.revision {
            return Err("Cannot undo across a saved map change".into());
        }
        let id = edit.id.clone();
        let target = edit.navigation.clone();
        let site = current.paths.contains_key(&id) || target.paths.contains_key(&id);
        if let Some(p) = &prepared {
            let Trial::Traffic(t) = &p.trial else {
                return Err("Finish the walk first".into());
            };
            if site && t.site_in_use(&id) {
                return Err("Building busy · Undo after this delivery".into());
            }
            if site && !target.paths.contains_key(&id) && t.references_site(&id) {
                return Err("Cannot remove a building assigned to this delivery".into());
            }
        }
        let mut dirty: Vec<Key> = [current, &target]
            .into_iter()
            .filter_map(|nav| nav.paths.get(&id).map(|p| p.owner))
            .collect();
        if let Some(gate) = target.gates.get(&id) {
            dirty.push(owner(sim.side, gate.center));
        }
        // The worker alone sees this candidate. On refusal restore even the
        // overlay tombstone and keep the inverse available for another try.
        let previous = match &edit.plot {
            Some(plot) => store.plots.insert(id.clone(), plot.clone()),
            None => store.plots.remove(&id),
        };
        sim.pages.retain(|p| !dirty.contains(&p.key));
        let result = (|| {
            let closed = target.gates.get(&id).map_or_else(
                || target.closed.as_ref() == Some(&id),
                |gate| gate.gate_closed(),
            );
            let mut report = RoadClosure::new(id.clone(), closed);
            let mut map = Map {
                sim,
                store,
                nav: &target,
                revision,
                cost: Cost::default(),
                owners: prepared
                    .as_ref()
                    .map_or(Owners([0; 64]), |p| (*p.owners).clone()),
            };
            migrate(&mut map, &mut prepared, &mut report, current);
            if let Some(no) = report.stranded.first() {
                return Err(format!("Undo would strand a delivery: {}", no.error));
            }
            if let Some(entrance) = target.paths.get(&id)
                && let Some(Prepared {
                    trial: Trial::Traffic(t),
                    ..
                }) = &prepared
            {
                let (_, building) = map
                    .page(entrance.owner)?
                    .sites
                    .iter()
                    .find(|(name, _)| name == &id)
                    .ok_or("Missing restored building")?;
                t.check_retained_paths(building.padded(0.))?;
                if let Some(Plot::Building {
                    foundation: Some(base),
                    ..
                }) = &edit.plot
                {
                    for pad in base.footprints(building.entrance().expect("building")) {
                        t.check_retained_paths(pad)?;
                    }
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            sim.pages.retain(|p| !dirty.contains(&p.key));
            match previous {
                Some(plot) => {
                    store.plots.insert(id, plot);
                }
                None => {
                    store.plots.remove(&id);
                }
            }
            return Err(error);
        }
        store.undo.pop_back();
        Ok(Update::Undone {
            id,
            navigation: target,
            prepared,
            dirty,
            remaining: store.undo.len(),
        })
    }
}
