//! Optional Highlands topology. Version 2 has one permanent level and one
//! entrance per site, and keeps each road's kind: a plain graded strip or a
//! native ribbon with its width and cart flag. The navigation revision is
//! the immutable bake (0), not the changing save clock. Identity is local
//! to this package.
use super::{SIDE, owner, storage::Result};
use crate::{
    PlacedSite, Road, Side, Site, Snapshot,
    admission::WalkedLeg,
    network::{EPS, Inputs, Network},
    state::state,
    terrain::{Deck, Field, GROUND},
};
use glam::DVec2;
use rusqlite::{Connection, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[cfg(test)]
mod inputs;
#[cfg(test)]
mod tests;

const VERSION: i64 = 2;
const BUDGET: usize = 4 << 20;
const MAX_SITES: i64 = 64 * (240 + 64) + crate::generate::MAX_PLOTS as i64;
const MAX_LINE: i64 = crate::routes::MAX_CART_POINTS as i64;

// Reserve 1 KiB per line and 128 B per site for ID and owner cover. The
// graph gets the rest, charged by its bounded preflight like a live edit.
fn budget(roads: i64, paths: i64, points: i64, sites: i64) -> Result<usize> {
    if !(1..=16).contains(&roads)
        || !(0..=i64::from(crate::generate::MAX_PLOTS)).contains(&paths)
        || !(0..=MAX_SITES).contains(&sites)
        || !(2..=(roads + paths) * MAX_LINE).contains(&points)
    {
        return Err("navigation counts exceed 4 MiB budget".into());
    }
    Ok(BUDGET - sites as usize * 128 - (roads + paths) as usize * 1024)
}

// Compiled once from the same streamed samples as the physical sweep.
// No dependence on which terrain pages are still on camera.
pub(super) struct Approach {
    /// The rest is made from this and the ground, see `Map::steps`.
    pub base: crate::geometry::Foundation,
    pub walk: Box<[glam::DVec3]>,
    pub landing: usize,
    pub paint: Box<[[glam::Vec3; 3]]>,
}

state!(Approach {
    kept: base;
    made: walk = Box::default(), landing = 0, paint = Box::default();
});

#[derive(Clone)]
pub(super) struct Entrance {
    // Known even after its terrain page leaves.
    pub role: crate::Role,
    pub(super) side: Side,
    disconnected: bool,
    pub road: Option<Road>,
    pub approach: Option<std::sync::Arc<Approach>>,
    pub line: (DVec2, DVec2),
    pub center: DVec2,
    // The building belongs to its centre cell, not necessarily its threshold.
    pub owner: super::Key,
}

state!(Entrance { kept: role, side, disconnected, road, approach, line, center, owner; });

impl Entrance {
    /// A building's door as its plot has it, with its path if it has one.
    pub(super) fn fitted(site: &Site, road: Option<Road>, owner: super::Key) -> Self {
        Self {
            role: site.role(),
            side: site.door.expect("building"),
            disconnected: site.disconnected,
            road,
            approach: None,
            line: site.entrance().expect("building"),
            center: site.center,
            owner,
        }
    }
}

/// The ground this layout's roads lie on: the resident field with every
/// road's deck laid on it, the legs walked over it with their widest body,
/// and the roads whose ribbons its regions paint.
#[derive(Default)]
pub(super) struct Laid {
    pub ground: Option<Arc<Field>>,
    /// The decks on that ground.
    pub decks: Arc<Vec<Deck>>,
    pub legs: Vec<([DVec2; 2], f64)>,
    pub roads: Vec<Road>,
}

// The ground itself is the package's, see `Town::stand`.
state!(Laid { kept: decks, legs, roads; made: ground = None; });

impl Laid {
    pub fn new(ground: Arc<Field>, walked: &[WalkedLeg], roads: Vec<Road>) -> Self {
        let widest = |r| crate::traffic::bodies(r).fold(0., f64::max);
        Self {
            decks: ground.decks.clone(),
            ground: Some(ground),
            legs: walked.iter().map(|&(leg, r)| (leg, widest(r))).collect(),
            roads,
        }
    }

    /// Stand the crossings' lamps.
    pub fn light(&self, clear: &mut crate::dressing::Clearance<'_>) {
        if let Some(field) = &self.ground {
            clear.decks(field, &self.legs);
        }
    }

    pub fn decks(&self) -> &[Deck] {
        &self.decks
    }

    /// The decks in only one of these two.
    pub fn changed<'l>(&'l self, other: &'l Self) -> impl Iterator<Item = &'l Deck> {
        let only = |a: &'l Self, b: &'l Self| {
            let kept = b.decks();
            a.decks().iter().filter(move |d| !kept.contains(d))
        };
        only(self, other).chain(only(other, self))
    }

    /// The regions that draw a native ribbon, a deck or an opening in its
    /// rails differently in these two.
    pub fn repainted(&self, other: &Self, side: i32) -> Vec<super::Key> {
        let mut keys = std::collections::BTreeSet::new();
        // A rail, seat or cutwater stands up to this far off its road.
        let mut touch = |a: DVec2, b: DVec2| {
            let [lo, hi] = [a.min(b) - REACH, a.max(b) + REACH].map(|p| owner(side, p));
            keys.extend((lo[0]..=hi[0]).flat_map(|x| (lo[1]..=hi[1]).map(move |z| [x, z])));
        };
        for (a, b) in [(self, other), (other, self)] {
            for road in &a.roads {
                if matches!(road, Road::Native { .. }) && !b.roads.contains(road) {
                    road.windows(2).for_each(|w| touch(w[0], w[1]));
                }
            }
            let (Some(f), Some(g)) = (&a.ground, &b.ground) else {
                continue;
            };
            for deck in f.decks.iter().filter(|d| g.decks.contains(d)) {
                if deck.openings(f, &a.legs, 0.) != deck.openings(g, &b.legs, 0.) {
                    touch(deck.a, deck.b);
                }
            }
        }
        keys.into_iter().collect()
    }
}

/// How far a crossing's own work reaches off its road.
const REACH: f64 = 3.;

pub struct Navigation {
    pub(super) laid: Arc<Laid>,
    pub(in crate::regions) graph: Network<'static>,
    /// Where the streets meet as they are laid. What is closed or barred for
    /// now changes the graph, not these.
    junctions: Vec<DVec2>,
    inputs: Inputs,
    road_ids: Vec<String>,
    pub(super) bench: Option<crate::Bench>,
    pub(super) closed: Option<String>,
    /// Every piece whose state can bar a road over it: the openings, and
    /// whatever is damaged.
    pub(super) passages: BTreeMap<String, std::sync::Arc<Site>>,
    /// What is broken of the props set out beside buildings and streets,
    /// wherever this layout puts them.
    pub(super) props: crate::dressing::Damage,
    pub(super) paths: BTreeMap<String, Entrance>,
    /// Roads that keep their line whatever is built beside them.
    pub(super) pinned: BTreeSet<String>,
}

// Streamed roads have no terrace and no spans.
state!(Inputs { kept: roads; made: terrace = None, spans = Vec::new(); });
state!(Navigation {
    kept: laid, inputs, road_ids, bench, closed, passages, props, paths, pinned;
    made: graph, junctions by {
        let made = Graphs::new(&inputs, &road_ids, closed.as_deref(), &passages, BUDGET)?;
        let (graph, junctions) = (made.open.unwrap_or(made.full), made.junctions);
        Ok(Self {
            laid, graph, junctions, inputs, road_ids, bench, closed, passages, props, paths, pinned,
        })
    };
});

/// What the roads of a layout make, whether or not they would be let in now.
struct Graphs {
    junctions: Vec<DVec2>,
    /// With every road that nothing bars.
    full: Network<'static>,
    /// The same without the closed one, if there is one.
    open: Option<Network<'static>>,
}

impl Graphs {
    fn new(
        inputs: &Inputs,
        road_ids: &[String],
        closed: Option<&str>,
        passages: &BTreeMap<String, Arc<Site>>,
        limit: usize,
    ) -> std::result::Result<Self, String> {
        let laid = Network::build_bounded(inputs, |_| GROUND, limit).map_err(|e| e.to_string())?;
        let junctions = laid.junctions();
        let build = |roads| {
            let mut active = Inputs {
                roads,
                terrace: None,
                spans: Vec::new(),
            };
            active.cut_barred(passages.values().map(|g| g.as_ref()));
            Network::build_bounded(&active, |_| GROUND, limit).map_err(|e| e.to_string())
        };
        let full = if passages.is_empty() {
            laid
        } else {
            build(inputs.roads.clone())?
        };
        let without = |id: &str| {
            let at = road_ids.binary_search_by(|known| known.as_str().cmp(id));
            let at = at.map_err(|_| format!("closed road {id} is not there"))?;
            let mut active = inputs.roads.clone();
            active.remove(at);
            build(active)
        };
        Ok(Self {
            junctions,
            full,
            open: closed.map(without).transpose()?,
        })
    }
}

impl crate::network::Routing<'static> for Navigation {
    fn disconnected(&self, id: &str) -> bool {
        self.paths.get(id).is_some_and(|p| p.disconnected)
    }

    fn connection(&self, id: &str) -> Option<&Road> {
        self.paths.get(id)?.road.as_ref()
    }

    fn level(&self, _: &Road) -> &'static str {
        GROUND // the only level accepted by the v1 reader
    }

    fn graph(&self) -> std::result::Result<&Network<'static>, String> {
        Ok(&self.graph)
    }

    fn has_grades(&self) -> bool {
        false
    }

    // A closed road keeps its line for reopening but carries nothing,
    // as in the resident world.
    fn ribbon(&self, a: DVec2, b: DVec2) -> crate::routes::Ribbon {
        let open = self
            .roads()
            .filter(|(id, _)| self.closed.as_deref() != Some(*id))
            .map(|(_, road)| road);
        crate::routes::Ribbon::under(open, a, b)
    }
}

