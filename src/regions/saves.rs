//! Named saves of a streamed valley. A save holds the plan it runs on by
//! name, and what play laid on top: the clock, the accepted layout edits
//! and the delivery with every order given to it. Loading takes them again,
//! through the same commands, on a copy of the package beside the running
//! valley, and checks that the outcome is the one that was saved.
//!
//! Commands rather than state: a carrier's unfinished leg over a road that
//! was edited under it, its reservations and its custody all come out of
//! the rules that made them, not out of a second description of them.
//! Damage is one of those commands. Planting and scripts have no live state
//! yet, so no section.
//!
//! What people saw is state, like the clock: nothing in a delivery follows
//! from it, and looking again could tell another machine or a later version
//! of the game something else.
use super::{Action, Area, Cache, sightings::Kept, storage};
use crate::{
    Environment, Trial,
    fingerprint::{Canonical, Section},
    people::{Moved, People, PersonId},
    scenario,
    script::Giver,
    traffic::custody::Ordered,
};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

const KIND: &str = "streamed_valley";
/// One version for each named section, raised when its data changes. The
/// first held a person's work as a site alone, and is still read.
const VERSION: u32 = 2;
/// Why a delivery from before the last change does not come back.
const OLDER: &str = "This save's delivery is from an older version of the game";

/// A delivery as it was played: how it began, and each command it took
/// with the tick it was accepted on. The next delivery is one of them if
/// somebody was under way as it began, and its ticks count from there.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Played {
    /// The layout edits in force when it began.
    #[serde(skip)]
    layout: Vec<(Action, Moved)>,
    /// Everyone registered when it began, before its crews were hired.
    #[serde(skip)]
    people: People,
    /// The parts that had been hit when it began.
    #[serde(skip)]
    harm: super::harm::Harm,
    start: Action,
    orders: Vec<(u64, Action)>,
    /// Who gave an order, by its place in `orders`, unless the player did.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    givers: BTreeMap<usize, Giver>,
    /// Whether a script loaded crews in one of the deliveries before the one
    /// that runs now.
    #[serde(skip)]
    scripted: bool,
}

impl Played {
    pub fn new(
        layout: &[(Action, Moved)],
        people: &People,
        harm: &super::harm::Harm,
        start: Action,
    ) -> Self {
        Self {
            layout: layout.to_vec(),
            people: people.clone(),
            harm: harm.clone(),
            start,
            orders: Vec::new(),
            givers: BTreeMap::new(),
            scripted: false,
        }
    }

    /// The next delivery, on the tick of the one before that whoever is under
    /// way goes on from.
    pub fn go_on(&mut self, tick: u64, start: Action, by: Option<Giver>, scripted: bool) {
        self.scripted |= scripted;
        self.order(tick, start, by);
    }

    pub fn order(&mut self, tick: u64, order: Action, by: Option<Giver>) {
        if let Some(by) = by {
            self.givers.insert(self.orders.len(), by);
        }
        self.orders.push((tick, order));
    }

    /// What the delivery that runs now took.
    pub fn orders(&self) -> impl DoubleEndedIterator<Item = Ordered<'_>> {
        let began = |(_, order): &(u64, Action)| matches!(order, Action::Supply { .. });
        let first = self.orders.iter().rposition(began).map_or(0, |n| n + 1);
        (self.orders.iter().enumerate().skip(first)).map(|(n, (tick, order))| Ordered {
            tick: *tick,
            order,
            by: self.givers.get(&n),
        })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Delivery {
    tick: u64,
    played: Played,
}

/// What a save runs on. It never holds the land itself.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    kind: String,
    plan: String,
    seed: u32,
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
}

/// A session that takes commands again on another copy of its land.
pub(crate) trait Retake: AsMut<Cache> + Send + 'static {
    fn over(cache: Cache) -> Self;
    fn take(&mut self, action: Action) -> Result<(), String>;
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

