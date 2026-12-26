//! Drain once at 4 m. Fit and contain the 1 m corridor before slicing
//! windows; no regional solve or read from a neighbouring mesh.
mod bank;
mod current;
mod paint;
use super::relief::{noise, smooth};
use crate::basis::segment_fraction;
use bank::neighbours;
use glam::{DVec2, IVec2, Vec2};
pub use paint::{INPUTS as PAINTABLE, Paint, Stroke};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, HashMap},
};

const STEP: i32 = 4;
const ABSENT: u32 = u32::MAX;
const UNSEEN: u32 = ABSENT - 1;
const PROFILE_COUNT: usize = 8;
const REFERENCE_LPS: f64 = 1450.;
const MIN_LPS: u32 = 50;
const MAX_LPS: u32 = 8000;
pub(super) const MARGIN: f64 = 10.;
// Ten micrometres: enough for a signed bed and a depth rounded to f32.
const TOLERANCE: f64 = 1e-5;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(try_from = "Wire", into = "Wire")]
pub struct Hydrology {
    pub spillway: Spillway,
    pub water: WaterInput,
    /// Local multipliers on the land's inputs; blank by default.
    pub paint: Paint,
}

/// How the land's water reaches the river, in mm/day, 0..100.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WaterInput {
    /// Runoff given directly: every square metre sheds the same.
    Runoff(u16),
    /// Rain. Soil soaks up part of it, more on gentle and older land, and
    /// only the rest runs off.
    Rainfall(u16),
}

/// A plan on the wire names exactly one water input.
#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    spillway: Spillway,
    /// Direct runoff, the same on every square metre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(max = 100))]
    runoff_mm_day: Option<u16>,
    /// Rain on the land; soil from slope and landscape age soaks part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(max = 100))]
    rainfall_mm_day: Option<u16>,
    /// Painted cells per input ("rain", "soak"): [column, row, percent] on
    /// a 24 × 24 grid of 16 m cells over a 384 m map, from its northwest.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    paint: paint::Wire,
}

impl TryFrom<Wire> for Hydrology {
    type Error = String;

    fn try_from(wire: Wire) -> Result<Self, Self::Error> {
        let water = match (wire.runoff_mm_day, wire.rainfall_mm_day) {
            (Some(mm), None) => WaterInput::Runoff(mm),
            (None, Some(mm)) => WaterInput::Rainfall(mm),
            _ => return Err("hydrology needs one of runoff_mm_day or rainfall_mm_day".into()),
        };
        // Refused on every load path, before anything is baked or hashed.
        if water.mm_day() > 100 {
            return Err("hydrology water must be 0..100 mm/day".into());
        }
        Ok(Self {
            spillway: wire.spillway,
            water,
            paint: Paint::read(wire.paint)?,
        })
    }
}

impl From<Hydrology> for Wire {
    fn from(plan: Hydrology) -> Self {
        let (runoff_mm_day, rainfall_mm_day) = match plan.water {
            WaterInput::Runoff(mm) => (Some(mm), None),
            WaterInput::Rainfall(mm) => (None, Some(mm)),
        };
        Self {
            spillway: plan.spillway,
            runoff_mm_day,
            rainfall_mm_day,
            paint: plan.paint.write(),
        }
    }
}

impl JsonSchema for Hydrology {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Hydrology".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        Wire::json_schema(generator)
    }
}

impl WaterInput {
    pub fn mm_day(self) -> u16 {
        let (Self::Runoff(mm) | Self::Rainfall(mm)) = self;
        mm
    }
}

impl Hydrology {
    /// Water on `p` in mm/day as painted, before the soil soaks any.
    pub(crate) fn rain_mm(&self, p: DVec2) -> f64 {
        f64::from(self.water.mm_day()) * self.percent(paint::RAIN, p) / 100.
    }

    /// The soil's own soak at `p`, scaled by its paint, in mm/day.
    pub(crate) fn soak_mm(&self, soil: u16, p: DVec2) -> f64 {
        f64::from(soil) * self.percent(paint::SOAK, p) / 100.
    }

    /// Paint as drainage applies it: at the 4 m node nearest `p`, the
    /// node `Drainage::soak_mm` reads. Paint exists only on a 384 m map.
    fn percent(&self, input: usize, p: DVec2) -> f64 {
        let (half, step) = (f64::from(paint::SIDE / 2), f64::from(STEP));
        let node = ((p + half) / step).round() * step - half;
        self.paint.percent(input, node) as f64
    }
}

/// Daily drainage of one metre of soil, in mm of rain.
const SOAK_PER_METRE: f32 = 40.;

/// The rain a 4 m cell soaks up per day. Creep thickens soil like a
/// diffusion length, with the square root of age (m²); steep ground sheds
/// it. Young rock still holds a thin skin.
fn soak_mm_day(base_depth: f32, slope: f32) -> u16 {
    let depth_m = base_depth / (1. + (slope / 0.5).powi(2));
    (depth_m * SOAK_PER_METRE).round() as u16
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
    soak_mm: u16,
}

#[derive(Debug)]
pub(crate) struct Drainage {
    half: i32,
    stride: i32,
    pass: i32,
    /// Landscape age (m² of creep), which sets the soil.
    age: f32,
    nodes: Vec<Node>,
    /// Outlets first; every node after its receiver.
    order: Vec<u32>,
    // Same immutable terrain and pass, including after a release edit.
    flank: std::sync::OnceLock<Box<Drainage>>,
}
// The fit runs only on edits or during a bake. Count deterministic
// units of work across all profiles, not milliseconds on one machine.
#[derive(Debug)]
struct Work {
    attempts: usize,
    // Peak per profile, and whole-solve totals including rejected trials.
    floods: usize,
    relaxations: usize,
    visits: usize,
    cones: usize,
    total_visits: usize,
    total_cones: usize,
    samples: usize,
    side: usize,
    // Soft limits charge optional geometry to the same counters but
    // reserve a full edit profile in both whole-solve budgets.
    refining: bool,
}

