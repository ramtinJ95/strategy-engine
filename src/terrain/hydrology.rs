//! Drain once at 4 m. Fit and contain the 1 m corridor before slicing
//! windows; no regional solve or read from a neighbouring mesh.
use super::relief::{noise, smooth};
use glam::{DVec2, IVec2, Vec2};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, HashMap},
};

const STEP: i32 = 4;
const ABSENT: u32 = u32::MAX;
const UNSEEN: u32 = ABSENT - 1;
pub(super) const MARGIN: f64 = 10.;
// Ten micrometres: enough for a signed bed and a depth rounded to f32.
const TOLERANCE: f64 = 1e-5;

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hydrology {
    pub spillway: Spillway,
    #[schemars(range(max = 100))]
    pub runoff_mm_day: u16,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Spillway {
    #[schemars(range(min = 1))]
    pub id: u32,
    /// World metres, on the four-metre drainage grid.
    pub at: [i32; 2],
    #[schemars(range(min = 50, max = 8000))]
    pub release_lps: u32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Sample {
    // Signed distance vertically to the water plane. Negative values
    // on the banks let the ground triangles clip the exact shoreline.
    pub depth: f32,
    pub current: Vec2,
    pub wetness: f32,
    pub discharge_lps: f32,
}

#[derive(Debug)]
struct Node {
    receiver: u32,
    spill_mm: i32,
    area: u32,
}

#[derive(Debug)]
pub(crate) struct Drainage {
    half: i32,
    stride: i32,
    nodes: Vec<Node>,
}

impl Drainage {
    fn point(&self, i: u32) -> DVec2 {
        let i = i as i32;
        DVec2::new((i % self.stride) as f64, (i / self.stride) as f64) * f64::from(STEP)
            - DVec2::splat(self.half.into())
    }

    /// Priority flood. Each newly discovered node drains to an already
    /// settled neighbour. Compare spill height, steps across a flat, then
    /// world row and column. The reverse order sums exact square metres.
    pub(super) fn solve(half: i32, sample: impl Fn(DVec2) -> Option<f32>) -> Self {
        let stride = 2 * half / STEP + 1;
        let count = (stride * stride) as u32;
        let mut graph = Self {
            half,
            stride,
            nodes: Vec::with_capacity(count as usize),
        };
        let mut queue = BinaryHeap::new();
        for i in 0..count {
            let at = graph.point(i);
            let height = sample(at);
            let spill_mm = (height.unwrap_or_default() * 1000.).round() as i32;
            let receiver = if height.is_none() {
                ABSENT
            } else if at.abs().max_element() == f64::from(half) {
                queue.push(Reverse((spill_mm, 0u32, i)));
                i
            } else {
                UNSEEN
            };
            graph.nodes.push(Node {
                receiver,
                spill_mm,
                area: if height.is_some() {
                    (STEP * STEP) as u32
                } else {
                    0
                },
            });
        }
        let mut order = Vec::new();
        while let Some(Reverse((head, steps, i))) = queue.pop() {
            order.push(i);
            let x = i as i32 % stride;
            let z = i as i32 / stride;
            for row in (z - 1).max(0)..=(z + 1).min(stride - 1) {
                for col in (x - 1).max(0)..=(x + 1).min(stride - 1) {
                    let j = (row * stride + col) as u32;
                    let n = &mut graph.nodes[j as usize];
                    if n.receiver == UNSEEN {
                        n.receiver = i;
                        let distance = if n.spill_mm > head { 0 } else { steps + 1 };
                        n.spill_mm = n.spill_mm.max(head);
                        queue.push(Reverse((n.spill_mm, distance, j)));
                    }
                }
            }
        }
        for i in order.into_iter().rev() {
            let n = &graph.nodes[i as usize];
            if n.receiver != i {
                let (to, area) = (n.receiver, n.area);
                graph.nodes[to as usize].area += area;
            }
        }
        graph
    }

    pub(crate) fn river(
        &self,
        plan: Hydrology,
        seed: u32,
        height: impl Fn(DVec2) -> f64,
    ) -> Result<River, String> {
        let Spillway {
            id,
            at: [x, z],
            release_lps,
        } = plan.spillway;
        if id == 0 || !(50..=8000).contains(&release_lps) || plan.runoff_mm_day > 100 {
            return Err(
                "spillway requires a positive id, release_lps 50..8000 and runoff_mm_day 0..100"
                    .into(),
            );
        }
        if [x, z]
            .iter()
            .any(|&v| v.unsigned_abs() >= self.half as u32 || v % STEP != 0)
        {
            return Err("spillway must lie inside the terrain on a 4 m grid point".into());
        }
        let mut i = ((z + self.half) / STEP * self.stride + (x + self.half) / STEP) as u32;
        let mut path = Vec::new();
        loop {
            let node = &self.nodes[i as usize];
            if node.receiver >= UNSEEN {
                return Err("spillway is in an excluded band or has no outlet".into());
            }
            // One mm over one square metre is one litre. Round only
            // after accumulation, not at every confluence.
            let daily = u64::from(node.area) * u64::from(plan.runoff_mm_day)
                + u64::from(release_lps) * 86400;
            let q = daily as f64 / 86400.;
            let head = f64::from(node.spill_mm) / 1000.;
            path.push(Station {
                at: self.point(i),
                head,
                q,
            });
            if i == node.receiver {
                break;
            }
            i = node.receiver;
        }
        // Stop in an inland basin. The remaining receiver chain routes
        // drainage beyond the visible reach, not a strip to the map edge.
        let inset = f64::from(self.half) - MARGIN - 2.;
        path.truncate(
            path.iter()
                .position(|s| s.at.abs().max_element() > inset)
                .unwrap_or(path.len()),
        );
        if path.len() < 4 {
            return Err("spillway needs three reaches inside the outlet setback".into());
        }
        let mut river = River::fit(path, seed, &height);
        river.contain(&height)?;
        river.check_profile(height)?;
        Ok(river)
    }
}

#[derive(Clone, Copy)]
struct Station {
    at: DVec2,
    head: f64,
    q: f64,
}

impl Station {
    fn between(self, b: Self, t: f64) -> Self {
        Self {
            at: self.at.lerp(b.at, t),
            head: self.head + (b.head - self.head) * t,
            q: self.q + (b.q - self.q) * t,
        }
    }
}

pub(crate) struct River {
    path: Vec<Station>,
    // Sparse rows in world (z, x) order, including both banks.
    corridor: BTreeMap<(i32, i32), (f32, Sample)>,
    seed: u32,
}

impl River {
    // A shallow source can encounter a local rise after projection onto
    // the 1 m facets, even though its 4 m receiver chain descends. Check
    // the actual rasterized stations with a single tile of scratch space,
    // also when baking out of core. Never publish a broken channel.
    fn check_profile(&self, height: impl Fn(DVec2) -> f64) -> Result<(), String> {
        // Check the final bed, including diagonal neighbours and clipped
        // banks. A centreline-only check misses water perched on a cliff.
        for (&(z, x), &(bed, sample)) in &self.corridor {
            if sample.depth <= 0. {
                continue;
            }
            let stage = f64::from(bed) + f64::from(sample.depth);
            for q in neighbours(IVec2::new(x, z)) {
                if !self
                    .corridor
                    .get(&(q.y, q.x))
                    .is_some_and(|&(y, s)| s.depth > 0. || f64::from(y) + TOLERANCE >= stage)
                {
                    return Err(format!("uncontained spillway near [{x},{z}]"));
                }
            }
        }
        let mut tile = None;
        let mut previous = f64::INFINITY;
        for s in &self.path {
            let origin = (s.at / 8.).floor() * 8.;
            if tile.as_ref().is_none_or(|(p, _)| *p != origin) {
                let mut bed: Vec<_> = (0..81)
                    .map(|k| height(origin + DVec2::new((k % 9).into(), (k / 9).into())) as f32)
                    .collect();
                let water = self.carve(origin, 9, &mut bed);
                tile = Some((
                    origin,
                    super::Lattice::with_water(origin, 8, 0, bed, Some(water)),
                ));
            }
            let water = tile.as_ref().unwrap().1.water_at(s.at);
            match water.surface_elevation {
                Some(y) if y <= previous + TOLERANCE => previous = y,
                _ => {
                    return Err(format!(
                        "spillway cannot sustain a descending channel near [{:.1},{:.1}]",
                        s.at.x, s.at.y
                    ));
                }
            }
        }
        Ok(())
    }

    fn fit(mut path: Vec<Station>, seed: u32, height: impl Fn(DVec2) -> f64) -> Self {
        // Break up straight runs on gentle ground, then cut corners
        // twice (quadratic B-spline, roughly one sample per metre).
        let mut curve = path.clone();
        for (i, p) in path.windows(3).enumerate() {
            let chord = p[2].at - p[0].at;
            let grade = (p[0].head - p[2].head) / chord.length();
            let wander = noise(seed ^ 0x7d13, p[1].at, 10.) * 2. * (1. - smooth(grade * 5.));
            curve[i + 1].at += chord.normalize().perp() * wander;
        }
        for _ in 0..2 {
            path.clear();
            path.push(curve[0]);
            for p in curve.windows(2) {
                for t in [0.25, 0.75] {
                    path.push(p[0].between(p[1], t));
                }
            }
            path.push(*curve.last().unwrap());
            std::mem::swap(&mut curve, &mut path);
        }
        path = curve;
        // The graph's spill heights would require dams. Cut a lower
        // profile, limited by low ground on either side of the stream.
        // The two sweeps impose a downstream fall and limit cascades
        // without ever lifting water above the local control height.
        let end = path.len() - 1;
        let source = path[0].at;
        for station in &mut path {
            let p = station.at.round();
            let mut low = height(p);
            let mut throat = low;
            for z in -5..=5 {
                for x in -5..=5 {
                    if x * x + z * z <= 25 {
                        let at = p + DVec2::new(x.into(), z.into());
                        let y = height(at);
                        low = low.min(y);
                        if station.at.distance_squared(at) <= 2.5 * 2.5 {
                            throat = throat.min(y);
                        }
                    }
                }
            }
            // Fit the narrow spring to the lowest bank around the core,
            // then widen the control section downstream. Never drape a
            // cross-section over individual ground heights.
            let incised = smooth(station.at.distance(source) / 18.);
            station.head = (throat - 0.08) * (1. - incised) + (low - 0.45) * incised;
        }
        let fall = (0.65 / end as f64).min(0.005);
        for i in 1..=end {
            path[i].head = path[i].head.min(path[i - 1].head - fall);
        }
        for i in (0..end).rev() {
            let length = path[i].at.distance(path[i + 1].at);
            let drop = if i + 18 >= end && i > end / 3 {
                0.
            } else {
                length * (0.25 + 2. * (1. - smooth(path[i].at.distance(source) / 18.)))
            };
            path[i].head = path[i].head.min(path[i + 1].head + drop);
        }
        Self {
            path,
            corridor: BTreeMap::new(),
            seed,
        }
    }

    fn channel(&self, at: DVec2, land: &mut f32, reach: usize, t: f64, d: f64) -> Sample {
        let (a, b) = (self.path[reach], self.path[reach + 1]);
        let s = a.between(b, t);
        let delta = b.at - a.at;
        let grade = (a.head - b.head) / delta.length();
        let rapids = smooth(grade / 0.18);
        let from = s.at.distance(self.path[0].at);
        let to = s.at.distance(self.path.last().unwrap().at);
        let flow = (s.q * 0.001).sqrt();
        let broad = noise(self.seed ^ 0x1ba5, at, 6.);
        let grit = noise(self.seed ^ 0xcd49, at, 2.);
        let softness = 1. + 0.38 * broad + 0.22 * grit;
        let spring = 1. - smooth(from / 16.);
        let lake = (1. - smooth((to - 10.) / 12.)) * smooth(from / 12.);
        let hollow = 1. - smooth(from / 3.);
        let radius = (1.65 + 0.85 * flow + 0.56 * smooth(from / 26.) - 0.52 * rapids
            + 0.6 * broad * (1. - rapids)
            - spring * 0.9
            + hollow * 1.35)
            .clamp(1.05, 4.5);
        let depth =
            (0.38 + flow * 0.19 - rapids * 0.05) * (1. - spring) + spring * (0.16 + hollow * 0.19);
        let r = d / (radius * softness).max(1.3);
        // A broad fold into the original slope, then a rounded
        // thalweg. The shoreline is the intersection with the fitted
        // water level, never a fixed offset or a raised rim.
        let native = f64::from(*land);
        let rise = (native - s.head).max(0.);
        let valley = 1. - smooth(d / MARGIN);
        let fold = 0.6 * rise;
        let channel = fold + (rise - fold + depth) * (-r * r).exp();
        // The last reaches spread into one level, elongated basin.
        // A shallow, weathered shelf floods first on the low side.
        let outlet = at - self.path.last().unwrap().at;
        let end = self.path.len() - 1;
        let excess = outlet
            .dot((self.path[end].at - self.path[end - 1].at).normalize())
            .max(0.);
        let shelf = (rise * 0.69 + 0.87 + 0.22 * broad + 0.09 * grit)
            * (1. - smooth((d + 0.45 * excess - 2. - 1.8 * broad - 0.6 * grit) / 7.));
        // Keep a connected core even on steep diagonal facets. Both
        // channel and shelf meet the exterior with zero cut and slope.
        let core = (rise + 0.35 * depth) * (1. - smooth((d - 0.75) / 0.75));
        let edge = MARGIN - d;
        let cut = (valley * channel)
            .max(lake * shelf * smooth(edge / 5.))
            .max(core)
            .min(0.10 * edge * edge * (1. + 0.10 * edge));
        *land = (native - cut) as f32;
        let submergence = s.head - f64::from(*land);
        let damp = 1. - smooth(-submergence / (0.62 + 0.18 * flow));
        let spread = 1. - smooth((d - radius - lake * 4.) / 3.);
        let wetness = damp * spread * (0.65 + 0.18 * flow).min(1.);
        let speed = s.q * 0.001 / (4. / 3. * radius * depth);
        Sample {
            depth: submergence as f32,
            current: (delta.normalize() * speed * smooth(to / 6.)).as_vec2(),
            wetness: wetness as f32,
            discharge_lps: s.q as f32,
        }
    }

    fn sections(&self) -> HashMap<IVec2, (f64, usize, f64)> {
        // Visit reaches in flow order; exact ties belong to the upstream
        // reach. Only the support of the path needs 1 m scratch space.
        let mut nearest = HashMap::new();
        for i in 0..self.path.len() - 1 {
            let (a, b) = (self.path[i], self.path[i + 1]);
            let delta = b.at - a.at;
            let min = a.at.min(b.at) - DVec2::splat(MARGIN);
            let max = a.at.max(b.at) + DVec2::splat(MARGIN);
            for z in min.y.ceil() as i32..=max.y.floor() as i32 {
                for x in min.x.ceil() as i32..=max.x.floor() as i32 {
                    let at = DVec2::new(x.into(), z.into());
                    let t = ((at - a.at).dot(delta) / delta.length_squared()).clamp(0., 1.);
                    let d = a.at.lerp(b.at, t).distance(at);
                    if d < MARGIN {
                        let old = nearest.entry(IVec2::new(x, z)).or_insert((d, i, t));
                        if d < old.0 {
                            *old = (d, i, t);
                        }
                    }
                }
            }
        }
        nearest
    }

    fn contain(&mut self, height: impl Fn(DVec2) -> f64) -> Result<(), String> {
        let source = self.path[0].at;
        // The spring must open downhill on the original 1 m facet.
        if height(self.path[1].at) > height(source) + TOLERANCE {
            return Err("spillway cannot sustain a descending channel at the spring".into());
        }
        struct Point {
            native: f32,
            bed: f32,
            sample: Sample,
            stage: f64,
            filled: bool,
        }
        let mut points: HashMap<_, _> = self
            .sections()
            .into_iter()
            .map(|(p, (d, i, t))| {
                let at = p.as_dvec2();
                let native = height(at) as f32;
                let mut bed = native;
                let sample = self.channel(at, &mut bed, i, t, d);
                let stage = self.path[i].between(self.path[i + 1], t).head;
                (
                    p,
                    Point {
                        native,
                        bed,
                        sample,
                        stage,
                        filled: false,
                    },
                )
            })
            .collect();
        // Only flood from the spring, across shared grid edges. A low
        // point behind a dry ridge does not belong to this body of water.
        // A bank can be cut back less, but cannot be built up as a dam.
        let mut stack = vec![source.as_ivec2()];
        while let Some(p) = stack.pop() {
            let Some(point) = points.get(&p) else {
                continue;
            };
            if point.filled
                || point.sample.depth <= 0.
                || !neighbours(p).all(|q| {
                    points
                        .get(&q)
                        .is_some_and(|n| f64::from(n.native) >= point.stage)
                })
            {
                continue;
            }
            points.get_mut(&p).unwrap().filled = true;
            stack.extend([p + IVec2::X, p - IVec2::X, p + IVec2::Y, p - IVec2::Y]);
        }
        for (&p, point) in &points {
            let mut sample = point.sample;
            let mut bed = point.bed;
            if point.filled {
                let surface = f64::from(bed) + f64::from(sample.depth);
                if (surface - point.stage).abs() > TOLERANCE
                    || surface > self.path[0].head + TOLERANCE
                {
                    return Err(format!("invalid spillway stage at {p:?}"));
                }
            } else {
                let bank = neighbours(p)
                    .filter_map(|q| points.get(&q).filter(|n| n.filled))
                    .map(|n| n.stage as f32)
                    .fold(f32::NEG_INFINITY, f32::max);
                if sample.depth > 0. {
                    bed = point.native;
                    sample.wetness = 0.;
                }
                bed = bed.max(bank);
                sample.depth = (point.stage as f32 - bed).min(0.);
            }
            self.corridor.insert((p.y, p.x), (bed, sample));
        }
        Ok(())
    }

    pub(crate) fn carve(&self, origin: DVec2, stride: usize, heights: &mut [f32]) -> Vec<Sample> {
        let mut water = vec![Sample::default(); heights.len()];
        let [x, z] = origin.as_ivec2().to_array();
        for row in 0..stride {
            let j = z + row as i32;
            for (&(_, i), &(bed, sample)) in self.corridor.range((j, x)..(j, x + stride as i32)) {
                let k = row * stride + (i - x) as usize;
                heights[k] = bed;
                water[k] = sample;
            }
        }
        water
    }
}

fn neighbours(p: IVec2) -> impl Iterator<Item = IVec2> {
    (-1..=1).flat_map(move |z| (-1..=1).map(move |x| p + IVec2::new(x, z)))
}

#[cfg(test)]
mod tests;
