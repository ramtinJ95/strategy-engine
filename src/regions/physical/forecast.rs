//! Compile solo motion and traffic entirely on the exclusive storage owner.
//! A save cannot interleave its reads. No page reference escapes a visit.
use super::{
    Cast, Key, Owners, Page, Prepared, Query, Reading, Simulation, Store, WORK_BYTES, check_point,
    owner,
};
use crate::{
    Hit, Motion, Route, RoutePoint, Support, Trial, World,
    dressing::{Clearance, Placed},
    geometry::contact_order,
    motion::Reads,
    network::Routing,
    people::People,
    regions::Navigation,
    spatial::{Bounds, Rect},
    terrain::{Deck, Decks, GROUND, Ground},
    traffic::{Flow, Kept, Leg, SupplyMap, SupplyPlan, Traffic, walk::Ways},
};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(in crate::regions) mod live;
mod open;
pub(in crate::regions) use open::Closed;
pub(in crate::regions) mod stands;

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

/// Said of a way that takes more than its budget to find or to walk.
const TOO_LONG: &str = "the way round is too long to work out · open something first";

impl Cost {
    /// What to say of a way that ended in `error`.
    fn too_long(self, error: String) -> String {
        if self.visits == VISITS {
            TOO_LONG.into()
        } else {
            error
        }
    }
}

#[derive(Default)]
struct PlanCtx {
    drops: BTreeMap<String, crate::traffic::build::Drop>,
    stand: Vec<DVec2>,
    works: Vec<Rect>,
    keep_off: Vec<Rect>,
}

impl PlanCtx {
    fn zones(&self) -> Zones<'_> {
        Zones {
            works: &self.works,
            keep_off: &self.keep_off,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Zones<'z> {
    works: &'z [Rect],
    keep_off: &'z [Rect],
}

struct SearchMap<'m, 'a> {
    map: &'m mut Map<'a>,
    ctx: &'m mut PlanCtx,
    shut: bool,
}

impl<'m, 'a> SearchMap<'m, 'a> {
    fn new(map: &'m mut Map<'a>, ctx: &'m mut PlanCtx) -> Self {
        Self {
            map,
            ctx,
            shut: false,
        }
    }
}

struct Map<'a> {
    sim: &'a mut Simulation,
    store: &'a Store,
    nav: &'a Navigation,
    revision: i64,
    cost: Cost,
    owners: Owners,
    clear: Option<Clearance<'a>>,
    yards: BTreeMap<Key, Vec<Placed>>,
    sides: Option<Vec<[Key; 3]>>,
    survey: Vec<([f64; 2], super::ground::Survey<'a>)>,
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
    /// With the rule that loads the first crews, and whoever is here.
    Supply(SupplyPlan, Box<crate::script::Slot>, Folk),
}

/// Who a trial starts with.
#[derive(Default)]
pub(in crate::regions) struct Folk {
    pub people: People,
    /// The valley's, for the names of those who come from outside.
    pub seed: u32,
    pub walks: Option<Walks>,
    /// Who comes for whose load, and whether nothing else holds them.
    pub comers: Vec<([crate::PersonId; 2], bool)>,
}

/// Walks that go on from the trial before.
pub(in crate::regions) struct Walks {
    pub walkers: Vec<crate::traffic::Agent>,
    /// The ground their ways were read from.
    pub owners: Arc<Owners>,
}

impl Request {
    fn charge(&self) -> usize {
        match self {
            Self::Solo(f) => f.charge(),
            Self::Supply(plan, ..) => {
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
        let walks = match &self {
            Self::Supply(.., folk) => folk.walks.as_ref(),
            _ => None,
        };
        let owners = walks.map_or(Owners([0; 64]), |w| (*w.owners).clone());
        let mut map = Map::new(sim, store, nav, revision, owners);
        let mut hired = None;
        let answer = self.compile(&mut map, |map, t, folk| {
            let Folk {
                mut people,
                seed,
                walks,
                comers,
            } = folk;
            // Everyone out on the ground has their place before anybody looks
            // for a way.
            let goes_on = walks.is_some();
            if let Some(walks) = walks {
                t.take_over(walks.walkers, map)?;
            } else {
                seat_again(map, t, &people)?;
            }
            // With no crews, everyone keeps the work they had.
            if !t.crews().is_empty() {
                map.cost.visits = 0;
                hire(map, t, &mut people, seed)?;
            }
            let nav = map.nav;
            settle_in(t, &people, nav);
            for (person, _, out) in people.out().filter(|(.., out)| !goes_on && !out.free) {
                if let Some(to) = &out.to {
                    map.cost.visits = 0;
                    t.resume(person, to.clone(), map);
                }
            }
            t.come_on(comers);
            t.disperse(|site| nav.stands(site), map);
            hired = Some(Box::new(people));
            Ok(())
        });
        map.sim.stats.forecast = map.cost;
        answer.map(|trial| Prepared {
            trial,
            owners: map.owners.into(),
            hired,
            must: false,
        })
    }

    /// `staff` gives a delivery its people before its first tick.
    pub(super) fn compile<'a, M: Setup>(
        self,
        map: &mut M,
        staff: impl FnOnce(&mut M, &mut Traffic, Folk) -> Result<(), String>,
    ) -> Result<Trial, String>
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
            Self::Supply(plan, mut slot, folk) => {
                let mut traffic = Traffic::supply_on(plan, || Profiles::new(map))?;
                staff(map, &mut traffic, folk)?;
                slot.open(&mut traffic)?;
                Ok(Trial::Traffic(traffic))
            }
        }
    }
}

