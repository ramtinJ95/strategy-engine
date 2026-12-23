//! The one search for a way: along the roads, and over open ground between
//! and beside them for a body that may leave them. What each costs whom, and
//! what they can climb, is their [`Gait`], data of the kit. A crew has no
//! price for open ground, so for it the roads are all there is.
use super::{
    super::ground::{Bar, Body, Survey, Tracts, cell, middle},
    Map,
};
use crate::{
    Motion,
    kit::villagers::Gait,
    network::{EPS, Routing},
    routes::Ribbon,
    terrain::GROUND,
    traffic,
};
use glam::{DVec2, IVec2};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
};

/// How far apart along a road someone may leave it.
const LEAVE: f64 = 1.;
/// The most places one search looks at before it gives up: more than all of
/// a valley 384 m wide.
const LIMIT: usize = 1 << 20;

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

/// The cost to a place and where it was come to from, by region.
struct Known {
    side: i32,
    roads: Vec<(f64, Id)>,
    cells: BTreeMap<super::Key, Box<[(f64, Id)]>>,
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
        let known = || vec![UNKNOWN; row * row].into();
        &mut self.cells.entry(key).or_insert_with(known)[at]
    }
}

impl<'a> Map<'a> {
    /// Ask about the ground under someone of this gait.
    pub(super) fn ask<T>(
        &mut self,
        gait: &Gait,
        ask: impl FnOnce(&mut Survey<'a>, &mut super::Simulation) -> Result<T, String>,
    ) -> Result<T, String> {
        let (size, lift) = Motion::body(traffic::SPEED, traffic::WIDTH, traffic::HEIGHT)?;
        let body = Body { size, lift };
        if !(self.sim.tracts.as_ref()).is_some_and(|t| t.serve(body, self.revision)) {
            // What this search still needs is worked out anew.
            self.survey.clear();
            self.sim.tracts = Some(Tracts::new(body, self.revision));
        }
        let known = self.survey.iter().position(|s| s.0 == gait.slope);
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
        let answer = ask(&mut survey, &mut *self.sim);
        self.survey.push((gait.slope, survey));
        answer
    }

    /// The cheapest way for someone of this gait. The first place is where
    /// they leave their start: the road, or the open ground they stand on.
    pub(super) fn seek(
        &mut self,
        start: Spot,
        goal: Spot,
        gait: &Gait,
        others: &[DVec2],
    ) -> Result<Result<Vec<Turn>, Lost>, String> {
        let ends: Vec<DVec2> = [start.road, goal.road].into_iter().flatten().collect();
        let step = gait.open.map_or(f64::INFINITY, |_| LEAVE);
        let roads = self.nav.graph()?.stations(step, gait.steps, &ends);
        let on = |spot: Spot, i: usize| spot.road.map_or(&[][..], |_| &roads.on[i][..]);
        let from = on(start, 0);
        let to = on(goal, usize::from(start.road.is_some()));
        let n = roads.at.len();
        let (first, last) = (n as Id, n as Id + 1);
        let aim = (goal.open.or(goal.road)).ok_or("a way needs an end")?;
        let source = (start.open.or(start.road)).ok_or("a way needs a start")?;
        let side = self.sim.side;
        let mut known = Known {
            side,
            roads: vec![UNKNOWN; n + 2],
            cells: BTreeMap::new(),
        };
        let mut looked = 0;
        let mut lost = Lost::NoWay;
        let trail = self.ask(gait, |land, sim| {
            land.pass(others, source);
            let open = gait.open.unwrap_or(f64::INFINITY);
            let least = open.min(1.);
            let square = |p: DVec2| cell(side, p - super::super::ground::CELL * 0.5).to_array();
            // The stations of the roads, and the goal, between four cells.
            let mut between: BTreeMap<[i32; 2], Vec<Id>> = BTreeMap::new();
            if gait.open.is_some() {
                for (i, &p) in roads.at.iter().enumerate() {
                    between.entry(square(p)).or_default().push(i as Id);
                }
                if let Some(p) = goal.open {
                    between.entry(square(p)).or_default().push(last);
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
            while let Some(Reverse((_, id, cost))) = queue.pop() {
                let cost = f64::from_bits(cost);
                if cost > known.at(id).0 {
                    continue;
                }
                if id == last {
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
                    lost = Lost::TooFar;
                    return Ok(None);
                }
                looked += 1;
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
                            let c = c + IVec2::new(x, z);
                            let at = middle(side, c);
                            let cost = cost + here.distance(at) * open;
                            let to = known.id(c);
                            reach(&mut known, &mut queue, id, to, at, cost);
                        }
                    }
                    for d in [[0, 0], [1, 0], [0, 1], [1, 1]] {
                        let Some(places) = between.get(&(c - IVec2::from(d)).to_array()) else {
                            continue;
                        };
                        for &to in places {
                            let at = roads.at.get(to as usize).copied().unwrap_or(aim);
                            if land.round(sim, at)?.is_some() {
                                let cost = cost + here.distance(at) * open;
                                reach(&mut known, &mut queue, id, to, at, cost);
                            }
                        }
                    }
                    continue;
                }
                let place = (id != first).then(|| roads.at[id as usize]);
                if let Some(here) = place {
                    for &(to, price) in &roads.next[id as usize] {
                        let at = roads.at[to];
                        let cost = cost + here.distance(at) * price;
                        reach(&mut known, &mut queue, id, to as Id, at, cost);
                    }
                    if to.contains(&(id as usize)) {
                        let off = goal.open.map_or(0., |p| here.distance(p));
                        let cost = cost + if off > 0. { off * open } else { 0. };
                        reach(&mut known, &mut queue, id, last, aim, cost);
                    }
                } else {
                    for &to in from {
                        let at = roads.at[to];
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
            Ok(None)
        })?;
        let found = match trail {
            Some(trail) => {
                let way = self.straighten(&trail, &known, &roads, [source, aim], gait, others)?;
                Ok(way)
            }
            None => Err(lost),
        };
        Ok(found)
    }

    /// The places where a trail turns. Over open ground they walk straight
    /// for as long as nothing is in between.
    fn straighten(
        &mut self,
        trail: &[Id],
        known: &Known,
        roads: &crate::network::Stations,
        [source, aim]: [DVec2; 2],
        gait: &Gait,
        others: &[DVec2],
    ) -> Result<Vec<Turn>, String> {
        let n = roads.at.len();
        let road = |id: Id| (id as usize) < n;
        let (mut from, mut to) = (1, trail.len() - 1);
        // Whether they leave their start, and come to their goal, by the road.
        from -= usize::from(!road(trail[1]));
        to -= usize::from(road(trail[to - 1]));
        let trail = &trail[from..=to];
        let at = |id: Id| match known.cell(id) {
            Some(c) => middle(known.side, c),
            None if road(id) => roads.at[id as usize],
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
            let far = self.ask(gait, |land, sim| {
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
                _ if open => Ribbon::Native,
                Some(last) => nav.ribbon(way[last].at, at),
                None => Ribbon::Graded,
            };
            (crate::RoutePoint { at, level: GROUND }, ribbon)
        })
    }

    /// What keeps someone from standing at a place, for the player.
    pub(super) fn bars(&mut self, gait: &Gait, p: DVec2) -> Result<Option<&'static str>, String> {
        let bar = self.ask(gait, |land, sim| land.land_bars(sim, p))?;
        Ok(bar.map(|bar| match bar {
            Bar::Edge => "The land ends here",
            Bar::Water => "There is water here",
            Bar::Steep => "It is too steep here",
            Bar::Built => "Something stands in the way here",
        }))
    }
}
