//! Authored walkable spans. The plan's map key is the persistent surface
//! identity, independent of its shape, height or order in the map.
use super::{Flight, HALF_WIDTH, RISE, Role, Slab, Terrace};
use crate::{World, spatial::Bounds};
use glam::{DVec2, DVec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const GROUND: &str = "ground";

// Keep disconnected bases visibly separate even after rounding to f32:
// half a metre spans about ten pixels in the default 44 m view.
const BASE_GAP: f64 = 0.5;

fn landing(p: DVec2) -> Bounds {
    let r = crate::routes::ROAD_RADIUS;
    Bounds {
        min: p - r,
        max: p + r,
    }
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub center: [f64; 2],
    /// Full east-west length and north-south depth in metres.
    pub size: [f64; 2],
    pub height: f64,
    pub clear_height: f64,
    pub opening_width: f64,
    /// Optional flight descending from the south rim, at this world X.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stair_x: Option<f64>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Crossing {
    pub ground: [DVec2; 2],
    pub upper: [DVec2; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stairs: Option<[DVec2; 2]>,
}

impl Span {
    pub(crate) const MIN_HEIGHT: f64 = 3.5;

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
            min: DVec2::new(self.center[0] - self.opening_width * 0.5, b.min.y),
            max: DVec2::new(self.center[0] + self.opening_width * 0.5, b.max.y),
        }
    }

    pub(crate) fn covers(self, p: DVec2) -> bool {
        let b = self.bounds();
        p.cmpge(b.min).all() && p.cmple(b.max).all()
    }

    pub(crate) fn flight(self) -> Option<Flight> {
        let steps = (self.height / RISE).ceil() as u32;
        Some(Flight {
            stair_x: self.stair_x?,
            edge_z: self.bounds().max.y,
            steps,
            rise: self.height / f64::from(steps),
        })
    }

    pub(crate) fn links(self) -> Crossing {
        let b = self.opening();
        let [x, z] = self.center;
        Crossing {
            ground: [b.min.y - 1., b.max.y + 1.].map(|z| DVec2::new(x, z)),
            upper: [b.min.x - 1., b.max.x + 1.].map(|x| DVec2::new(x, z)),
            stairs: self.flight().map(Flight::landings),
        }
    }

    // Shoulders and removable cap. Both the renderer and all physical
    // casts use these solids and the same Flight::treads iterator.
    pub(crate) fn slabs(self) -> [Slab; 3] {
        let b = self.bounds();
        let gap = self.opening();
        let slab = |left, right, bottom, role| Slab {
            min: DVec3::new(left, bottom, b.min.y),
            max: DVec3::new(right, self.height, b.max.y),
            role,
        };
        [
            slab(b.min.x, gap.min.x, 0., Role::Shoulder),
            slab(gap.max.x, b.max.x, 0., Role::Shoulder),
            slab(gap.min.x, gap.max.x, self.clear_height, Role::Cap),
        ]
    }

    // The flight fits between the shoulders' outer edges and extends south.
    pub(crate) fn envelope(self) -> [DVec3; 2] {
        let b = self.bounds();
        let south = self.flight().map_or(b.max.y, Flight::toe);
        [
            DVec3::new(b.min.x, 0., b.min.y),
            DVec3::new(b.max.x, self.height, south),
        ]
    }

    pub(crate) fn footprint(self) -> impl Iterator<Item = Bounds> {
        std::iter::once(self.bounds()).chain(self.flight().map(|f| f.bounds(0.)))
    }

    // The ground ribbons and their round end caps also require flat land.
    fn base(self) -> impl Iterator<Item = Bounds> {
        let links = self.links();
        self.footprint().chain(
            links
                .ground
                .into_iter()
                .chain(links.stairs.map(|[_, toe]| toe))
                .map(landing),
        )
    }

    fn validate(self) -> Result<(), String> {
        let b = self.bounds();
        if !(16.0..=256.).contains(&self.size[0])
            || !(6.0..=64.).contains(&self.size[1])
            || !(2.5..=self.size[0] - 8.).contains(&self.opening_width)
            || !(Self::MIN_HEIGHT..=8.).contains(&self.height)
            || !(self.clear_height
                > crate::geometry::BODY_CLEARANCE + crate::geometry::MAX_BODY_HEIGHT
                && self.clear_height <= self.height - 0.25)
        {
            return Err("span requires size [16..256,6..64], opening width >=2.5 with 4 m shoulders, height 3.5..8, clearance above a 3 m body and at least 0.25 m of cap".into());
        }
        let links = self.links();
        if ![b.min, b.max]
            .into_iter()
            .chain(links.ground)
            .chain(links.stairs.into_iter().flatten())
            .all(crate::in_bounds)
        {
            return Err("span and landings must lie within +/-10000 m".into());
        }
        if let Some(x) = self.stair_x {
            let offset = (x - self.center[0]).abs();
            if !(self.opening_width * 0.5 + HALF_WIDTH..=self.size[0] * 0.5 - HALF_WIDTH)
                .contains(&offset)
            {
                return Err("stairs must fit on a solid shoulder".into());
            }
        }
        Ok(())
    }
}

impl World {
    // Reserve the same ungraded bands as roads and rigid plots. A flat
    // patch inside a band would leave the span's approaches unusable.
    pub(crate) fn check_span_relief(&self, field: &super::Field) -> Result<(), String> {
        let bands = field.plan.bands(0.);
        for (id, span) in &self.spans {
            if span
                .base()
                .any(|b| bands.iter().any(|&band| b.crowds(band)))
            {
                return Err(format!(
                    "span {id} overlaps raised relief or its ungraded relief band"
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn check_spans(&self, terrace: Option<Terrace>) -> Result<(), String> {
        if self.spans.len() > 16 {
            return Err("at most 16 spans per resident map".into());
        }
        let mut occupied = Vec::new();
        for (id, span) in &self.spans {
            crate::validate_id(id)?;
            if id == GROUND {
                return Err("ground is reserved for the base surface".into());
            }
            span.validate().map_err(|e| format!("span {id}: {e}"))?;
            // Pad just the incoming base. Touching the buffer counts as
            // overlap for every face, corner, flight and landing.
            for b in span.base() {
                let keepout = Bounds {
                    min: b.min - BASE_GAP,
                    max: b.max + BASE_GAP,
                };
                if occupied.iter().any(|&a| keepout.overlaps(a)) {
                    return Err(format!(
                        "span {id} overlaps another span's base or its {BASE_GAP} m clearance"
                    ));
                }
                if terrace.is_some_and(|t| {
                    keepout.min.y <= t.edge_z
                        || keepout.overlaps(t.flight().bounds(0.))
                        || keepout.overlaps(landing(t.landings()[1]))
                }) {
                    return Err(format!(
                        "span {id} overlaps raised terrace, stairs, landing or their {BASE_GAP} m clearance"
                    ));
                }
            }
            occupied.extend(span.base());
        }
        Ok(())
    }
}
