//! Shortest lines round obstacles and the nearest point on a road.
use crate::World;
use crate::basis::{GROUND, segment_project};
use crate::spatial::{Bounds, Index, Rect};
use glam::DVec2;
use std::cell::{Cell, OnceCell};
pub(super) struct Link {
    pub(super) distance: f64,
    pub(super) next: DVec2,
    // None marks the last leg onto a road.
    corner: Option<usize>,
}

// Share one visibility graph across every start for this set of targets.
// Extra corner space lets wider roads turn without clipping a footprint.
pub(super) struct Visibility {
    index: Index,
    pub(super) bounds: Vec<Rect>,
    pub(super) corners: Vec<DVec2>,
}

/// A deck's footprint padded by a clearance, along the deck, so a diagonal
/// one blocks only the ground it covers.
fn slab(deck: &crate::terrain::Deck, pad: f64) -> Rect {
    Rect::strip(deck.a, deck.b, deck.half).expanded(pad)
}

impl Visibility {
    pub(super) fn new(world: &World, clearance: f64, extra: f64, level: &str) -> Self {
        let obstacles = world.sites.values().filter(|s| s.obstacle_on(level));
        let mut bounds: Vec<_> = obstacles.clone().map(|s| s.padded(clearance)).collect();
        let mut corners: Vec<_> = obstacles
            .flat_map(|s| s.padded(clearance + extra).corners())
            .collect();
        if let Some(t) = world.terrace {
            bounds.extend(t.blocked(clearance).map(Rect::from));
            let [_, _, right, left] = t.blocked(clearance + extra)[1].corners();
            corners.extend([left, right]);
        }
        for (id, r) in world.spans.iter() {
            if level == GROUND {
                bounds.extend(r.ground_barriers(clearance).map(Rect::from));
            } else if level == id {
                bounds.extend(r.bounds().rim(clearance).map(Rect::from));
            } else {
                continue;
            }
            if let Some(f) = r.flight() {
                let [_, _, right, left] = f.bounds(clearance + extra).corners();
                corners.extend([left, right]);
            }
            let b = r.extent();
            corners.extend(
                Bounds {
                    min: b.min - clearance - extra,
                    max: b.max + clearance + extra,
                }
                .corners(),
            );
        }
        // A door approach keeps off decks: it meets a road where the road
        // is on the ground, never on a deck's side or under it.
        let decks = world
            .relief
            .as_ref()
            .map(|f| &f.decks)
            .or(world.streamed_decks.as_ref())
            .into_iter()
            .flat_map(|ds| ds.iter());
        for deck in decks.filter(|_| level == GROUND) {
            bounds.push(slab(deck, clearance));
            corners.extend(slab(deck, clearance + extra).corners());
        }
        if let Some((plan, bench)) = world.grading() {
            bounds.extend(plan.ungraded(bench, clearance).into_iter().map(Rect::from));
            corners.extend(
                plan.ungraded(bench, clearance + extra)
                    .iter()
                    .flat_map(Bounds::corners),
            );
        }
        Self {
            index: Index::new(&bounds.iter().map(|b| b.bounds()).collect::<Vec<_>>()),
            bounds,
            corners,
        }
    }

    pub(super) fn blocked(&self, a: DVec2, b: DVec2) -> bool {
        self.index
            .candidates(Bounds::segment(a, b))
            .any(|i| self.bounds[i].cuts(a, b))
    }

    pub(super) fn router(&self, roads: &[&[DVec2]]) -> impl Fn(DVec2) -> Option<(f64, Vec<DVec2>)> {
        // A full reverse search serves every entrance for this exact road
        // set. A different set needs a fresh cache, even on failure.
        let full = OnceCell::new();
        let budget = Cell::new(self.corners.len().saturating_pow(2));
        move |start| {
            let near = nearest(start, roads)?;
            if !self.blocked(start, near.next) {
                let mut path = vec![start];
                if near.next != start {
                    path.push(near.next);
                }
                return Some((near.distance, path));
            }
            // Every corner on a path of length <= radius lies within that
            // distance of the start. Double until proven optimal or exhaustive.
            // Keep original corner order for deterministic equal-length detours.
            let mut radius = (near.distance * 1.5).max(4.);
            loop {
                let mut corners: Vec<_> = self
                    .corners
                    .iter()
                    .copied()
                    .filter(|p| p.distance_squared(start) <= radius * radius)
                    .collect();
                if full.get().is_some() || corners.len() == self.corners.len() {
                    return self.detour(start, roads, &self.corners, &full);
                }
                // A reachable endpoint has to be in the same disc. Even
                // without obstacles, reaching a corner and then the closest
                // road must fit the budget too. These are lower bounds only.
                let local: Vec<_> = roads
                    .iter()
                    .flat_map(|r| r.windows(2))
                    .filter(|pair| project(start, pair).distance <= radius)
                    .collect();
                corners.retain(|p| {
                    nearest(*p, &local)
                        .is_some_and(|next| p.distance(start) + next.distance <= radius)
                });
                // Cap cumulative local corner pairs at one full search.
                // An absolute cutoff penalizes isolated detours in large towns.
                let remaining = budget.get().saturating_sub(corners.len().saturating_pow(2));
                budget.set(remaining);
                if remaining == 0 {
                    return self.detour(start, roads, &self.corners, &full);
                }
                let result = self.detour(start, &local, &corners, &OnceCell::new());
                if result.as_ref().is_some_and(|(d, _)| *d < radius - 1e-8) {
                    return result;
                }
                radius *= 2.;
            }
        }
    }

