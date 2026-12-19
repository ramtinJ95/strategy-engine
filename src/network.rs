//! Route on the actual road centre lines. Pavement overlap alone does not
//! authorize a shortcut. Share junctions across queries on one snapshot.
use crate::spatial::{Bounds, Index};
use crate::{Level, Snapshot};
use glam::DVec2;
use std::{cmp::Reverse, collections::BinaryHeap};

const EPS: f64 = 1e-8;

#[derive(Debug)]
struct Segment {
    level: Level,
    a: DVec2,
    b: DVec2,
    // Node IDs, including both endpoints. Coincident nodes on the same
    // segment are joined just like any other pair of adjacent cuts.
    cuts: Vec<usize>,
}

impl Segment {
    fn contains(&self, p: DVec2) -> bool {
        let v = self.b - self.a;
        let t = (p - self.a).dot(v) / v.length_squared();
        (self.a + v * t.clamp(0., 1.)).distance(p) <= EPS
    }

    fn insert_if_on(&mut self, node: usize, p: DVec2) {
        if self.contains(p) {
            self.cuts.push(node);
        }
    }

    fn intersect(&mut self, other: &mut Self, nodes: &mut Vec<DVec2>) {
        if self.level != other.level {
            return;
        }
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
        let graph = self
            .network
            .get_or_init(|| Network::build(self))
            .as_ref()
            .map_err(Clone::clone)?;
        let endpoint = |path: &[DVec2]| {
            let p = *path.last().unwrap();
            let (_, part) = self.world.surface_at(p, None)?;
            Ok::<_, String>((p, Level::from_part(part)))
        };
        let road = graph
            .shortest(endpoint(start)?, endpoint(end)?)
            .ok_or_else(|| format!("no road connection from {from} to {to}"))?;
        let mut route = start.to_vec();
        route.extend(road);
        route.extend(end.iter().rev());
        route.dedup_by(|a, b| a.distance(*b) <= EPS);
        Ok(route)
    }
}

// Shared by every query on this immutable layout (including all crew
// forecasts). Keep the two query-specific path projections out of the
// graph: unrelated doorsteps must not add waypoints or change tie breaks.
#[derive(Debug)]
pub(crate) struct Network {
    nodes: Vec<DVec2>,
    edges: Vec<Vec<usize>>,
    segments: Vec<Segment>,
    index: Index,
}

impl Network {
    fn build(map: &Snapshot<'_>) -> Result<Self, String> {
        let mut segments = Vec::<Segment>::new();
        let pairs: Vec<_> = map
            .roads()
            .map(Vec::as_slice)
            .chain(map.stair_link.as_ref().map(|p| p.as_slice()))
            .chain(
                map.crossing
                    .iter()
                    .flat_map(|c| [c.ground.as_slice(), c.ridge.as_slice()]),
            )
            .flat_map(|road| road.windows(2))
            .filter(|p| p[0] != p[1])
            .collect();
        let boxes: Vec<_> = pairs.iter().map(|p| Bounds::segment(p[0], p[1])).collect();
        let index = Index::new(&boxes);
        let mut nodes = Vec::new();
        let mut candidates = Vec::new();
        let mut overlaps = 0;
        for (i, p) in pairs.into_iter().enumerate() {
            let mut segment = Segment {
                // Approaches and link ends are outside the overlap.
                level: match map.world.ridge {
                    Some(r) => r.resolve(p[0], None)?,
                    None => Level::Ground,
                },
                a: p[0],
                b: p[1],
                cuts: vec![nodes.len(), nodes.len() + 1],
            };
            nodes.extend_from_slice(p);
            let area = boxes[i].padded();
            candidates.clear();
            // The old 1024-segment limit penalized long, sparse roads.
            // Instead bound actual intersection work in dense layouts.
            for j in index.candidates(area) {
                if j < i && area.overlaps(boxes[j]) {
                    overlaps += 1;
                    if overlaps > 1_000_000 {
                        return Err(
                            "road graph exceeds one million overlapping segment pairs".into()
                        );
                    }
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
                    .distance_squared(segment.a)
                    .total_cmp(&nodes[b].distance_squared(segment.a))
            });
            for pair in segment.cuts.windows(2) {
                edges[pair[0]].push(pair[1]);
                edges[pair[1]].push(pair[0]);
            }
        }
        Ok(Self {
            nodes,
            edges,
            segments,
            index,
        })
    }

    // A projection attaches to the adjacent cuts on each segment it
    // touches, including collinear overlaps and T junctions.
    fn attach(&self, p: DVec2, level: Level) -> Vec<(usize, usize)> {
        self.index
            .candidates(Bounds::segment(p, p).padded())
            .filter_map(|id| {
                let s = &self.segments[id];
                if s.level != level || !s.contains(p) {
                    return None;
                }
                let d = p.distance_squared(s.a);
                let at = s
                    .cuts
                    .partition_point(|&i| self.nodes[i].distance_squared(s.a) < d);
                Some((id, at))
            })
            .collect()
    }

    fn shortest(
        &self,
        (start, from): (DVec2, Level),
        (end, to): (DVec2, Level),
    ) -> Option<Vec<DVec2>> {
        let origins = self.attach(start, from);
        let ends = self.attach(end, to);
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
            cost[i] = self.nodes[i].distance(start);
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
                let total = d + self.nodes[i].distance(end);
                if total < best {
                    best = total;
                    last = Some(i);
                }
            }
            for &j in &self.edges[i] {
                let candidate = d + self.nodes[i].distance(self.nodes[j]);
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
    assert!(near.iter().all(|p| (-10.0..=-3.).contains(&p.x)));
    let far = snapshot.between("c", "a").unwrap();
    assert!(far.len() > 2048);
    assert_eq!(before, serde_json::to_value(&snapshot).unwrap());
    assert!(snapshot.network.get().unwrap().is_ok());
}