const EXHAUSTED: &str = "spillway cannot sustain a descending channel: fit work limit exceeded";

impl Work {
    fn new(half: i32) -> Self {
        Self {
            attempts: 0,
            floods: 0,
            relaxations: 0,
            visits: 0,
            cones: 0,
            total_visits: 0,
            total_cones: 0,
            samples: 0,
            side: 2 * half as usize,
            refining: false,
        }
    }

    fn attempt(&mut self) -> Result<(), String> {
        // Reserve one additional attempt for release pricing or crest diagnosis.
        if self.attempts == PROFILE_COUNT + 1 {
            return Err(EXHAUSTED.into());
        }
        if self.attempts != 0 {
            self.visits = 0;
            self.cones = 0;
        }
        self.attempts += 1;
        Ok(())
    }

    fn walk(&mut self, n: usize) -> Result<(), String> {
        let (profile, total) = if self.refining {
            (1920, 4096)
        } else {
            (2048, 6912)
        };
        if self.visits + n > profile * self.side || self.total_visits + n > total * self.side {
            return Err(EXHAUSTED.into());
        }
        self.visits += n;
        self.floods = self.floods.max(self.visits);
        self.total_visits += n;
        Ok(())
    }

    fn flood(&mut self) -> Result<(), String> {
        self.walk(1)
    }

    fn sample(&mut self) -> Result<(), String> {
        self.walk(1)?;
        self.samples += 1;
        Ok(())
    }

    fn relax(&mut self) -> Result<(), String> {
        let (profile, total) = if self.refining {
            (512, 640)
        } else {
            (768, 1408)
        };
        if self.cones >= profile * self.side || self.total_cones >= total * self.side {
            return Err(EXHAUSTED.into());
        }
        self.cones += 1;
        self.relaxations = self.relaxations.max(self.cones);
        self.total_cones += 1;
        Ok(())
    }
}

impl Drainage {
    fn point(&self, i: u32) -> DVec2 {
        let i = i as i32;
        DVec2::new((i % self.stride) as f64, (i / self.stride) as f64) * f64::from(STEP)
            - DVec2::splat(self.half.into())
    }

    /// The soak the 4 m cell nearest `p` subtracts from rain, in mm/day;
    /// None off the graph and on the level pass.
    pub(crate) fn soak_mm(&self, p: DVec2) -> Option<u16> {
        let [x, z] = ((p + f64::from(self.half)) / f64::from(STEP))
            .round()
            .to_array()
            .map(|c| c as i32);
        if !(0..self.stride).contains(&x) || !(0..self.stride).contains(&z) {
            return None;
        }
        let node = &self.nodes[(z * self.stride + x) as usize];
        (node.receiver != ABSENT).then_some(node.soak_mm)
    }