/// Everybody in the register has a seat, and lives where it says.
pub(in crate::regions) fn settle_in(t: &mut Traffic, people: &People, nav: &Navigation) {
    let folk = (people.iter()).map(|(id, p)| (id.clone(), (p.kind, p.home.clone())));
    let gathers = nav.gathers().map(String::from);
    // Where nobody is awaited, those without a home still come from somewhere.
    let first = || {
        nav.paths
            .keys()
            .min_by_key(|id| crate::regions::numbered(id))
            .cloned()
    };
    let from = gathers.clone().or_else(first);
    let door = |site: &str| nav.paths.get(site).map(|door| door.line.0);
    let houses = |site: &str| nav.houses(site) == Some(true);
    t.settle_in(folk.collect(), gathers, from, door, houses);
}

/// Seat everyone who is out where they were. Whoever cannot stand there any
/// more looks for a place once the others have theirs. Each has the budget of
/// one order.
fn seat_again(map: &mut Map, t: &mut Traffic, people: &People) -> Result<(), String> {
    let (stay, seek): (Vec<_>, Vec<_>) = people.out().partition(|(_, kind, out)| {
        map.cost.visits = 0;
        crate::traffic::walk::holds(*kind, &out.at, map)
    });
    stay.into_iter()
        .chain(seek)
        .try_for_each(|(person, kind, out)| {
            map.cost.visits = 0;
            if let Some(fallen) = people.get(person).and_then(|p| p.lies.as_deref()) {
                t.lay((person.clone(), kind), fallen.clone(), out.called.clone());
                return Ok(());
            }
            t.seat_again((person.clone(), kind), out, map)
                .map_err(|e| format!("{person}: {e}"))
        })
}

