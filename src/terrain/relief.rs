//! One baked height lattice for mesh generation, ground queries and
//! continuous collision. Fixed diagonal (NW to SE), one metre per cell.
//! The plan carries only the generating parameters.
use super::{Part, World};
use crate::{
    generate::Stream,
    geometry::{Cast, Shape},
};
use glam::{DVec2, DVec3, Vec3};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const TILE: usize = 8;

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Relief {
    #[schemars(range(max = 4294967295_u32))]
    pub seed: u32,
    /// Height in metres of the highest sample.
    #[schemars(range(min = 1, max = 16))]
    pub peak: f32,
    /// Keep a flat central pass from -half_pass to +half_pass in X.
    #[schemars(range(min = 4, max = 18))]
    pub half_pass: u8,
    /// Square side in metres: 96 (default), 192 or 384.
    #[serde(
        default = "Relief::default_side",
        skip_serializing_if = "Relief::is_default_side"
    )]
    pub side: u16,
}

#[derive(Clone, Debug, Serialize)]
#[serde(transparent)]
pub(crate) struct Field {
    pub plan: Relief,
    #[serde(skip)]
    pub(crate) grid: Arc<Lattice>,
}

/// One diagonal and one interpolation rule for whole maps and region
/// windows. A window owns only interior tiles, never its halo cells.
#[derive(Debug)]
pub(crate) struct Lattice {
    origin: DVec2,
    stride: usize,
    heights: Vec<f32>,
    tiles: Vec<Tile>,
}

#[derive(Debug)]
struct Tile {
    x: usize,
    z: usize,
    bounds: [DVec3; 2],
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

// Value noise at stable world lattice coordinates. No execution-order RNG.
fn noise(seed: u32, p: DVec2, period: f64) -> f64 {
    let p = p / period;
    let base = p.floor();
    let f = p - base;
    let sample = |x: i32, z: i32| {
        let key = ((base.x as i32 + x) as u32).wrapping_mul(0x9e3779b9)
            ^ ((base.y as i32 + z) as u32).wrapping_mul(0x85ebca6b);
        f64::from(Stream::new(seed, key).pick(65536)) / 32768. - 1.
    };
    let row = |z| sample(0, z) * (1. - smooth(f.x)) + sample(1, z) * smooth(f.x);
    row(0) * (1. - smooth(f.y)) + row(1) * smooth(f.y)
}

impl Relief {
    pub(crate) const fn default_side() -> u16 {
        96
    }

    pub(crate) fn is_default_side(side: &u16) -> bool {
        *side == Self::default_side()
    }

    pub(crate) fn half(self) -> i32 {
        i32::from(self.side) / 2
    }

    fn stride(self) -> usize {
        usize::from(self.side) + 1
    }

    pub(crate) fn sample(self, p: DVec2) -> f32 {
        let half = f64::from(self.half());
        let gap = p.x.abs() - f64::from(self.half_pass);
        if gap <= 0. {
            return 0.;
        }
        let broad = noise(self.seed, p, 18.);
        let fold = noise(self.seed ^ 0x852d, p, 8.);
        let grit = noise(self.seed ^ 0xfcb1, p, 3.);
        let bend = noise(self.seed ^ 0x8db3, p, 14.);
        let flank = if Self::is_default_side(&self.side) {
            // The original pair of ridges, warped away from the straight pass.
            let width = half - f64::from(self.half_pass);
            let across = gap * 2. / width - 1.;
            let along = p.y / half;
            let r = across + (1. - across.abs()) * 0.55 * bend;
            let radius = r * r + along * along;
            smooth((1. - radius) * (1.32 + 0.45 * fold))
        } else {
            // New ridges and basins instead of stretching two hills to fit.
            // Keep every noise period in metres and taper the outer boundary.
            let edge = gap.min(half - p.abs().max_element());
            let mass = noise(self.seed ^ 0x41b7, p, 43.);
            smooth((edge - 2. * (1. + bend)) / 13.) * smooth(0.64 + 0.6 * mass + 0.23 * bend)
        };
        let ridge = flank * (0.65 + 0.4 * broad + 0.16 * fold + 0.06 * grit);
        let ledge = smooth((ridge - 0.35) * 10.) + smooth((ridge - 0.66) * 11.);
        (ridge + 0.15 * ledge) as f32
    }

