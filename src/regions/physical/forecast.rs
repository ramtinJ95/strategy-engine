//! Compile solo motion and traffic entirely on the exclusive storage owner.
//! A save cannot interleave its reads. No page reference escapes a visit.
use super::{
    Cast, Key, Owners, Page, Prepared, Query, Reading, Simulation, Store, WORK_BYTES, check_point,
    owner,
};
use crate::{
    Hit, Motion, Route, RoutePoint, Support, Trial, World,
    motion::Reads,
    network::Routing,
    regions::Navigation,
    terrain::{Deck, Decks, GROUND, Ground},
    traffic::{Flow, Leg, SupplyMap, SupplyPlan, Traffic},
};
use glam::{DVec2, DVec3};
use schemars::JsonSchema;
use serde::Deserialize;
use std::{collections::BTreeMap, sync::Arc};

pub(in crate::regions) mod live;

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Forecast {
    #[serde(deserialize_with = "crate::regions::decode::route")]
    #[schemars(with = "Route")]
    pub route: Route,
    pub speed: f64,
    pub width: f64,
    pub height: f64,
}

pub(super) const VISITS: usize = 16_384;
const WORK: usize = 4 << 20;
// Resolved waypoints, source and output profiles (4096 each), one leg's
// x, z, x-z cuts (at most 4 * 3072), the owner mask and growth. Charge
// decoded input separately and reserve the full probe workspace.
const PROFILE: usize = 1 << 20;

#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct Cost {
    pub visits: usize,
    pub profiles: usize,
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
            Route::Walk { .. } => unreachable!("never asked for by name"),
        };
        PROFILE + WORK_BYTES + input
    }
}

// One command, one revision, one budget and one dependency mask, including
// the empty return legs of shuttles. Never share profiles across commands.
pub(in crate::regions) enum Request {
    Solo(Forecast),
    Traffic(Vec<Flow>),
    /// With the rule that loads the first crews.
    Supply(SupplyPlan, crate::script::Slot),
}

impl Request {
    fn charge(&self) -> usize {
        match self {
            Self::Solo(f) => f.charge(),
            Self::Supply(plan, _) => {
                fn heap<T>(items: &Vec<T>) -> usize {
                    items.capacity() * size_of::<T>()
                }
                let mut bytes = PROFILE
                    + WORK_BYTES
                    + heap(&plan.crews)
                    + heap(&plan.stock)
                    + heap(&plan.requests)
                    + heap(&plan.production);
                for crew in &plan.crews {
                    bytes += crew.home.capacity();
                }
                for bin in &plan.stock {
                    bytes += bin.site.capacity() + bin.good.capacity();
                }
                for r in &plan.requests {
                    bytes += r.from.capacity() + r.to.capacity() + r.good.capacity();
                }
                for p in &plan.production {
                    bytes += p.site.capacity() + p.output.good.capacity() + heap(&p.inputs);
                    bytes += p.inputs.iter().map(|a| a.good.capacity()).sum::<usize>();
                }
                bytes
            }
            Self::Traffic(flows) => {
                let mut bytes = PROFILE + WORK_BYTES + flows.capacity() * size_of::<Flow>();
                for flow in flows {
                    bytes += flow.from.capacity()
                        + flow.to.capacity()
                        + flow.orders.capacity() * size_of::<crate::traffic::Order>();
                    bytes += flow.orders.iter().map(|o| o.job.capacity()).sum::<usize>();
                }
                bytes
            }
        }
    }

    pub(in crate::regions) fn run(
        self,
        sim: &mut Simulation,
        store: &Store,
        nav: &Navigation,
        revision: i64,
    ) -> Result<Prepared, String> {
        let mut map = Map {
            sim,
            store,
            nav,
            revision,
            owners: Owners([0; 64]),
            cost: Cost::default(),
        };
        let answer = self.compile(&mut map);
        map.sim.stats.forecast = map.cost;
        answer.map(|trial| Prepared {
            trial,
            owners: map.owners.into(),
        })
    }

    pub(super) fn compile<'a, M: Setup>(self, map: &mut M) -> Result<Trial, String>
    where
        for<'m> &'m mut M: Reads<'a>,
    {
        map.cost().work = self.charge();
        if map.cost().work > WORK {
            return Err(match self {
                Self::Solo(_) => "forecast exceeds work budget",
                Self::Traffic(_) => "traffic exceeds setup work budget",
                Self::Supply(..) => "supply exceeds setup work budget",
            }
            .into());
        }
        if !map.current() {
            return Err("stale physical read".into());
        }
        match self {
            Self::Solo(f) => Motion::start_on(
                map,
                f.route,
                f.speed,
                f.width,
                f.height,
                crate::motion::Between::Read,
            )
            .map(Trial::Solo),
            Self::Traffic(flows) => {
                let mut profiles = Profiles::new(map);
                Traffic::start_on(flows, |from, to, width| profiles.leg(from, to, width))
                    .map(Trial::Traffic)
            }
            Self::Supply(plan, mut slot) => {
                let mut traffic = Traffic::supply_on(plan, || Profiles::new(map))?;
                slot.open(&mut traffic)?;
                Ok(Trial::Traffic(traffic))
            }
        }
    }
}

