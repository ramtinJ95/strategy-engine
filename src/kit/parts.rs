//! Shared parts in assets/parts.json: one recipe, many placements.
//!
//! A placement gives a part a frame: a centre, three unit axes and a
//! half-extent along each. Every corner of a recipe is an anchor, as a
//! fraction of those half-extents, plus an offset in metres along the
//! same axes. An opening can then stretch a window part while its frame
//! timbers keep their size. The geometry expands each placement into
//! pieces for picking, probes, shelter and support; the renderer draws
//! the same recipe once per placement from one shared mesh.
use super::Finish;
use glam::Vec3;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    f32::consts::{PI, TAU},
    ops::Range,
    sync::LazyLock,
};

/// Where a recipe face takes its paint from.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(untagged)]
pub(crate) enum Surface {
    Slot(Slot),
    Finish(Finish),
}

/// Kit roles resolve through assets/buildings.json; placement slots come
/// from each placement, such as the glazing or the wall it sits in.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Slot {
    Frame,
    Foundation,
    Placed,
    Wall,
}

/// One coordinate along a frame axis: anchor × half-extent + metres.
type Coordinate = [f32; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Corner {
    pub anchor: Vec3,
    pub offset: Vec3,
}

impl Corner {
    fn new([x, y, z]: [Coordinate; 3]) -> Self {
        Self {
            anchor: Vec3::new(x[0], y[0], z[0]),
            offset: Vec3::new(x[1], y[1], z[1]),
        }
    }
}

/// A round head over an opening. The spring line lies `rise` metres
/// below the top of the frame; the arch spans the frame's full width.
/// Radii are measured outward from the opening in metres.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Arch {
    rise: f32,
    segments: u8,
    /// Without an inner radius the arch is a filled half disc.
    #[serde(default)]
    inner: Option<f32>,
    outer: f32,
    depth: f32,
}

/// Fill between an arch and the square corners above its spring line.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spandrel {
    rise: f32,
    segments: u8,
    radius: f32,
    corner: [f32; 2],
    depth: f32,
}

/// A body turned about the frame's vertical axis, such as staves or a
/// hoop. Each ring is (height anchor, radius anchor, radius offset in
/// metres).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Drum {
    segments: u8,
    rings: Vec<[f32; 3]>,
    /// Close the bottom and top rings.
    caps: bool,
    /// Turn every ring by this fraction of a segment, at least none and
    /// less than a whole one: a half turn sets a four-sided drum square
    /// to its frame, as a hipped roof.
    #[serde(default)]
    turn: f32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    Box([[Coordinate; 3]; 2]),
    Arch(Arch),
    Spandrel(Spandrel),
    Drum(Drum),
}

/// A light a part carries, such as the candle behind a pane or the flame
/// in a lantern. Wherever the part is placed, the renderer lights the scene
/// around it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Light {
    at: [Coordinate; 3],
    /// sRGB.
    color: [u8; 3],
    /// Linear light a metre away.
    pub strength: f32,
    /// Metres at which nothing of it is left.
    pub reach: f32,
    /// The frame axis it shines along; all around when absent.
    #[serde(default)]
    pub out: Option<[f32; 3]>,
    /// Civil minutes it burns from and until.
    pub hours: [u16; 2],
    /// The part of a prop it goes out with, as an element's `of`.
    #[serde(default)]
    pub of: Option<String>,
}

impl Light {
    /// The farthest a light may reach, which bounds how many share a spot.
    const FARTHEST: f32 = 16.;

    pub(crate) fn corner(&self) -> Corner {
        Corner::new(self.at)
    }

