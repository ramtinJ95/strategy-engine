//! Broad phase for one deterministic movement step. Only disjoint route
//! groups can run concurrently. Inside one group the original input order
//! still decides contested positions, including head-on and corner cases.
use super::{Agent, Lane, gap};
use glam::DVec3;

// One bounded pool per process; sessions never share mutable world state.
// Inline short updates rather than dispatching a few dozen agents to a pool.
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::sync::OnceLock;

pub(super) fn pool(
    agents: usize,
    independent: bool,
) -> Result<Option<&'static ThreadPool>, String> {
    if agents < 2048 || !independent {
        return Ok(None);
    }
    static WORKERS: OnceLock<Result<Option<ThreadPool>, String>> = OnceLock::new();
    let result = WORKERS.get_or_init(|| {
        let n = match std::env::var("STRATEGY_WORKERS") {
            Ok(raw) => raw
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=64).contains(n))
                .ok_or("STRATEGY_WORKERS must be 1..64")?,
            Err(std::env::VarError::NotPresent) => std::thread::available_parallelism()
                .map_err(|e| format!("worker availability: {e}"))?
                .get()
                .min(4),
            Err(e) => return Err(format!("STRATEGY_WORKERS: {e}")),
        };
        if n == 1 {
            return Ok(None);
        }
        ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("settlement-{i}"))
            .build()
            .map(Some)
            .map_err(|e| format!("simulation worker pool: {e}"))
    });
    result.as_ref().map(Option::as_ref).map_err(Clone::clone)
}

pub(super) fn worker_bit(parallel: bool) -> u64 {
    if parallel {
        1 << rayon::current_thread_index().expect("installed pool")
    } else {
        1
    }
}

#[derive(Clone, Debug)]
pub(super) struct District {
    first_lane: usize,
    first_agent: usize,
    grid: Grid,
}

impl District {
    #[cfg(test)]
    pub(super) fn single(len: usize) -> Self {
        Self {
            first_lane: 0,
            first_agent: 0,
            grid: Grid::new(len),
        }
    }

    pub fn partition(lanes: &[Lane]) -> Vec<Self> {
        // Keep agents and lanes in their public priority order. Any cut
        // crossed by even one pair of overlapping swept route bounds is
        // forbidden. This can over-merge, never split a potential conflict.
        let bounds: Vec<_> = lanes
            .iter()
            .map(|lane| {
                // Equal-length choices can differ by direction. Reserve
                // both swept routes before we ever split mutable slices.
                let path = &lane.leg.forecast.points;
                let (lo, hi) = path
                    .iter()
                    .chain(lane.reverse.iter().flat_map(|leg| &leg.forecast.points))
                    .chain(lane.detour.iter().flat_map(|d| &d.original.forecast.points))
                    .fold((path[0], path[0]), |(lo, hi), &p| (lo.min(p), hi.max(p)));
                let half = gap(lane
                    .leg
                    .forecast
                    .size
                    .x
                    .max(lane.reverse.as_ref().map_or(0., |l| l.forecast.size.x)))
                    * 0.5;
                (lo - half, hi + half)
            })
            .collect();
        let mut districts = Vec::new();
        let mut first = 0;
        let mut offset = 0;
        let mut last = 0;
        for (i, &(lo, hi)) in bounds.iter().enumerate() {
            for j in (last.max(i) + 1..lanes.len()).rev() {
                let (min, max) = bounds[j];
                if lo.cmple(max).all() && min.cmple(hi).all() {
                    last = j;
                    break;
                }
            }
            if i >= last {
                let len = lanes[first..=i]
                    .iter()
                    .map(|l| usize::from(l.flow.count))
                    .sum();
                districts.push(Self {
                    first_lane: first,
                    first_agent: offset,
                    grid: Grid::new(len),
                });
                offset += len;
                first = i + 1;
            }
        }
        districts
    }

    pub fn step(
        districts: &mut [Self],
        lanes: &mut [Lane],
        agents: &mut [Agent],
        tick: u64,
        parallel: bool,
    ) -> (usize, bool, u64) {
        let start = districts[0].first_lane;
        if districts.len() == 1 {
            let (arrived, progress) =
                super::move_agents(&mut districts[0].grid, lanes, agents, start, tick);
            return (arrived, progress, worker_bit(parallel));
        }

        // Splitting the slices gives each worker exclusive ownership.
        // No locks, atomics or scheduling-dependent reduction of floats.
        let mid = districts.len() / 2;
        let (a, b) = lanes.split_at_mut(districts[mid].first_lane - start);
        let (x, y) = agents.split_at_mut(districts[mid].first_agent - districts[0].first_agent);
        let split = parallel && x.len() + y.len() >= 512;
        let (left, right) = districts.split_at_mut(mid);
        let mut l = || Self::step(left, a, x, tick, parallel);
        let mut r = || Self::step(right, b, y, tick, parallel);
        let ((n, p, left_mask), (m, q, right_mask)) =
            if split { rayon::join(l, r) } else { (l(), r()) };
        (n + m, p || q, left_mask | right_mask)
    }
}

const EMPTY: usize = usize::MAX;

#[derive(Clone, Debug)]
struct Entry {
    body: Option<(DVec3, f64)>,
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

    pub fn reset(&mut self, agents: &[Agent], lanes: &[Lane], first: usize) {
        self.heads.fill(EMPTY);
        for (i, a) in agents.iter().enumerate() {
            self.entries[i].body = None;
            if let Some(p) = a.position {
                self.set(i, Some(p), lanes[a.lane - first].leg.forecast.size.x);
            }
        }
    }

    pub fn set(&mut self, i: usize, p: Option<DVec3>, width: f64) {
        if let Some(pos) = p
            && self.entries[i].body.is_none()
        {
            let bucket = self.bucket((pos.x * 0.5).floor() as i32, (pos.z * 0.5).floor() as i32);
            self.entries[i].next = self.heads[bucket];
            self.heads[bucket] = i;
        }
        self.entries[i].body = p.map(|p| (p, width));
    }

    pub fn occupied(&self, i: usize, p: DVec3, width: f64) -> bool {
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
                    let entry = &self.entries[j];
                    if j != i
                        && let Some((other, w)) = entry.body
                        && (other - p).abs().cmplt(gap((width + w) * 0.5)).all()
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
fn grid_matches_full_scan_through_cell_edges_and_removals() {
    let mut grid = Grid::new(173);
    for i in 0..173 {
        let x = (i % 19) as f64 - 9.01;
        let z = (i / 19) as f64 - 4.99;
        let width = if i % 2 == 0 { 0.6 } else { 0.8 };
        let p = DVec3::new(x, (i % 4) as f64, z);
        grid.set(i, Some(p), width);
        grid.set(
            i,
            (i % 7 != 0).then_some(p + DVec3::new(0.02, 0., -0.02)),
            width,
        );
    }
    for i in 0..4000 {
        let p = DVec3::new(
            (i % 73) as f64 * 0.314 - 11.,
            (i % 5) as f64,
            (i % 59) as f64 * 0.197 - 5.7,
        );
        let width = if i % 3 == 0 { 0.8 } else { 0.6 };
        let expected = grid.entries.iter().enumerate().any(|(j, entry)| {
            i != j
                && entry
                    .body
                    .is_some_and(|(q, w)| (q - p).abs().cmplt(gap((w + width) * 0.5)).all())
        });
        assert_eq!(grid.occupied(i, p, width), expected, "{p:?}");
    }
}
