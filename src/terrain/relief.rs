//! One baked height lattice for mesh generation, ground queries and
//! continuous collision. Fixed diagonal (NW to SE), one metre per cell.
//! Save only the generating parameters, bench and retained fill rectangles.
mod deck;
mod earthwork;
mod fill;
mod race;
mod retain;
pub use deck::DeckPlan;
#[cfg(feature = "viewer")]
pub(crate) use deck::kit_names as crossing_kits;
pub(crate) use deck::{Arch, BENT_CAP, BENT_FOOT, Deck, Decks, Form, Ground, PIER_LID, Steps, lip};
pub(crate) use earthwork::CART_GRADE;
pub use earthwork::Earthwork;
pub(crate) use earthwork::Mover;
pub use fill::Fill;
pub use retain::{Masonry, Step};

use super::{
    Hydrology, Part, World,
    hydrology::{Drainage, MARGIN, Sample},
};
use crate::{
    PlacedSite,
    barrier::seat::Seat,
    basis::Stream,
    geometry::{Cast, Shape},
};
use glam::{DVec2, DVec3, Vec3, Vec3Swizzles};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

const TILE: usize = 8;

// Bound the rise from centre to ANY point of the square body. Integrate
// along a radius: r * max(|dh/dx| + |dh/dz|) must clear the body's feet.
fn too_steep(nw: f64, corner: f64, se: f64, radius: f64) -> bool {
    let rise = (corner - nw).abs() + (se - corner).abs();
    rise * radius >= crate::basis::BODY_CLEARANCE
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Relief {
    #[schemars(range(max = 4294967295_u32))]
    pub seed: u32,
    /// Height in metres of the highest sample of young land (age 0).
    /// Creep lowers older crests below it.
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
    /// Landscape age as hillslope creep in m² (soil diffusivity × time),
    /// 0..16. Older land has rounder crests and softer ledges.
    #[serde(default, skip_serializing_if = "Relief::is_young")]
    #[schemars(range(min = 0, max = 16))]
    pub age: f32,
}

/// Two level parcels joined by a straight strip of graded ground.
/// All corners and the ends of the incline are metre-grid vertices.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Incline {
    pub inland: [[i32; 2]; 2],
    pub ends: [[i32; 2]; 2],
    pub heights: [f32; 2],
    /// Gather the fall between the parcels into one step held by a
    /// retaining wall; without it they are joined by natural ground.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<Step>,
}

/// A level parcel at the pass datum unless an incline sets its elevation.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Bench {
    pub min: [i32; 2],
    pub max: [i32; 2],
    /// A second level parcel on the opposite bank, in world coordinates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<[[i32; 2]; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incline: Option<Incline>,
}

impl Bench {
    pub(crate) fn bounds(self) -> crate::spatial::Bounds {
        crate::spatial::Bounds {
            min: self.min.map(f64::from).into(),
            max: self.max.map(f64::from).into(),
        }
    }

    pub(crate) fn rect([min, max]: [[i32; 2]; 2]) -> Self {
        Self {
            min,
            max,
            landing: None,
            incline: None,
        }
    }

    /// The ramp isn't a level foundation. Leave it out of the flat
    /// door-path and road solver; only a native road can climb it.
    pub(crate) fn parcels(self) -> impl Iterator<Item = Self> {
        std::iter::once(Self::rect([self.min, self.max]))
            .chain(self.landing.map(Self::rect))
            .chain(self.incline.map(|r| Self::rect(r.inland)))
            .chain(
                self.incline
                    .and_then(|r| r.step)
                    .into_iter()
                    .flat_map(|s| [s.foot, s.brow].map(Self::rect)),
            )
    }

    pub(crate) fn elevation(self, p: DVec2) -> f32 {
        let Some(r) = self.incline else { return 0. };
        let holds = |b: [[i32; 2]; 2]| Self::rect(b).bounds().contains(p);
        if holds(r.inland) || r.step.is_some_and(|s| holds(s.brow)) {
            r.heights[1]
        } else if self.bounds().contains(p)
            || self.landing.is_some_and(holds)
            || r.step.is_some_and(|s| holds(s.foot))
        {
            r.heights[0]
        } else {
            0.
        }
    }

    pub(crate) fn fits(self, plan: Relief) -> bool {
        if !self.parcels().all(|b| b.fits_one(plan)) {
            return false;
        }
        let Some(r) = self.incline else { return true };
        let [a, b] = r.ends.map(|p| DVec2::from(p.map(f64::from)));
        let top = Self::rect(r.inland).bounds();
        let delta = (b - a).abs();
        // With a step the road may also start on the ground at its foot
        // and end on the ground at its brow, which stay a metre apart.
        let [foot, brow] = match r.step {
            Some(s) => [s.foot, s.brow].map(|b| Some(Self::rect(b).bounds())),
            None => [None; 2],
        };
        let stepped = foot.zip(brow).is_none_or(|(foot, brow)| {
            r.heights[1] > r.heights[0]
                && !foot.overlaps(brow)
                && !foot.overlaps(top)
                && !brow.overlaps(self.bounds())
                && self.landing.is_none_or(|pad| {
                    let far = Self::rect(pad).bounds();
                    !far.overlaps(foot) && !far.overlaps(brow)
                })
        });
        stepped
            && (self.bounds().contains(a) || foot.is_some_and(|b| b.contains(a)))
            && (top.contains(b) || brow.is_some_and(|t| t.contains(b)))
            && !top.overlaps(self.bounds())
            && delta.min_element() == 0.
            && delta.max_element() >= 4.
            && r.heights.iter().all(|y| y.is_finite() && y.abs() <= 32.)
            && f64::from((r.heights[0] - r.heights[1]).abs()) <= delta.max_element() * CART_GRADE
            && r.strip().fits_one(plan)
            && self.landing.is_none_or(|pad| {
                let far = Self::rect(pad).bounds();
                !far.overlaps(top) && !far.overlaps(r.strip().bounds())
            })
    }

    fn fits_one(self, plan: Relief) -> bool {
        let b = self.bounds();
        let edge = f64::from(plan.half()) - 4.;
        let pass = f64::from(plan.half_pass) + 4.;
        (b.max - b.min).min_element() >= 4.
            && b.min.abs().max(b.max.abs()).max_element() <= edge
            && (b.min.x >= pass || b.max.x <= -pass)
    }
}

impl Incline {
    // Two metres either side of the centreline leave dry shoulders
    // under the entire cart ribbon, including the turns at its ends.
    fn strip(self) -> Bench {
        let [a, b] = self.ends.map(glam::IVec2::from);
        let side = (b - a).signum().perp().abs() * 2;
        Bench::rect([(a.min(b) - side).to_array(), (a.max(b) + side).to_array()])
    }

