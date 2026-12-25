//! Grow the road network that connects every entrance.
#[cfg(test)]
use super::FEEDER_CHECKS;
use super::graph::{Link, Visibility, nearest, project};
use super::{DOOR_LANDING, ROAD_RADIUS, Road, SETBACK};
use crate::World;
use crate::basis::{EPS, GROUND};
use crate::spatial::Bounds;
use glam::DVec2;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
};
// Use the landings as point targets. Through-links are added only in
// the traversal network, never as projection targets for a new path.
fn portals(world: &World, level: &str) -> Vec<[DVec2; 2]> {
    let mut ends = Vec::new();
    if level == GROUND {
        if let Some(t) = world.terrace {
            ends.extend(t.landings());
        }
        for id in world.spans.keys() {
            let links = world.spans.links(id);
            ends.extend(links.ground);
            ends.extend(links.stairs.map(|[_, bottom]| bottom));
            ends.extend(links.grades().map(|[bank, _]| bank));
        }
    } else {
        let links = world.spans.links(level);
        ends.extend(links.upper);
        ends.extend(links.stairs.map(|[top, _]| top));
        ends.extend(links.grades().map(|[_, deck]| deck));
    }
    ends.into_iter().map(|p| [p, p]).collect()
}

pub(crate) fn connect<'a>(world: &'a World, generated: &[Road]) -> BTreeMap<&'a str, Option<Road>> {
    connect_where(world, generated, |_| true)
}

pub(crate) fn connect_where<'a>(
    world: &'a World,
    generated: &[Road],
    affected: impl Fn(&str) -> bool,
) -> BTreeMap<&'a str, Option<Road>> {
    connect_with_landing(world, generated, affected, 0.)
}

/// The body must be clear of the last riser before a turn.
pub(crate) fn connect_with_landing<'a>(
    world: &'a World,
    generated: &[Road],
    affected: impl Fn(&str) -> bool,
    straight: f64,
) -> BTreeMap<&'a str, Option<Road>> {
    let mut paths = BTreeMap::new();
    for level in world.approach_levels() {
        let portals = portals(world, level);
        let roads: Vec<_> = world
            .roads
            .values()
            .chain(generated)
            .filter(|road| road.level() == level)
            .map(|r| &r[..])
            .chain(portals.iter().map(|p| p.as_slice()))
            .collect();
        let graph = Visibility::new(world, SETBACK, 0., level);
        let route = graph.router(&roads);
        paths.extend(
            world
                .sites
                .iter()
                .filter(|(_, site)| site.owner() == level)
                .filter_map(|(id, site)| {
                    let (door, start) = site.entrance()?;
                    if !affected(id) {
                        return None;
                    }
                    let landing = door + (start - door).normalize() * straight;
                    let extend = straight > door.distance(start);
                    let path = if site.disconnected || (extend && graph.blocked(start, landing)) {
                        None
                    } else {
                        let start = if extend { landing } else { start };
                        route(start).map(|(_, mut points)| {
                            // A diagonal last turn can clip the outer tip of an open
                            // door. Reserve a straight approach for its swing, but
                            // never cut a corner through a neighbour or double back
                            // past a closer road. The plan stays put as the leaf moves.
                            if let Some(&next) = points.get(1) {
                                let forward = (start - door).normalize();
                                let landing = door + forward * DOOR_LANDING;
                                if straight < DOOR_LANDING
                                    && forward.perp_dot(next - start).abs() > 1e-8
                                    && forward.dot(next - landing) >= 0.
                                    && !graph.blocked(start, landing)
                                    && !graph.blocked(landing, next)
                                {
                                    points[0] = landing;
                                }
                            }
                            points.insert(0, door);
                            world.polyline(level, points)
                        })
                    };
                    Some((id.as_str(), path))
                }),
        );
    }
    paths
}

// For small plans, grow a tree by the shortest visible connection to any
// point on the existing network. Pinned roads are immutable seeds. Without
// them, the first usable entrance in ID order seeds a point, not a road.
pub(crate) fn generate(world: &World) -> Vec<Road> {
    if !world.auto_roads {
        return Vec::new();
    }
    world
        .approach_levels()
        .flat_map(|level| {
            generate_on(world, level)
                .into_iter()
                .map(move |points| world.polyline(level, points))
        })
        .collect()
}

// A witness along a single stroke, not a shortest-path search. Walk
// to this offset, then follow earlier branches to the same landing.
#[derive(Clone, Copy)]
struct Feeder {
    offset: f64,
    onward: f64,
}

impl Feeder {
    fn walk(self, from: f64) -> f64 {
        (from - self.offset).abs() + self.onward
    }
}

