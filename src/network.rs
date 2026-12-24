//! Route on the actual road centre lines. Pavement overlap alone does not
//! authorize a shortcut. Share junctions across queries on one snapshot.
use crate::spatial::{Bounds, Index};
use crate::{Crossing, Road, Snapshot, World, routes::Ribbon, terrain::GROUND};
use glam::DVec2;
use std::{cmp::Reverse, collections::BinaryHeap};

mod preflight;

pub(crate) const EPS: f64 = 1e-8;

// Borrow the level from the world, not the snapshot's temporary projections.
/// A route waypoint: position [x, z] in metres and the level to follow there.
#[derive(Clone, Copy, Debug, serde::Serialize, schemars::JsonSchema)]
pub struct RoutePoint<'a> {
    #[schemars(with = "[f64; 2]")]
    pub at: DVec2,
    pub level: &'a str,
}

impl World {
    pub(crate) fn level_id(&self, level: &str) -> &str {
        match level {
            GROUND => GROUND,
            id => {
                self.spans
                    .get_key_value(id)
                    .expect("validated road level")
                    .0
            }
        }
    }
}

impl Road {
    // Reborrow the canonical ID, not a string owned by the snapshot.
    pub(crate) fn owner<'a>(&self, world: &'a World) -> &'a str {
        world.level_id(self.level())
    }

    pub(crate) fn tagged<'a>(
        &self,
        world: &'a World,
    ) -> impl DoubleEndedIterator<Item = RoutePoint<'a>> {
        self.on_level(self.owner(world))
    }

    fn on_level<'a>(&self, level: &'a str) -> impl DoubleEndedIterator<Item = RoutePoint<'a>> {
        self.iter().map(move |&at| RoutePoint { at, level })
    }
}

#[derive(Debug)]
struct Segment<'a> {
    // Only a flight or grade link can have two different owners.
    // These are indivisible: connect at the matching landings only.
    levels: [&'a str; 2],
    a: DVec2,
    b: DVec2,
    // Node IDs, including both endpoints. Coincident nodes on the same
    // segment are joined just like any other pair of adjacent cuts.
    cuts: Vec<usize>,
    // Steps on this road: a loaded crew goes round where it can.
    foot_only: bool,
}

impl<'a> Segment<'a> {
    fn contains(&self, p: DVec2, level: &str) -> bool {
        if self.levels[0] != self.levels[1] {
            return (level == self.levels[0] && p.distance(self.a) <= EPS)
                || (level == self.levels[1] && p.distance(self.b) <= EPS);
        }
        if level != self.levels[0] {
            return false;
        }
        let v = self.b - self.a;
        let t = (p - self.a).dot(v) / v.length_squared();
        (self.a + v * t.clamp(0., 1.)).distance(p) <= EPS
    }

    fn bare(([a, b], levels, foot_only): Pair<'a>) -> Self {
        Self {
            foot_only,
            levels,
            a,
            b,
            cuts: Vec::new(),
        }
    }

    // Endpoint contacts also cover T junctions, reversed and overlapping
    // collinear roads, and neighbouring samples on the same bend.
    fn contacts(&self, other: &Self) -> [bool; 2] {
        [
            self.contains(other.a, other.levels[0]),
            self.contains(other.b, other.levels[1]),
        ]
    }

    fn intersect(&mut self, other: &mut Self, nodes: &mut Vec<RoutePoint<'a>>) {
        let here = self.contacts(other);
        let there = other.contacts(self);
        for i in 0..2 {
            if here[i] {
                push_id(&mut self.cuts, other.cuts[i]);
            }
            if there[i] {
                push_id(&mut other.cuts, self.cuts[i]);
            }
        }
        if let Some(point) = self.crossing(other) {
            push_id(&mut self.cuts, nodes.len());
            push_id(&mut other.cuts, nodes.len());
            nodes.push(point);
        }
    }

    fn crossing(&self, other: &Self) -> Option<RoutePoint<'a>> {
        if self.levels != other.levels || self.levels[0] != self.levels[1] {
            return None;
        }
        let u = self.b - self.a;
        let v = other.b - other.a;
        let d = u.perp_dot(v);
        if d == 0. {
            return None;
        }
        let offset = other.a - self.a;
        let t = offset.perp_dot(v) / d;
        let s = offset.perp_dot(u) / d;
        if t > 0. && t < 1. && s > 0. && s < 1. {
            let point = self.a + u * t;
            if point.distance(other.a + v * s) <= EPS {
                return Some(RoutePoint {
                    at: point,
                    level: self.levels[0],
                });
            }
        }
        None
    }
}

