//! What a building does, as data. An entry of assets/roles.json says what a
//! building of that role keeps, makes and uses up, and who works there; the
//! valley's supply plan follows from which buildings stand and what roads
//! join them. Its shape is an [`Archetype`], which knows nothing of goods.
use crate::{Archetype, basis::Stream};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Amount {
    pub good: String,
    pub units: u32,
}

/// So many units, every so many ticks.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    #[schemars(range(min = 1))]
    pub units: u32,
    #[schemars(range(min = 1))]
    pub ticks: u32,
}

crate::state::state!(plain Schedule);
crate::fingerprint::record!(Schedule: units, ticks);

static BOOK: LazyLock<Book> = LazyLock::new(|| {
    Book::load(include_str!("../assets/roles.json"))
        .unwrap_or_else(|e| panic!("assets/roles.json: {e}"))
});

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Book {
    goods: Vec<Good>,
    roles: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Good {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub id: String,
    pub name: String,
    pub shape: Archetype,
    pub group: String,
    pub purpose: String,
    #[serde(default)]
    household: Option<[u16; 2]>,
    #[serde(default)]
    pub reports: bool,
    #[serde(default)]
    pub gathers: bool,
    #[serde(default)]
    pub keeps: Vec<String>,
    #[serde(default)]
    pub stock: Vec<Amount>,
    #[serde(default)]
    pub makes: Option<Makes>,
    #[serde(default)]
    pub uses: Vec<Uses>,
    #[serde(default)]
    pub carriers: u16,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Makes {
    pub inputs: Vec<Amount>,
    pub output: Amount,
    pub ticks: u32,
    pub batches: u32,
    pub workers: u16,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Uses {
    pub good: String,
    pub schedule: Schedule,
    pub order: u32,
}

impl Book {
    fn load(json: &str) -> Result<Self, String> {
        let book: Self = serde_json::from_str(json).map_err(|e| {
            let all: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
            let mut roles = all["roles"].as_array().into_iter().flatten();
            let bad = roles.find(|role| Entry::deserialize(*role).is_err());
            bad.map_or(e.to_string(), |role| format!("role {}: {e}", role["id"]))
        })?;
        let mut seen = HashSet::new();
        for good in &book.goods {
            crate::validate_id(&good.id)?;
            if !seen.insert(&good.id) {
                return Err(format!("good {} is there twice", good.id));
            }
        }
        let known = |id: &str| {
            (book.goods.iter().any(|g| g.id == id))
                .then_some(())
                .ok_or_else(|| unknown(id))
        };
        let mut ids = HashSet::new();
        for role in &book.roles {
            crate::validate_id(&role.id)?;
            if !ids.insert(role.id.as_str()) {
                return Err(format!("role {} is there twice", role.id));
            }
            role.check(&known)
                .map_err(|e| format!("role {}: {e}", role.id))?;
        }
        if book.roles.len() > usize::from(u8::MAX) {
            return Err("too many roles".into());
        }
        for shape in Archetype::all() {
            if !book.roles.iter().any(|r| r.shape == shape) {
                return Err(format!("no role has the shape {}", shape.id()));
            }
        }
        Ok(book)
    }
}

fn unknown(good: &str) -> String {
    format!("there is no good {good}")
}

impl Entry {
    fn check(&self, known: &impl Fn(&str) -> Result<(), String>) -> Result<(), String> {
        let (makes, uses) = (self.makes.iter(), self.uses.iter());
        let amounts = (self.stock.iter()).chain(
            makes
                .clone()
                .flat_map(|m| m.inputs.iter().chain([&m.output])),
        );
        for amount in amounts.clone() {
            known(&amount.good)?;
            if amount.units == 0 {
                return Err(format!("no units of {}", amount.good));
            }
        }
        let used = uses.clone().map(|u| &u.good);
        used.chain(&self.keeps).try_for_each(|good| known(good))?;
        if self
            .household
            .is_some_and(|[min, max]| min < 1 || max > 12 || min > max)
        {
            return Err("its household needs an ordered range in 1..12".into());
        }
        if self.household.is_some() && !self.uses.is_empty() {
            return Err("people live in it, and only they use anything up".into());
        }
        if (self.uses.iter()).any(|u| u.schedule.units == 0 || u.schedule.ticks == 0) {
            return Err("it uses something up at no rate".into());
        }
        if (self.makes.as_ref())
            .is_some_and(|m| m.inputs.is_empty() || m.ticks == 0 || m.batches == 0)
        {
            return Err("what it makes needs inputs, ticks and batches".into());
        }
        if self.carriers == 0 && (self.makes.is_some() || !self.keeps.is_empty()) {
            return Err("nobody carries out what it has".into());
        }
        Ok(())
    }
}

impl Entry {
    pub fn holds(&self, good: &str) -> bool {
        let makes = self.makes.as_ref();
        let worked = makes.is_some_and(|m| {
            m.output.good == good || m.inputs.iter().any(|input| input.good == good)
        });
        worked || self.keeps_good(good) || self.uses.iter().any(|uses| uses.good == good)
    }

    pub(crate) fn keeps_good(&self, good: &str) -> bool {
        self.keeps.iter().any(|k| k == good)
    }

    pub(crate) fn starts(&self, good: &str) -> u32 {
        let stock = self.stock.iter().filter(|a| a.good == good);
        stock.map(|a| a.units).sum()
    }

    pub(crate) fn wants(&self, good: &str, has: u32) -> (u32, u32) {
        let inputs = self.makes.iter().flat_map(|m| {
            (m.inputs.iter()).map(|a| (&a.good, a.units.saturating_mul(m.batches), a.units))
        });
        let uses = (self.uses.iter()).map(|u| (&u.good, u.order, u.schedule.units));
        let all = (inputs.chain(uses)).filter(|(id, ..)| *id == good);
        let (wants, lot) = all.fold((0, 1), |(wants, lot): (u32, u32), (_, units, once)| {
            (wants.saturating_add(units), lot.max(once))
        });
        let has = if self.makes.is_some() { has } else { 0 };
        (wants.saturating_sub(has), lot)
    }
}

/// A role by its place in the book. Written as its id.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Role(u8);

crate::state::state!(plain Role);

impl Role {
    pub(crate) fn all() -> impl Iterator<Item = Self> + Clone {
        (0..BOOK.roles.len() as u8).map(Self)
    }

    /// What a building of this shape does unless it says otherwise: the role
    /// it shares its id with, or the first that has it.
    pub(crate) fn of(shape: Archetype) -> Self {
        let mut have = Self::all().filter(|role| role.entry().shape == shape);
        let twin = have.clone().find(|role| role.id() == shape.id());
        twin.or_else(|| have.next()).expect("a role for each shape")
    }

    pub(crate) fn entry(self) -> &'static Entry {
        &BOOK.roles[usize::from(self.0)]
    }

    pub(crate) fn id(self) -> &'static str {
        &self.entry().id
    }

    pub(crate) fn keeps(self, good: &str) -> bool {
        self.entry().keeps_good(good)
    }

    pub(crate) fn houses(self) -> bool {
        self.entry().household.is_some()
    }

    pub(crate) fn holds(self, good: &str) -> bool {
        let mut kinds = crate::Kind::all().filter(|kind| self.houses() && kind.lives_in_houses());
        self.entry().holds(good) || kinds.any(|k| k.needs().iter().any(|n| n.good == good))
    }

    /// On a stream of its own, so that it moves no other roll.
    pub(crate) fn household(self, seed: u32, id: &str) -> u16 {
        let Some([min, max]) = self.entry().household else {
            return 0;
        };
        min + Stream::named(seed, id).pick(u32::from(max - min) + 1) as u16
    }

    pub(crate) fn employs(self, makes: Option<&str>) -> bool {
        let role = self.entry();
        match makes {
            None => role.carriers > 0,
            Some(good) => (role.makes.as_ref()).is_some_and(|m| m.output.good == good),
        }
    }
}

impl From<Role> for String {
    fn from(role: Role) -> Self {
        role.id().into()
    }
}

impl TryFrom<String> for Role {
    type Error = String;

    fn try_from(id: String) -> Result<Self, String> {
        Self::all()
            .find(|role| role.id() == id)
            .ok_or_else(|| format!("there is no role {id}"))
    }
}

impl JsonSchema for Role {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Role".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let ids: Vec<_> = Self::all().map(Self::id).collect();
        schemars::json_schema!({
            "description": "A role from assets/roles.json",
            "type": "string",
            "enum": ids,
        })
    }
}