    /// Its colour in linear light.
    pub(crate) fn color(&self) -> Vec3 {
        let linear = |c: u8| {
            let c = f32::from(c) / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        Vec3::from(self.color.map(linear))
    }

    fn check(&self) -> Result<(), String> {
        let unit = self.out.is_none_or(|o| Vec3::from(o).is_normalized());
        let hours = self.hours.iter().all(|m| *m <= crate::Environment::LAST);
        if self.strength > 0. && self.reach > 0. && self.reach <= Self::FARTHEST && unit && hours {
            Ok(())
        } else {
            Err(format!(
                "a light needs a strength, a reach up to {} m, a unit direction and civil minutes",
                Self::FARTHEST
            ))
        }
    }
}

/// Smoke a part lets out, such as a chimney's, while the fire it serves
/// burns.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Smoke {
    at: [Coordinate; 3],
    /// Metres across the flue.
    pub width: f32,
    /// The part whose light is that fire. Once it is broken on its site,
    /// there is no smoke.
    of: String,
    #[serde(skip)]
    pub fire: PartId,
    /// When that burns.
    #[serde(skip)]
    pub hours: [u16; 2],
}

impl Smoke {
    pub(crate) fn corner(&self) -> Corner {
        Corner::new(self.at)
    }
}

/// A shared part fixed to a larger piece of a kit, which says what `at` is
/// measured from.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Fitting {
    pub part: String,
    /// Metres along each axis of its frame.
    pub size: [f32; 3],
    pub at: [f32; 3],
}