// Irregular per-segment cuts and per-node adjacency: requests of 2, 4,
// 8, ... sum to less than four slots per inserted ID, even counting
// both old and new storage on every growth. See preflight::Counts.
fn push_id(ids: &mut Vec<usize>, id: usize) {
    if ids.len() == ids.capacity() {
        ids.reserve_exact(ids.len().max(2));
    }
    ids.push(id);
}

impl<'a> Routing<'a> for Snapshot<'a> {
    fn disconnected(&self, id: &str) -> bool {
        self.world.sites.get(id).is_some_and(|s| s.disconnected)
    }

    fn connection(&self, id: &str) -> Option<&Road> {
        self.paths.get(id).and_then(Option::as_ref)
    }

    fn level(&self, path: &Road) -> &'a str {
        path.owner(self.world)
    }

    fn graph(&self) -> Result<&Network<'a>, String> {
        self.network
            .get_or_init(|| Network::build(&Inputs::from(self), |id| self.world.level_id(id)))
            .as_ref()
            .map_err(Clone::clone)
    }

    fn has_grades(&self) -> bool {
        self.crossings.values().any(|c| c.grades().next().is_some())
    }

    fn ribbon(&self, a: DVec2, b: DVec2) -> Ribbon {
        if self.world.relief.is_none() {
            return Ribbon::Graded;
        }
        Ribbon::under(self.roads(), a, b)
    }
}

pub(crate) fn check_route(mut points: impl ExactSizeIterator<Item = DVec2>) -> Result<(), String> {
    if !crate::Route::POINT_COUNTS.contains(&points.len()) || !points.all(crate::in_bounds) {
        return Err(crate::Route::LIMIT.into());
    }
    Ok(())
}

