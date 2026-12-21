//! Earthwork: one rule that cuts and fills a road bed into the ground.
//!
//! The limits are data on the road. The bed is a pure function of the
//! land and water under it and of the road itself, so every bake derives
//! it again from the unshaped ground and never from an earlier result.
//! Water is solved on the base land first: a fill neither dams nor diverts
//! runoff, and there are no culverts yet.
use super::{Field, Lattice};
use crate::{Road, spatial::Bounds};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Steepest grade a loaded cart can climb on a native road.
pub(crate) const CART_GRADE: f64 = 0.10;

/// Physical limits of a cut-and-fill road bed. Missing fields take the
/// cart-track values.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Earthwork {
    /// Design grade of the bed as rise per run, at most the cart limit 0.10.
    pub max_grade: f64,
    /// Deepest cut below natural ground, metres.
    pub max_cut: f64,
    /// Highest fill above natural ground, metres.
    pub max_fill: f64,
    /// Cut face as rise per run: 1.0 is 45 degrees.
    pub cut_slope: f64,
    /// Fill face as rise per run: 0.67 is one in one and a half.
    pub fill_slope: f64,
    /// Level shoulder beyond each edge of the ribbon, metres. The bed is
    /// always at least a terrain cell diagonal wider than the ribbon.
    pub shoulder: f64,
}

impl Default for Earthwork {
    fn default() -> Self {
        Self {
            max_grade: 0.08,
            max_cut: 2.,
            max_fill: 1.5,
            cut_slope: 1.,
            fill_slope: 0.67,
            shoulder: 0.5,
        }
    }
}

/// The design profile of one bed: heights at increasing stations.
struct Bed<'a> {
    points: &'a [DVec2],
    width: f64,
    half: f64,
    limits: Earthwork,
    stations: Vec<f64>,
    heights: Vec<f64>,
}

impl Earthwork {
    pub(crate) fn check(&self) -> Result<(), String> {
        let within = |v: f64, lo: f64, hi: f64| (lo..=hi).contains(&v);
        if within(self.max_grade, 0.01, CART_GRADE)
            && within(self.max_cut, 0., 4.)
            && within(self.max_fill, 0., 4.)
            && within(self.cut_slope, 0.2, 2.)
            && within(self.fill_slope, 0.2, 2.)
            && within(self.shoulder, 0., 2.)
        {
            Ok(())
        } else {
            Err("earthwork needs grade 0.01..0.10, cut and fill 0..4 m, side slopes 0.2..2 and shoulder 0..2 m".into())
        }
    }

    /// Farthest a bed of this width can move the ground from its centreline.
    pub(crate) fn reach(&self, width: f64) -> f64 {
        self.level(width) + (self.max_cut / self.cut_slope).max(self.max_fill / self.fill_slope)
    }

    // Half width of the level bed. A ribbon touches lattice facets whose
    // corners lie up to a cell diagonal beyond its edge; all of them must
    // be on the bed, not on a cut or fill face.
    fn level(&self, width: f64) -> f64 {
        width * 0.5 + self.shoulder.max(std::f64::consts::SQRT_2)
    }

    /// Ground that may be reshaped for this road: rigid plots stay clear.
    pub(crate) fn crowds(&self, points: &[DVec2], width: f64, parcel: Bounds) -> bool {
        let reserved = parcel.expanded(self.reach(width));
        points.windows(2).any(|s| reserved.cuts(s[0], s[1]))
    }

    // Between the highest grade-limited line below the ground and the
    // lowest one above it, halfway, with both ends joining the ground.
    // Each line, their mean and the end cones all respect the grade, and
    // so do their max and min. Between knots ground and bed are linear.
    fn design<'a>(
        &self,
        field: &Field,
        points: &'a [DVec2],
        width: f64,
    ) -> Result<Bed<'a>, String> {
        let knots = points
            .iter()
            .map(|&p| DVec3::new(p.x, field.height(p), p.y))
            .collect();
        let profile = field.profile(knots, 0.)?;
        let ground: Vec<f64> = profile.iter().map(|p| p.y).collect();
        let mut stations = vec![0.];
        for leg in profile.windows(2) {
            stations.push(stations.last().unwrap() + leg[0].xz().distance(leg[1].xz()));
        }
        let n = ground.len();
        let (length, rise) = (stations[n - 1], ground[n - 1] - ground[0]);
        let g = self.max_grade;
        if rise.abs() > g * length {
            return Err(format!(
                "climbs {:.1} m in {length:.0} m, steeper than its {:.0}% bed",
                rise.abs(),
                g * 100.
            ));
        }
        let (mut lo, mut hi) = (ground.clone(), ground.clone());
        // Forward then backward relaxation of both envelopes.
        for i in 1..n {
            let run = g * (stations[i] - stations[i - 1]);
            lo[i] = lo[i].min(lo[i - 1] + run);
            hi[i] = hi[i].max(hi[i - 1] - run);
        }
        for i in (0..n - 1).rev() {
            let run = g * (stations[i + 1] - stations[i]);
            lo[i] = lo[i].min(lo[i + 1] + run);
            hi[i] = hi[i].max(hi[i + 1] - run);
        }
        let heights = (0..n)
            .map(|i| {
                let (s, rest) = (stations[i], length - stations[i]);
                let floor = (ground[0] - g * s).max(ground[n - 1] - g * rest);
                let ceiling = (ground[0] + g * s).min(ground[n - 1] + g * rest);
                ((lo[i] + hi[i]) * 0.5).clamp(floor, ceiling)
            })
            .collect();
        Ok(Bed {
            points,
            width,
            half: self.level(width),
            limits: *self,
            stations,
            heights,
        })
    }
}

