//! Who lives in the valley. A person is registered once, under the site
//! they first belonged to, and keeps that id for good: it says where they
//! were registered, never where they live or work now. The register is the
//! truth about a person who exists. Housing is capacity: whoever has no home
//! moves into a free place before anyone new is registered for it.
use crate::fingerprint::{Canonical, Section};
use glam::DVec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, str::FromStr, sync::Arc};

/// `plot4.2`: the second person registered under plot4. No site id holds a
/// dot, so the two never read as each other.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct PersonId {
    site: Arc<str>,
    n: u16,
}

impl PersonId {
    fn new(site: &str, n: u16) -> Self {
        Self {
            site: site.into(),
            n,
        }
    }
}

impl fmt::Display for PersonId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.site, self.n)
    }
}

impl FromStr for PersonId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let parts = s.rsplit_once('.').and_then(|(site, n)| {
            crate::validate_id(site).ok()?;
            Some(Self::new(site, n.parse().ok()?))
        });
        // One spelling each: no plus sign or leading zero.
        parts
            .filter(|id| id.n > 0 && id.to_string() == s)
            .ok_or_else(|| format!("{s} is not a person: expected an id like plot4.2"))
    }
}

impl TryFrom<String> for PersonId {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<PersonId> for String {
    fn from(id: PersonId) -> Self {
        id.to_string()
    }
}

impl Canonical for PersonId {
    fn feed(&self, out: &mut Section) {
        self.site.as_ref().feed(out);
        self.n.feed(out);
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Person {
    pub home: Option<String>,
    pub work: Option<String>,
}

impl Person {
    /// Neither lives nor works here. The record stays, so that whoever comes
    /// back is the same person.
    fn away(&self) -> bool {
        self.home.is_none() && self.work.is_none()
    }
}

/// Where someone is: inside a building, or out on the ground.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum At {
    Site(String),
    Ground([f64; 2]),
}

impl At {
    pub(crate) fn ground(p: DVec3) -> Self {
        Self::Ground([p.x, p.z])
    }
}

/// One line of the census.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Listed {
    pub id: PersonId,
    /// Null for hands who found no house.
    pub home: Option<String>,
    pub work: Option<String>,
    pub at: At,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct People {
    persons: BTreeMap<PersonId, Person>,
    /// For each layout edit that can be undone, oldest first: everyone it
    /// changed, as they were. None is someone it registered.
    undo: Vec<BTreeMap<PersonId, Option<Person>>>,
}

impl People {
    pub(crate) fn get(&self, id: &PersonId) -> Option<&Person> {
        self.persons.get(id).filter(|p| !p.away())
    }

    /// Everyone who lives or works here, by id.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&PersonId, &Person)> {
        self.persons.iter().filter(|(_, p)| !p.away())
    }

    /// Follow the layout: `sites` holds every building and how many people
    /// it has room for. Whoever loses their house keeps their work, and the
    /// other way round. Free places go to those without a home, whoever
    /// works before whoever is away, and then to new people.
    pub(crate) fn settle(&mut self, sites: &BTreeMap<&str, u16>) {
        let mut living: BTreeMap<String, u16> = BTreeMap::new();
        for person in self.persons.values_mut() {
            (person.work).take_if(|site| !sites.contains_key(site.as_str()));
            (person.home).take_if(|site| sites.get(site.as_str()).is_none_or(|&n| n == 0));
            if let Some(home) = &person.home {
                *living.entry(home.clone()).or_default() += 1;
            }
        }
        let homeless = |works: bool| {
            (self.persons.iter())
                .filter(move |(_, p)| p.home.is_none() && p.work.is_some() == works)
                .map(|(id, _)| id.clone())
        };
        let mut waiting = (homeless(true).chain(homeless(false)))
            .collect::<Vec<_>>()
            .into_iter();
        for (&site, &size) in sites {
            for _ in living.get(site).copied().unwrap_or(0)..size {
                let id = waiting.next().unwrap_or_else(|| {
                    (1..)
                        .map(|n| PersonId::new(site, n))
                        .find(|id| !self.persons.contains_key(id))
                        .expect("fewer people than numbers")
                });
                self.persons.entry(id).or_default().home = Some(site.into());
            }
        }
    }

    /// Settle after a layout edit, so that `undo` can take it back.
    pub(crate) fn edit(&mut self, sites: &BTreeMap<&str, u16>) {
        let before = self.persons.clone();
        self.settle(sites);
        let changed = (self.persons.iter())
            .filter(|(id, now)| before.get(id) != Some(now))
            .map(|(id, _)| (id.clone(), before.get(id).cloned()))
            .collect();
        if self.undo.len() == crate::regions::LAYOUT_HISTORY {
            self.undo.remove(0);
        }
        self.undo.push(changed);
    }

    /// Take the last edit back: everyone lives where they lived before it.
    /// Work given since then stays, and so does whoever has it.
    pub(crate) fn undo(&mut self, sites: &BTreeMap<&str, u16>) {
        for (id, was) in self.undo.pop().expect("undo of a layout edit") {
            let Some(person) = self.persons.get_mut(&id) else {
                continue;
            };
            let new = was.is_none();
            let was = was.unwrap_or_default();
            person.home = was.home;
            person.work = person.work.take().or(was.work);
            if new && person.away() {
                self.persons.remove(&id);
            }
        }
        self.settle(sites);
    }