/// Door access, level identity and the graph must belong to one revision.
pub(crate) trait Routing<'a> {
    fn disconnected(&self, id: &str) -> bool;
    fn connection(&self, id: &str) -> Option<&Road>;
    fn level(&self, path: &Road) -> &'a str;
    fn graph(&self) -> Result<&Network<'a>, String>;
    fn has_grades(&self) -> bool;
    /// What a ground leg rides on: the ribbon of any native road with
    /// one segment holding both ends.
    fn ribbon(&self, a: DVec2, b: DVec2) -> Ribbon;

    fn path(&self, id: &str) -> Result<&Road, String> {
        self.connection(id)
            .ok_or_else(|| format!("no connected path for {id}"))
    }

    fn route(&self, from: &str, to: &str) -> Result<Vec<RoutePoint<'a>>, String> {
        let via = self.between(from, to)?;
        check_route(via.iter().map(|p| p.at))?;
        Ok(via)
    }

    fn between(&self, from: &str, to: &str) -> Result<Vec<RoutePoint<'a>>, String> {
        self.between_with(from, to, 0., |point, _| point)
    }

    // A body wider than a walker carries a load, and keeps off steps where
    // a road goes round. The flag belongs to the incoming graph leg, never
    // a door approach.
    fn between_with<T>(
        &self,
        from: &str,
        to: &str,
        width: f64,
        resolve: impl FnMut(RoutePoint<'a>, Ribbon) -> T,
    ) -> Result<Vec<T>, String> {
        let [start, end] = self.doors(from, to)?;
        self.join(&start, &end, [from, to], width, resolve)
    }

    /// The paths from two doors to their roads, if both are open to all.
    fn doors(&self, from: &str, to: &str) -> Result<[Vec<RoutePoint<'a>>; 2], String> {
        if from == to {
            return Err("choose two different buildings".into());
        }
        // Opting out the destination can also leave the origin with no
        // generated road. Name the edit that broke the pair first.
        for id in [from, to] {
            if self.disconnected(id) {
                return Err(format!("{id} disconnected from roads"));
            }
        }
        let [start, end] = [from, to].map(|id| {
            let path = self.path(id)?;
            Ok::<Vec<_>, String>(path.on_level(self.level(path)).collect())
        });
        Ok([start?, end?])
    }

    /// The way along the roads between two points on them, with what leads
    /// from each to its own end: both come in towards the road, and are at
    /// least the point on it.
    fn join<T>(
        &self,
        start: &[RoutePoint<'a>],
        end: &[RoutePoint<'a>],
        [from, to]: [&str; 2],
        width: f64,
        mut resolve: impl FnMut(RoutePoint<'a>, Ribbon) -> T,
    ) -> Result<Vec<T>, String> {
        let graph = self.graph()?;
        let [a, b] = [start, end].map(|path| *path.last().expect("connected path"));
        let road = if width > crate::traffic::WIDTH {
            graph.hauled(a, b)
        } else {
            graph.shortest(a, b)
        }
        .ok_or_else(|| {
            let mut reason = format!("no road connection from {from} to {to}");
            if a.level != b.level {
                let links = if self.has_grades() {
                    "stairs or grade links"
                } else {
                    "stairs"
                };
                reason.push_str(&format!(
                    ": no connected {links} between {} and {}",
                    a.level, b.level
                ));
            }
            reason
        })?;
        // Classify each original pair before coalescing junctions. A chain
        // of EPS joins can leave the retained point off the next stroke.
        // The first graph point is already the end of the start path.
        let legs = road.windows(2).map(|p| {
            let ribbon = if p[0].level == GROUND && p[1].level == GROUND {
                self.ribbon(p[0].at, p[1].at)
            } else {
                Ribbon::Graded
            };
            (p[1], ribbon)
        });
        let mut route = Vec::with_capacity(start.len() + road.len() + end.len());
        let mut last: Option<RoutePoint<'a>> = None;
        for (p, ribbon) in (start.iter().map(|&p| (p, Ribbon::Graded)))
            .chain(legs)
            .chain(end.iter().rev().map(|&p| (p, Ribbon::Graded)))
        {
            if last.is_some_and(|q| p.level == q.level && p.at.distance(q.at) <= EPS) {
                continue;
            }
            route.push(resolve(p, ribbon));
            last = Some(p);
        }
        Ok(route)
    }
}

/// Original polylines, not fragments or junctions. Order determines node
/// ordinals and breaks ties: filtered pinned roads in ID order, generated
/// roads, terrace, then spans in ID order. No dependency on a live World.
pub(crate) struct Inputs {
    pub roads: Vec<Road>,
    pub terrace: Option<[DVec2; 2]>,
    pub spans: Vec<(String, Crossing)>,
}

impl Inputs {
    /// The streets as they are laid, whatever bars them for now.
    pub(crate) fn laid(map: &Snapshot<'_>) -> Self {
        Self {
            roads: map.roads().cloned().collect(),
            terrace: map.stair_link,
            spans: map
                .crossings
                .iter()
                .map(|(&id, &c)| (id.into(), c))
                .collect(),
        }
    }
}

impl From<&Snapshot<'_>> for Inputs {
    fn from(map: &Snapshot<'_>) -> Self {
        let mut inputs = Self::laid(map);
        inputs.cut_barred(map.world.sites.values().map(|s| &s.plan));
        inputs
    }
}

type Pair<'a> = ([DVec2; 2], [&'a str; 2], bool);

// The runs of one segment inside the blocked boxes, as ordered,
// disjoint parameter intervals along it.
pub(crate) fn inside(blocked: &[Bounds], p: &[DVec2]) -> Vec<(f64, f64)> {
    let (a, d) = (p[0], p[1] - p[0]);
    let mut runs: Vec<(f64, f64)> = blocked
        .iter()
        .filter_map(|bounds| {
            let (mut t0, mut t1) = (0f64, 1f64);
            for axis in 0..2 {
                if d[axis] == 0. {
                    if a[axis] <= bounds.min[axis] || a[axis] >= bounds.max[axis] {
                        return None;
                    }
                    continue;
                }
                let lo = (bounds.min[axis] - a[axis]) / d[axis];
                let hi = (bounds.max[axis] - a[axis]) / d[axis];
                t0 = t0.max(lo.min(hi));
                t1 = t1.min(lo.max(hi));
            }
            (t1 > t0).then_some((t0, t1))
        })
        .collect();
    runs.sort_by(|x, y| x.0.total_cmp(&y.0));
    runs.dedup_by(|next, run| {
        let overlap = next.0 <= run.1;
        run.1 = run.1.max(if overlap { next.1 } else { run.1 });
        overlap
    });
    runs
}

