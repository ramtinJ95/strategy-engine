//! An east-west shelf with a north-south opening. The lower surface
//! continues on the base plane through both mouths; it never rises to
//! meet the upper one. Solid shoulders terminate the lower surface.
use super::{Part, Slab};
use crate::spatial::Bounds;
use glam::{DVec2, DVec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ground,
    Ridge,
}

impl Level {
    pub(crate) fn from_part(part: Option<Part>) -> Self {
        if part == Some(Part::Ridge) {
            Self::Ridge
        } else {
            Self::Ground
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ridge {
    pub center: [f64; 2],
    /// Full east-west length and north-south depth in metres.
    pub size: [f64; 2],
}

/// Two independent centre lines. Only their ends are available to
/// approach paths, not the projected crossing in the middle.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Crossing {
    pub ground: [DVec2; 2],
    pub ridge: [DVec2; 2],
}

impl Ridge {
    pub(crate) const HEIGHT: f64 = 5.;
    const HALF_GAP: f64 = 2.5;
    const SOFFIT: f64 = 3.25;

    pub(crate) fn validate(self) -> Result<(), String> {
        let b = self.bounds();
        if !(16.0..=256.).contains(&self.size[0])
            || !(6.0..=64.).contains(&self.size[1])
            || ![b.min, b.max]
                .into_iter()
                .chain(self.links().ground)
                .all(crate::in_bounds)
        {
            return Err("ridge needs size [16..256,6..64] and approaches within +/-10000 m".into());
        }
        Ok(())
    }

    pub(crate) fn bounds(self) -> Bounds {
        let c = DVec2::from(self.center);
        let half = DVec2::from(self.size) * 0.5;
        Bounds {
            min: c - half,
            max: c + half,
        }
    }

    pub(crate) fn opening(self) -> Bounds {
        let b = self.bounds();
        Bounds {
            min: DVec2::new(self.center[0] - Self::HALF_GAP, b.min.y),
            max: DVec2::new(self.center[0] + Self::HALF_GAP, b.max.y),
        }
    }

    pub(crate) fn links(self) -> Crossing {
        let b = self.opening();
        let [x, z] = self.center;
        Crossing {
            ground: [b.min.y - 1., b.max.y + 1.].map(|z| DVec2::new(x, z)),
            ridge: [b.min.x - 1., b.max.x + 1.].map(|x| DVec2::new(x, z)),
        }
    }

    // Left shoulder, right shoulder, then the removable cap. Both the
    // renderer and all physical casts consume these exact solids.
    pub(crate) fn slabs(self) -> [Slab; 3] {
        let b = self.bounds();
        let gap = self.opening();
        let slab = |left, right, bottom| Slab {
            min: DVec3::new(left, bottom, b.min.y),
            max: DVec3::new(right, Self::HEIGHT, b.max.y),
            part: Part::Ridge,
        };
        [
            slab(b.min.x, gap.min.x, 0.),
            slab(gap.max.x, b.max.x, 0.),
            slab(gap.min.x, gap.max.x, Self::SOFFIT),
        ]
    }

    pub(crate) fn supports_top(self, p: DVec2) -> bool {
        let b = self.bounds();
        p.cmpge(b.min).all() && p.cmple(b.max).all()
    }

    pub(crate) fn resolve(self, p: DVec2, requested: Option<Level>) -> Result<Level, String> {
        let top = self.supports_top(p);
        let gap = self.opening();
        let ground = !top || (gap.min.x < p.x && p.x < gap.max.x);
        match requested {
            None if top && ground => Err("ambiguous surface: specify level ground or ridge".into()),
            Some(Level::Ground) if !ground => Err("ground is inside solid rock".into()),
            Some(Level::Ridge) if !top => Err("point outside ridge".into()),
            Some(level) => Ok(level),
            None => Ok(if top { Level::Ridge } else { Level::Ground }),
        }
    }
}
