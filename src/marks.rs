//! Marks that a rule and the player both read: a name that `assets/marks.json`
//! declares, set on a person or a site. A script keeps nothing from one call
//! to the next, so whatever it has to remember it writes here, where the
//! player sees it and can change it. A mark has no value: it is on or off.
//! What a mark means is up to the rule that reads it.
use crate::{PersonId, state::Saved};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// What can carry a mark.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Carrier {
    Person,
    Site,
}

/// One mark as the data declares it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Declared {
    pub name: String,
    carried_by: Vec<Carrier>,
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    pub look: Look,
}

/// How a mark shows over whoever carries it. A stand-in.
#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Look {
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    pub color: [u8; 3],
}

impl Declared {
    pub fn carries(&self, carrier: Carrier) -> bool {
        self.carried_by.contains(&carrier)
    }
}

static DECLARED: LazyLock<Vec<Declared>> = LazyLock::new(|| {
    declare(include_str!("../assets/marks.json"))
        .unwrap_or_else(|e| panic!("assets/marks.json: {e}"))
});

fn declare(json: &str) -> Result<Vec<Declared>, String> {
    let marks: Vec<Declared> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut seen = BTreeSet::new();
    for mark in &marks {
        crate::validate_id(&mark.name).map_err(|e| format!("{:?}: {e}", mark.name))?;
        if !seen.insert(&mark.name) || mark.carried_by.is_empty() {
            return Err(format!(
                "{} is there twice, or carried by nothing",
                mark.name
            ));
        }
    }
    Ok(marks)
}

/// Every mark there is, in the order of the data.
pub(crate) fn declared() -> &'static [Declared] {
    &DECLARED
}

pub(crate) fn named(name: &str) -> Result<&'static Declared, String> {
    declared().iter().find(|d| d.name == name).ok_or_else(|| {
        let all: Vec<_> = declared().iter().map(|d| d.name.as_str()).collect();
        format!("no mark is named {name}: there are {}", all.join(", "))
    })
}

/// A new number for every change, so a view knows when to look again.
fn next() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The marks of the valley: on whom and on what, by name.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Marks {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    people: BTreeMap<PersonId, BTreeSet<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    sites: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip)]
    revision: u64,
}

/// What a save holds of them.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    people: BTreeMap<PersonId, BTreeSet<String>>,
    sites: BTreeMap<String, BTreeSet<String>>,
}

impl Saved for Marks {
    fn write(&self) -> Result<serde_json::Value, String> {
        let (people, sites) = (self.people.clone(), self.sites.clone());
        serde_json::to_value(Kept { people, sites }).map_err(|e| e.to_string())
    }

    /// A mark that the data no longer declares is no mark: the save is refused.
    fn read(from: serde_json::Value) -> Result<Self, String> {
        let Kept { people, sites } = serde_json::from_value(from).map_err(|e| e.to_string())?;
        let names = people.values().chain(sites.values()).flatten();
        names.clone().try_for_each(|name| named(name).map(drop))?;
        if people
            .values()
            .chain(sites.values())
            .any(BTreeSet::is_empty)
        {
            return Err("somebody carries an empty set of marks".into());
        }
        Ok(Self {
            people,
            sites,
            revision: next(),
        })
    }
}

impl Marks {
    /// Changes with every mark set or taken off, and with every load.
    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    pub(crate) fn any(&self) -> bool {
        !self.people.is_empty() || !self.sites.is_empty()
    }

    /// Those on a person, by name.
    pub(crate) fn of_person(&self, id: &PersonId) -> impl Iterator<Item = &str> {
        self.people
            .get(id)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }

    pub(crate) fn of_site(&self, id: &str) -> impl Iterator<Item = &str> {
        self.sites.get(id).into_iter().flatten().map(String::as_str)
    }

    /// Everyone who carries it, by id.
    pub(crate) fn people_with<'a>(&'a self, mark: &'a str) -> impl Iterator<Item = &'a PersonId> {
        let with = self.people.iter().filter(move |(_, on)| on.contains(mark));
        with.map(|(id, _)| id)
    }

    pub(crate) fn sites_with<'a>(&'a self, mark: &'a str) -> impl Iterator<Item = &'a String> {
        let with = self.sites.iter().filter(move |(_, on)| on.contains(mark));
        with.map(|(id, _)| id)
    }

    /// Set a mark on all of them, or take it off, or refuse and change
    /// nothing. Whom it names has to be here, and of what the mark is for.
    pub(crate) fn set(
        &mut self,
        mark: &str,
        on: bool,
        people: &[PersonId],
        sites: &[String],
        here: Here<'_>,
    ) -> Result<(), String> {
        let declared = named(mark)?;
        // On nobody is nothing to do, as when a rule found nobody marked.
        if people.is_empty() && sites.is_empty() {
            return Ok(());
        }
        for (some, carrier, what) in [
            (!people.is_empty(), Carrier::Person, "people"),
            (!sites.is_empty(), Carrier::Site, "sites"),
        ] {
            if some && !declared.carries(carrier) {
                return Err(format!("{mark} is no mark for {what}"));
            }
        }
        if let Some(id) = people.iter().find(|id| !(here.person)(id)) {
            return Err(format!("nobody here is {id}"));
        }
        if let Some(id) = sites.iter().find(|id| !(here.site)(id)) {
            return Err(format!("no building here is {id}"));
        }
        let changed = |marks: &mut BTreeSet<String>| match on {
            true => marks.insert(mark.into()),
            false => marks.remove(mark),
        };
        let mut any = false;
        for id in people {
            any |= changed(self.people.entry(id.clone()).or_default());
        }
        for id in sites {
            any |= changed(self.sites.entry(id.clone()).or_default());
        }
        self.keep(here);
        if any {
            self.revision = next();
        }
        Ok(())
    }

    /// Only the marks of whoever and whatever is still here.
    pub(crate) fn keep(&mut self, here: Here<'_>) {
        let before = (self.people.len(), self.sites.len());
        (self.people).retain(|id, on| !on.is_empty() && (here.person)(id));
        (self.sites).retain(|id, on| !on.is_empty() && (here.site)(id));
        if before != (self.people.len(), self.sites.len()) {
            self.revision = next();
        }
    }
}

/// Who and what is here to carry a mark.
#[derive(Clone, Copy)]
pub(crate) struct Here<'a> {
    pub person: &'a dyn Fn(&PersonId) -> bool,
    pub site: &'a dyn Fn(&str) -> bool,
}