impl Inputs {
    // Keep the original pavement and door paths. Only the routing graph
    // loses the ground where leaves or wreckage stand, plus body clearance,
    // on every ground road that passes there and nowhere else.
    pub(crate) fn cut_barred<'a>(&mut self, sites: impl Iterator<Item = &'a crate::Site>) {
        let blocked: Vec<_> = sites
            .flat_map(crate::Site::shut_ground)
            .map(|b| b.expanded(crate::routes::PATH_RADIUS))
            .collect();
        if blocked.is_empty() {
            return;
        }
        let roads = std::mem::take(&mut self.roads);
        for road in roads {
            if road.level() != GROUND || road.windows(2).all(|p| inside(&blocked, p).is_empty()) {
                self.roads.push(road);
                continue;
            }
            let mut piece = vec![road[0]];
            for p in road.windows(2) {
                let mut open = true;
                for (t0, t1) in inside(&blocked, p) {
                    if t0 > 0. {
                        piece.push(p[0].lerp(p[1], t0));
                    }
                    if piece.len() > 1 {
                        self.roads.push(road.stretch(std::mem::take(&mut piece)));
                    }
                    piece.clear();
                    open = t1 < 1.;
                    if open {
                        piece.push(p[0].lerp(p[1], t1));
                    }
                }
                if open {
                    piece.push(p[1]);
                }
            }
            if piece.len() > 1 {
                self.roads.push(road.stretch(piece));
            }
        }
    }

    fn pairs<'s, 'a>(
        &'s self,
        intern: impl Fn(&'s str) -> &'a str + Copy,
    ) -> impl Iterator<Item = Pair<'a>> {
        let roads = self.roads.iter().flat_map(move |road| {
            let level = intern(road.level());
            road.windows(2)
                .filter(|p| p[0] != p[1])
                .map(move |p| ([p[0], p[1]], [level; 2], road.foot_only()))
        });
        let terrace = self.terrace.map(|stairs| (stairs, [GROUND; 2]));
        let spans = self.spans.iter().flat_map(move |(id, c)| {
            let level = intern(id);
            [(c.ground, [GROUND; 2]), (c.upper, [level; 2])]
                .into_iter()
                .chain(c.grades().map(move |pair| (pair, [GROUND, level])))
                .chain(c.stairs.map(|stairs| (stairs, [level, GROUND])))
        });
        roads.chain((terrace.into_iter().chain(spans)).map(|(p, levels)| (p, levels, false)))
    }
}

// Shared by every query on this immutable layout (including all crew
// forecasts). Keep the two query-specific path projections out of the
// graph: unrelated doorsteps must not add waypoints or change tie breaks.
#[derive(Debug)]
pub(crate) struct Network<'a> {
    nodes: Vec<RoutePoint<'a>>,
    edges: Vec<Vec<usize>>,
    segments: Vec<Segment<'a>>,
    index: Index,
}

/// The roads as points close enough together to leave them at, and the
/// straight pieces of road between.
pub(crate) struct Stations {
    /// The graph's own nodes come first.
    pub at: Vec<DVec2>,
    pub nodes: usize,
    /// Where each leads, and the price of a metre on the way there.
    pub next: Vec<Vec<(usize, f64)>>,
    /// Which stations each of the places asked for is.
    pub on: Vec<Vec<usize>>,
}

impl<'a> Network<'a> {
    /// The ground's roads with a station at least every `step` metres and at
    /// each of these places on them. A metre of steps costs `steps`.
    pub(crate) fn stations(&self, step: f64, steps: f64, places: &[DVec2]) -> Stations {
        #[cfg(test)]
        crate::candidate::tests::SOLVES.set(crate::candidate::tests::SOLVES.get() + 1);
        let mut at: Vec<_> = self.nodes.iter().map(|p| p.at).collect();
        let mut next = vec![Vec::new(); at.len()];
        let mut on = vec![Vec::new(); places.len()];
        for s in &self.segments {
            let price = if s.foot_only { steps } else { 1. };
            for pair in s.cuts.windows(2) {
                let [a, b] = [pair[0], pair[1]].map(|i| self.nodes[i].at);
                let length = a.distance(b);
                let parts = (length / step).ceil().max(1.);
                let mut stops: Vec<(f64, Option<usize>)> = (1..parts as usize)
                    .map(|i| (i as f64 / parts, None))
                    .collect();
                for (k, &p) in places.iter().enumerate() {
                    let v = b - a;
                    let t = if length > 0. {
                        (p - a).dot(v) / (length * length)
                    } else {
                        0.
                    };
                    if (a + v * t.clamp(0., 1.)).distance(p) > EPS {
                        continue;
                    }
                    if p.distance(a) <= EPS {
                        on[k].push(pair[0]);
                    } else if p.distance(b) <= EPS {
                        on[k].push(pair[1]);
                    } else {
                        stops.push((t, Some(k)));
                    }
                }
                stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut last = pair[0];
                for (t, place) in stops {
                    let id = at.len();
                    at.push(place.map_or_else(|| a.lerp(b, t), |k| places[k]));
                    next.push(vec![(last, price)]);
                    next[last].push((id, price));
                    on.iter_mut().enumerate().for_each(|(k, on)| {
                        if place == Some(k) {
                            on.push(id);
                        }
                    });
                    last = id;
                }
                next[last].push((pair[1], price));
                next[pair[1]].push((last, price));
            }
        }
        Stations {
            at,
            nodes: self.nodes.len(),
            next,
            on,
        }
    }