    /// Priority flood. Each newly discovered node drains to an already
    /// settled neighbour. Compare spill height, steps across a flat, then
    /// world row and column. The reverse order sums exact square metres.
    pub(super) fn solve(
        half: i32,
        pass: i32,
        age: f32,
        sample: impl Fn(DVec2) -> Option<f32>,
    ) -> Self {
        let stride = 2 * half / STEP + 1;
        let count = (stride * stride) as u32;
        let mut graph = Self {
            half,
            stride,
            pass,
            age,
            nodes: Vec::with_capacity(count as usize),
            order: Vec::new(),
            flank: std::sync::OnceLock::new(),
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
                soak_mm: 0,
            });
        }
        // Soil follows the land before any flat is flooded level.
        let base_depth = 0.1 + 0.25 * age.sqrt();
        let card_run = STEP as f32;
        let diag_run = (STEP as f32) * 2.0_f32.sqrt();
        for i in 0..count as i32 {
            let (x, z) = (i % stride, i / stride);
            let here = graph.nodes[i as usize].spill_mm;
            let mut slope = 0f32;
            for row in (z - 1).max(0)..=(z + 1).min(stride - 1) {
                let dz = row != z;
                let row_off = row * stride;
                for col in (x - 1).max(0)..=(x + 1).min(stride - 1) {
                    let dx = col != x;
                    if !dz && !dx {
                        continue;
                    }
                    let n = &graph.nodes[(row_off + col) as usize];
                    if n.receiver != ABSENT {
                        let run = if dz && dx { diag_run } else { card_run };
                        slope = slope.max((n.spill_mm - here).abs() as f32 / 1000. / run);
                    }
                }
            }
            graph.nodes[i as usize].soak_mm = soak_mm_day(base_depth, slope);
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
        for &i in order.iter().rev() {
            let n = &graph.nodes[i as usize];
            if n.receiver != i {
                let (to, area) = (n.receiver, n.area);
                graph.nodes[to as usize].area += area;
            }
        }
        graph.order = order;
        graph
    }

    /// Hundredths of a litre a day reaching each node: water the soil did
    /// not soak up on its own cell and every cell draining into it, each
    /// input scaled by its paint. Direct runoff soaks nothing.
    fn rain_litres(&self, plan: Hydrology) -> Vec<u64> {
        let cell = u64::from((STEP * STEP) as u32);
        let soaks = matches!(plan.water, WaterInput::Rainfall(_));
        let mut litres: Vec<u64> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| match n.receiver {
                ABSENT | UNSEEN => 0,
                _ => {
                    let at = |k| plan.paint.percent(k, self.point(i as u32));
                    let rain = u64::from(plan.water.mm_day()) * at(paint::RAIN);
                    let soak = if soaks {
                        u64::from(n.soak_mm) * at(paint::SOAK)
                    } else {
                        0
                    };
                    cell * rain.saturating_sub(soak)
                }
            })
            .collect();
        for &i in self.order.iter().rev() {
            let to = self.nodes[i as usize].receiver;
            if to != i {
                litres[to as usize] += litres[i as usize];
            }
        }
        litres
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
        if id == 0 || !(MIN_LPS..=MAX_LPS).contains(&release_lps) || plan.water.mm_day() > 100 {
            return Err(
                "spillway requires a positive id, release_lps 50..8000 and water 0..100 mm/day"
                    .into(),
            );
        }
        if [x, z]
            .iter()
            .any(|&v| v.unsigned_abs() >= self.half as u32 || v % STEP != 0)
        {
            return Err("spillway must lie inside the terrain on a 4 m grid point".into());
        }
        let path = self.course(plan, &height)?;
        self.fit_course(path, release_lps, seed, height, &mut Work::new(self.half))
    }

    fn course(
        &self,
        plan: Hydrology,
        height: &impl Fn(DVec2) -> f64,
    ) -> Result<Vec<Station>, String> {
        let mut path = self.receivers(plan)?;
        // A flat reaching the excluded strip may be held up only by
        // the exclusion itself. If even the deepest outlet would leave
        // it flooded there, route on the interior side of the pass flank.
        let band = f64::from(self.pass) + MARGIN + 2.;
        let interior = band + f64::from(2 * STEP);
        if path[0].at.x.abs() >= interior
            && path
                .iter()
                .any(|s| s.at.x.abs() < band + f64::from(STEP) && s.head - height(s.at) > 3.1)
        {
            let flank = self.flank.get_or_init(|| {
                Box::new(Self::solve(self.half, self.pass, self.age, |p| {
                    (p.x.abs() >= interior).then(|| height(p) as f32)
                }))
            });
            path = flank.receivers(plan)?;
        }
        Ok(path)
    }

    fn receivers(&self, plan: Hydrology) -> Result<Vec<Station>, String> {
        let Spillway {
            at: [x, z],
            release_lps,
            ..
        } = plan.spillway;
        let mut i = ((z + self.half) / STEP * self.stride + (x + self.half) / STEP) as u32;
        if !plan.paint.is_blank() && self.half * 2 != i32::from(paint::SIDE) {
            return Err(format!("paint needs a {} m map", paint::SIDE));
        }
        // Unpainted runoff keeps its exact drained-area sum.
        let rain = match plan.water {
            WaterInput::Runoff(_) if plan.paint.is_blank() => Vec::new(),
            _ => self.rain_litres(plan),
        };
        let mut path = Vec::new();
        loop {
            let node = &self.nodes[i as usize];
            if node.receiver >= UNSEEN {
                return Err("spillway is in an excluded band or has no outlet".into());
            }
            // One mm over one square metre is one litre. Round only
            // after accumulation, not at every confluence.
            let runoff = match rain.get(i as usize) {
                Some(&centilitres) => centilitres / 100,
                None => u64::from(node.area) * u64::from(plan.water.mm_day()),
            };
            let daily = runoff + u64::from(release_lps) * 86400;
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
        // Seek a receiving bed that can be cut below base level. Keep
        // following receivers on the outer flank, leaving room for the
        // last four metres of shore. The fit verifies the actual low.
        let inset = f64::from(self.half) - MARGIN - 2.;
        let limit = f64::from(self.half - STEP);
        let mut n = path
            .iter()
            .position(|s| s.at.abs().max_element() > inset)
            .unwrap_or(path.len())
            .max(4);
        if path.len() < n
            || path[0].at.abs().max_element() > inset
            || path[..n].iter().any(|s| s.at.abs().max_element() > limit)
        {
            return Err("spillway needs three reaches inside the outlet setback".into());
        }
        while n < path.len() && path[n - 1].head > 2.3 && path[n].at.abs().max_element() <= limit {
            n += 1;
        }
        path.truncate(n);

        // Keep a steep final step normal to the frame, so the bank
        // does not spill down the flank beside a diagonal outlet.
        if path[n - 1].at.abs().max_element() == limit && path[n - 2].at.abs().max_element() < limit
        {
            let outer = path[n - 1].at.abs();
            if outer.x > outer.y {
                path[n - 1].at.y = path[n - 2].at.y;
            } else {
                path[n - 1].at.x = path[n - 2].at.x;
            }
        }
        Ok(path)
    }

    fn fit_course(
        &self,
        mut path: Vec<Station>,
        release: u32,
        seed: u32,
        height: impl Fn(DVec2) -> f64,
        work: &mut Work,
    ) -> Result<River, String> {
        // The fit is stateless: every edit must choose the same
        // control profile as a bake of this spring at 1,450 L/s.
        let change = f64::from(release) - REFERENCE_LPS;
        let outlet_flow = path.last().unwrap().q;
        work.walk(path.len())?;
        for s in &mut path {
            // Recover integer litres/day before subtraction so rounding the
            // requested discharge cannot perturb the reference solve.
            s.q = ((s.q * 86400.).round() - change * 86400.) / 86400.;
        }
        let source = path[0].at;
        // Probe the first metre, not the sign of the very first facet.
        // Small surface grit fits under a shallow cut. The finished
        // profile, including the spring, must still drain at every station.
        let first = source + (path[1].at - source).normalize();
        if height(first) > height(source) + 0.14 {
            return Err("spillway cannot sustain a descending channel at the spring".into());
        }
        // Try both lake profiles before any drainage cut. Only the
        // last-resort sill depth depends on the original hollow.
        // Then vary bend smoothing, vertical fit and sill depth. Never
        // move an endpoint or drop a receiver.
        let deep = path.iter().any(|s| s.head - height(s.at) > 2.3);
        let meander = !deep && Self::room_for_bends(&path);
        let path_end_high =
            path.last().unwrap().at.abs().max_element() == f64::from(self.half - STEP);
        let mut candidate = path.clone();
        let mut reason = None;
        // When the reference is lake-free only, a failed release
        // can try the remaining cuts, but cannot create a new lake.
        let mut retry = false;
        use Outlet::{Channel, Lake};
        let profiles: [_; PROFILE_COUNT] = [
            (0.65, 1.8, Lake(1.4), false),
            (0.65, 1.8, Lake(1.85), false),
            (0., 1.8, Channel(2.5), true),
            (0., 1.8, Channel(2.), true),
            (0.7, 2.8, Channel(1.8), false),
            (0.65, 1.3, Channel(2.3), false),
            (0., 1.75, Channel(3.1), false),
            // Last resort in a deep hollow: lower the sill instead
            // of allowing a perched flood to engulf the side valley.
            (0., 2.4, Channel(if deep { 3.5 } else { 2.5 }), false),
        ];
        // Deepen is a channel bed; it must never bypass the lake requirement.
        assert!(matches!(profiles.last(), Some((_, _, Channel(_), _))));
        for (bend, cap, outlet, wander) in profiles {
            work.attempt()?;
            work.walk(path.len())?;
            for j in 1..path.len() - 1 {
                candidate[j].at = path[j]
                    .at
                    .lerp((path[j - 1].at + path[j + 1].at) / 2., bend);
            }
            let fit = |bed, direction: Option<f64>, work: &mut Work| -> Result<_, FitError> {
                let mut stations = candidate.clone();
                if let Some(sign) = direction {
                    work.walk(stations.len())?;
                    self.meander(&mut stations, seed, &height, sign);
                }
                let mut river = River::fit(
                    stations,
                    seed,
                    &height,
                    cap,
                    wander && direction.is_none(),
                    outlet,
                    work,
                )?;
                if retry {
                    river.apply_release(change, outlet_flow);
                }
                let complete = river.complete(&height, self.half, self.pass, bed, work)?;
                Ok(complete.map(|fit| (river, fit)))
            };
            let bed = if matches!(outlet, Lake(_)) {
                Bed::Lake
            } else {
                Bed::Channel
            };
            // Only a failed final reference may deepen its first tight section.
            // fit has dropped the failed corridor. Rebuild from the same stations
            // without resetting this profile's counters or spending the edit slot.
            let mut result = match fit(bed, None, work) {
                Err(FitError {
                    throat: Some(at),
                    reason,
                }) if !retry && work.attempts == profiles.len() => {
                    work.walk(path.len())?;
                    match fit(Bed::Deepen(at), None, work) {
                        Ok(Some(fit)) => Ok(Some(fit)),
                        Err(e) if e.reason == EXHAUSTED => return Err(e.reason),
                        _ => Err(reason),
                    }
                }
                other => other.map_err(|e| e.reason),
            };
            // The course belongs to the terrain. Before pricing *any* edit,
            // prove the same bend at reference flow and at both legal limits.
            // Failed trials spend this profile's work, never the edit slot.
            let mut capacity = None;
            if !retry
                && meander
                && (wander || matches!(outlet, Lake(_)))
                && let Ok(Some((river, proof))) = &mut result
            {
                work.refining = true;
                // If the outside bank is tight, try a gentler opposite bend.
                for sign in [1., -0.75] {
                    let Ok(Some((bend, reference))) = fit(bed, Some(sign), work) else {
                        continue;
                    };
                    if reference.footprint != proof.footprint {
                        continue;
                    }
                    let mut endpoint = |limit| {
                        let mut test = bend.at_release(limit);
                        let fit = test
                            .complete(&height, self.half, self.pass, Bed::Channel, work)
                            .ok()??;
                        (fit.footprint == proof.footprint).then_some((test, fit.transport))
                    };
                    let Some(high) = endpoint(MAX_LPS) else {
                        continue;
                    };
                    let Some(low) = endpoint(MIN_LPS) else {
                        continue;
                    };
                    if matches!(release, MIN_LPS | MAX_LPS) {
                        work.refining = false;
                        work.attempt()?;
                        return Ok(if release == MIN_LPS { low.0 } else { high.0 });
                    }
                    *river = bend;
                    *proof = reference;
                    capacity = Some(high);
                    break;
                }
                work.refining = false;
            }
            match result {
                Ok(None) => continue,
                Ok(Some((_, fit))) if retry && !fit.footprint.is_empty() => continue,
                Ok(Some((river, _))) if retry || change == 0. => return Ok(river),
                Ok(Some((
                    mut river,
                    Completed {
                        transport,
                        footprint,
                    },
                ))) => {
                    // Price the requested release against the first valid reference.
                    // Keep the accepted geometry until a narrower bed proves viable.
                    let bed = std::mem::take(&mut river.corridor);
                    let lakes = river.lakes.clone();
                    work.attempt()?;
                    river.apply_release(change, outlet_flow);
                    river.recess_spring(change);
                    let failure = match river.complete(
                        &height,
                        self.half,
                        self.pass,
                        Bed::Channel,
                        work,
                    ) {
                        Ok(Some(fit)) if fit.footprint == footprint => return Ok(river),
                        Ok(_) => String::from(
                            "spillway cannot sustain a descending channel: release would change the lake footprint",
                        ),
                        Err(e) if e.reason == EXHAUSTED => return Err(e.reason),
                        Err(e) => e.reason,
                    };
                    if change < 0. {
                        river.corridor = bed;
                        river.lakes = lakes;
                        transport.reduce(&mut river, change, work)?;
                        return Ok(river);
                    }
                    // A narrower intermediate cut may fail even when both
                    // extremes fit. Reprice the proven wider bed on these
                    // same stations, never switch back to another course.
                    if let Some((mut high, transport)) = capacity {
                        let reduction = f64::from(release) - f64::from(MAX_LPS);
                        high.apply_release(reduction, outlet_flow);
                        transport.reduce(&mut high, reduction, work)?;
                        return Ok(high);
                    }
                    if !footprint.is_empty() {
                        return Err(format!(
                            "{failure}; release does not fit the reference course"
                        ));
                    }
                    retry = true;
                    reason = Some(failure);
                }
                Err(e) if e == EXHAUSTED => return Err(e),
                // Prefer a diagnosed conflict between two reaches
                // over a generic failure on a previous profile.
                Err(e) if e.contains("section") || e.contains("cross-channel") => reason = Some(e),
                Err(e) => {
                    reason.get_or_insert(e);
                }
            }
        }
        let mut reason = reason.expect("always try the channel profiles");
        // Diagnose a blocked crest separately from a leaking lake.
        if !retry && !reason.contains("cut exceeds") {
            work.attempt()?;
            let drained = River::fit(path, seed, &height, 1.8, true, Channel(f64::INFINITY), work)?;
            if drained.sections(work)?.into_iter().any(|(at, (d, j, t))| {
                d <= bank::CORE
                    && height(at.as_dvec2()) - drained.path[j].between(drained.path[j + 1], t).head
                        > bank::MAX_CUT
            }) {
                reason.push_str("; without ponding the cut exceeds 4.5 m");
            }
        }
        if path_end_high {
            reason.push_str("; no low terminal basin fits on the outer flank");
        }
        Err(reason)
    }

    // Allow two typical wavelengths within two metres of base level.
    // Keep valleys that already take a circuitous route to the outlet.
    fn room_for_bends(path: &[Station]) -> bool {
        let mut length = 0.;
        let mut lowland = 0.;
        for pair in path.windows(2) {
            let d = pair[0].at.distance(pair[1].at);
            length += d;
            if pair[0].head <= 2. {
                lowland += d;
            }
        }
        lowland >= 80. && length < 1.6 * path[0].at.distance(path.last().unwrap().at)
    }

    fn meander(&self, path: &mut [Station], seed: u32, height: &impl Fn(DVec2) -> f64, sign: f64) {
        let source = path[0].at;
        let outlet = path.last().unwrap().at;
        let mut phase = noise(seed, source, 17.);
        let mut prev = path[0];
        for i in 1..path.len() - 1 {
            let here = path[i];
            let at = here.at;
            let next = path[i + 1];
            // One half-turn per 14–26 m along the unshifted valley.
            phase += at.distance(prev.at) / (20. + 6. * noise(seed ^ 0x7d13, at, 19.));
            let chord = next.at - prev.at;
            let grade = (prev.head - next.head) / chord.length();
            let bend = 2. * smooth((phase.rem_euclid(2.) - 1.).abs()) - 1.;
            // Fade into steep reaches and the fixed spring and outlet.
            let inset = f64::from(self.half - STEP) - at.abs().max_element();
            let room = inset.min(at.distance(source)).min(at.distance(outlet));
            let width = 3.5 * smooth(room / 16.) * (1. - smooth(grade * 5.));
            let offset = chord.normalize().perp() * (sign * bend * width);
            // Don't force the outside bank through a rising valley wall.
            let rise = height(at + offset) - height(at);
            path[i].at += offset * (1. - smooth(rise / 1.5));
            prev = here;
        }
    }
}