    pub(crate) fn bake(self) -> Result<Field, String> {
        if !(1.0..=16.).contains(&self.peak) || !(4..=18).contains(&self.half_pass) {
            return Err("relief needs a 1..16 m peak and a 4..18 m half_pass".into());
        }
        if !matches!(self.side, 96 | 192 | 384) {
            return Err("terrain side must be 96, 192 or 384 m".into());
        }
        let pool = if self.side > Self::default_side() {
            crate::workers::pool()?
        } else {
            None
        };
        Ok(self.build(pool))
    }

    fn build(self, pool: Option<&rayon::ThreadPool>) -> Field {
        let side = usize::from(self.side);
        let stride = self.stride();
        let half = f64::from(self.half());
        let mut heights = vec![0f32; stride * stride];
        let row = |(z, row): (usize, &mut [f32])| {
            let mut max = 0f32;
            for (x, y) in row.iter_mut().enumerate().take(side).skip(1) {
                *y = self.sample(DVec2::new(x as f64 - half, (z + 1) as f64 - half));
                max = max.max(*y);
            }
            max
        };
        // Exterior samples stay at sea level. Independent rows and a max
        // reduction give the same f32 lattice regardless of scheduling.
        let interior = &mut heights[stride..side * stride];
        let max = match pool {
            Some(pool) => pool.install(|| {
                interior
                    .par_chunks_mut(stride)
                    .enumerate()
                    .map(row)
                    .reduce(|| 0f32, f32::max)
            }),
            None => interior
                .chunks_mut(stride)
                .enumerate()
                .map(row)
                .fold(0f32, f32::max),
        };
        for y in &mut heights {
            *y = (*y / max) * self.peak;
        }
        Field {
            plan: self,
            grid: Arc::new(Lattice::new(DVec2::splat(-half), side, 0, heights)),
        }
    }
}

impl Lattice {
    // The highest vertex of every cell touched by the crown bounds the
    // entire triangulated surface. Include the centre of any legal body
    // touching the skirt (up to 1 m away). Exterior ground is level.
    pub(crate) fn crown_rise(&self, site: &crate::Site, root: f32) -> f32 {
        if !site.high_crown {
            return 0.;
        }
        let b = site.crown_envelope();
        let edge = DVec2::splat((self.stride - 1) as f64);
        let lo = (b.min - 1. - self.origin)
            .floor()
            .clamp(DVec2::ZERO, edge)
            .as_usizevec2();
        let hi = (b.max + 1. - self.origin)
            .ceil()
            .clamp(DVec2::ZERO, edge)
            .as_usizevec2();
        (lo.y..=hi.y)
            .flat_map(|z| &self.heights[z * self.stride + lo.x..=z * self.stride + hi.x])
            .copied()
            .fold(root, f32::max)
            - root
    }

    pub(crate) fn new(start: DVec2, side: usize, halo: usize, heights: Vec<f32>) -> Self {
        let stride = side + 1 + 2 * halo;
        assert_eq!(stride * stride, heights.len());
        assert!(side.is_multiple_of(TILE));
        let origin = start - DVec2::splat(halo as f64);
        let mut tiles = Vec::new();
        for z in (halo..halo + side).step_by(TILE) {
            for x in (halo..halo + side).step_by(TILE) {
                let hi = (z..=z + TILE)
                    .flat_map(|j| &heights[j * stride + x..=j * stride + x + TILE])
                    .copied()
                    .fold(0f32, f32::max);
                if hi > 0. {
                    let min = DVec3::new(x as f64 + origin.x, 0., z as f64 + origin.y);
                    tiles.push(Tile {
                        x,
                        z,
                        bounds: [min, min + DVec3::new(TILE as f64, hi.into(), TILE as f64)],
                    });
                }
            }
        }
        Self {
            origin,
            stride,
            heights,
            tiles,
        }
    }

    pub(crate) fn vertex(&self, index: usize) -> Vec3 {
        Vec3::new(
            (self.origin.x + (index % self.stride) as f64) as f32,
            self.heights[index],
            (self.origin.y + (index / self.stride) as f64) as f32,
        )
    }

    pub(crate) fn sample_count(&self) -> usize {
        self.heights.len()
    }

    fn tile<'a>(&'a self, t: &'a Tile) -> impl Iterator<Item = [usize; 3]> + 'a {
        let stride = self.stride;
        (t.z..t.z + TILE)
            .flat_map(move |z| {
                (t.x..t.x + TILE).flat_map(move |x| {
                    let a = z * stride + x;
                    let d = a + stride;
                    [[a, a + 1, d + 1], [a, d + 1, d]]
                })
            })
            .filter(|p| p.iter().any(|&i| self.heights[i] > 0.))
    }

