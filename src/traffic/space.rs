//! Broad phase for one deterministic movement step. Only disjoint route
//! groups can run concurrently. Inside one group the original input order
//! still decides contested positions, including head-on and corner cases.
use super::{Agent, Lane, gap};
use glam::DVec3;

// Inline short steps rather than dispatching a few dozen agents.
pub(super) fn pool(
    agents: usize,
    independent: bool,
) -> Result<Option<&'static rayon::ThreadPool>, String> {
    if agents < 2048 || !independent {
        return Ok(None);
    }
    crate::workers::pool()
}

pub(super) fn worker_bit(parallel: bool) -> u64 {
    if parallel {
        1 << rayon::current_thread_index().expect("installed pool")
    } else {
        1
    }
}

// Route envelopes are a cheap rejection. Check individual swept segments
// before joining districts: an L-shaped cross-town route need not serialize
// residents on every street inside its bounding rectangle.
struct Corridor {
    bounds: (DVec3, DVec3),
    segments: Vec<(DVec3, DVec3)>,
}

impl Corridor {
    fn new(lane: &Lane) -> Self {
        let mut segments = Vec::new();
        let mut bounds = (DVec3::INFINITY, DVec3::NEG_INFINITY);
        // Keep reverse and original paths covered even across a leg change.
        for leg in std::iter::once(&lane.leg)
            .chain(&lane.reverse)
            .chain(lane.detour.iter().map(|d| &d.original))
        {
            let half = gap(leg.forecast.size) * 0.5 + DVec3::splat(1e-7);
            bounds.0 = bounds.0.min(leg.bounds.0 - half);
            bounds.1 = bounds.1.max(leg.bounds.1 + half);
            // Bound pairwise setup even on long, highly tessellated paths.
            // Coalescing adjacent segments can only add candidate conflicts.
            let points = &leg.forecast.points;
            let stride = (points.len() - 1).div_ceil(64);
            for i in (0..points.len() - 1).step_by(stride) {
                let mut lo = points[i];
                let mut hi = lo;
                for &q in &points[i + 1..=(i + stride).min(points.len() - 1)] {
                    lo = lo.min(q);
                    hi = hi.max(q);
                }
                segments.push((lo - half, hi + half));
            }
        }
        Self { bounds, segments }
    }

    fn overlaps(&self, other: &Self) -> bool {
        let intersects =
            |(a, b): (DVec3, DVec3), (c, d): (DVec3, DVec3)| a.cmple(d).all() && b.cmpge(c).all();
        intersects(self.bounds, other.bounds)
            && self.segments.iter().any(|&a| {
                intersects(a, other.bounds) && other.segments.iter().any(|&b| intersects(a, b))
            })
    }
}

#[derive(Clone, Debug)]
pub(super) struct District {
    ids: Vec<usize>,
    grid: Grid,
}

pub(super) struct Group<'a> {
    pub lane: &'a mut Lane,
    pub agents: &'a mut [Agent],
}

impl District {
    #[cfg(test)]
    pub(super) fn single(count: usize, len: usize) -> Self {
        Self {
            ids: (0..count).collect(),
            grid: Grid::new(len),
        }
    }

    pub fn partition(lanes: &[Lane]) -> Vec<Self> {
        let bounds: Vec<_> = lanes.iter().map(Corridor::new).collect();
        // <=256 lanes. Merge components, not the intervening lane indices.
        let mut labels: Vec<_> = (0..lanes.len()).collect();
        for (i, a) in bounds.iter().enumerate() {
            for (j, b) in bounds[..i].iter().enumerate() {
                if labels[i] != labels[j] && a.overlaps(b) {
                    let lo = labels[i].min(labels[j]);
                    let hi = labels[i].max(labels[j]);
                    for id in &mut labels[..=i] {
                        if *id == hi {
                            *id = lo;
                        }
                    }
                }
            }
        }
        let mut parts = vec![Vec::new(); lanes.len()];
        for (i, id) in labels.into_iter().enumerate() {
            parts[id].push(i);
        }
        parts
            .into_iter()
            .filter(|v| !v.is_empty())
            .map(|ids| {
                let count = ids.iter().map(|&i| usize::from(lanes[i].flow.count)).sum();
                Self {
                    ids,
                    grid: Grid::new(count),
                }
            })
            .collect()
    }