fn along(road: &[DVec2], point: DVec2) -> impl Iterator<Item = (Link, f64)> {
    road.windows(2).scan(0., move |prefix, pair| {
        let p = project(point, pair);
        let at = *prefix + pair[0].distance(p.next);
        *prefix += pair[0].distance(pair[1]);
        Some((p, at))
    })
}

fn contact(road: &[DVec2], point: DVec2) -> Option<f64> {
    along(road, point).find_map(|(p, at)| (p.distance <= EPS).then_some(at))
}

// Classify each earlier stroke once per landing, after any shortening.
// Authored roads must touch the landing; a generated branch can end
// on an earlier feeder. Don't chase arbitrary chains of pinned roads.
fn mark_feeders(
    landing: DVec2,
    roads: &[&[DVec2]],
    authored: usize,
    linked: &mut Vec<Option<Feeder>>,
) {
    for &road in &roads[linked.len()..] {
        #[cfg(test)]
        FEEDER_CHECKS.set(FEEDER_CHECKS.get() + 1);
        let direct = contact(road, landing).map(|offset| Feeder { offset, onward: 0. });
        let feeder = direct.or_else(|| {
            if linked.len() < authored {
                return None;
            }
            let end = *road.last().unwrap();
            let onward = roads
                .iter()
                .zip(linked.iter())
                .find_map(|(&parent, &feed)| Some(feed?.walk(contact(parent, end)?)))?;
            let offset = road.windows(2).map(|p| p[0].distance(p[1])).sum();
            Some(Feeder { offset, onward })
        });
        linked.push(feeder);
    }
}

// Only claim coverage we can prove in one pass: a chain of straight
// rim strokes already built outwards from the landing.
fn paved(mut from: DVec2, to: DVec2, earlier: &[&[DVec2]]) -> bool {
    if from.y != to.y {
        return false;
    }
    for p in earlier.iter().flat_map(|r| r.windows(2)) {
        if p[0].y == from.y && p[1].y == from.y && Bounds::segment(p[0], p[1]).contains(from) {
            if Bounds::segment(p[0], p[1]).contains(to) {
                return true;
            }
            from.x = if from.x < to.x {
                p[0].x.max(p[1].x)
            } else {
                p[0].x.min(p[1].x)
            };
        }
    }
    false
}

// The ends stay connected. A segment leaving one end cannot meet
// the interior again unless it runs back along the missing stretch.
// Check *segments*, not roads: even the chosen feeder can return.
pub(super) fn risks_junction(a: DVec2, b: DVec2, p: &[DVec2]) -> bool {
    if !Bounds::segment(a, b)
        .expanded(EPS)
        .overlaps(Bounds::segment(p[0], p[1]))
    {
        return false;
    }
    for (end, other) in [(a, b), (b, a)] {
        if let Some(i) = p.iter().position(|&q| q == end) {
            let u = other - end;
            let v = p[1 - i] - end;
            return u.dot(v) > 0. && u.perp_dot(v).abs() <= EPS * u.length().max(v.length());
        }
    }
    true
}

// connect() chooses the nearest visible projection when it can.
// Even with every junction intact a door can switch roads. Decline
// detours and only allow movement along the same changed retry.
fn same_approaches(
    world: &World,
    level: &str,
    old: &[&[DVec2]],
    new: &[&[DVec2]],
    allowances: &[(usize, f64)],
) -> bool {
    let graph = Visibility::new(world, SETBACK, 0., level);
    world
        .sites
        .values()
        .filter(|s| !s.disconnected && s.owner() == level)
        .filter_map(|s| s.entrance())
        .all(|(_, start)| {
            let a = nearest(start, old).unwrap();
            let b = nearest(start, new).unwrap();
            if graph.blocked(start, a.next) || graph.blocked(start, b.next) {
                return false;
            }
            a.next == b.next
                || allowances.iter().any(|&(i, budget)| {
                    let (Some(before), Some(after)) =
                        (contact(old[i], a.next), contact(new[i], b.next))
                    else {
                        return false;
                    };
                    // Charge the shift along the retry and any longer approach.
                    // Extending the straight doorstep can only shorten the diagonal.
                    (before - after).abs() + b.distance - a.distance + (DOOR_LANDING - SETBACK)
                        <= budget
                })
        })
}

// Decide all full roads first: shortening a winning retry must not
// change any later auction. Then substitute in build order, so only
// earlier, already final strokes can serve as feeders.
pub(super) struct Retry {
    pub(super) index: usize,
    pub(super) portal: usize,
    pub(super) points: [DVec2; 2],
}

