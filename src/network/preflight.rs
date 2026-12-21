//! Keyed navigation must fit its graph reservation before constructing
//! even the broad phase. Scan borrowed lines instead; the resident builder
//! still uses the index directly for long, sparse roads.
use super::{Bounds, Index, Inputs, Network, Pair, RoutePoint, Segment};
use std::fmt;

const MAX_OVERLAPS: usize = 1_000_000;

#[derive(Debug, PartialEq)]
pub(crate) enum Limit {
    Bytes { measured: usize, limit: usize },
    Overlaps { measured: usize, limit: usize },
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bytes { measured, limit } => write!(
                f,
                "navigation graph requires {measured} bytes; limit {limit}"
            ),
            // Preserve the resident wire diagnostic.
            Self::Overlaps { .. } => {
                f.write_str("road graph exceeds one million overlapping segment pairs")
            }
        }
    }
}

impl std::error::Error for Limit {}

pub(super) fn count_overlap(count: &mut usize) -> Result<(), Limit> {
    *count += 1;
    if *count > MAX_OVERLAPS {
        return Err(Limit::Overlaps {
            measured: *count,
            limit: MAX_OVERLAPS,
        });
    }
    Ok(())
}

#[derive(Default, Debug, PartialEq)]
struct Counts {
    segments: usize,
    overlaps: usize,
    contacts: usize,
    crossings: usize,
}

impl Counts {
    fn nodes(&self) -> usize {
        2 * self.segments + self.crossings
    }

    fn cuts(&self) -> usize {
        2 * self.segments + self.contacts + 2 * self.crossings
    }

    fn arcs(&self) -> usize {
        2 * (self.cuts() - self.segments)
    }

    // Upper bound on cumulative heap requests. Include pairs, boxes, index
    // permutation and candidate IDs. Charge every nested growth (push_id)
    // and up to a full slice of scratch for each stable cut sort.
    fn bytes(&self) -> usize {
        let id = size_of::<usize>();
        self.segments * (size_of::<Pair>() + size_of::<Bounds>() + size_of::<Segment>() + id)
            + Index::build_bytes(self.segments)
            + self.nodes() * (size_of::<RoutePoint>() + size_of::<Vec<usize>>())
            + (5 * self.cuts() + 4 * self.arcs()) * id
    }

    fn check(&self, limit: usize) -> Result<(), Limit> {
        let measured = self.bytes();
        if measured > limit {
            return Err(Limit::Bytes { measured, limit });
        }
        Ok(())
    }
}

fn measure<'a, I: Iterator<Item = Pair<'a>>>(
    pairs: impl Fn() -> I,
    limit: usize,
) -> Result<Counts, Limit> {
    let mut counts = Counts {
        segments: pairs().count(),
        ..Counts::default()
    };
    // Reject even a sparse oversize input on its base charge before the
    // quadratic scan. No pair table, index, error String or graph yet.
    counts.check(limit)?;
    for (i, pair) in pairs().enumerate() {
        let current = Segment::bare(pair);
        let area = Bounds::segment(current.a, current.b).padded();
        for earlier in pairs().take(i) {
            let other = Segment::bare(earlier);
            if !area.overlaps(Bounds::segment(other.a, other.b)) {
                continue;
            }
            count_overlap(&mut counts.overlaps)?;
            counts.contacts += current
                .contacts(&other)
                .into_iter()
                .chain(other.contacts(&current))
                .filter(|&on| on)
                .count();
            counts.crossings += usize::from(current.crossing(&other).is_some());
        }
    }
    counts.check(limit)?;
    Ok(counts)
}

