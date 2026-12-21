//! A 4 m opening bay. The long axis follows the curtain; the short
//! axis is the road. Both leaf poses stay inside the reserved bay.
use super::curtain::{CAP, DRESS, FIELD, RUBBLE};
use super::{Model, Part, Site, TIMBER, Vec3, painted};
use std::f32::consts::PI;

const UP: Vec3 = Vec3::Y;
const R: f32 = 1.32;
const SPRING: f32 = 3.08;

impl Model {
    pub(crate) fn gatehouse(site: &Site, elevation: f32, closed: bool) -> Self {
        let t = if site.size.x > site.size.y {
            Vec3::X
        } else {
            Vec3::Z
        };
        let n = t.cross(UP);
        let mut model = Self::default();
        model.section(Part::Wall, |m| m.arch(t, n));
        model.section(Part::Door, |m| m.gate_leaves(t, n, closed));
        model.translate(super::ground(site.center, elevation));
        model.bounds = Self::extent(model.pieces.iter().map(|&(s, _)| s));
        model
    }

    fn arch(&mut self, t: Vec3, n: Vec3) {
        let size = |w, h, d| t * w + UP * h + n.abs() * d;
        for side in [-1., 1.] {
            let at = t * (side * 1.66);
            self.block(at + UP * 2.35, size(0.68, 4.7, 2.52), FIELD);
            self.block(at + UP * 0.36, size(0.68, 0.72, 2.97), RUBBLE);
            for j in 0..5 {
                self.block(
                    at + UP * (0.95 + j as f32 * 0.47),
                    size(0.66, 0.43, 2.76),
                    DRESS,
                );
            }
            self.block(at + UP * SPRING, size(0.68, 0.18, 2.96), CAP);
        }
        let base = UP * SPRING;
        let radial = |i: usize| {
            let a = PI * i as f32 / 13.;
            t * a.cos() + UP * a.sin()
        };
        // Through vault, filled spandrels, and a raised ring of wedge stones.
        for i in 0..13 {
            let a = radial(i);
            let b = radial(i + 1);
            let p = base + a * R;
            let q = base + b * R;
            let top = |v: Vec3| v + UP * (4.68 - v.y);
            let depth = n * 1.26;
            self.quad([p - depth, p + depth, q + depth, q - depth], RUBBLE);
            for s in [-1., 1.] {
                let v = depth * s;
                self.quad([p + v, q + v, top(q) + v, top(p) + v], FIELD);
                let key = i == 6;
                let front = n * s * if key { 1.5 } else { 1.40 };
                let radius = if key { 1.77 } else { 1.63 };
                let u = base + a * radius;
                let w = base + b * radius;
                let stone = if key {
                    CAP
                } else if i % 2 == 0 {
                    DRESS
                } else {
                    FIELD
                };
                self.quad([p + front, q + front, w + front, u + front], stone);
                self.quad([u + v, u + front, w + front, w + v], stone);
                self.quad([p + v, p + front, q + front, q + v], RUBBLE);
            }
        }
        self.block(UP * 4.74, size(4., 0.22, 2.96), RUBBLE);
        self.block(UP * 4.95, size(4., 0.21, 3.), DRESS);
        for side in [-1., 1.] {
            for j in -1..=1 {
                let at = n * side * 1.08 + t * (j as f32 * 1.52);
                self.block(at + UP * 5.44, size(0.8, 0.8, 0.68), FIELD);
                self.block(at + UP * 5.86, size(0.92, 0.15, 0.8), CAP);
            }
        }
    }

    fn gate_leaves(&mut self, t: Vec3, n: Vec3, closed: bool) {
        let iron = painted("plain", [58, 51, 43]);
        let oak = painted("timber", [146, 83, 42]);
        for side in [-1., 1.] {
            let hinge = t * side * (R - 0.09);
            let along = if closed { -t * side } else { n };
            let face = if closed { n } else { -t * side };
            let size = |w, h, d| along.abs() * w + UP * h + face.abs() * d;
            let mid = hinge + along * 0.615;
            self.block(mid + UP * 1.51, size(1.23, 2.96, 0.14), oak);
            for i in 0..6 {
                let offset = (i as f32 + 0.5) * 0.205;
                let h = 2.98 + (R * R - (R - offset).powi(2)).sqrt();
                let paint = if i % 2 == 0 {
                    oak
                } else {
                    painted("timber", [127, 70, 37])
                };
                self.block(
                    hinge + along * offset + UP * (h * 0.5 + 0.03),
                    size(0.203, h, 0.16),
                    paint,
                );
            }
            for s in [-1., 1.] {
                let rail = mid + face * s * 0.09;
                self.brace(
                    rail - along * 0.52 + UP * 0.6,
                    rail + along * 0.52 + UP * 2.42,
                    face,
                    0.13,
                    TIMBER,
                );
                for y in [0.46, 2.6, 3.33] {
                    self.block(rail + UP * y, size(1.22, 0.14, 0.10), iron);
                }
                self.block(
                    rail + along * 0.43 + UP * 1.54,
                    size(0.16, 0.22, 0.16),
                    painted("plain", [206, 153, 76]),
                );
            }
        }
    }
}