/// Give a delivery its people. Whoever lives nearest by road is asked first,
/// and those whose work is at a building set out for it.
fn hire(map: &mut Map, t: &mut Traffic, people: &mut People, seed: u32) -> Result<(), String> {
    let nav = map.nav;
    let mut ways = BTreeMap::new();
    let seats = people.hire(&t.crews(), seed, |from, to| {
        *(ways.entry((from.to_owned(), to.to_owned()))).or_insert_with(|| nav.far(from, to))
    });
    t.staff(seats);
    t.come_to_work(|who| people.get(who)?.home.clone(), map)?;
    if map.cost.visits == VISITS {
        return Err("forecast exceeds page budget".into());
    }
    Ok(())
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
        // Room for 64 orders there and back: every house of a valley has one.
        const PROFILES: usize = (32 << 20) / (256 << 10);
        let key = (from.to_owned(), to.to_owned(), width.to_bits());
        if let Some(leg) = self.legs.get(&key) {
            return Ok(Arc::clone(leg));
        }
        if self.legs.len() == PROFILES {
            return Err("traffic exceeds shared profile budget".into());
        }
        // The budget is for one way, whatever else the same order changes.
        self.map.cost().visits = 0;
        let leg = Leg::between_on(&mut *self.map, None, from, to, width);
        let leg = leg.map_err(|e| self.map.cost().too_long(e))?;
        self.legs.insert(key, leg.clone());
        self.map.cost().profiles = self.legs.len();
        Ok(leg)
    }

    fn doorstep(&mut self, id: &str) -> Result<Arc<Leg>, String> {
        Leg::doorstep(&mut *self.map, id)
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

impl Setup for SearchMap<'_, '_> {
    fn current(&self) -> bool {
        self.map.current()
    }
    fn cost(&mut self) -> &mut Cost {
        self.map.cost()
    }
    fn building(&mut self, id: &str) -> Result<bool, String> {
        self.map.building(id)
    }
}

impl<'a> Map<'a> {
    fn new(
        sim: &'a mut Simulation,
        store: &'a Store,
        nav: &'a Navigation,
        revision: i64,
        owners: Owners,
    ) -> Self {
        Self {
            sim,
            store,
            nav,
            revision,
            cost: Cost::default(),
            owners,
            clear: None,
            yards: BTreeMap::new(),
            sides: None,
            survey: Vec::new(),
        }
    }

    fn clear(&mut self) -> &Clearance<'a> {
        let nav = self.nav;
        self.clear.get_or_insert_with(|| nav.clearance())
    }

    /// Everything set out in a region beside its buildings and streets.
    fn yard(&mut self, key: Key) -> Result<&[Placed], String> {
        if !self.yards.contains_key(&key) {
            let nav = self.nav;
            let clear = self.clear().clone();
            let page = self.page(key)?;
            let sites = page.sites.iter().map(|(id, site)| (id, site));
            let yard = crate::dressing::region_props(sites, &page.grid, &clear, &nav.props);
            self.yards.insert(key, yard);
        }
        Ok(&self.yards[&key])
    }

    /// The regions that may set something out in a place that `touches`
    /// tells. The layout alone knows, so no page is read for it.
    fn yards_near(&mut self, touches: impl Fn(Bounds) -> bool) -> BTreeSet<Key> {
        let side = self.sim.side;
        let hosts = self.nav.paths.values();
        let hosts = hosts.filter(|e| touches(crate::dressing::yard_ground(e.center, e.line)));
        let mut keys: BTreeSet<Key> = hosts.map(|e| e.owner).collect();
        let public = self.clear().public();
        let public = public.filter(|(_, ground)| touches(*ground));
        keys.extend(public.map(|(at, _)| owner(side, at)));
        keys
    }

    /// The regions whose props a cast may meet: none while it keeps to a
    /// street, whatever stands beside.
    fn yards_met(&mut self, cast: Cast) -> BTreeSet<Key> {
        let [a, b] = [cast.start, cast.start + cast.delta].map(|p| p.xz());
        if self.clear().carries([a, b], cast.half.x.hypot(cast.half.z)) {
            return BTreeSet::new();
        }
        let reach = cast.any_way();
        self.yards_near(|Bounds { min, max }| {
            reach.reaches([
                DVec3::new(min.x, f64::NEG_INFINITY, min.y),
                DVec3::new(max.x, f64::INFINITY, max.y),
            ])
        })
    }

    /// First contact with each prop in the way of a cast, of those `near`.
    fn meet_props(
        &mut self,
        cast: Cast,
        near: BTreeSet<Key>,
        mut emit: impl FnMut(Key, f64, Hit),
    ) -> Result<(), String> {
        for key in near {
            let props = self.yard(key)?.iter().map(|(id, prop)| (id, prop));
            cast.sweep_sites(props, |time, hit| emit(key, time, hit));
        }
        Ok(())
    }

    /// Refuse a layout that sets a prop, or what fell of one, on ground a
    /// carrier still needs from the old one. The same sweep once found that
    /// ground free, so only what the edit put there can be in it.
    fn check_yards(&mut self, t: &Traffic) -> Result<(), crate::traffic::Denied> {
        for (id, kept) in t.kept_ways() {
            let free = match kept {
                Kept::Aside { road, side } => self.roadside(road, side.xz()).is_some(),
                Kept::Leg { line, size } => {
                    let mut free = true;
                    for leg in line.windows(2) {
                        let cast = Cast::segment(leg[0], leg[1], size);
                        let near = self.yards_met(cast);
                        self.meet_props(cast, near, |_, _, _| free = false)?;
                    }
                    free
                }
            };
            if !free {
                return Err(t.needs_ground(id));
            }
        }
        Ok(())
    }

    fn page(&mut self, key: Key) -> Result<&Page, String> {
        if self.cost.visits == VISITS {
            return Err("forecast exceeds page budget".into());
        }
        self.cost.visits += 1;
        self.sim.go_on()?;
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
impl Map<'_> {
    fn lead_with(
        &self,
        id: &str,
        drops: Option<&BTreeMap<String, crate::traffic::build::Drop>>,
    ) -> Result<(Vec<RoutePoint<'static>>, open::Spot), String> {
        if let Some(drop) = drops.and_then(|d| d.get(id)) {
            let open = Some(drop.side);
            return Ok((Vec::new(), open::Spot { road: None, open }));
        }
        if self.nav.disconnected(id) {
            return Err(format!("{id} disconnected from roads"));
        }
        let point = |&at| RoutePoint { at, level: GROUND };
        let path: Vec<_> = self.nav.path(id)?.iter().map(point).collect();
        let landing = path.last().ok_or("a door needs a path")?.at;
        Ok((path, self.nav.joins(landing)))
    }

    fn crew_way_with(
        &mut self,
        start: open::Spot,
        goal: open::Spot,
        width: f64,
        stand: &[DVec2],
        file: &[DVec2],
        works: &[Rect],
    ) -> Result<Option<Vec<open::Turn>>, String> {
        let gaits = &crate::kit::villagers::VILLAGERS.gaits;
        let gait = if width > crate::traffic::WIDTH {
            &gaits.laden
        } else {
            &gaits.crew
        };
        match self.seek_with(start, goal, gait, stand, file, works)? {
            Ok(way) => Ok(Some(way)),
            Err(open::Lost::NoWay) => Ok(None),
            Err(open::Lost::TooFar) => Err(TOO_LONG.into()),
        }
    }

    fn entry_with(
        &mut self,
        id: &str,
        y: f64,
        drops: Option<&BTreeMap<String, crate::traffic::build::Drop>>,
    ) -> Result<(DVec3, DVec3, &'static str), String> {
        if let Some(drop) = drops.and_then(|d| d.get(id)).copied() {
            let at = DVec3::new(drop.side.x, y + self.height(drop.side)?, drop.side.y);
            return Ok((at, at, GROUND));
        }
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

    fn between_with(
        &mut self,
        from: &str,
        to: &str,
        width: f64,
        drops: Option<&BTreeMap<String, crate::traffic::build::Drop>>,
        stand: &[DVec2],
        works: &[Rect],
    ) -> Result<Option<Vec<(RoutePoint<'static>, crate::routes::Ribbon)>>, String> {
        if from == to {
            return Err("choose two different buildings".into());
        }
        let [(start, out), (end, into)] =
            [self.lead_with(from, drops)?, self.lead_with(to, drops)?];
        let Some(way) = self.crew_way_with(out, into, width, stand, &[], works)? else {
            return Ok(None);
        };
        Ok(Some(self.lay(&start, &way, &end)))
    }
}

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
        self.entry_with(id, y, None)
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
        &mut self,
        from: &str,
        to: &str,
        width: f64,
    ) -> Result<Vec<(RoutePoint<'static>, crate::routes::Ribbon)>, String> {
        self.between_with(from, to, width, None, &[], &[])?
            .ok_or_else(|| format!("no open way from {from} to {to}"))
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
        if self.sides.is_none() {
            self.sides = Some(self.store.side_owners().map_err(|e| e.to_string())?);
        }
        let mut query = Query::cast(self.sides.as_deref(), side, self.revision, cast)
            .map_err(|e| e.to_string())?;
        let mut contacts = self.cost.contacts;
        let near = self.yards_met(cast);
        let mut first = loop {
            let key = query.next().ok_or("physical read has no owner")?;
            let answer = query.visit(side, self.page(key)?, &mut contacts);
            self.cost.contacts = contacts;
            // While its page is at hand.
            if near.contains(&key) {
                self.yard(key)?;
            }
            if let Some(Reading::Sweep { impacts }) = answer.map_err(|e| e.to_string())? {
                break impacts.into_iter().next().map(|i| (i.owner, i.time, i.hit));
            }
        };
        self.meet_props(cast, near, |key, time, hit| {
            let sooner = |(_, t, old): &(Key, f64, Hit)| {
                contact_order((time, &hit.site), (*t, &old.site)).is_lt()
            };
            if first.as_ref().is_none_or(sooner) {
                first = Some((key, time, hit));
            }
        })?;
        Ok(first.map(|(owner, time, hit)| {
            self.cost.owner = Some(owner);
            (time, hit)
        }))
    }
}