    /// Whether a road, or several one after another, runs straight from one
    /// of these places to the other.
    pub(crate) fn runs(&self, a: DVec2, b: DVec2) -> bool {
        let (line, length) = (b - a, a.distance(b));
        if length <= EPS {
            return true;
        }
        let mut parts: Vec<(f64, f64)> = (self.segments.iter())
            .filter_map(|s| {
                let at = |p: DVec2| ((p - a).dot(line) / (length * length)).clamp(0., 1.);
                let (u, v) = (at(s.a), at(s.b));
                let on = |t: f64| {
                    let (p, road) = (a.lerp(b, t), s.b - s.a);
                    let along = (p - s.a).dot(road) / road.length_squared();
                    (s.a + road * along.clamp(0., 1.)).distance(p) <= 1e-6
                };
                (u != v && on(u) && on(v)).then_some((u.min(v), u.max(v)))
            })
            .collect();
        parts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let slack = 1e-6 / length;
        let end = (parts.iter()).fold(0., |end: f64, &(from, to)| {
            if from <= end + slack {
                end.max(to)
            } else {
                end
            }
        });
        end >= 1. - slack
    }

    /// Ground points where streets leave in three or more directions, in
    /// position order. Coincident nodes (a polyline's own vertices, a
    /// crossing's two cuts) count as one point.
    pub(crate) fn junctions(&self) -> Vec<DVec2> {
        let key = |p: DVec2| (p * 1e3).round().as_i64vec2().to_array();
        let mut arms = std::collections::BTreeMap::<_, (DVec2, Vec<DVec2>)>::new();
        for (node, edges) in self.nodes.iter().zip(&self.edges) {
            if node.level != crate::terrain::GROUND {
                continue;
            }
            let (_, out) = arms.entry(key(node.at)).or_insert((node.at, Vec::new()));
            for &j in edges {
                let dir = (self.nodes[j].at - node.at).normalize_or_zero();
                if dir != DVec2::ZERO && out.iter().all(|d| d.dot(dir) < 0.999) {
                    out.push(dir);
                }
            }
        }
        arms.into_values()
            .filter(|(_, out)| out.len() >= 3)
            .map(|(at, _)| at)
            .collect()
    }

    // A package can borrow the owned IDs directly (|id| id). Resident
    // replies outlive their temporary snapshot, so use its plan's IDs.
    pub(crate) fn build<'s>(
        input: &'s Inputs,
        intern: impl Fn(&'s str) -> &'a str + Copy,
    ) -> Result<Self, String> {
        #[cfg(test)]
        crate::candidate::tests::GRAPH_BUILDS.set(crate::candidate::tests::GRAPH_BUILDS.get() + 1);
        Self::from_pairs(input.pairs(intern).collect(), 0).map_err(|e| e.to_string())
    }