impl Navigation {
    /// Every building's door in the order of their numbered names.
    pub(super) fn buildings(&self) -> Vec<(&str, &Entrance)> {
        let mut all: Vec<_> = (self.paths.iter())
            .map(|(id, e)| (id.as_str(), e))
            .collect();
        all.sort_by_key(|(id, _)| super::numbered(id));
        all
    }

    /// What each building does, in the same order.
    pub(super) fn roles(&self) -> Vec<(&str, crate::Role)> {
        let doors = self.buildings().into_iter();
        doors.map(|(id, door)| (id, door.role)).collect()
    }

    /// Whether a building stands at a site.
    pub(super) fn stands(&self, id: &str) -> bool {
        self.paths.contains_key(id)
    }

    /// Whether a building houses people. None if there is none.
    pub(super) fn houses(&self, id: &str) -> Option<bool> {
        self.paths.get(id).map(|door| door.role.houses())
    }

    /// The building by whose door those without a home stay: the first one
    /// whose role says so. None where nothing built does.
    pub(super) fn gathers(&self) -> Option<&str> {
        let sites = self.paths.iter();
        let first = sites
            .filter(|(_, door)| door.role.entry().gathers)
            .min_by_key(|(id, _)| super::numbered(id));
        first.map(|(id, _)| id.as_str())
    }

