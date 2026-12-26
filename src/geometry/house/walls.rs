//! The stone plinth and the loft bays a working building's walls carry.
use super::{UP, bays, clear};
use crate::geometry::{ASHLAR, IRON, Model, OAK, Site, TIMBER, finish};
use crate::kit::Fixture;
use glam::Vec3;

impl Model {
    /// Equipment stays on its actual wall. A joined wing suppresses only
    /// the fittings it covers, exactly as it suppresses the wall's bays.
    pub(in crate::geometry) fn wall_fittings(
        &mut self,
        kit: &crate::kit::BuildingKit,
        site: &Site,
        n: Vec3,
        [length, depth]: [f32; 2],
        joins: &[[f32; 2]],
        fittings: &[crate::kit::WallFitting],
    ) {
        if fittings.is_empty() {
            return;
        }
        let t = UP.cross(n);
        let wall = super::on_side(crate::kit::WALLS, site.jamb().0, n);
        let construction = site.construction.expect("fittings need a fitted facade");
        let craft = kit.building(construction.archetype).roof_craft.as_ref();
        // Lowest actual roof rim/soffit or dressed fascia. Use the steepest
        // body slope, so the same mounting fits a small or steep refit too.
        let pitch = (site.rise() - 0.09) / (site.size.min_element() as f32 * 0.5);
        let roof_bottom = site.wall_height.unwrap() + 0.09
            - pitch * kit.eaves(construction)
            - craft.map_or(0.14, |c| c.edge.max(0.14));
        for mount in fittings {
            if !mount.walls.iter().any(|w| w == wall) {
                continue;
            }
            let fitting = &mount.fitting;
            let half = Vec3::from(fitting.size) * 0.5;
            let library = crate::kit::parts::parts();
            let part = library.id(&fitting.part);
            let [low, high] = library.bounds(part, half);
            let y = site.wall_height.unwrap() + fitting.at[1];
            if y + low.y < 0. || y + high.y > roof_bottom {
                continue;
            }
            let count = if mount.repeat { bays(length) } else { 1 };
            for i in 0..count {
                let x = fitting.at[0] + length * ((i as f32 + 0.5) / count as f32 - 0.5);
                let [lo, hi] = [x + low.x, x + high.x];
                if lo < -length * 0.5
                    || hi > length * 0.5
                    || joins.iter().any(|&[a, b]| a < hi + 0.08 && b > lo - 0.08)
                {
                    continue;
                }
                let center = t * x + UP * y + n * (depth * 0.5 + fitting.at[2]);
                let paints = mount.paints.each_ref().map(|p| {
                    p.paint(crate::finish_code)
                        .expect("validated wall fitting paint")
                });
                self.place(kit, part, (center, [t, UP, n], half), paints);
            }
        }
    }

    pub(in crate::geometry) fn stone_plinth(
        &mut self,
        n: Vec3,
        length: f32,
        depth: f32,
        door: Option<f32>,
    ) {
        let t = UP.cross(n);
        let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
        let base = n * (depth * 0.5);
        // Return the plinth at the jambs. Keep both stone courses below
        // the sills and clear of the paired leaves and the landing.
        // A wall without a door gets one unbroken run. At the corners each
        // course wraps round by its own projection to meet the next wall's,
        // so no course end shares a face with the plaster behind it.
        let half = length * 0.5;
        let runs = match door {
            Some(w) => vec![[-half, -(w + 0.28) * 0.5], [(w + 0.28) * 0.5, half]],
            None => vec![[-half, half]],
        };
        // The wall course starts on the deeper plinth so their ends at
        // the jambs never share a face either.
        // The ashlar sill laps the jambs by a centimetre.
        let courses = [
            (0.32, 0.92, 0.17, 0., [132, 125, 104, finish::STONE]),
            (0., 0.32, 0.20, 0., [106, 101, 83, finish::STONE]),
            (0.855, 0.985, 0.24, 0.01, ASHLAR),
        ];
        for [a, b] in runs {
            for (low, high, thick, lap, paint) in courses {
                let wrap = |end: f32| if end.abs() == half { thick * 0.5 } else { lap };
                let [a, b] = [a - wrap(a), b + wrap(b)];
                self.block(
                    base + t * ((a + b) * 0.5) + UP * ((low + high) * 0.5),
                    size(b - a, high - low, thick),
                    paint,
                );
            }
        }
        for sign in [-1., 1.] {
            // Each quoin stands proud of the wrapped course ends beside it.
            for j in 0..3 {
                let corner = base + t * (sign * (length * 0.5 - 0.1));
                self.block(
                    corner + UP * (0.15 + j as f32 * 0.3),
                    size(if j == 1 { 0.42 } else { 0.56 }, 0.28, 0.26),
                    ASHLAR,
                );
            }
        }
    }

    pub(in crate::geometry) fn loft_bays(
        &mut self,
        n: Vec3,
        length: f32,
        depth: f32,
        site: &Site,
        joins: &[[f32; 2]],
    ) {
        let t = UP.cross(n);
        let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
        let base = n * (depth * 0.5);
        let wall = site.wall_height.unwrap();
        let door = n == site.jamb().0;
        let sill = if door && site.loading_bay() {
            3.15
        } else {
            2.53
        };
        let count = bays(length);
        let bay = length / count as f32;
        let open = |i| clear(joins, i, count, length);
        if joins.is_empty() {
            self.block(base + UP * sill, size(length + 0.22, 0.2, 0.24), TIMBER);
        } else {
            // The sill runs along each stretch of clear bays, past the
            // wall's corners as on an unjoined wall.
            let mut i = 0;
            while i < count {
                let start = i;
                while i < count && open(i) {
                    i += 1;
                }
                if i > start {
                    let lo = start as f32 * bay - length * 0.5 - if start == 0 { 0.11 } else { 0. };
                    let hi = i as f32 * bay - length * 0.5 + if i == count { 0.11 } else { 0. };
                    let mid = base + t * ((lo + hi) * 0.5) + UP * sill;
                    self.block(mid, size(hi - lo, 0.2, 0.24), TIMBER);
                }
                i += 1;
            }
        }
        for i in (0..count).filter(|&i| open(i)) {
            let mid = base + t * ((i as f32 + 0.5) * bay - length * 0.5);
            let edge = t * (bay * 0.5 - 0.05);
            let lo = mid + UP * sill;
            let hi = mid + UP * (wall - 0.25);
            self.block(lo - edge + UP * 0.05, size(0.16, 0.24, 0.34), OAK);
            if i == count / 2 {
                if site.wheel_end() == Some(n) {
                    continue;
                }
                let h = wall - sill - 0.32;
                let port = mid + UP * (sill + 0.1 + h * 0.5) + n * 0.04;
                self.block(port, size(bay * 0.7, h, 0.1), TIMBER);
                for k in -2..=2 {
                    self.block(
                        port + t * (bay * 0.125 * k as f32) + n * 0.07,
                        size(bay * 0.116, h - 0.14, 0.06),
                        OAK,
                    );
                }
                for sign in [-1., 1.] {
                    self.block(
                        port + UP * (sign * h * 0.29) + n * 0.12,
                        size(bay * 0.62, 0.09, 0.05),
                        IRON,
                    );
                }
                if door && site.carries().iter().any(|p| matches!(p, Fixture::Wheat)) {
                    self.ear_of_wheat(port + n * 0.124, n);
                }
            } else {
                let dir = if i < count / 2 { 1. } else { -1. };
                self.brace(lo + edge * dir, hi - edge * dir, n, 0.145, TIMBER);
            }
        }
    }
}
