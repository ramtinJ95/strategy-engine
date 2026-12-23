//! Who lives in the valley. A person is registered once, under the site
//! they first belonged to, and keeps that id for good: it says where they
//! were registered, never where they live or work now. The register is the
//! truth about a person who exists. A layout mints only ids it has never
//! recorded, so nobody appears twice however often a house is rebuilt.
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
#[serde(transparent)]
pub(crate) struct People(BTreeMap<PersonId, Person>);

impl People {
    pub(crate) fn get(&self, id: &PersonId) -> Option<&Person> {
        self.0.get(id).filter(|p| !p.away())
    }

    /// Everyone who lives or works here, by id.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&PersonId, &Person)> {
        self.0.iter().filter(|(_, p)| !p.away())
    }

    /// Follow the layout: `sites` holds every building and how many people
    /// it houses. Whoever loses their house keeps their work, and the other
    /// way round. A dwelling takes back its own people who have no home, and
    /// registers only those it never had.
    pub(crate) fn settle(&mut self, sites: &BTreeMap<&str, u16>) {
        for person in self.0.values_mut() {
            (person.work).take_if(|site| !sites.contains_key(site.as_str()));
            (person.home).take_if(|site| sites.get(site.as_str()).is_none_or(|&n| n == 0));
        }
        for (&site, &size) in sites {
            for n in 1..=size {
                let person = self.0.entry(PersonId::new(site, n)).or_default();
                person.home.get_or_insert_with(|| site.into());
            }
        }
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
        let mut free = self.0.clone();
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
                if !self.0.get(&id).is_some_and(taken) {
                    self.0.entry(id.clone()).or_default();
                    free.remove(&id);
                    crew.push(id);
                }
            }
            crew.sort();
        }
        self.0.values_mut().for_each(|p| p.work = None);
        for (&(site, _), crew) in crews.iter().zip(&seats) {
            for id in crew {
                self.0.get_mut(id).expect("registered").work = Some(site.into());
            }
        }
        seats.into_iter().flatten().collect()
    }
}

impl Canonical for People {
    fn feed(&self, out: &mut Section) {
        self.0.len().feed(out);
        for (id, Person { home, work }) in &self.0 {
            id.feed(out);
            home.feed(out);
            work.feed(out);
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
}
