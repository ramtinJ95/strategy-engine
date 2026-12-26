//! The one search for a way: along the roads, and over open ground between
//! and beside them for a body that may leave them. What each costs whom, and
//! what they can climb, is their [`Gait`], data of the kit. Open ground is so
//! dear for a crew that it leaves a road only where that is shut.
use super::{
    super::ground::{Bar, Body, Survey, Tracts, cell, middle},
    Map,
};
use crate::{
    Motion,
    kit::villagers::Gait,
    network::{EPS, Routing, Stations},
    routes::Ribbon,
    spatial::{Bounds, Rect},
    terrain::GROUND,
    traffic,
};
use glam::{DVec2, IVec2};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet},
    sync::Arc,
};

/// How far apart along a road someone may leave it.
const LEAVE: f64 = 1.;
/// The most places one search looks at before it gives up: more than all of
/// a valley 384 m wide.
const LIMIT: usize = 1 << 20;

/// How many places an aim looks at before it asks whether anything waits.
const LOOKS: usize = 1 << 6;

/// How far from a gate somebody is who goes through it next.
const THROUGH: f64 = 1.5;

/// The middle of each side of a box, this far off it.
pub(super) fn beside(b: Bounds, off: f64) -> [DVec2; 4] {
    let c = 0.5 * (b.min + b.max);
    [
        DVec2::new(c.x, b.min.y - off),
        DVec2::new(c.x, b.max.y + off),
        DVec2::new(b.min.x - off, c.y),
        DVec2::new(b.max.x + off, c.y),
    ]
}

/// Where a search starts or ends: on a road, on open ground beside one, or
/// either.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Spot {
    pub road: Option<DVec2>,
    pub open: Option<DVec2>,
}

/// Why there is no way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lost {
    NoWay,
    /// The search met its limit first.
    TooFar,
}

/// A place on the way, and whether they come to it over open ground.
#[derive(Clone, Copy, Debug)]
pub(super) struct Turn {
    pub at: DVec2,
    pub open: bool,
}

// Places by number: the stations of the roads, the two ends, then the cells.
type Id = u32;

/// Something of each cell in a region, once the search came there.
type Page<T> = Option<Box<[T]>>;

/// The cost to a place and where it was come to from, by region.
struct Known {
    side: i32,
    roads: Vec<(f64, Id)>,
    cells: Vec<Page<(f64, Id)>>,
}

const UNKNOWN: (f64, Id) = (f64::INFINITY, Id::MAX);

impl Known {
    fn row(&self) -> i32 {
        (f64::from(self.side) / super::super::ground::CELL) as i32
    }

    fn id(&self, c: IVec2) -> Id {
        (self.roads.len() as i32 + c.y * self.row() + c.x) as Id
    }

    fn cell(&self, id: Id) -> Option<IVec2> {
        let i = id as i32 - self.roads.len() as i32;
        (i >= 0).then(|| IVec2::new(i % self.row(), i / self.row()))
    }

    fn at(&mut self, id: Id) -> &mut (f64, Id) {
        let Some(c) = self.cell(id) else {
            return &mut self.roads[id as usize];
        };
        let (key, at) = super::super::ground::place(c);
        let row = super::super::ground::ROW;
        let page = (key[1] * (self.row() / row as i32) + key[0]) as usize;
        if self.cells.len() <= page {
            self.cells.resize_with(page + 1, || None);
        }
        &mut self.cells[page].get_or_insert_with(|| vec![UNKNOWN; row * row].into())[at]
    }

    /// All that was come to so near to one of these people that they may
    /// have barred the next step.
    fn beside(&mut self, others: &[DVec2], roads: &Stations) -> Vec<Id> {
        const REACH: f64 = traffic::walk::PAST + 2. * super::super::ground::CELL;
        let side = self.side;
        let mut ids: Vec<Id> = (roads.iter_at().enumerate())
            .filter(|(_, at)| (others.iter()).any(|p| (*at - p).abs().max_element() <= REACH))
            .map(|(i, _)| i as Id)
            .chain([roads.len() as Id])
            .collect();
        for &p in others {
            let [lo, hi] = [-REACH, REACH].map(|d| cell(side, p + d));
            let row = IVec2::splat(self.row() - 1);
            let (lo, hi) = (lo.max(IVec2::ZERO), hi.min(row));
            ids.extend(
                (lo.y..=hi.y)
                    .flat_map(|z| (lo.x..=hi.x).map(move |x| IVec2::new(x, z)))
                    .map(|c| self.id(c)),
            );
        }
        ids.retain(|&id| self.at(id).0 < f64::INFINITY);
        ids
    }
}