    fn from_pairs(pairs: Vec<Pair<'a>>, node_capacity: usize) -> Result<Self, preflight::Limit> {
        let mut segments = Vec::<Segment>::with_capacity(pairs.len());
        let boxes: Vec<_> = pairs
            .iter()
            .map(|(p, ..)| Bounds::segment(p[0], p[1]))
            .collect();
        let index = Index::new(&boxes);
        let mut nodes = Vec::with_capacity(node_capacity);
        let mut candidates = Vec::with_capacity(pairs.len());
        let mut overlaps = 0;
        for (i, pair) in pairs.into_iter().enumerate() {
            let (p, levels, _) = pair;
            let mut segment = Segment::bare(pair);
            segment.cuts = vec![nodes.len(), nodes.len() + 1];
            nodes.extend([0, 1].map(|i| RoutePoint {
                at: p[i],
                level: levels[i],
            }));
            let area = boxes[i].padded();
            candidates.clear();
            // The old 1024-segment limit penalized long, sparse roads.
            // Instead bound actual intersection work in dense layouts.
            for j in index.candidates(area) {
                if j < i && area.overlaps(boxes[j]) {
                    preflight::count_overlap(&mut overlaps)?;
                    candidates.push(j);
                }
            }
            candidates.sort_unstable();
            for &j in &candidates {
                segment.intersect(&mut segments[j], &mut nodes);
            }
            segments.push(segment);
        }
        let mut edges = vec![Vec::new(); nodes.len()];
        for segment in &mut segments {
            segment.cuts.sort_by(|&a, &b| {
                nodes[a]
                    .at
                    .distance_squared(segment.a)
                    .total_cmp(&nodes[b].at.distance_squared(segment.a))
            });
            for pair in segment.cuts.windows(2) {
                push_id(&mut edges[pair[0]], pair[1]);
                push_id(&mut edges[pair[1]], pair[0]);
            }
        }
        Ok(Self {
            nodes,
            edges,
            segments,
            index,
        })
    }

    /// Every leg of the graph, between adjacent nodes: what routing hands
    /// to motion.
    pub(crate) fn legs(&self) -> impl Iterator<Item = [RoutePoint<'a>; 2]> + '_ {
        self.edges.iter().enumerate().flat_map(move |(i, next)| {
            next.iter()
                .filter(move |&&j| i < j)
                .map(move |&j| [self.nodes[i], self.nodes[j]])
        })
    }

    // A projection attaches to the adjacent cuts on each segment it
    // touches, including collinear overlaps and T junctions.
    fn attach(&self, p: DVec2, level: &str) -> Vec<(usize, usize)> {
        self.index
            .candidates(Bounds::segment(p, p).padded())
            .filter_map(|id| {
                let s = &self.segments[id];
                if !s.contains(p, level) {
                    return None;
                }
                let d = p.distance_squared(s.a);
                let at = s
                    .cuts
                    .partition_point(|&i| self.nodes[i].at.distance_squared(s.a) < d);
                Some((id, at))
            })
            .collect()
    }

    /// The shortest way for a loaded crew: round every foot-only stretch
    /// if any road goes round, else over the steps with the load carried.
    pub(crate) fn hauled(
        &self,
        start: RoutePoint<'a>,
        end: RoutePoint<'a>,
    ) -> Option<Vec<RoutePoint<'a>>> {
        if !self.segments.iter().any(|s| s.foot_only) {
            return self.shortest(start, end);
        }
        self.solve(start, end, true)
            .or_else(|| self.shortest(start, end))
    }