impl Reads<'static> for &mut SearchMap<'_, '_> {
    fn entry(&mut self, id: &str, y: f64) -> Result<(DVec3, DVec3, &'static str), String> {
        self.map.entry_with(id, y, Some(&self.ctx.drops))
    }
    fn approach(&self, id: &str, door_only: bool) -> Option<&[DVec3]> {
        let path = self.map.nav.paths.get(id)?.approach.as_ref()?;
        Some(if door_only {
            &path.walk[..=path.landing]
        } else {
            &path.walk
        })
    }
    fn path(&self, id: &str) -> Result<Vec<RoutePoint<'static>>, String> {
        Ok(self
            .map
            .nav
            .path(id)?
            .iter()
            .map(|&at| RoutePoint { at, level: GROUND })
            .collect())
    }
    fn between(
        &mut self,
        from: &str,
        to: &str,
        width: f64,
    ) -> Result<Vec<(RoutePoint<'static>, crate::routes::Ribbon)>, String> {
        self.shut = false;
        let Some(path) = self.map.between_with(
            from,
            to,
            width,
            Some(&self.ctx.drops),
            &self.ctx.stand,
            &self.ctx.works,
        )?
        else {
            self.shut = true;
            return Err(format!("no open way from {from} to {to}"));
        };
        Ok(path)
    }
    fn support(&mut self, p: DVec2, level: Option<&str>) -> Result<Support<'static>, String> {
        (&mut *self.map).support(p, level)
    }
    fn road_height(&mut self, p: RoutePoint<'static>) -> Result<f64, String> {
        (&mut *self.map).road_height(p)
    }
    fn profile(
        &mut self,
        points: Vec<DVec3>,
        lift: f64,
        size: DVec2,
    ) -> Result<Vec<DVec3>, String> {
        (&mut *self.map).profile(points, lift, size)
    }
    fn wet(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String> {
        (&mut *self.map).wet(a, b, size)
    }
    fn sweep(&mut self, cast: Cast) -> Result<Option<(f64, Hit)>, String> {
        (&mut *self.map).sweep(cast)
    }
}

/// Add the props in the way of a finished probe to what else it met.
pub(in crate::regions) fn probe_props(
    sim: &mut Simulation,
    store: &Store,
    nav: &Navigation,
    revision: i64,
    [from, to, size]: [[f64; 3]; 3],
    impacts: &mut Vec<super::Impact>,
) -> Result<(), String> {
    let cast = Cast::checked(from, to, size)?;
    let mut map = Map::new(sim, store, nav, revision, Owners([0; 64]));
    let near = map.yards_met(cast);
    map.meet_props(cast, near, |owner, time, hit| {
        impacts.push(super::Impact {
            time,
            owner,
            tile_rank: [0; 2],
            hit,
        });
    })?;
    // Stable: everything else keeps its order.
    impacts.sort_by(|a, b| contact_order((a.time, &a.hit.site), (b.time, &b.hit.site)));
    Ok(())
}
