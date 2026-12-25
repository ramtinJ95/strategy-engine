//! Broad phase for one deterministic movement step. Only disjoint route
//! groups can run concurrently. Inside one group the original input order
//! still decides contested positions, including head-on and corner cases.
use super::{Agent, Lane, gap};
use glam::{DVec2, DVec3, Vec3Swizzles};

#[cfg(test)]
pub(super) mod regroup;

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

// Compare the work of finding candidate pairs, including the sweep sort.
#[cfg(test)]
thread_local! { static REGROUP_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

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
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
pub(super) struct Corridor {
    bounds: (DVec3, DVec3),
    segments: Vec<(DVec3, DVec3)>,
}

impl Lane {
    // Include both directions and the original leg behind a detour.
    fn corridors(&self) -> impl Iterator<Item = &Corridor> {
        std::iter::once(&self.leg)
            .chain(self.tails.iter().filter_map(|t| t.leg.as_ref()))
            .chain(&self.reverse)
            .chain(self.detour.iter().map(|d| &d.original))
            .map(|leg| &leg.corridor)
    }
}

impl Corridor {
    pub(super) fn new(forecast: &crate::Motion, bounds: (DVec3, DVec3)) -> Self {
        let mut segments = Vec::new();
        let half = gap(forecast.size) * 0.5 + DVec3::splat(1e-7);
        let bounds = (bounds.0 - half, bounds.1 + half);
        // Bound pairwise setup even on long, highly tessellated paths.
        // Coalescing adjacent segments can only add candidate conflicts.
        let points = &forecast.points;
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
        Self { bounds, segments }
    }

    fn overlaps(&self, other: &Self) -> bool {
        #[cfg(test)]
        REGROUP_CHECKS.set(REGROUP_CHECKS.get() + 1);
        let intersects =
            |(a, b): (DVec3, DVec3), (c, d): (DVec3, DVec3)| a.cmple(d).all() && b.cmpge(c).all();
        intersects(self.bounds, other.bounds)
            && self.segments.iter().any(|&a| {
                intersects(a, other.bounds) && other.segments.iter().any(|&b| intersects(a, b))
            })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Districts {
    ids: Vec<usize>,
    parts: Box<arrayvec::ArrayVec<Part, { super::MAX_FLOWS }>>,
    storage: Storage,
    /// Someone walks where no crew's route tells of them: everyone moves in
    /// one step.
    joined: bool,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
struct Part {
    lanes: usize,
    people: usize,
}

pub(super) struct Group<'a> {
    pub lane: &'a mut Lane,
    pub agents: &'a mut [Agent],
}

// Estimate the mean number of lanes covering a point on each horizontal
// axis: sum of projected lengths / total extent. Staggered starts can
// spread furthest along a street even when every road overlaps that way.
fn sweep(lanes: &[Lane], labels: &mut [usize]) {
    let mut spans = arrayvec::ArrayVec::<_, { super::MAX_FLOWS }>::new();
    let mut first = DVec2::INFINITY;
    let mut last = DVec2::NEG_INFINITY;
    let mut covered = DVec2::ZERO;
    for (i, lane) in lanes.iter().enumerate() {
        // Include all legs. Only the sweep ignores height; connect still
        // checks the full 3D corridors before joining two lanes.
        let (lo, hi) = lane
            .corridors()
            .map(|c| (c.bounds.0.xz(), c.bounds.1.xz()))
            .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
            .unwrap();
        first = first.min(lo);
        last = last.max(hi);
        covered += hi - lo;
        spans.push((lo, hi, i));
    }
    // Every corridor includes a positive clearance margin on both axes.
    let [x, z] = (covered / (last - first)).to_array();
    let axis = usize::from(z < x);
    spans.sort_unstable_by(|a, b| {
        #[cfg(test)]
        REGROUP_CHECKS.set(REGROUP_CHECKS.get() + 1);
        a.0[axis].total_cmp(&b.0[axis])
    });
    for (rank, &(_, end, i)) in spans.iter().enumerate() {
        for &(start, _, j) in &spans[rank + 1..] {
            #[cfg(test)]
            REGROUP_CHECKS.set(REGROUP_CHECKS.get() + 1);
            // Contact counts: only a strict gap excludes this and later starts.
            if start[axis] > end[axis] {
                break;
            }
            connect(lanes, labels, i, j);
        }
    }
}

fn connect(lanes: &[Lane], labels: &mut [usize], i: usize, j: usize) {
    if labels[i] != labels[j]
        && lanes[i]
            .corridors()
            .any(|a| lanes[j].corridors().any(|b| a.overlaps(b)))
    {
        // Keep the minimum input ID, independent of sweep order.
        let lo = labels[i].min(labels[j]);
        let hi = labels[i].max(labels[j]);
        for id in labels {
            if *id == hi {
                *id = lo;
            }
        }
    }
}

impl Districts {
    pub fn single(count: usize, len: usize) -> Self {
        let mut parts = Box::new(arrayvec::ArrayVec::new());
        parts.push(Part {
            lanes: count,
            people: len,
        });
        Self {
            ids: (0..count).collect(),
            parts,
            storage: Storage::new(len),
            joined: false,
        }
    }

    pub fn new(lanes: &[Lane], len: usize) -> Self {
        let mut result = Self::single(lanes.len(), len);
        result.partition(lanes);
        result
    }

    /// The same for lanes from a save.
    pub fn again(lanes: &[Lane], len: usize) -> Result<Self, String> {
        if lanes.len() > super::MAX_FLOWS || len > super::MAX_AGENTS {
            return Err("holds more crews or people than a delivery can".into());
        }
        Ok(Self::new(lanes, len))
    }

    pub fn len(&self) -> usize {
        self.parts.len()
    }

    pub fn join(&mut self, joined: bool, lanes: &[Lane]) {
        if self.joined != joined {
            self.joined = joined;
            self.partition(lanes);
        }
    }

    // One label and at most one district per validated lane. A destination
    // change only regroups the same residents, never grows the grid.
    pub fn partition(&mut self, lanes: &[Lane]) {
        debug_assert_eq!(self.ids.len(), lanes.len());
        let mut labels: arrayvec::ArrayVec<_, { super::MAX_FLOWS }> = (0..lanes.len()).collect();
        if self.joined {
            labels.fill(0);
        } else if lanes.len() <= 4 {
            // At most six pairs: skip building and sorting the sweep table.
            for i in 1..lanes.len() {
                let prefix = &mut labels[..=i];
                for j in 0..i {
                    connect(lanes, prefix, i, j);
                }
            }
        } else {
            sweep(lanes, &mut labels);
        }
        // Same order as grouping by minimum lane ID, then by input order.
        self.ids.sort_unstable_by_key(|&i| (labels[i], i));
        self.parts.clear();
        for ids in self.ids.chunk_by(|&a, &b| labels[a] == labels[b]) {
            self.parts.push(Part {
                lanes: ids.len(),
                people: ids.iter().map(|&i| usize::from(lanes[i].flow.count)).sum(),
            });
        }
        if lanes.is_empty() {
            // Only people on no crew, who all move in one step.
            self.parts.push(Part {
                lanes: 0,
                people: 0,
            });
        }
    }

    /// The grid is as large as the list of people.
    pub fn resize(&mut self, len: usize) {
        self.storage = Storage::new(len);
    }

    pub fn step(
        &mut self,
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
        for &id in &self.ids {
            ordered.push(by_id[id].take().unwrap());
        }
        // Whoever is on no crew comes after all of them, and is always out:
        // the districts are joined.
        debug_assert!(agents.is_empty() || self.parts.len() == 1);
        Self::run(
            &self.parts,
            self.storage.grid(),
            &mut ordered,
            agents,
            tick,
            parallel,
        )
    }

    fn run(
        districts: &[Part],
        grid: Grid<'_>,
        groups: &mut [Group<'_>],
        loose: &mut [Agent],
        tick: u64,
        parallel: bool,
    ) -> (usize, bool, u64) {
        if districts.len() == 1 {
            let (n, p) = super::move_agents(&mut grid.for_district(), groups, loose, tick);
            return (n, p, worker_bit(parallel));
        }
        // Split near half the population, not half the number of streets.
        let total = grid.entries.len();
        let mut count = 0;
        let mut mid = 0;
        let mut boundary = 0;
        for d in &districts[..districts.len() - 1] {
            count += d.people;
            boundary += d.lanes;
            mid += 1;
            if count * 2 >= total {
                break;
            }
        }
        let (left, right) = districts.split_at(mid);
        let (a, b) = groups.split_at_mut(boundary);
        let (x, y) = grid.split(count);
        let l = || Self::run(left, x, a, &mut [], tick, parallel);
        let r = || Self::run(right, y, b, &mut [], tick, parallel);
        let ((n, p, x), (m, q, y)) = if parallel && total >= 512 {
            #[cfg(test)]
            let (l, r) = probe_join(districts.len(), tick, l, r);
            rayon::join(l, r)
        } else {
            (l(), r())
        };
        (n + m, p || q, x | y)
    }
}

// The one-worker assertion runs in its own test process. Count attempts
// there even if step installs a private pool before trying to join.
#[cfg(test)]
static JOIN_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
thread_local! {
    static JOINED_DISTRICTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RENDEZVOUS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Only the first tick's root join in a private, armed pool must overlap.
#[cfg(test)]
fn probe_join<T>(
    n: usize,
    tick: u64,
    l: impl FnOnce() -> T,
    r: impl FnOnce() -> T,
) -> (impl FnOnce() -> T, impl FnOnce() -> T) {
    use std::sync::mpsc::{Receiver, Sender, channel};
    type Gate = (Sender<()>, Receiver<()>);

    fn enter<T>(gate: Option<Gate>, n: usize, run: impl FnOnce() -> T) -> T {
        if let Some((send, recv)) = gate {
            // Signal before waiting; a serial join fails rather than hanging.
            send.send(()).unwrap();
            recv.recv_timeout(std::time::Duration::from_secs(5))
                .expect("district halves must run on separate workers");
        }
        JOINED_DISTRICTS.set(JOINED_DISTRICTS.get().max(n));
        run()
    }

    JOIN_ATTEMPTS.fetch_add(1, Relaxed);
    let gates = if tick == 1 && RENDEZVOUS.get() == n {
        let (tx, rx) = channel();
        let (ty, ry) = channel();
        Some(((tx, ry), (ty, rx)))
    } else {
        None
    };
    let (a, b) = gates.unzip();
    let observed = if tick == 1 { n } else { 0 };
    (move || enter(a, observed, l), move || enter(b, observed, r))
}

#[cfg(test)]
pub(super) fn assert_split(
    pool: Option<&rayon::ThreadPool>,
    districts: usize,
    step: impl FnOnce(),
) {
    if let Some(pool) = pool {
        struct Disarm<'a>(&'a rayon::ThreadPool);
        impl Drop for Disarm<'_> {
            fn drop(&mut self) {
                self.0.broadcast(|_| RENDEZVOUS.set(0));
            }
        }
        assert_eq!(pool.current_num_threads(), 4);
        let _disarm = Disarm(pool);
        pool.broadcast(|_| {
            JOINED_DISTRICTS.set(0);
            RENDEZVOUS.set(districts);
        });
        step();
        let mut splits = pool.broadcast(|_| JOINED_DISTRICTS.take());
        splits.sort_unstable();
        assert_eq!(splits[2..], [districts; 2]);
    } else {
        assert_eq!(districts, 0);
        JOIN_ATTEMPTS.store(0, Relaxed);
        step();
        assert_eq!(JOIN_ATTEMPTS.load(Relaxed), 0, "unexpected district join");
    }
}

#[test]
fn panicking_step_disarms_the_pool_for_reuse() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_split(Some(&pool), 64, || panic!("step interrupted"));
    }));
    assert!(result.is_err());
    assert_eq!(pool.broadcast(|_| RENDEZVOUS.get()), [0; 4]);
    assert_split(Some(&pool), 2, || {
        pool.install(|| {
            let (l, r) = probe_join(2, 1, || (), || ());
            rayon::join(l, r);
        });
    });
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
struct Storage {
    heads: Vec<usize>,
    entries: Vec<Entry>,
}