impl Fitting {
    pub(crate) fn check(&self) -> Result<(), String> {
        let Some(part) = parts().find(&self.part) else {
            return Err(format!("holds an unknown part {}", self.part));
        };
        let half = Vec3::from(self.size) * 0.5;
        if half.min_element() <= 0. || !parts().fits(part, half) {
            return Err(format!("is too small for part {}", self.part));
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Item {
    Light { light: Light },
    Smoke { smoke: Smoke },
    Element(Element),
}

#[derive(Debug, Deserialize)]
struct Element {
    #[serde(flatten)]
    shape: Shape,
    finish: Surface,
    /// The height cloth hangs from: what is below flutters in the wind, the
    /// more the lower.
    #[serde(default)]
    hangs: Option<Coordinate>,
    /// The part of a prop it belongs to, by the name assets/props.json gives
    /// it; a prop of one part needs none.
    of: Option<String>,
}

/// Solid boxes stay boxes for collision; curved work becomes triangles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Prim {
    Box([Corner; 2], Surface),
    Triangle([Corner; 3], Surface),
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct PartId(pub u16);

pub(crate) struct Parts {
    names: Vec<String>,
    prims: Vec<Vec<Prim>>,
    /// For each of those, the height it hangs from as cloth, if it does.
    hangs: Vec<Vec<Option<Coordinate>>>,
    /// The runs of each recipe that draw one named part, in order.
    runs: Vec<Vec<(Option<String>, Range<usize>)>>,
    lights: Vec<Vec<Light>>,
    smokes: Vec<Vec<Smoke>>,
}

static PARTS: LazyLock<Result<Parts, String>> =
    LazyLock::new(|| Parts::load(include_str!("../../assets/parts.json")));

pub(crate) fn parts() -> &'static Parts {
    PARTS
        .as_ref()
        .unwrap_or_else(|e| panic!("assets/parts.json: {e}"))
}

impl Parts {
    pub(crate) fn load(json: &str) -> Result<Self, String> {
        let recipes: BTreeMap<String, Vec<Item>> =
            serde_json::from_str(json).map_err(|e| e.to_string())?;
        let mut parts = Self {
            names: Vec::new(),
            prims: Vec::new(),
            hangs: Vec::new(),
            runs: Vec::new(),
            lights: Vec::new(),
            smokes: Vec::new(),
        };
        for (name, items) in recipes {
            let (mut prims, mut lights, mut smokes) = (Vec::new(), Vec::new(), Vec::new());
            let mut hangs = Vec::new();
            let mut runs: Vec<(Option<String>, Range<usize>)> = Vec::new();
            for item in items {
                let start = prims.len();
                let e = match item {
                    Item::Light { light } => {
                        light.check().map_err(|m| format!("{name}: {m}"))?;
                        lights.push(light);
                        continue;
                    }
                    Item::Smoke { smoke } if smoke.width > 0. => {
                        smokes.push(smoke);
                        continue;
                    }
                    Item::Smoke { .. } => {
                        return Err(format!("{name}: smoke needs a flue with a width"));
                    }
                    Item::Element(e) => e,
                };
                (e.shape.emit(e.finish, &mut prims)).map_err(|m| format!("{name}: {m}"))?;
                hangs.resize(prims.len(), e.hangs);
                match runs.last_mut().filter(|(of, _)| *of == e.of) {
                    Some((_, run)) => run.end = prims.len(),
                    None => runs.push((e.of, start..prims.len())),
                }
            }
            if prims.is_empty() {
                return Err(format!("{name} needs at least one element"));
            }
            // Anchors stay inside the frame so a sweep can bound a
            // placement from its half-extents and the largest offset.
            if prims
                .iter()
                .flat_map(Prim::corners)
                .chain(lights.iter().map(Light::corner))
                .chain(smokes.iter().map(Smoke::corner))
                .any(|c| c.anchor.abs().max_element() > 1. || c.offset.abs().max_element() > 1.)
            {
                return Err(format!(
                    "{name}: anchors must be within ±1 and offsets within ±1 m"
                ));
            }
            // Rotors and blocks instance this part as the unit cube.
            let unit = [-1., 1.].map(|a| Corner {
                anchor: Vec3::splat(a),
                offset: Vec3::ZERO,
            });
            if name == "block" && prims != [Prim::Box(unit, Surface::Slot(Slot::Placed))] {
                return Err("block must be the unit box painted by its placement".into());
            }
            parts.names.push(name);
            parts.prims.push(prims);
            parts.hangs.push(hangs);
            parts.runs.push(runs);
            parts.lights.push(lights);
            parts.smokes.push(smokes);
        }
        for smoke in parts.smokes.iter_mut().flatten() {
            let fire = parts.names.iter().position(|n| *n == smoke.of);
            let Some((fire, light)) = fire.and_then(|i| Some((i, parts.lights[i].first()?))) else {
                return Err(format!("smoke of {}, which is no light", smoke.of));
            };
            (smoke.fire, smoke.hours) = (PartId(fire as u16), light.hours);
        }
        if parts.find("block").is_none() {
            return Err("block, the unit box rotors and blocks instance, is missing".into());
        }
        Ok(parts)
    }

    pub(crate) fn find(&self, name: &str) -> Option<PartId> {
        let i = self.names.iter().position(|n| n == name)?;
        Some(PartId(i as u16))
    }

    pub(crate) fn id(&self, name: &str) -> PartId {
        self.find(name)
            .unwrap_or_else(|| panic!("assets/parts.json has no part {name}"))
    }

    pub(crate) fn prims(&self, id: PartId) -> &[Prim] {
        &self.prims[usize::from(id.0)]
    }

    /// The height each of its prims hangs from as cloth, if it does.
    pub(crate) fn hangs(&self, id: PartId) -> &[Option<Coordinate>] {
        &self.hangs[usize::from(id.0)]
    }

    /// The runs of its shapes that draw one named part each.
    pub(crate) fn runs(&self, id: PartId) -> &[(Option<String>, Range<usize>)] {
        &self.runs[usize::from(id.0)]
    }

    pub(crate) fn lights(&self, id: PartId) -> &[Light] {
        &self.lights[usize::from(id.0)]
    }

    /// The smoke of a part placed beside these, each with its fire among
    /// them, or none if the part holds that itself. Only fires that stand
    /// smoke.
    pub(crate) fn smokes<'a, 'b>(
        &'a self,
        id: PartId,
        beside: &'b [Placement],
    ) -> impl Iterator<Item = (&'a Smoke, Option<&'b Placement>)> {
        self.smokes[usize::from(id.0)].iter().filter_map(move |s| {
            let fire = beside.iter().find(|p| p.part == s.fire);
            (s.fire == id || fire.is_some()).then_some((s, fire.filter(|_| s.fire != id)))
        })
    }

    /// Every light a part carries, once each.
    pub(crate) fn kinds_of_light(&self) -> impl Iterator<Item = &Light> {
        self.lights.iter().flatten()
    }

    pub(crate) fn len(&self) -> usize {
        self.prims.len()
    }

    /// Whether the part fits an opening of these half-extents: every box
    /// keeps a positive extent, and no corner tied to one edge of the frame
    /// crosses the opposite edge. So an arch springs above the sill and a
    /// crossbar under it stays inside the opening.
    pub(crate) fn fits(&self, id: PartId, half: Vec3) -> bool {
        let boxes = self.prims(id).iter().all(|p| match p {
            Prim::Box([lo, hi], _) => (hi.anchor * half + hi.offset)
                .cmpgt(lo.anchor * half + lo.offset)
                .all(),
            Prim::Triangle(..) => true,
        });
        let tied = self.prims(id).iter().flat_map(Prim::corners).all(|c| {
            let at = c.anchor * half + c.offset;
            (0..3).all(|i| match c.anchor[i] {
                1. => at[i] >= -half[i],
                -1. => at[i] <= half[i],
                _ => true,
            })
        });
        boxes && tied
    }

    /// The largest offset in metres along each axis, over every corner.
    pub(crate) fn reach(&self, id: PartId) -> Vec3 {
        self.prims(id)
            .iter()
            .flat_map(Prim::corners)
            .fold(Vec3::ZERO, |m, c| m.max(c.offset.abs()))
    }

    /// How far the cloth of a part hangs below its edge at most, `half` its half
    /// height. No wind moves any of it farther than that.
    pub(crate) fn drop(&self, id: PartId, half: f32) -> f32 {
        let hanging = self.prims(id).iter().zip(self.hangs(id));
        hanging
            .filter_map(|(prim, hang)| {
                let top = (*hang)?;
                let below = |c: Corner| half * (top[0] - c.anchor.y) + top[1] - c.offset.y;
                Some(prim.corners().map(below).fold(0., f32::max))
            })
            .fold(0., f32::max)
    }
}

impl Prim {
    pub(crate) fn corners(&self) -> impl Iterator<Item = Corner> + '_ {
        let all: &[Corner] = match self {
            Self::Box(c, _) => c,
            Self::Triangle(c, _) => c,
        };
        all.iter().copied()
    }
}

impl Shape {
    fn emit(&self, finish: Surface, out: &mut Vec<Prim>) -> Result<(), String> {
        match self {
            Self::Box([lo, hi]) => {
                if (0..3).any(|i| lo[i] == hi[i]) {
                    return Err("a box needs extent along every axis".into());
                }
                out.push(Prim::Box([Corner::new(*lo), Corner::new(*hi)], finish));
            }
            Self::Arch(a) => {
                if a.segments == 0 || a.rise <= 0. || a.inner.is_some_and(|r| r >= a.outer) {
                    return Err("an arch needs segments, a rise and inner < outer".into());
                }
                let ring = |k: u8, r: f32, z: f32| arc(a.rise, a.segments, k, r, z);
                let tri = |out: &mut Vec<Prim>, c: [Corner; 3]| out.push(Prim::Triangle(c, finish));
                let quad = |out: &mut Vec<Prim>, [p, q, r, s]: [Corner; 4]| {
                    tri(out, [p, q, r]);
                    tri(out, [p, r, s]);
                };
                for k in 0..a.segments {
                    for z in [-a.depth, a.depth] {
                        let [o0, o1] = [ring(k, a.outer, z), ring(k + 1, a.outer, z)];
                        if let Some(inner) = a.inner {
                            quad(out, [ring(k, inner, z), o0, o1, ring(k + 1, inner, z)]);
                        } else {
                            tri(out, [centre(a.rise, z), o0, o1]);
                        }
                    }
                    // Close the soffit and the extrados across the depth.
                    for r in a.inner.into_iter().chain([a.outer]) {
                        quad(
                            out,
                            [
                                ring(k, r, -a.depth),
                                ring(k + 1, r, -a.depth),
                                ring(k + 1, r, a.depth),
                                ring(k, r, a.depth),
                            ],
                        );
                    }
                }
            }
            Self::Drum(d) => d.emit(finish, out)?,
            Self::Spandrel(s) => {
                if s.segments < 2 || s.rise <= 0. {
                    return Err("a spandrel needs at least two segments and a rise".into());
                }
                // Each half fans from its square corner over a quarter of
                // the arch, closed by the jamb below and the head above.
                let half = s.segments / 2;
                let point = |anchor: [f32; 2], offset: [f32; 2], z| Corner {
                    anchor: Vec3::new(anchor[0], anchor[1], 0.),
                    offset: Vec3::new(offset[0], offset[1], z),
                };
                for (side, ks) in [(1., 0..=half), (-1., half..=s.segments)] {
                    for z in [-s.depth, s.depth] {
                        let corner = point([side, 1.], [side * s.corner[0], s.corner[1]], z);
                        let jamb = point([side, 1.], [side * s.corner[0], -s.rise], z);
                        let head = point([0., 1.], [0., s.corner[1]], z);
                        let curve = ks.clone().map(|k| arc(s.rise, s.segments, k, s.radius, z));
                        let mut rim: Vec<Corner> = curve.collect();
                        if side > 0. {
                            rim.insert(0, jamb);
                            rim.push(head);
                        } else {
                            rim.insert(0, head);
                            rim.push(jamb);
                        }
                        for pair in rim.windows(2) {
                            out.push(Prim::Triangle([corner, pair[0], pair[1]], finish));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

impl Drum {
    fn emit(&self, finish: Surface, out: &mut Vec<Prim>) -> Result<(), String> {
        let round = self.rings.iter().any(|&[_, r, o]| r != 0. || o != 0.);
        if self.segments < 3 || self.rings.len() < 2 || !round {
            return Err("a drum needs three segments, two rings and a radius".into());
        }
        if !(0. ..1.).contains(&self.turn) {
            return Err("a drum turns by less than one segment".into());
        }
        let n = f32::from(self.segments);
        let at = |[y, r, o]: [f32; 3], k: u8| {
            let (sin, cos) = (TAU * (f32::from(k) + self.turn) / n).sin_cos();
            Corner {
                anchor: Vec3::new(cos * r, y, sin * r),
                offset: Vec3::new(cos * o, 0., sin * o),
            }
        };
        let tri = |out: &mut Vec<Prim>, c| out.push(Prim::Triangle(c, finish));
        for pair in self.rings.windows(2) {
            for k in 0..self.segments {
                let [a, b] = [at(pair[0], k), at(pair[0], k + 1)];
                let [c, e] = [at(pair[1], k + 1), at(pair[1], k)];
                tri(out, [a, b, c]);
                tri(out, [a, c, e]);
            }
        }
        if self.caps {
            for ring in [self.rings[0], self.rings[self.rings.len() - 1]] {
                let centre = Corner {
                    anchor: Vec3::Y * ring[0],
                    offset: Vec3::ZERO,
                };
                for k in 0..self.segments {
                    tri(out, [centre, at(ring, k), at(ring, k + 1)]);
                }
            }
        }
        Ok(())
    }
}

fn centre(rise: f32, z: f32) -> Corner {
    Corner {
        anchor: Vec3::new(0., 1., 0.),
        offset: Vec3::new(0., -rise, z),
    }
}

// The arch follows the frame's width and the recipe's rise. With a rise
// equal to the half-width it is a semicircle.
fn arc(rise: f32, segments: u8, k: u8, radius: f32, z: f32) -> Corner {
    let (sin, cos) = (PI * f32::from(k) / f32::from(segments)).sin_cos();
    Corner {
        anchor: Vec3::new(cos, 1., 0.),
        offset: Vec3::new(cos * radius, sin * (rise + radius) - rise, z),
    }
}

/// One placement of a shared kit part (assets/parts.json). Its pieces
/// are the part expanded in this frame, so picking, probes, shelter and
/// support read the same record that the renderer instances.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placement {
    pub part: PartId,
    pub center: Vec3,
    /// Unit axes. Recipe anchors scale with `half` along each.
    pub units: [Vec3; 3],
    pub half: Vec3,
    /// Paints for the recipe's placed and wall slots.
    pub slots: [crate::basis::Paint; 2],
    pub pieces: Range<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kit_part_loads_and_bad_recipes_fail() {
        let parts = parts();
        for name in [
            "block", "glazed", "arched", "entrance", "chimney", "barrel", "crate", "woodpile",
        ] {
            assert!(!parts.prims(parts.id(name)).is_empty(), "{name}");
        }
        // A valid kit but for the drum's turn.
        let turned = |turn: &str| {
            let block =
                r#"{"box": [[[-1,0],[-1,0],[-1,0]],[[1,0],[1,0],[1,0]]], "finish": "placed"}"#;
            let drum = r#"{"segments": 4, "rings": [[-1, 1, 0], [1, 1, 0]], "caps": true"#;
            format!(
                r#"{{"block": [{block}], "p": [{{"drum": {drum}, "turn": {turn}}}, "finish": "oak"}}]}}"#
            )
        };
        assert!(Parts::load(&turned("0.5")).is_ok());
        for bad in [
            r#"{"p": []}"#,
            r#"{"p": [{"box": [[[0,0],[0,0],[0,0]],[[0,0],[1,0],[1,0]]], "finish": "frame"}]}"#,
            r#"{"p": [{"box": [[[-2,0],[-1,0],[-1,0]],[[1,0],[1,0],[1,0]]], "finish": "frame"}]}"#,
            r#"{"p": [{"arch": {"rise": 0.3, "segments": 4, "inner": 0.1, "outer": 0.05, "depth": 0.1}, "finish": "frame"}]}"#,
            r#"{"p": [{"drum": {"segments": 2, "rings": [[-1, 1, 0], [1, 1, 0]], "caps": false}, "finish": "oak"}]}"#,
            r#"{"p": [{"drum": {"segments": 8, "rings": [[-1, 0, 0], [1, 0, 0]], "caps": true}, "finish": "oak"}]}"#,
            &turned("1e38"),
            r#"{"block": [{"box": [[[-1,0],[-1,0],[-1,0]],[[1,0],[1,0],[1,0.1]]], "finish": "placed"}]}"#,
            r#"{"p": [{"box": [[[-1,0],[-1,0],[-1,0]],[[1,0],[1,0],[1,0]]], "finish": "placed"}]}"#,
            &turned("0.5").replace(
                "[{\"drum\"",
                r#"[{"light": {"at": [[0,0],[0,0],[0,0]], "color": [255,180,90], "strength": 1, "reach": 90, "hours": [0,60]}}, {"drum""#,
            ),
        ] {
            assert!(Parts::load(bad).is_err(), "{bad}");
        }
        // The arch springs 0.34 m and its crossbar hangs 0.375 m below the
        // head: a 0.25 m opening would put both under the sill.
        let arched = parts.id("arched");
        assert!(!parts.fits(arched, Vec3::new(0.34, 0.125, 1.)));
        assert!(parts.fits(arched, Vec3::new(0.34, 0.54, 1.)));
    }
}