pub(super) fn shorten_retries(
    world: &World,
    level: &str,
    pinned: &[&[DVec2]],
    authored: usize,
    generated: &mut [Vec<DVec2>],
    retries: &mut [Retry],
    legal: impl Fn(DVec2, DVec2) -> bool,
) {
    if retries.is_empty() {
        return;
    }
    let old: Vec<_> = pinned[..authored]
        .iter()
        .copied()
        .chain(generated.iter().map(Vec::as_slice))
        .chain(pinned[authored..].iter().copied())
        .collect();
    let mut roads = old.clone();
    let mut feeders = BTreeMap::new();
    let mut allowances = Vec::new();
    // Same-level through-links also take junctions in their interiors.
    // Grades and flights meet this level only at a pinned portal.
    let crossings: Vec<_> = if level == GROUND {
        world
            .terrace
            .iter()
            .map(|t| t.landings())
            .chain(world.spans.keys().map(|id| world.spans.links(id).ground))
            .collect()
    } else {
        vec![world.spans.links(level).upper]
    };
    for retry in retries.iter_mut() {
        let index = authored + retry.index;
        let [start, landing] = retry.points;
        let linked = feeders.entry(retry.portal).or_default();
        mark_feeders(landing, &roads[..index], authored, linked);
        let direct = start.distance(landing);
        let mut price = direct;
        let mut end = landing;
        let mut onward = 0.;
        for (&road, &feed) in roads.iter().zip(linked.iter()) {
            let Some(feed) = feed else { continue };
            for (p, at) in along(road, start) {
                // join + onward - direct <= direct - join.
                if p.distance < price
                    && feed.walk(at) <= 2. * (direct - p.distance)
                    && legal(start, p.next)
                {
                    price = p.distance;
                    end = p.next;
                    onward = feed.walk(at);
                }
            }
        }
        if price == direct {
            continue;
        }
        // A straight join keeps the prefix. Otherwise the entire old
        // segment goes away. Protect even later roads and portal points.
        let cut = if start.y == landing.y
            && end.y == start.y
            && Bounds::segment(start, landing).contains(end)
        {
            end
        } else {
            start
        };
        if !paved(landing, cut, &roads[..index])
            && (roads
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != index)
                .flat_map(|(_, r)| r.windows(2))
                .any(|p| risks_junction(cut, landing, p))
                || crossings.iter().any(|p| risks_junction(cut, landing, p)))
        {
            continue;
        }
        // A simple path replaces this stretch at most once. Split
        // the unused walking budget between its two possible doors.
        allowances.push((index, direct - price - onward / 2.));
        retry.points[1] = end;
        roads[index] = &retry.points;
    }
    if !allowances.is_empty() && same_approaches(world, level, &old, &roads, &allowances) {
        for retry in retries {
            generated[retry.index][1] = retry.points[1];
        }
    }
}

