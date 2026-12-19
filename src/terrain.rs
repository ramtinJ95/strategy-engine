//! Terrain queries use the same treads and hillside facets as the renderer.
mod relief;
mod ridge;
use crate::{Part, World};
use glam::{DVec2, DVec3};
pub use relief::Relief;
pub(crate) use relief::{Field, Lattice};
pub use ridge::{Crossing, Level, Ridge};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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

pub(crate) struct Slab {
    pub min: DVec3,
    pub max: DVec3,
    pub part: Part,
}

impl Terrace {
    pub(crate) fn validate(self) -> Result<(), String> {
        if !(2..=24).contains(&self.steps) || !self.landings().into_iter().all(crate::in_bounds) {
            return Err("terrace needs 2..24 steps with both landings within +/-10000 m".into());
        }
        Ok(())
    }

    pub(crate) fn toe(self) -> f64 {
        self.edge_z + RUN * f64::from(self.steps)
    }

    pub(crate) fn rise(self) -> f64 {
        RISE * f64::from(self.steps)
    }

    pub(crate) fn landings(self) -> [DVec2; 2] {
        [self.edge_z - 1., self.toe() + 1.].map(|z| DVec2::new(self.stair_x, z))
    }

    pub(crate) fn slabs(self) -> impl Iterator<Item = Slab> {
        let shelf = Slab {
            min: DVec3::new(-30000., 0., -30000.),
            max: DVec3::new(30000., self.rise(), self.edge_z),
            part: Part::Terrace,
        };
        std::iter::once(shelf).chain((0..self.steps).map(move |i| {
            let z = self.edge_z + RUN * f64::from(i);
            Slab {
                min: DVec3::new(self.stair_x - HALF_WIDTH, 0., z),
                max: DVec3::new(
                    self.stair_x + HALF_WIDTH,
                    RISE * f64::from(self.steps - i),
                    z + RUN,
                ),
                part: Part::Stairs,
            }
        }))
    }

    // Only the full landing-to-landing link changes level. Walk to each
    // riser, then change elevation. Reverse the identical polyline downhill.
    pub(crate) fn profile(
        self,
        points: Vec<DVec3>,
        center_y: f64,
        width: f64,
    ) -> Result<Vec<DVec3>, String> {
        let [top, bottom] = self.landings();
        let xz = |p: DVec3| DVec2::new(p.x, p.z);
        let mut path = vec![points[0]];
        for pair in points.windows(2) {
            let (a, b) = (xz(pair[0]), xz(pair[1]));
            let down = a.distance(top) < 1e-7 && b.distance(bottom) < 1e-7;
            let up = b.distance(top) < 1e-7 && a.distance(bottom) < 1e-7;
            if down || up {
                // The clearance box starts 22 cm above the support point.
                // For wide bodies lift before the leading edge can touch
                // the second riser. No change to the actual sweep shape.
                let shift = (width * 0.5 - RUN + 0.001).max(0.);
                let mut flight = Vec::new();
                for slab in self.slabs().skip(1) {
                    let edge = DVec3::new(self.stair_x, center_y + slab.max.y, slab.max.z + shift);
                    flight.extend([edge, edge - DVec3::Y * RISE]);
                }
                if up {
                    flight.reverse();
                }
                path.extend(flight);
            } else if pair[0].y != pair[1].y || self.crosses_stairs(a, b) {
                return Err("change level only through the two stair landings".into());
            }
            path.push(pair[1]);
        }
        Ok(path)
    }
}

impl World {
    /// Resolve a walking surface, rejecting an unspecified level at an overlap.
    pub fn surface_at(
        &self,
        p: DVec2,
        level: Option<Level>,
    ) -> Result<(f64, Option<Part>), String> {
        if let Some(ridge) = self.ridge {
            return Ok(match ridge.resolve(p, level)? {
                Level::Ground => (0., None),
                Level::Ridge => (Ridge::HEIGHT, Some(Part::Ridge)),
            });
        }
        if level == Some(Level::Ridge) {
            return Err("map has no ridge".into());
        }
        Ok(self.surface(p))
    }

    /// Topmost support (e.g. for seating plots). Use surface_at for walking.
    pub fn surface(&self, p: DVec2) -> (f64, Option<Part>) {
        if self.ridge.is_some_and(|r| r.supports_top(p)) {
            return (Ridge::HEIGHT, Some(Part::Ridge));
        }
        if let Some(field) = &self.relief {
            let y = field.height(p);
            return (y, (y > 0.).then_some(Part::Relief));
        }
        if let Some(t) = self.terrace {
            for s in t.slabs() {
                if (s.min.x..=s.max.x).contains(&p.x) && (s.min.z..=s.max.z).contains(&p.y) {
                    return (s.max.y, Some(s.part));
                }
            }
        }
        (0., None)
    }

    /// Intersect a ray or swept box against the terrain. Keep bounds
    /// in double precision even for a shelf thousands of metres across.
    pub(crate) fn land_hit(&self, cast: crate::geometry::Cast) -> Option<(f64, Part)> {
        self.visible_land_hit(cast, None)
    }

    pub(crate) fn visible_land_hit(
        &self,
        cast: crate::geometry::Cast,
        cutaway: Option<&str>,
    ) -> Option<(f64, Part)> {
        if let Some(field) = &self.relief {
            return field.hit(cast);
        }
        let slabs = self.terrace.into_iter().flat_map(Terrace::slabs).chain(
            self.ridge
                .into_iter()
                .flat_map(Ridge::slabs)
                .filter(|s| cutaway != Some("$terrain") || s.min.y == 0.),
        );
        slabs
            .filter_map(|s| cast.entry([s.min, s.max]).map(|t| (t, s.part)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }
}
