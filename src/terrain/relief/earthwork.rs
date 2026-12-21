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
    /// Level shoulder beyond each edge of the ribbon, metres.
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
        width * 0.5
            + self.shoulder
            + (self.max_cut / self.cut_slope).max(self.max_fill / self.fill_slope)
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
            half: width * 0.5 + self.shoulder,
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

    /// The reshaped height of ground `h` at `p`, or None if untouched.
    fn shape(&self, p: DVec2, h: f64) -> Option<(f64, f64)> {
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
        ((target - h).abs() > 1e-4).then_some((target, z))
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
        let land = &self.grid;
        let mut heights = land.heights.clone();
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
                    let h = f64::from(heights[i]);
                    let Some((target, bed_height)) = bed.shape(p, h) else {
                        continue;
                    };
                    let at = || format!("near [{x},{z}]");
                    if h - bed_height > bed.limits.max_cut + 1e-6 {
                        return Err(fail(format!(
                            "needs a {:.1} m cut {}, over its {:.1} m limit",
                            h - bed_height,
                            at(),
                            bed.limits.max_cut
                        )));
                    }
                    if bed_height - h > bed.limits.max_fill + 1e-6 {
                        return Err(fail(format!(
                            "needs a {:.1} m fill {}, over its {:.1} m limit",
                            bed_height - h,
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
                    heights[i] = target as f32;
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
        Ok(())
    }
}

#[cfg(test)]
mod zz_probe {
    use super::Earthwork;
    use crate::{Command, Session};

    #[test]
    #[ignore]
    fn lines() {
        let scene = include_str!("../../../scenes/riverside-cart-road.jsonl");
        let mut base = Session::default();
        base.execute(serde_json::from_str(scene.lines().next().unwrap()).unwrap())
            .unwrap();
        println!(
            "PASS {:?}",
            base.world.roads["pass"].iter().collect::<Vec<_>>()
        );
        for (id, site) in &base.world.sites {
            if site.prop.is_none() {
                println!("SITE {id} {} {:?}", site.center, site.size);
            }
        }
        let path = std::env::var("PROBE_LINES").unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        for line in text.lines() {
            let points: Vec<[f64; 2]> = serde_json::from_str(line).unwrap();
            let mut s = Session::default();
            s.world = base.world.clone();
            let r = s.execute(Command::Road {
                id: "bank_loop".into(),
                level: Some("native".into()),
                points: points.clone(),
                earthwork: None,
            });
            let why = r.err().unwrap_or_default();
            let near: Vec<_> = s
                .world
                .sites
                .iter()
                .filter(|(_, site)| {
                    let line: Vec<glam::DVec2> = points.iter().map(|&p| p.into()).collect();
                    site.blocks(&line)
                })
                .map(|(id, site)| (id.clone(), site.center))
                .collect();
            println!("PROBE {} {why} {near:?}", points.len());
        }
    }

    #[test]
    #[ignore]
    fn probe() {
        let mut base = Session::default();
        for line in include_str!("../../../scenes/riverside-cart-road.jsonl").lines() {
            base.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        let f0 = base.world.relief.clone().unwrap();
        let mut ok = Vec::new();
        let mut errs = std::collections::BTreeMap::<String, usize>::new();
        let mut tried = 0;
        for z0 in (-150..=150).step_by(15) {
            for x0 in (-150..=150).step_by(15) {
                for k in 0..8 {
                    for len in [24.0f64, 40.] {
                        let t = (k as f64 * 45.0f64).to_radians();
                        let a = [x0 as f64, z0 as f64];
                        let b = [
                            (a[0] + t.cos() * len).round(),
                            (a[1] + t.sin() * len).round(),
                        ];
                        let pts = vec![a, b];
                        let mut s = Session::default();
                        s.world = base.world.clone();
                        let road = |e| Command::Road {
                            id: "track".into(),
                            level: Some("native".into()),
                            points: pts.clone(),
                            earthwork: e,
                        };
                        match s.execute(road(None)) {
                            Ok(_) => continue,
                            Err(e) if !e.contains("grade") => continue,
                            Err(_) => {}
                        }
                        tried += 1;
                        match s.execute(road(Some(Earthwork::default()))) {
                            Ok(_) => {
                                let f1 = s.world.relief.as_ref().unwrap();
                                let (mut moved, mut deep) = (0, 0f32);
                                for (a, b) in f0.grid.heights.iter().zip(&f1.grid.heights) {
                                    if a != b {
                                        moved += 1;
                                        deep = deep.max((a - b).abs());
                                    }
                                }
                                let rise = (f0.height(glam::DVec2::from(pts[1]))
                                    - f0.height(glam::DVec2::from(pts[0])))
                                .abs();
                                ok.push((deep, rise, moved, pts.clone()));
                            }
                            Err(e) => {
                                let key: String = e
                                    .chars()
                                    .filter(|c| !c.is_ascii_digit() && *c != '.' && *c != '-')
                                    .collect();
                                *errs.entry(key).or_default() += 1;
                            }
                        }
                    }
                }
            }
        }
        println!("TRIED {tried}");
        for (e, n) in errs {
            println!("ERR {n} {e}");
        }
        ok.sort_by(|a, b| b.0.total_cmp(&a.0));
        for o in ok.iter().take(30) {
            println!(
                "BEST deep {:.2} rise {:.2} moved {} {:?}",
                o.0, o.1, o.2, o.3
            );
        }
    }
}
