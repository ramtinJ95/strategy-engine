//! What a building does, as data. An entry of assets/roles.json says what a
//! building of that role keeps, makes and uses up, and who works there; the
//! valley's supply plan follows from which buildings stand and what roads
//! join them. Its shape is an [`Archetype`], which knows nothing of goods.
use crate::{
    Archetype,
    generate::Stream,
    traffic::{Amount, Crew, Demand, Need, Process, Schedule, Stock, SupplyPlan},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::LazyLock,
};

static BOOK: LazyLock<Book> = LazyLock::new(|| {
    Book::load(include_str!("../assets/roles.json"))
        .unwrap_or_else(|e| panic!("assets/roles.json: {e}"))
});

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Book {
    /// Every good there is, in the order menus and plans go by.
    goods: Vec<Good>,
    roles: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Good {
    pub id: String,
    pub name: String,
}

/// What a building of one role is and does.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub id: String,
    /// What a player calls it.
    pub name: String,
    pub shape: Archetype,
    /// The menu of the build bar it is found under.
    pub group: String,
    /// What it is for, in a player's words.
    pub purpose: String,
    /// Fewest and most people who live in one; nobody when absent.
    #[serde(default)]
    household: Option<[u16; 2]>,
    /// Whoever comes here tells what they have seen.
    #[serde(default)]
    pub reports: bool,
    /// Whoever has no home stays by the door of the first of these.
    #[serde(default)]
    pub gathers: bool,
    /// Goods it takes in from whoever makes them and hands on to whoever
    /// needs them.
    #[serde(default)]
    pub keeps: Vec<String>,
    /// What lies there when work starts.
    #[serde(default)]
    pub stock: Vec<Amount>,
    #[serde(default)]
    pub makes: Option<Makes>,
    /// What it uses up by itself. In one that houses people only they do, by
    /// their kind.
    #[serde(default)]
    pub uses: Vec<Uses>,
    /// Who carries its goods out.
    #[serde(default)]
    pub carriers: u16,
}

/// A process, wherever its role stands.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Makes {
    pub inputs: Vec<Amount>,
    pub output: Amount,
    pub ticks: u32,
    /// The batches it keeps inputs for, there and on order. The stores order
    /// as many of what it makes when work starts, and no more by themselves.
    batches: u32,
    pub workers: u16,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Uses {
    pub good: String,
    pub schedule: Schedule,
    /// The units it orders when work starts, and keeps ahead from then on:
    /// never less than it uses up at once.
    order: u32,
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
    /// Whether there is a place for a good: it is kept, used up, worked or made.
    pub fn holds(&self, good: &str) -> bool {
        let makes = self.makes.as_ref();
        let worked = makes.is_some_and(|m| {
            m.output.good == good || m.inputs.iter().any(|input| input.good == good)
        });
        worked
            || self.keeps.iter().any(|keeps| keeps == good)
            || self.uses.iter().any(|uses| uses.good == good)
    }

    /// How much of a good lies there when work starts.
    fn starts(&self, good: &str) -> u32 {
        let stock = self.stock.iter().filter(|a| a.good == good);
        stock.map(|a| a.units).sum()
    }

    /// How much of a good it orders when it has so much, and how much of it
    /// is of use at once.
    fn wants(&self, good: &str, has: u32) -> (u32, u32) {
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

    /// Whether people live in one.
    pub(crate) fn houses(self) -> bool {
        self.entry().household.is_some()
    }

    /// Whether there is a place for a good: in the building, or with those who
    /// live there.
    pub(crate) fn holds(self, good: &str) -> bool {
        let mut kinds = crate::Kind::all().filter(|kind| self.houses() && kind.lives_in_houses());
        self.entry().holds(good) || kinds.any(|k| k.needs().iter().any(|n| n.good == good))
    }

    /// How many people live in the building `id` of this role in a valley of
    /// this seed. On a stream of its own, so that it moves no other roll.
    pub(crate) fn household(self, seed: u32, id: &str) -> u16 {
        let Some([min, max]) = self.entry().household else {
            return 0;
        };
        min + Stream::named(seed, id).pick(u32::from(max - min) + 1) as u16
    }

    /// Whether there is this work in it: to make a good, or to carry.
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

/// A good by its id, or that there is none.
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
    for i in (0..places.len()).cycle() {
        if left == 0 {
            break;
        }
        let mut n = lot.min(left);
        if places.iter().any(|at| has.get(at).is_some_and(|&n| n != 0)) {
            let Some(rest) = has.get_mut(&places[i]).filter(|n| **n != 0) else {
                continue;
            };
            n = n.min(*rest);
            *rest -= n;
        }
        shares[i].1 += n;
        left -= n;
    }
    shares.retain(|share| share.1 != 0);
    shares
}

/// The units that are ordered when work starts for those who live in a
/// building, whatever lies there, by its id and the good.
pub(crate) type Asked<'a> = BTreeMap<(&'a str, &'a str), u32>;

/// So many people of a kind ask for what they need where they live.
pub(crate) fn ask<'a>(all: &mut Asked<'a>, home: &'a str, kind: crate::Kind, people: u16) {
    for need in kind.needs().iter().filter(|_| people != 0) {
        let units = need.units.get().saturating_mul(need.ahead.get());
        let sum = all.entry((home, &*need.good)).or_default();
        *sum = sum.saturating_add(units.saturating_mul(people.into()));
    }
}