    /// How far it is between two buildings, for whoever plans who works for
    /// whom: along the roads, or straight over open ground at its price where
    /// none leads there now. The way itself, or that there is none, comes from
    /// the search. None for a building that was taken off the roads.
    pub(super) fn far(&self, from: &str, to: &str) -> Option<f64> {
        use crate::network::Routing;
        if let Ok(way) = self.route(from, to) {
            return Some(way.windows(2).map(|p| p[0].at.distance(p[1].at)).sum());
        }
        let [a, b] = self.doors(from, to).ok()?;
        let price = crate::kit::villagers::VILLAGERS.gaits.crew.open?;
        Some(a.last()?.at.distance(b.last()?.at) * price)
    }

    // A stroke may stand alone, but it may not steal a door from the
    // component it served. Compare landings, not pairs of houses: even
    // refitting every house to the same island would break the old link.
    pub(super) fn check_refits(
        &self,
        graph: &Network<'static>,
        paths: &BTreeMap<String, Entrance>,
    ) -> std::result::Result<(), String> {
        let landing = |path: &Road| crate::RoutePoint {
            at: *path.last().expect("connected path"),
            level: GROUND,
        };
        for (id, entry) in &self.paths {
            let Some(old) = &entry.road else { continue };
            let old = landing(old);
            // A vacancy removes its own door, never a neighbour's path.
            let Some(next) = paths.get(id).filter(|next| !next.disconnected) else {
                continue;
            };
            let new = next.road.as_ref().map(landing);
            // During a closure the old landing itself may be off the
            // open graph. We also check the full graph before closing.
            if new.is_some_and(|p| p.at == old.at || graph.shortest(old, p).is_some())
                || (self.closed.is_some() && graph.shortest(old, old).is_none())
            {
                continue;
            }
            // The road bent away from the old landing. It keeps its ends, so
            // they stand for the component the door belonged to.
            if graph.shortest(old, old).is_none()
                && let Some(p) = new
                && let Some((_, road)) = (self.roads())
                    .find(|(_, r)| crate::routes::closest(old.at, r).distance(old.at) <= EPS)
                && graph
                    .shortest(crate::RoutePoint { at: road[0], ..old }, p)
                    .is_some()
            {
                continue;
            }
            return Err(format!("new approach would disconnect {id} from its road"));
        }
        Ok(())
    }