// A channel profile limits incision throughout. A lake profile
// preserves a shallower sill on flats without lifting the approaches.
#[derive(Clone, Copy)]
enum Outlet {
    Lake(f64),
    Channel(f64),
}

#[derive(Clone, Copy)]
enum Bed {
    Lake,
    Channel,
    Deepen(DVec2),
}

#[derive(Debug)]
struct FitError {
    reason: String,
    // Only the two pre-solve capacity checks identify a retry site.
    throat: Option<DVec2>,
}

impl From<String> for FitError {
    fn from(reason: String) -> Self {
        Self {
            reason,
            throat: None,
        }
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

#[derive(Debug)]
struct Completed {
    transport: current::Transport,
    footprint: Vec<((i32, i32), u64)>,
}

pub(crate) struct River {
    path: Vec<Station>,
    lakes: Vec<bool>,
    // Sparse rows in world (z, x) order, including both banks.
    corridor: BTreeMap<(i32, i32), (f32, Sample)>,
    seed: u32,
}

impl River {
    pub(crate) fn wet_points(&self) -> impl Iterator<Item = DVec2> + '_ {
        self.corridor
            .iter()
            .filter(|(_, (_, w))| w.depth > 0.)
            .map(|(&(z, x), _)| DVec2::new(x.into(), z.into()))
    }

    #[cfg(test)]
    pub(crate) fn stations(&self) -> impl Iterator<Item = DVec2> + '_ {
        self.path.iter().map(|s| s.at)
    }