pub(super) trait Setup {
    fn current(&self) -> bool;
    fn cost(&mut self) -> &mut Cost;
    fn building(&mut self, id: &str) -> Result<bool, String>;
}

// One table per setup. A leg is shared across crews and requests only
// when direction and body width agree, including empty return trips.
struct Profiles<'m, M> {
    map: &'m mut M,
    legs: BTreeMap<(String, String, u64), Arc<Leg>>,
}

impl<'m, M> Profiles<'m, M> {
    fn new(map: &'m mut M) -> Self {
        Self {
            map,
            legs: BTreeMap::new(),
        }
    }
}

impl<'a, M: Setup> SupplyMap for Profiles<'_, M>
where
    for<'m> &'m mut M: Reads<'a>,
{
    fn leg(&mut self, from: &str, to: &str, width: f64) -> Result<Arc<Leg>, String> {
        // Reserve 256 KiB per distinct directed profile (at most one stair):
        // positions, distance offsets, <=64 corridor boxes and bounded IDs.
        const PROFILES: usize = (4 << 20) / (256 << 10);
        let key = (from.to_owned(), to.to_owned(), width.to_bits());
        if let Some(leg) = self.legs.get(&key) {
            return Ok(Arc::clone(leg));
        }
        if self.legs.len() == PROFILES {
            return Err("traffic exceeds shared profile budget".into());
        }
        let leg = Leg::between_on(&mut *self.map, None, from, to, width)?;
        self.legs.insert(key, leg.clone());
        self.map.cost().profiles = self.legs.len();
        Ok(leg)
    }

    fn building(&mut self, id: &str) -> Result<bool, String> {
        self.map.building(id)
    }
}

impl Setup for Map<'_> {
    fn current(&self) -> bool {
        self.revision == self.sim.revision
    }
    fn cost(&mut self) -> &mut Cost {
        &mut self.cost
    }

    fn building(&mut self, id: &str) -> Result<bool, String> {
        let Some(entrance) = self.nav.paths.get(id) else {
            return Ok(false);
        };
        // Include even a station that no carrier visits in the save guard.
        let page = self.page(entrance.owner)?;
        Ok(page
            .sites
            .iter()
            .any(|(name, site)| name == id && site.door.is_some()))
    }
}

impl<'a> Map<'a> {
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

    fn decks(&self) -> &'a [Deck] {
        self.nav.laid.decks()
    }
}

// The streamed pages answer the same deck rules the resident field does.
impl Ground for Map<'_> {
    fn height(&mut self, p: DVec2) -> Result<f64, String> {
        Map::height(self, p)
    }

    fn wet_footprint(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String> {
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
}

impl Reads<'static> for &mut Map<'_> {
    fn entry(&mut self, id: &str, y: f64) -> Result<(DVec3, DVec3, &'static str), String> {
        let entry = self
            .nav
            .paths
            .get(id)
            .ok_or_else(|| format!("doorway requires a building: {id}"))?;
        let (door, outside) = entry.line;
        let floor = match &entry.approach {
            Some(path) => path.base.elevation,
            None => self.height(door)?,
        };
        let (a, b) = World::door_line(door, outside, y + floor);
        Ok((a, b, GROUND))
    }
    fn approach(&self, id: &str, door_only: bool) -> Option<&[DVec3]> {
        let path = self.nav.paths.get(id)?.approach.as_ref()?;
        Some(if door_only {
            &path.walk[..=path.landing]
        } else {
            &path.walk
        })
    }
    fn path(&self, id: &str) -> Result<Vec<RoutePoint<'static>>, String> {
        Ok(self
            .nav
            .path(id)?
            .iter()
            .map(|&at| RoutePoint { at, level: GROUND })
            .collect())
    }
    fn between(
        &self,
        from: &str,
        to: &str,
        width: f64,
    ) -> Result<Vec<(RoutePoint<'static>, crate::routes::Ribbon)>, String> {
        self.nav
            .between_with(from, to, width, |p, native| (p, native))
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
    fn profile(
        &mut self,
        points: Vec<DVec3>,
        lift: f64,
        size: DVec2,
    ) -> Result<Vec<DVec3>, String> {
        let (decks, half) = (self.decks(), self.sim.side / 2);
        Decks(decks).profile(&mut **self, points, lift, size, half)
    }
    fn wet(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String> {
        let decks = self.decks();
        Decks(decks).wet_uncarried(&mut **self, a, b, size)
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