    // The ribbons and access paths belong to the full layout. Only the
    // graph excludes closed pavement. Keep the resident map's ID order.
    pub(super) fn rebuild(
        &self,
        roads: BTreeMap<String, Road>,
        paths: BTreeMap<String, Entrance>,
        closed: Option<String>,
    ) -> std::result::Result<Self, String> {
        self.rebuild_with(roads, paths, closed, self.passages.clone())
    }

    pub(super) fn rebuild_with(
        &self,
        roads: BTreeMap<String, Road>,
        paths: BTreeMap<String, Entrance>,
        closed: Option<String>,
        mut passages: BTreeMap<String, std::sync::Arc<Site>>,
    ) -> std::result::Result<Self, String> {
        // The 32-point limit in the package header is for the immutable
        // bake. For live strokes, charge the actual graph using its bounded
        // preflight, still reserving all site keys and 1 KiB per line.
        if roads.len() > 16 {
            return Err("at most 16 streamed roads".into());
        }
        let mut limit = BUDGET - MAX_SITES as usize * 128 - (roads.len() + paths.len()) * 1024;
        // A step projects beyond the parcel. Protect both directions:
        // a new flight across an old path, or a new stroke across old steps.
        for (id, entry) in &paths {
            let Some(approach) = &entry.approach else {
                continue;
            };
            let bytes = size_of_val(&*approach.walk)
                + size_of_val(&*approach.paint)
                + size_of_val(&*approach.base.pads);
            limit = limit
                .checked_sub(bytes)
                .ok_or("fitted approaches exceed navigation budget")?;
            let blocks = |line: &[DVec2], radius| {
                approach.base.footprints(entry.line).any(|area| {
                    let b = area.expanded(radius);
                    line.windows(2).any(|s| b.cuts(s[0], s[1]))
                })
            };
            if roads.values().any(|r| blocks(r, r.radius())) {
                return Err("door steps overlap the road".into());
            }
            if let Some((other, _)) = paths.iter().find(|(other, e)| {
                *other != id
                    && e.road
                        .as_ref()
                        .is_some_and(|p| blocks(p, crate::routes::PATH_RADIUS))
            }) {
                return Err(format!("building would block the approach to {other}"));
            }
        }
        let (road_ids, all): (Vec<_>, Vec<_>) = roads.into_iter().unzip();
        let inputs = Inputs {
            roads: all,
            terrace: None,
            spans: Vec::new(),
        };
        let made = Graphs::new(&inputs, &road_ids, closed.as_deref(), &passages, limit)?;
        if closed.is_some() || !passages.is_empty() {
            self.check_refits(&made.full, &paths)?;
        }
        let (graph, junctions) = (made.open.unwrap_or(made.full), made.junctions);
        // A building's damage goes with the building, and its yard's too.
        passages.retain(|id, site| site.defence() || paths.contains_key(id));
        let mut props = self.props.clone();
        props.retain(|id, _| crate::dressing::host(id).is_none_or(|of| paths.contains_key(of)));
        let mut pinned = self.pinned.clone();
        pinned.retain(|id| road_ids.binary_search(id).is_ok());
        Ok(Self {
            graph,
            junctions,
            inputs,
            road_ids,
            pinned,
            bench: self.bench,
            laid: self.laid.clone(),
            paths,
            closed,
            passages,
            props,
        })
    }

