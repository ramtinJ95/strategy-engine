//! Named saves of a streamed valley. A save holds the plan it runs on by
//! name, and the valley as it stands: a load reads it back and plays nothing
//! again, so it outlives a change of the rules. What of it is kept is said
//! beside each struct, see `state`, and from `Cache` on down.
//!
//! The land is not in it. A load opens a copy of the package beside the
//! running valley, puts the saved town on it, and refuses other land.
use super::{Action, Area, Cache, storage};
use crate::{
    Trial,
    fingerprint::{Canonical, Section},
    people::{Moved, PersonId},
    script::{Giver, Unfit},
    slot_store,
    state::{Fields, state},
};
pub(crate) type Ordered<'a> = crate::traffic::custody::Ordered<'a, Action>;
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const KIND: &str = "streamed_valley";
/// Raised only when a type changes its shape, and then no older save loads.
/// A field that is new or gone does not raise it, see `state`.
const FORMAT: u32 = 1;

/// Every order a delivery took, with its tick, and who gave it unless the
/// player did. A record: nothing plays it again.
#[derive(Clone, Default)]
pub(super) struct Played {
    orders: Vec<(u64, Action, Option<Giver>)>,
    /// The valley's time, in minutes, at which each person was last told.
    told: BTreeMap<PersonId, f64>,
}

state!(Played { kept: orders, told = Default::default(); });

impl Played {
    pub fn order(&mut self, now: f64, tick: u64, order: Action, by: Option<Giver>) {
        let told = order.told().into_iter().cloned();
        self.told.extend(told.map(|who| (who, now)));
        self.orders.push((tick, order, by));
    }

    pub fn orders(&self) -> impl DoubleEndedIterator<Item = Ordered<'_>> {
        (self.orders.iter()).map(|(tick, order, by)| Ordered {
            tick: *tick,
            order,
            by: by.as_ref(),
        })
    }

    pub fn told_at(&self, who: &PersonId) -> Option<f64> {
        self.told.get(who).copied()
    }
}

/// What a save runs on, and what wrote it. It never holds the land itself.
#[derive(Deserialize, Serialize)]
struct Header {
    kind: String,
    /// None in a save from when it was a log of orders.
    format: Option<u32>,
    /// The engine that wrote it, for messages and reports. A load never
    /// compares it.
    #[serde(default)]
    engine: String,
    plan: String,
    seed: u32,
    /// The ground, water, trees and rocks. None in a save from before it was
    /// noted, which goes by `plan` alone.
    #[serde(default)]
    land: Option<String>,
}

/// This engine's version and when it was built, in seconds since 1970.
fn engine() -> String {
    let built = std::env::current_exe().and_then(|exe| exe.metadata()?.modified());
    let since = built
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    let version = env!("CARGO_PKG_VERSION");
    since.map_or(version.into(), |at| format!("{version}+{}", at.as_secs()))
}

/// What was saved or loaded, and the plan it runs on.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct SlotReport {
    pub slot: String,
    /// The plan revision: the package's recipe, land and authored roads.
    pub plan: String,
    pub seed: u32,
    /// The delivery's tick, when there is one.
    pub tick: Option<u64>,
    pub minute: u16,
    /// How many times this slot has been written.
    pub written: u64,
    /// The scripts of the save that loads refused. If the last one was in
    /// force, the save is loaded on the built-in rule.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unfit: Vec<Unfit>,
}

/// A session that takes commands again on another copy of its land.
pub(crate) trait Retake: AsMut<Cache> + Send + 'static {
    fn over(cache: Cache) -> Self;
    fn take(&mut self, action: Action) -> Result<(), String>;
    /// Let at most so many of the newest edits be undone.
    fn keep_undos(&mut self, kept: usize) -> Result<(), String> {
        self.as_mut().worker.keep_undos(kept)
    }
}

impl Retake for Cache {
    fn over(cache: Cache) -> Self {
        cache
    }
    fn take(&mut self, action: Action) -> Result<(), String> {
        self.execute(action, None).map(drop)
    }
}

/// Take each edit in order, on a session with none. Fails at the first one
/// that no longer fits as it was made.
pub(super) fn retake<'a, S: Retake>(
    next: &mut S,
    edits: impl Iterator<Item = &'a Action>,
) -> Result<(), String> {
    for (n, edit) in edits.enumerate() {
        next.take(edit.clone())
            .and_then(|()| {
                if let Action::PlaceSite { id, center, .. } | Action::MoveSite { id, center, .. } =
                    edit
                    && !next
                        .as_mut()
                        .worker
                        .navigation()?
                        .paths
                        .get(id)
                        .is_some_and(|p| p.center.to_array() == *center)
                {
                    return Err("the building would have to move".into());
                }
                // A route check that strands a building keeps no edit.
                (next.as_mut().edits.len() == n + 1)
                    .then_some(())
                    .ok_or_else(|| "it would leave a building without a road".to_owned())
            })
            .map_err(|e| format!("session edit {} no longer fits: {e}", n + 1))?;
    }
    Ok(())
}