fn play_to<S: Retake>(next: &mut S, tick: u64) -> Result<(), String> {
    loop {
        let now = next.as_mut().trial_tick().ok_or("its delivery ended")?;
        if now == tick {
            return Ok(());
        }
        let ticks = tick.saturating_sub(now).min(3600) as u32;
        next.take(Action::Step { ticks })?;
        if next.as_mut().trial_tick() == Some(now) {
            return Err(format!("its delivery is at tick {now}, not {tick}"));
        }
    }
}

fn play<S: Retake>(
    next: &mut S,
    layout: Vec<(Action, Moved)>,
    people: Option<People>,
    harm: super::harm::Harm,
    delivery: Option<Delivery>,
) -> Result<(), String> {
    retake(next, layout.iter().map(|(edit, _)| edit))?;
    // Not what the layout alone would register: who is registered already
    // depends on all that was ever built and hired here.
    if let Some(people) = people {
        next.as_mut().populate(people, layout)?;
    }
    next.as_mut().harm = harm;
    if let Some(Delivery { tick, played }) = delivery {
        next.take(played.start)?;
        for (n, (at, order)) in played.orders.into_iter().enumerate() {
            play_to(next, at)?;
            next.as_mut().giver = played.givers.get(&n).cloned();
            let taken = next.take(order);
            next.as_mut().giver = None;
            taken?;
        }
        play_to(next, tick)?;
    }
    Ok(())
}

fn section(data: impl Serialize) -> Result<Value, String> {
    let data = serde_json::to_value(data).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "version": VERSION, "data": data }))
}

fn read<T: DeserializeOwned>(sections: &mut Map<String, Value>, name: &str) -> Result<T, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Versioned {
        version: u32,
        data: Value,
    }
    let value = sections
        .remove(name)
        .ok_or_else(|| format!("This save has no {name}"))?;
    let bad = |e| format!("This save's {name} cannot be read: {e}");
    let found: Versioned = serde_json::from_value(value).map_err(bad)?;
    if !(1..=VERSION).contains(&found.version) {
        return Err(format!(
            "This save's {name} is from another version of the game"
        ));
    }
    serde_json::from_value(found.data).map_err(bad)
}

impl Cache {
    pub(super) fn trial_tick(&self) -> Option<u64> {
        Some(self.prepared.as_ref()?.trial.tick())
    }

    fn plan(&self) -> Result<Plan, String> {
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
        Ok(Plan {
            kind: KIND.into(),
            plan: plan.finish(),
            seed: self.land.map_or(recipe.seed, |(relief, _)| relief.seed),
        })
    }

