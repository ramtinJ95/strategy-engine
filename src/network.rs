//! Route on the actual road centre lines. Pavement overlap alone does not
//! authorize a shortcut. Split segments only for the duration of a query.
use crate::Snapshot;
use glam::DVec2;
use std::{cmp::Reverse, collections::BinaryHeap};

const EPS: f64 = 1e-8;

struct Segment {
    a: DVec2,
    b: DVec2,
    // Node IDs, including both endpoints. Coincident nodes on the same
    // segment are joined just like any other pair of adjacent cuts.
    cuts: Vec<usize>,
}

impl Segment {
    fn insert_if_on(&mut self, node: usize, p: DVec2) {
        let v = self.b - self.a;
        let t = (p - self.a).dot(v) / v.length_squared();
        if (self.a + v * t.clamp(0., 1.)).distance(p) <= EPS {
            self.cuts.push(node);
        }
    }

    fn intersect(&mut self, other: &mut Self, nodes: &mut Vec<DVec2>) {
        // Endpoint contacts also cover T junctions, reversed and overlapping
        // collinear roads, and neighbouring samples on the same bend.
        for i in 0..2 {
            let (a, b) = (self.cuts[i], other.cuts[i]);
            self.insert_if_on(b, nodes[b]);
            other.insert_if_on(a, nodes[a]);
        }
        let u = self.b - self.a;
        let v = other.b - other.a;
        let d = u.perp_dot(v);
        if d == 0. {
            return;
        }
        let offset = other.a - self.a;
        let t = offset.perp_dot(v) / d;
        let s = offset.perp_dot(u) / d;
        if t > 0. && t < 1. && s > 0. && s < 1. {
            let point = self.a + u * t;
            if point.distance(other.a + v * s) <= EPS {
                self.cuts.push(nodes.len());
                other.cuts.push(nodes.len());
                nodes.push(point);
            }
        }
    }
}

impl Snapshot<'_> {
    pub(crate) fn path(&self, id: &str) -> Result<&[DVec2], String> {
        self.paths
            .get(id)
            .and_then(|p| p.as_deref())
            .ok_or_else(|| format!("no connected path for {id}"))
    }

    pub(crate) fn between(&self, from: &str, to: &str) -> Result<Vec<DVec2>, String> {
        if from == to {
            return Err("choose two different buildings".into());
        }
        // Opting out the destination can also leave the origin with no
        // generated road. Name the edit that broke the pair first.
        for id in [from, to] {
            if self.world.sites.get(id).is_some_and(|s| s.disconnected) {
                return Err(format!("{id} disconnected from roads"));
            }
        }
        let start = self.path(from)?;
        let end = self.path(to)?;
        let mut nodes = vec![*start.last().unwrap(), *end.last().unwrap()];
        let mut segments = Vec::new();
        for pair in self
            .roads()
            .map(Vec::as_slice)
            .chain(self.stair_link.as_ref().map(|p| p.as_slice()))
            .flat_map(|road| road.windows(2))
        {
            if pair[0] == pair[1] {
                continue;
            }
            // Pairwise splits are for small editor scenes. Bound both the
            // work and the memory of adversarial criss-cross layouts.
            if segments.len() == 1024 {
                return Err("between supports at most 1024 road segments".into());
            }
            let mut segment = Segment {
                a: pair[0],
                b: pair[1],
                cuts: vec![nodes.len(), nodes.len() + 1],
            };
            nodes.extend_from_slice(pair);
            segment.insert_if_on(0, nodes[0]);
            segment.insert_if_on(1, nodes[1]);
            for previous in &mut segments {
                segment.intersect(previous, &mut nodes);
            }
            segments.push(segment);
        }
        let mut edges = vec![Vec::new(); nodes.len()];
        for mut segment in segments {
            segment.cuts.sort_by(|&a, &b| {
                nodes[a]
                    .distance_squared(segment.a)
                    .total_cmp(&nodes[b].distance_squared(segment.a))
            });
            for pair in segment.cuts.windows(2) {
                edges[pair[0]].push(pair[1]);
                edges[pair[1]].push(pair[0]);
            }
        }
        let road = shortest(&nodes, &edges)
            .ok_or_else(|| format!("no road connection from {from} to {to}"))?;
        let mut route = start.to_vec();
        route.extend(road);
        route.extend(end.iter().rev());
        route.dedup_by(|a, b| a.distance(*b) <= EPS);
        Ok(route)
    }
}

// Dijkstra from node 0 to 1. Distances are finite and nonnegative, so
// their bit patterns sort numerically. Node ID breaks equal-cost ties.
fn shortest(nodes: &[DVec2], edges: &[Vec<usize>]) -> Option<Vec<DVec2>> {
    let mut cost = vec![f64::INFINITY; nodes.len()];
    let mut parent = vec![0; nodes.len()];
    let mut queue = BinaryHeap::from([Reverse((0_u64, 0_usize))]);
    cost[0] = 0.;
    while let Some(Reverse((bits, i))) = queue.pop() {
        if i == 1 {
            let mut path = vec![nodes[i]];
            let mut cursor = i;
            while cursor != 0 {
                cursor = parent[cursor];
                path.push(nodes[cursor]);
            }
            path.reverse();
            return Some(path);
        }
        if f64::from_bits(bits) > cost[i] {
            continue;
        }
        for &j in &edges[i] {
            let candidate = cost[i] + nodes[i].distance(nodes[j]);
            if candidate < cost[j] {
                cost[j] = candidate;
                parent[j] = i;
                queue.push(Reverse((candidate.to_bits(), j)));
            }
        }
    }
    None
}