/// Orders of a good that make up for each other.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Share {
    /// Whoever keeps it takes what is made at a place.
    Made(String, String),
    /// A place that needs it takes it from any that has it.
    Needed(String, String),
}

/// What is left of the work once a delivery runs.
#[derive(Default)]
pub(crate) struct Left {
    /// What lies at a place, or comes there, that no other order takes.
    pub has: BTreeMap<(String, String), u32>,
    /// What is still to be ordered, unless it is all that a role says.
    pub units: BTreeMap<Share, u32>,
    /// Orders that stay as they are: how much from or to whom.
    pub stays: BTreeMap<Share, Vec<(String, u32)>>,
    /// From whom to whom a good goes when work starts: who is asked for it
    /// once there is none left anywhere.
    pub gives: BTreeSet<[String; 3]>,
}

/// The ways from each building to the others, the nearest first.
type Near<'a> = BTreeMap<&'a str, Vec<(f64, &'a str, &'static Entry)>>;

fn near<'a>(
    buildings: &[(&'a str, Role)],
    mut far: impl FnMut(&str, &str) -> Option<f64>,
) -> Near<'a> {
    let all = || buildings.iter().map(|&(id, role)| (id, role.entry()));
    let mut near = BTreeMap::new();
    for (at, _) in all() {
        let mut ways: Vec<_> = (all().filter(|(id, _)| *id != at))
            .filter_map(|(id, role)| Some((far(id, at)?, id, role)))
            .collect();
        ways.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.insert(at, ways);
    }
    near
}

/// The orders of [`plan`] for what is `left`.
pub(crate) fn orders(
    buildings: &[(&str, Role)],
    people: &Asked,
    far: impl FnMut(&str, &str) -> Option<f64>,
    left: &Left,
) -> Vec<Demand> {
    share(buildings, people, &near(buildings, far), Some(left))
}

