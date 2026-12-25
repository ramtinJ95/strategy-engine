use super::Field;
pub(super) use crate::basis::Pigment;
use crate::{Road, basis::Paint, geometry::Shape};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
};

const STEP: f64 = 0.25;

/// The authored part of a crossing: the kit that carries a native road
/// wherever it passes over water (a span or an arch) or climbs a bank too
/// steep to walk (steps).
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeckPlan {
    /// A kit from assets/crossings.json.
    pub kit: String,
}

impl DeckPlan {
    pub(crate) fn span(name: &str) -> Result<(&'static str, f64), String> {
        match &kits()[kit(name)?] {
            (name, kit) if kit.form.bearing().is_some() => Ok((name, kit.max_span)),
            _ => Err(format!("crossing kit {name} does not span water")),
        }
    }

    pub(crate) fn over_water(cart: bool) -> Vec<&'static str> {
        let load = if cart { Load::Cart } else { Load::Foot };
        let mut fit: Vec<_> = (kits().iter())
            .filter(|(_, k)| k.form.bearing().is_some() && k.loads.contains(&load))
            .collect();
        fit.sort_by_key(|(_, k)| std::cmp::Reverse(k.rank));
        fit.into_iter().map(|(name, _)| name.as_str()).collect()
    }

    pub(crate) fn steps(name: &str) -> Result<(&'static str, &'static Steps), String> {
        match &kits()[kit(name)?] {
            (
                name,
                Kit {
                    form: Form::Steps(steps),
                    ..
                },
            ) => Ok((name, steps)),
            _ => Err(format!("crossing kit {name} has no steps")),
        }
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn variants() -> impl Iterator<Item = (&'static str, crate::basis::Variant)> {
        kits().iter().map(|(name, kit)| {
            let loads: Vec<_> = kit.loads.iter().map(|l| l.label()).collect();
            let steepest = |grade: f64| ("Steepest deck", format!("{:.0}%", grade * 100.));
            let mut facts = vec![
                ("Longest span", format!("{} m", kit.max_span)),
                ("Carries", loads.join(" and ")),
            ];
            match &kit.form {
                Form::Span(s) => facts.push(steepest(s.max_grade)),
                Form::Arch(a) => {
                    facts.push(steepest(a.max_grade));
                    facts.push(("Arches", format!("up to {}", a.openings)));
                }
                Form::Steps(s) => {
                    let [riser, tread] = [s.riser, s.tread].map(|m| m * 100.);
                    facts.push(("Steps", format!("{riser:.0} cm high · {tread:.0} cm deep")));
                    facts.push((
                        "Built on",
                        format!("slopes over {:.0}%", s.from_grade * 100.),
                    ));
                }
            }
            let name_of = crate::basis::Variant {
                name: kit.label.clone(),
                facts,
            };
            (name.as_str(), name_of)
        })
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn label(name: &str) -> &str {
        kit(name).map_or(name, |i| &kits()[i].1.label)
    }

    pub(crate) fn takes_carts(&self) -> bool {
        kit(&self.kit).map_or(true, |i| kits()[i].1.loads.contains(&Load::Cart))
    }

    pub(crate) fn half(&self, width: f64) -> f64 {
        let kerb = kit(&self.kit).map_or(0., |i| kits()[i].1.kerb);
        width * 0.5 + kerb
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Load {
    Foot,
    Cart,
}

#[cfg(feature = "viewer")]
impl Load {
    fn label(self) -> &'static str {
        match self {
            Self::Foot => "walkers",
            Self::Cart => "carts",
        }
    }
}

pub(super) fn paint(pigment: &Pigment) -> Paint {
    (pigment.paint(crate::finish_code)).expect("checked when the kits load")
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Kit {
    #[cfg_attr(not(feature = "viewer"), expect(dead_code))]
    pub label: String,
    max_span: f64,
    kerb: f64,
    landing_step: f64,
    loads: Vec<Load>,
    #[serde(default)]
    rank: u8,
    #[serde(default)]
    pub lamp: Option<String>,
    pub form: Form,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Form {
    Span(Span),
    Arch(Arch),
    Steps(Steps),
}

struct Bearing {
    max_grade: f64,
    bank_grade: f64,
    seat: f64,
}

impl Form {
    fn bearing(&self) -> Option<Bearing> {
        let (max_grade, bank_grade, seat) = match self {
            Form::Span(s) => (s.max_grade, s.bank_grade, s.seat),
            Form::Arch(a) => (a.max_grade, a.bank_grade, a.seat),
            Form::Steps(_) => return None,
        };
        Some(Bearing {
            max_grade,
            bank_grade,
            seat,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Arch {
    pub wall: super::Masonry,
    max_grade: f64,
    bank_grade: f64,
    seat: f64,
    opening: f64,
    openings: usize,
    rise: f64,
    freeboard: f64,
    spring: f64,
    margin: f64,
    pub ring: f64,
    pub cover: f64,
    pub pier: f64,
    waterway: f64,
    pub parapet: f64,
}

impl Arch {
    fn check(&self, kerb: f64) -> Result<(), String> {
        let positive = [
            self.max_grade,
            self.bank_grade,
            self.seat,
            self.opening,
            self.rise,
            self.margin,
            self.ring,
            self.cover,
            self.pier,
            self.parapet,
            kerb,
        ];
        if positive.iter().any(|v| v.is_nan() || *v <= 0.)
            || [self.spring, self.freeboard]
                .iter()
                .any(|v| v.is_nan() || *v < 0.)
            || !(0. ..=1.).contains(&self.waterway)
            // Past a half circle an arch would lean back over its opening.
            || self.rise > 0.5
            || self.openings == 0
        {
            return Err("has an impossible dimension".into());
        }
        Ok(())
    }

    fn span(&self, [from, to]: [f64; 2], surface: f64, n: usize) -> Result<Vec<Opening>, String> {
        let (lo, hi) = (from - self.margin, to + self.margin);
        let piers = (n - 1) as f64 * self.pier;
        let width = (hi - lo - piers) / n as f64;
        if width > self.opening {
            return Err(format!(
                "would need an arch wider than its kit's {:.1} m",
                self.opening
            ));
        }
        if width <= 0. || piers > (1. - self.waterway) * (to - from) {
            return Err("would block too much of the river with its piers".into());
        }
        let rise = (width * self.rise).max(self.freeboard - self.spring);
        if rise > width * 0.5 {
            return Err("crosses too narrow a stream for an arch".into());
        }
        Ok((0..n)
            .map(|k| Opening {
                from: lo + k as f64 * (width + self.pier),
                width,
                spring: surface + self.spring,
                rise,
            })
            .collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Opening {
    pub from: f64,
    pub width: f64,
    pub spring: f64,
    pub rise: f64,
}

impl Opening {
    pub(crate) fn to(&self) -> f64 {
        self.from + self.width
    }

    pub(crate) fn circle(&self) -> (DVec2, f64) {
        let half = self.width * 0.5;
        let radius = (half * half + self.rise * self.rise) / (2. * self.rise);
        let centre = DVec2::new(self.from + half, self.spring + self.rise - radius);
        (centre, radius)
    }

    pub(crate) fn over(&self, s: f64, out: f64) -> Option<f64> {
        let (centre, radius) = self.circle();
        let (d, r) = (s - centre.x, radius + out);
        let foot = self.width * 0.5 * r / radius;
        (d.abs() <= foot + 1e-9).then(|| centre.y + (r * r - d * d).max(0.).sqrt())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpanPalette {
    deck: Pigment,
    beam: Pigment,
    seat: Pigment,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Span {
    max_grade: f64,
    bank_grade: f64,
    pub seat: f64,
    freeboard: f64,
    pub deck_thickness: f64,
    pub board: f64,
    pub rail_height: f64,
    pub post: f64,
    pub rail: f64,
    pub post_spacing: f64,
    pub bent_spacing: f64,
    palette: SpanPalette,
}

impl Span {
    pub(crate) fn deck_paint(&self) -> Paint {
        paint(&self.palette.deck)
    }

    pub(crate) fn beam_paint(&self) -> Paint {
        paint(&self.palette.beam)
    }

    pub(crate) fn seat_paint(&self) -> Paint {
        paint(&self.palette.seat)
    }

    fn check(&self, kerb: f64) -> Result<(), String> {
        let positive = [
            self.max_grade,
            self.bank_grade,
            self.seat,
            self.deck_thickness,
        ];
        let railed = [self.post_spacing, self.post, self.rail];
        if positive.iter().any(|v| v.is_nan() || *v <= 0.)
            || [
                self.freeboard,
                self.board,
                self.rail_height,
                self.bent_spacing,
            ]
            .iter()
            .any(|v| v.is_nan() || *v < 0.)
            || (self.rail_height > 0. && railed.iter().any(|v| v.is_nan() || *v <= 0.))
        {
            return Err("has an impossible dimension".into());
        }
        if self.rail_height > 0. && self.post > kerb {
            return Err(format!(
                "its {} m posts would stand inside the ribbon; the kerb is {kerb} m",
                self.post
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StepsPalette {
    tread: Pigment,
    riser: Pigment,
    cheek: Pigment,
    paving: Pigment,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Steps {
    from_grade: f64,
    riser: f64,
    tread: f64,
    pub nosing: f64,
    pub cheek: f64,
    pub landing: [f64; 2],
    palette: StepsPalette,
}

impl Steps {
    pub(crate) fn tread_paint(&self) -> Paint {
        paint(&self.palette.tread)
    }

    pub(crate) fn riser_paint(&self) -> Paint {
        paint(&self.palette.riser)
    }

    pub(crate) fn cheek_paint(&self) -> Paint {
        paint(&self.palette.cheek)
    }

    pub(crate) fn paving_paint(&self) -> Paint {
        paint(&self.palette.paving)
    }

    pub(crate) fn run(&self, rise: f64) -> f64 {
        (rise / self.riser - 1e-6).ceil().max(1.) * self.tread
    }

    fn check(&self) -> Result<(), String> {
        let positive = [self.from_grade, self.riser, self.tread];
        let [length, width] = self.landing;
        if positive.iter().any(|v| v.is_nan() || *v <= 0.)
            || [self.nosing, self.cheek, length, width]
                .iter()
                .any(|v| v.is_nan() || *v < 0.)
            || self.nosing >= self.tread
            // A boot and its inset must fit on a tread.
            || self.tread < 0.2
        {
            return Err("has an impossible dimension".into());
        }
        Ok(())
    }
}

impl Kit {
    fn check(&self) -> Result<(), String> {
        let sizes = [self.kerb, self.landing_step];
        if self.max_span.is_nan()
            || self.max_span <= 0.
            || sizes.iter().any(|v| v.is_nan() || *v < 0.)
            || self.loads.is_empty()
        {
            return Err("has an impossible dimension".into());
        }
        let paints = match &self.form {
            Form::Span(span) => {
                span.check(self.kerb)?;
                let p = &span.palette;
                vec![&p.deck, &p.beam, &p.seat]
            }
            Form::Arch(arch) => {
                arch.check(self.kerb)?;
                vec![]
            }
            Form::Steps(steps) => {
                steps.check()?;
                let p = &steps.palette;
                vec![&p.tread, &p.riser, &p.cheek, &p.paving]
            }
        };
        paints
            .into_iter()
            .try_for_each(|p| p.paint(crate::finish_code).map(drop))
    }
}

fn load(text: &str) -> Result<Vec<(String, Kit)>, String> {
    let kits: BTreeMap<String, Kit> = serde_json::from_str(text).map_err(|e| e.to_string())?;
    for (name, kit) in &kits {
        let props = &crate::kit::dressing::DRESSING;
        let lamp = kit.lamp.as_ref().filter(|l| props.prop(l).is_none());
        kit.check()
            .and(lamp.map_or(Ok(()), |l| Err(format!("unknown prop {l}"))))
            .map_err(|e| format!("crossing kit {name}: {e}"))?;
    }
    Ok(kits.into_iter().collect())
}

static KITS: LazyLock<Result<Vec<(String, Kit)>, String>> =
    LazyLock::new(|| load(include_str!("../../../assets/crossings.json")));

pub(crate) fn kits() -> &'static [(String, Kit)] {
    KITS.as_deref().expect("assets/crossings.json")
}

#[cfg(feature = "viewer")]
pub(crate) fn kit_names() -> impl Iterator<Item = &'static str> {
    kits().iter().map(|(name, _)| name.as_str())
}

fn kit(name: &str) -> Result<usize, String> {
    kits()
        .iter()
        .position(|(n, _)| n == name)
        .ok_or_else(|| format!("unknown crossing kit {name}"))
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Deck {
    pub a: DVec2,
    pub b: DVec2,
    pub half: f64,
    step: f64,
    heights: Vec<f64>,
    pub arches: Vec<Opening>,
    pub kit: DeckKit,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DeckKit(usize);

impl crate::state::Saved for DeckKit {
    fn write(&self) -> Result<serde_json::Value, String> {
        kits()[self.0].0.write()
    }
    fn read(from: serde_json::Value) -> Result<Self, String> {
        kit(&String::read(from)?).map(Self)
    }
}

crate::state::state!(Deck { kept: a, b, half, step, heights, arches, kit; });
crate::state::state!(Opening { kept: from, width, spring, rise; });

pub(crate) struct Bent {
    pub station: f64,
    pub posts: [(DVec2, f64); 2],
}

pub(crate) const BENT_FOOT: f64 = 0.1;
pub(crate) const BENT_INSET: f64 = 0.15;
const BURIAL: f64 = 0.2;
pub(crate) const PIER_LID: f64 = 0.1;

pub(crate) fn lip(k: usize) -> f64 {
    if k == 0 { 0.04 } else { 0. }
}

pub(crate) const BENT_CAP: f64 = 0.1;

impl Deck {
    pub(crate) fn bents(&self, field: &Field) -> Vec<Bent> {
        let Form::Span(kit) = &self.kit().form else {
            return Vec::new();
        };
        if kit.bent_spacing <= 0. {
            return Vec::new();
        }
        let length = self.len();
        let along = (self.b - self.a) / length;
        let n = (length / kit.bent_spacing).ceil().max(1.) as usize;
        let mut bents = Vec::new();
        for k in 1..n {
            let station = length * k as f64 / n as f64;
            let underside = self.top(station) - kit.deck_thickness - 2. * BENT_CAP;
            let posts = [-1., 1.].map(|side| {
                let p = self.a + along * station + along.perp() * (side * (self.half - BENT_INSET));
                let corners = [[-1., -1.], [-1., 1.], [1., -1.], [1., 1.], [0., 0.]]
                    .map(|[u, v]| p + along * (u * BENT_FOOT) + along.perp() * (v * BENT_FOOT));
                let bed = corners
                    .map(|c| field.height(c))
                    .into_iter()
                    .fold(f64::MAX, f64::min);
                (p, bed - BURIAL)
            });
            let wet = posts
                .iter()
                .any(|&(p, _)| field.grid.water_at(p).depth > 0.);
            if wet && posts.iter().all(|&(_, foot)| underside - foot >= 0.5) {
                bents.push(Bent { station, posts });
            }
        }
        bents
    }

    pub(crate) fn openings(
        &self,
        field: &Field,
        legs: &[([DVec2; 2], f64)],
        margin: f64,
    ) -> [Vec<[f64; 2]>; 2] {
        let length = self.len();
        let along = (self.b - self.a) / length;
        let frame = |p: DVec2| DVec2::new((p - self.a).dot(along), (p - self.a).dot(along.perp()));
        let others = (field.decks.iter())
            .filter(|d| *d != self)
            .map(|d| ([d.a, d.b], 2. * d.half));
        let mut open = [Vec::new(), Vec::new()];
        for ([a, b], width) in legs.iter().copied().chain(others) {
            if a == b {
                continue;
            }
            let size = DVec2::splat(width);
            if self
                .carries(&mut &*field, a, b, self.half_body(a, b, size))
                .expect("resident ground")
                .is_some()
            {
                continue;
            }
            let reach = width * 0.5 + margin;
            let [p, q] = [a, b].map(frame);
            for (k, side) in [-self.half, self.half].into_iter().enumerate() {
                // The part of the leg within `reach` of this side's line.
                let [t0, t1] = if (q.y - p.y).abs() < 1e-12 {
                    if (p.y - side).abs() > reach {
                        continue;
                    }
                    [0., 1.]
                } else {
                    let [u, v] = [side - reach, side + reach].map(|l| (l - p.y) / (q.y - p.y));
                    [u.min(v).max(0.), u.max(v).min(1.)]
                };
                if t0 > t1 {
                    continue;
                }
                let [s0, s1] = [t0, t1].map(|t| p.x + (q.x - p.x) * t);
                let (lo, hi) = (s0.min(s1) - reach, s0.max(s1) + reach);
                if hi > 0. && lo < length {
                    open[k].push([lo.max(0.), hi.min(length)]);
                }
            }
        }
        for side in &mut open {
            side.sort_by(|x, y| x[0].total_cmp(&y[0]));
            let mut merged: Vec<[f64; 2]> = Vec::new();
            for &[lo, hi] in side.iter() {
                match merged.last_mut() {
                    Some(last) if lo <= last[1] => last[1] = last[1].max(hi),
                    _ => merged.push([lo, hi]),
                }
            }
            *side = merged;
        }
        open
    }

    pub(crate) fn guarded(
        &self,
        field: &Field,
        legs: &[([DVec2; 2], f64)],
        margin: f64,
    ) -> [Vec<[f64; 2]>; 2] {
        self.openings(field, legs, margin).map(|open| {
            let ends = open.iter().map(|o| o[0]).chain([self.len()]);
            let starts = std::iter::once(0.).chain(open.iter().map(|o| o[1]));
            starts.zip(ends).map(|(lo, hi)| [lo, hi]).collect()
        })
    }

    pub(crate) fn solids(&self, field: &Field, legs: &[([DVec2; 2], f64)]) -> Vec<Shape> {
        const TREAD: f64 = 0.3;
        const SLICE: f64 = 0.5;
        let length = self.len();
        let flat = (self.b - self.a) / length;
        let side = flat.perp();
        let mut solids = Vec::new();
        // One slice of stone or timber: stations, sides, levels at its ends.
        let mut slice = |[s0, s1]: [f64; 2], [l0, l1]: [f64; 2], low: f64, rise: f64| {
            let high = self.top((s0 + s1) * 0.5) + rise;
            let p = self.a + flat * ((s0 + s1) * 0.5) + side * ((l0 + l1) * 0.5);
            let ground = |v: DVec2| DVec3::new(v.x, 0., v.y).as_vec3();
            solids.push(Shape::Block {
                center: DVec3::new(p.x, (low + high) * 0.5, p.y).as_vec3(),
                axes: [
                    ground(flat * ((s1 - s0) * 0.5)),
                    glam::Vec3::Y * ((high - low) * 0.5) as f32,
                    ground(side * ((l1 - l0) * 0.5)),
                ],
            });
        };
        let n = (length / SLICE).ceil().max(1.) as usize;
        let at = |k: usize| length * k as f64 / n as f64;
        for k in 0..n {
            let (run, mid) = ([at(k), at(k + 1)], (at(k) + at(k + 1)) * 0.5);
            let low = match &self.kit().form {
                Form::Span(span) => self.top(mid) - span.deck_thickness,
                Form::Steps(_) => self.top(mid) - TREAD,
                Form::Arch(_) => {
                    let over = self.arches.iter().find_map(|a| a.over(mid, 0.));
                    over.unwrap_or_else(|| field.height(self.a + flat * mid) - TREAD)
                }
            };
            slice(run, [-self.half, self.half], low, 0.);
        }
        if let Form::Arch(arch) = &self.kit().form {
            let runs = self.guarded(field, legs, arch.wall.kit().pier[0] * 0.5);
            let kerbs = [-self.half, self.half - self.kerb()];
            for (l, runs) in kerbs.into_iter().zip(runs) {
                for [lo, hi] in runs {
                    let n = ((hi - lo) / SLICE).ceil().max(1.) as usize;
                    let at = |k: usize| lo + (hi - lo) * k as f64 / n as f64;
                    for k in 0..n {
                        let run = [at(k), at(k + 1)];
                        let foot = self.top((run[0] + run[1]) * 0.5);
                        slice(run, [l, l + self.kerb()], foot, arch.parapet);
                    }
                }
            }
        }
        solids
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn is_steps(&self) -> bool {
        matches!(self.kit().form, Form::Steps(_))
    }

    pub(crate) fn kit(&self) -> &'static Kit {
        &kits()[self.kit.0].1
    }

    pub(crate) fn corners(
        &self,
        inset: f64,
        field: &Field,
        legs: &[([DVec2; 2], f64)],
    ) -> impl Iterator<Item = glam::DVec3> {
        const SHORT: f64 = 8.;
        let stone = match &self.kit().form {
            Form::Steps(_) => self.cheek(),
            _ => self.kerb(),
        };
        let (length, side) = (self.len(), self.half - stone * 0.5);
        let along = (self.b - self.a) / length;
        let runs = match &self.kit().form {
            Form::Arch(arch) => {
                let margin = arch.wall.kit().pier[0] * 0.5;
                self.guarded(field, legs, margin)
            }
            _ => Default::default(),
        };
        let at = move |s: f64, side: f64| {
            let p = self.a + along * s + along.perp() * side;
            let run = runs[usize::from(side > 0.)].iter();
            glam::DVec3::new(p.x, self.kerb_top(s, run), p.y)
        };
        let far = length - inset;
        let pairs = (length > SHORT).then(|| [at(inset, side), at(far, -side)]);
        [at(inset, -side), at(far, side)]
            .into_iter()
            .chain(pairs.into_iter().flatten())
    }

    fn kerb_top<'r>(&self, s: f64, mut runs: impl Iterator<Item = &'r [f64; 2]>) -> f64 {
        match &self.kit().form {
            Form::Span(_) => self.top(s),
            Form::Steps(steps) => {
                let on = |[from, to]: [f64; 2]| (from.min(to)..=from.max(to)).contains(&s);
                let mut treads = self.treads().zip(0..);
                let tread = treads.find(|((edges, _), _)| on(*edges));
                let level = tread.map_or(self.top(s), |((_, level), k)| level + lip(k));
                level + steps.cheek
            }
            Form::Arch(arch) => {
                let [size, tall] = arch.wall.kit().pier;
                let run = runs.find(|[lo, hi]| hi - lo >= 2. * size && (*lo..=*hi).contains(&s));
                let rise = run.map_or(0.02, |[lo, hi]| {
                    let pier = s - lo <= size || hi - s <= size;
                    arch.parapet + if pier { tall + PIER_LID } else { 0. }
                });
                self.top(s) + rise
            }
        }
    }

    pub(crate) fn cheek(&self) -> f64 {
        self.kerb() * 0.75
    }

    pub(crate) fn kerb(&self) -> f64 {
        self.kit().kerb
    }

    pub(crate) fn len(&self) -> f64 {
        self.a.distance(self.b)
    }

    pub(crate) fn top(&self, s: f64) -> f64 {
        let k = (s / self.step).clamp(0., (self.heights.len() - 1) as f64);
        let i = (k.floor() as usize).min(self.heights.len() - 2);
        let t = k - i as f64;
        self.heights[i] + (self.heights[i + 1] - self.heights[i]) * t
    }

    pub(crate) fn treads(&self) -> impl Iterator<Item = ([f64; 2], f64)> + '_ {
        let n = self.heights.len() - 1;
        let falls = self.heights[0] > self.heights[n];
        let at = move |k: usize| if falls { k } else { n - k };
        (0..n).map(move |k| {
            let edges = [k, k + 1].map(|k| at(k) as f64 * self.step);
            (edges, self.heights[at(k)])
        })
    }

    fn seat_foot(&self, s: f64, p: &mut DVec3, inset: f64) {
        let Form::Steps(_) = self.kit().form else {
            p.y = self.top(s);
            return;
        };
        let (edges, level) = self
            .treads()
            .find(|([a, b], _)| (a.min(*b)..=a.max(*b)).contains(&s))
            .expect("treads cover the flight");
        let span = [edges[0].min(edges[1]), edges[0].max(edges[1])];
        let on = crate::basis::tread_station(s, span, inset, false);
        let shift = (self.b - self.a) / self.len() * (on - s);
        *p = DVec3::new(p.x + shift.x, level, p.z + shift.y);
    }

    pub(crate) fn stations(&self, from: f64, to: f64) -> impl Iterator<Item = f64> + '_ {
        let (lo, hi) = (from.min(to), from.max(to));
        let mut inner: Vec<f64> = (1..self.heights.len() - 1)
            .map(|i| i as f64 * self.step)
            .filter(|&s| s > lo + 1e-9 && s < hi - 1e-9)
            .collect();
        if from > to {
            inner.reverse();
        }
        inner.into_iter()
    }

    pub(crate) fn station(&self, p: DVec2) -> Option<f64> {
        let along = (self.b - self.a) / self.len();
        let s = (p - self.a).dot(along);
        let inside = s > 1e-9 && s < self.len() - 1e-9;
        (inside && (p - self.a).dot(along.perp()).abs() <= self.half + 1e-9).then_some(s)
    }

    pub(crate) fn station_along(&self, p: DVec2) -> f64 {
        ((p - self.a).dot(self.b - self.a) / self.len()).clamp(0., self.len())
    }

    fn half_body(&self, a: DVec2, b: DVec2, size: DVec2) -> f64 {
        let heading = (b - a).try_normalize();
        let along = heading.unwrap_or((self.b - self.a) / self.len());
        along.perp().abs().dot(size) * 0.5
    }

    pub(crate) fn covers(&self, area: crate::spatial::Bounds) -> bool {
        let along = (self.b - self.a) / self.len();
        let off = area.min.midpoint(area.max) - self.a;
        let half = (area.max - area.min) * 0.5;
        let span = |axis: DVec2, lo: f64, hi: f64| {
            let (mid, reach) = (off.dot(axis), axis.abs().dot(half));
            mid - reach < hi && mid + reach > lo
        };
        span(along, 0., self.len()) && span(along.perp(), -self.half, self.half)
    }

    /// Whether two decks that run much the same way stand in each other's
    /// space. At 15 degrees or more they only cross, at a junction; at less
    /// they would share most of a river's width.
    fn shares_run(&self, other: &Deck) -> bool {
        let boxes = [self, other].map(|d| {
            let along = (d.b - d.a) / d.len();
            (
                d.a.midpoint(d.b),
                [along * d.len() * 0.5, along.perp() * d.half],
            )
        });
        let [(p, x), (q, y)] = boxes;
        let axes = [x, y].map(|sides| sides.map(DVec2::normalize));
        axes[0][0].perp_dot(axes[1][0]).abs() < 15_f64.to_radians().sin()
            && axes.iter().flatten().all(|&axis| {
                let reach: f64 = x.iter().chain(&y).map(|s| s.dot(axis).abs()).sum();
                (p - q).dot(axis).abs() < reach - 1e-6
            })
    }

    pub(crate) fn meets(&self, a: DVec2, b: DVec2, reach: f64) -> bool {
        self.overlap(a, b, reach).is_some()
    }

    pub(crate) fn under(&self, p: DVec2, reach: f64) -> bool {
        let along = (self.b - self.a) / self.len();
        let (u, v) = ((p - self.a).dot(along), (p - self.a).dot(along.perp()));
        (-reach..=self.len() + reach).contains(&u) && v.abs() <= self.half + reach
    }

    fn overlap(&self, a: DVec2, b: DVec2, reach: f64) -> Option<[f64; 2]> {
        let along = (self.b - self.a) / self.len();
        let side = self.half + reach;
        let mut span = [0_f64, 1.];
        for (axis, lo, hi) in [(along, 0., self.len()), (along.perp(), -side, side)] {
            let (u, v) = ((a - self.a).dot(axis), (b - self.a).dot(axis));
            if (v - u).abs() < 1e-12 {
                if u < lo || u > hi {
                    return None;
                }
                continue;
            }
            span = crate::spatial::slab(span, u, v, lo, hi);
        }
        (span[1] - span[0] > 1e-9).then_some(span)
    }

    pub(crate) fn carries(
        &self,
        ground: &mut impl Ground,
        a: DVec2,
        b: DVec2,
        half_body: f64,
    ) -> Result<Option<[(f64, f64); 2]>, String> {
        let length = self.len();
        let along = (self.b - self.a) / length;
        let s = |p: DVec2| (p - self.a).dot(along);
        let l = |p: DVec2| (p - self.a).dot(along.perp());
        let (sa, sb) = (s(a), s(b));
        // The part of the leg between the deck's two end lines.
        let [t0, t1] = if (sb - sa).abs() < 1e-12 {
            if sa < 0. || sa > length {
                return Ok(None);
            }
            [0., 1.]
        } else {
            let [u, v] = [0., length].map(|e| (e - sa) / (sb - sa));
            [u.min(v).max(0.), u.max(v).min(1.)]
        };
        if (t1 - t0) * a.distance(b) < 1e-6 {
            return Ok(None);
        }
        let room = self.half - half_body + 1e-9;
        let step = self.kit().landing_step;
        let ends = [t0, t1].map(|t| {
            let p = a.lerp(b, t);
            (t, s(p).clamp(0., length), p)
        });
        for &(_, station, p) in &ends {
            if l(p).abs() > room {
                return Ok(None);
            }
            let on_end = station <= 1e-9 || station >= length - 1e-9;
            if on_end && (ground.height(p)? - self.top(station)).abs() > step {
                return Ok(None);
            }
        }
        Ok(Some(ends.map(|(t, station, _)| (t, station))))
    }

    pub(crate) fn samples(&self) -> impl Iterator<Item = DVec3> + '_ {
        let along = (self.b - self.a) / self.len();
        self.heights.iter().enumerate().map(move |(i, &y)| {
            let p = self.a + along * (i as f64 * self.step);
            DVec3::new(p.x, y, p.y)
        })
    }

    pub(crate) fn walk(
        &self,
        a: DVec2,
        b: DVec2,
        [(t0, s0), (t1, s1)]: [(f64, f64); 2],
        lift: f64,
    ) -> Vec<DVec3> {
        let at = |t: f64, s: f64| {
            let p = a.lerp(b, t);
            DVec3::new(p.x, lift + self.top(s), p.y)
        };
        let inner = self
            .stations(s0, s1)
            .map(|s| at(t0 + (t1 - t0) * (s - s0) / (s1 - s0), s));
        std::iter::once(at(t0, s0))
            .chain(inner)
            .chain([at(t1, s1)])
            .collect()
    }
}

#[cfg(feature = "viewer")]
impl Field {
    pub(crate) fn crossing_lines(&self, name: &str) -> Result<Vec<[DVec2; 2]>, String> {
        let kit = &kits()[kit(name)?].1;
        // Ground this kit carries a road over.
        let over = |p: DVec2, step: DVec2| {
            let (height, water) = self.grid.sample(p);
            let wet = |w: Option<super::Sample>| w.is_some_and(|w| w.depth > 0.);
            match &kit.form {
                Form::Span(_) | Form::Arch(_) => wet(water),
                Form::Steps(steps) => {
                    let (next, under) = self.grid.sample(p + step);
                    let grade = f64::from((next - height).abs());
                    !wet(water) && !wet(under) && grade > steps.from_grade
                }
            }
        };
        let (_, stride) = self.grid.extent();
        let half = (stride / 2) as i32 - 8;
        let mut lines = Vec::new();
        for (along, across) in [(DVec2::X, DVec2::Y), (DVec2::Y, DVec2::X)] {
            for lane in -half..=half {
                let at = |s: i32| across * f64::from(lane) + along * f64::from(s);
                let mut from = None;
                for s in -half..=half {
                    match (from, over(at(s), along)) {
                        (None, true) => from = Some(s),
                        (Some(a), false) => {
                            from = None;
                            if f64::from(s - a) <= kit.max_span {
                                // Room for the deck to come down on the banks.
                                let room = [2, 4, 6, 9];
                                lines.extend(
                                    room.map(|m| room.map(|n| [at(a - m), at(s + n)])).concat(),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(lines)
    }
}

impl Field {
    pub(crate) fn lay_decks(&mut self, roads: &BTreeMap<String, Road>) -> Result<(), String> {
        self.decks = lay(self, roads)?;
        for (id, road) in roads {
            if let Road::Native {
                native_width, cart, ..
            } = road
            {
                self.check_native(road, *native_width, *cart, road.decked())
                    .map_err(|e| format!("road {id}: {e}"))?;
            } else if self.blocks_road(road, road.radius()) {
                return Err("relief would intersect a road".into());
            }
        }
        Ok(())
    }

    pub(crate) fn check_walks(
        &self,
        legs: impl IntoIterator<Item = ([DVec2; 2], crate::basis::Ribbon)>,
    ) -> Result<(), String> {
        for ([a, b], ribbon) in legs {
            for width in crate::kit::vehicles::bodies(ribbon) {
                let near = format!(
                    "the leg [{:.1},{:.1}]-[{:.1},{:.1}] for a {width:.2} m body",
                    a.x, a.y, b.x, b.y
                );
                if self
                    .wet_uncarried(a, b, DVec2::splat(width))
                    .map_err(|e| format!("{near}: {e}"))?
                {
                    return Err(format!("{near}: walking footprint crosses water"));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn decks(&self) -> Decks<'_> {
        Decks(&self.decks)
    }

    // The resident field reads its own ground, which never fails.

    pub(crate) fn grounded(&self, a: DVec2, b: DVec2, size: DVec2) -> Vec<[DVec2; 2]> {
        self.decks()
            .grounded(&mut &*self, a, b, size)
            .expect("resident ground")
    }

    pub(crate) fn wet_uncarried(&self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String> {
        self.decks().wet_uncarried(&mut &*self, a, b, size)
    }

    pub(crate) fn seat_foot(
        &self,
        leg: [DVec2; 2],
        size: DVec2,
        p: &mut DVec3,
        inset: f64,
    ) -> bool {
        self.decks()
            .seat_foot(&mut &*self, leg, size, p, inset)
            .expect("resident ground")
    }
}

pub(crate) trait Ground {
    fn height(&mut self, p: DVec2) -> Result<f64, String>;
    fn wet_footprint(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String>;
}

impl Ground for &Field {
    fn height(&mut self, p: DVec2) -> Result<f64, String> {
        Ok(Field::height(self, p))
    }

    fn wet_footprint(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String> {
        Ok(self.grid.wet_footprint(a, b, size))
    }
}

impl Ground for &super::Lattice {
    fn height(&mut self, p: DVec2) -> Result<f64, String> {
        Ok(super::Lattice::height(self, p))
    }

    fn wet_footprint(&mut self, a: DVec2, b: DVec2, size: DVec2) -> Result<bool, String> {
        Ok(super::Lattice::wet_footprint(self, a, b, size))
    }
}

type Ride<'a> = (&'a Deck, [(f64, f64); 2]);

#[derive(Clone, Copy)]
pub(crate) struct Decks<'d>(pub &'d [Deck]);

impl<'d> Decks<'d> {
    pub(crate) fn rides(
        self,
        ground: &mut impl Ground,
        a: DVec2,
        b: DVec2,
        size: DVec2,
    ) -> Result<Vec<Ride<'d>>, String> {
        if a == b {
            return Ok(Vec::new());
        }
        let mut rides = Vec::new();
        for deck in self.0 {
            if let Some(ends) = deck.carries(ground, a, b, deck.half_body(a, b, size))? {
                rides.push((deck, ends));
            }
        }
        // Decks that overlap along the leg cannot both carry it: the
        // first one it reaches does.
        rides.sort_by(|x, y| x.1[0].0.total_cmp(&y.1[0].0));
        let mut reached = f64::NEG_INFINITY;
        rides.retain(|(_, [(enter, _), (leave, _)])| {
            let clear = *enter >= reached;
            if clear {
                reached = *leave;
            }
            clear
        });
        Ok(rides)
    }

    pub(crate) fn grounded(
        self,
        ground: &mut impl Ground,
        a: DVec2,
        b: DVec2,
        size: DVec2,
    ) -> Result<Vec<[DVec2; 2]>, String> {
        let rides = self.rides(ground, a, b, size)?;
        if rides.is_empty() {
            return Ok(vec![[a, b]]);
        }
        let length = a.distance(b);
        let reach = ((b - a) / length).abs().dot(size) * 0.5 / length;
        let mut parts = Vec::new();
        let mut from = 0.;
        for (_, [(enter, _), (leave, _)]) in rides {
            if enter - reach > from + 1e-9 {
                parts.push([a.lerp(b, from), a.lerp(b, enter - reach)]);
            }
            from = f64::max(from, leave + reach);
        }
        if from < 1. - 1e-9 {
            parts.push([a.lerp(b, from), b]);
        }
        Ok(parts)
    }

    pub(crate) fn wet_uncarried(
        self,
        ground: &mut impl Ground,
        a: DVec2,
        b: DVec2,
        size: DVec2,
    ) -> Result<bool, String> {
        let parts = self.grounded(ground, a, b, size)?;
        for &[p, q] in &parts {
            if ground.wet_footprint(p, q, size)? {
                return Ok(true);
            }
        }
        for &[p, q] in &parts {
            for deck in self.0 {
                let Some([t0, t1]) = deck.overlap(p, q, deck.half_body(a, b, size)) else {
                    continue;
                };
                let [s0, s1] = [t0, t1].map(|t| deck.station_along(p.lerp(q, t)));
                let inner = deck
                    .stations(s0, s1)
                    .map(|s| t0 + (t1 - t0) * (s - s0) / (s1 - s0));
                for t in [t0].into_iter().chain(inner).chain([t1]) {
                    let x = p.lerp(q, t);
                    let gap = deck.top(deck.station_along(x)) - ground.height(x)?;
                    let step = deck.kit().landing_step;
                    if gap.abs() > step {
                        return Err(format!(
                            "walking footprint meets a deck {:.2} m off its top near [{:.1},{:.1}], more than its kit's {step} m landing step",
                            gap.abs(),
                            x.x,
                            x.y
                        ));
                    }
                }
            }
        }
        Ok(false)
    }

    pub(crate) fn profile(
        self,
        ground: &mut impl Ground,
        points: Vec<DVec3>,
        lift: f64,
        size: DVec2,
        half: i32,
    ) -> Result<Vec<DVec3>, String> {
        if self.0.is_empty() {
            return crate::basis::lattice_profile(points, lift, half, |p| ground.height(p));
        }
        let mut path = vec![points[0]];
        let rest = |ground: &mut _, path: &mut Vec<DVec3>, to: DVec3| -> Result<(), String> {
            let from = *path.last().unwrap();
            if from.xz() != to.xz() {
                let leg = crate::basis::lattice_profile(vec![from, to], lift, half, |p| {
                    Ground::height(ground, p)
                })?;
                path.extend_from_slice(&leg[1..]);
            }
            Ok(())
        };
        for pair in points.windows(2) {
            let (a, b) = (pair[0].xz(), pair[1].xz());
            for (deck, ends) in self.rides(ground, a, b, size)? {
                let on = deck.walk(a, b, ends, lift);
                // A leg that starts on the deck starts at its top.
                let last = path.last_mut().unwrap();
                if last.xz() == on[0].xz() {
                    *last = on[0];
                }
                rest(ground, &mut path, on[0])?;
                path.extend(on.into_iter().skip(1));
            }
            rest(ground, &mut path, pair[1])?;
            if path.len() > 4096 {
                return Err("terrain profile exceeds 4096 points".into());
            }
        }
        Ok(path)
    }

    pub(crate) fn seat_foot(
        self,
        ground: &mut impl Ground,
        [a, b]: [DVec2; 2],
        size: DVec2,
        p: &mut DVec3,
        inset: f64,
    ) -> Result<bool, String> {
        for (deck, _) in self.rides(ground, a, b, size)? {
            if let Some(s) = deck.station(p.xz()) {
                deck.seat_foot(s, p, inset);
                return Ok(true);
            }
        }
        Ok(false)
    }
}

// Lay the deck of every crossing road over the field's current water.
fn lay(field: &Field, roads: &BTreeMap<String, Road>) -> Result<Arc<Vec<Deck>>, String> {
    let mut decks = Vec::new();
    let mut owners = Vec::new();
    for (id, road) in roads {
        let Road::Native {
            native_width,
            cart,
            points,
            deck: Some(plan),
            ..
        } = road
        else {
            continue;
        };
        let fail = |e: String| format!("road {id}: deck {e}");
        let index = kit(&plan.kit).map_err(fail)?;
        let kit = &kits()[index].1;
        let load = if *cart { Load::Cart } else { Load::Foot };
        if !kit.loads.contains(&load) {
            return Err(fail(format!(
                "kit {} cannot carry a {} road",
                plan.kit,
                if *cart { "cart" } else { "foot" }
            )));
        }
        let before = decks.len();
        for pair in points.windows(2) {
            let leg = [pair[0], pair[1]];
            match &kit.form {
                Form::Span(_) | Form::Arch(_) => {
                    design(field, index, leg, *native_width, *cart, &mut decks)
                }
                Form::Steps(steps) => {
                    climb(field, (kit, steps), leg, *native_width, index, &mut decks)
                }
            }
            .map_err(fail)?;
        }
        if decks.len() == before {
            return Err(fail(match kit.form {
                Form::Span(_) | Form::Arch(_) => "has no water to cross".into(),
                Form::Steps(_) => "has no bank steep enough for steps".into(),
            }));
        }
        owners.resize(decks.len(), id);
    }
    // One river crossing is one structure on one road, so closing the road
    // closes it. Where two decks cross, the network joins them: their tops
    // must meet there within a landing step.
    for i in 0..decks.len() {
        for j in i + 1..decks.len() {
            let [x, y] = [&decks[i], &decks[j]];
            if owners[i] != owners[j] && x.shares_run(y) {
                let at = y.a.midpoint(y.b);
                return Err(format!(
                    "road {}: deck would stand in the deck of road {} near [{:.1},{:.1}]",
                    owners[j], owners[i], at.x, at.y
                ));
            }
            let (u, v) = (x.b - x.a, y.b - y.a);
            let d = u.perp_dot(v);
            if d == 0. {
                continue;
            }
            let [t, w] = [(y.a - x.a).perp_dot(v) / d, (y.a - x.a).perp_dot(u) / d];
            if !(0. ..=1.).contains(&t) || !(0. ..=1.).contains(&w) {
                continue;
            }
            let at = x.a + u * t;
            let gap = (x.top(x.len() * t) - y.top(y.len() * w)).abs();
            let step = x.kit().landing_step.min(y.kit().landing_step);
            if gap > step {
                return Err(format!(
                    "road {}: deck meets the deck of road {} at [{:.1},{:.1}] {gap:.2} m apart, more than a {step} m landing step",
                    owners[j], owners[i], at.x, at.y
                ));
            }
        }
    }
    Ok(Arc::new(decks))
}

// The wet samples of one straight segment and what a deck over them must
// clear: at each station, the lowest level its top may have.
struct Clearance {
    levels: Vec<(f64, f64)>,
    arches: Vec<Opening>,
}

// A line clears every wet sample's surface by the freeboard and the deck's
// own thickness. Arches clear their own undersides by the ring and the
// paving, the fewest side by side first.
fn clearances(form: &Form, wet: &[(f64, f64)], length: f64) -> Vec<Result<Clearance, String>> {
    let arch = match form {
        Form::Span(span) => {
            let raise = |&(s, surface)| (s, surface + span.freeboard + span.deck_thickness);
            return vec![Ok(Clearance {
                levels: wet.iter().map(raise).collect(),
                arches: Vec::new(),
            })];
        }
        Form::Arch(arch) => arch,
        Form::Steps(_) => unreachable!("steps cross no water"),
    };
    // Abutments need dry ground between two runs of water, or one row of
    // arches crosses both.
    let mut runs: Vec<([f64; 2], f64)> = Vec::new();
    for &(s, surface) in wet {
        match runs.last_mut() {
            Some(([_, to], high)) if s - *to < 2. * arch.margin + arch.pier => {
                (*to, *high) = (s, high.max(surface));
            }
            _ => runs.push(([s, s], surface)),
        }
    }
    (1..=arch.openings)
        .map(|n| {
            let mut arches = Vec::new();
            for &(run, surface) in &runs {
                arches.extend(arch.span(run, surface, n)?);
            }
            let count = (length / STEP).ceil() as usize;
            let levels = (0..=count)
                .map(|i| (i as f64 * STEP).min(length))
                .filter_map(|s| {
                    let over = arches.iter().filter_map(|a| a.over(s, arch.ring));
                    let top = over.reduce(f64::max)?;
                    Some((s, top + arch.cover))
                })
                .collect();
            Ok(Clearance { levels, arches })
        })
        .collect()
}

// Along one straight segment, the deck is the lowest line within its grade
// that clears the water as its kit asks (the surface is the highest across
// the road's width). It runs out from the water until that line meets the
// ground, which must happen before the segment ends.
fn design(
    field: &Field,
    index: usize,
    [p, q]: [DVec2; 2],
    width: f64,
    cart: bool,
    decks: &mut Vec<Deck>,
) -> Result<(), String> {
    let kit = &kits()[index].1;
    let length = p.distance(q);
    let count = (length / STEP).ceil() as usize;
    let across = (q - p).perp() / length * (width * 0.5);
    let mut wet = Vec::new();
    for i in 0..=count {
        let s = (i as f64 * STEP).min(length);
        let c = p.lerp(q, s / length);
        let surface = [c - across, c, c + across]
            .into_iter()
            .filter(|e| e.abs().max_element() < f64::from(field.plan.half()))
            .filter_map(|e| {
                field
                    .grid
                    .map_water(i32::from(field.plan.side), e)
                    .surface_elevation
            })
            .reduce(f64::max);
        wet.extend(surface.map(|surface| (s, surface)));
    }
    if wet.is_empty() {
        return Ok(());
    }
    // Arches that fit the river say more about the banks than those that
    // do not.
    let (mut unfit, mut refusal) = (None, None);
    for clear in clearances(&kit.form, &wet, length) {
        match clear.map(|c| span(field, index, [p, q], width, cart, &c)) {
            Ok(Ok(laid)) => {
                decks.extend(laid);
                return Ok(());
            }
            Ok(Err(e)) => refusal = Some(e),
            Err(e) => unfit = Some(e),
        }
    }
    Err(refusal.or(unfit).expect("every kit tries one clearance"))
}

fn span(
    field: &Field,
    index: usize,
    [p, q]: [DVec2; 2],
    width: f64,
    cart: bool,
    clear: &Clearance,
) -> Result<Vec<Deck>, String> {
    let kit = &kits()[index].1;
    let form = kit.form.bearing().expect("a kit that crosses water");
    let grade = if cart {
        form.max_grade.min(super::CART_GRADE)
    } else {
        form.max_grade
    };
    let length = p.distance(q);
    let count = (length / STEP).ceil() as usize;
    let station = |i: usize| (i as f64 * STEP).min(length);
    let at = |s: f64| p.lerp(q, s / length);
    let mut decks = Vec::new();
    // Each clearance holds for one sample spacing either side before the
    // line falls away at the grade: the deck's straight pieces between its
    // samples then pass above every clearance, not just at the samples.
    let envelope = |s: f64| {
        (clear.levels.iter())
            .map(|&(w, c)| c - grade * ((s - w).abs() - STEP).max(0.))
            .fold(f64::NEG_INFINITY, f64::max)
    };
    let above = |s: f64| envelope(s) - field.height(at(s));
    // Each wet run starts a deck; neighbours that share ground under the
    // line merge into one.
    let mut i = 0;
    while i <= count {
        if !clear.levels.iter().any(|&(w, _)| w == station(i)) {
            i += 1;
            continue;
        }
        let (mut lo, mut hi) = (i, i);
        while lo > 0 && above(station(lo - 1)) > 0. {
            lo -= 1;
        }
        while hi < count && above(station(hi + 1)) > 0. {
            hi += 1;
        }
        let near = |s: f64| {
            let e = at(s);
            format!("near [{:.1},{:.1}]", e.x, e.y)
        };
        if lo == 0 || hi == count {
            let end = if lo == 0 { 0. } else { length };
            return Err(format!(
                "would not meet the bank before the road turns {}",
                near(end)
            ));
        }
        // Where the line meets the ground between two samples.
        let meet = |inside: f64, outside: f64| {
            let (u, v) = (above(inside), above(outside));
            inside + (outside - inside) * u / (u - v)
        };
        let s0 = meet(station(lo), station(lo - 1));
        let s1 = meet(station(hi), station(hi + 1));
        let span = s1 - s0;
        if span > kit.max_span {
            return Err(format!(
                "would span {span:.1} m {}, longer than its kit's {:.1} m",
                near(s0),
                kit.max_span
            ));
        }
        // Each seat straddles its end of the deck, half on the bank behind.
        for end in [s0, s1] {
            let [from, to] = [-0.5, 0.5].map(|k| (end + k * form.seat).clamp(0., length));
            let grade = (field.height(at(to)) - field.height(at(from))).abs() / (to - from);
            if grade > form.bank_grade {
                return Err(format!(
                    "seat would rest on a {:.0}% bank {}, steeper than its kit's {:.0}%",
                    grade * 100.,
                    near(end),
                    form.bank_grade * 100.
                ));
            }
        }
        let n = ((span / STEP).ceil() as usize).max(1);
        let step = span / n as f64;
        let heights = (0..=n)
            .map(|k| envelope(s0 + k as f64 * step).max(field.height(at(s0 + k as f64 * step))))
            .collect();
        let arches = (clear.arches.iter())
            .filter(|a| (s0..=s1).contains(&a.from))
            .map(|a| Opening {
                from: a.from - s0,
                ..*a
            })
            .collect();
        decks.push(Deck {
            a: at(s0),
            b: at(s1),
            half: width * 0.5 + kit.kerb,
            step,
            heights,
            arches,
            kit: DeckKit(index),
        });
        i = hi + 1;
    }
    Ok(decks)
}

// Along one straight segment, every stretch of ground steeper than the kit
// walks gets a flight. It starts at the stretch's brow and comes down at the
// kit's pitch, or at the bank's where that is gentler, until a tread meets
// the ground at its foot, which must happen before the segment ends.
fn climb(
    field: &Field,
    (kit, form): (&Kit, &Steps),
    [p, q]: [DVec2; 2],
    width: f64,
    index: usize,
    decks: &mut Vec<Deck>,
) -> Result<(), String> {
    let length = p.distance(q);
    let count = (length / STEP).ceil() as usize;
    let station = |i: usize| (i as f64 * STEP).min(length);
    let at = |s: f64| p.lerp(q, s / length);
    let ground = |s: f64| field.height(at(s));
    let near = |s: f64| {
        let e = at(s);
        format!("near [{:.1},{:.1}]", e.x, e.y)
    };
    // +1 where the next sample is a steep climb, -1 a steep fall.
    let steep = |i: usize| {
        let rise = ground(station(i + 1)) - ground(station(i));
        let over = rise.abs() > form.from_grade * (station(i + 1) - station(i));
        if over { rise.signum() } else { 0. }
    };
    let mut i = 0;
    while i < count {
        let way = steep(i);
        if way == 0. {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < count && steep(j) == way {
            j += 1;
        }
        let (brow, down) = if way > 0. { (j, -1.) } else { (i, 1.) };
        let brow = station(brow);
        let bank = station(j) - station(i);
        let high = ground(brow);
        // The fewest risers that reach the ground they come down to.
        let flight = (1..=(kit.max_span / form.tread) as usize)
            .map(|n| (n, (n as f64 * form.tread).max(bank)))
            .take_while(|&(_, run)| run <= kit.max_span)
            .map(|(n, run)| (n, run, brow + down * run))
            .take_while(|&(.., foot)| (0. ..=length).contains(&foot))
            .find(|&(n, _, foot)| high - ground(foot) <= form.riser * n as f64 + 1e-9);
        let Some((n, run, foot)) = flight else {
            return Err(format!(
                "has no room for its steps before the road ends or its {:.1} m limit {}",
                kit.max_span,
                near(brow)
            ));
        };
        let drop = high - ground(foot);
        let clear = (1..(run / STEP) as usize)
            .map(|k| k as f64 * STEP)
            .all(|d| ground(brow + down * d) <= high - drop * d / run + kit.landing_step);
        if drop <= 0. || !clear {
            return Err(format!("would run its steps into the bank {}", near(brow)));
        }
        let ends = [brow, foot];
        let levels = [high, high - drop];
        let first = usize::from(foot < brow);
        let heights = (0..=n)
            .map(|k| k as f64 / n as f64)
            .map(|t| levels[first] + (levels[1 - first] - levels[first]) * t)
            .collect();
        decks.push(Deck {
            a: at(ends[first]),
            b: at(ends[1 - first]),
            half: width * 0.5 + kit.kerb,
            step: run / n as f64,
            heights,
            arches: Vec::new(),
            kit: DeckKit(index),
        });
        i = j.max((foot / STEP).ceil() as usize);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{Session, World};
    use glam::DVec2;
    use serde_json::json;

    fn world(peak: u8, roads: serde_json::Value) -> World {
        let mut s = Session::default();
        let mut map = json!({"op":"map","plan":{
            "relief":{"seed":73,"peak":peak,"half_pass":10,"side":384},
            "hydrology":{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"runoff_mm_day":20},
            "roads":roads,"sites":{}}});
        if peak > 1 {
            map["plan"]["bench"] = json!({"min":[126,-46],"max":[146,-24]});
        }
        s.execute(serde_json::from_value(map).unwrap()).unwrap();
        s.world
    }

    // Rails stay open wherever an admitted leg or another deck meets a
    // deck's side, and bents stand only over water, founded below the
    // lowest bed under each post.
    #[test]
    fn rails_open_where_legs_meet_a_deck_and_bents_found_on_the_bed() {
        let deck = |points: serde_json::Value| json!({"native_width":1.2,"cart":true,"points":points,"deck":{"kit":"timber"}});
        let widest = |w: &World| -> Vec<_> {
            let legs = w.snapshot().walked_legs().unwrap().into_iter();
            legs.map(|(leg, r)| (leg, crate::kit::vehicles::bodies(r).fold(0., f64::max)))
                .collect()
        };
        // A spur meets the bridge's west side at z = -49; nothing meets
        // its return deck.
        let w = world(
            14,
            json!({"bridge":deck(json!([[130,-46],[130,-66],[136,-66],[136,-40]])),
                "spur":{"native_width":1.2,"cart":true,"points":[[128,-40],[128,-49],[130,-49]]}}),
        );
        let (field, legs) = (w.relief.as_ref().unwrap(), widest(&w));
        let [west, east] = [130., 136.].map(|x| field.decks.iter().find(|d| d.a.x == x).unwrap());
        let cart = crate::kit::vehicles::bodies(crate::basis::Ribbon::Cart).fold(0., f64::max);
        let junction = west.station_along(DVec2::new(130., -49.));
        let open = west.openings(field, &legs, 0.06);
        let [lo, hi] = [junction - cart * 0.5, junction + cart * 0.5];
        let clear = |o: &&[f64; 2]| o[0] <= lo.max(0.) && hi.min(west.len()) <= o[1];
        assert!(open.iter().flatten().any(|o| clear(&o)), "{open:?}");
        assert!(east.openings(field, &legs, 0.06).iter().all(Vec::is_empty));
        // Two decks that cross open both sides of each other.
        let w = world(
            14,
            json!({"x":deck(json!([[134,-42],[134,-66]])),"y":deck(json!([[138,-44],[130,-64]]))}),
        );
        let (field, legs) = (w.relief.as_ref().unwrap(), widest(&w));
        for d in field.decks.iter() {
            let open = d.openings(field, &legs, 0.06);
            assert!(open.iter().all(|side| !side.is_empty()), "{open:?}");
        }
        // Bents over the channel stand on the bed under their own posts.
        let w = world(1, json!({"r":deck(json!([[138,-38],[156,-72]]))}));
        let field = w.relief.as_ref().unwrap();
        let d = &field.decks[0];
        let bents = d.bents(field);
        assert!(!bents.is_empty());
        let wet = |p: DVec2| field.grid.water_at(p).depth > 0.;
        let along = (d.b - d.a).normalize();
        for bent in &bents {
            assert!(bent.posts.iter().any(|&(p, _)| wet(p)));
            for (p, foot) in bent.posts {
                for [u, v] in [[-1., -1.], [-1., 1.], [1., -1.], [1., 1.]] {
                    let corner = p + (along * u + along.perp() * v) * super::BENT_FOOT;
                    assert!(foot < field.height(corner), "post at {p} founded at {foot}");
                }
            }
        }
    }
}
