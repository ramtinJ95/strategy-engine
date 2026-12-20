//! Terrain queries use the same treads and hillside facets as the renderer.
mod relief;
mod span;
use crate::{Part, World};
use glam::{DVec2, DVec3};
pub use relief::Relief;
pub(crate) use relief::{Field, Lattice};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use span::{Crossing, GROUND, Span};

pub(crate) const HALF_WIDTH: f64 = 1.25;
const RUN: f64 = 0.5;
const RISE: f64 = 0.18;

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Terrace {
    pub edge_z: f64,
    pub stair_x: f64,
    /// 2..24 treads; each has a 0.5 m run and 0.18 m rise.
    pub steps: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Shelf,
    Tread,
    Shoulder,
    Cap,
}

pub(crate) struct Slab {
    pub min: DVec3,
    pub max: DVec3,
    role: Role,
}

impl Terrace {
    pub(crate) fn validate(self) -> Result<(), String> {
        if !(2..=24).contains(&self.steps) || !self.landings().into_iter().all(crate::in_bounds) {
            return Err("terrace needs 2..24 steps with both landings within +/-10000 m".into());
        }
        Ok(())
    }

    pub(crate) fn flight(self) -> Flight {
        Flight {
            edge_z: self.edge_z,
            stair_x: self.stair_x,
            steps: self.steps,
            rise: RISE,
        }
    }

    pub(crate) fn toe(self) -> f64 {
        self.flight().toe()
    }

    pub(crate) fn rise(self) -> f64 {
        RISE * f64::from(self.steps)
    }

    pub(crate) fn landings(self) -> [DVec2; 2] {
        self.flight().landings()
    }

    pub(crate) fn slabs(self) -> impl Iterator<Item = Slab> {
        let shelf = Slab {
            min: DVec3::new(-30000., 0., -30000.),
            max: DVec3::new(30000., self.rise(), self.edge_z),
            role: Role::Shelf,
        };
        std::iter::once(shelf).chain(self.flight().treads())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Flight {
    pub edge_z: f64,
    pub stair_x: f64,
    pub steps: u32,
    rise: f64,
}

impl Flight {
    fn blocks_walk(self, a: DVec2, b: DVec2, half: f64) -> bool {
        // The centre cannot enter the flight except on its own link.
        // Let the sweep stop shoulders at tall sides; only low treads
        // can slip under the box and need a full-width support check.
        let crosses = |north: f64, pad: f64| {
            let mut bounds = self.bounds(pad);
            // cuts() clips open bounds. Include the sides and first
            // riser of this strip, but leave the toe itself on ground.
            bounds.min.x = bounds.min.x.next_down();
            bounds.max.x = bounds.max.x.next_up();
            bounds.min.y = (north - pad).next_down();
            bounds.cuts(a, b)
        };
        crosses(self.edge_z, 0.)
            || self
                .treads()
                .rev()
                .take_while(|t| t.max.y <= crate::geometry::BODY_CLEARANCE)
                .last()
                .is_some_and(|t| crosses(t.min.z, half))
    }

    pub(crate) fn toe(self) -> f64 {
        self.edge_z + RUN * f64::from(self.steps)
    }

    pub(crate) fn landings(self) -> [DVec2; 2] {
        [self.edge_z - 1., self.toe() + 1.].map(|z| DVec2::new(self.stair_x, z))
    }

    pub(crate) fn treads(self) -> impl DoubleEndedIterator<Item = Slab> {
        (0..self.steps).map(move |i| {
            let z = self.edge_z + RUN * f64::from(i);
            Slab {
                min: DVec3::new(self.stair_x - HALF_WIDTH, 0., z),
                max: DVec3::new(
                    self.stair_x + HALF_WIDTH,
                    self.rise * f64::from(self.steps - i),
                    z + RUN,
                ),
                role: Role::Tread,
            }
        })
    }

    // Only the full landing-to-landing link changes level. Walk to each
    // riser, then change elevation. Reverse the identical polyline uphill.
    pub(crate) fn direction(self, a: DVec2, b: DVec2) -> Option<bool> {
        let [top, bottom] = self.landings();
        if a.distance(top) < 1e-7 && b.distance(bottom) < 1e-7 {
            Some(false)
        } else if b.distance(top) < 1e-7 && a.distance(bottom) < 1e-7 {
            Some(true)
        } else {
            None
        }
    }

    pub(crate) fn append(self, path: &mut Vec<DVec3>, center_y: f64, width: f64, up: bool) {
        // Lift wide bodies before the leading edge touches the second riser.
        let shift = (width * 0.5 - RUN + 0.001).max(0.);
        let first = path.len();
        for slab in self.treads() {
            let edge = DVec3::new(self.stair_x, center_y + slab.max.y, slab.max.z + shift);
            path.extend([edge, edge - DVec3::Y * self.rise]);
        }
        if up {
            path[first..].reverse();
        }
    }
}

impl Slab {
    fn part(&self) -> Part {
        match self.role {
            Role::Shelf => Part::Terrace,
            Role::Tread => Part::Stairs,
            Role::Shoulder | Role::Cap => Part::Span,
        }
    }

    fn contains(&self, p: DVec2) -> bool {
        // Landings own both ends: shelf first at edge_z, ground at toe.
        // Within a flight the lower (south) tread owns a shared riser.
        (self.min.x..=self.max.x).contains(&p.x)
            && self.min.z <= p.y
            && if self.role == Role::Tread {
                p.y < self.max.z
            } else {
                p.y <= self.max.z
            }
    }
}

pub struct Support<'a> {
    pub level: &'a str,
    pub elevation: f64,
    pub part: Option<Part>,
}

impl World {
    // Outside complete stair links, the only raised supports are convex:
    // the inset rectangle/half-plane contains the entire swept footprint
    // iff it contains both centres. Never extend a shelf onto its top tread.
    // Ground continues under solid rock; the body sweep stops at its face.
    pub(crate) fn supports_leg(&self, level: &str, a: DVec2, b: DVec2, width: f64) -> bool {
        let half = width * 0.5;
        if level != GROUND {
            let bounds = self.spans[level].bounds();
            return [a, b]
                .into_iter()
                .all(|p| (p - half).cmpge(bounds.min).all() && (p + half).cmple(bounds.max).all());
        }
        if let Some(t) = self.terrace {
            if a.y.min(b.y) <= t.edge_z {
                // A centre on the shelf needs the entire box on it.
                return a.y.max(b.y) + half <= t.edge_z;
            }
            // On lower ground the sweep stops the leading face at the cliff.
            if t.flight().blocks_walk(a, b, half) {
                return false;
            }
        }
        !self
            .spans
            .values()
            .filter_map(|s| s.flight())
            .any(|f| f.blocks_walk(a, b, half))
    }