/// What searches in one layout found closed. A step works both ways, so all
/// that a search without a way reached is closed off from the rest, and stays
/// so until the layout changes, or anyone who stood about then. Only the first
/// question about it is dear.
pub(in crate::regions) struct Closed {
    nav: Arc<super::Navigation>,
    revision: i64,
    /// The last one used is the last.
    parts: Vec<Part>,
}

impl Closed {
    /// How many closed parts are kept. Each is a byte per cell.
    const PARTS: usize = 16;

    /// What is known of this layout, or nothing yet.
    pub fn keep(of: &mut Option<Self>, nav: &Arc<super::Navigation>, revision: i64) {
        of.take_if(|c| !Arc::ptr_eq(&c.nav, nav) || c.revision != revision);
        of.get_or_insert_with(|| Self {
            nav: nav.clone(),
            revision,
            parts: Vec::new(),
        });
    }

    fn push(&mut self, part: Part) {
        if self.parts.len() == Self::PARTS {
            self.parts.remove(0);
        }
        self.parts.push(part);
    }
}

/// The stations and cells that one search reached.
struct Part {
    gait: &'static Gait,
    /// Where others stood that it did not pass. None for the land itself.
    others: Vec<DVec2>,
    /// The planned work that was shut to it.
    works: Vec<Rect>,
    roads: HashSet<[u64; 2]>,
    cells: Vec<Page<bool>>,
    side: i32,
}

impl Part {
    fn of(
        known: &Known,
        roads: &Stations,
        gait: &'static Gait,
        (others, works): (&[DVec2], &[Rect]),
    ) -> Self {
        let met = |k: &(f64, Id)| k.0 < f64::INFINITY;
        let on = roads.iter_at().zip(&known.roads).filter(|(_, k)| met(k));
        Self {
            gait,
            others: others.to_vec(),
            works: works.to_vec(),
            roads: on.map(|(p, _)| p.to_array().map(f64::to_bits)).collect(),
            cells: (known.cells.iter())
                .map(|page| Some(page.as_ref()?.iter().map(met).collect()))
                .collect(),
            side: known.side,
        }
    }

    fn road(&self, p: DVec2) -> bool {
        self.roads.contains(&p.to_array().map(f64::to_bits))
    }

    fn cell(&self, c: IVec2) -> bool {
        let n = self.side / crate::regions::SIDE;
        let (key, at) = super::super::ground::place(c);
        let inside = key.iter().all(|k| (0..n).contains(k));
        let page = inside.then(|| (key[1] * n + key[0]) as usize);
        let page = page.and_then(|page| self.cells.get(page)?.as_ref());
        page.is_some_and(|cells| cells[at])
    }
}

impl<'a> Map<'a> {
    /// Whether what is found closed here is kept.
    fn keeps_closed(&self) -> bool {
        let closed = self.sim.closed.as_ref();
        closed.is_some_and(|c| std::ptr::eq(&*c.nav, self.nav) && c.revision == self.revision)
    }

    fn closed(
        &mut self,
        roads: &Stations,
        [(start, from), (goal, to)]: [(Spot, &[usize]); 2],
        gait: &Gait,
        others: Option<&[DVec2]>,
        works: &[Rect],
    ) -> Result<bool, String> {
        if !self.keeps_closed() {
            return Ok(false);
        }
        let side = self.sim.side;
        let near = |spot: Spot, on: &[usize]| {
            let next = on.iter().flat_map(|&i| roads.next(i));
            let next: Vec<_> = next.map(|n| roads.at(n.0)).collect();
            let stops: Vec<_> = on.iter().map(|&i| roads.at(i)).chain(spot.open).collect();
            (next, stops)
        };
        let ((leave, stops), (come, ends)) = (near(start, from), near(goal, to));
        let out = self.ask_with_works(gait, works, |land, sim| {
            let mut cells = vec![];
            for p in stops {
                cells.extend(land.round(sim, p)?.into_iter().flatten());
            }
            // Beside a wall they may set out to the one side only.
            if let Some(p) = start.open {
                cells.extend(land.leaves(sim, p)?);
            }
            Ok(cells)
        })?;
        let into = |&p: &DVec2| super::super::ground::between(side, p);
        let parts = &mut self.sim.closed.as_mut().expect("kept").parts;
        let shows = parts.iter().position(|part| {
            std::ptr::eq(part.gait, gait)
                && (part.others.is_empty() || others == Some(&part.others))
                && (part.works.is_empty() || works == part.works.as_slice())
                && leave.iter().all(|&p| part.road(p))
                && out.iter().all(|&c| part.cell(c))
                && !come.iter().chain(&ends).any(|&p| part.road(p))
                && !ends.iter().flat_map(into).any(|c| part.cell(c))
        });
        if let Some(i) = shows {
            parts[i..].rotate_left(1);
        }
        Ok(shows.is_some())
    }

