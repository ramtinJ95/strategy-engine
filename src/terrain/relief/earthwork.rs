//! Earthwork: one rule that cuts and fills beds into the ground, for roads
//! and for the races that carry river water under rotors.
//!
//! The limits are data on the road or the rotor's kit. A bed is a pure
//! function of the land and water under it and of what it is cut for, so
//! every bake derives it again from the unshaped ground and never from an
//! earlier result. Water is solved on the base land first: a fill neither
//! dams nor diverts runoff, and there are no culverts yet. A race is the
//! one bed that holds water; it writes its own over its bed.
use super::race::Channel;
use super::{Field, Lattice, Sample};
use crate::Road;
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;

/// Steepest grade a loaded cart can climb on a native road.
pub(crate) const CART_GRADE: f64 = 0.10;

/// A face spreads to every vertex around one it moved, diagonals included.
const NEIGHBOURS: [[i32; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [-1, 0],
    [1, 0],
    [-1, 1],
    [0, 1],
    [1, 1],
];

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

    // Half width of the level bed. A ribbon touches lattice facets whose
    // corners lie up to a cell diagonal beyond its edge; all of them must
    // be on the bed, not on a cut or fill face.
    pub(crate) fn level(&self, width: f64) -> f64 {
        width * 0.5 + self.shoulder.max(std::f64::consts::SQRT_2)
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
        let profile = field.profile(knots, 0., DVec2::splat(width))?;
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
            half: self.level(width),
            limits: *self,
            stations,
            heights,
        })
    }
}

impl<'a> Bed<'a> {
    /// A bed whose level part is `width` wide at the given heights.
    fn level(points: &'a [DVec2], width: f64, limits: Earthwork, heights: Vec<f64>) -> Self {
        let mut stations = vec![0.];
        for leg in points.windows(2) {
            stations.push(stations.last().unwrap() + leg[0].distance(leg[1]));
        }
        Self {
            points,
            half: width * 0.5,
            limits,
            stations,
            heights,
        }
    }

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

    /// The bed's own level height at `p`, if `p` lies on its formation.
    fn formation(&self, p: DVec2) -> Option<f64> {
        let (distance, station) = self.locate(p);
        (distance <= self.half).then(|| self.at(station))
    }

    /// The designed height of ground `h` at `p`, or None if untouched: the
    /// level bed, or a face sloping off it at its own slope.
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

/// What moved a vertex of the ground: a road's bed or a site's race.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Mover {
    Road(String),
    Race(String),
}

impl Mover {
    /// Whether this is the race of site `id`.
    pub(crate) fn race_of(&self, id: &str) -> bool {
        matches!(self, Self::Race(site) if site == id)
    }
}

impl std::fmt::Display for Mover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Road(id) => write!(f, "the bed of road {id}"),
            Self::Race(id) => write!(f, "the race of site {id}"),
        }
    }
}

/// What a bed is cut for: a road, or the race of a rotor of a site.
enum Work<'a> {
    Road(&'a str),
    Race { site: &'a str, channel: &'a Channel },
}

impl Work<'_> {
    fn name(&self) -> String {
        match self {
            Self::Road(id) => format!("road {id}: earthwork"),
            Self::Race { site, .. } => format!("site {site}: its race"),
        }
    }

    fn mover(&self) -> Mover {
        match self {
            Self::Road(id) => Mover::Road((*id).to_owned()),
            Self::Race { site, .. } => Mover::Race((*site).to_owned()),
        }
    }
}

fn bounds(points: &[DVec2]) -> (DVec2, DVec2) {
    let lo = points.iter().copied().reduce(DVec2::min).unwrap();
    let hi = points.iter().copied().reduce(DVec2::max).unwrap();
    (lo, hi)
}