pub(crate) fn goods() -> &'static [Good] {
    &BOOK.goods
}

pub(crate) fn good(id: &str) -> Result<&'static Good, String> {
    (goods().iter().find(|g| g.id == id)).ok_or_else(|| unknown(id))
}

/// The first good a building needs for its role that no other building here
/// makes, or keeps some of when work starts.
#[cfg(feature = "viewer")]
pub(crate) fn unsupplied(
    at: &str,
    buildings: &[(&str, Role)],
    people: &Asked,
) -> Option<&'static Good> {
    let (_, role) = buildings.iter().find(|(id, _)| *id == at)?;
    goods().iter().find(|good| {
        let mut others = buildings.iter().filter(|(id, _)| *id != at);
        let (wants, _) = role.entry().wants(&good.id, role.entry().starts(&good.id));
        (wants != 0 || people.contains_key(&(at, &*good.id)))
            && !others.any(|(_, r)| {
                let has = r.entry().stock.iter().any(|a| a.good == good.id);
                r.employs(Some(&good.id)) || has && r.entry().keeps.contains(&good.id)
            })
    })
}

/// Share `units` out evenly in lots over the places. The first ones get what is
/// left over. A place with goods left in `has` comes before one without, and
/// what it is asked for is taken off.
pub(crate) fn deal<K: Copy + Ord>(
    units: u32,
    lot: u32,
    places: &[K],
    has: &mut BTreeMap<K, u32>,
) -> Vec<(K, u32)> {
    let mut shares: Vec<_> = places.iter().map(|&at| (at, 0)).collect();
    let mut left = units;
    let mut remaining_with_stock = has
        .iter()
        .filter(|&(k, &v)| v != 0 && places.contains(k))
        .count();
    for i in (0..places.len()).cycle() {
        if left == 0 {
            break;
        }
        let mut n = lot.min(left);
        if remaining_with_stock > 0 {
            let Some(rest) = has.get_mut(&places[i]).filter(|n| **n != 0) else {
                continue;
            };
            n = n.min(*rest);
            *rest -= n;
            if *rest == 0 {
                remaining_with_stock -= 1;
            }
        }
        shares[i].1 += n;
        left -= n;
    }
    shares.retain(|share| share.1 != 0);
    shares
}