    /// A digest of each part of the outcome: the layout as routed, and
    /// every section of the delivery's own fingerprint.
    pub(super) fn outcome(&self, plan: &str) -> Result<BTreeMap<String, String>, String> {
        let nav = self.worker.navigation()?;
        let mut layout = Section::new("valley/layout");
        for part in [
            serde_json::to_vec(&(nav.layout(), &nav.pinned, &nav.closed)),
            serde_json::to_vec(
                &nav.passages
                    .values()
                    .map(|gate| &**gate)
                    .collect::<Vec<_>>(),
            ),
        ] {
            layout.blob(&part.map_err(|e| e.to_string())?);
        }
        if !nav.props.is_empty() {
            layout.blob(&serde_json::to_vec(&nav.props).map_err(|e| e.to_string())?);
        }
        let harm = self.harm.saved();
        if !harm.is_empty() {
            layout.blob(&serde_json::to_vec(&harm).map_err(|e| e.to_string())?);
        }
        for (id, door) in &nav.paths {
            let road = serde_json::to_vec(&door.road).map_err(|e| e.to_string())?;
            id.feed(&mut layout);
            door.center.feed(&mut layout);
            [door.line.0, door.line.1].feed(&mut layout);
            layout.blob(&road);
        }
        let mut people = Section::new("valley/people");
        self.people.feed(&mut people);
        (self.edits.iter()).for_each(|(_, moved)| moved.feed(&mut people));
        let mut parts = BTreeMap::from([
            ("layout".to_owned(), layout.finish()),
            ("people".to_owned(), people.finish()),
        ]);
        if let Some(Trial::Traffic(t)) = self.prepared.as_ref().map(|p| &p.trial) {
            let delivery = t.fingerprint_with_plan(plan.to_owned());
            parts.extend(
                (delivery.sections.into_iter()).map(|(name, d)| (format!("delivery {name}"), d)),
            );
        }
        Ok(parts)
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

    /// Whether a script has loaded crews in the delivery that runs.
    pub(super) fn scripted(&self) -> bool {
        let trial = self.prepared.as_ref().map(|p| &p.trial);
        matches!(trial, Some(Trial::Traffic(t))
            if t.supply.as_ref().is_some_and(|board| board.scripted))
    }

    pub(crate) fn save_slot(&mut self, slot: &str) -> Result<SlotReport, String> {
        let dir = self.slots()?.to_owned();
        // A replay does not stop between a tick and what follows from it, nor
        // before it is told what was seen by then.
        self.hear_out(None)?;
        if (self.edits.iter()).any(|(edit, _)| matches!(edit, Action::Save { .. })) {
            return Err(
                "This session has written changes into its package; open it again to save".into(),
            );
        }
        // Played back on the built-in rule, a scripted delivery would go
        // another way, and a save has no place for the script yet.
        if self.scripted() {
            return Err("A script has loaded crews in this delivery, and saves do not keep scripts yet · Clear it to save".into());
        }
        if self.played.as_ref().is_some_and(|played| played.scripted) {
            return Err("People set out while a script loaded the crews, and saves do not keep scripts yet · Once everyone has arrived, start or end a delivery, then save".into());
        }
        if !self.slot.built_in() {
            return Err("Saves do not keep scripts yet · Use the built-in rule to save".into());
        }
        let delivery = match (&self.prepared, &self.played) {
            (None, _) => None,
            (Some(p), Some(played)) => Some(Delivery {
                tick: p.trial.tick(),
                played: played.clone(),
            }),
            (Some(_), None) => return Err("A solo walk is not saved; clear it first".into()),
        };
        let sightings = section(self.keep()?)?;
        let plan = self.plan()?;
        let layout = delivery.as_ref().map_or(&self.edits, |d| &d.played.layout);
        let people = delivery.as_ref().map_or(&self.people, |d| &d.played.people);
        let harm = delivery
            .as_ref()
            .map_or(&self.harm, |d| &d.played.harm)
            .saved();
        let mut sections = serde_json::json!({
            "people": section(people)?,
            "names": section(self.people.names())?,
            "clock": section(self.environment)?,
            "layout": section(layout)?,
            "delivery": section(&delivery)?,
            "sightings": sightings,
            "outcome": section(self.outcome(&plan.plan)?)?,
        });
        // Nothing was hit in most, and an older game reads those.
        if !harm.is_empty() {
            sections["harm"] = section(harm)?;
        }
        // What is played again starts after a delivery that took them out.
        if !self.parted.is_empty() {
            sections["parted"] = section(&self.parted)?;
        }
        let payload = serde_json::to_vec(&sections).map_err(|e| e.to_string())?;
        let manifest = serde_json::to_string(&plan).map_err(|e| e.to_string())?;
        Ok(SlotReport {
            written: scenario::store(&dir, slot, &manifest, &payload)?,
            slot: slot.into(),
            plan: plan.plan,
            seed: plan.seed,
            tick: self.trial_tick(),
            minute: self.environment.minute(),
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
        let (written, manifest, payload) = scenario::fetch(&dir, slot)?;
        let here = self.plan()?;
        let saved: Plan = serde_json::from_str(&manifest)
            .ok()
            .filter(|saved: &Plan| saved.kind == KIND)
            .ok_or("This slot does not hold a save of a valley")?;
        if saved.seed != here.seed {
            return Err(format!(
                "This save is of another valley: its seed is {}, this one's is {}",
                saved.seed, here.seed
            ));
        }
        if saved.plan != here.plan {
            return Err(
                "This save is from another version of this valley: the game, its land or its roads have changed since".into(),
            );
        }
        let mut sections: Map<String, Value> =
            serde_json::from_slice(&payload).map_err(|e| format!("This save is damaged: {e}"))?;
        let clock: Environment = read(&mut sections, "clock")?;
        let outcome: BTreeMap<String, String> = read(&mut sections, "outcome")?;
        let older = (sections.get("people")).is_none_or(|p| p["version"] != VERSION);
        // A save from before there was a register makes one as it loads.
        let people: Option<People> = (sections.contains_key("people"))
            .then(|| read(&mut sections, "people"))
            .transpose()?;
        let names: BTreeMap<PersonId, String> = (sections.contains_key("names"))
            .then(|| read(&mut sections, "names"))
            .transpose()?
            .unwrap_or_default();
        let harm: Vec<_> = (sections.contains_key("harm"))
            .then(|| read(&mut sections, "harm"))
            .transpose()?
            .unwrap_or_default();
        let parted = (sections.contains_key("parted"))
            .then(|| read(&mut sections, "parted"))
            .transpose()?
            .unwrap_or_default();
        let named = people.is_some();
        let layout = if named {
            read(&mut sections, "layout")?
        } else {
            let edits: Vec<Action> = read(&mut sections, "layout")?;
            edits.into_iter().map(|e| (e, Moved::default())).collect()
        };
        // Before there was a register, orders went to carriers by number, and
        // those are nobody now.
        let delivery: Option<Delivery> =
            (read(&mut sections, "delivery")).map_err(|e| if older { OLDER.into() } else { e })?;
        let older = older && delivery.is_some();
        // A valley from before it had a time of its own knows of nobody.
        let kept = if sections.contains_key("sightings") {
            read(&mut sections, "sightings")?
        } else {
            let tick = delivery.as_ref().map(|d| d.tick);
            Kept::from_delivery(tick, clock)
        };
        if !kept.fits(self.side) {
            return Err("This save's sightings are of other land".into());
        }
        if let Some(name) = sections.keys().next() {
            return Err(format!(
                "This save holds {name}, which this version of the game cannot restore"
            ));
        }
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
            // What people saw comes from the save, whatever they would see now.
            cache.sightings.asleep = true;
            let mut next = S::over(cache);
            let harm = super::harm::Harm::restored(harm);
            play(&mut next, layout, people, harm, delivery).map_err(|e| {
                if older {
                    OLDER.into()
                } else {
                    format!("This save no longer plays out here: {e}")
                }
            })?;
            let cache = next.as_mut();
            cache.people.restore_names(names, cache.source.0.seed);
            cache.environment = clock;
            cache.parted = parted;
            if !kept.names_only(|id| cache.people.name(id).is_some()) {
                return Err("This save's sightings are of people it does not know".into());
            }
            cache.put_back(kept);
            let mut now = cache.outcome(&here.plan)?;
            if !named {
                now.retain(|part, _| part != "people" && part != "delivery people");
            }
            if now != outcome && older {
                return Err(OLDER.into());
            }
            if now != outcome {
                let part = (outcome.iter().chain(&now))
                    .find(|(name, _)| outcome.get(*name) != now.get(*name))
                    .map_or("outcome", |(name, _)| name);
                // Its orders are read, but people or goods move otherwise now.
                if part.starts_with("delivery") {
                    return Err(OLDER.into());
                }
                return Err(format!(
                    "This save plays out differently in this version of the game: its {part}"
                ));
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
                minute: clock.minute(),
                written,
            };
            Ok((next, report))
        })
    }
}
