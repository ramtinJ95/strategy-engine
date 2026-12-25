//! One inverse per accepted layout edit. The graph and the old plot are
//! immutable, not the clock, stock, custody ledger or the routes in flight.
use super::{
    Action, Map, Navigation, Owners, Plot, Plots, Prepared, RefitSite, RoadClosure, Simulation,
    Stage, Store, Trial, Update, let_go, migrate, owner, plots::keeps_clear,
};
use crate::{regions::Key, state::state, traffic::Denied};
use std::sync::Arc;

#[derive(Clone)]
pub(in crate::regions) struct Undo {
    id: String,
    pub(super) navigation: Arc<Navigation>,
    /// Every plot the edit replaced, as it was.
    pub(super) plots: Plots,
    /// Regions the edit changed beyond the id's own building or gate.
    dirty: Vec<Key>,
    /// The edit only broke a part, so its undo puts up nothing elsewhere.
    pub(super) damage: bool,
    pub(super) revision: i64,
}

// Every edit in a save is of the package as it is open there.
state!(Undo { kept: id, navigation, plots, dirty, damage; made: revision = 0; });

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
            damage: false,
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
            damage: false,
            revision,
        }
    }

    pub(super) fn record(self, store: &mut Store) {
        // Graphs have a bounded preflight. Never keep an unbounded chain.
        if store.undo.len() == crate::regions::LAYOUT_HISTORY {
            store.undo.pop_front();
        }
        store.undo.push_back(self);
        store.edits += 1;
    }

    pub(super) fn apply(
        stage: &Stage<'_>,
        store: &mut Store,
        sim: &mut Simulation,
        mut prepared: Option<Prepared>,
    ) -> Result<Update, String> {
        let (current, revision) = (stage.nav, stage.revision);
        let edit = store.undo.back().ok_or("Nothing to undo")?;
        if revision != edit.revision || revision != sim.revision {
            return Err("Cannot undo across a saved map change".into());
        }
        let (id, damage) = (edit.id.clone(), edit.damage);
        let before = store.edits - 1;
        let target = edit.navigation.clone();
        let site = !damage && (current.paths.contains_key(&id) || target.paths.contains_key(&id));
        if let Some(p) = &prepared {
            let Trial::Traffic(t) = &p.trial else {
                return Err("Finish the walk first".into());
            };
            if site && t.site_in_use(&id) {
                return Err("Building busy · Undo after this delivery".into());
            }
            if site && !target.paths.contains_key(&id) && t.keeps(&id).is_err() {
                return Err("Cannot remove a building assigned to this delivery".into());
            }
            // An undo makes no goods and loses none.
            if site
                && !target.paths.contains_key(&id)
                && let Some(bin) = t.lies_at(&id).first()
            {
                return Err(format!(
                    "cannot undo: {id} holds {} {}",
                    bin.units, bin.good
                ));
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
            let then = role(sim, store, &target)?;
            let changes = now.is_some() && now != then;
            let stands = target.paths.contains_key(&id);
            let taken = changes && let_go(&mut prepared, &id, before, stands)?;
            if let Some(Prepared {
                trial: Trial::Traffic(t),
                ..
            }) = &mut prepared
            {
                // An undo has no undo.
                if taken {
                    t.forget_release();
                }
                let lies = if taken { t.lies_at(&id) } else { Vec::new() };
                // A delivery that began since has nothing to give back.
                t.rejoin(before)?;
                // What came since stays, if there is a place for it.
                let place = |good: &String| {
                    let role = then.map(|role| role.entry());
                    let eaten = || {
                        let kinds = crate::Kind::all().filter(|kind| kind.lives_in_houses());
                        kinds.flat_map(|kind| kind.needs()).any(|n| &n.good == good)
                    };
                    role.is_some_and(|role| {
                        role.keeps.contains(good) || role.uses.iter().any(|u| &u.good == good)
                    }) || then.is_some_and(crate::Role::houses) && eaten()
                        || t.wants(&id, good)
                };
                if let Some(bin) = lies.iter().find(|bin| !place(&bin.good)) {
                    return Err(format!(
                        "cannot undo: {} {} lies at {id}, which had no place for it",
                        bin.units, bin.good
                    ));
                }
            }
            let closed = target.passages.get(&id).map_or_else(
                || target.closed.as_ref() == Some(&id),
                |gate| gate.gate_closed(),
            );
            let mut report = RoadClosure::new(id.clone(), closed);
            let owners = (prepared.as_ref()).map_or(Owners([0; 64]), |p| (*p.owners).clone());
            let mut map = Map::new(sim, store, &target, revision, owners);
            stage.keeps_orders(&mut map)?;
            migrate(&mut map, &mut prepared, &mut report, current)
                .map_err(|e| format!("cannot undo: {}", e.in_full()))?;
            if let Some(no) = report.stranded.into_iter().next() {
                return Err(format!("cannot undo: {}", no.error.in_full()));
            }
            if let Some(Prepared {
                trial: Trial::Traffic(t),
                ..
            }) = &prepared
            {
                t.check_decks(target.laid.changed(&current.laid))
                    .map_err(Denied::in_full)?;
            }
            // Whatever comes back answers to the rule for putting it up.
            if let Some(Prepared {
                trial: Trial::Traffic(t),
                ..
            }) = &prepared
            {
                for ((piece, plot), (_, was)) in restored.iter().zip(&previous) {
                    let blocked = |e| format!("cannot undo: {e}");
                    let Some(key) = store.site_owner(piece).map_err(|e| e.to_string())? else {
                        continue;
                    };
                    let page = map.page(key)?;
                    let (_, site) = (page.sites.iter())
                        .find(|(name, _)| name == piece)
                        .ok_or("Missing restored site")?;
                    let was = was.as_ref().and_then(Plot::site);
                    keeps_clear(prepared.as_ref(), &site.plan, was).map_err(blocked)?;
                    if let Some(Plot::Building {
                        foundation: Some(base),
                        ..
                    }) = plot
                        && !damage
                    {
                        for pad in base.footprints(site.entrance().expect("building")) {
                            t.check_retained_paths(pad)
                                .map_err(Denied::in_full)
                                .map_err(blocked)?;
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
        store.edits = before;
        let rebuilt = store.rebuilt(&previous)?;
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
            rebuilt,
            remaining: store.undo.len(),
        })
    }
}