impl<'a> Network<'a> {
    pub(crate) fn build_bounded<'s>(
        input: &'s Inputs,
        intern: impl Fn(&'s str) -> &'a str + Copy,
        limit: usize,
    ) -> Result<Self, Limit> {
        let pairs = || input.pairs(intern);
        let counts = measure(pairs, limit)?;
        let mut lines = Vec::with_capacity(counts.segments);
        lines.extend(pairs());
        Self::from_pairs(lines, counts.nodes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Road,
        network::inputs::scene,
        test_alloc::{ALLOCATIONS, LIVE, PEAK, REQUESTED},
    };
    use glam::DVec2;

    const BUDGET: usize = 4 << 20;

    fn refused(input: &Inputs, limit: usize) -> Limit {
        ALLOCATIONS.set(0);
        let result = Network::build_bounded(input, |id| id, limit);
        let allocations = ALLOCATIONS.get();
        let err = result.unwrap_err();
        assert_eq!(allocations, 0, "{err:?}");
        err
    }

    fn accepted(input: &Inputs) -> (Counts, usize) {
        ALLOCATIONS.set(0);
        let counts = measure(|| input.pairs(|id| id), BUDGET).unwrap();
        assert_eq!(ALLOCATIONS.get(), 0);
        let limit = counts.bytes();
        LIVE.set(0);
        PEAK.set(0);
        REQUESTED.set(0);
        let graph = Network::build_bounded(input, |id| id, limit).unwrap();
        let peak = PEAK.get();
        let requested = REQUESTED.get();
        assert!(peak <= requested, "{peak} > {requested}");
        assert!(requested <= limit, "{requested} > {limit}");
        assert_eq!(graph.segments.len(), counts.segments);
        assert_eq!(graph.nodes.len(), counts.nodes());
        assert_eq!(
            graph.segments.iter().map(|s| s.cuts.len()).sum::<usize>(),
            counts.cuts()
        );
        assert_eq!(
            graph.edges.iter().map(Vec::len).sum::<usize>(),
            counts.arcs()
        );

        let resident = Network::build(input, |id| id).unwrap();
        assert_eq!(graph.edges, resident.edges);
        for (a, b) in graph.nodes.iter().zip(&resident.nodes) {
            assert_eq!(a.level, b.level);
            assert_eq!(
                a.at.to_array().map(f64::to_bits),
                b.at.to_array().map(f64::to_bits)
            );
        }
        for (a, b) in graph.segments.iter().zip(&resident.segments) {
            assert_eq!(a.cuts, b.cuts);
        }
        assert_eq!(
            refused(input, limit - 1),
            Limit::Bytes {
                measured: limit,
                limit: limit - 1
            }
        );
        (counts, requested)
    }

    #[test]
    fn zero_length_terrace_still_has_two_endpoints() {
        // The point lies inside the road box but off its diagonal. One
        // overlap, no joins. Unlike a repeated road point, the link stays.
        let input = Inputs {
            roads: vec![Road::Plain(vec![DVec2::ZERO, DVec2::splat(2.)])],
            terrace: Some([DVec2::new(1., 0.); 2]),
            spans: vec![],
        };
        let (c, requested) = accepted(&input);
        assert_eq!(
            (c.segments, c.overlaps, c.contacts, c.crossings),
            (2, 1, 0, 0)
        );
        assert_eq!((c.nodes(), c.cuts(), c.arcs()), (4, 4, 4));

        // No sort scratch or nested growth for two cuts per segment and
        // one neighbour per node. Do not spend the general growth allowance
        // on a second pair table or on extra cuts per candidate.
        let id = size_of::<usize>();
        let lines = 2 * (size_of::<Pair>() + size_of::<Bounds>() + size_of::<Segment>() + id);
        let nodes = 4 * (size_of::<RoutePoint>() + size_of::<Vec<usize>>());
        let cuts = 2 * 2 * id;
        let adjacency = 4 * 2 * id; // push_id starts each list with two slots.
        let bound = lines + Index::build_bytes(2) + nodes + cuts + adjacency;
        assert!(requested <= bound, "{requested} > {bound}");
    }

    #[test]
    fn readiness_graph() {
        let world = scene(include_str!("../../scenes/readiness.jsonl"));
        let map = world.snapshot();
        let input = Inputs::from(&map);
        let roads = input.roads.iter().map(|r| r.len()).sum::<usize>();
        let doors = map.paths.values().flatten().map(|r| r.len()).sum::<usize>();
        assert_eq!(
            (input.roads.len(), roads, map.paths.len(), doors),
            (16, 45, 225, 675)
        );
        let (c, requested) = accepted(&input);
        assert_eq!(
            (c.segments, c.overlaps, c.contacts, c.crossings),
            (31, 56, 72, 0)
        );
        assert_eq!((c.nodes(), c.cuts(), c.arcs()), (62, 134, 206));
        #[cfg(target_pointer_width = "64")]
        assert_eq!(c.bytes(), 24_552);
        println!(
            "{roads} road + {doors} door points; {c:?}; {} nodes, {} cuts, {} arcs, {requested} bytes requested, {} bound",
            c.nodes(),
            c.cuts(),
            c.arcs(),
            c.bytes()
        );
    }

    fn fan(n: usize) -> Inputs {
        Inputs {
            roads: (0..n)
                .map(|i| {
                    let p = DVec2::new(1., i as f64);
                    Road::Plain(vec![-p, p])
                })
                .collect(),
            terrace: None,
            spans: vec![],
        }
    }

    #[test]
    fn fan_counts_coincident_crossings_individually_before_allocating() {
        let input = fan(280);
        let pairs = 280 * 279 / 2;
        let expected = Counts {
            segments: 280,
            overlaps: pairs,
            contacts: 0,
            crossings: pairs,
        };
        let measured = expected.bytes();
        #[cfg(target_pointer_width = "64")]
        assert_eq!(measured, 10_466_352);
        assert!(measured > BUDGET);
        let err = refused(&input, BUDGET);
        assert_eq!(
            err,
            Limit::Bytes {
                measured,
                limit: BUDGET
            }
        );
        assert_eq!(
            err.to_string(),
            format!("navigation graph requires {measured} bytes; limit 4194304")
        );
        // Retry the same input with the upper bound as the allowance.
        let graph = Network::build_bounded(&input, |id| id, measured).unwrap();
        assert_eq!(graph.nodes.len(), expected.nodes());
        let (small, _) = accepted(&fan(120));
        assert_eq!(small.crossings, 7140);
    }

    #[test]
    fn sparse_base_charge_and_overlap_ceiling_precede_graph_storage() {
        let empty = fan(0);
        let graph = Network::build_bounded(&empty, |id| id, 0).unwrap();
        assert!(graph.nodes.is_empty());
        let (one, _) = accepted(&fan(1));
        assert_eq!(one.arcs(), 2);
        // Even when the full scan would hit the pair ceiling first.
        let dense = fan(1415);
        let base = Counts {
            segments: 1415,
            ..Counts::default()
        }
        .bytes();
        assert_eq!(
            refused(&dense, base - 1),
            Limit::Bytes {
                measured: base,
                limit: base - 1
            }
        );
        assert_eq!(
            refused(&dense, BUDGET),
            Limit::Overlaps {
                measured: 1_000_001,
                limit: 1_000_000
            }
        );
    }
}