    fn span_solids(
        &self,
        include: impl Fn(&str, &Span) -> bool,
    ) -> impl Iterator<Item = (&str, Slab)> {
        self.spans
            .iter()
            .filter(move |(id, span)| include(id, span))
            .flat_map(|(id, span)| {
                span.slabs()
                    .into_iter()
                    .chain(span.flight().into_iter().flat_map(Flight::treads))
                    .map(move |s| (id.as_str(), s))
            })
    }

    fn upper_at(&self, p: DVec2, requested: Option<&str>) -> Option<Support<'_>> {
        let (level, s) = self
            .span_solids(|id, span| {
                requested.is_none_or(|name| name == id)
                    && span
                        .footprint()
                        .any(|b| p.cmpge(b.min).all() && p.cmple(b.max).all())
            })
            .find(|(_, s)| s.contains(p))?;
        Some(Support {
            level,
            elevation: s.max.y,
            part: Some(s.part()),
        })
    }

    /// Resolve a walking surface, rejecting an unspecified ID at an overlap.
    pub fn surface_at(&self, p: DVec2, requested: Option<&str>) -> Result<Support<'_>, String> {
        if let Some(id) = requested
            && id != GROUND
        {
            return self
                .upper_at(p, Some(id))
                .ok_or_else(|| format!("point outside span {id} or unknown level"));
        }
        if let Some(upper) = self.upper_at(p, None) {
            let gap = self.spans[upper.level].opening();
            let open = gap.min.x < p.x && p.x < gap.max.x;
            if requested.is_none() {
                if open {
                    return Err(format!(
                        "ambiguous surface: specify level ground or {}",
                        upper.level
                    ));
                }
                return Ok(upper);
            }
            if !open {
                return Err(format!(
                    "ground is inside solid rock or stairs of {}",
                    upper.level
                ));
            }
        }
        let (elevation, part) = self.base_surface(p);
        Ok(Support {
            level: GROUND,
            elevation,
            part,
        })
    }

    /// Topmost support (e.g. for seating plots). Use surface_at for walking.
    pub fn surface(&self, p: DVec2) -> (f64, Option<Part>) {
        self.upper_at(p, None)
            .map_or_else(|| self.base_surface(p), |s| (s.elevation, s.part))
    }

    fn base_surface(&self, p: DVec2) -> (f64, Option<Part>) {
        if let Some(field) = &self.relief {
            let y = field.height(p);
            return (y, (y > 0.).then_some(Part::Relief));
        }
        if let Some(t) = self.terrace {
            for s in t.slabs() {
                if s.contains(p) {
                    return (s.max.y, Some(s.part()));
                }
            }
        }
        (0., None)
    }

    pub(crate) fn land_hit(&self, cast: crate::geometry::Cast) -> Option<(f64, Part, &str)> {
        self.visible_land_hit(cast, None)
    }

    // Carry the owner through the cast; a part kind cannot identify a span.
    pub(crate) fn visible_land_hit(
        &self,
        cast: crate::geometry::Cast,
        cutaway: Option<&str>,
    ) -> Option<(f64, Part, &str)> {
        let base = self
            .relief
            .as_ref()
            .and_then(|field| field.hit(cast))
            .map(|(t, part)| (t, part, GROUND));
        let slabs = self
            .terrace
            .into_iter()
            .flat_map(Terrace::slabs)
            .map(|s| (GROUND, s))
            .chain(
                self.span_solids(|_, span| cast.reaches(span.envelope()))
                    .filter(|(id, s)| cutaway != Some(*id) || s.role != Role::Cap),
            );
        slabs
            .filter_map(|(id, s)| cast.entry([s.min, s.max]).map(|t| (t, s.part(), id)))
            .chain(base)
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }
}