impl Field {
    /// Cut every road bed and rotor race into the current land and water.
    /// Callers pass freshly derived ground; beds never read an earlier
    /// bed's profile.
    pub(crate) fn dig(
        &mut self,
        roads: &BTreeMap<String, Road>,
        sites: &BTreeMap<String, crate::PlacedSite>,
    ) -> Result<(), String> {
        let mut beds = Vec::new();
        let edge = f64::from(self.plan.half()) - 1.;
        for (id, road) in roads {
            if let Road::Native {
                native_width,
                points,
                earthwork: Some(limits),
                ..
            } = road
            {
                let fail = |e: String| format!("road {id}: earthwork {e}");
                // The level bed must lie on the map before anything walks it.
                let half = DVec2::splat(limits.level(*native_width));
                let (lo, hi) = bounds(points);
                if (lo - half).min_element() < -edge || (hi + half).max_element() > edge {
                    return Err(fail("would reach the map edge".into()));
                }
                let bed = limits.design(self, points, *native_width).map_err(fail)?;
                beds.push((Work::Road(id), bed));
            }
        }
        // Every race is laid out on the land and river before any bed.
        let mut channels = Vec::new();
        for (id, site) in sites {
            for rotor in &site.model.rotors {
                let Some(race) = rotor.race else { continue };
                let run = glam::Vec3::Y.cross(rotor.axle).xz().as_dvec2().normalize();
                let size = [rotor.radius, rotor.dip].map(f64::from);
                if let Some(channel) = self.grid.race(rotor.bottom(), run, size, &race) {
                    channels.push((id.as_str(), race, channel));
                }
            }
        }
        for (site, race, channel) in &channels {
            let width = f64::from(race.width_cm) / 100.;
            let limits = Earthwork {
                max_grade: CART_GRADE,
                max_cut: f64::from(race.max_cut_cm) / 100.,
                max_fill: channel.depth,
                cut_slope: f64::from(race.bank),
                fill_slope: f64::from(race.bank),
                shoulder: 0.,
            };
            let heights = channel
                .stations()
                .iter()
                .map(|&s| channel.surface_at(s) - channel.depth)
                .collect();
            let work = Work::Race { site, channel };
            // A race's level bed lies on the map like a road's, checked the
            // same way before anything walks it.
            let (lo, hi) = bounds(&channel.path);
            let half = width * 0.5;
            if (lo - half).min_element() < -edge || (hi + half).max_element() > edge {
                return Err(format!("{} would reach the map edge", work.name()));
            }
            beds.push((work, Bed::level(&channel.path, width, limits, heights)));
        }
        if beds.is_empty() {
            return Ok(());
        }
        let land = &self.grid;
        let mut heights = land.heights.clone();
        let mut water = land.water.clone();
        // Every bed is judged against the land before any bed, and two beds
        // never share a vertex, so neither names nor order change the result.
        let mut claimed = BTreeMap::new();
        let mut formations = Vec::new();
        for (work, bed) in &beds {
            let fail = |e: String| format!("{} {e}", work.name());
            let race = matches!(work, Work::Race { .. });
            // Start from every vertex of the level bed and follow each face
            // outward, vertex by vertex, until it meets the ground. No scan
            // window ends a face early, and no limit decides where it runs.
            let (lo, hi) = bounds(bed.points);
            let (lo, hi) = (lo - bed.half, hi + bed.half);
            let mut queue: VecDeque<[i32; 2]> = (lo.y.ceil() as i32..=hi.y.floor() as i32)
                .flat_map(|z| (lo.x.ceil() as i32..=hi.x.floor() as i32).map(move |x| [x, z]))
                .filter(|&[x, z]| bed.formation(DVec2::new(x.into(), z.into())).is_some())
                .collect();
            let mut seen: HashSet<[i32; 2]> = queue.iter().copied().collect();
            while let Some([x, z]) = queue.pop_front() {
                let p = DVec2::new(x.into(), z.into());
                if p.abs().max_element() > edge {
                    return Err(fail("would reach the map edge".into()));
                }
                let q = (p - land.origin).as_usizevec2();
                let i = q.y * land.stride + q.x;
                // A race joins the river and its faces end there: the river
                // keeps its own ground.
                let wet = |j: usize| land.water.as_ref().is_some_and(|w| w[j].depth > 0.);
                if race && wet(i) {
                    continue;
                }
                let h = f64::from(land.heights[i]);
                let level = bed.formation(p);
                if let Some(level) = level {
                    formations.push((work, i, level, [x, z]));
                }
                let target = bed.shape(p, h);
                if level.is_none() && target.is_none() {
                    // The face met the ground here.
                    continue;
                }
                for [dx, dz] in NEIGHBOURS {
                    if seen.insert([x + dx, z + dz]) {
                        queue.push_back([x + dx, z + dz]);
                    }
                }
                let Some(target) = target else {
                    continue;
                };
                // Cut and fill are measured against the designed surface at
                // each vertex: the level bed, or the face sloping off it. A
                // face deeper than its limit cannot meet the ground in time.
                let at = || format!("near [{x},{z}]");
                let limits = bed.limits;
                let (what, depth, limit) = if h > target {
                    ("cut", h - target, limits.max_cut)
                } else {
                    ("fill", target - h, limits.max_fill)
                };
                if depth > limit + 1e-6 {
                    return Err(fail(if level.is_some() {
                        format!(
                            "needs a {depth:.1} m {what} {}, over its {limit:.1} m limit",
                            at()
                        )
                    } else {
                        format!(
                            "{what} face would not meet the ground within its {limit:.1} m limit {}",
                            at()
                        )
                    }));
                }
                // A road never moves a vertex of a wet triangle, as for a bench.
                if !race
                    && [i - land.stride, i, i + land.stride]
                        .into_iter()
                        .any(|j| (j - 1..=j + 1).any(wet))
                {
                    return Err(fail(format!("would disturb the river bank {}", at())));
                }
                if self.fills.iter().any(|f| f.bounds().contains(p)) {
                    return Err(fail(format!("would disturb a retained fill {}", at())));
                }
                if let Some(other) = claimed.insert(i, work.mover()) {
                    return Err(fail(format!("would overlap {other} {}", at())));
                }
                heights[i] = target as f32;
            }
        }
        // Each bed's own formation must still be its level after every bed
        // is dug: a neighbour's face may not tilt it, whatever the order.
        for (work, i, level, [x, z]) in formations {
            if (f64::from(heights[i]) - level).abs() > 1e-4 {
                let other = claimed.get(&i).map_or(String::new(), Mover::to_string);
                return Err(format!(
                    "{other} would tilt {} near [{x},{z}]",
                    work.mover()
                ));
            }
        }
        // Each race holds its water over the ground it was cut into.
        for (work, bed) in &beds {
            let Work::Race { channel, .. } = work else {
                continue;
            };
            let samples = water.get_or_insert_with(|| vec![Sample::default(); heights.len()]);
            let reach = bed.half + 1.;
            let lo = bed.points.iter().copied().reduce(DVec2::min).unwrap() - reach;
            let hi = bed.points.iter().copied().reduce(DVec2::max).unwrap() + reach;
            for z in lo.y.ceil() as i32..=hi.y.floor() as i32 {
                for x in lo.x.ceil() as i32..=hi.x.floor() as i32 {
                    let p = DVec2::new(x.into(), z.into());
                    let q = (p - land.origin).as_usizevec2();
                    let i = q.y * land.stride + q.x;
                    if samples[i].depth > 0. || channel.nearest(p).1 > reach {
                        continue;
                    }
                    let sample = channel.water(p, heights[i]);
                    if sample.depth > 0.
                        || sample.depth > samples[i].depth
                        || samples[i].depth == 0.
                    {
                        samples[i] = sample;
                    }
                }
            }
        }
        self.moved = Arc::new(claimed);
        self.grid = Arc::new(Lattice::with_water(
            land.origin,
            land.stride - 1,
            0,
            heights,
            water,
        ));
        Ok(())
    }
}

