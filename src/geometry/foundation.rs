//! A level stone plinth on an unmodified slope. The doorway's first
//! tread runs under the kit sill. The rest descend to the actual path.
use super::{Model, Part, STONE, Site, Vec3, ground};
use crate::spatial::{Bounds, Rect};
#[cfg(feature = "viewer")]
use glam::Vec3Swizzles;
use glam::{DVec2, DVec3};
use std::sync::Arc;

impl Model {
    /// Read the assembled kit at local ground level, before lifting or
    /// seating it. Include thin paving but never a moving leaf or rotor.
    /// Merge touching courses into one plinth; detached shoes keep their
    /// own piers rather than closing off the space under a canopy.
    pub(crate) fn footings(&self, site: &Site) -> Vec<Rect> {
        let Rect {
            frame,
            local: parcel,
        } = site.parcel(0.);
        let mut slab = parcel;
        let mut pads: Vec<Bounds> = Vec::new();
        for section in &self.sections {
            if !matches!(section.part, Part::Floor | Part::Wall) {
                continue;
            }
            for i in section.range.clone() {
                if self.rotors.iter().any(|r| r.pieces.contains(&i)) {
                    continue;
                }
                let extent = Self::extent_in(frame, std::iter::once(self.pieces[i].0));
                if extent[0].y > 0.01 {
                    continue;
                }
                let mut area = crate::routes::projection(extent);
                if parcel.contains(area.min.midpoint(area.max)) {
                    slab.min = slab.min.min(area.min);
                    slab.max = slab.max.max(area.max);
                    continue;
                }
                // Outside the walls, join only connected feet. A narrow
                // doorstep must not enlarge the entire front of the plot.
                while let Some(j) = pads.iter().position(|p| p.overlaps(area)) {
                    let b = pads.swap_remove(j);
                    area.min = area.min.min(b.min);
                    area.max = area.max.max(b.max);
                }
                pads.push(area);
            }
        }
        pads.push(slab);
        (pads.into_iter())
            .map(|local| Rect { frame, local })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct Foundation {
    pub elevation: f64,
    pub bottom: f64,
    pub steps: u32,
    pub drop: f64,
    #[serde(skip)]
    pub pads: Arc<[Rect]>,
    pub sill: f64,
}

crate::state::state!(Foundation { kept: elevation, bottom, steps, drop, sill, pads; });

impl Foundation {
    const RUN: f64 = 0.26;
    const SILL: f64 = 0.5;
    const HALF_WIDTH: f64 = crate::routes::PATH_RADIUS;

    fn edge(&self, i: u32) -> f64 {
        self.sill.max(Self::SILL) + Self::RUN * f64::from(i + 1)
    }

    pub fn landing(&self, steps: u32) -> f64 {
        // Keep a loaded body's back clear of each previous tread,
        // including the kit's protruding threshold.
        self.edge(steps - 1) + (crate::traffic::LOADED_WIDTH * 0.5 - Self::RUN) + 0.01
    }

    pub fn footprints(&self, line: (DVec2, DVec2)) -> impl Iterator<Item = Rect> + '_ {
        self.pads
            .iter()
            .copied()
            .chain(std::iter::once(self.stairs(line)))
    }

    pub fn stairs(&self, (door, outside): (DVec2, DVec2)) -> Rect {
        let n = (outside - door).normalize();
        Rect::strip(door, door + n * self.edge(self.steps - 1), Self::HALF_WIDTH)
    }

    fn level(&self, i: u32) -> f64 {
        self.elevation - self.drop * f64::from(i)
    }

    pub fn extend(&self, model: &mut Model, site: &Site) {
        let (door, outside) = site.entrance().expect("building");
        model.section(Part::Floor, |m| {
            let base = self.bottom as f32;
            let block = |m: &mut Model, area: Rect, top: f32| {
                let half = area.size() * 0.5;
                m.oriented_block(
                    ground(area.center(), (top + base) * 0.5),
                    ground(area.frame.turn(DVec2::X * half.x), 0.),
                    Vec3::Y * ((top - base) * 0.5),
                    ground(area.frame.turn(DVec2::Y * half.y), 0.),
                    STONE,
                );
            };
            for &pad in self.pads.iter() {
                block(m, pad, self.elevation as f32);
            }
            let n = (outside - door).normalize();
            let mut from = self.sill;
            for i in 0..self.steps {
                let to = self.edge(i);
                let tread = Rect::strip(door + n * from, door + n * to, Self::HALF_WIDTH);
                block(m, tread, self.level(i) as f32);
                from = to;
            }
        });
        model.bounds = Model::extent(model.pieces.iter().map(|&(s, _)| s));
    }

    /// The swept body rides the same risers as the visible steps, with
    /// clearance for the load. The last point is the terrain contact.
    pub fn walk(&self, door: DVec2, n: DVec2) -> Vec<DVec3> {
        let point = |p: DVec2, y| DVec3::new(p.x, y, p.y);
        let mut path = vec![point(door, self.elevation)];
        for i in 0..self.steps {
            let at = door + n * self.landing(i + 1);
            path.push(point(at, self.level(i)));
            if self.drop > 0. {
                path.push(point(at, self.level(i + 1)));
            }
        }
        path
    }

    #[cfg(feature = "viewer")]
    pub fn seat(&self, (door, outside): (DVec2, DVec2), p: &mut DVec3, inset: f64) {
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
            if along <= self.edge(i) {
                let min = if i == 0 {
                    Self::SILL + inset
                } else {
                    self.edge(i - 1) + inset
                };
                let shift = along.clamp(min, self.edge(i) - inset) - along;
                p.x += n.x * shift;
                p.z += n.y * shift;
                p.y = p.y.max(self.level(i));
                return;
            }
        }
    }
}
