//! A 4 m opening bay. The long axis follows the curtain; the short
//! axis is the road. Both leaf poses stay inside the reserved bay.
use super::{Model, Part, Site, TIMBER, Vec3, painted};
use crate::barrier::{Kit, Role};
use std::f32::consts::PI;

const UP: Vec3 = Vec3::Y;
const R: f32 = 1.32;
const SPRING: f32 = 3.08;

impl Model {
    pub(super) fn gatehouse(site: &Site, kit: &Kit, closed: bool, elevation: f32) -> Self {
        let t = if site.size.x > site.size.y {
            Vec3::X
        } else {
            Vec3::Z
        };
        let n = t.cross(UP);
        let mut model = Self::default();
        model.section(Part::Wall, |m| m.arch(kit, t, n));
        model.section(Part::Door, |m| m.gate_leaves(kit, t, n, closed));
        model.translate(super::ground(site.center, elevation));
        model.bounds = Self::extent(model.pieces.iter().map(|&(s, _)| s));
        model
    }

    fn arch(&mut self, kit: &Kit, t: Vec3, n: Vec3) {
        let [rubble, field, dress, cap] =
            [Role::Footing, Role::Body, Role::Trim, Role::Cap].map(|r| kit.paint(r));
        let size = |w, h, d| t * w + UP * h + n.abs() * d;
        for side in [-1., 1.] {
            let at = t * (side * 1.66);
            self.block(at + UP * 2.35, size(0.68, 4.7, 2.52), field);
            self.block(at + UP * 0.36, size(0.68, 0.72, 2.97), rubble);
            for j in 0..5 {
                self.block(
                    at + UP * (0.95 + j as f32 * 0.47),
                    size(0.66, 0.43, 2.76),
                    dress,
                );
            }
            self.block(at + UP * SPRING, size(0.68, 0.18, 2.96), cap);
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
            self.quad([p - depth, p + depth, q + depth, q - depth], rubble);
            for s in [-1., 1.] {
                let v = depth * s;
                self.quad([p + v, q + v, top(q) + v, top(p) + v], field);
                let key = i == 6;
                let front = n * s * if key { 1.5 } else { 1.40 };
                let radius = if key { 1.77 } else { 1.63 };
                let u = base + a * radius;
                let w = base + b * radius;
                let stone = if key {
                    cap
                } else if i % 2 == 0 {
                    dress
                } else {
                    field
                };
                self.quad([p + front, q + front, w + front, u + front], stone);
                self.quad([u + v, u + front, w + front, w + v], stone);
                self.quad([p + v, p + front, q + front, q + v], rubble);
            }
        }
        self.block(UP * 4.74, size(4., 0.22, 2.96), rubble);
        self.block(UP * 4.95, size(4., 0.21, 3.), dress);
        for side in [-1., 1.] {
            for j in -1..=1 {
                let at = n * side * 1.08 + t * (j as f32 * 1.52);
                self.block(at + UP * 5.44, size(0.8, 0.8, 0.68), field);
                self.block(at + UP * 5.86, size(0.92, 0.15, 0.8), cap);
            }
        }
    }

    fn gate_leaves(&mut self, kit: &Kit, t: Vec3, n: Vec3, closed: bool) {
        let iron = painted("plain", [58, 51, 43]);
        let oak = kit.paint(Role::Leaf);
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
                    kit.paint(Role::LeafShade)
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