impl Storage {
    fn new(len: usize) -> Self {
        Self {
            // Each part uses next_power_of_two(2 * people) <= 4 * people.
            heads: vec![EMPTY; len * 4],
            entries: vec![
                Entry {
                    body: None,
                    next: EMPTY
                };
                len
            ],
        }
    }

    fn grid(&mut self) -> Grid<'_> {
        Grid {
            heads: &mut self.heads,
            entries: &mut self.entries,
        }
    }
}

pub(super) struct Grid<'a> {
    heads: &'a mut [usize],
    entries: &'a mut [Entry],
}

impl Grid<'_> {
    fn for_district(mut self) -> Self {
        self.heads = &mut self.heads[..(self.entries.len() * 2).next_power_of_two()];
        self
    }

    fn split(self, people: usize) -> (Self, Self) {
        let (a, b) = self.entries.split_at_mut(people);
        let (x, y) = self.heads.split_at_mut(people * 4);
        (
            Self {
                heads: x,
                entries: a,
            },
            Self {
                heads: y,
                entries: b,
            },
        )
    }

    fn bucket(&self, x: i32, z: i32) -> usize {
        let key = (x as u32).wrapping_mul(0x9e3779b9) ^ (z as u32).wrapping_mul(0x85ebca6b);
        ((key ^ (key >> 16)) as usize) & (self.heads.len() - 1)
    }

    pub fn reset(&mut self, groups: &[Group<'_>], loose: &[Agent]) {
        self.heads.fill(EMPTY);
        let mut i = 0;
        for g in groups {
            let size = g.lane.leg.forecast.size;
            for a in g.agents.iter() {
                self.entries[i].body = None;
                if let Some(p) = a.at() {
                    self.set(i, Some(p), size);
                }
                i += 1;
            }
        }
        for a in loose {
            self.entries[i].body = None;
            self.set(i, a.at(), super::ALONE);
            i += 1;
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

    #[inline]
    pub fn occupied(&self, i: usize, p: DVec3, size: DVec3) -> bool {
        // Bucket by start-of-tick position. A committed body moves at
        // most 1/30 m. Even including that step and the safety reserve,
        // possible blockers are within 1 m on each axis (0.8 + 3/30).
        // A 2 m square intersects just four 2 m cells. Hash collisions
        // only add candidates; always check the current exact 3D position.
        let x = ((p.x - 1.) * 0.5).floor() as i32;
        let z = ((p.z - 1.) * 0.5).floor() as i32;
        let here = self.entries.get(i).and_then(|e| e.body).map(|b| b.0);
        for dx in 0..=1 {
            for dz in 0..=1 {
                let mut j = self.heads[self.bucket(x + dx, z + dz)];
                while j != EMPTY {
                    #[cfg(all(test, debug_assertions))]
                    CANDIDATES.set(CANDIDATES.get() + 1);
                    let entry = &self.entries[j];
                    if j != i
                        && let Some((other, other_size)) = entry.body
                        && let room = gap((size + other_size) * 0.5)
                        && let near = (|q: DVec3| (other - q).abs().cmplt(room).all())
                        && near(p)
                        // Whoever left a crew needs more room than in its
                        // file. Those too close by then may still part.
                        && here.is_none_or(|q| {
                            !near(q) || other.distance_squared(p) <= other.distance_squared(q)
                        })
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
    let mut storage = Storage::new(2);
    let mut grid = storage.grid().for_district();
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
    let mut storage = Storage::new(173);
    let mut grid = storage.grid().for_district();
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
        let here = (grid.entries.get(i)).and_then(|e| Some(e.body?.0));
        let expected = grid.entries.iter().enumerate().any(|(j, entry)| {
            let near = |at: DVec3| {
                (entry.body)
                    .filter(|(q, other)| (q - at).abs().cmplt(gap((other + size) * 0.5)).all())
                    .map(|(q, _)| q.distance_squared(at))
            };
            // Two who are too close already may part.
            let parts = |d: f64| here.and_then(near).is_some_and(|was| d > was);
            i != j && near(p).is_some_and(|d| !parts(d))
        });
        assert_eq!(grid.occupied(i, p, size), expected, "{p:?}");
    }
}
