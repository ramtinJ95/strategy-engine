//! Retaining walls: where the graded plan puts two levels a metre apart,
//! masonry holds the higher one up. The walls follow from the plan alone;
//! the kits in `assets/terraces.json` say how high a step earns them and
//! how they are built.
use super::{
    Bench,
    deck::{Pigment, paint},
};
use crate::{
    geometry::Paint,
    spatial::{Bounds, Rect},
};
use glam::{DVec2, IVec2};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Palette {
    face: Pigment,
    cope: Pigment,
    pier: Pigment,
    paving: Pigment,
}

/// A retaining kit.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Kit {
    /// Lowest step between two parcels that is built as a terrace; a lower
    /// one stays a grassed slope with its road straight up it.
    pub min_step: f64,
    /// Once a terrace stands, every graded edge at least this high is held
    /// by a wall, so a wall runs out where its ramp meets the upper level.
    edge: f64,
    /// Length of one block along the wall, and the coping's height above
    /// the ground it holds, its depth and how far it stands proud.
    pub block: f64,
    pub cope: [f64; 3],
    /// Side and height above the coping of the pier at each end and corner.
    pub pier: [f64; 2],
    palette: Palette,
}

impl Kit {
    pub(crate) fn face_paint(&self) -> Paint {
        paint(&self.palette.face)
    }

    pub(crate) fn cope_paint(&self) -> Paint {
        paint(&self.palette.cope)
    }

    pub(crate) fn pier_paint(&self) -> Paint {
        paint(&self.palette.pier)
    }

    pub(crate) fn paving_paint(&self) -> Paint {
        paint(&self.palette.paving)
    }

    fn check(&self) -> Result<(), String> {
        let sizes = [self.min_step, self.edge, self.block, self.pier[0]];
        let [height, depth, proud] = self.cope;
        if sizes.iter().any(|v| v.is_nan() || *v <= 0.)
            || [height, proud, self.pier[1]]
                .iter()
                .any(|v| v.is_nan() || *v < 0.)
            || !(depth > 0. && depth <= 1.)
            || self.pier[0] > 1.
        {
            return Err("has an impossible dimension".into());
        }
        let p = &self.palette;
        [&p.face, &p.cope, &p.pier, &p.paving]
            .into_iter()
            .try_for_each(|p| p.paint(crate::finish_code).map(drop))
    }
}

static KITS: LazyLock<Result<Vec<(String, Kit)>, String>> = LazyLock::new(|| {
    let kits: BTreeMap<String, Kit> =
        serde_json::from_str(include_str!("../../../assets/terraces.json"))
            .map_err(|e| e.to_string())?;
    for (name, kit) in &kits {
        kit.check()
            .map_err(|e| format!("retaining kit {name}: {e}"))?;
    }
    Ok(kits.into_iter().collect())
});

/// A retaining kit, stored by its place in the kit file and written by
/// name, so the graded plan stays `Copy`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Masonry(u8);

impl Masonry {
    fn named(name: &str) -> Result<Self, String> {
        let kits = KITS.as_ref().map_err(Clone::clone)?;
        (kits.iter().position(|(n, _)| n == name))
            .map(|i| Self(i as u8))
            .ok_or_else(|| format!("unknown retaining kit {name:?}"))
    }

    pub(crate) fn name(self) -> &'static str {
        &KITS.as_ref().expect("a named kit was loaded")[usize::from(self.0)].0
    }

    pub(crate) fn kit(self) -> &'static Kit {
        &KITS.as_ref().expect("a named kit was loaded")[usize::from(self.0)].1
    }
}

impl Serialize for Masonry {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Masonry {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::named(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// The step between two parcels of a graded plan. Level ground reaches
/// from the lower parcel to the wall's foot and from the upper one to its
/// brow, one metre apart.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Opposite corners of the level ground at the foot, and at the brow.
    pub foot: [[i32; 2]; 2],
    pub brow: [[i32; 2]; 2],
    /// A kit from assets/terraces.json.
    #[schemars(with = "String")]
    pub wall: Masonry,
}

/// One metre cell of a retaining wall.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Retained {
    pub nw: IVec2,
    /// Unit vector from the ground held up to the ground below; `None`
    /// where the wall turns or meets another, which takes a pier.
    pub out: Option<IVec2>,
    /// The level held at each end of the cell, from `-out.perp()` on.
    pub top: [f32; 2],
    /// The lowest ground the cell touches.
    pub low: f32,
}

impl Retained {
    pub(crate) fn bounds(self) -> Bounds {
        Bounds {
            min: self.nw.as_dvec2(),
            max: self.nw.as_dvec2() + 1.,
        }
    }
}

impl Bench {
    /// Whether a vertex belongs to the upper level of the step or the lower
    /// one: the nearer parcel's, shoulders included. The ramp joins the two
    /// levels, so ground within its own shoulder belongs to neither.
    pub(super) fn upper(self, p: DVec2) -> Option<bool> {
        let ramp = self.incline.filter(|r| r.step.is_some())?;
        let off = |b: Bench| p.distance(p.clamp(b.bounds().min, b.bounds().max));
        if off(ramp.strip()) < 4. {
            return None;
        }
        (self.parcels())
            .map(|b| (b, off(b)))
            .filter(|&(_, distance)| distance < 4.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(b, _)| self.elevation(b.bounds().min) == ramp.heights[1])
    }

