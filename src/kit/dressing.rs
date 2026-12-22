//! Yard dressing in assets/props.json: barrels, produce crates and
//! woodpiles set out beside buildings. Not sites: nothing is saved,
//! picked or routed around; `crate::dressing` derives every placement.
//!
//! Part recipes use the shared-part record (anchor × half-extent +
//! metres along each frame axis, and a finish or the placement's paint
//! slot), so they can move into the shared part library unchanged.
use super::{Archetype, Finish};
use glam::Vec3;
use serde::Deserialize;
use std::{collections::BTreeMap, f32::consts::TAU, sync::LazyLock};

/// Where a recipe face takes its paint from.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(untagged)]
pub(crate) enum Surface {
    Slot(Slot),
    Finish(Finish),
}

/// The placement supplies this paint, e.g. the produce in a crate.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Slot {
    Placed,
}

/// One coordinate along a frame axis: anchor × half-extent + metres.
type Coordinate = [f32; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Corner {
    pub anchor: Vec3,
    pub offset: Vec3,
}

/// A staved body turned about the frame's vertical axis. Each ring is
/// (height anchor, radius anchor, radius offset in metres).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Drum {
    segments: u8,
    rings: Vec<[f32; 3]>,
    /// Close the bottom and top rings.
    caps: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    Box([[Coordinate; 3]; 2]),
    Drum(Drum),
}

#[derive(Debug, Deserialize)]
struct Element {
    #[serde(flatten)]
    shape: Shape,
    finish: Surface,
}

/// Solid boxes stay boxes; curved work becomes triangles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Prim {
    Box([Corner; 2], Surface),
    Triangle([Corner; 3], Surface),
}

/// A part recipe at a size, with the paint for its placed slot.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Item {
    pub part: String,
    /// Width along the wall, height, depth away from it; metres.
    pub size: [f32; 3],
    pub placed: [u8; 3],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    parts: BTreeMap<String, Vec<Element>>,
    props: BTreeMap<String, Item>,
    yards: BTreeMap<Archetype, Vec<Vec<String>>>,
}

pub(crate) struct DressingKit {
    pub parts: BTreeMap<String, Vec<Prim>>,
    pub props: BTreeMap<String, Item>,
    /// Each group stands side by side along one wall; groups take
    /// different walls, in order, while there is room.
    pub yards: BTreeMap<Archetype, Vec<Vec<String>>>,
}

pub(crate) static DRESSING: LazyLock<DressingKit> = LazyLock::new(|| {
    DressingKit::parse(include_str!("../../assets/props.json"))
        .unwrap_or_else(|e| panic!("assets/props.json: {e}"))
});

impl DressingKit {
    pub(crate) fn parse(json: &str) -> Result<Self, String> {
        let source: Source = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let mut parts = BTreeMap::new();
        for (name, elements) in source.parts {
            let mut prims = Vec::new();
            for e in elements {
                e.shape
                    .emit(e.finish, &mut prims)
                    .map_err(|m| format!("{name}: {m}"))?;
            }
            if prims.is_empty() {
                return Err(format!("{name} needs at least one element"));
            }
            if prims
                .iter()
                .flat_map(Prim::corners)
                .any(|c| c.anchor.abs().max_element() > 1. || c.offset.abs().max_element() > 1.)
            {
                return Err(format!(
                    "{name}: anchors must be within ±1 and offsets within ±1 m"
                ));
            }
            parts.insert(name, prims);
        }
        for (name, item) in &source.props {
            if !parts.contains_key(&item.part) {
                return Err(format!("{name} uses an unknown part {}", item.part));
            }
            if !item.size.iter().all(|s| *s > 0.) {
                return Err(format!("{name} needs a positive size"));
            }
        }
        for groups in source.yards.values() {
            for name in groups.iter().flatten() {
                if !source.props.contains_key(name) {
                    return Err(format!("a yard lists an unknown prop {name}"));
                }
            }
        }
        Ok(Self {
            parts,
            props: source.props,
            yards: source.yards,
        })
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
                let corner = |[x, y, z]: [Coordinate; 3]| Corner {
                    anchor: Vec3::new(x[0], y[0], z[0]),
                    offset: Vec3::new(x[1], y[1], z[1]),
                };
                let [lo, hi] = [corner(*lo), corner(*hi)];
                // Every recipe is checked at unit half-extents.
                if !(hi.anchor + hi.offset).cmpgt(lo.anchor + lo.offset).all() {
                    return Err("a box needs extent along every axis".into());
                }
                out.push(Prim::Box([lo, hi], finish));
            }
            Self::Drum(d) => {
                if d.segments < 3 || d.rings.len() < 2 {
                    return Err("a drum needs three segments and two rings".into());
                }
                let n = u32::from(d.segments);
                let at = |[y, r, o]: [f32; 3], k: u32| {
                    let (sin, cos) = (TAU * k as f32 / n as f32).sin_cos();
                    Corner {
                        anchor: Vec3::new(cos * r, y, sin * r),
                        offset: Vec3::new(cos * o, 0., sin * o),
                    }
                };
                let tri = |out: &mut Vec<Prim>, c| out.push(Prim::Triangle(c, finish));
                for pair in d.rings.windows(2) {
                    for k in 0..n {
                        let [a, b] = [at(pair[0], k), at(pair[0], k + 1)];
                        let [c, e] = [at(pair[1], k + 1), at(pair[1], k)];
                        tri(out, [a, b, c]);
                        tri(out, [a, c, e]);
                    }
                }
                if d.caps {
                    for ring in [d.rings[0], d.rings[d.rings.len() - 1]] {
                        let centre = Corner {
                            anchor: Vec3::Y * ring[0],
                            offset: Vec3::ZERO,
                        };
                        for k in 0..n {
                            tri(out, [centre, at(ring, k), at(ring, k + 1)]);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