/// Without a delivery each place has what its role starts with.
fn share(
    buildings: &[(&str, Role)],
    people: &Asked,
    near: &Near<'_>,
    left: Option<&Left>,
) -> Vec<Demand> {
    let has = |id: &str, role: &Entry, good: &str| match left {
        Some(left) => left
            .has
            .get(&(id.into(), good.into()))
            .copied()
            .unwrap_or(0),
        None => role.starts(good),
    };
    let units = |share: &Share| left?.units.get(share).copied();
    let stays = |share: &Share| left?.stays.get(share);
    let all = || buildings.iter().map(|&(id, role)| (id, role.entry()));
    let who = |at: &str, does: &dyn Fn(&Entry) -> bool| -> Vec<&str> {
        let found = near[at].iter().filter(|(_, _, role)| does(role));
        found.map(|&(_, id, _)| id).collect()
    };
    let mut requests = Vec::new();
    let mut order = |from: &str, to: &str, good: &Good, units| {
        requests.push(Demand {
            from: from.into(),
            to: to.into(),
            good: good.id.clone(),
            units,
        });
    };
    for good in goods() {
        let keeps = |role: &Entry| role.keeps.contains(&good.id);
        let makes = |role: &Entry| {
            let output = role.makes.as_ref().map(|m| &m.output);
            output.is_some_and(|output| output.good == good.id)
        };
        // What each place will have to give: what it keeps from the start, is
        // sent, or makes and sends to nobody.
        let mut gives: BTreeMap<&str, u32> = BTreeMap::new();
        let mut give = |at, units| {
            let has = gives.entry(at).or_default();
            *has = has.saturating_add(units);
        };
        for (id, role) in all().filter(|(_, role)| keeps(role)) {
            give(id, has(id, role, &good.id));
        }
        for (id, role) in all().filter(|(_, role)| makes(role)) {
            let process = role.makes.as_ref().expect("it makes this");
            let batch = process.output.units;
            let made = Share::Made(id.into(), good.id.clone());
            let all = batch.saturating_mul(process.batches);
            let all = units(&made).unwrap_or(all);
            let to = who(id, &keeps);
            if keeps(role) || to.is_empty() {
                give(id, all);
                continue;
            }
            if let Some(stays) = stays(&made) {
                stays.iter().for_each(|(to, units)| give(to, *units));
                continue;
            }
            for (to, units) in deal(all, batch, &to, &mut BTreeMap::new()) {
                order(id, to, good, units);
                give(to, units);
            }
        }
        gives.retain(|_, units| *units != 0);
        let sources: BTreeSet<_> = gives.keys().copied().collect();
        for (id, role) in all().filter(|(_, role)| !keeps(role)) {
            let needed = Share::Needed(id.into(), good.id.clone());
            if let Some(stays) = stays(&needed) {
                for (from, units) in stays {
                    if let Some(has) = gives.get_mut(from.as_str()) {
                        *has = has.saturating_sub(*units);
                    }
                }
                continue;
            }
            let (wants, lot) = role.wants(&good.id, has(id, role, &good.id));
            let theirs = people.get(&(id, &*good.id)).copied().unwrap_or(0);
            let wants = units(&needed).unwrap_or(wants.saturating_add(theirs));
            let mut from = who(id, &|_| true);
            match from.iter().any(|at| sources.contains(at)) {
                true => from.retain(|at| sources.contains(at)),
                false => from.retain(|&at| {
                    let way = [at, id, &good.id].map(String::from);
                    left.is_some_and(|left| left.gives.contains(&way))
                }),
            }
            for (from, units) in deal(wants, lot, &from, &mut gives) {
                order(from, id, good, units);
            }
        }
    }
    requests
}