impl Cache {
    pub(super) fn trial_tick(&self) -> Option<u64> {
        Some(self.prepared.as_ref()?.trial.tick())
    }

    fn plan(&self) -> Result<Header, String> {
        let (recipe, scene) = &self.source;
        // The land by what it is: an edit that is undone lays the same land
        // over its recipe again, and is the same plan.
        let bench = scene.iter().find_map(|layer| match layer {
            crate::Command::Terrain { bench, .. } => *bench,
            _ => None,
        });
        let scene: Vec<_> = (scene.iter())
            .filter(|layer| !matches!(layer, crate::Command::Terrain { .. }))
            .collect();
        let mut plan = Section::new("valley/plan");
        recipe.feed(&mut plan);
        plan.blob(&serde_json::to_vec(&(self.land, bench, scene)).map_err(|e| e.to_string())?);
        plan.blob(&serde_json::to_vec(&self.persisted).map_err(|e| e.to_string())?);
        Ok(Header {
            kind: KIND.into(),
            format: Some(FORMAT),
            engine: engine(),
            plan: plan.finish(),
            land: self.digest.clone(),
            seed: self.land.map_or(recipe.seed, |(relief, _)| relief.seed),
        })
    }

    fn slots(&self) -> Result<&std::path::Path, String> {
        if !self.navigation_enabled {
            return Err("saves require --regions --navigation".into());
        }
        (self.saves.as_deref()).ok_or_else(|| "this valley has no place for saves".into())
    }

    /// Whether something is saved under this name.
    #[cfg(feature = "viewer")]
    pub(crate) fn saved_in(&self, slot: &str) -> bool {
        self.slots()
            .is_ok_and(|dir| dir.join(format!("{slot}.sqlite")).exists())
    }

    /// Whether what a save holds can be played: whoever is named is known, and
    /// the delivery fits together.
    pub(super) fn sound(&self) -> Result<(), String> {
        let known = |id: &crate::PersonId| self.people.name(id).is_some();
        if !self.sightings.names_only(known) || !self.sightings.book.fits(self.side) {
            return Err("its sightings are of people or land it does not know".into());
        }
        let Some(t) = self.walked() else {
            return Ok(());
        };
        t.sound()?;
        let seated: Vec<_> = t.agents.iter().filter_map(|a| a.person.as_ref()).collect();
        let once: std::collections::BTreeSet<_> = seated.iter().collect();
        if once.len() != seated.len() || !seated.into_iter().all(known) {
            return Err("its delivery has a seat for nobody, or two for one".into());
        }
        Ok(())
    }

    pub(crate) fn save_slot(&mut self, slot: &str) -> Result<SlotReport, String> {
        let dir = self.slots()?.to_owned();
        if (self.edits.iter()).any(|(edit, _)| matches!(edit, Action::Save { .. })) {
            return Err(
                "This session has written changes into its package; open it again to save".into(),
            );
        }
        // Whatever is still awaited comes first.
        self.hear_out(None)?;
        self.await_look()?;
        if let Some(Trial::Solo(_)) = self.trial() {
            return Err("A solo walk is not saved; clear it first".into());
        }
        let bad = |e| {
            format!("The game has a fault and cannot save this valley: {e}. Nothing was written")
        };
        self.sound().map_err(bad)?;
        // As a load asks, or the slot would be dead when it is needed.
        self.settle_harm().map_err(bad)?;
        let plan = self.plan()?;
        let bytes = |state: Value| serde_json::to_vec(&state).map_err(|e| e.to_string());
        let payload = bytes(self.write_state().map_err(bad)?)?;
        // The slot keeps what it had unless this reads back as it was written.
        let again = serde_json::from_slice(&payload).map_err(|e| bad(e.to_string()))?;
        if bytes(self.write_again(again).map_err(bad)?)? != payload {
            return Err(bad("it does not read back as it was written".into()));
        }
        let manifest = serde_json::to_string(&plan).map_err(|e| e.to_string())?;
        Ok(SlotReport {
            written: slot_store::store(&dir, slot, &manifest, &payload)?,
            slot: slot.into(),
            plan: plan.plan,
            seed: plan.seed,
            tick: self.trial_tick(),
            minute: self.environment.minute(),
            unfit: self.slot.unfit().to_vec(),
        })
    }