    pub fn step(
        districts: &mut [Self],
        lanes: &mut [Lane],
        mut agents: &mut [Agent],
        tick: u64,
        parallel: bool,
    ) -> (usize, bool, u64) {
        // Reorder short-lived exclusive borrows, never the public lane or
        // resident arrays. Within each component priority stays in ID order.
        // Both schedules are bounded by the validated lane count. Touch
        // only those slots; no allocation or 256-slot clear on small ticks.
        let mut ordered = arrayvec::ArrayVec::<_, { super::MAX_FLOWS }>::new();
        let mut by_id = arrayvec::ArrayVec::<_, { super::MAX_FLOWS }>::new();
        for lane in lanes {
            let group = agents
                .split_off_mut(..usize::from(lane.flow.count))
                .unwrap();
            by_id.push(Some(Group {
                lane,
                agents: group,
            }));
        }
        for &id in districts.iter().flat_map(|d| &d.ids) {
            ordered.push(by_id[id].take().unwrap());
        }
        Self::run(districts, &mut ordered, tick, parallel)
    }

    fn run(
        districts: &mut [Self],
        groups: &mut [Group<'_>],
        tick: u64,
        parallel: bool,
    ) -> (usize, bool, u64) {
        if districts.len() == 1 {
            let (n, p) = super::move_agents(&mut districts[0].grid, groups, tick);
            return (n, p, worker_bit(parallel));
        }
        // Split near half the population, not half the number of streets.
        let total: usize = districts.iter().map(|d| d.grid.entries.len()).sum();
        let mut count = 0;
        let mut mid = 0;
        let mut boundary = 0;
        for d in &districts[..districts.len() - 1] {
            count += d.grid.entries.len();
            boundary += d.ids.len();
            mid += 1;
            if count * 2 >= total {
                break;
            }
        }
        let (left, right) = districts.split_at_mut(mid);
        let (a, b) = groups.split_at_mut(boundary);
        let mut l = || Self::run(left, a, tick, parallel);
        let mut r = || Self::run(right, b, tick, parallel);
        let ((n, p, x), (m, q, y)) = if parallel && total >= 512 {
            rayon::join(l, r)
        } else {
            (l(), r())
        };
        (n + m, p || q, x | y)
    }
}

const EMPTY: usize = usize::MAX;

#[cfg(all(test, debug_assertions))]
thread_local! { pub(super) static CANDIDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[derive(Clone, Debug)]
struct Entry {
    body: Option<(DVec3, DVec3)>,
    next: usize,
}

#[derive(Clone, Debug)]
pub(super) struct Grid {
    heads: Vec<usize>,
    entries: Vec<Entry>,
}

impl Grid {
    fn new(len: usize) -> Self {
        Self {
            heads: vec![EMPTY; (len * 2).next_power_of_two()],
            entries: vec![
                Entry {
                    body: None,
                    next: EMPTY
                };
                len
            ],
        }
    }

    fn bucket(&self, x: i32, z: i32) -> usize {
        let key = (x as u32).wrapping_mul(0x9e3779b9) ^ (z as u32).wrapping_mul(0x85ebca6b);
        ((key ^ (key >> 16)) as usize) & (self.heads.len() - 1)
    }

    pub fn reset(&mut self, groups: &[Group<'_>]) {
        self.heads.fill(EMPTY);
        let mut i = 0;
        for g in groups {
            for a in g.agents.iter() {
                self.entries[i].body = None;
                if let Some(p) = a.position {
                    self.set(i, Some(p), g.lane.leg.forecast.size);
                }
                i += 1;
            }
        }
        debug_assert_eq!(i, self.entries.len());
    }

    pub fn set(&mut self, i: usize, p: Option<DVec3>, size: DVec3) {
        if let Some(pos) = p
            && self.entries[i].body.is_none()
        {
            let bucket = self.bucket((pos.x * 0.5).floor() as i32, (pos.z * 0.5).floor() as i32);
            self.entries[i].next = self.heads[bucket];
            self.heads[bucket] = i;
        }
        self.entries[i].body = p.map(|p| (p, size));
    }

    pub fn occupied(&self, i: usize, p: DVec3, size: DVec3) -> bool {
        // Bucket by start-of-tick position. A committed body moves at
        // most 1/30 m. Even including that step and the safety reserve,
        // possible blockers are within 1 m on each axis (0.8 + 3/30).
        // A 2 m square intersects just four 2 m cells. Hash collisions
        // only add candidates; always check the current exact 3D position.
        let x = ((p.x - 1.) * 0.5).floor() as i32;
        let z = ((p.z - 1.) * 0.5).floor() as i32;
        for dx in 0..=1 {
            for dz in 0..=1 {
                let mut j = self.heads[self.bucket(x + dx, z + dz)];
                while j != EMPTY {
                    #[cfg(all(test, debug_assertions))]
                    CANDIDATES.set(CANDIDATES.get() + 1);
                    let entry = &self.entries[j];
                    if j != i
                        && let Some((other, other_size)) = entry.body
                        && (other - p)
                            .abs()
                            .cmplt(gap((size + other_size) * 0.5))
                            .all()
                    {
                        return true;
                    }
                    j = entry.next;
                }
            }
        }
        false
    }
}

#[test]
fn lowest_span_separates_even_the_tallest_body_but_stair_feet_still_interact() {
    // Level names do not suppress physical conflicts. Both the shared
    // reservation grid and the district broad phase use the actual boxes.
    let mut grid = Grid::new(2);
    let (tall, y) = crate::geometry::body(0.8, crate::geometry::MAX_BODY_HEIGHT).unwrap();
    let (walker, centre) = crate::geometry::body(super::WIDTH, super::HEIGHT).unwrap();
    grid.set(0, Some(DVec3::Y * y), tall);
    for (size, lift) in [(walker, centre), (tall, y)] {
        let above = DVec3::Y * (crate::Span::MIN_HEIGHT + lift);
        assert!(!grid.occupied(1, above, size));
        assert!(grid.occupied(1, DVec3::Y * (lift + 0.18), size));
    }
    // This would miss a tall blocker if occupancy assumed two 1.8 m bodies.
    assert!(grid.occupied(1, DVec3::Y * (y + 2.2), walker));
    assert!(gap(tall).y + 2e-7 < crate::Span::MIN_HEIGHT);
}

#[test]
fn grid_matches_full_scan_through_cell_edges_and_removals() {
    let mut grid = Grid::new(173);
    for i in 0..173 {
        let x = (i % 19) as f64 - 9.01;
        let z = (i / 19) as f64 - 4.99;
        let width = if i % 2 == 0 { 0.6 } else { 0.8 };
        let size = DVec3::new(width, super::HEIGHT, width);
        let p = DVec3::new(x, (i % 4) as f64, z);
        grid.set(i, Some(p), size);
        grid.set(
            i,
            (i % 7 != 0).then_some(p + DVec3::new(0.02, 0., -0.02)),
            size,
        );
    }
    for i in 0..4000 {
        let p = DVec3::new(
            (i % 73) as f64 * 0.314 - 11.,
            (i % 5) as f64,
            (i % 59) as f64 * 0.197 - 5.7,
        );
        let width = if i % 3 == 0 { 0.8 } else { 0.6 };
        let size = DVec3::new(width, super::HEIGHT, width);
        let expected = grid.entries.iter().enumerate().any(|(j, entry)| {
            i != j
                && entry
                    .body
                    .is_some_and(|(q, other)| (q - p).abs().cmplt(gap((other + size) * 0.5)).all())
        });
        assert_eq!(grid.occupied(i, p, size), expected, "{p:?}");
    }
}
