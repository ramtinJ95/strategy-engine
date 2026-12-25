//! Supply-plan generation from building roles, household needs, and road
//! distances. Goods flow from producers to stores that keep them and on to
//! buildings that need them, or straight to consumers when nobody keeps them.
use super::{Crew, Demand, Need, Process, Stock, SupplyPlan};
use crate::{
    Role,
    roles::{Asked, Entry, Good, deal, goods},
};
use std::collections::{BTreeMap, BTreeSet};

/// Orders of a good that make up for each other.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Share {
    Made(String, String),
    Needed(String, String),
}

impl Share {
    pub(crate) fn for_demand(d: &Demand, to_keeps: bool) -> Self {
        if to_keeps {
            Self::Made(d.from.clone(), d.good.clone())
        } else {
            Self::Needed(d.to.clone(), d.good.clone())
        }
    }

    pub(crate) fn site(&self) -> &str {
        match self {
            Self::Made(site, _) | Self::Needed(site, _) => site,
        }
    }

    pub(crate) fn counterpart<'a>(&self, d: &'a Demand) -> &'a str {
        match self {
            Self::Made(..) => &d.to,
            Self::Needed(..) => &d.from,
        }
    }
}

#[derive(Default)]
pub(crate) struct Left {
    pub has: BTreeMap<(String, String), u32>,
    pub units: BTreeMap<Share, u32>,
    pub stays: BTreeMap<Share, Vec<(String, u32)>>,
    pub gives: BTreeSet<[String; 3]>,
}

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

pub(crate) fn orders(
    buildings: &[(&str, Role)],
    people: &Asked,
    far: impl FnMut(&str, &str) -> Option<f64>,
    left: &Left,
) -> Vec<Demand> {
    share(buildings, people, &near(buildings, far), Some(left))
}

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
        let keeps = |role: &Entry| role.keeps_good(&good.id);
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
    let lies = |(id, amount): (&str, &crate::roles::Amount)| Stock {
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
            assert!(crate::roles::unsupplied("d", &valley, &eat).is_none());
            assert_eq!(
                crate::roles::unsupplied("e", &valley, &eat).unwrap().id,
                "bread"
            );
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
}