    /// Read a slot and refuse one that this valley cannot take. The rest,
    /// for any thread, builds the saved valley beside this one: whatever
    /// fails there, this session has not changed. `render` prepares pages
    /// for a renderer, whose owner lays the base when it takes the session.
    pub(crate) fn load_slot<S: Retake>(
        &self,
        slot: &str,
        render: bool,
    ) -> Result<impl FnOnce() -> Result<(S, SlotReport), String> + Send + 'static, String> {
        let dir = self.slots()?.to_owned();
        let (written, manifest, payload) = slot_store::fetch(&dir, slot)?;
        let here = self.plan()?;
        let saved: Header = serde_json::from_str(&manifest)
            .ok()
            .filter(|saved: &Header| saved.kind == KIND)
            .ok_or("This slot does not hold a save of a valley")?;
        match saved.format {
            Some(FORMAT) => {}
            Some(format) if format > FORMAT => {
                return Err(format!(
                    "This save is from a newer version of the game: {}",
                    saved.engine
                ));
            }
            _ => {
                return Err("This save is from an older version of the game, which kept a valley as the orders given in it. It no longer loads".into());
            }
        }
        if saved.seed != here.seed {
            return Err(format!(
                "This save is of another valley: its seed is {}, this one's is {}",
                saved.seed, here.seed
            ));
        }
        if saved.plan != here.plan {
            return Err(
                "This save is from another version of this valley: its land or its roads have changed since".into(),
            );
        }
        if saved.land.is_some() && here.land.is_some() && saved.land != here.land {
            return Err("This save cannot be loaded here: the land has changed since".into());
        }
        let by = saved.engine;
        let damaged = move |e| format!("This save cannot be read here: {e} (written by {by})");
        let state: Value = serde_json::from_slice(&payload).map_err(|e| damaged(e.to_string()))?;
        // A save from before it held the town has the edits that made it.
        let edits: Option<Vec<(Action, Moved)>> = (state.get("town").is_none())
            .then(|| Fields::of(state.clone())?.take("edits", None))
            .transpose()
            .map_err(&damaged)?;
        // One from before losses were kept does not know what was lost so far.
        let unkept = state.pointer("/harm/lost").is_none();
        let scratch = storage::Temporary::new().map_err(|e| e.to_string())?;
        let path = scratch.0.join("regions.sqlite");
        let copied = self.worker.copy(path.clone())?;
        let view = self.focus.map(|at| (at, self.pins.clone()));
        let slot = slot.to_owned();
        Ok(move || {
            copied.recv().map_err(|e| e.to_string())??;
            let (store, header) = storage::Store::open(&path).map_err(|e| e.to_string())?;
            let mut cache = Self::from_store(store, header, render)?;
            cache.scratch = Some(scratch);
            cache.navigation_enabled = true;
            cache.saves = Some(dir);
            let mut next = if let Some(edits) = edits {
                let mut next = S::over(cache);
                retake(&mut next, edits.iter().map(|(edit, _)| edit))
                    .map_err(|e| format!("This save no longer fits here: {e}"))?;
                next.as_mut().read_state(state).map_err(&damaged)?;
                next
            } else {
                cache.read_state(state).map_err(&damaged)?;
                cache.settle_harm().map_err(&damaged)?;
                cache.window.plot = cache.window.plot.max(2. * cache.worker.reach);
                S::over(cache)
            };
            let cache = next.as_mut();
            if unkept {
                cache.harm.lost.starts(cache.now());
            }
            if cache.slot.check_again(cache.trial_tick()) {
                cache.rule_changed();
            }
            // A save from before everybody had a seat gives them theirs here.
            cache.settle_in();
            cache.sound().map_err(&damaged)?;
            if let Some(Trial::Traffic(t)) = cache.prepared.as_mut().map(|p| &mut p.trial) {
                t.taken_up();
            }
            if let Some((at, pins)) = view {
                let around = Area::around(at, [DVec2::ZERO; 2]);
                cache.focus(at, pins.into_iter().collect(), around, None)?;
            }
            let report = SlotReport {
                slot,
                plan: here.plan,
                seed: here.seed,
                tick: cache.trial_tick(),
                minute: cache.environment.minute(),
                written,
                unfit: cache.slot.unfit().to_vec(),
            };
            Ok((next, report))
        })
    }
}
