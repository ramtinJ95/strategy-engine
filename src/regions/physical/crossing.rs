//! A read-only authored crossing. Keep the span, polylines, connections
//! and owner bounds; never retain the imported World or pin a site model.
//! Like Highlands, only the exclusive setup barrier touches the file.
mod package;

use super::{
    ENTRIES, Forecast, MAX_HITS, Request,
    forecast::{Cost, Setup, VISITS},
};
use crate::{
    Command, Hit, PlacedSite, Reply, Road, RoutePoint, Session, Support, Trial, World,
    geometry::{Cast, contact_order},
    motion::Reads,
    network::{Inputs, Network, Routing},
    regions::Key,
};
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    path::Path,
};

/// Return the receipt to pin when opening this immutable package.
pub fn import_crossing(source: &Path, path: &Path) -> Result<String, String> {
    package::write(source, path).map_err(|e| e.to_string())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entrance {
    key: Key,
    disconnected: bool,
    road: Option<Road>,
}

struct Index {
    layers: World,
    inputs: Inputs,
    paths: BTreeMap<String, Entrance>,
    pages: Vec<package::Record>,
    plan: String,
}

struct Page {
    key: Key,
    sites: Vec<(String, PlacedSite)>,
}

impl Page {
    fn bounds(&self) -> [DVec3; 2] {
        let mut bounds = self.sites[0].1.model.bounds;
        for (_, site) in &self.sites {
            let [a, b] = site.model.bounds;
            bounds = [bounds[0].min(a), bounds[1].max(b)];
        }
        bounds
    }
}

struct Pages {
    file: File,
    cache: VecDeque<Page>,
    #[cfg(test)]
    loads: usize,
}

pub struct CrossingStream {
    index: Index,
    pages: Pages,
    session: Session,
}

impl CrossingStream {
    pub fn open(path: &Path, receipt: &str) -> Result<Self, String> {
        let (file, index) = package::open(path, receipt).map_err(|e| e.to_string())?;
        Ok(Self {
            index,
            pages: Pages {
                file,
                cache: VecDeque::with_capacity(ENTRIES),
                #[cfg(test)]
                loads: 0,
            },
            session: Session::default(),
        })
    }

    pub fn execute(&mut self, command: Command) -> Result<Reply<'_>, String> {
        let request = match command {
            Command::Step { .. }
            | Command::ClearMotion {}
            | Command::CustodyTrace { .. }
            | Command::SupplyPlan {}
            | Command::Resident { .. }
            | Command::Census {} => {
                return self.session.execute(command);
            }
            Command::Fingerprint {} => {
                let t = self
                    .session
                    .traffic()
                    .ok_or("fingerprint unsupported without resident traffic or supply")?;
                return Ok(Reply::Fingerprint(
                    t.fingerprint_with_plan(self.index.plan.clone()),
                ));
            }
            Command::Route { from, to } => {
                let via = self.index.map(&mut self.pages)?.route(&from, &to)?;
                return Ok(Reply::Route { via });
            }
            Command::Forecast {
                route,
                speed,
                width,
                height,
            } => Request::Solo(Forecast {
                route,
                speed,
                width,
                height,
            }),
            Command::Traffic { flows } => Request::Traffic(flows),
            Command::Supply { plan } => {
                Request::Supply(plan, Default::default(), Default::default(), 0)
            }
            _ => return Err("unsupported command on a read-only crossing".into()),
        };
        let trial = request.compile(&mut self.index.map(&mut self.pages)?, |_, _, _, _| Ok(()))?;
        if let Trial::Solo(motion) = trial {
            return Ok(Reply::Forecast(Box::new(motion.into_forecast())));
        }
        Ok(self.session.trial.insert(trial).reply())
    }
}

// Build once per setup, borrowing immutable level names from the index.
// No self-reference and no page lifetimes in the graph or compiled trial.
struct Map<'a> {
    index: &'a Index,
    graph: Network<'a>,
    pages: &'a mut Pages,
    cost: Cost,
}

impl Index {
    fn map<'a>(&'a self, pages: &'a mut Pages) -> Result<Map<'a>, String> {
        Ok(Map {
            index: self,
            graph: Network::build(&self.inputs, |level| level)?,
            pages,
            cost: Cost::default(),
        })
    }
}

impl<'a> Routing<'a> for Map<'a> {
    fn disconnected(&self, id: &str) -> bool {
        self.index.paths.get(id).is_some_and(|p| p.disconnected)
    }
    fn connection(&self, id: &str) -> Option<&Road> {
        self.index.paths.get(id)?.road.as_ref()
    }
    fn level(&self, path: &Road) -> &'a str {
        path.owner(&self.index.layers)
    }
    fn graph(&self) -> Result<&Network<'a>, String> {
        Ok(&self.graph)
    }
    fn has_grades(&self) -> bool {
        false
    }
    fn ribbon(&self, _: DVec2, _: DVec2) -> crate::routes::Ribbon {
        crate::routes::Ribbon::Graded // Crossing imports exclude relief and native roads.
    }
}