    pub(super) fn detour(
        &self,
        start: DVec2,
        roads: &[&[DVec2]],
        corners: &[DVec2],
        cache: &OnceCell<Vec<Option<Link>>>,
    ) -> Option<(f64, Vec<DVec2>)> {
        let improve = |best: &mut Option<Link>, from: DVec2, candidate: Link| {
            if best
                .as_ref()
                .is_none_or(|old| candidate.distance < old.distance)
                && !self.blocked(from, candidate.next)
            {
                *best = Some(candidate);
            }
        };
        let direct = |p| {
            let mut best = None;
            for candidate in projections(p, roads) {
                improve(&mut best, p, candidate);
            }
            best
        };
        let via = |from: DVec2, i: usize, remaining: f64| Link {
            distance: from.distance(corners[i]) + remaining,
            next: corners[i],
            corner: Some(i),
        };
        // Multi-source Dijkstra from the roads back to every corner.
        let links = cache.get_or_init(|| {
            let mut links: Vec<_> = corners.iter().copied().map(direct).collect();
            let mut settled = vec![false; corners.len()];
            let mut queue = std::collections::BinaryHeap::new();
            for (i, link) in links.iter().enumerate() {
                if let Some(link) = link {
                    queue.push(std::cmp::Reverse((link.distance.to_bits(), i)));
                }
            }
            while let Some(std::cmp::Reverse((bits, i))) = queue.pop() {
                if settled[i] {
                    continue;
                }
                let distance = f64::from_bits(bits);
                settled[i] = true;
                for (j, &point) in corners.iter().enumerate() {
                    if !settled[j] {
                        let candidate = via(point, i, distance);
                        if links[j]
                            .as_ref()
                            .is_none_or(|old| candidate.distance < old.distance)
                            && !self.blocked(point, candidate.next)
                        {
                            queue.push(std::cmp::Reverse((candidate.distance.to_bits(), j)));
                            links[j] = Some(candidate);
                        }
                    }
                }
            }
            links
        });
        let mut best = direct(start);
        for (i, link) in links.iter().enumerate() {
            if let Some(link) = link {
                improve(&mut best, start, via(start, i, link.distance));
            }
        }
        let mut path = vec![start];
        let mut link = best.as_ref()?;
        let length = link.distance;
        loop {
            if path.last() != Some(&link.next) {
                path.push(link.next);
            }
            let Some(i) = link.corner else {
                return Some((length, path));
            };
            link = links[i].as_ref().unwrap();
        }
    }
}

pub(super) fn projections(from: DVec2, roads: &[&[DVec2]]) -> impl Iterator<Item = Link> {
    roads
        .iter()
        .flat_map(|r| r.windows(2))
        .map(move |pair| project(from, pair))
}

/// The shortest line between two points round every obstacle, with this
/// clearance and `extra` room at the turns.
pub(crate) fn detour(
    world: &World,
    clearance: f64,
    extra: f64,
    from: DVec2,
    to: DVec2,
) -> Option<Vec<DVec2>> {
    let graph = Visibility::new(world, clearance, extra, GROUND);
    graph.router(&[&[to, to]])(from).map(|(_, line)| line)
}

pub(crate) fn closest(from: DVec2, road: &[DVec2]) -> DVec2 {
    nearest(from, &[road])
        .expect("validated road has at least one segment")
        .next
}

pub(super) fn project(from: DVec2, pair: &[DVec2]) -> Link {
    let next = if pair[0] == pair[1] {
        pair[0]
    } else {
        segment_project(from, pair[0], pair[1])
    };
    Link {
        distance: from.distance(next),
        next,
        corner: None,
    }
}

pub(super) fn nearest(from: DVec2, roads: &[&[DVec2]]) -> Option<Link> {
    projections(from, roads).min_by(|a, b| a.distance.total_cmp(&b.distance))
}