    pub(crate) fn patches(
        &self,
    ) -> impl Iterator<Item = ([DVec3; 2], impl Iterator<Item = [usize; 3]> + '_)> + '_ {
        self.tiles.iter().map(|t| (t.bounds, self.tile(t)))
    }

    pub(crate) fn triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        self.patches()
            .flat_map(|(_, triangles)| triangles)
            .map(|p| p.map(|i| self.vertex(i)))
    }

    pub(crate) fn height(&self, p: DVec2) -> f64 {
        let stride = self.stride;
        let local = p - self.origin;
        debug_assert!(local.min_element() >= 0. && local.max_element() <= (stride - 1) as f64);
        let coord = local.floor().min(DVec2::splat((stride - 2) as f64));
        let uv = local - coord;
        let i = coord.y as usize * stride + coord.x as usize;
        let h = |k| f64::from(self.heights[i + k]);
        let (u, v, corner) = if uv.x >= uv.y {
            (uv.x, uv.y, 1)
        } else {
            (uv.y, uv.x, stride)
        };
        h(0) * (1. - u) + h(corner) * (u - v) + h(stride + 1) * v
    }
}

impl Field {
    pub(crate) fn height(&self, p: DVec2) -> f64 {
        if p.abs().max_element() >= f64::from(self.plan.half()) {
            0.
        } else {
            self.grid.height(p)
        }
    }

    // Along a straight segment the height is linear until we cross a cell
    // edge (integer x or z) or the fixed diagonal (integer x-z). Split
    // there, not at an arbitrary sampling interval that can miss a crest.
    pub(crate) fn profile(&self, points: Vec<DVec3>, lift: f64) -> Result<Vec<DVec3>, String> {
        let mut path = vec![points[0]];
        let mut cuts = Vec::new();
        let half = self.plan.half();
        let range = f64::from(half);
        for pair in points.windows(2) {
            let [a, b] = [pair[0], pair[1]].map(|p| DVec2::new(p.x, p.z));
            cuts.clear();
            for (start, end, limit) in [
                (a.x, b.x, half),
                (a.y, b.y, half),
                (a.x - a.y, b.x - b.y, 2 * half),
            ] {
                let lo = (start.min(end).floor() as i32 + 1).max(-limit);
                let hi = (start.max(end).ceil() as i32 - 1).min(limit);
                for k in lo..=hi {
                    let t = (f64::from(k) - start) / (end - start);
                    if t > 1e-14
                        && t < 1. - 1e-14
                        && a.lerp(b, t).abs().max_element() <= range + 1e-9
                    {
                        cuts.push(t);
                    }
                }
            }
            cuts.sort_unstable_by(f64::total_cmp);
            cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-13);
            let mut last_flat = None;
            for t in cuts.iter().copied().chain([1.]) {
                let p = if t == 1. {
                    pair[1]
                } else {
                    let at = a.lerp(b, t);
                    DVec3::new(at.x, lift + self.height(at), at.y)
                };
                // Skip redundant cuts in the pass and outside the hills.
                if p.y == lift && path.last().unwrap().y == lift && t != 1. {
                    last_flat = Some(p);
                    continue;
                }
                if p.y != lift
                    && let Some(flat) = last_flat.take()
                {
                    path.push(flat);
                }
                path.push(p);
            }
            if path.len() > 4096 {
                return Err("terrain profile exceeds 4096 points".into());
            }
        }
        Ok(path)
    }

    pub(super) fn hit(&self, cast: Cast) -> Option<(f64, Part)> {
        let mut best = None;
        for t in self.grid.tiles.iter().filter(|t| cast.reaches(t.bounds)) {
            for indices in self.grid.tile(t) {
                let tri = indices.map(|i| self.grid.vertex(i));
                let [a, b, c] = tri;
                if !cast.reaches([a.min(b).min(c).as_dvec3(), a.max(b).max(c).as_dvec3()]) {
                    continue;
                }
                if let Some(time) = cast.contact(Shape::Triangle(tri))
                    && best.is_none_or(|old| time < old)
                {
                    best = Some(time);
                }
            }
        }
        best.map(|t| (t, Part::Relief))
    }
}

