//! One inverse per accepted layout edit. The graph and the old plot are
//! immutable, not the clock, stock, custody ledger or the routes in flight.
use super::{
    Action, Cost, Map, Navigation, Owners, Plot, Plots, Prepared, RefitSite, RoadClosure,
    Simulation, Store, Trial, Update, keeps_use, migrate, owner, plots::keeps_clear,
};
use crate::regions::Key;
use std::sync::Arc;

pub(in crate::regions) struct Undo {
    id: String,
    navigation: Arc<Navigation>,
    /// Every plot the edit replaced, as it was.
    plots: Plots,
    /// Regions the edit changed beyond the id's own building or gate.
    dirty: Vec<Key>,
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
            | Action::RoadWidth { id, .. }
            | Action::PinRoad { id, .. }
            | Action::ConnectSite { id, .. }
            | Action::RoadClosure { id, .. }
            | Action::GateClosure { id, .. } => id,
            _ => return None,
        };
        Some(Self {
            id: id.clone(),
            navigation: nav.clone(),
            plots: vec![(id.clone(), store.plots.get(id).cloned())],
            dirty: Vec::new(),
            revision,
        })
    }

    /// The inverse of an edit over several plots.
    pub(super) fn plots(
        id: String,
        nav: &Arc<Navigation>,
        plots: Plots,
        dirty: Vec<Key>,
        revision: i64,
    ) -> Self {
        Self {
            id,
            navigation: nav.clone(),
            plots,
            dirty,
            revision,
        }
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
        let role = |sim: &mut Simulation, store: &Store, nav: &Navigation| {
            let Some(path) = nav.paths.get(&id) else {
                return Ok(None);
            };
            let page = sim
                .page(store, path.owner, revision)
                .map_err(|e| e.to_string())?;
            let site = page.sites.iter().find(|(name, _)| name == &id);
            Ok::<_, String>(site.map(|(_, site)| site.plan.role()))
        };
        let now = role(sim, store, current)?;
        let mut dirty: Vec<Key> = [current, &target]
            .into_iter()
            .filter_map(|nav| nav.paths.get(&id).map(|p| p.owner))
            .chain(edit.dirty.iter().copied())
            .collect();
        dirty.extend(target.laid.repainted(&current.laid, sim.side));
        for (piece, _) in &edit.plots {
            for nav in [current, &target] {
                if let Some(gate) = nav.passages.get(piece) {
                    dirty.push(owner(sim.side, gate.center));
                }
            }
        }
        // The worker alone sees this candidate. On refusal restore even the
        // overlay tombstone and keep the inverse available for another try.
        let restored = edit.plots.clone();
        let previous = store.swap_plots(&restored);
        sim.pages.retain(|p| !dirty.contains(&p.key));
        let result = (|| {
            // A direct change of role answers to the same rule.
            if let Some(p) = &prepared
                && now.is_some()
                && now != role(sim, store, &target)?
            {
                keeps_use(&p.trial, &id)?;
            }
            let closed = target.passages.get(&id).map_or_else(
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
                return Err(format!("cannot undo: {}", no.error));
            }
            if let Some(Prepared {
                trial: Trial::Traffic(t),
                ..
            }) = &prepared
            {
                t.check_decks(target.laid.changed(&current.laid))?;
            }
            // Whatever comes back answers to the rule for putting it up.
            if let Some(Prepared {
                trial: Trial::Traffic(t),
                ..
            }) = &prepared
            {
                for ((piece, plot), (_, old)) in restored.iter().zip(&previous) {
                    let blocked = |e| format!("cannot undo: {e}");
                    let Some(key) = store.site_owner(piece).map_err(|e| e.to_string())? else {
                        continue;
                    };
                    let page = map.page(key)?;
                    let (_, site) = (page.sites.iter())
                        .find(|(name, _)| name == piece)
                        .ok_or("Missing restored site")?;
                    keeps_clear(t, &site.plan).map_err(blocked)?;
                    // Mending moves rubble and walls, as breaking does.
                    let damage = |s: Option<&crate::Site>| s.map_or(0, |s| s.broken.len());
                    if damage(Some(&site.plan)) != damage(old.as_ref().and_then(Plot::site)) {
                        t.check_fall(site.parcel(0.).bounds()).map_err(blocked)?;
                    }
                    if let Some(Plot::Building {
                        foundation: Some(base),
                        ..
                    }) = plot
                    {
                        for pad in base.footprints(site.entrance().expect("building")) {
                            t.check_retained_paths(pad).map_err(blocked)?;
                        }
                    }
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            sim.pages.retain(|p| !dirty.contains(&p.key));
            store.swap_plots(&previous);
            return Err(error);
        }
        store.undo.pop_back();
        let mut removed = Vec::new();
        for (piece, _) in restored {
            if store
                .site_owner(&piece)
                .map_err(|e| e.to_string())?
                .is_none()
            {
                removed.push(piece);
            }
        }
        Ok(Update::Undone {
            id,
            navigation: target,
            prepared,
            dirty,
            removed,
            remaining: store.undo.len(),
        })
    }
}