pub(super) fn generate_on(world: &World, level: &str) -> Vec<Vec<DVec2>> {
    let mut generated = Vec::new();
    let graph = Visibility::new(world, ROAD_RADIUS, 0.45, level);
    let mut anchors: Vec<DVec2> = Vec::new();
    for site in world
        .sites
        .values()
        .filter(|s| s.door.is_some() && !s.disconnected && s.owner() == level)
    {
        // Shorten the doorstep in tight lanes. Two facing doors can otherwise
        // request exactly the same seed point and produce no road at all.
        if let Some(p) = [2.25, 1.5, ROAD_RADIUS]
            .into_iter()
            .filter_map(|margin| site.door_on(site.padded(margin)))
            .find(|&p| !graph.blocked(p, p) && anchors.iter().all(|a| a.distance(p) >= 0.01))
        {
            anchors.push(p);
        }
    }
    if anchors.is_empty() {
        return generated;
    }
    let portals = portals(world, level);
    let seed = (world.roads.is_empty() && portals.is_empty()).then(|| [anchors.remove(0); 2]);
    let pinned: Vec<&[DVec2]> = world
        .roads
        .values()
        .filter(|road| road.level() == level)
        .map(|r| &r[..])
        .chain(seed.as_ref().map(|p| p.as_slice()))
        .chain(portals.iter().map(|p| p.as_slice()))
        .collect();
    let authored = pinned.len() - portals.len() - usize::from(seed.is_some());

    // A bound cannot become cheaper when solved. Site order alone
    // would break ties correctly; putting unpriced bounds first keeps
    // the old eager solves at equal cost. Nonnegative distances sort
    // by their bits, as in Network.
    let mut pending: BinaryHeap<_> = anchors
        .iter()
        .enumerate()
        .map(|(i, &p)| Reverse((nearest(p, &pinned).unwrap().distance.to_bits(), false, i)))
        .collect();
    enum Connection {
        Primary(Vec<DVec2>),
        Retry { portal: usize, rejected: f64 },
    }
    let mut paths: Vec<Option<Connection>> = (0..anchors.len()).map(|_| None).collect();

    let mut retries = Vec::new();
    let legal =
        |start, end| !graph.blocked(start, end) && world.rim_conflict(&[start, end]).is_none();

    'build: while !pending.is_empty() {
        let roads: Vec<_> = pinned[..authored]
            .iter()
            .copied()
            .chain(generated.iter().map(Vec::as_slice))
            .chain(pinned[authored..].iter().copied())
            .collect();
        // Keep the reverse search and its local-work budget until a road
        // is actually added. Each start can be priced once and retried once.
        let route = graph.router(&roads);
        let road = loop {
            let Some(Reverse((bits, _, i))) = pending.pop() else {
                break 'build;
            };
            let cost = f64::from_bits(bits);
            if !cost.is_finite() {
                break 'build;
            }
            let start = anchors[i];
            let Some(connection) = paths[i].take() else {
                if let Some((price, path)) = route(start) {
                    paths[i] = Some(Connection::Primary(path));
                    pending.push(Reverse((price.to_bits(), true, i)));
                } else {
                    // A later road may make this start reachable.
                    pending.push(Reverse((f64::INFINITY.to_bits(), false, i)));
                }
                continue;
            };
            if cost < 0.01 {
                continue;
            }
            let road = match connection {
                Connection::Primary(path) => round_bends(world, level, path),
                Connection::Retry { portal, .. } => {
                    // Price the full route to the landing until it wins.
                    // Promoting a short join sooner can divert a different
                    // house away from its only connection to another landing.
                    let points = [start, portals[portal][0]];
                    retries.push(Retry {
                        index: generated.len(),
                        portal,
                        points,
                    });
                    break points.to_vec();
                }
            };
            if world.rim_conflict(&road).is_none() {
                break road;
            }
            // Keep the nearest legal portal at its original site position.
            let alternative = portals
                .iter()
                .enumerate()
                .filter(|(_, p)| legal(start, p[0]))
                .min_by(|(_, p), (_, q)| start.distance(p[0]).total_cmp(&start.distance(q[0])));
            if let Some((portal, &[landing, _])) = alternative {
                let price = start.distance(landing);
                paths[i] = Some(Connection::Retry {
                    portal,
                    rejected: cost,
                });
                pending.push(Reverse((price.to_bits(), true, i)));
            }
        };
        drop(route); // Release the borrow of generated before appending.

        // Update the remaining lower bounds and heapify in linear time.
        let mut keys = pending.into_vec();
        for Reverse((bits, priced, i)) in &mut keys {
            let distance = nearest(anchors[*i], &[&road]).unwrap().distance;
            let price = f64::from_bits(*bits);
            let cutoff = match paths[*i] {
                Some(Connection::Retry { rejected, .. }) => price.min(rejected),
                _ => price,
            };
            if distance <= cutoff {
                // A tie can beat a portal, so reconsider the primary.
                *bits = distance.to_bits();
                *priced = false;
                paths[*i] = None;
            }
        }
        pending = BinaryHeap::from(keys);
        generated.push(road);
    }
    shorten_retries(
        world,
        level,
        &pinned,
        authored,
        &mut generated,
        &mut retries,
        legal,
    );
    generated
}

// Sample the same quadratic for the mesh, preview and traversal.
// Retain the safe angular route if rounding would violate a setback.
pub(super) fn round_bends(world: &World, level: &str, points: Vec<DVec2>) -> Vec<DVec2> {
    if points.len() <= 2 {
        return points;
    }
    let mut rounded = vec![points[0]];
    for tri in points.windows(3) {
        let pivot = tri[1];
        let trim = |p: DVec2| pivot.lerp(p, (1.5 / pivot.distance(p)).min(0.4));
        let (a, b) = (trim(tri[0]), trim(tri[2]));
        for i in 0..=6 {
            let t = i as f64 / 6.;
            rounded.push(a.lerp(pivot, t).lerp(pivot.lerp(b, t), t));
        }
    }
    rounded.push(*points.last().unwrap());
    if world
        .sites
        .values()
        .any(|s| s.obstacle_on(level) && s.blocks(&rounded))
        || world.terrace.is_some_and(|t| t.blocks_road(&rounded))
        || world.spans.values().any(|s| s.blocks_road(&rounded))
        || world
            .grading()
            .is_some_and(|(plan, bench)| plan.blocks_road(&rounded, bench))
    {
        points
    } else {
        rounded
    }
}