    fn at_release(&self, release: u32) -> Self {
        let change = f64::from(release) - REFERENCE_LPS;
        let mut river = Self {
            path: self.path.clone(),
            lakes: self.lakes.clone(),
            corridor: BTreeMap::new(),
            seed: self.seed,
        };
        let daily = (self.path.last().unwrap().q * 86400.).round();
        river.apply_release(change, (daily + change * 86400.) / 86400.);
        river.recess_spring(change);
        river
    }

    fn apply_release(&mut self, change: f64, outlet: f64) {
        for s in &mut self.path {
            s.q += change;
        }
        // Preserve the exact daily accumulation at the last receiver.
        self.path.last_mut().unwrap().q = outlet;
    }

    // Recess a steep high-volume spring into the hill instead of
    // spilling a wide lip down the hillside. Never move a lake.
    fn recess_spring(&mut self, change: f64) {
        let first = self.path[0];
        let lip = self.path[3];
        let inset = 0.8 * smooth((change - 3000.) / 3550.);
        if inset == 0.
            || first.head - lip.head <= 0.8 * first.at.distance(lip.at)
            || self
                .path
                .iter()
                .zip(&self.lakes)
                .enumerate()
                .any(|(i, (s, lake))| {
                    *lake
                        && s.at.distance(first.at) < 6.
                        && (i > 0 && self.path[i - 1].head == s.head
                            || i + 1 < self.path.len() && self.path[i + 1].head == s.head)
                })
        {
            return;
        }
        let mut floor = f64::NEG_INFINITY;
        for (s, lake) in self.path.iter_mut().zip(&self.lakes).rev() {
            if !lake {
                s.head = (s.head - inset * (1. - smooth(s.at.distance(first.at) / 6.))).max(floor);
            }
            floor = s.head;
        }
    }