impl World {
    pub(crate) fn set_relief(&mut self, plan: Relief) -> Result<(), String> {
        if self.terrace.is_some() {
            return Err("a plan cannot combine relief with a terrace".into());
        }
        let terrain = plan.bake()?;
        self.check_span_relief(&terrain)?;
        if self.roads.values().any(|r| plan.blocks_road(r)) {
            return Err("relief would intersect a road".into());
        }
        if let Some((id, _)) = self.sites.iter().find(|(_, s)| plan.conflicts(s)) {
            return Err(format!("relief would intersect site {id}"));
        }
        // Only props can lie on slopes. Refitting preserves authored
        // positions and every asset seed, including across undo/reset.
        for (id, site) in &mut self.sites {
            if site.prop.is_some()
                && !self.spans.values().any(|s| s.covers(site.center))
                && !self
                    .spans
                    .banks()
                    .iter()
                    .any(|bank| bank.contains(site.center))
            {
                let y = terrain.height(site.center) as f32;
                let rise = terrain.grid.crown_rise(site, y);
                site.model = Arc::new(crate::geometry::Model::build(id, site, y, rise));
            }
        }
        self.relief = Some(terrain);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range() -> Relief {
        Relief {
            side: 384,
            seed: 73,
            peak: 14.,
            half_pass: 10,
        }
    }

    #[test]
    fn parallel_bake_preserves_every_sample() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let plan = range();
        let field = plan.build(None);
        assert_eq!(field.grid.heights, plan.build(Some(&pool)).grid.heights);
        assert_eq!(field.grid.sample_count(), 385 * 385);
        assert!(field.grid.heights.contains(&plan.peak));
        for i in 0..field.grid.sample_count() {
            let p = field.grid.vertex(i);
            assert!((0.0..=plan.peak).contains(&p.y));
            if p.x.abs() <= 10. || p.x.abs().max(p.z.abs()) == 192. {
                assert_eq!(p.y, 0.);
            }
        }
    }

    #[cfg(not(debug_assertions))]
    #[test]
    #[ignore = "release terrain generation timing"]
    fn benchmark_relief() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let mut times = [Vec::new(), Vec::new()];
        for step in 0..55 {
            for i in [step % 2, 1 - step % 2] {
                let start = std::time::Instant::now();
                let field = range().build((i == 1).then_some(&pool));
                let elapsed = start.elapsed();
                std::hint::black_box(field);
                if step >= 5 {
                    times[i].push(elapsed);
                }
            }
        }
        for (workers, mut samples) in [1, 4].into_iter().zip(times) {
            samples.sort_unstable();
            eprintln!(
                "384 m, {workers} workers: p50 {:?} p95 {:?}",
                samples[24], samples[47]
            );
        }
    }

    #[test]
    fn clipped_queries_match_exhaustive_relief_triangles() {
        let field = Relief {
            side: 96,
            seed: 73,
            peak: 16.,
            half_pass: 10,
        }
        .bake()
        .unwrap();
        for i in -5..=5 {
            let z = f64::from(i) * 8.;
            for cast in [
                // Camera ray, unbounded rain, finite box sweep and a miss.
                Cast {
                    start: DVec3::new(540., 512., z - 512.),
                    delta: DVec3::new(-1024., -1024., 1024.),
                    half: DVec3::ZERO,
                    limit: 1.,
                },
                Cast {
                    start: DVec3::new(25., 0., z),
                    delta: DVec3::new(0.5, 1., 0.),
                    half: DVec3::ZERO,
                    limit: f64::INFINITY,
                },
                Cast {
                    start: DVec3::new(-66., 4., z),
                    delta: DVec3::X * 132.,
                    half: DVec3::new(0.5, 1., 0.5),
                    limit: 1.,
                },
                Cast {
                    start: DVec3::new(-60., 20., z),
                    delta: DVec3::new(60., -20., 0.),
                    half: DVec3::ZERO,
                    limit: 0.1,
                },
            ] {
                let expected = field
                    .grid
                    .triangles()
                    .filter_map(|tri| cast.contact(Shape::Triangle(tri)))
                    .min_by(f64::total_cmp);
                assert_eq!(
                    expected.is_some(),
                    cast.limit >= 1.,
                    "z={z}, limit={}",
                    cast.limit
                );
                assert_eq!(field.hit(cast).map(|(t, _)| t), expected);
            }
        }
    }
}