    /// What props keep clear of, from the whole package rather than one
    /// region of it, so a neighbour region's door counts without loading it.
    pub(super) fn clearance(&self) -> crate::dressing::Clearance<'_> {
        let mut clear = crate::dressing::Clearance::default();
        clear.junctions(&self.junctions);
        self.laid.light(&mut clear);
        for (_, road) in self.roads() {
            clear.road(road);
        }
        for entrance in self.paths.values() {
            clear.door(entrance.line);
            if let Some(path) = &entrance.road {
                clear.path(path);
            }
        }
        clear
    }

    /// Every opening, by id.
    pub(super) fn gates(&self) -> impl Iterator<Item = (&String, &std::sync::Arc<Site>)> {
        self.passages.iter().filter(|(_, site)| site.gate())
    }

    /// Every piece of a wall that somebody can pass where it broke.
    #[cfg(feature = "viewer")]
    pub(super) fn breaches(&self) -> impl Iterator<Item = (&String, DVec2)> {
        let open = self.passages.iter().filter(|(_, site)| site.breached());
        open.map(|(id, site)| (id, site.center))
    }

    /// Whether later edits may move this road.
    pub(super) fn movable(&self, id: &str, road: &Road) -> bool {
        !self.pinned.contains(id) && !matches!(road, Road::Native { .. }) && road.level() == GROUND
    }

    /// How many other buildings a carrier can walk to from this one's door.
    pub(super) fn reaches(&self, id: &str) -> usize {
        use crate::network::Routing;
        let Some(start) = self
            .paths
            .get(id)
            .filter(|e| !e.disconnected)
            .and_then(|e| e.road.as_ref())
        else {
            return 0;
        };
        let Some(&a) = start.last() else {
            return 0;
        };
        let reached = self.graph.reachable(crate::RoutePoint {
            at: a,
            level: GROUND,
        });
        let max_points = *crate::Route::POINT_COUNTS.end();
        let graph_in_bounds = self.graph.nodes.len() <= max_points
            && self.graph.nodes.iter().all(|n| crate::in_bounds(n.at));
        let start_ok = start.iter().copied().all(crate::in_bounds);
        let mut count = 0;
        for (other, entry) in &self.paths {
            if other == id || entry.disconnected {
                continue;
            }
            let Some(end) = entry.road.as_ref() else {
                continue;
            };
            let Some(&b) = end.last() else {
                continue;
            };
            if !self.graph.can_reach(
                &reached,
                crate::RoutePoint {
                    at: b,
                    level: GROUND,
                },
            ) {
                continue;
            }
            if (graph_in_bounds
                && start_ok
                && start.len() + end.len() + self.graph.nodes.len() <= max_points
                && start[0].distance(end[0]) > EPS
                && end.iter().copied().all(crate::in_bounds))
                || self.route(id, other).is_ok()
            {
                count += 1;
            }
        }
        count
    }

    /// This layout on ground with its decks laid, if every leg of it can be
    /// walked over them.
    pub(super) fn on(mut self, ground: Arc<Field>) -> std::result::Result<Self, String> {
        let paths = self.paths.values().filter_map(|p| p.road.as_ref());
        let legs = crate::admission::walked_legs(&self, paths)?;
        ground.check_walks(legs.iter().copied())?;
        self.laid = Arc::new(Laid::new(ground, &legs, self.inputs.roads.clone()));
        Ok(self)
    }

    pub(super) fn layout(&self) -> BTreeMap<String, Road> {
        self.roads()
            .map(|(id, r)| (id.to_owned(), r.clone()))
            .collect()
    }

    pub fn roads(&self) -> impl Iterator<Item = (&str, &Road)> {
        self.road_ids
            .iter()
            .map(String::as_str)
            .zip(&self.inputs.roads)
    }

    /// Site, entrance, explicit opt-out, and connection (None if unreachable or opted out).
    pub fn paths(&self) -> impl Iterator<Item = (&str, Side, bool, Option<&Road>)> {
        self.paths
            .iter()
            .map(|(id, p)| (id.as_str(), p.side, p.disconnected, p.road.as_ref()))
    }
}

