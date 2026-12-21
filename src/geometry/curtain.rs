//! Barrier pieces are built in local metres before the site translation.
//! A panel follows its kit's section; towers and openings take the kit's
//! palette and are fitted to its plot sizes.
use super::{Model, Site, Vec3, finish, painted};
use crate::barrier::{Kit, Layer, Role, Width};

const UP: Vec3 = Vec3::Y;

impl Model {
    pub(super) fn courses(&mut self, site: &Site, kit: &Kit) {
        let along = if site.size.x > site.size.y {
            Vec3::X
        } else {
            Vec3::Z
        };
        let face = along.cross(UP);
        let width = site.size.max_element() as f32;
        let size = |w, h, d| along.abs() * w + UP * h + face.abs() * d;
        for layer in &kit.section {
            match layer {
                &Layer::Course {
                    y,
                    height,
                    depth,
                    paint,
                } => self.block(UP * y, size(width, height, depth), kit.paint(paint)),
                &Layer::Batter {
                    toe: [low, out],
                    shoulder: [high, inset],
                    paint,
                } => {
                    let paint = kit.paint(paint);
                    for side in [-1., 1.] {
                        let toe = UP * low + face * side * out;
                        let shoulder = UP * high + face * side * inset;
                        let x = along * (width * 0.5);
                        self.quad([toe - x, toe + x, shoulder + x, shoulder - x], paint);
                        for end in [-x, x] {
                            self.triangle(
                                [
                                    toe + end,
                                    shoulder + end,
                                    end + face * side * inset + UP * low,
                                ],
                                paint,
                            );
                        }
                    }
                }
                Layer::Bays { spacing, pieces } => {
                    let count = (width / spacing).round() as i32;
                    let step = width / count as f32;
                    for i in 0..count {
                        let mid = along * ((i as f32 + 0.5) * step - width * 0.5);
                        for piece in pieces {
                            let w = match piece.width {
                                Width::Metres(w) => w,
                                Width::Share(share) => step * share,
                            };
                            self.block(
                                mid + UP * piece.y,
                                size(w, piece.height, piece.depth),
                                kit.paint(piece.paint),
                            );
                        }
                    }
                }
            }
        }
    }

    pub(super) fn lookout(&mut self, kit: &Kit) {
        let [rubble, field, dress, cap] =
            [Role::Footing, Role::Body, Role::Trim, Role::Cap].map(|r| kit.paint(r));
        let slit = painted("plain", [46, 40, 35]);
        let square = |w, h| Vec3::new(w, h, w);
        self.block(UP * 3.42, square(3.62, 6.84), field);
        self.block(UP * 0.48, square(4., 0.96), rubble);
        self.block(UP * 1.22, square(3.9, 0.2), dress);
        self.block(UP * 4.09, square(3.82, 0.2), dress);
        self.block(UP * 6.30, square(3.77, 0.17), rubble);
        self.block(UP * 6.89, square(4., 0.29), dress);
        self.block(UP * 7.03, square(3.7, 0.12), rubble);
        for n in [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z] {
            let t = UP.cross(n);
            self.block(
                (n + t) * 1.25 + UP * 7.98,
                square(0.20, 1.88),
                kit.paint(Role::Timber),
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
                dress,
            );
            // Flush landing for a curtain arriving on any face.
            self.block(n * 1.88 + UP * 2.56, size(1.5, 3.2, 0.24), field);
            for j in 0..11 {
                let w = if j % 2 == 0 { 0.55 } else { 0.4 };
                self.block(
                    edge(1.94 - w * 0.5) + UP * (1.55 + 0.46 * j as f32),
                    square(w, 0.44),
                    dress,
                );
            }
            for sign in [-1., 1.] {
                let at = n * 1.81 + t * (sign * 0.72) + UP * 5.32;
                self.block(at, size(0.39, 1.24, 0.09), dress);
                self.block(at + n * 0.05, size(0.15, 0.92, 0.06), slit);
                self.block(at - UP * 0.56, size(0.52, 0.15, 0.25), cap);
            }
            for j in -2..=2 {
                let at = n * 1.82 + t * (j as f32 * 0.77);
                self.block(at + UP * 6.58, size(0.31, 0.43, 0.29), dress);
            }
            self.block(n * 1.68 + UP * 7.25, size(3.94, 0.5, 0.56), field);
            for j in 0..3 {
                let at = n * 1.62 + t * (1.62 - j as f32 * 1.08);
                self.block(at + UP * 7.91, square(0.62, 0.87), field);
                self.block(at + UP * 8.38, square(0.75, 0.16), cap);
            }
        }
    }

    pub(super) fn lookout_roof(&mut self, kit: &Kit) {
        let square = |w, h| Vec3::new(w, h, w);
        let timber = kit.paint(Role::Timber);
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
                kit.paint(Role::Roof),
            );
        }
        self.block(
            UP * 11.68,
            square(0.16, 0.55),
            [207, 156, 76, finish::PLAIN],
        );
    }
}