impl Map<'_> {
    fn page(&mut self, record: &package::Record) -> Result<&Page, String> {
        if self.cost.visits == VISITS {
            return Err("forecast exceeds page budget".into());
        }
        self.cost.visits += 1;
        let cache = &mut self.pages.cache;
        if let Some(i) = cache.iter().position(|p| p.key == record.key) {
            return Ok(&cache[i]);
        }
        if cache.len() == ENTRIES {
            cache.pop_front();
        }
        let page = record
            .load(&mut self.pages.file, &self.index.layers)
            .map_err(|e| e.to_string())?;
        #[cfg(test)]
        {
            self.pages.loads += 1;
        }
        cache.push_back(page);
        Ok(cache.back().unwrap())
    }

    fn site(&mut self, id: &str) -> Result<Option<&PlacedSite>, String> {
        let Some(entry) = self.index.paths.get(id) else {
            return Ok(None);
        };
        let record = self
            .index
            .pages
            .iter()
            .find(|r| r.key == entry.key)
            .ok_or("missing crossing owner")?;
        self.page(record)?
            .sites
            .iter()
            .find(|(name, _)| name == id)
            .map(|(_, site)| Some(site))
            .ok_or_else(|| "missing crossing site".into())
    }
}

impl Setup for Map<'_> {
    fn current(&self) -> bool {
        true // immutable pinned index; each cold page is checked on read
    }
    fn cost(&mut self) -> &mut Cost {
        &mut self.cost
    }
    fn building(&mut self, id: &str) -> Result<bool, String> {
        Ok(self.site(id)?.is_some_and(|site| site.door.is_some()))
    }
}

impl<'a> Reads<'a> for &mut Map<'a> {
    fn layers(&self) -> Option<&'a World> {
        Some(&self.index.layers)
    }
    fn entry(&mut self, id: &str, y: f64) -> Result<(DVec3, DVec3, &'a str), String> {
        let layers = &self.index.layers;
        let site = self
            .site(id)?
            .ok_or_else(|| format!("doorway requires a building: {id}"))?;
        let (a, b) = layers.site_entry(id, site, y)?;
        Ok((a, b, layers.level_id(site.owner())))
    }
    fn path(&self, id: &str) -> Result<Vec<RoutePoint<'a>>, String> {
        Ok(Routing::path(*self, id)?
            .tagged(&self.index.layers)
            .collect())
    }
    fn between(
        &mut self,
        from: &str,
        to: &str,
        width: f64,
    ) -> Result<Vec<(RoutePoint<'a>, crate::routes::Ribbon)>, String> {
        Routing::between_with(*self, from, to, width, |p, native| (p, native))
    }
    fn support(&mut self, p: DVec2, level: Option<&str>) -> Result<Support<'a>, String> {
        self.index.layers.surface_at(p, level)
    }
    fn road_height(&mut self, p: RoutePoint<'a>) -> Result<f64, String> {
        Ok(self.index.layers.road_height(p.at, p.level))
    }
    fn wet(&mut self, _: DVec2, _: DVec2, _: DVec2) -> Result<bool, String> {
        Ok(false)
    }
    fn profile(&mut self, points: Vec<DVec3>, _: f64, _: DVec2) -> Result<Vec<DVec3>, String> {
        Ok(points)
    }

    fn sweep(&mut self, cast: Cast) -> Result<Option<(f64, Hit)>, String> {
        let mut best = self.index.layers.sweep_cast(cast);
        let mut contacts = self.cost.contacts + usize::from(best.is_some());
        // At most 64 owners. Test original 3D model bounds, not plot
        // centres, and preserve the resident terrain/ID tie order.
        for record in &self.index.pages {
            if cast.any_way().reaches(record.bounds) {
                let page = self.page(record)?;
                cast.sweep_layered_sites(&page.sites, |t, hit| {
                    contacts += 1;
                    if best.as_ref().is_none_or(|(old, other)| {
                        contact_order((t, &hit.site), (*old, &other.site)).is_lt()
                    }) {
                        best = Some((t, hit));
                    }
                });
            }
        }
        if contacts > MAX_HITS {
            return Err("physical sweep exceeds contact budget".into());
        }
        self.cost.contacts = contacts;
        Ok(best)
    }
}