    pub(super) fn ask_with_works<T>(
        &mut self,
        gait: &Gait,
        works: &[Rect],
        ask: impl FnOnce(&mut Survey<'a>, &mut super::Simulation) -> Result<T, String>,
    ) -> Result<T, String> {
        self.sim.go_on()?;
        let (size, lift) = Motion::body(traffic::SPEED, gait.wide, traffic::HEIGHT)?;
        let body = Body { size, lift };
        let tracts = &mut self.sim.tracts;
        let known = tracts.iter().position(|t| t.of(body));
        let old = known.map(|i| tracts.remove(i));
        let tract = old.filter(|t| t.serve(self.revision)).unwrap_or_else(|| {
            // What this search still needs is worked out anew.
            self.survey.retain(|s| s.0[0] != gait.wide);
            Tracts::new(body, self.revision)
        });
        tracts.push(tract);
        let asks = [gait.wide, gait.slope];
        let known = self.survey.iter().position(|s| s.0 == asks);
        let mut survey = match known {
            Some(i) => self.survey.swap_remove(i).1,
            None => {
                let yards = self.yards_near(|_| true);
                let yard = (self.clear().kept(), self.nav.props.clone());
                let (side, decks) = (self.sim.side, self.decks());
                Survey::new(self.store, side, decks, gait.slope, yards, yard)
            }
        };
        survey.pass(&[], DVec2::ZERO);
        survey.works.clear();
        survey.works.extend_from_slice(works);
        let answer = ask(&mut survey, &mut *self.sim);
        self.survey.push((asks, survey));
        answer
    }

    pub(super) fn seek_with(
        &mut self,
        start: Spot,
        goal: Spot,
        gait: &'static Gait,
        others: &[DVec2],
        file: &[DVec2],
        works: &[Rect],
    ) -> Result<Result<Vec<Turn>, Lost>, String> {
        self.sim.go_on()?;
        if file.is_empty() {
            self.seek_past(start, goal, gait, [others, file], works)
        } else {
            let mut all = others.to_vec();
            all.extend_from_slice(file);
            self.seek_past(start, goal, gait, [&all, file], works)
        }
    }

    fn seek_past(
        &mut self,
        start: Spot,
        goal: Spot,
        gait: &'static Gait,
        [others, file]: [&[DVec2]; 2],
        works: &[Rect],
    ) -> Result<Result<Vec<Turn>, Lost>, String> {
        let ends: Vec<DVec2> = [start.road, goal.road].into_iter().flatten().collect();
        let step = gait.open.map_or(f64::INFINITY, |_| LEAVE);
        let roads = self.nav.graph()?.stations(step, gait.steps, &ends);
        let on = |spot: Spot, i: usize| spot.road.map_or(&[][..], |_| &roads.on[i][..]);
        let from = on(start, 0);
        let to = on(goal, usize::from(start.road.is_some()));
        let aim = (goal.open.or(goal.road)).ok_or("a way needs an end")?;
        let source = (start.open.or(start.road)).ok_or("a way needs a start")?;
        let far = |p: &DVec2| (p - source).abs().max_element() >= traffic::walk::PAST;
        let stand = others.iter().all(far).then_some(others);
        let free = |p: DVec2| {
            let near = |q: &DVec2| (p - q).abs().max_element() < traffic::walk::PAST;
            !file.iter().any(near) && !works.iter().any(|w| w.contains(p))
        };
        if file.is_empty()
            && self.closed(&roads, [(start, from), (goal, to)], gait, stand, works)?
        {
            return Ok(Err(Lost::NoWay));
        }
        let n = roads.len();
        let (first, last) = (n as Id, n as Id + 1);
        let side = self.sim.side;
        let mut known = Known {
            side,
            roads: vec![UNKNOWN; n + 2],
            cells: Vec::new(),
        };
        let mut looked = 0;
        let mut lost = Lost::NoWay;
        let keeps = file.is_empty() && self.keeps_closed();
        let mut shut = None;
        let trail = self.ask_with_works(gait, works, |land, sim| {
            land.pass(others, source);
            let open = gait.open.unwrap_or(f64::INFINITY);
            let least = open.min(1.);
            let step_orth = super::super::ground::CELL * open;
            let step_diag = std::f64::consts::FRAC_1_SQRT_2 * open;
            let square = |p: DVec2| cell(side, p - super::super::ground::CELL * 0.5).to_array();
            // The stations of the roads, and the goal, between four cells.
            // Base road stations are indexed once per layout/gait; only the
            // 0-2 extra query stations and `goal.open` are held per query.
            let mut fallback_between: Option<HashMap<[i32; 2], Vec<Id>>> = None;
            let base_between = if gait.open.is_some() {
                if let Some(cached) = roads.base_between(side, square) {
                    Some(cached)
                } else {
                    let mut map: HashMap<[i32; 2], Vec<Id>> = HashMap::new();
                    for (i, p) in roads.iter_at().enumerate() {
                        map.entry(square(p)).or_default().push(i as Id);
                    }
                    fallback_between = Some(map);
                    fallback_between.as_ref()
                }
            } else {
                None
            };
            let mut extra_between: Vec<([i32; 2], Id)> = Vec::new();
            if gait.open.is_some() {
                if fallback_between.is_none() {
                    let offset = roads.extra_offset();
                    for (k, &p) in roads.extra_at().iter().enumerate() {
                        extra_between.push((square(p), (offset + k) as Id));
                    }
                }
                if let Some(p) = goal.open {
                    extra_between.push((square(p), last));
                }
            }
            let mut queue = BinaryHeap::new();
            let reach = |known: &mut Known,
                         queue: &mut BinaryHeap<_>,
                         from: Id,
                         to: Id,
                         at: DVec2,
                         cost: f64| {
                let old = known.at(to);
                if cost < old.0 {
                    *old = (cost, from);
                    let left = cost + at.distance(aim) * least;
                    queue.push(Reverse((left.to_bits(), to, cost.to_bits())));
                }
            };
            reach(&mut known, &mut queue, Id::MAX, first, source, 0.);
            // Whether they go on past the others, to see what is closed.
            let mut past = false;
            loop {
                let Some(Reverse((_, id, cost))) = queue.pop() else {
                    #[cfg(test)]
                    {
                        sim.floods += usize::from(!past);
                    }
                    if !keeps {
                        return Ok(None);
                    }
                    if past || others.is_empty() {
                        shut = Some(Part::of(&known, &roads, gait, (&[], works)));
                        return Ok(None);
                    }
                    shut = stand.map(|others| Part::of(&known, &roads, gait, (others, works)));
                    past = true;
                    land.pass(&[], source);
                    for id in known.beside(others, &roads) {
                        let cost = known.at(id).0.to_bits();
                        queue.push(Reverse((cost, id, cost)));
                    }
                    continue;
                };
                let cost = f64::from_bits(cost);
                if cost > known.at(id).0 {
                    continue;
                }
                if id == last {
                    // Only those who stand about are in the way.
                    if past {
                        return Ok(None);
                    }
                    let mut trail = vec![];
                    let mut at = id;
                    while at != Id::MAX {
                        trail.push(at);
                        at = known.at(at).1;
                    }
                    trail.reverse();
                    return Ok(Some(trail));
                }
                if looked == LIMIT {
                    if !past {
                        lost = Lost::TooFar;
                    }
                    return Ok(None);
                }
                looked += 1;
                if looked % LOOKS == 0 {
                    sim.go_on()?;
                }
                if let Some(c) = known.cell(id) {
                    let here = middle(side, c);
                    let free = {
                        let mut near = [false; 9];
                        for (i, near) in near.iter_mut().enumerate() {
                            let d = IVec2::new(i as i32 % 3 - 1, i as i32 / 3 - 1);
                            *near = land.free(sim, c + d)?;
                        }
                        move |x: i32, z: i32| near[((z + 1) * 3 + x + 1) as usize]
                    };
                    for z in -1..=1 {
                        for x in -1..=1 {
                            // A slanting step needs both corners it passes.
                            if (x, z) == (0, 0) || !(free(x, z) && free(x, 0) && free(0, z)) {
                                continue;
                            }
                            let next_c = c + IVec2::new(x, z);
                            let at = middle(side, next_c);
                            let step = if x == 0 || z == 0 {
                                step_orth
                            } else {
                                step_diag
                            };
                            let to = known.id(next_c);
                            reach(&mut known, &mut queue, id, to, at, cost + step);
                        }
                    }
                    for d in [[0, 0], [1, 0], [0, 1], [1, 1]] {
                        let sq = (c - IVec2::from(d)).to_array();
                        if let Some(places) = base_between.and_then(|m| m.get(&sq)) {
                            for &to in places {
                                let at = roads.at(to as usize);
                                if land.round(sim, at)?.is_some() {
                                    let cost = cost + here.distance(at) * open;
                                    reach(&mut known, &mut queue, id, to, at, cost);
                                }
                            }
                        }
                        for &(esq, to) in &extra_between {
                            if esq != sq {
                                continue;
                            }
                            let at = roads.get_at(to as usize).unwrap_or(aim);
                            let room = match to == last {
                                true => land.comes(sim, c, at)?,
                                false => land.round(sim, at)?.is_some(),
                            };
                            if room {
                                let cost = cost + here.distance(at) * open;
                                reach(&mut known, &mut queue, id, to, at, cost);
                            }
                        }
                    }
                    continue;
                }
                let place = (id != first).then(|| roads.at(id as usize));
                if let Some(here) = place {
                    for &(to, price) in roads.next(id as usize) {
                        let at = roads.at(to);
                        if !free(at) {
                            continue;
                        }
                        let cost = cost + here.distance(at) * price;
                        reach(&mut known, &mut queue, id, to as Id, at, cost);
                    }
                    if to.contains(&(id as usize)) {
                        let off = goal.open.map_or(0., |p| here.distance(p));
                        let cost = cost + if off > 0. { off * open } else { 0. };
                        reach(&mut known, &mut queue, id, last, aim, cost);
                    }
                } else {
                    for &to in from.iter().filter(|&&to| free(roads.at(to))) {
                        let at = roads.at(to);
                        let off = start.open.map_or(0., |p| p.distance(at));
                        let cost = if off > 0. { off * open } else { 0. };
                        reach(&mut known, &mut queue, id, to as Id, at, cost);
                    }
                }
                let Some(here) = place.or(start.open).filter(|_| gait.open.is_some()) else {
                    continue;
                };
                let round = if place.is_none() {
                    land.leaves(sim, here)?
                } else {
                    land.round(sim, here)?
                        .map_or_else(Vec::new, |cells| cells.to_vec())
                };
                for c in round {
                    let at = middle(side, c);
                    let (to, cost) = (known.id(c), cost + here.distance(at) * open);
                    reach(&mut known, &mut queue, id, to, at, cost);
                }
            }
        })?;
        let found = match trail {
            Some(trail) => {
                let way =
                    self.straighten(&trail, &known, &roads, [source, aim], gait, (others, works))?;
                Ok(way)
            }
            None => {
                if let Some(part) = shut {
                    self.sim.closed.as_mut().expect("kept").push(part);
                }
                Err(lost)
            }
        };
        Ok(found)
    }

    fn straighten(
        &mut self,
        trail: &[Id],
        known: &Known,
        roads: &Stations,
        [source, aim]: [DVec2; 2],
        gait: &Gait,
        (others, works): (&[DVec2], &[Rect]),
    ) -> Result<Vec<Turn>, String> {
        let n = roads.len();
        let road = |id: Id| (id as usize) < n;
        let (mut from, mut to) = (1, trail.len() - 1);
        // Whether they leave their start, and come to their goal, by the road.
        from -= usize::from(!road(trail[1]));
        to -= usize::from(road(trail[to - 1]));
        let trail = &trail[from..=to];
        let at = |id: Id| match known.cell(id) {
            Some(c) => middle(known.side, c),
            None if road(id) => roads.at(id as usize),
            None if id as usize == n => source,
            None => aim,
        };
        let mut way = vec![Turn {
            at: at(trail[0]),
            open: false,
        }];
        let mut i = 0;
        while i + 1 < trail.len() {
            let paved = |i: usize| road(trail[i]) && road(trail[i + 1]);
            if paved(i) {
                i += 1;
                // Points of the graph stay, and where they step off the road.
                let keeps = i + 1 == trail.len() || !paved(i) || (trail[i] as usize) < roads.nodes;
                if keeps {
                    way.push(Turn {
                        at: at(trail[i]),
                        open: false,
                    });
                }
                continue;
            }
            let mut end = i + 1;
            while end + 1 < trail.len() && !paved(end) {
                end += 1;
            }
            let start = at(trail[i]);
            let far = self.ask_with_works(gait, works, |land, sim| {
                land.pass(others, source);
                let mut far = i + 1;
                // Nearly always all of it, or as far as the next corner.
                if land.sees(sim, start, at(trail[end]))? {
                    return Ok(end);
                }
                while far < end && land.sees(sim, start, at(trail[far + 1]))? {
                    far += 1;
                }
                Ok(far)
            })?;
            i = far;
            way.push(Turn {
                at: at(trail[i]),
                open: true,
            });
        }
        way.dedup_by(|b, a| a.at.distance(b.at) <= EPS);
        Ok(way)
    }

    /// A way as its points, each with what the leg to it rides on.
    pub(super) fn ribbons(
        &self,
        way: &[Turn],
    ) -> impl Iterator<Item = (crate::RoutePoint<'static>, Ribbon)> {
        let nav = self.nav;
        (0..way.len()).map(move |i| {
            let Turn { at, open } = way[i];
            let ribbon = match i.checked_sub(1) {
                _ if open => Ribbon::Open,
                Some(last) => nav.ribbon(way[last].at, at),
                None => Ribbon::Graded,
            };
            (crate::RoutePoint { at, level: GROUND }, ribbon)
        })
    }

    pub(super) fn shuts_off(
        &mut self,
        goal: Spot,
        works: &[Rect],
    ) -> Result<Option<String>, String> {
        let side = self.sim.side;
        let part = self.sim.closed.as_ref().and_then(|c| c.parts.last());
        let Some(part) = part else {
            return Ok(None);
        };
        let gait = part.gait;
        let mut gates = Vec::new();
        for (id, gate) in &self.nav.passages {
            let sides = beside(gate.padded(0.).bounds(), THROUGH);
            let (here, there): (Vec<_>, Vec<_>) =
                sides.into_iter().partition(|&p| part.cell(cell(side, p)));
            if gate.gate_closed() && !here.is_empty() {
                gates.push((id, there));
            }
        }
        let open = |at| Spot {
            road: None,
            open: Some(at),
        };
        for (id, there) in gates {
            for p in there {
                if self
                    .seek_with(goal, open(p), gait, &[], &[], works)?
                    .is_ok()
                {
                    return Ok(Some(id.clone()));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn bar_reason(
        &mut self,
        gait: &Gait,
        p: DVec2,
        works: &[Rect],
        named_built: bool,
    ) -> Result<Option<String>, String> {
        let Some(bar) = self.ask_with_works(gait, works, |land, sim| land.land_bars(sim, p))?
        else {
            return Ok(None);
        };
        Ok(Some(match (bar, named_built) {
            (Bar::Edge, true) => "The land ends there".into(),
            (Bar::Edge, false) => "The land ends here".into(),
            (Bar::Water, true) => "Water is in the way".into(),
            (Bar::Water, false) => "There is water here".into(),
            (Bar::Steep, true) => "The ground there is too steep".into(),
            (Bar::Steep, false) => "It is too steep here".into(),
            (Bar::Built, true) => match self.stands_by(p)? {
                Some(id) => format!("{}{id}", crate::regions::SHUT_BY),
                None => "Something is in the way".into(),
            },
            (Bar::Built, false) => "Something stands in the way here".into(),
        }))
    }

    fn stands_by(&mut self, p: DVec2) -> Result<Option<String>, String> {
        const REACH: f64 = 4.;
        let mut near: Option<(f64, String)> = None;
        let keys: std::collections::BTreeSet<_> = [-REACH, 0., REACH]
            .iter()
            .flat_map(|&x| [-REACH, 0., REACH].map(|z| p + DVec2::new(x, z)))
            .map(|at| crate::regions::owner(self.sim.side, at))
            .collect();
        for key in keys {
            for (id, site) in &self.page(key)?.sites {
                let b = site.padded(0.).bounds();
                let off = p.distance(p.clamp(b.min, b.max));
                if off <= REACH && near.as_ref().is_none_or(|n| off < n.0) {
                    near = Some((off, id.clone()));
                }
            }
        }
        Ok(near.map(|n| n.1))
    }
}