    pub(crate) fn shortest(
        &self,
        start: RoutePoint<'a>,
        end: RoutePoint<'a>,
    ) -> Option<Vec<RoutePoint<'a>>> {
        self.solve(start, end, false)
    }

    fn solve(
        &self,
        start: RoutePoint<'a>,
        end: RoutePoint<'a>,
        hauling: bool,
    ) -> Option<Vec<RoutePoint<'a>>> {
        #[cfg(test)]
        crate::candidate::tests::SOLVES.set(crate::candidate::tests::SOLVES.get() + 1);
        let shut = |s: &Segment| hauling && s.foot_only;
        let attach = |p: RoutePoint| {
            let mut at = self.attach(p.at, p.level);
            at.retain(|&(id, _)| !shut(&self.segments[id]));
            at
        };
        let (origins, ends) = (attach(start), attach(end));
        // The arcs only a shut segment joins. Flights are few and short.
        let joins = |s: &Segment, i, j| s.cuts.windows(2).any(|c| c == [i, j] || c == [j, i]);
        let steps: Vec<_> = (self.segments.iter())
            .filter(|s| shut(s))
            .flat_map(|s| s.cuts.windows(2).map(|c| [c[0], c[1]]))
            .filter(|&[i, j]| !(self.segments.iter()).any(|s| !shut(s) && joins(s, i, j)))
            .collect();
        if origins.iter().any(|a| ends.contains(a)) {
            return Some(vec![start, end]);
        }
        let neighbours = |&(id, at): &(usize, usize)| {
            let cuts = &self.segments[id].cuts;
            cuts[at.saturating_sub(1)..(at + 1).min(cuts.len())]
                .iter()
                .copied()
        };
        let mut goals: Vec<_> = ends.iter().flat_map(neighbours).collect();
        if goals.is_empty() || origins.is_empty() {
            return None;
        }
        goals.sort_unstable();

        // Virtual start and end. Distances are finite and nonnegative,
        // so their bits sort numerically. Node ID breaks equal-cost ties.
        let mut cost = vec![f64::INFINITY; self.nodes.len()];
        let mut parent = vec![None; self.nodes.len()];
        let mut queue = BinaryHeap::new();
        for i in origins.iter().flat_map(neighbours) {
            if cost[i].is_finite() {
                continue;
            }
            cost[i] = self.nodes[i].at.distance(start.at);
            queue.push(Reverse((cost[i].to_bits(), i)));
        }
        let mut best = f64::INFINITY;
        let mut last = None;
        while let Some(Reverse((bits, i))) = queue.pop() {
            let d = f64::from_bits(bits);
            if d >= best {
                break;
            }
            if d > cost[i] {
                continue;
            }
            if goals.binary_search(&i).is_ok() {
                let total = d + self.nodes[i].at.distance(end.at);
                if total < best {
                    best = total;
                    last = Some(i);
                }
            }
            for &j in &self.edges[i] {
                if steps.contains(&[i, j]) || steps.contains(&[j, i]) {
                    continue;
                }
                let candidate = d + self.nodes[i].at.distance(self.nodes[j].at);
                if candidate < cost[j] {
                    cost[j] = candidate;
                    parent[j] = Some(i);
                    queue.push(Reverse((candidate.to_bits(), j)));
                }
            }
        }
        let mut cursor = last?;
        let mut path = vec![end, self.nodes[cursor]];
        while let Some(i) = parent[cursor] {
            path.push(self.nodes[i]);
            cursor = i;
        }
        path.push(start);
        path.reverse();
        Some(path)
    }
}

impl Bounds {
    fn padded(self) -> Self {
        Self {
            min: self.min - DVec2::splat(EPS),
            max: self.max + DVec2::splat(EPS),
        }
    }
}

#[cfg(test)]
pub(crate) mod inputs;

#[test]
fn mixed_segment_only_accepts_each_landing_on_its_own_level() {
    let link = Segment {
        levels: [GROUND, "pass"],
        a: DVec2::new(-9., 0.),
        b: DVec2::new(-7., 0.),
        cuts: vec![0, 1],
        foot_only: false,
    };
    for (point, owner, other) in [(link.a, GROUND, "pass"), (link.b, "pass", GROUND)] {
        assert!(link.contains(point, owner));
        assert!(!link.contains(point, other));
        assert!(!link.contains(link.a.midpoint(link.b), owner));
    }
}

#[test]
fn long_roads_share_junctions_without_losing_the_projection_between_two_cuts() {
    use serde_json::json;
    // Two doors on the same small interval + a third across >2,048 cuts.
    let mut points = vec![[-12., 0.]];
    points.extend((0..=2100).map(|i| [i as f64 * 0.05, 0.]));
    let mut s = crate::Session::default();
    s.execute(crate::Command::Map {
        plan: serde_json::from_value(json!({"sites":{
        "a":{"center":[-10.,-5.],"size":[3,3],"door":"south","door_angle":90},
        "b":{"center":[-3.,-5.],"size":[3,3],"door":"south","door_angle":90},
        "c":{"center":[104.,-5.],"size":[3,3],"door":"south","door_angle":90}
    },"roads":{"road":points}}))
        .unwrap(),
    })
    .unwrap();
    let before = serde_json::to_value(s.world.snapshot()).unwrap();
    let snapshot = s.world.snapshot();
    let near = snapshot.between("a", "b").unwrap();
    assert!(
        near.iter()
            .all(|p| p.level == GROUND && (-10.0..=-3.).contains(&p.at.x))
    );
    let far = snapshot.between("c", "a").unwrap();
    assert!(far.len() > 2048);
    assert_eq!(before, serde_json::to_value(&snapshot).unwrap());
    assert!(snapshot.network.get().unwrap().is_ok());
}