    fn height(self, p: DVec2) -> f32 {
        let [a, b] = self.ends.map(|p| DVec2::from(p.map(f64::from)));
        let t = crate::basis::segment_fraction(p, a, b) as f32;
        self.heights[0] * (1. - t) + self.heights[1] * t
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Field {
    #[serde(rename = "relief")]
    pub plan: Relief,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) fills: Vec<Fill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bench: Option<Bench>,
    #[serde(skip)]
    pub(crate) grid: Arc<Lattice>,
    #[serde(skip)]
    base: Option<Arc<Base>>,
    /// Each vertex a road bed or race moved, and what moved it. Empty on
    /// base land.
    #[serde(skip)]
    pub(crate) moved: Arc<BTreeMap<usize, earthwork::Mover>>,
    /// Decks of the crossing roads, laid over this grid's water.
    #[serde(skip)]
    pub(crate) decks: Arc<Vec<Deck>>,
}

// Relief rebuilds the dry base and drainage; the saved hydrology recuts the
// grid. Beds and decks follow from the roads, which the world records.
crate::fingerprint::record!(Field: plan, fills; skip grid, base, bench, moved, decks);

#[derive(Debug)]
struct Base {
    land: Arc<Lattice>,
    drainage: Drainage,
}

/// One diagonal and one interpolation rule for whole maps and region
/// windows. A window owns only interior tiles, never its halo cells.
#[derive(Debug)]
pub(crate) struct Lattice {
    origin: DVec2,
    stride: usize,
    heights: Vec<f32>,
    pub(crate) water: Option<Vec<Sample>>,
    // Rendering only: pieces of the level base, never solid relief.
    base: Vec<[usize; 3]>,
    tiles: Vec<Tile>,
    /// Unique per built lattice. A lattice never changes once built, so
    /// the stamp names one land for the lifetime of the process.
    stamp: u64,
}

#[derive(Debug)]
struct Tile {
    x: usize,
    z: usize,
    bounds: [DVec3; 2],
    wet: bool,
}

pub(super) fn smooth(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

// Value noise at stable world lattice coordinates. No execution-order RNG.
pub(super) fn noise(seed: u32, p: DVec2, period: f64) -> f64 {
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
    /// Editable peak heights in metres. Packages read and write within it.
    pub(crate) const PEAK: std::ops::RangeInclusive<f32> = 1.0..=16.;

    pub(crate) const fn default_side() -> u16 {
        96
    }

    pub(crate) fn is_default_side(side: &u16) -> bool {
        *side == Self::default_side()
    }

    fn is_young(age: &f32) -> bool {
        *age == 0.
    }

    /// Linear creep, dh/dt = D∇²h, damps a wavelength λ by exp(-(2π/λ)² Dt).
    fn creep(self, period: f64) -> f64 {
        (-(std::f64::consts::TAU / period).powi(2) * f64::from(self.age)).exp()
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
        // Creep acts on the height bands. The bend only warps the ridge line.
        let broad = noise(self.seed, p, 18.) * self.creep(18.);
        let fold = noise(self.seed ^ 0x852d, p, 8.) * self.creep(8.);
        let grit = noise(self.seed ^ 0xfcb1, p, 3.) * self.creep(3.);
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
            let mass = noise(self.seed ^ 0x41b7, p, 43.) * self.creep(43.);
            smooth((edge - 2. * (1. + bend)) / 13.) * smooth(0.64 + 0.6 * mass + 0.23 * bend)
        };
        let ridge = flank * (0.65 + 0.4 * broad + 0.16 * fold + 0.06 * grit);
        // Creep widens a step like a Gaussian of variance 2Dt. Ledges are
        // about 2 m wide on young land, so sharpness falls by 2/√(4 + 2Dt).
        let soften = 2. / (4. + 2. * f64::from(self.age)).sqrt();
        let ledge = smooth((ridge - 0.35) * 10. * soften) + smooth((ridge - 0.66) * 11. * soften);
        (ridge + 0.15 * ledge) as f32
    }

    pub(crate) fn bake(self) -> Result<Field, String> {
        if !Self::PEAK.contains(&self.peak) || !(4..=18).contains(&self.half_pass) {
            return Err("relief needs a 1..16 m peak and a 4..18 m half_pass".into());
        }
        if !(0.0..=16.).contains(&self.age) {
            return Err("relief age must be 0..16 m² of creep".into());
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
        let half = f64::from(self.half());
        let (mut heights, max) = self.raw_with_young_max(pool);
        for y in &mut heights {
            *y = (*y / max) * self.peak;
        }
        Field {
            plan: self,
            fills: Vec::new(),
            bench: None,
            grid: Arc::new(Lattice::new(
                DVec2::splat(-half),
                usize::from(self.side),
                0,
                heights,
            )),
            base: None,
            moved: Arc::default(),
            decks: Arc::default(),
        }
    }

    /// Unscaled aged samples and the young land's maximum in one pass, with
    /// the creep and ledge-softening constants hoisted out of the vertex loop.
    fn raw_with_young_max(self, pool: Option<&rayon::ThreadPool>) -> (Vec<f32>, f32) {
        let side = usize::from(self.side);
        let stride = self.stride();
        let half = f64::from(self.half());
        let half_pass = f64::from(self.half_pass);
        let width = half - half_pass;
        let default_side = Self::is_default_side(&self.side);
        let aged = self.age > 0.;
        let c18 = self.creep(18.);
        let c8 = self.creep(8.);
        let c3 = self.creep(3.);
        let c43 = self.creep(43.);
        let soften = 2. / (4. + 2. * f64::from(self.age)).sqrt();
        let mut heights = vec![0f32; stride * stride];
        let row = |(z, row): (usize, &mut [f32])| {
            let py = (z + 1) as f64 - half;
            let mut max = 0f32;
            for (x, y) in row.iter_mut().enumerate().take(side).skip(1) {
                let p = DVec2::new(x as f64 - half, py);
                let gap = p.x.abs() - half_pass;
                if gap <= 0. {
                    *y = 0.;
                    continue;
                }
                let n_broad = noise(self.seed, p, 18.);
                let n_fold = noise(self.seed ^ 0x852d, p, 8.);
                let n_grit = noise(self.seed ^ 0xfcb1, p, 3.);
                let bend = noise(self.seed ^ 0x8db3, p, 14.);
                let (broad, fold, grit) = (n_broad * c18, n_fold * c8, n_grit * c3);
                let (flank, young_flank) = if default_side {
                    let across = gap * 2. / width - 1.;
                    let along = p.y / half;
                    let r = across + (1. - across.abs()) * 0.55 * bend;
                    let radius = r * r + along * along;
                    let base = 1. - radius;
                    let f = smooth(base * (1.32 + 0.45 * fold));
                    let yf = if aged {
                        smooth(base * (1.32 + 0.45 * n_fold))
                    } else {
                        f
                    };
                    (f, yf)
                } else {
                    let edge = gap.min(half - p.abs().max_element());
                    let taper = smooth((edge - 2. * (1. + bend)) / 13.);
                    let n_mass = noise(self.seed ^ 0x41b7, p, 43.);
                    let f = taper * smooth(0.64 + 0.6 * (n_mass * c43) + 0.23 * bend);
                    let yf = if aged {
                        taper * smooth(0.64 + 0.6 * n_mass + 0.23 * bend)
                    } else {
                        f
                    };
                    (f, yf)
                };
                let ridge = flank * (0.65 + 0.4 * broad + 0.16 * fold + 0.06 * grit);
                let ledge =
                    smooth((ridge - 0.35) * 10. * soften) + smooth((ridge - 0.66) * 11. * soften);
                let h = (ridge + 0.15 * ledge) as f32;
                *y = h;
                let young = if aged {
                    let yr = young_flank * (0.65 + 0.4 * n_broad + 0.16 * n_fold + 0.06 * n_grit);
                    let yl = smooth((yr - 0.35) * 10.) + smooth((yr - 0.66) * 11.);
                    (yr + 0.15 * yl) as f32
                } else {
                    h
                };
                max = max.max(young);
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
        (heights, max)
    }

    pub(crate) fn drainage(self, height: impl Fn(DVec2) -> f32) -> Drainage {
        Drainage::solve(self.half(), i32::from(self.half_pass), self.age, |p| {
            // Reserve room for the bank and bends along the level pass.
            (p.x.abs() >= f64::from(self.half_pass) + MARGIN + 2.).then(|| height(p))
        })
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
        Self::with_water(start, side, halo, heights, None)
    }

    /// Reusable scratch lattice for facet/water queries without building
    /// rendering tiles or base meshes.
    pub(crate) fn scratch(side: usize) -> Self {
        let stride = side + 1;
        Self {
            origin: DVec2::ZERO,
            stride,
            heights: vec![0.; stride * stride],
            water: Some(vec![Sample::default(); stride * stride]),
            base: Vec::new(),
            tiles: Vec::new(),
            stamp: 0,
        }
    }

    pub(crate) fn reset_scratch(
        &mut self,
        origin: DVec2,
        fill: impl FnOnce(&mut [f32], &mut [Sample]),
    ) {
        self.origin = origin;
        let water = self.water.as_mut().expect("scratch lattice has water");
        fill(&mut self.heights, water);
    }

    pub(crate) fn with_water(
        start: DVec2,
        side: usize,
        halo: usize,
        heights: Vec<f32>,
        water: Option<Vec<Sample>>,
    ) -> Self {
        let stride = side + 1 + 2 * halo;
        assert_eq!(stride * stride, heights.len());
        assert!(side.is_multiple_of(TILE));
        let origin = start - DVec2::splat(halo as f64);
        let mut tiles = Vec::new();
        let mut base = Vec::new();
        for z in (halo..halo + side).step_by(TILE) {
            for x in (halo..halo + side).step_by(TILE) {
                let (lo, hi, wet) = (z..=z + TILE)
                    .flat_map(|j| j * stride + x..=j * stride + x + TILE)
                    .fold(
                        (f32::INFINITY, f32::NEG_INFINITY, false),
                        |(lo, hi, wet), i| {
                            let depth = water.as_ref().map_or(0., |w| w[i].depth.max(0.));
                            (
                                lo.min(heights[i]),
                                hi.max(heights[i] + depth),
                                wet || depth > 0.,
                            )
                        },
                    );
                if water.is_some() && lo == 0. {
                    // A single grass quad can underlay the entire tile.
                    let a = z * stride + x;
                    let b = a + TILE;
                    let c = b + stride * TILE;
                    let d = a + stride * TILE;
                    base.extend([[a, b, c], [a, c, d]]);
                } else if lo < 0. && hi >= 0. {
                    // A plane here would cap a signed bed. Fill only
                    // the isolated level faces around its edges.
                    base.extend(
                        Self::faces(x, z, stride).filter(|p| p.iter().all(|&i| heights[i] == 0.)),
                    );
                }
                if hi > 0. || lo < 0. {
                    // Dry tiles historically cull from the level base.
                    let lo = if water.is_some() { lo } else { 0. };
                    let min = DVec3::new(x as f64 + origin.x, lo.into(), z as f64 + origin.y);
                    tiles.push(Tile {
                        x,
                        z,
                        wet,
                        bounds: [
                            min,
                            min + DVec3::new(
                                TILE as f64,
                                f64::from(hi) - f64::from(lo),
                                TILE as f64,
                            ),
                        ],
                    });
                }
            }
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            origin,
            stride,
            heights,
            water,
            base,
            tiles,
            stamp: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    pub(crate) fn stamp(&self) -> u64 {
        self.stamp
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

    pub(crate) fn heap_bytes(&self) -> usize {
        self.heights.capacity() * size_of::<f32>()
            + self
                .water
                .as_ref()
                .map_or(0, |w| w.capacity() * size_of::<Sample>())
            + self.base.capacity() * size_of::<[usize; 3]>()
            + self.tiles.capacity() * size_of::<Tile>()
    }

    /// Raw lattice point for a bake, including signed depth on a dry bank.
    /// Exterior halo points beyond the whole map are level and dry.
    pub(crate) fn sample(&self, p: DVec2) -> (f32, Option<Sample>) {
        let q = p - self.origin;
        debug_assert_eq!(q, q.floor());
        if q.min_element() < 0. || q.max_element() >= self.stride as f64 {
            return (0., self.water.as_ref().map(|_| Sample::default()));
        }
        let i = q.y as usize * self.stride + q.x as usize;
        (self.heights[i], self.water.as_ref().map(|w| w[i]))
    }

    /// Whether this window has the ground under all of `area`.
    pub(crate) fn holds(&self, area: crate::spatial::Bounds) -> bool {
        let edge = DVec2::splat((self.stride - 1) as f64);
        area.min.cmpge(self.origin).all() && area.max.cmple(self.origin + edge).all()
    }

    /// The seat of a barrier piece that stands on this land at `elevation`.
    /// None for another site, or where the window ends under it.
    pub(crate) fn seat(&self, site: &crate::Site, elevation: f32) -> Option<Seat> {
        let on_land = site.barrier.is_some()
            && self.holds(site.parcel(0.).bounds())
            && (self.height(site.center) as f32 - elevation).abs() < 1e-3;
        on_land.then(|| Seat::on(site, |p| Ok(self.height(p))).ok().flatten())?
    }

    /// The first lattice point and the points per row, halo included.
    pub(crate) fn extent(&self) -> (DVec2, usize) {
        (self.origin, self.stride)
    }

    /// Steepest rise per metre at a lattice point, by central differences
    /// (one-sided on the lattice's outer edge).
    pub(crate) fn slope(&self, p: DVec2) -> f64 {
        let inside = |q: DVec2| {
            let q = q - self.origin;
            q.min_element() >= 0. && q.max_element() < self.stride as f64
        };
        let rise = |d: DVec2| {
            let [a, b] = [p + d, p - d].map(|q| if inside(q) { q } else { p });
            f64::from(self.sample(a).0 - self.sample(b).0) / (a - b).length().max(1.)
        };
        DVec2::new(rise(DVec2::X), rise(DVec2::Y)).length()
    }

    pub(crate) fn floor(&self) -> f32 {
        self.tiles
            .iter()
            .map(|t| t.bounds[0].y as f32)
            .fold(0., f32::min)
    }

    pub(crate) fn base_faces(&self) -> impl Iterator<Item = [Vec3; 3]> {
        self.base
            .iter()
            .map(|tri| tri.map(|i| self.vertex(i).with_y(0.)))
    }

    fn faces(x: usize, z: usize, stride: usize) -> impl Iterator<Item = [usize; 3]> {
        (z..z + TILE).flat_map(move |z| {
            (x..x + TILE).flat_map(move |x| {
                let a = z * stride + x;
                let d = a + stride;
                [[a, a + 1, d + 1], [a, d + 1, d]]
            })
        })
    }

    fn tile(&self, t: &Tile, fills: &[Fill]) -> impl Iterator<Item = [usize; 3]> {
        Self::faces(t.x, t.z, self.stride).filter(move |p| {
            // Both native triangles start at the NW corner. Keep the
            // bed samples, but never expose a buried face to a query or draw.
            if !fills.is_empty()
                && Fill::at_cell(fills, self.vertex(p[0]).as_dvec3().xz()).is_some()
            {
                return false;
            }
            p.iter().any(|&i| {
                self.heights[i] != 0.
                    || (t.wet && self.water.as_ref().is_some_and(|w| w[i].depth > 0.))
            })
        })
    }

    // A dry corner can border two different stages. Its physical signed
    // depth belongs to an edge, not to the vertex. Split a shoreline quad
    // from the higher wet corner A to the lower corner B's intersection.
    fn shoreline(&self, face: [usize; 3], samples: &[Sample]) -> [usize; 3] {
        let mut order = [0, 1, 2];
        order.sort_by(|&a, &b| {
            let stage = |i: usize| {
                if samples[i].depth > 0. {
                    f64::from(self.heights[i]) + f64::from(samples[i].depth)
                } else {
                    f64::NEG_INFINITY
                }
            };
            stage(face[b]).total_cmp(&stage(face[a]))
        });
        order
    }

    pub(crate) fn water_faces(&self, face: [usize; 3]) -> arrayvec::ArrayVec<[Vec3; 3], 2> {
        let mut out = arrayvec::ArrayVec::new();
        let Some(w) = &self.water else { return out };
        let wet = face.map(|i| w[i].depth > 0.);
        let point = |i: usize| self.vertex(i) + Vec3::Y * w[i].depth;
        if !wet.contains(&true) {
            return out;
        }
        if !wet.contains(&false) {
            out.push(face.map(point));
            return out;
        }
        let order = self.shoreline(face, w);
        let [a, b, c] = order.map(|k| face[k]);
        let cut = |i: usize, j: usize| {
            let level = f64::from(self.heights[i]) + f64::from(w[i].depth);
            let above = (f64::from(self.heights[j]) - level).max(0.);
            let t = f64::from(w[i].depth) / (f64::from(w[i].depth) + above);
            let a = self.vertex(i).as_dvec3();
            let b = self.vertex(j).as_dvec3();
            // Round a diagonal's parameter once, on its coarser axis.
            // Independent f32 X and Z rounding can move it off the edge.
            let x = (a.x - b.x).abs() * a.x.abs().max(b.x.abs());
            let z = (a.z - b.z).abs() * a.z.abs().max(b.z.abs());
            let (lo, hi) = if x > z { (a.x, b.x) } else { (a.z, b.z) };
            let t = (f64::from((lo + (hi - lo) * t) as f32) - lo) / (hi - lo);
            a.lerp(b, t).as_vec3().with_y(level as f32)
        };
        let mut emit = |mut tri: [Vec3; 3]| {
            if (order[0] + 1) % 3 != order[1] {
                tri.swap(1, 2);
            }
            if tri[1].with_y(0.) != tri[2].with_y(0.) {
                out.push(tri);
            }
        };
        if w[b].depth > 0. {
            let q = cut(b, c);
            emit([point(a), point(b), q]);
            emit([point(a), q, cut(a, c)]);
        } else {
            emit([point(a), cut(a, b), cut(a, c)]);
        }
        out
    }

    pub(crate) fn patches(
        &self,
        fills: &[Fill],
    ) -> impl Iterator<Item = ([DVec3; 2], impl Iterator<Item = [usize; 3]>)> {
        self.tiles
            .iter()
            .map(move |t| (t.bounds, self.tile(t, fills)))
    }

    pub(crate) fn triangles(&self, fills: &[Fill]) -> impl Iterator<Item = [Vec3; 3]> {
        self.patches(fills)
            .flat_map(|(_, triangles)| triangles)
            .map(|p| p.map(|i| self.vertex(i)))
    }

    /// Every piece of open water over this window's own tiles.
    pub(crate) fn wet_faces(&self) -> impl Iterator<Item = [Vec3; 3]> {
        (self.tiles.iter().filter(|t| t.wet))
            .flat_map(|tile| self.tile(tile, &[]))
            .flat_map(|face| self.water_faces(face))
    }

    /// The steepest rise per metre of any facet between two corners, as far
    /// as this window knows.
    pub(crate) fn steepest(&self, lo: DVec2, hi: DVec2) -> f64 {
        let last = DVec2::splat((self.stride - 2) as f64);
        let [a, b] = [lo, hi].map(|p| (p - self.origin).floor().clamp(DVec2::ZERO, last));
        let h = |x: usize, z: usize| f64::from(self.heights[z * self.stride + x]);
        let mut steepest = 0_f64;
        for z in a.y as usize..=b.y as usize {
            for x in a.x as usize..=b.x as usize {
                let (nw, ne) = (h(x, z), h(x + 1, z));
                let (sw, se) = (h(x, z + 1), h(x + 1, z + 1));
                let rises = [[ne - nw, se - ne], [se - sw, sw - nw]];
                steepest = rises
                    .map(|r| r[0].hypot(r[1]))
                    .into_iter()
                    .fold(steepest, f64::max);
            }
        }
        steepest
    }

    /// Project the identical clipped shoreline used by the renderer.
    /// A stationary parcel is a sweep of length zero.
    pub(crate) fn wet_footprint(&self, a: DVec2, b: DVec2, size: DVec2) -> bool {
        if self.water.is_none() {
            return false;
        }
        let flat = |p: DVec2| DVec3::new(p.x, 0., p.y);
        let cast = Cast::segment(flat(a), flat(b), flat(size));
        self.tiles
            .iter()
            .filter(|t| t.wet && cast.reaches(t.bounds.map(|p| p.with_y(0.))))
            .flat_map(|tile| self.tile(tile, &[]))
            .flat_map(|indices| self.water_faces(indices))
            .any(|face| {
                cast.contact(Shape::Triangle(face.map(|p| p.with_y(0.))))
                    .is_some()
            })
    }

    pub(super) fn facet(&self, p: DVec2) -> ([usize; 3], [f64; 3]) {
        Self::triangle(self.origin, self.stride, self.water.is_some(), p)
    }

    fn triangle(origin: DVec2, stride: usize, wet: bool, p: DVec2) -> ([usize; 3], [f64; 3]) {
        let local = p - origin;
        debug_assert!(local.min_element() >= 0. && local.max_element() <= (stride - 1) as f64);
        // A decimal coordinate can lose different low bits when
        // translated into two windows. Match wet seams in world space.
        let last = DVec2::splat((stride - 2) as f64);
        let (coord, uv) = if wet {
            let corner = p.floor().min(origin + last);
            (corner - origin, p - corner)
        } else {
            let coord = local.floor().min(last);
            (coord, local - coord)
        };
        let i = coord.y as usize * stride + coord.x as usize;
        let (u, v, corner) = if uv.x >= uv.y {
            (uv.x, uv.y, 1)
        } else {
            (uv.y, uv.x, stride)
        };
        ([i, i + corner, i + stride + 1], [1. - u, u - v, v])
    }

    /// Sample the same facets during a strip bake, without a resident map.
    pub(crate) fn interpolate(half: i32, p: DVec2, land: impl Fn(DVec2) -> f32) -> f64 {
        let origin = DVec2::splat(-f64::from(half));
        let stride = 2 * half as usize + 1;
        let (indices, weights) = Self::triangle(origin, stride, false, p);
        let [a, b, c] = indices.map(|i| {
            f64::from(land(
                origin + DVec2::new((i % stride) as f64, (i / stride) as f64),
            ))
        });
        a * weights[0] + b * weights[1] + c * weights[2]
    }

    pub(crate) fn height(&self, p: DVec2) -> f64 {
        self.height_on(self.facet(p))
    }

    fn height_on(&self, (indices, weights): ([usize; 3], [f64; 3])) -> f64 {
        let [a, b, c] = indices.map(|i| f64::from(self.heights[i]));
        a * weights[0] + b * weights[1] + c * weights[2]
    }

    // Choose the triangle and weights in the resident frame first. Only
    // integral sample addresses may be translated into a halo window.
    fn map_facet(&self, side: i32, p: DVec2) -> ([usize; 3], [f64; 3]) {
        let origin = DVec2::splat(-f64::from(side / 2));
        let stride = side as usize + 1;
        let (indices, weights) = Self::triangle(origin, stride, self.water.is_some(), p);
        if self.stride == stride && self.origin == origin {
            return (indices, weights);
        }
        let offset = (self.origin - origin).as_ivec2();
        let local = indices.map(|i| {
            let x = (i % stride) as i32 - offset.x;
            let z = (i / stride) as i32 - offset.y;
            z as usize * self.stride + x as usize
        });
        (local, weights)
    }

    pub(crate) fn map_height(&self, side: i32, p: DVec2) -> f64 {
        if p.abs().max_element() >= f64::from(side / 2) {
            0.
        } else {
            self.height_on(self.map_facet(side, p))
        }
    }

    pub(crate) fn map_water(&self, side: i32, p: DVec2) -> super::Water {
        self.water_on(p, self.map_facet(side, p))
    }

    pub(crate) fn water_at(&self, p: DVec2) -> super::Water {
        self.water_on(p, self.facet(p))
    }

    /// Water at a point of this lattice, or None beyond its edge (a
    /// region's halo), where it holds no data.
    pub(crate) fn water_within(&self, p: DVec2) -> Option<super::Water> {
        let local = p - self.origin;
        let side = (self.stride - 1) as f64;
        (local.min_element() >= 0. && local.max_element() <= side).then(|| self.water_at(p))
    }

    /// The solved current and depth at a water vertex, mixed in XZ
    /// from its three corners. A dry corner contributes zero, so the
    /// current falls to nothing at a clipped shoreline.
    pub(crate) fn flow_on(&self, face: [usize; 3], p: Vec3) -> (glam::Vec2, f32) {
        let samples = self.water.as_ref().expect("water face");
        let level = p.y;
        let [a, b, c] = face.map(|i| self.vertex(i).as_dvec3().xz());
        let p = p.as_dvec3().xz();
        let area = (b - a).perp_dot(c - a);
        let u = (p - a).perp_dot(c - a) / area;
        let v = (b - a).perp_dot(p - a) / area;
        let [ca, cb, cc] = face.map(|i| samples[i].current.as_dvec2());
        let current = (ca * (1. - u - v) + cb * u + cc * v).as_vec2();
        let bed = self.height_on((face, [1. - u - v, u, v]));
        (current, level - bed as f32)
    }

    fn water_on(&self, p: DVec2, facet: ([usize; 3], [f64; 3])) -> super::Water {
        let mut reply = super::Water::dry(p, self.height_on(facet));
        let Some(samples) = &self.water else {
            return reply;
        };
        let (indices, weights) = facet;
        let corners = indices.map(|i| samples[i]);
        let mix = |f: fn(Sample) -> f32| {
            let [a, b, c] = corners.map(|s| f64::from(f(s)));
            a * weights[0] + b * weights[1] + c * weights[2]
        };
        reply.wetness = mix(|s| s.wetness);
        let depth = match corners.map(|s| s.depth > 0.) {
            [false, false, false] => return reply,
            [true, true, true] => mix(|s| s.depth),
            // Exactly on an edge, ignore the opposite corner even if
            // the neighbouring triangle chose a different wet diagonal.
            _ if weights.contains(&0.) => {
                let mut wet = (0..3).filter(|&i| weights[i] > 0. && corners[i].depth > 0.);
                let Some(i) = wet.next() else { return reply };
                if wet.next().is_some() {
                    mix(|s| s.depth)
                } else {
                    f64::from(self.heights[indices[i]]) + f64::from(corners[i].depth)
                        - reply.bed_elevation
                }
            }
            _ => {
                // Use the very same rounded XZ intersections as the
                // renderer. A thin shore triangle on a steep slope can
                // otherwise amplify a subpixel coordinate difference.
                let Some(y) = self.water_faces(indices).iter().find_map(|tri| {
                    let [a, b, c] = tri.map(|v| DVec2::new(v.x.into(), v.z.into()));
                    let area = (b - a).perp_dot(c - a);
                    if area == 0. {
                        return None;
                    }
                    let u = (p - a).perp_dot(c - a) / area;
                    let v = (b - a).perp_dot(p - a) / area;
                    (u >= -1e-10 && v >= -1e-10 && u + v <= 1. + 1e-10).then(|| {
                        let [x, y, z] = tri.map(|w| f64::from(w.y));
                        x + (y - x) * u + (z - x) * v
                    })
                }) else {
                    return reply;
                };
                y - reply.bed_elevation
            }
        };
        if depth > 0. {
            reply.depth = depth;
            reply.surface_elevation = Some(reply.bed_elevation + depth);
            reply.current = DVec2::new(mix(|s| s.current.x), mix(|s| s.current.y));
            reply.discharge_lps = mix(|s| s.discharge_lps);
        }
        reply
    }
}

impl Field {
    /// The soak the drainage graph subtracted from rain near `p`, once the
    /// river has been solved on this land.
    pub(crate) fn soak_mm(&self, p: DVec2) -> Option<u16> {
        self.base.as_ref()?.drainage.soak_mm(p)
    }

    pub(crate) fn grade(&mut self, bench: Bench) -> Result<(), String> {
        if !bench.fits(self.plan) || !self.fills.is_empty() {
            return Err(
                "bench needs room for its shoulders inside one relief band without fills".into(),
            );
        }
        let land = &self.grid;
        let mut heights = land.heights.clone();
        let strip = bench.incline.map(Incline::strip);
        let graded: Vec<_> = bench.parcels().chain(strip).collect();
        for &parcel in &graded {
            let b = parcel.bounds();
            let level = bench.elevation(b.min);
            // Where a step parts two levels their shoulders meet, and each
            // vertex follows the nearer one. The step then fades out in line
            // with its wall; the upper level never heaps ground on the lower.
            let high = bench.incline.is_some_and(|r| level == r.heights[1]);
            // Blend the shoulders over four metres. Never move a vertex on a
            // wet triangle, including the dry endpoints defining its shoreline.
            for z in parcel.min[1] - 3..=parcel.max[1] + 3 {
                for x in parcel.min[0] - 3..=parcel.max[0] + 3 {
                    let p = DVec2::new(x.into(), z.into());
                    let distance = p.distance(p.clamp(b.min, b.max));
                    // Shoulders blend natural ground only: where two levels
                    // of the plan meet, each keeps its own to the edge.
                    if distance >= 4.
                        || (distance > 0. && graded.iter().any(|g| g.bounds().contains(p)))
                        || bench.upper(p).is_some_and(|upper| upper != high)
                    {
                        continue;
                    }
                    let q = (p - land.origin).as_usizevec2();
                    let i = q.y * land.stride + q.x;
                    if land.water.as_ref().is_some_and(|w| {
                        [i - land.stride, i, i + land.stride]
                            .into_iter()
                            .any(|j| w[j - 1..=j + 1].iter().any(|s| s.depth > 0.))
                    }) {
                        if distance == 0. {
                            return Err("bench would disturb the river bank".into());
                        }
                        continue;
                    }
                    let target = match bench.incline {
                        Some(r) if Some(parcel) == strip => r.height(p),
                        _ => level,
                    };
                    heights[i] = target + (heights[i] - target) * smooth(distance / 4.) as f32;
                }
            }
        }
        self.grid = Arc::new(Lattice::with_water(
            land.origin,
            land.stride - 1,
            0,
            heights,
            land.water.clone(),
        ));
        self.bench = Some(bench);
        Ok(())
    }

    fn flood(&mut self, plan: Hydrology) -> Result<(), String> {
        let base = self.base.get_or_insert_with(|| {
            Arc::new(Base {
                land: self.grid.clone(),
                drainage: self.plan.drainage(|p| self.grid.height(p) as f32),
            })
        });
        let river = base
            .drainage
            .river(plan, self.plan.seed, |p| base.land.height(p))?;
        let land = &base.land;
        let mut heights = land.heights.clone();
        let water = river.carve(land.origin, land.stride, &mut heights);
        self.grid = Arc::new(Lattice::with_water(
            land.origin,
            land.stride - 1,
            0,
            heights,
            Some(water),
        ));
        Ok(())
    }

    fn native(&self, p: DVec2) -> f64 {
        self.grid.map_height(i32::from(self.plan.side), p)
    }

    pub(crate) fn height(&self, p: DVec2) -> f64 {
        match self.fills.iter().find(|f| f.bounds().contains(p)) {
            Some(f) => f.height(self, p),
            None => self.native(p),
        }
    }

    /// Whether a barrier piece may stand on this land: within its kit's
    /// limits for a slope, off the retaining walls and off every crossing.
    pub(crate) fn check_barrier(&self, id: &str, site: &crate::Site) -> Result<(), String> {
        let Some(seat) = Seat::on(site, |p| Ok(self.height(p)))? else {
            return Ok(());
        };
        seat.check(id, site)?;
        let near = self.bench.is_some_and(|b| b.step_within(12., site.center));
        let walls = if near { self.retained() } else { Vec::new() };
        stands_clear(id, site, &walls, &self.decks)
    }

    pub(crate) fn check_native(
        &self,
        points: &[DVec2],
        width: f64,
        cart: bool,
        decked: bool,
    ) -> Result<(), String> {
        if !cart && !decked && points.len() != 2 {
            return Err("use a native cart road for more than two points".into());
        }
        if cart && width != crate::basis::CART_WIDTH {
            return Err("native cart roads require a 1.2 m ribbon".into());
        }
        self.native_ribbon(points, width, |_| {})?;
        if cart {
            // Use the walker's actual cuts at grid lines and diagonals.
            // Endpoint grades alone miss short ramps on either side of a crest.
            let knots = points
                .iter()
                .map(|&p| DVec3::new(p.x, self.height(p), p.y))
                .collect();
            let profile = self.profile(knots, 0., DVec2::splat(width))?;
            for leg in profile.windows(2) {
                let d = leg[1] - leg[0];
                if d.y.abs() > CART_GRADE * d.xz().length() + 1e-10 {
                    return Err(format!(
                        "cart road exceeds 10% grade near [{:.1},{:.1}]",
                        leg[0].x, leg[0].z
                    ));
                }
            }
        }
        Ok(())
    }

    // Validate before publishing. The same bounded walk emits paint on mesh
    // build; neither graph construction nor a tick needs these triangles.
    pub(crate) fn native_ribbon(
        &self,
        points: &[DVec2],
        width: f64,
        emit: impl FnMut([DVec3; 3]),
    ) -> Result<(), String> {
        check_ribbon(points, width)?;
        let size = DVec2::splat(width);
        for &[a, b] in points.array_windows() {
            if self.wet_uncarried(a, b, size)? {
                return Err("walking footprint crosses water; no bridge or ford".into());
            }
            if self.fills.iter().any(|f| f.crosses(a, b, width * 0.5)) {
                return Err("native road crosses a retained side".into());
            }
        }
        // A deck carries its stretch of the ribbon, and its boards are the
        // road there; only the rest is painted on the ground. The same edge
        // has two heights. Pick the cell before sampling its corners, so a
        // wall never turns into a ramp.
        let pieces: Vec<_> = points
            .array_windows()
            .flat_map(|&[a, b]| self.grounded(a, b, size))
            .collect();
        paint_pieces(
            &pieces,
            width,
            |p| Some(self.cell(p, Fill::at_cell(&self.fills, p))),
            emit,
        )
        .map_err(Into::into)
    }

    /// The height profile of a walk over relief by a body of footprint
    /// `size`: ground where the legs rest on it, the deck's top where a
    /// deck carries them.
    pub(crate) fn profile(
        &self,
        points: Vec<DVec3>,
        lift: f64,
        size: DVec2,
    ) -> Result<Vec<DVec3>, String> {
        (self.decks()).profile(&mut &*self, points, lift, size, self.plan.half())
    }

    pub(crate) fn profile_with(
        points: Vec<DVec3>,
        lift: f64,
        half: i32,
        height: impl FnMut(DVec2) -> Result<f64, String>,
    ) -> Result<Vec<DVec3>, String> {
        crate::basis::lattice_profile(points, lift, half, height)
    }
}

/// Whether a barrier piece keeps off masonry that holds up ground and off
/// the decks and stairs roads ride on.
pub(crate) fn stands_clear(
    id: &str,
    site: &crate::Site,
    walls: &[retain::Retained],
    decks: &[Deck],
) -> Result<(), String> {
    let plot = site.parcel(0.);
    if Bench::walls_off(walls, plot, &[]) {
        return Err(format!("{id} would stand on a retaining wall"));
    }
    if decks.iter().any(|deck| deck.covers(plot.bounds())) {
        return Err(format!("{id} would stand on a bridge or stairs"));
    }
    Ok(())
}

// If a pixel aims at a rim, the contact pad alone must not put
// a neighbouring face in front. From the known corner back toward
// the eye, the ray must reach the face's bounds and cross its plane
// at positive distance. Keep the usual hit time for real blockers.
fn face_hit(cast: Cast, face: [Vec3; 3], rim: Option<DVec3>) -> Option<f64> {
    let time = cast.contact(Shape::Triangle(face))?;
    if let Some(aim) = rim {
        let back = Cast::segment(aim, cast.start, DVec3::ZERO);
        let [a, b, c] = face.map(|v| v.as_dvec3());
        let (enter, exit) = back.interval([a.min(b).min(c), a.max(b).max(c)])?;
        let normal = (b - a).cross(c - a);
        let speed = normal.dot(back.delta);
        if speed == 0. {
            return None;
        }
        // Vertical walls already have zero thickness in the box.
        if normal.y == 0. {
            return (enter > 0.).then_some(time);
        }
        let depth = normal.dot(a - aim) / speed;
        if !(depth > 0. && (enter..=exit).contains(&depth)) {
            return None;
        }
    }
    Some(time)
}

impl Lattice {
    // The global tile origin in (z, x) order is the resident traversal
    // rank. Two pages can hit the same relief at exactly the same time.
    pub(crate) fn hit(&self, cast: Cast) -> Option<(f64, Part, [i32; 2])> {
        self.exposed_hit(cast, &[], None)
    }

    fn exposed_hit(
        &self,
        cast: Cast,
        fills: &[Fill],
        rim: Option<DVec3>,
    ) -> Option<(f64, Part, [i32; 2])> {
        let mut best = None;
        for t in self.tiles.iter().filter(|t| cast.reaches(t.bounds)) {
            for indices in self.tile(t, fills) {
                let tri = indices.map(|i| self.vertex(i));
                let [a, b, c] = tri;
                if !cast.reaches([a.min(b).min(c).as_dvec3(), a.max(b).max(c).as_dvec3()]) {
                    continue;
                }
                if let Some(time) = face_hit(cast, tri, rim)
                    && best.is_none_or(|(old, _)| time < old)
                {
                    let p = t.bounds[0];
                    best = Some((time, [p.z as i32, p.x as i32]));
                }
            }
        }
        best.map(|(t, tile)| (t, Part::Relief, tile))
    }
}

fn check_ribbon(points: &[DVec2], width: f64) -> Result<(), &'static str> {
    if !(2..=crate::basis::MAX_CART_POINTS).contains(&points.len()) {
        return Err("native road requires 2..32 points");
    }
    if !(0.1..=2.).contains(&width) {
        return Err("native road width must be 0.1..2 m");
    }
    Ok(())
}

/// Clip one native ribbon to the terrain facets under it. `cell` gives the
/// four corners of the metre cell at an integer north-west corner, or None
/// where another region owns that cell; every owner paints only its share.
pub(crate) fn paint_ribbon(
    points: &[DVec2],
    width: f64,
    ground: Option<&Field>,
    cell: impl FnMut(DVec2) -> Option<[DVec3; 4]>,
    emit: impl FnMut([DVec3; 3]),
) -> Result<(), &'static str> {
    check_ribbon(points, width)?;
    let pieces: Vec<_> = if let Some(field) = ground {
        points
            .array_windows()
            .flat_map(|&[a, b]| field.grounded(a, b, DVec2::splat(width)))
            .collect()
    } else {
        points.array_windows().copied().collect()
    };
    paint_pieces(&pieces, width, cell, emit)
}

// Paint the straight pieces of one ribbon, each with rounded caps.
fn paint_pieces(
    pieces: &[[DVec2; 2]],
    width: f64,
    mut cell: impl FnMut(DVec2) -> Option<[DVec3; 4]>,
    mut emit: impl FnMut([DVec3; 3]),
) -> Result<(), &'static str> {
    // Charge every rounded cap and overlap to one budget for the road.
    let mut cells = 0;
    let mut count = 0;
    let r = width * 0.5;
    for &[a, b] in pieces {
        let flat = |p: DVec2| DVec3::new(p.x, 0., p.y);
        let body = Cast::segment(flat(a), flat(b), flat(DVec2::splat(width)));
        // Budget both facets of every candidate cell before emitting paint.
        let rows = road_rows(a, b, body);
        for (_, xs) in rows.clone() {
            cells += xs.len();
            if cells > 2048 {
                return Err("native road bounding window exceeds 2048 cells (4096 terrain facets)");
            }
        }
        let rim = road_rim(a, b, r);
        for (z, xs) in rows {
            for x in xs {
                let Some([nw, ne, se, sw]) = cell(DVec2::new(x.into(), z.into())) else {
                    continue;
                };
                for (face, corner) in [([nw, ne, se], ne), ([nw, se, sw], sw)] {
                    if body
                        .contact(Shape::Triangle(face.map(|v| v.with_y(0.).as_vec3())))
                        .is_none()
                    {
                        continue;
                    }
                    if too_steep(nw.y, corner.y, se.y, r) {
                        return Err("native road too steep for full-width foot clearance");
                    }
                    let polygon = clip_face::<21>(face, &rim)?;
                    for pair in polygon.windows(2).skip(1) {
                        count += 1;
                        if count > 4096 {
                            return Err("native road exceeds 4096 paint triangles");
                        }
                        emit([polygon[0], pair[0], pair[1]]);
                    }
                }
            }
        }
    }
    Ok(())
}

// Keep the original outer cell boundaries (including integer endpoints).
// Within them, clip the swept square to each metre of Z. Only the two
// ends of that time interval can give an extremum in X. Pad the search,
// not the square used for the final slope test.
fn road_rows(
    a: DVec2,
    b: DVec2,
    body: Cast,
) -> impl Iterator<Item = (i32, std::ops::Range<i32>)> + Clone {
    let lo = (a.min(b) - body.half.xz()).floor().as_ivec2();
    let hi = (a.max(b) + body.half.xz()).ceil().as_ivec2();
    let mut sweep = body.broad_phase();
    // At the exact padding boundary, evaluating t and 1-t from opposite
    // ends can round a column differently. Always scan from the low Z end.
    if a.y > b.y {
        sweep.start = DVec3::new(b.x, 0., b.y);
        sweep.delta = -sweep.delta;
    }
    (lo.y..hi.y).map(move |z| {
        let (enter, exit) = sweep
            .interval([
                DVec3::new(lo.x.into(), 0., z.into()),
                DVec3::new(hi.x.into(), 0., (z + 1).into()),
            ])
            .expect("every row in the stroke bounds meets the swept square");
        let x = |t| sweep.start.x + t * sweep.delta.x;
        let left = (x(enter).min(x(exit)) - sweep.half.x).floor() as i32;
        let right = (x(enter).max(x(exit)) + sweep.half.x).ceil() as i32;
        (z, lo.x.max(left)..hi.x.min(right))
    })
}

// The two outer halves of 16-sided discs, joined by both rails.
fn road_rim(a: DVec2, b: DVec2, r: f64) -> [DVec2; 18] {
    let normal = (b - a).normalize().perp() * r;
    std::array::from_fn(|i| {
        let d = normal.rotate(DVec2::from_angle(
            std::f64::consts::PI * (i % 9) as f64 / 8.,
        ));
        if i < 9 { a + d } else { b - d }
    })
}

// Each half-plane adds at most one corner in exact arithmetic. A rounded
// intersection need not preserve convexity, so check every intermediate cut.
fn clip_face<const N: usize>(
    face: [DVec3; 3],
    rim: &[DVec2; 18],
) -> Result<arrayvec::ArrayVec<DVec3, N>, &'static str> {
    const FULL: &str = "native road clipping exceeds the vertex budget on one terrain facet";
    let mut poly = arrayvec::ArrayVec::new();
    poly.try_extend_from_slice(&face).map_err(|_| FULL)?;
    let mut a = rim[17];
    for &b in rim {
        let Some(mut prev) = poly.last().copied() else {
            break;
        };
        let side = |p: DVec3| (b - a).perp_dot(p.xz() - a);
        let mut next = arrayvec::ArrayVec::new();
        let mut push = |p| next.try_push(p).map_err(|_| FULL);
        for p in poly {
            let (s, t) = (side(prev), side(p));
            if (s < 0. && t > 0.) || (s > 0. && t < 0.) {
                // Interpolate in 3D to stay on the supporting plane.
                push(prev.lerp(p, s / (s - t)))?;
            }
            if t >= 0. {
                push(p)?;
            }
            prev = p;
        }
        poly = next;
        a = b;
    }
    Ok(poly)
}

impl World {
    pub(crate) fn set_terrain(
        &mut self,
        plan: Relief,
        hydrology: Option<Hydrology>,
    ) -> Result<(), String> {
        let fills = self
            .relief
            .as_ref()
            .map(|f| f.fills.clone())
            .unwrap_or_default();
        let bench = self.relief.as_ref().and_then(|f| f.bench);
        self.set_terrain_with_fills(plan, hydrology, fills, bench)
    }

    pub(crate) fn set_terrain_with_fills(
        &mut self,
        plan: Relief,
        hydrology: Option<Hydrology>,
        fills: Vec<Fill>,
        bench: Option<Bench>,
    ) -> Result<(), String> {
        if self.terrace.is_some() {
            return Err("a plan cannot combine relief with a terrace".into());
        }
        if let Some((id, _)) = self.sites.iter().find(|(_, site)| site.level.is_some()) {
            return Err(format!(
                "site {id}: explicit site levels do not support relief"
            ));
        }
        let mut terrain = match self.relief.as_ref() {
            // Never compute drainage on a previously graded or dug dry surface.
            Some(f)
                if f.plan == plan
                    && hydrology.is_some()
                    && (f.base.is_some() || (f.bench.is_none() && f.moved.is_empty())) =>
            {
                f.clone()
            }
            _ => plan.bake()?,
        };
        terrain.bench = None;
        terrain.moved = Arc::default();
        terrain.fills = fills;
        terrain.check_fills(self, hydrology.is_some())?;
        self.check_span_relief(&terrain)?;
        if let Some(h) = hydrology {
            terrain.flood(h)?;
        }
        if let Some(bench) = bench {
            terrain.grade(bench)?;
        }
        terrain.dig(&self.roads, &self.sites)?;
        terrain.lay_decks(&self.roads)?;
        if let Some((id, _)) = self.sites.iter().find(|(_, s)| terrain.conflicts(s)) {
            return Err(format!("relief would intersect site {id}"));
        }
        for (id, site) in &self.sites {
            (terrain.check_barrier(id, site))
                .map_err(|e| format!("relief would intersect site {id}: {e}"))?;
        }

        if let Some((id, _)) = self
            .sites
            .iter()
            .find(|(_, s)| terrain.grid.wet_footprint(s.center, s.center, s.size))
        {
            return Err(format!("river would intersect site {id}"));
        }
        // Every site on the ground stands on the final ground: a building
        // assembled over a bed or race that this reshape filled is rebuilt,
        // as a prop on a recut slope is. Refitting preserves authored
        // positions and every asset seed, including across undo/reset.
        for (id, site) in &mut self.sites {
            if site.owner() == super::GROUND
                && !self
                    .spans
                    .banks()
                    .iter()
                    .any(|bank| bank.contains(site.center))
            {
                let y = terrain.height(site.center) as f32;
                let rise = terrain.grid.crown_rise(site, y);
                // A recut bank can change the high point under a crown
                // even if the height at its trunk is unchanged.
                if self.relief.as_ref().is_some_and(|old| {
                    old.height(site.center) as f32 == y && old.grid.crown_rise(site, y) == rise
                }) && site.barrier.is_none()
                {
                    continue;
                }
                let grid = Some(terrain.grid.as_ref());
                site.model = PlacedSite::assemble(id, site.plan.clone(), y, grid).model;
            }
        }
        for site in self.sites.values_mut() {
            site.seat(|p| terrain.grid.water_within(p));
        }
        self.relief = Some(terrain);
        self.hydrology = hydrology;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_road_rows_match_a_separating_axis_over_the_entire_box() {
        // Expanding a cell by the body's radius leaves three separating
        // axes to test: X and Z (the old box), and the stroke normal.
        for (start, end, width) in [
            ([-50., -50.], [50., 50.], 1.2),
            ([-12.75, 4.5], [31.25, -60.5], 2.),
            ([9900., 9998.5], [9999., 9998.51], 0.1),
            ([-9900., -9999.], [-9900., -9900.], 2.),
            ([100.65, 100.], [144.35, 100.], 1.3),
            // The swept square just touches grid corners, or misses by
            // less than contact()'s nanometre tolerance.
            ([0., 0.], [36., 36.], 1.),
            ([0., 0.], [36., 36.], 1. - 5e-10),
        ] {
            let [a, b] = [start, end].map(DVec2::from);
            let r = width * 0.5;
            let lo = (a.min(b) - r).floor().as_ivec2();
            let hi = (a.max(b) + r).ceil().as_ivec2();
            let normal = (b - a).perp();
            let reach = (0.5 + r + 1e-8) * normal.abs().element_sum();
            let mut expected = Vec::new();
            for z in lo.y..hi.y {
                for x in lo.x..hi.x {
                    let center = DVec2::new(x.into(), z.into()) + 0.5;
                    if normal.dot(center - a).abs() <= reach {
                        expected.push((x, z));
                    }
                }
            }
            for (p, q) in [(a, b), (b, a)] {
                let flat = |v: DVec2| DVec3::new(v.x, 0., v.y);
                let body = Cast::segment(flat(p), flat(q), DVec3::new(width, 0., width));
                let cells = road_rows(p, q, body).flat_map(|(z, xs)| xs.map(move |x| (x, z)));
                assert!(
                    cells.eq(expected.iter().copied()),
                    "{p} to {q}, width {width}"
                );
            }
        }
    }

    #[test]
    fn native_road_reversal_preserves_rows_at_the_padding_boundary() {
        // Adding 10 nm on either side makes the search exactly a metre
        // wide. Different rounding here used to straddle the cell limit.
        let rows = |x, y| {
            let a = DVec3::new(x, 0., x);
            let b = DVec3::new(y, 0., y);
            let w = 1. - 2e-8;
            road_rows(a.xz(), b.xz(), Cast::segment(a, b, DVec3::new(w, 0., w)))
        };
        assert!(rows(100., 769.).eq(rows(769., 100.)));
    }

    #[test]
    fn native_road_long_diagonals_paint_the_whole_footprint() {
        let field = Relief {
            side: 96,
            ..range()
        }
        .bake()
        .unwrap();
        let a = DVec2::splat(200.);
        for delta in [DVec2::new(95., -120.), DVec2::new(-115., -75.)] {
            for width in [0.1, 2.] {
                let mut area = 0.;
                field
                    .native_ribbon(&[a, a + delta], width, |[p, q, r]| {
                        area += (q - p).xz().perp_dot((r - p).xz()).abs() / 2.;
                    })
                    .unwrap();
                // Rectangle and two half-regular-hexadecagon caps.
                let caps = 8. * (width / 2.).powi(2) * std::f64::consts::FRAC_PI_8.sin();
                assert!((area - width * delta.length() - caps).abs() < 1e-8);
            }
        }
    }

    #[test]
    fn a_short_road_uses_every_clip_vertex_or_refuses_the_cut() {
        // Near the incircle, each side of the triangle clips off a different
        // corner of the 18-gon. Three single corners become six.
        let face = [DVec3::ZERO, DVec3::X, DVec3::X + DVec3::Z];
        let [a, b] = [DVec2::new(0.701, 0.2905), DVec2::new(0.713, 0.2955)];
        let rim = road_rim(a, b, 0.294);
        assert_eq!(clip_face::<21>(face, &rim).unwrap().len(), 21);
        assert_eq!(
            clip_face::<20>(face, &rim).unwrap_err(),
            "native road clipping exceeds the vertex budget on one terrain facet"
        );
        let field = Relief {
            side: 96,
            ..range()
        }
        .bake()
        .unwrap();
        field.native_ribbon(&[a, b], 0.588, |_| {}).unwrap();
    }

    #[test]
    fn nearly_collinear_and_tangent_roads_fit_the_clip_budget() {
        for (seed, origin) in [(73, 0.), (251, 9990.), (1291, -9990.)] {
            let mut rng = Stream::new(seed, 0);
            let o = DVec2::splat(origin);
            let face = [o, o + DVec2::X, o + 1.].map(|p| DVec3::new(p.x, 0., p.y));
            for axis in [DVec2::X, DVec2::Y, DVec2::ONE.normalize()] {
                for _ in 0..512 {
                    let r = f64::from(50 + rng.pick(951)) / 1000.;
                    let jitter =
                        (f64::from(rng.pick(33)) - 16.) * f64::EPSILON * (1. + origin.abs());
                    let normal = axis.perp();
                    // Nearly parallel rails along cell edges and the diagonal;
                    // then place each rail or the round cap against the corner.
                    for offset in [0., r, -r] {
                        let a = o - axis * 2. + normal * offset;
                        let b = o + axis * 2. + normal * (offset + jitter);
                        let poly = clip_face::<21>(face, &road_rim(a, b, r)).unwrap();
                        assert!(poly.len() <= 21);
                        if offset == 0. {
                            assert!(poly.contains(&face[0]));
                        }
                        for p in poly {
                            assert!(((p.xz() - o).dot(normal) - offset).abs() <= r + 1e-10);
                        }
                    }
                    let a = o + axis * (r + jitter);
                    let cap = clip_face::<21>(face, &road_rim(a, a + axis * 2., r)).unwrap();
                    assert!(cap.len() <= 21);
                    assert!(cap.iter().all(|p| (p.xz() - o).dot(axis) >= -1e-10));
                }
            }
        }
    }

    fn range() -> Relief {
        Relief {
            age: 0.,
            side: 384,
            seed: 73,
            peak: 14.,
            half_pass: 10,
        }
    }

    #[test]
    fn water_on_level_ground_is_not_culled_with_the_base() {
        let mut water = vec![Sample::default(); 81];
        water[40].depth = 0.2;
        let grid = Lattice::with_water(DVec2::ZERO, 8, 0, vec![0.; 81], Some(water));
        assert_eq!(
            grid.patches(&[])
                .flat_map(|(_, faces)| faces)
                .flat_map(|f| grid.water_faces(f))
                .count(),
            6
        );
    }

    #[test]
    fn water_and_bed_match_on_repeat_inline_and_four_workers() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let crate::Command::Generate { recipe } =
            serde_json::from_str(include_str!("../../tests/fixtures/river-pass.jsonl")).unwrap()
        else {
            unreachable!()
        };
        let plan = recipe.hydrology.unwrap();
        let reference = recipe.build().unwrap().relief.unwrap();
        for schedule in [None, Some(&pool)] {
            let mut field = range().build(schedule);
            field.flood(plan).unwrap();
            assert_eq!(field.grid.heights, reference.grid.heights);
            assert_eq!(field.grid.water, reference.grid.water);
            let base = field.base.clone().unwrap();
            let mut high = plan;
            high.spillway.release_lps += 1000;
            field.flood(high).unwrap();
            assert!(Arc::ptr_eq(&base, field.base.as_ref().unwrap()));
            field.flood(plan).unwrap();
            assert_eq!(field.grid.heights, reference.grid.heights);
            assert_eq!(field.grid.water, reference.grid.water);
        }

        let mut lake = plan;
        lake.spillway.at = [108, 112];
        let basin = Relief {
            seed: 101,
            ..range()
        };
        let mut inline = basin.build(None);
        let mut parallel = basin.build(Some(&pool));
        inline.flood(lake).unwrap();
        parallel.flood(lake).unwrap();
        assert_eq!(inline.grid.heights, parallel.grid.heights);
        assert_eq!(inline.grid.water, parallel.grid.water);
    }

    #[test]
    fn signed_ground_has_tight_tiles_and_no_level_relief_faces() {
        let crate::Command::Generate { recipe } =
            serde_json::from_str(include_str!("../../scenes/river.jsonl")).unwrap()
        else {
            unreachable!()
        };
        let grid = recipe.build().unwrap().relief.unwrap().grid;
        assert!(
            grid.triangles(&[])
                .all(|face| face.iter().any(|v| v.y != 0.))
        );
        for i in 0..grid.sample_count() {
            let p = grid.vertex(i);
            if p.x.abs().max(p.z.abs()) == 192. {
                assert_eq!(p.y, 0.);
            }
        }
        // A 2D footprint can hit water even if neither bed nor water
        // bounds of its tile touch the base plane.
        for y in [-4., 4.] {
            let grid = Lattice::with_water(
                DVec2::ZERO,
                8,
                0,
                vec![y; 81],
                Some(vec![
                    Sample {
                        depth: 0.5,
                        ..Sample::default()
                    };
                    81
                ]),
            );
            let [lo, hi] = grid.tiles[0].bounds;
            assert_eq!([lo.y, hi.y], [f64::from(y), f64::from(y) + 0.5]);
            assert!(grid.wet_footprint(DVec2::ONE, DVec2::splat(5.), DVec2::ONE));
        }
    }

    #[test]
    fn a_terrace_leaves_the_ground_beside_its_decks_and_past_its_wall_ordinary() {
        let crate::Command::Generate { recipe } =
            serde_json::from_str(include_str!("../../scenes/river.jsonl")).unwrap()
        else {
            unreachable!()
        };
        let mut field = recipe.build().unwrap().relief.unwrap();
        // A body stands in line with each deck, clear of its sides.
        assert!(field.decks.len() >= 2);
        for deck in field.decks.iter() {
            let across = (deck.b - deck.a).normalize().perp() * (deck.half + 4.);
            for at in [across, -across].map(|o| deck.a.midpoint(deck.b) + o) {
                field.wet_uncarried(at, at, DVec2::splat(2.)).unwrap();
            }
        }
        // On land level with the foot, the brow's shoulder heaps no ground
        // below the wall, which runs on past the parcels as it comes down.
        let bench = field.bench.unwrap();
        let low = bench.incline.unwrap().heights[0];
        let land = field.grid.clone();
        field.grid = Arc::new(Lattice::with_water(
            land.origin,
            land.stride - 1,
            0,
            vec![low; land.heights.len()],
            None,
        ));
        field.grade(bench).unwrap();
        let below = (0..field.grid.sample_count())
            .map(|i| field.grid.vertex(i))
            .filter(|v| bench.upper(v.xz().as_dvec2()) == Some(false));
        assert!(below.map(|v| (v.y - low).abs()).all(|y| y < 1e-3));
        let step = bench.incline.unwrap().step.unwrap();
        let ends = step.brow.map(|p| p[0]);
        assert!(
            (field.retained().iter())
                .any(|c| c.nw.x < ends[0].min(ends[1]) || c.nw.x >= ends[0].max(ends[1]))
        );
    }

    #[test]
    fn a_river_is_bridged_on_arches_that_leave_it_room() {
        let crate::Command::Generate { recipe } =
            serde_json::from_str(include_str!("../../scenes/river.jsonl")).unwrap()
        else {
            unreachable!()
        };
        let field = recipe.build().unwrap().relief.unwrap();
        let deck = field.decks.iter().find(|d| !d.arches.is_empty()).unwrap();
        let along = (deck.b - deck.a).normalize();
        let water = |s: f64| field.grid.water_at(deck.a + along * s);
        let wet: Vec<f64> = (0..=(deck.len() * 10.) as usize)
            .map(|i| i as f64 * 0.1)
            .filter(|&s| water(s).depth > 0.)
            .collect();
        let open = |s: &&f64| deck.arches.iter().any(|a| (a.from..=a.to()).contains(*s));
        assert!(wet.iter().filter(open).count() * 10 >= wet.len() * 7);
        for arch in &deck.arches {
            let crown = arch.from + arch.width * 0.5;
            let under = arch.spring + arch.rise;
            assert!(under - water(crown).surface_elevation.unwrap() >= 0.6 - 1e-6);
            assert!(deck.top(crown) > under + 0.3);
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

    #[test]
    fn clipped_queries_match_exhaustive_relief_triangles() {
        let field = Relief {
            age: 0.,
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
                    along: glam::DVec2::X,
                },
                Cast {
                    start: DVec3::new(25., 0., z),
                    delta: DVec3::new(0.5, 1., 0.),
                    half: DVec3::ZERO,
                    limit: f64::INFINITY,
                    along: glam::DVec2::X,
                },
                Cast {
                    start: DVec3::new(-66., 4., z),
                    delta: DVec3::X * 132.,
                    half: DVec3::new(0.5, 1., 0.5),
                    limit: 1.,
                    along: glam::DVec2::X,
                },
                Cast {
                    start: DVec3::new(-60., 20., z),
                    delta: DVec3::new(60., -20., 0.),
                    half: DVec3::ZERO,
                    limit: 0.1,
                    along: glam::DVec2::X,
                },
            ] {
                let expected = field
                    .grid
                    .triangles(&[])
                    .filter_map(|tri| cast.contact(Shape::Triangle(tri)))
                    .min_by(f64::total_cmp);
                assert_eq!(
                    expected.is_some(),
                    cast.limit >= 1.,
                    "z={z}, limit={}",
                    cast.limit
                );
                assert_eq!(field.grid.hit(cast).map(|(t, ..)| t), expected);
            }
        }
    }
}

#[cfg(test)]
mod age {
    use super::*;

    // Mean slope and the share of cliff steps steeper than 1.4 m per 2 m,
    // the limit that keeps a tree crown off a face.
    fn slopes(plan: Relief) -> (f64, f64) {
        let field = plan.bake().unwrap();
        let (mut sum, mut cliffs, mut n) = (0., 0., 0.);
        for z in -180..180 {
            for x in -180..180 {
                let p = DVec2::new(f64::from(x), f64::from(z));
                let rise = (field.height(p + DVec2::X) - field.height(p - DVec2::X)).abs();
                sum += rise / 2.;
                cliffs += f64::from(u8::from(rise > 1.4));
                n += 1.;
            }
        }
        (sum / n, cliffs / n)
    }

    #[test]
    fn creep_rounds_crests_and_softens_ledges_with_age() {
        let young = Relief {
            seed: 73,
            side: 384,
            peak: 14.,
            half_pass: 10,
            age: 0.,
        };
        let [(slope, cliffs), (older, fewer), (oldest, fewest)] =
            [0., 4., 16.].map(|age| slopes(Relief { age, ..young }));
        assert!(slope > older && older > oldest, "{slope} {older} {oldest}");
        assert!(
            cliffs > 3. * fewer && fewer > fewest,
            "{cliffs} {fewer} {fewest}"
        );
        // Creep lowers the crests below the young uplift.
        let field = Relief { age: 4., ..young }.bake().unwrap();
        assert!(field.grid.heights.iter().fold(0f32, |a, &b| a.max(b)) < young.peak);
    }
}