    /// The level the plan grades a vertex to, if it does.
    fn level(self, p: IVec2) -> Option<f32> {
        let at = p.as_dvec2();
        let ramp = self.incline?;
        if ramp.strip().bounds().contains(at) {
            return Some(ramp.height(at));
        }
        self.parcels()
            .any(|b| b.bounds().contains(at))
            .then(|| self.elevation(at))
    }

    /// Every cell across which the graded plan steps down, in row order.
    /// Past the parcels the wall follows the finished `ground` down for as
    /// long as the step still shows in their shoulders.
    pub(crate) fn retained<E>(
        self,
        mut ground: impl FnMut(DVec2) -> Result<f64, E>,
    ) -> Result<Vec<Retained>, E> {
        let Some((ramp, step)) = self.incline.and_then(|r| Some((r, r.step?))) else {
            return Ok(Vec::new());
        };
        let kit = step.wall.kit();
        let area = [step.foot, step.brow]
            .map(|r| Bench::rect(r).bounds())
            .into_iter()
            .fold(ramp.strip().bounds(), |a, b| Bounds {
                min: a.min.min(b.min),
                max: a.max.max(b.max),
            });
        let (min, max) = (area.min.as_ivec2() - 4, area.max.as_ivec2() + 4);
        let mut cells = Vec::new();
        for z in min.y..max.y {
            for x in min.x..max.x {
                let nw = IVec2::new(x, z);
                let around = [IVec2::ZERO, IVec2::X, IVec2::ONE, IVec2::Y].map(|o| nw + o);
                let [Some(a), Some(b), Some(c), Some(d)] = around.map(|p| self.level(p)) else {
                    let sides = around.map(|p| self.upper(p.as_dvec2()));
                    let [Some(a), Some(b), Some(c), Some(d)] = sides else {
                        continue;
                    };
                    let (out, [i, j, k, l]) = match [a, b, c, d] {
                        [true, true, false, false] => (IVec2::Y, [1, 0, 2, 3]),
                        [false, true, true, false] => (IVec2::NEG_X, [2, 1, 3, 0]),
                        [false, false, true, true] => (IVec2::NEG_Y, [3, 2, 0, 1]),
                        [true, false, false, true] => (IVec2::X, [0, 3, 1, 2]),
                        _ => continue,
                    };
                    let mut at = [0_f32; 4];
                    for (y, p) in at.iter_mut().zip(around) {
                        *y = ground(p.as_dvec2())? as f32;
                    }
                    // The fall across the wall at each end of the cell.
                    let falls = [at[i] - at[k], at[j] - at[l]];
                    if falls.iter().all(|&f| f >= 0.)
                        && f64::from(falls[0].max(falls[1])) >= kit.edge
                    {
                        cells.push(Retained {
                            nw,
                            out: Some(out),
                            top: [at[i], at[j]],
                            low: at.into_iter().fold(f32::INFINITY, f32::min),
                        });
                    }
                    continue;
                };
                let corners = [a, b, c, d];
                let low = corners.into_iter().fold(f32::INFINITY, f32::min);
                let high = corners.into_iter().fold(f32::NEG_INFINITY, f32::max);
                if f64::from(high - low) < kit.edge {
                    continue;
                }
                // The side both of whose corners stand above both others
                // is held; the ramp's own grade is no step.
                let held = [
                    (IVec2::Y, [b, a], [c, d]),
                    (IVec2::NEG_X, [c, b], [d, a]),
                    (IVec2::NEG_Y, [d, c], [a, b]),
                    (IVec2::X, [a, d], [b, c]),
                ]
                .into_iter()
                .find(|(_, up, down)| {
                    up[0].min(up[1]) > down[0].max(down[1])
                        && f64::from(up[0] - up[1]).abs() <= super::CART_GRADE + 1e-6
                });
                let (out, top) = match held {
                    Some((out, up, _)) => (Some(out), up),
                    None if f64::from(high - low) > 2. * super::CART_GRADE => (None, [high; 2]),
                    None => continue,
                };
                cells.push(Retained { nw, out, top, low });
            }
        }
        Ok(cells)
    }

    /// Whether a building on `area` or its door path would come up against
    /// a retaining wall.
    pub(crate) fn walls_off(walls: &[Retained], area: Rect, path: &[DVec2]) -> bool {
        (walls.iter().map(|c| c.bounds()))
            .any(|wall| area.crowds(wall) || path.array_windows().any(|[a, b]| wall.cuts(*a, *b)))
    }

    /// Whether a site centred within `reach` of the step could meet its wall.
    pub(crate) fn step_within(self, reach: f64, at: DVec2) -> bool {
        let step = self.incline.and_then(|r| r.step);
        step.is_some_and(|s| {
            [s.foot, s.brow].map(Bench::rect).iter().any(|b| {
                let b = b.bounds();
                at.distance(at.clamp(b.min, b.max)) <= reach
            })
        })
    }
}

impl super::Field {
    /// The retaining walls of this field's graded plan.
    pub(crate) fn retained(&self) -> Vec<Retained> {
        let ground = |p| Ok::<_, std::convert::Infallible>(self.height(p));
        let Ok(walls) = self.bench.map_or(Ok(Vec::new()), |b| b.retained(ground));
        walls
    }
}