pub(super) fn write(db: &Connection, map: &Snapshot) -> Result<()> {
    // Every baked road is pinned by ID. Never manufacture a generated
    // connector key from its position: a generator must supply anchor and role.
    if !map.generated_roads.is_empty() || map.stair_link.is_some() || !map.crossings.is_empty() {
        return Err("baked navigation requires pinned ground roads".into());
    }
    db.execute_batch("
        CREATE TABLE navigation(version INTEGER, recipe TEXT, roads INTEGER, paths INTEGER, points INTEGER);
        CREATE TABLE nav_lines(rank INTEGER PRIMARY KEY, revision INTEGER, id TEXT, level TEXT,
            entrance TEXT, opted_out INTEGER, vertices INTEGER, points BLOB, width REAL, cart INTEGER);
        CREATE TABLE nav_cover(id TEXT PRIMARY KEY REFERENCES sites(id), revision INTEGER,
            x0 INTEGER, z0 INTEGER, x1 INTEGER, z1 INTEGER);")?;
    let roads = &map.world.roads;
    if roads.values().any(|r| matches!(r, Road::Sized { .. })) {
        return Err("baked navigation requires 2 m roads".into());
    }
    let points = map
        .roads()
        .chain(map.paths.values().flatten())
        .map(|r| r.len())
        .sum::<usize>();
    let (nr, np) = (roads.len() as i64, map.paths.len() as i64);
    let limit = budget(nr, np, points as i64, MAX_SITES)?;
    // Never publish a graph that the reader would refuse.
    Network::build_bounded(&Inputs::from(map), |_| GROUND, limit).map_err(|e| e.to_string())?;
    db.execute(
        "INSERT INTO navigation SELECT ?,recipe,?,?,? FROM source",
        params![VERSION, nr, np, points as i64],
    )?;
    let mut insert = db.prepare("INSERT INTO nav_lines VALUES(?,0,?,?,?,?,?,?,?,?)")?;
    let pinned = roads
        .iter()
        .map(|(id, r)| (id.as_str(), None, false, Some(r)));
    let paths = map.paths.iter().map(|(&id, r)| {
        let site = &map.world.sites[id];
        (id, site.door, site.disconnected, r.as_ref())
    });
    for (rank, (id, door, out, road)) in pinned.chain(paths).enumerate() {
        let entrance = door.map(|side| serde_json::to_string(&side)).transpose()?;
        let vertices = road.map_or(&[][..], |r| &r[..]);
        let bytes: Vec<_> = vertices
            .iter()
            .flat_map(|p| p.to_array())
            .flat_map(f64::to_le_bytes)
            .collect();
        let (width, cart) = match road {
            Some(Road::Native {
                native_width, cart, ..
            }) => (Some(*native_width), *cart),
            _ => (None, false),
        };
        insert.execute(params![
            rank as i64,
            id,
            road.map_or(GROUND, Road::level),
            entrance,
            out,
            vertices.len() as i64,
            bytes,
            width,
            cart
        ])?;
    }
    Ok(())
}

// Keep the full projected model, not just its centre or trunk. This also
// runs in the strip baker before it drops each assembled prop.
pub(super) fn cover(db: &Connection, side: i32, id: &str, site: &PlacedSite) -> Result<()> {
    let b = crate::spatial::projection(site.model.bounds);
    let [x, z] = owner(side, b.min - DVec2::splat(1e-8));
    let [u, v] = owner(side, b.max + DVec2::splat(1e-8));
    db.prepare_cached("INSERT INTO nav_cover VALUES(?,0,?,?,?,?)")?
        .execute(params![id, x, z, u, v])?;
    Ok(())
}

// Compare the keyed roads to the exact kind and geometry in the header.
// The unkeyed list is a check only, never a source of identities.
fn same_roads(keyed: &[Road], baked: &[Road]) -> bool {
    let bits = |p: &DVec2| p.to_array().map(f64::to_bits);
    let kind = |r: &Road| match r {
        Road::Native {
            native_width, cart, ..
        } => Some((native_width.to_bits(), *cart)),
        _ => None,
    };
    keyed.len() == baked.len()
        && keyed.iter().zip(baked).all(|(a, b)| {
            a.level() == b.level()
                && kind(a) == kind(b)
                && a.iter().map(bits).eq(b.iter().map(bits))
        })
}

fn same_lines<'a>(mut keyed: impl Iterator<Item = &'a Road>, baked: &[Vec<DVec2>]) -> bool {
    let bits = |p: &DVec2| p.to_array().map(f64::to_bits);
    baked.iter().all(|points| {
        keyed
            .next()
            .is_some_and(|line| line.iter().map(bits).eq(points.iter().map(bits)))
    }) && keyed.next().is_none()
}