#[cfg(test)]
use crate::test_common as common;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traffic::allocations::ALLOCATIONS;
    use serde_json::json;

    pub(super) fn ridge() -> String {
        let map = include_str!("../../../scenes/ridge.jsonl")
            .lines()
            .next()
            .unwrap();
        let roads = include_str!("../../../tests/terrain/layered-roads.jsonl");
        format!("{map}\n{roads}")
    }

    fn crossing(input: &str) -> (common::TempDir, CrossingStream) {
        let dir = common::TempDir::new("stair-trial");
        let source = dir.0.join("source");
        let package = dir.0.join("package");
        std::fs::write(&source, input).unwrap();
        let receipt = import_crossing(&source, &package).unwrap();
        (dir, CrossingStream::open(&package, &receipt).unwrap())
    }

    #[test]
    fn page_budget_counts_hits_as_well_as_misses() {
        let (_dir, mut s) = crossing(&ridge());
        let mut reader = s.index.map(&mut s.pages).unwrap();
        let record = &s.index.pages[0];
        for _ in 0..16_384 {
            reader.page(record).unwrap();
        }
        assert_eq!(reader.pages.loads, 1);
        assert_eq!(
            reader.page(record).err().unwrap(),
            "forecast exceeds page budget"
        );
    }

    #[test]
    fn last_contact_keeps_the_deck_level_and_the_next_is_refused() {
        let (_dir, mut s) = crossing(&ridge());
        let mut reader = s.index.map(&mut s.pages).unwrap();
        // One horizontal cast into the west building, above the deck.
        let cast = Cast::segment(
            DVec3::new(-9., 6.12, 1.),
            DVec3::new(-14., 6.12, 1.),
            DVec3::new(0.8, 1.8, 0.8),
        );
        reader.cost.contacts = 4095;
        let (_, hit) = (&mut reader).sweep(cast).unwrap().unwrap();
        assert_eq!(hit.site, "west");
        assert_eq!(hit.level.as_deref(), Some("ridge"));
        assert_eq!(reader.cost.contacts, 4096);
        assert_eq!(
            (&mut reader).sweep(cast).unwrap_err(),
            "physical sweep exceeds contact budget"
        );
        assert_eq!(reader.cost.contacts, 4096);
    }

    #[test]
    fn cold_crossing_sites_block_but_ticks_need_no_pages_or_allocations() {
        let order = include_str!("../../../tests/terrain/stair-delivery.jsonl");
        let (bypass, supply) = order.split_once('\n').unwrap();
        let input = format!("{}{bypass}\n", ridge());
        let (_dir, mut s) = crossing(&input);

        // The crossing sits on the shared corner of four 48 m cells.
        assert_eq!(
            s.index.inputs.spans[0].1.stairs,
            Some([DVec2::new(-7., 5.), DVec2::new(-7., 21.)])
        );
        assert!(s.index.layers.sites.is_empty());
        assert_eq!(s.pages.loads, 0);
        let mut reader = s.index.map(&mut s.pages).unwrap();
        for _ in 0..2 {
            for (record, key) in s.index.pages.iter().zip([[3, 3], [3, 4], [4, 3], [4, 4]]) {
                assert_eq!(reader.page(record).unwrap().key, key);
                assert!(reader.pages.cache.len() <= 2);
            }
        }
        assert_eq!(s.pages.loads, 8);

        let mut r = Session::default();
        for line in input.lines() {
            r.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        for (level, points, site) in [
            ("ridge", [[-9, 1], [-14, 1]], "west"),
            ("ground", [[8, 9], [6, 9]], "stone"),
        ] {
            s.pages.cache.clear();
            let cmd = json!({"op":"forecast","route":{"on":{ "level":level,"points":points }},
                             "speed":2,"width":0.8,"height":1.8});
            let expected = r
                .execute(serde_json::from_value(cmd.clone()).unwrap())
                .unwrap();
            let actual = s.execute(serde_json::from_value(cmd).unwrap()).unwrap();
            assert_eq!(json!(actual), json!(expected));
            assert_eq!(json!(actual)["hit"]["site"], site);
            assert_eq!(json!(actual)["hit"]["level"], level);
        }

        s.execute(serde_json::from_str(supply).unwrap()).unwrap();
        assert_eq!(s.session.traffic().unwrap().census().worker_limit, 1);
        s.pages.cache.clear();
        let before = s.pages.loads;
        ALLOCATIONS.set(0);
        for tick in 1..=3151 {
            let Reply::Traffic(t) = s.execute(Command::Step { ticks: 1 }).unwrap() else {
                unreachable!()
            };
            assert_eq!(t.tick, tick);
        }
        assert_eq!(ALLOCATIONS.get(), 0);
        assert_eq!(s.pages.loads, before);
        assert_eq!(
            s.session
                .traffic()
                .unwrap()
                .census()
                .supply
                .unwrap()
                .delivered,
            2
        );
    }
}