    /// Fill each crew, in seat order: first whoever works there already, then
    /// the free people who live nearest by the way they would walk. `far` is
    /// that way in metres, or None without one. What is still missing comes
    /// from outside, registered under the workplace and without a home.
    /// Nobody else has work after this.
    pub(crate) fn hire(
        &mut self,
        crews: &[(&str, u16)],
        mut far: impl FnMut(&str, &str) -> Option<f64>,
    ) -> Vec<PersonId> {
        let mut free = self.persons.clone();
        let mut seats: Vec<Vec<PersonId>> = crews
            .iter()
            .map(|&(site, count)| {
                let ids: Vec<_> = (free.iter())
                    .filter(|(_, p)| p.work.as_deref() == Some(site))
                    .map(|(id, _)| id.clone())
                    .take(count.into())
                    .collect();
                ids.iter().for_each(|id| drop(free.remove(id)));
                ids
            })
            .collect();
        for (&(site, count), crew) in crews.iter().zip(&mut seats) {
            let missing = usize::from(count) - crew.len();
            if missing == 0 {
                continue;
            }
            let mut ways: BTreeMap<&str, Option<f64>> = BTreeMap::new();
            let mut near: Vec<(f64, PersonId)> = Vec::new();
            for (id, person) in &free {
                let Some(home) = person.home.as_deref() else {
                    continue;
                };
                let way = *ways.entry(home).or_insert_with(|| {
                    if home == site {
                        Some(0.)
                    } else {
                        far(home, site)
                    }
                });
                near.extend(way.map(|metres| (metres, id.clone())));
            }
            near.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            crew.extend(near.into_iter().take(missing).map(|(_, id)| id));
            crew.iter().for_each(|id| drop(free.remove(id)));
        }
        for (&(site, count), crew) in crews.iter().zip(&mut seats) {
            let mut n = 0;
            while crew.len() < count.into() {
                n += 1;
                let id = PersonId::new(site, n);
                let taken = |p: &Person| p.home.is_some() || !free.contains_key(&id);
                if !self.persons.get(&id).is_some_and(taken) {
                    self.persons.entry(id.clone()).or_default();
                    free.remove(&id);
                    crew.push(id);
                }
            }
            crew.sort();
        }
        // Nor do they get any back by an undo.
        let before = self.undo.iter_mut().flat_map(|step| step.values_mut());
        (self.persons.values_mut())
            .chain(before.flatten())
            .for_each(|p| p.work = None);
        for (&(site, _), crew) in crews.iter().zip(&seats) {
            for id in crew {
                self.persons.get_mut(id).expect("registered").work = Some(site.into());
            }
        }
        seats.into_iter().flatten().collect()
    }
}

crate::fingerprint::record!(Person: home, work);

impl Canonical for People {
    fn feed(&self, out: &mut Section) {
        let Self { persons, undo } = self;
        persons.len().feed(out);
        for (id, person) in persons {
            id.feed(out);
            person.feed(out);
        }
        undo.len().feed(out);
        for step in undo {
            step.len().feed(out);
            for (id, was) in step {
                id.feed(out);
                was.feed(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crew_is_filled_by_the_way_to_work_and_then_from_outside() {
        let id = |s: &str| s.parse::<PersonId>().unwrap();
        let mut people = People::default();
        people.settle(&[("a", 1), ("b", 2), ("mill", 0)].into());
        let far = |from: &str, _: &str| (from != "a").then_some(5.);
        // Nobody walks to work from a. The third hand has no house.
        let crew = people.hire(&[("mill", 3)], far);
        assert_eq!(crew, ["b.1", "b.2", "mill.1"].map(id));
        assert_eq!(people.iter().count(), 4);
        // Whoever works there stays, and hands who leave can come back.
        assert_eq!(people.hire(&[("mill", 1)], far), [id("b.1")]);
        assert_eq!(people.get(&id("mill.1")), None);
        assert_eq!(people.hire(&[("mill", 3)], far), crew);
        for bad in ["b", "b.0", "b.01", "b.+1", ".1", "b c.1"] {
            assert!(bad.parse::<PersonId>().is_err(), "{bad}");
        }
    }

    #[test]
    fn a_free_place_goes_to_the_homeless_first_and_undo_gives_it_back() {
        let id = |s: &str| s.parse::<PersonId>().unwrap();
        let home = |people: &People, s: &str| people.get(&id(s)).and_then(|p| p.home.clone());
        let far = |_: &str, _: &str| Some(1.);
        let mut people = People::default();
        people.settle(&[("a", 1), ("b", 1), ("mill", 0)].into());
        assert_eq!(people.hire(&[("mill", 2)], far), ["a.1", "b.1"].map(id));
        assert_eq!(people.hire(&[("mill", 1)], far), [id("a.1")]);
        people.edit(&[("b", 1), ("mill", 0)].into());
        let without_a = people.clone();
        people.edit(&[("mill", 0)].into());
        // One place for two: a.1 has work. Then b.1, then somebody new.
        people.edit(&[("c", 1), ("mill", 0)].into());
        assert_eq!(home(&people, "a.1").as_deref(), Some("c"));
        people.edit(&[("c", 1), ("d", 2), ("mill", 0)].into());
        assert_eq!(home(&people, "b.1").as_deref(), Some("d"));
        assert_eq!(home(&people, "d.1").as_deref(), Some("d"));
        // Whoever was hired since keeps the job when their house is undone.
        assert_eq!(people.hire(&[("mill", 3)], far).len(), 3);
        people.undo(&[("c", 1), ("mill", 0)].into());
        assert_eq!(home(&people, "d.1"), None);
        assert!(people.get(&id("d.1")).is_some_and(|p| p.work.is_some()));
        // Nobody else is left over, and everyone is back where they lived.
        assert_eq!(people.hire(&[("mill", 1)], far), [id("a.1")]);
        people.undo(&[("mill", 0)].into());
        people.undo(&[("b", 1), ("mill", 0)].into());
        assert_eq!(home(&people, "b.1").as_deref(), Some("b"));
        assert_eq!(people.get(&id("a.1")), without_a.get(&id("a.1")));
    }
}
