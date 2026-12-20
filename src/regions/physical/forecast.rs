//! Prepare both travel and forecast entirely on the exclusive storage owner.
//! A save cannot interleave its reads. No page reference escapes a visit.
use super::{
    Cast, Key, Owners, Page, Query, Reading, Simulation, Store, WORK_BYTES, Walk, check_point,
    owner,
};
use crate::{
    Hit, Motion, Route, RoutePoint, Support, World,
    motion::Reads,
    network::Routing,
    regions::Navigation,
    terrain::{Field, GROUND},
};
use glam::{DVec2, DVec3};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Forecast {
    #[serde(deserialize_with = "crate::regions::decode::route")]
    #[schemars(with = "Route")]
    pub route: Route,
    pub speed: f64,
    pub width: f64,
    pub height: f64,
}

const VISITS: usize = 16_384;
const WORK: usize = 4 << 20;
// Resolved waypoints, source and output profiles (4096 each), one leg's
// x, z, x-z cuts (at most 4 * 3072), the owner mask and growth. Charge
// decoded input separately and reserve the full probe workspace.
const PROFILE: usize = 1 << 20;

#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct Cost {
    pub visits: usize,
    pub contacts: usize,
    pub work: usize,
    pub owner: Option<Key>,
}

struct Map<'a> {
    sim: &'a mut Simulation,
    store: &'a Store,
    nav: &'a Navigation,
    revision: i64,
    cost: Cost,
    owners: Owners,
}

impl Forecast {
    fn charge(&self) -> usize {
        let points_bytes = |p: &Vec<[f64; 2]>| p.capacity() * size_of::<[f64; 2]>();
        let input = match &self.route {
            Route::Points(p) => points_bytes(p),
            Route::On { points, level } => points_bytes(points) + level.capacity(),
            Route::Via(p) => {
                p.capacity() * size_of::<crate::Waypoint>()
                    + p.iter()
                        .filter_map(|w| w.level.as_ref())
                        .map(String::capacity)
                        .sum::<usize>()
            }
            Route::Between { from, to } => from.capacity() + to.capacity(),
            Route::Doorway(id) | Route::Path(id) => id.capacity(),
        };
        PROFILE + WORK_BYTES + input
    }

    pub(in crate::regions) fn run(
        self,
        sim: &mut Simulation,
        store: &Store,
        nav: &Navigation,
        revision: i64,
    ) -> Result<Walk, String> {
        let mut map = Map {
            sim,
            store,
            nav,
            revision,
            owners: Owners([0; 64]),
            cost: Cost {
                work: self.charge(),
                ..Cost::default()
            },
        };
        let answer = if map.cost.work > WORK {
            Err("forecast exceeds work budget".into())
        } else if revision != map.sim.revision {
            Err("stale physical read".into())
        } else {
            Motion::start_on(
                &mut map,
                self.route,
                self.speed,
                self.width,
                self.height,
                None,
            )
        };
        map.sim.stats.forecast = map.cost;
        answer.map(|motion| Walk {
            motion,
            owners: map.owners.into(),
        })
    }
}

impl Map<'_> {
    fn page(&mut self, key: Key) -> Result<&Page, String> {
        if self.cost.visits == VISITS {
            return Err("forecast exceeds page budget".into());
        }
        self.cost.visits += 1;
        self.owners.mark(key);
        self.sim
            .page(self.store, key, self.revision)
            .map_err(|e| e.to_string())
    }

    fn height(&mut self, p: DVec2) -> Result<f64, String> {
        let side = self.sim.side;
        check_point(side, p)?;
        Ok(self.page(owner(side, p))?.grid.map_height(side, p))
    }
}

impl Reads<'static> for &mut Map<'_> {
    fn entry(&mut self, id: &str, y: f64) -> Result<(DVec3, DVec3, &'static str), String> {
        let &(_, _, _, (door, outside)) = self
            .nav
            .paths
            .get(id)
            .ok_or_else(|| format!("doorway requires a building: {id}"))?;
        let (a, b) = World::door_line(door, outside, y + self.height(door)?);
        Ok((a, b, GROUND))
    }
    fn path(&self, id: &str) -> Result<Vec<RoutePoint<'static>>, String> {
        Ok(self
            .nav
            .path(id)?
            .iter()
            .map(|&at| RoutePoint { at, level: GROUND })
            .collect())
    }
    fn between(&self, from: &str, to: &str) -> Result<Vec<(RoutePoint<'static>, bool)>, String> {
        self.nav.between_with(from, to, |p, native| (p, native))
    }
    fn support(&mut self, p: DVec2, level: Option<&str>) -> Result<Support<'static>, String> {
        if let Some(id) = level
            && id != GROUND
        {
            return Err(format!("point outside span {id} or unknown level"));
        }
        Ok(Support::relief(self.height(p)?))
    }
    fn road_height(&mut self, p: RoutePoint<'static>) -> Result<f64, String> {
        self.height(p.at)
    }
    fn profile(&mut self, points: Vec<DVec3>, lift: f64) -> Result<Vec<DVec3>, String> {
        Field::profile_with(points, lift, self.sim.side / 2, |p| self.height(p))
    }
    fn wet(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String> {
        if !self.store.wet {
            return Ok(false);
        }
        let flat = |p: DVec2| DVec3::new(p.x, 0., p.y);
        let mut query = Query::cast(
            None,
            self.sim.side,
            self.revision,
            Cast::segment(flat(a), flat(b), flat(size)),
        )
        .map_err(|e| e.to_string())?;
        while let Some(key) = query.next() {
            if self.page(key)?.grid.wet_footprint(a, b, size) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn sweep(&mut self, cast: Cast) -> Result<Option<(f64, Hit)>, String> {
        let side = self.sim.side;
        let mut query =
            Query::cast(Some(self.store), side, self.revision, cast).map_err(|e| e.to_string())?;
        let mut contacts = self.cost.contacts;
        while let Some(key) = query.next() {
            let answer = query.visit(side, self.page(key)?, &mut contacts);
            self.cost.contacts = contacts;
            if let Some(Reading::Sweep { impacts }) = answer.map_err(|e| e.to_string())? {
                return Ok(impacts.into_iter().next().map(|i| {
                    self.cost.owner = Some(i.owner);
                    (i.time, i.hit)
                }));
            }
        }
        Err("physical read has no owner".into())
    }
}