pub(crate) type Asked<'a> = BTreeMap<(&'a str, &'a str), u32>;

pub(crate) fn ask<'a>(all: &mut Asked<'a>, home: &'a str, kind: crate::Kind, people: u16) {
    for need in kind.needs().iter().filter(|_| people != 0) {
        let units = need.units.get().saturating_mul(need.ahead.get());
        let sum = all.entry((home, &*need.good)).or_default();
        *sum = sum.saturating_add(units.saturating_mul(people.into()));
    }
}

pub(crate) fn asked<'a>(residents: impl IntoIterator<Item = (&'a str, crate::Kind)>) -> Asked<'a> {
    let mut all = Asked::new();
    for (home, kind) in residents {
        ask(&mut all, home, kind, 1);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_book_that_names_an_unknown_good_or_shape_is_refused() {
        let book = include_str!("../assets/roles.json");
        assert!(Book::load(book).is_ok());
        for (right, wrong) in [
            (r#""keeps": ["grain""#, r#""keeps": ["grian""#),
            (r#""shape": "mill""#, r#""shape": "mil""#),
        ] {
            assert!(book.contains(right));
            assert!(Book::load(&book.replace(right, wrong)).is_err());
        }
        // One that does not read is named.
        let why = Book::load(&book.replacen(r#""batches": 2, "#, "", 1)).unwrap_err();
        assert!(why.contains("mill") && why.contains("batches"), "{why}");
    }
}
