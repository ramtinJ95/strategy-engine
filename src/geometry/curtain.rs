//! Sections are built in local metres before the site translation.
use super::{Model, Paint, Site, Vec3, finish, painted};
use crate::Prop;

const UP: Vec3 = Vec3::Y;
pub(super) const RUBBLE: Paint = [113, 109, 91, finish::STONE];
pub(super) const FIELD: Paint = [139, 131, 109, finish::STONE];
pub(super) const DRESS: Paint = [161, 147, 122, finish::STONE];
pub(super) const CAP: Paint = [175, 161, 136, finish::STONE];

impl Model {
    pub(super) fn curtain(&mut self, site: &Site) {
        if site.prop == Some(Prop::Watchtower) {
            self.watchtower();
            return;
        }
        let along = if site.size.x > site.size.y {
            Vec3::X
        } else {
            Vec3::Z
        };
        let face = along.cross(UP);
        let width = site.size.max_element() as f32;
        let size = |w, h, d| along.abs() * w + UP * h + face.abs() * d;
        self.block(UP * 1.97, size(width, 3.94, 1.20), FIELD);
        self.block(UP * 0.36, size(width, 0.72, 1.5), RUBBLE);
        for side in [-1., 1.] {
            let toe = UP * 0.72 + face * side * 0.75;
            let shoulder = UP * 1.02 + face * side * 0.59;
            let x = along * (width * 0.5);
            self.quad([toe - x, toe + x, shoulder + x, shoulder - x], RUBBLE);
            for end in [-x, x] {
                self.triangle(
                    [
                        toe + end,
                        shoulder + end,
                        end + face * side * 0.59 + UP * 0.72,
                    ],
                    RUBBLE,
                );
            }
        }
        self.block(UP * 1.04, size(width, 0.14, 1.32), DRESS);
        self.block(UP * 3.60, size(width, 0.18, 1.33), RUBBLE);
        self.block(UP * 3.92, size(width, 0.20, 1.5), DRESS);
        let count = (width / 1.4).round() as i32;
        let step = width / count as f32;
        for i in 0..count {
            let mid = along * ((i as f32 + 0.5) * step - width * 0.5);
            self.block(mid + UP * 3.72, size(0.35, 0.28, 1.42), DRESS);
            self.block(mid + UP * 4.43, size(step * 0.57, 0.87, 1.16), FIELD);
            self.block(mid + UP * 4.88, size(step * 0.65, 0.16, 1.30), CAP);
        }
    }

    fn watchtower(&mut self) {
        let slit = painted("plain", [46, 40, 35]);
        let square = |w, h| Vec3::new(w, h, w);
        self.block(UP * 3.42, square(3.62, 6.84), FIELD);
        self.block(UP * 0.48, square(4., 0.96), RUBBLE);
        self.block(UP * 1.22, square(3.9, 0.2), DRESS);
        self.block(UP * 4.09, square(3.82, 0.2), DRESS);
        self.block(UP * 6.30, square(3.77, 0.17), RUBBLE);
        self.block(UP * 6.89, square(4., 0.29), DRESS);
        self.block(UP * 7.03, square(3.7, 0.12), RUBBLE);
        for n in [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z] {
            let t = UP.cross(n);
            self.block(
                (n + t) * 1.25 + UP * 7.98,
                square(0.20, 1.88),
                [94, 58, 35, finish::TIMBER],
            );
            let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
            let edge = |d| n * d + t * d;
            self.quad(
                [
                    edge(2.) + UP * 0.96,
                    edge(2.) - t * 4. + UP * 0.96,
                    edge(1.86) - t * 3.72 + UP * 1.20,
                    edge(1.86) + UP * 1.20,
                ],
                DRESS,
            );
            // Flush landing for a curtain arriving on any face.
            self.block(n * 1.88 + UP * 2.56, size(1.5, 3.2, 0.24), FIELD);
            for j in 0..11 {
                let w = if j % 2 == 0 { 0.55 } else { 0.4 };
                self.block(
                    edge(1.94 - w * 0.5) + UP * (1.55 + 0.46 * j as f32),
                    square(w, 0.44),
                    DRESS,
                );
            }
            for sign in [-1., 1.] {
                let at = n * 1.81 + t * (sign * 0.72) + UP * 5.32;
                self.block(at, size(0.39, 1.24, 0.09), DRESS);
                self.block(at + n * 0.05, size(0.15, 0.92, 0.06), slit);
                self.block(at - UP * 0.56, size(0.52, 0.15, 0.25), CAP);
            }
            for j in -2..=2 {
                let at = n * 1.82 + t * (j as f32 * 0.77);
                self.block(at + UP * 6.58, size(0.31, 0.43, 0.29), DRESS);
            }
            self.block(n * 1.68 + UP * 7.25, size(3.94, 0.5, 0.56), FIELD);
            for j in 0..3 {
                let at = n * 1.62 + t * (1.62 - j as f32 * 1.08);
                self.block(at + UP * 7.91, square(0.62, 0.87), FIELD);
                self.block(at + UP * 8.38, square(0.75, 0.16), CAP);
            }
        }
    }

    pub(super) fn lookout_roof(&mut self) {
        let square = |w, h| Vec3::new(w, h, w);
        let timber = [94, 58, 35, finish::TIMBER];
        self.block(UP * 8.86, square(3.88, 0.19), timber);
        self.block(UP * 8.99, square(4., 0.14), timber);
        for n in [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z] {
            let t = UP.cross(n);
            self.triangle(
                [
                    UP * 9.04 + (n - t) * 2.,
                    UP * 9.04 + (n + t) * 2.,
                    UP * 11.6,
                ],
                [84, 106, 127, finish::TILE],
            );
        }
        self.block(
            UP * 11.68,
            square(0.16, 0.55),
            [207, 156, 76, finish::PLAIN],
        );
    }
}
