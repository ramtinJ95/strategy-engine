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
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        let index = package::open(&mut file, receipt).map_err(|e| e.to_string())?;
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
            Command::Supply { plan } => Request::Supply(plan),
            _ => return Err("unsupported command on a read-only crossing".into()),
        };
        let trial = request.compile(&mut self.index.map(&mut self.pages)?)?;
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
    fn between(&self, from: &str, to: &str) -> Result<Vec<RoutePoint<'a>>, String> {
        Routing::between(*self, from, to)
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
    fn profile(&mut self, points: Vec<DVec3>, _: f64) -> Result<Vec<DVec3>, String> {
        Ok(points)
    }

    fn sweep(&mut self, cast: Cast) -> Result<Option<(f64, Hit)>, String> {
        let mut best = self.index.layers.sweep_cast(cast);
        let mut contacts = self.cost.contacts + usize::from(best.is_some());
        // At most 64 owners. Test original 3D model bounds, not plot
        // centres, and preserve the resident terrain/ID tie order.
        for record in &self.index.pages {
            if cast.reaches(record.bounds) {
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