    fn complete(
        &mut self,
        height: &impl Fn(DVec2) -> f64,
        half: i32,
        pass: i32,
        bed: Bed,
        work: &mut Work,
    ) -> Result<Option<Completed>, FitError> {
        let Some(channel) = self.contain(height, half, pass, bed, work)? else {
            return Ok(None);
        };
        self.check_profile(height, half, work)?;
        // Flat runs control excavation. A sloping reach can also have
        // native ground flooded at its clamped endpoint. Freeze both.
        work.walk(self.corridor.len())?;
        let footprint = self.footprint(height);
        let controls: std::collections::BTreeSet<_> = footprint.iter().map(|&(_, y)| y).collect();
        for (s, lake) in self.path.iter().zip(&mut self.lakes) {
            *lake = controls.contains(&s.head.to_bits());
        }
        let transport = self.transport(half, channel, work)?;
        Ok(Some(Completed {
            transport,
            footprint,
        }))
    }

    // The impoundment is submerged native ground, not the
    // excavated thread. Keep the actual coordinates and controls:
    // comparing only area could silently swap two bays.
    fn footprint(&self, height: &impl Fn(DVec2) -> f64) -> Vec<((i32, i32), u64)> {
        self.corridor
            .iter()
            .filter_map(|(&(z, x), &(bed, w))| {
                if w.depth <= 0. {
                    return None;
                }
                let y = f64::from(bed) + f64::from(w.depth);
                let j = self.path.partition_point(|s| s.head > y + TOLERANCE);
                let level = self.path.get(j)?.head;
                ((level - y).abs() <= TOLERANCE && height(DVec2::new(x.into(), z.into())) < level)
                    .then_some(((z, x), level.to_bits()))
            })
            .collect()
    }

    // A shallow source can encounter a local rise after projection onto
    // the 1 m facets, even though its 4 m receiver chain descends. Check
    // the actual rasterized stations with a single tile of scratch space,
    // also when baking out of core. Never publish a broken channel.