impl Bed<'_> {
    fn at(&self, station: f64) -> f64 {
        let k = self.stations.partition_point(|&s| s <= station);
        if k == 0 {
            return self.heights[0];
        }
        if k == self.stations.len() {
            return self.heights[k - 1];
        }
        let (s0, s1) = (self.stations[k - 1], self.stations[k]);
        let t = (station - s0) / (s1 - s0);
        self.heights[k - 1] + (self.heights[k] - self.heights[k - 1]) * t
    }

    // Distance to the centreline and the station of the nearest point.
    fn locate(&self, p: DVec2) -> (f64, f64) {
        let mut best = (f64::INFINITY, 0.);
        let mut start = 0.;
        for s in self.points.windows(2) {
            let d = s[1] - s[0];
            let length = d.length();
            let t = ((p - s[0]).dot(d) / (length * length)).clamp(0., 1.);
            let distance = p.distance(s[0] + d * t);
            if distance < best.0 {
                best = (distance, start + t * length);
            }
            start += length;
        }
        best
    }

    /// The designed height of ground `h` at `p`, or None if untouched.
    fn shape(&self, p: DVec2, h: f64) -> Option<f64> {
        let (distance, station) = self.locate(p);
        let z = self.at(station);
        let out = distance - self.half;
        let target = if out <= 0. {
            z
        } else if h > z {
            h.min(z + out * self.limits.cut_slope)
        } else {
            h.max(z - out * self.limits.fill_slope)
        };
        ((target - h).abs() > 1e-4).then_some(target)
    }
}

impl Field {
    /// Cut every road bed into the current land and water. Callers pass
    /// freshly derived ground; beds never read an earlier bed's profile.
    pub(crate) fn dig(&mut self, roads: &BTreeMap<String, Road>) -> Result<(), String> {
        let mut beds = Vec::new();
        for (id, road) in roads {
            if let Road::Native {
                native_width,
                points,
                earthwork: Some(limits),
                ..
            } = road
            {
                let bed = limits
                    .design(self, points, *native_width)
                    .map_err(|e| format!("road {id}: earthwork {e}"))?;
                beds.push((id, bed));
            }
        }
        if beds.is_empty() {
            return Ok(());
        }
        // Graded roads lie on the plan's level ground and are painted there.
        let graded: Vec<_> = roads
            .iter()
            .filter(|(_, r)| {
                !matches!(r, Road::Native { .. }) && r.level() == crate::terrain::GROUND
            })
            .collect();
        let land = &self.grid;
        let mut heights = land.heights.clone();
        // Every bed is judged against the land before any bed, and two beds
        // never share a vertex, so neither names nor order change the result.
        let mut claimed = BTreeMap::new();
        let edge = f64::from(self.plan.half()) - 1.;
        for (id, bed) in beds {
            let fail = |e: String| format!("road {id}: earthwork {e}");
            let reach = bed.limits.reach(bed.width) + 2.;
            let lo = bed.points.iter().copied().reduce(DVec2::min).unwrap() - reach;
            let hi = bed.points.iter().copied().reduce(DVec2::max).unwrap() + reach;
            if lo.min_element() < -edge || hi.max_element() > edge {
                return Err(fail("would reach the map edge".into()));
            }
            for z in lo.y.ceil() as i32..=hi.y.floor() as i32 {
                for x in lo.x.ceil() as i32..=hi.x.floor() as i32 {
                    let p = DVec2::new(x.into(), z.into());
                    let q = (p - land.origin).as_usizevec2();
                    let i = q.y * land.stride + q.x;
                    let h = f64::from(land.heights[i]);
                    // Cut and fill are measured against the designed surface
                    // at each vertex: the level bed, or the face sloping off it.
                    let Some(target) = bed.shape(p, h) else {
                        continue;
                    };
                    let at = || format!("near [{x},{z}]");
                    if h - target > bed.limits.max_cut + 1e-6 {
                        return Err(fail(format!(
                            "needs a {:.1} m cut {}, over its {:.1} m limit",
                            h - target,
                            at(),
                            bed.limits.max_cut
                        )));
                    }
                    if target - h > bed.limits.max_fill + 1e-6 {
                        return Err(fail(format!(
                            "needs a {:.1} m fill {}, over its {:.1} m limit",
                            target - h,
                            at(),
                            bed.limits.max_fill
                        )));
                    }
                    // Never move a vertex of a wet triangle, as for a bench.
                    if land.water.as_ref().is_some_and(|w| {
                        [i - land.stride, i, i + land.stride]
                            .into_iter()
                            .any(|j| w[j - 1..=j + 1].iter().any(|s| s.depth > 0.))
                    }) {
                        return Err(fail(format!("would disturb the river bank {}", at())));
                    }
                    if self.fills.iter().any(|f| f.bounds().contains(p)) {
                        return Err(fail(format!("would disturb a retained fill {}", at())));
                    }
                    let under = crate::routes::ROAD_RADIUS + std::f64::consts::SQRT_2;
                    if let Some((other, _)) = graded
                        .iter()
                        .find(|(_, r)| crate::routes::closest(p, r).distance(p) < under)
                    {
                        return Err(fail(format!(
                            "would move the ground under road {other} {}",
                            at()
                        )));
                    }
                    if let Some(other) = claimed.insert(i, id) {
                        return Err(fail(format!(
                            "would overlap the bed of road {other} {}",
                            at()
                        )));
                    }
                    heights[i] = target as f32;
                }
            }
        }
        self.dug = true;
        self.grid = Arc::new(Lattice::with_water(
            land.origin,
            land.stride - 1,
            0,
            heights,
            land.water.clone(),
        ));
        Ok(())
    }
}