/// The work these buildings have for each other, in the order given. Goods go
/// from who makes them to who keeps them and on to who needs them, or
/// straight there where nobody keeps them. Several who could give or take share
/// evenly, however far they are; only what does not divide goes to the nearest.
/// Nothing is ordered from a place that neither has the good nor is sent any.
/// `far` is the way between two of them,
/// or None without one: whoever no way leads to neither gives, takes nor
/// makes anything, and only uses up what it has.
pub(crate) fn plan(
    buildings: &[(&str, Role)],
    people: &Asked,
    far: impl FnMut(&str, &str) -> Option<f64>,
) -> Result<SupplyPlan, String> {
    let all = || buildings.iter().map(|&(id, role)| (id, role.entry()));
    let near = near(buildings, far);
    let requests = share(buildings, people, &near, None);
    if requests.is_empty() {
        return Err(
            "Nobody here has goods that another building needs · Build more or change a Role"
                .into(),
        );
    }
    let production: Vec<_> = all()
        .filter(|(id, _)| !near[id].is_empty())
        .filter_map(|(id, role)| {
            let process = role.makes.as_ref()?;
            Some(Process {
                site: id.into(),
                inputs: process.inputs.clone(),
                output: process.output.clone(),
                batches: process.batches,
                ticks: process.ticks,
                workers: process.workers,
            })
        })
        .collect();
    let own = all()
        .flat_map(|(id, role)| role.uses.iter().map(move |uses| (id, uses)))
        .map(|(id, uses)| Need {
            site: id.into(),
            good: uses.good.clone(),
            schedule: Some(uses.schedule),
            keeps: uses.order,
        });
    let theirs = people.keys().map(|&(id, good)| Need {
        site: id.into(),
        good: good.into(),
        schedule: None,
        keeps: 0,
    });
    let needs: Vec<_> = own.chain(theirs).collect();
    // Only what someone has a use for is counted.
    let counts = |site: &str, good: &str| {
        (requests.iter()).any(|r| r.good == good && (r.from == site || r.to == site))
            || (needs.iter()).any(|n| n.site == site && n.good == good)
            || (production.iter().filter(|p| p.site == site))
                .any(|p| p.inputs.iter().chain([&p.output]).any(|a| a.good == good))
    };
    let lies = |(id, amount): (&str, &Amount)| Stock {
        site: id.into(),
        good: amount.good.clone(),
        units: amount.units,
    };
    let stock = all()
        .flat_map(|(id, role)| role.stock.iter().map(move |amount| (id, amount)))
        .filter(|(id, amount)| counts(id, &amount.good))
        .map(lies)
        .collect();
    let carries = |site: &str| requests.iter().any(|r| r.from == site);
    let kept = (all().flat_map(|(id, role)| role.stock.iter().map(move |a| (id, role, a))))
        .filter(|(id, role, a)| role.keeps.contains(&a.good) && carries(id) && !counts(id, &a.good))
        .map(|(id, _, a)| lies((id, a)))
        .collect();
    let crews = all()
        .filter(|(id, _)| requests.iter().any(|r| r.from == *id))
        .map(|(id, role)| Crew {
            home: id.into(),
            count: role.carriers,
        })
        .collect();
    Ok(SupplyPlan {
        right_of_way: true,
        fair: true,
        feeds: true,
        crews,
        stock,
        requests,
        production,
        needs,
        kept,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_mills_on_the_road_grind_and_nothing_is_asked_of_the_one_off_it() {
        let role = |id: &str| Role::try_from(id.to_owned()).unwrap();
        let valley = [
            ("a", role("store")),
            ("b", role("mill")),
            ("c", role("watermill")),
            ("d", role("mill")),
            ("e", role("house")),
            ("f", role("house")),
        ];
        let eat = Asked::from([(("e", "bread"), 2), (("f", "bread"), 2)]);
        let far = |from: &str, to: &str| (from != "d" && to != "d").then_some(1.);
        let plan = plan(&valley, &eat, far).unwrap();
        let works: Vec<_> = plan.production.iter().map(|p| p.site.as_str()).collect();
        assert_eq!(works, ["b", "c"]);
        for mill in works {
            let grain = |r: &&Demand| r.to == mill && r.good == "grain";
            assert!(plan.requests.iter().any(|r| grain(&r) && r.units > 0));
        }
        assert!(!plan.requests.iter().any(|r| r.from == "d" || r.to == "d"));
        // Nobody bakes: the house goes on using up bread, and its card says why.
        assert!(plan.needs.iter().any(|n| n.site == "e"));
        #[cfg(feature = "viewer")]
        {
            assert!(unsupplied("d", &valley, &eat).is_none());
            assert_eq!(unsupplied("e", &valley, &eat).unwrap().id, "bread");
        }
    }

    #[test]
    fn every_order_is_from_a_place_that_has_or_is_sent_the_good() {
        let role = |id: &str| Role::try_from(id.to_owned()).unwrap();
        // More stores than the bakery has batches, and they do not divide.
        let mut town = vec![("mill", role("mill")), ("bakery", role("bakery"))];
        town.extend(["s1", "s2", "s3"].map(|id| (id, role("store"))));
        town.extend(["h1", "h2", "h3", "h4"].map(|id| (id, role("house"))));
        let eat = Asked::from(["h1", "h2", "h3", "h4"].map(|id| ((id, "bread"), 2)));
        let plan = plan(&town, &eat, |_, _| Some(1.)).unwrap();
        let sum = |ours: &dyn Fn(&&Demand) -> bool| -> u32 {
            plan.requests.iter().filter(ours).map(|r| r.units).sum()
        };
        // What a place has of a good beyond what is ordered from it.
        let spare = |at: &str, good: &str| {
            let stock = (plan.stock.iter()).filter(|s| s.site == at && s.good == good);
            let made = (plan.production.iter()).filter(|p| p.site == at && p.output.good == good);
            let has = stock.map(|s| s.units).sum::<u32>()
                + made.map(|p| p.output.units * p.batches).sum::<u32>()
                + sum(&|r| r.to == at && r.good == good);
            assert!(has != 0, "{at} is never sent {good}");
            i64::from(has) - i64::from(sum(&|r| r.from == at && r.good == good))
        };
        assert!(plan.requests.iter().any(|r| r.to == "h4"));
        // A delivery refuses to start with goods that nothing there uses.
        for s in &plan.stock {
            let moved = |r: &Demand| r.good == s.good && (r.from == s.site || r.to == s.site);
            let used = plan
                .needs
                .iter()
                .any(|n| (&n.site, &n.good) == (&s.site, &s.good))
                || (plan.production.iter().filter(|p| p.site == s.site))
                    .any(|p| p.inputs.iter().any(|input| input.good == s.good));
            assert!(used || plan.requests.iter().any(moved), "{s:?}");
        }
        for r in &plan.requests {
            // Too much is asked of one only once nobody else has any left.
            if spare(&r.from, &r.good) < 0 {
                let others = plan.requests.iter().filter(|o| o.good == r.good);
                assert!(others.into_iter().all(|o| spare(&o.from, &o.good) <= 0));
            }
        }
    }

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