impl Field {
    /// A cut bank is lined only where a dug channel displaced ground.
    /// The streamed lattice includes a halo, so look up the world vertex.
    pub(crate) fn race_cut(&self, p: glam::Vec3) -> bool {
        let q = (DVec2::new(p.x.into(), p.z.into()) - self.grid.origin).as_usizevec2();
        matches!(
            self.moved.get(&(q.y * self.grid.stride + q.x)),
            Some(Mover::Race(_))
        )
    }

    fn vertex(&self, i: usize) -> DVec2 {
        let stride = self.grid.stride;
        self.grid.origin + DVec2::new((i % stride) as f64, (i / stride) as f64)
    }

    /// The bed or race that moved ground something standing within
    /// `reach` of `line` rests on: any facet it touches has a corner
    /// within a cell diagonal of it.
    pub(crate) fn moved_near(&self, line: &[DVec2], reach: f64) -> Option<&Mover> {
        let reach = reach + std::f64::consts::SQRT_2;
        let near = |p: DVec2| {
            line.windows(2).any(|s| {
                let d = s[1] - s[0];
                let t = ((p - s[0]).dot(d) / d.length_squared().max(1e-12)).clamp(0., 1.);
                p.distance(s[0] + d * t) < reach
            }) || line.first().is_some_and(|&a| p.distance(a) < reach)
        };
        self.moved
            .iter()
            .find(|&(&i, _)| near(self.vertex(i)))
            .map(|(_, by)| by)
    }

    /// The bed or race that moved ground under `area`, a cell's corners
    /// included, other than those `allowed` there.
    pub(crate) fn moved_in(
        &self,
        area: crate::spatial::Rect,
        allowed: impl Fn(&Mover) -> bool,
    ) -> Option<&Mover> {
        let (frame, area) = (area.frame, area.local);
        let (min, max) = (area.min - 1., area.max + 1.);
        self.moved
            .iter()
            .filter(|(_, by)| !allowed(by))
            .find(|&(&i, _)| {
                let p = frame.local(self.vertex(i));
                p.cmpgt(min).all() && p.cmplt(max).all()
            })
            .map(|(_, by)| by)
    }
}