    fn check_profile(
        &self,
        height: impl Fn(DVec2) -> f64,
        half: i32,
        work: &mut Work,
    ) -> Result<(), String> {
        work.walk(self.path.len() + self.corridor.len())?;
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
        // Native terrain outside the corridor is nonnegative. Check
        // *all* dry cuts, stronger than a twelve-metre shore buffer.
        let terminal = self.path.last().unwrap().head;
        if terminal > 0.
            || self
                .corridor
                .values()
                .any(|&(bed, w)| w.depth <= 0. && f64::from(bed) + TOLERANCE < terminal)
        {
            return Err(
                "spillway cannot sustain a descending channel: no low terminal basin fits on the outer flank"
                    .into(),
            );
        }
        let mut tile_origin = None;
        let mut grid = super::Lattice::scratch(8);
        let mut previous = f64::INFINITY;
        let mut low = f64::INFINITY;
        for (i, s) in self.path.iter().enumerate() {
            let origin = ((s.at / 6.).floor() * 6. - 1.).clamp(
                DVec2::splat(-f64::from(half)),
                DVec2::splat(f64::from(half - 8)),
            );
            if tile_origin != Some(origin) {
                grid.reset_scratch(origin, |bed, water| {
                    for (k, h) in bed.iter_mut().enumerate() {
                        *h = height(origin + DVec2::new((k % 9) as f64, (k / 9) as f64)) as f32;
                    }
                    self.carve_into(origin, 9, bed, water);
                });
                tile_origin = Some(origin);
            }
            let water = grid.water_at(s.at);
            let axis =
                self.path[(i + 1).min(self.path.len() - 1)].at - self.path[i.saturating_sub(1)].at;
            let across = axis.normalize().perp() * 0.15;
            let width: usize = [-1., 1.]
                .into_iter()
                .map(|side| {
                    (1..=3)
                        .take_while(|&j| {
                            grid.water_at(s.at + across * side * f64::from(j)).depth > 0.
                        })
                        .count()
                })
                .sum();
            if width < 3 {
                return Err(format!(
                    "spillway cannot sustain a descending channel: pinched cross-section near [{:.1},{:.1}]",
                    s.at.x, s.at.y
                ));
            }
            let pool = self.lakes[i];
            if pool {
                low = f64::INFINITY;
            }
            if water.depth < 0.07 || water.bed_elevation > low + 0.14 {
                return Err(format!(
                    "spillway cannot sustain a descending channel: shallow or rising bed near [{:.1},{:.1}]",
                    s.at.x, s.at.y
                ));
            }
            if !pool {
                low = low.min(water.bed_elevation);
            }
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

    fn fit(
        mut path: Vec<Station>,
        seed: u32,
        height: impl Fn(DVec2) -> f64,
        cap: f64,
        wander: bool,
        outlet: Outlet,
        work: &mut Work,
    ) -> Result<Self, String> {
        work.walk(4 * path.len())?;
        let mut curve = path.clone();
        if wander {
            for (i, p) in path.windows(3).enumerate() {
                let chord = p[2].at - p[0].at;
                let grade = (p[0].head - p[2].head) / chord.length();
                let wander = noise(seed ^ 0x7d13, p[1].at, 10.) * 2. * (1. - smooth(grade * 5.));
                curve[i + 1].at += chord.normalize().perp() * wander;
            }
        }
        // Cut corners twice (quadratic B-spline, about one sample per metre).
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
        let (Outlet::Lake(incision) | Outlet::Channel(incision)) = outlet;
        let mut spill: Vec<_> = path.iter().map(|s| s.head - incision).collect();
        if matches!(outlet, Outlet::Lake(_)) {
            let mut last = f64::NEG_INFINITY;
            for i in (0..path.len()).rev() {
                if !(i > 0 && path[i - 1].head == path[i].head
                    || i + 1 < path.len() && path[i + 1].head == path[i].head)
                {
                    spill[i] = last.max(path[i].head - 2.5);
                }
                last = spill[i];
            }
        }

        // The graph's spill heights would require dams. Cut a lower
        // profile, limited by low ground on either side of the stream.
        // The two sweeps impose a downstream fall and limit cascades
        // but a low point across a ridge must not pull the whole reach
        // through it. Limit local incision here, and actual cut below.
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
                        // The last receiver can be just 4 m inland. Intersect
                        // the 5 m search with the lattice, including the frame.
                        if at.abs().max_element() > (work.side / 2) as f64 {
                            continue;
                        }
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
            station.head = ((throat - 0.08) * (1. - incised) + (low - 0.45) * incised)
                .max(height(station.at) - cap);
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
            path[i].head = path[i]
                .head
                .min((path[i + 1].head + drop).max(height(path[i].at) - cap));
        }
        // Smooth the control heights without reversing a fall.
        for i in 1..end {
            path[i].head = 0.25 * path[i - 1].head + 0.5 * path[i].head + 0.25 * path[i + 1].head;
        }
        // The channel cannot drain below its downstream spill control.
        // Both profiles are non-increasing. Limit backwater by the dry
        // source: an authored spillway is not a dam.
        let ceiling = height(source);
        for (station, level) in path.iter_mut().zip(spill) {
            station.head = station.head.max(level.min(ceiling - 0.02));
        }
        // A sill and its downstream channel may have very different
        // incision. Spread the fall back across the dry saddle without
        // tilting any part of the impounded water over submerged ground.
        if matches!(outlet, Outlet::Lake(_)) {
            // Leave the first four drainage links for the spring fit.
            for j in (16..end).rev() {
                let upper = path[j + 1].head + 0.24 * path[j].at.distance(path[j + 1].at);
                if path[j].head > upper && height(path[j].at) > path[j].head {
                    path[j].head = upper;
                }
            }
        }
        // Merge a low spring lip into its receiving lake rather than
        // forcing two stages onto the same shore.
        if matches!(outlet, Outlet::Lake(_))
            && let Some(s) = path
                .windows(2)
                .take(9)
                .find(|w| w[0].head == w[1].head)
                .map(|w| w[0])
            && path[0].head - s.head < 0.7
        {
            for p in &mut path {
                p.head = p.head.min(s.head);
            }
        }
        // Lower the receiving bed below the zero plain, not just
        // below a lip at the edge. Approach it along the course (not
        // distance across a bend) with a fall based on the last link.
        let basin = path[end].head.min(-0.06);
        let heel = height(path[end].at);
        let drop = ((height(path[end - 4].at) - heel) / 4. + 0.3).clamp(0.25, 1.35);
        let mut d: f64 = 0.;
        for i in (0..=end).rev() {
            if i < end {
                d += path[i].at.distance(path[i + 1].at);
            }
            path[i].head = path[i].head.min(basin + (d - 0.25).max(0.) * drop);
        }
        if path[0].head >= ceiling - 0.03 {
            work.walk(5 * path.len())?;
            Self::avoid_rims(&mut path, &height);
        }
        Ok(Self {
            lakes: vec![false; path.len()],
            path,
            corridor: BTreeMap::new(),
            seed,
        })
    }

    // In a source-limited lake we cannot lift the stage any farther.
    // Slide each station at most half a cell to avoid a ledge the 4 m
    // graph missed. Penalise high ground under the *whole* core as
    // well as displacement and sharp turns. Cache just the risky points
    // once: on a strip bake every height is an analytic terrain sample.
    fn avoid_rims(path: &mut [Station], height: &impl Fn(DVec2) -> f64) {
        let obstacles: Vec<_> = path
            .iter()
            .map(|s| {
                let mut high = Vec::new();
                for z in -4..=4 {
                    for x in -4..=4 {
                        let p = s.at.round() + DVec2::new(x.into(), z.into());
                        let rise = height(p) - s.head - 3.8;
                        if rise > 0. {
                            high.push((p, rise * rise));
                        }
                    }
                }
                (s.at, high)
            })
            .collect();
        for _ in 0..4 {
            for j in 1..path.len() - 1 {
                let (center, high) = &obstacles[j];
                let prev = path[j - 1].at;
                let next = path[j + 1].at;
                let mut best = (f64::INFINITY, path[j].at);
                for z in -2..=2 {
                    for x in -2..=2 {
                        let at = path[j].at + DVec2::new(x.into(), z.into()) * 0.25;
                        if at.distance_squared(*center) > 4.
                            || at.distance_squared(prev) < 0.02
                            || at.distance_squared(next) < 0.02
                        {
                            continue;
                        }
                        let terrain: f64 = high
                            .iter()
                            .map(|&(p, cost)| cost * smooth((1.6 - p.distance(at)) / 0.8))
                            .sum();
                        let cost = terrain
                            + (0.12 * at.distance_squared(*center)
                                + 0.4 * at.distance_squared((prev + next) * 0.5));
                        if cost < best.0 {
                            best = (cost, at);
                        }
                    }
                }
                path[j].at = best.1;
            }
        }
    }

    // The fitted Gaussian's radial scale and central depth, in metres.
    // Evaluate at a bed point to weather the cut, or on the thread
    // itself to get one half-width for the entire section.
    fn section(&self, reach: usize, s: Station, at: DVec2) -> (f64, f64, f64, f64) {
        let (a, b) = (self.path[reach], self.path[reach + 1]);
        let delta = b.at - a.at;
        let grade = (a.head - b.head) / delta.length();
        let rapids = smooth(grade / 0.18);
        let from = s.at.distance(self.path[0].at);
        // A lake's shore is set by the saddle, not today's release.
        // Use the reference section only within the lake. Above and
        // below it size the channel for the actual discharge.
        let flow = if self.lakes[reach] && a.head == b.head {
            1.45_f64.sqrt()
        } else {
            // A smaller stream still needs a resolvable bed; a
            // trickle uses less of that section's transport capacity.
            (s.q * 0.001).max(1.10).sqrt()
        };
        let broad = noise(self.seed ^ 0x1ba5, at, 6.);
        let grit = noise(self.seed ^ 0xcd49, at, 2.);
        let softness = 1. + 0.38 * broad + 0.22 * grit;
        let spring = 1. - smooth(from / 16.);
        let hollow = 1. - smooth(from / 3.);
        let radius = (1.65 + 0.85 * flow + 0.56 * smooth(from / 26.) - 0.52 * rapids
            + 0.6 * broad * (1. - rapids)
            - spring * 0.9
            + hollow * 1.35)
            .clamp(1.05, 4.5);
        let depth =
            (0.38 + flow * 0.19 - rapids * 0.05) * (1. - spring) + spring * (0.26 + hollow * 0.03);
        ((radius * softness).max(1.3), depth, broad, grit)
    }

    // The limit of the actual cut on level ground, not its e-fold
    // radius. Include the capacity pass and receiving shelf.
    fn in_section(&self, reach: usize, s: Station, arc: f64, d: f64) -> bool {
        if d >= MARGIN {
            return false;
        }
        if s.head != self.path.last().unwrap().head && d <= bank::capacity_radius(arc).min(2.85) {
            return true;
        }
        self.scour(s.at, reach, s, d, 0.) >= 0.025
    }

    fn scour(&self, at: DVec2, reach: usize, s: Station, d: f64, rise: f64) -> f64 {
        let (width, depth, broad, grit) = self.section(reach, s, at);
        let from = s.at.distance(self.path[0].at);
        let to = s.at.distance(self.path.last().unwrap().at);
        let lake = (1. - smooth((to - 10.) / 12.)) * smooth(from / 12.);
        let r = d / width;
        // A broad fold into the original slope, then a rounded
        // thalweg. The shoreline is the intersection with the fitted
        // water level, never a fixed offset or a raised rim.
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
        let core = (rise + (0.35 * depth).max(0.18)) * (1. - smooth((d - 0.75) / 0.75));
        let edge = MARGIN - d;
        (valley * channel)
            .max(lake * shelf * smooth(edge / 5.))
            .max(core)
            .min(bank::edge_limit(edge))
    }

    fn channel(&self, at: DVec2, land: &mut f32, reach: usize, t: f64, d: f64) -> Sample {
        let s = self.path[reach].between(self.path[reach + 1], t);
        let native = f64::from(*land);
        let cut = self.scour(at, reach, s, d, (native - s.head).max(0.));
        *land = (native - cut) as f32;
        let submergence = s.head - f64::from(*land);

        Sample {
            depth: submergence as f32,
            current: Vec2::ZERO,
            wetness: 0.,
            discharge_lps: s.q as f32,
        }
    }

    fn sections(&self, work: &mut Work) -> Result<HashMap<IVec2, (f64, usize, f64)>, String> {
        work.walk(self.path.len())?;
        // Visit reaches in flow order; exact ties belong to the upstream
        // reach. Only the support of the path needs 1 m scratch space.
        let mut nearest = HashMap::new();
        for i in 0..self.path.len() - 1 {
            let (a, b) = (self.path[i], self.path[i + 1]);
            let min = a.at.min(b.at) - DVec2::splat(MARGIN);
            let max = a.at.max(b.at) + DVec2::splat(MARGIN);
            for z in min.y.ceil() as i32..=max.y.floor() as i32 {
                for x in min.x.ceil() as i32..=max.x.floor() as i32 {
                    let at = DVec2::new(x.into(), z.into());
                    let t = segment_fraction(at, a.at, b.at);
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
        Ok(nearest)
    }

    pub(crate) fn carve_into(
        &self,
        origin: DVec2,
        stride: usize,
        heights: &mut [f32],
        water: &mut [Sample],
    ) {
        water.fill(Sample::default());
        let [x, z] = origin.as_ivec2().to_array();
        for row in 0..stride {
            let j = z + row as i32;
            for (&(_, i), &(bed, sample)) in self.corridor.range((j, x)..(j, x + stride as i32)) {
                let k = row * stride + (i - x) as usize;
                heights[k] = bed;
                water[k] = sample;
            }
        }
    }

    pub(crate) fn carve(&self, origin: DVec2, stride: usize, heights: &mut [f32]) -> Vec<Sample> {
        let mut water = vec![Sample::default(); heights.len()];
        self.carve_into(origin, stride, heights, &mut water);
        water
    }
}

#[cfg(test)]
mod survey;
#[cfg(test)]
mod tests;
