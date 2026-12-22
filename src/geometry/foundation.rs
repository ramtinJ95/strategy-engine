//! A level stone plinth on an unmodified slope. The doorway's first
//! tread runs under the kit sill. The rest descend to the actual path.
use super::{Model, Part, STONE, Site, Vec3, ground};
#[cfg(feature = "viewer")]
use glam::Vec3Swizzles;
use glam::{DVec2, DVec3};

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub(crate) struct Foundation {
    pub elevation: f64,
    pub bottom: f64,
    pub steps: u32,
    pub drop: f64,
}

impl Foundation {
    const RUN: f64 = 0.26;
    const SILL: f64 = 0.5;
    const HALF_WIDTH: f64 = crate::routes::PATH_RADIUS;

    fn edge(i: u32) -> f64 {
        Self::SILL + Self::RUN * f64::from(i + 1)
    }

    pub fn landing(steps: u32) -> f64 {
        // Keep a loaded body's back clear of each previous tread,
        // including the kit's protruding threshold.
        Self::edge(steps - 1) + (crate::traffic::LOADED_WIDTH * 0.5 - Self::RUN) + 0.01
    }

    pub fn footprint(self, (door, outside): (DVec2, DVec2)) -> crate::spatial::Bounds {
        let n = (outside - door).normalize();
        let side = n.perp() * Self::HALF_WIDTH;
        crate::spatial::Bounds::segment(door - side, door + n * Self::edge(self.steps - 1) + side)
    }

    fn level(self, i: u32) -> f64 {
        self.elevation - self.drop * f64::from(i)
    }

    pub fn extend(self, model: &mut Model, site: &Site) {
        let (door, outside) = site.entrance().expect("building");
        let n = ground((outside - door).normalize(), 0.);
        let across = Vec3::Y.cross(n).abs();
        model.section(Part::Floor, |m| {
            let base = self.bottom as f32;
            let block = |m: &mut Model, at, size: Vec3, top: f32| {
                m.block(
                    ground(at, (top + base) * 0.5),
                    size + Vec3::Y * (top - base),
                    STONE,
                );
            };
            // Tuck just inside the projecting stone lip, not flush with it.
            block(
                m,
                site.center,
                ground(site.size + 0.04, 0.),
                self.elevation as f32,
            );
            let mut from = 0.;
            for i in 0..self.steps {
                let to = Self::edge(i);
                let at = door + (outside - door).normalize() * ((from + to) * 0.5);
                block(
                    m,
                    at,
                    n.abs() * (to - from) as f32 + across * (2. * Self::HALF_WIDTH) as f32,
                    self.level(i) as f32,
                );
                from = to;
            }
        });
        model.bounds = Model::extent(model.pieces.iter().map(|&(s, _)| s));
    }

    /// The swept body rides the same risers as the visible steps, with
    /// clearance for the load. The last point is the terrain contact.
    pub fn walk(self, door: DVec2, n: DVec2) -> Vec<DVec3> {
        let point = |p: DVec2, y| DVec3::new(p.x, y, p.y);
        let mut path = vec![point(door, self.elevation)];
        for i in 0..self.steps {
            let at = door + n * Self::landing(i + 1);
            path.push(point(at, self.level(i)));
            if self.drop > 0. {
                path.push(point(at, self.level(i + 1)));
            }
        }
        path
    }

    #[cfg(feature = "viewer")]
    pub fn seat(self, (door, outside): (DVec2, DVec2), p: &mut DVec3, inset: f64) {
        let n = (outside - door).normalize();
        let delta = p.xz() - door;
        let along = delta.dot(n);
        if along < -1. || delta.perp_dot(n).abs() > Self::HALF_WIDTH {
            return;
        }
        if along <= Self::SILL {
            p.y = self.elevation + f64::from(super::FLOOR);
            return;
        }
        for i in 0..self.steps {
            if along <= Self::edge(i) {
                let min = if i == 0 {
                    Self::SILL + inset
                } else {
                    Self::edge(i - 1) + inset
                };
                let shift = along.clamp(min, Self::edge(i) - inset) - along;
                p.x += n.x * shift;
                p.z += n.y * shift;
                p.y = p.y.max(self.level(i));
                return;
            }
        }
    }
}