pub(super) fn read(db: &Connection, baked: &super::storage::Header) -> Result<Option<Navigation>> {
    if !db.table_exists(None, "navigation")? {
        if db.table_exists(None, "nav_lines")? || db.table_exists(None, "nav_cover")? {
            return Err("missing navigation header".into());
        }
        return Ok(None);
    }
    if !db.prepare("SELECT 1 FROM navigation")?.exists([])? {
        return Err("empty navigation header".into());
    }
    if !db.table_exists(None, "nav_lines")? {
        return Err("missing navigation lines".into());
    }
    if !db.table_exists(None, "nav_cover")? {
        return Err("missing navigation owner cover".into());
    }
    let (version, same, roads, paths, points): (i64, bool, i64, i64, i64) = db.query_one(
        "SELECT CASE WHEN typeof(version)='integer' THEN version ELSE -1 END,
         CASE WHEN typeof(recipe)='text'
               AND octet_length(recipe)=(SELECT octet_length(recipe) FROM source)
              THEN recipe=(SELECT recipe FROM source) ELSE 0 END,
         CASE WHEN typeof(roads)='integer' THEN roads ELSE -1 END,
         CASE WHEN typeof(paths)='integer' THEN paths ELSE -1 END,
         CASE WHEN typeof(points)='integer' THEN points ELSE -1 END
         FROM navigation",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    if version == 1 {
        return Err("navigation v1 drops road kinds; bake the package again".into());
    }
    if version != VERSION {
        return Err("unknown navigation version".into());
    }
    if !same {
        return Err("navigation recipe mismatch".into());
    }
    let sites = db.query_one("SELECT count(*) FROM sites", [], |r| r.get(0))?;
    let limit = budget(roads, paths, points, sites)?;
    let side = i32::from(baked.recipe.side);

    let mut inputs = Inputs {
        roads: vec![],
        terrace: None,
        spans: vec![],
    };
    let mut road_ids: Vec<String> = vec![];
    let mut entrances = BTreeMap::<String, _>::new();
    // Check metadata before ORDER BY, point-count arithmetic or decoding.
    // The rank declaration itself may have been replaced in a damaged bake.
    let bad_type: Option<String> = db.query_one(
        "SELECT min(CASE
         WHEN typeof(rank)!='integer' THEN 'invalid navigation rank'
         WHEN typeof(revision)!='integer' THEN 'mixed navigation revision'
         WHEN typeof(opted_out)!='integer' THEN 'invalid navigation entrance'
         WHEN typeof(vertices)!='integer' THEN 'invalid navigation point count'
         WHEN typeof(width) NOT IN ('real','null') OR typeof(cart)!='integer'
              THEN 'invalid navigation road kind'
         END) FROM nav_lines",
        [],
        |r| r.get(0),
    )?;
    if let Some(reason) = bad_type {
        return Err(reason.into());
    }
    // typeof and octet_length read column metadata without fetching the
    // payload. Cap text at 64 bytes, "ground" and a quoted side ("north").
    // Keep SQL NULL distinct from a malformed entrance on a pinned road.
    let mut lines = db.prepare(
        "SELECT rank,revision,
        CASE WHEN typeof(id)='text' AND octet_length(id)<=?1 THEN id END,
        CASE WHEN typeof(level)='text' AND octet_length(level)<=?2 THEN level END,
        CASE WHEN typeof(entrance)='text' AND octet_length(entrance)<=7 THEN entrance
             WHEN typeof(entrance)!='null' THEN 0 END,
        opted_out,vertices,
        CASE WHEN typeof(points)='blob' AND vertices BETWEEN 0 AND ?3
             AND length(points)=16*vertices THEN points END,
        width,cart
        FROM nav_lines ORDER BY rank",
    )?;
    let mut rows = lines.query(params![
        crate::MAX_ID_LEN as i64,
        GROUND.len() as i64,
        MAX_LINE
    ])?;
    let mut remaining = points;
    let mut rank = 0;
    while let Some(row) = rows.next()? {
        if row.get::<_, i64>(1)? != 0 {
            return Err("mixed navigation revision".into());
        }
        let id = row
            .get_ref(2)?
            .as_str()
            .map_err(|_| "invalid navigation id type or size")?;
        if crate::validate_id(id).is_err() {
            return Err("missing or invalid navigation key".into());
        }
        if entrances.contains_key(id) || road_ids.iter().any(|k| k == id) {
            return Err("duplicate navigation key".into());
        }
        if rank >= roads + paths || row.get::<_, i64>(0)? != rank {
            return Err("invalid navigation rank".into());
        }
        if row
            .get_ref(3)?
            .as_str()
            .map_err(|_| "invalid navigation level type or size")?
            != GROUND
        {
            return Err("missing navigation level".into());
        }
        let n = row.get::<_, i64>(6)?;
        if !(0..=remaining).contains(&n) || n == 1 {
            return Err("invalid navigation point count".into());
        }
        let data = row
            .get_ref(7)?
            .as_blob()
            .map_err(|_| "wrong navigation blob length")?;
        let mut line = Vec::with_capacity(n as usize);
        for pair in data.as_chunks::<16>().0 {
            let xy = pair.as_chunks::<8>().0;
            let at = DVec2::new(f64::from_le_bytes(xy[0]), f64::from_le_bytes(xy[1]));
            super::check_point(side, at)?;
            line.push(at);
        }
        let out: bool = row.get(5)?;
        let width: Option<f64> = row.get(8)?;
        let cart: bool = row.get(9)?;
        if rank < roads {
            if n == 0
                || out
                || row.get_ref(4)? != rusqlite::types::ValueRef::Null
                || road_ids.last().is_some_and(|s| s.as_str() >= id)
            {
                return Err("invalid pinned navigation order".into());
            }
            road_ids.push(id.into());
            inputs.roads.push(match width {
                Some(native_width) => Road::Native {
                    native_width,
                    cart,
                    points: line,
                    earthwork: None,
                    deck: None,
                },
                None if !cart => Road::Plain(line),
                None => return Err("invalid navigation road kind".into()),
            });
        } else {
            let key = row
                .get_ref(4)?
                .as_str()
                .map_err(|_| "invalid navigation entrance type or size")?;
            let door: Side = serde_json::from_str(key)?;
            let plan: String = db
                .query_one(
                    "SELECT plan FROM sites WHERE id=? AND typeof(plan)='text' AND octet_length(plan)<=4096",
                    [id],
                    |r| r.get(0),
                )
                .map_err(|_| "missing navigation site")?;
            let site: Site = serde_json::from_str(&plan)?;
            super::check_point(side, site.center)?;
            let entry = site.entrance().ok_or("invalid navigation entrance")?;
            if site.door != Some(door)
                || width.is_some()
                || cart
                || site.disconnected != out
                || (out && n != 0)
                || (n > 0 && entry.0 != line[0])
            {
                return Err("invalid navigation entrance".into());
            }
            if entrances
                .last_key_value()
                .is_some_and(|(key, _)| key.as_str() >= id)
            {
                return Err("invalid navigation path order".into());
            }
            entrances.insert(
                id.into(),
                Entrance {
                    role: site.role(),
                    side: door,
                    disconnected: out,
                    road: (n != 0).then_some(Road::Plain(line)),
                    approach: None,
                    line: entry,
                    center: site.center,
                    owner: super::owner(side, site.center),
                },
            );
        }
        remaining -= n;
        rank += 1;
    }
    if rank != roads + paths || paths != i64::from(baked.recipe.homes) || remaining != 0 {
        return Err("missing navigation key or points".into());
    }
    if road_ids != baked.road_ids || !same_roads(&inputs.roads, &baked.roads) {
        return Err("navigation roads differ from baked routes".into());
    }
    // Same kinds and lines; the header adds each bed's limits, so streamed
    // placement reserves the same ground as the resident world.
    inputs.roads.clone_from(&baked.roads);
    let connected = entrances.values().filter_map(|p| p.road.as_ref());
    if !same_lines(connected, &baked.paths) {
        return Err("navigation paths differ from baked routes".into());
    }
    // Preflight every row separately from the join: the planner may
    // otherwise compare an oversized key before evaluating a WHERE guard.
    let (count, valid): (i64, i64) = db.query_one(
        "SELECT count(*), count(*) FILTER (WHERE
         typeof(id)='text' AND octet_length(id)<=?1
         AND typeof(revision)='integer'
         AND typeof(x0)='integer' AND typeof(z0)='integer'
         AND typeof(x1)='integer' AND typeof(z1)='integer')
         FROM nav_cover",
        [crate::MAX_ID_LEN as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    // Equal row counts and that many distinct valid matches prove both
    // directions, even if a damaged table lost its primary key.
    if count != sites
        || valid != sites
        || db.query_one(
            "SELECT count(DISTINCT c.id COLLATE BINARY) FROM nav_cover c
         JOIN sites s ON c.id COLLATE BINARY=s.id
         WHERE c.revision IS 0 AND 0<=x0 AND x0<=x AND x<=x1 AND x1<?1
           AND 0<=z0 AND z0<=z AND z<=z1 AND z1<?1",
            [side / SIDE],
            |r| r.get::<_, i64>(0),
        )? != sites
    {
        return Err("invalid navigation owner cover".into());
    }
    // Every level was validated above; ground needs no borrowed registry.
    let graph = Network::build_bounded(&inputs, |_| GROUND, limit)?;
    let bench = baked.bench.or_else(|| {
        road_ids
            .iter()
            .position(|id| id == crate::generate::PASS)
            .and_then(|i| baked.recipe.baked_bench(&inputs.roads[i], baked.relief()))
    });
    Ok(Some(Navigation {
        bench,
        // The worker lays the package's decks when it opens.
        laid: Arc::default(),
        inputs,
        pinned: road_ids.iter().cloned().collect(),
        road_ids,
        paths: entrances,
        closed: None,
        passages: BTreeMap::new(),
        props: BTreeMap::new(),
        junctions: graph.junctions(),
        graph,
    }))
}
