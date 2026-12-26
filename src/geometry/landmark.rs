//! Roof assemblies live in the parent roof section: the same parts are
//! visible, selectable, solid and shadow-casting. No separate icon pass.
use super::{
    Model, Paint, STONE, TIMBER, Vec3,
    house::{RoofFrame, on_side},
    painted,
};
use crate::{Landmark, kit::STACKS};

const UP: Vec3 = Vec3::Y;

impl RoofFrame {
    fn stack_offset(&self) -> f32 {
        (self.width * 0.24).min(1.6)
    }

    /// How far under the ridge something `half` as wide astride it must
    /// start to meet both slopes, a little under their tiles.
    fn bite(&self, half: f32) -> f32 {
        (self.rise * half / (self.depth * 0.5) + 0.12).min(self.rise)
    }

    /// Minimum half-ridge: clear both 82 cm shafts, the framed lantern
    /// or the bearing tower with 20 cm of ridge beyond its centre.
    pub(super) fn seat(&self, landmark: Option<Landmark>) -> f32 {
        match landmark {
            Some(Landmark::TwinStacks) => self.stack_offset() + 0.45,
            Some(Landmark::Lantern) => 1.,
            Some(Landmark::Sails) => self.width * 0.5 - 0.8,
            None => 0.,
        }
    }
}

impl Model {
    // A brick stack with two pots, `right` and `near` the door from the
    // middle of the roof. It stands on the roof face under it, its foot cut
    // in steps to the tiles, so that nothing hangs into the room.
    pub(super) fn stack(
        &mut self,
        roof: &RoofFrame,
        kit: &crate::kit::BuildingKit,
        front: Vec3,
        [right, near]: [f32; 2],
        [taller, breadth]: [f32; 2],
    ) {
        const STEPS: u8 = 6;
        let along = UP.cross(front);
        let brick = painted("stone", [147, 106, 79]);
        let fireclay = painted("stone", [174, 107, 72]);
        let coping = painted("stone", [184, 162, 133]);
        let soot = painted("plain", [45, 37, 33]);
        let start = self.pieces.len();
        let at = along * right + front * near;
        let foot = roof.eaves + at;
        let h = roof.rise + 1.0 + taller;
        let mut course = |y, w, height, paint| {
            self.block(
                foot + UP * y,
                Vec3::new(w * breadth, height, w * breadth),
                paint,
            );
        };
        course((roof.rise + h) * 0.5, 0.91, h - roof.rise + 0.1, brick);
        course(roof.rise + 0.02, 1.05, 0.2, coping);
        course(roof.rise + (h - roof.rise) * 0.5, 0.96, 0.18, coping);
        course(h - 0.21, 1.01, 0.17, fireclay);
        course(h, 1.15, 0.23, coping);
        // The foot steps down the slope with the tiles under it.
        let out = roof.face_at(kit, at).1;
        let span = 1.16 * breadth;
        let (deep, wide) = (span / f32::from(STEPS), UP.cross(out).abs() * span);
        for step in 0..STEPS {
            let mid = out * ((f32::from(step) + 0.5) * deep - span * 0.5);
            let low = [-0.5, 0.5]
                .into_iter()
                .flat_map(|x| [-0.5, 0.5].map(|z| wide * x + out * (deep * z)))
                .map(|corner| roof.face_at(kit, at + mid + corner).0)
                .fold(roof.rise, f32::min)
                - 0.06;
            self.block(
                foot + mid + UP * ((low + roof.rise) * 0.5),
                wide + out.abs() * deep + UP * (roof.rise - low),
                brick,
            );
        }
        for side in [-1., 1.] {
            let root = foot + UP * h + along * (side * 0.26 * breadth);
            let pot = (
                root + UP * 0.41,
                [Vec3::X, UP, Vec3::Z],
                Vec3::new(0.24, 0.34, 0.24),
            );
            if self.carry(kit, kit.oven_pot.as_ref(), pot) {
                self.block(root + UP * 0.75, Vec3::new(0.31, 0.03, 0.31), soot);
            }
        }
        self.mark(on_side(STACKS, front, roof.face_at(kit, at).1), start);
    }

    pub(super) fn landmark(
        &mut self,
        mark: Landmark,
        roof: &RoofFrame,
        kit: &crate::kit::BuildingKit,
        site: &super::Site,
        tile: Paint,
    ) {
        let RoofFrame {
            eaves,
            axis,
            width: length,
            rise,
            ..
        } = *roof;
        let ridge = eaves + UP * rise;
        match mark {
            Landmark::Sails => {
                let end = ridge + axis * (length * 0.5);
                self.sails(end, roof);
            }
            Landmark::TwinStacks => {
                let low = roof.bite(0.41);
                for side in [-1., 1.] {
                    let foot = ridge + axis * (side * roof.stack_offset());
                    self.block(
                        foot + UP * ((1.93 - low) * 0.5),
                        Vec3::new(0.82, 1.93 + low, 0.82),
                        painted("stone", [172, 73, 45]),
                    );
                    self.block(foot + UP * 1.48, Vec3::new(0.92, 0.17, 0.92), STONE);
                    self.block(
                        foot + UP * 1.98,
                        Vec3::new(1.06, 0.2, 1.06),
                        painted("stone", [172, 73, 45]),
                    );
                    self.block(
                        foot + UP * 2.09,
                        Vec3::new(0.72, 0.04, 0.72),
                        painted("plain", [49, 50, 55]),
                    );
                }
            }
            Landmark::Lantern => {
                let peak = if site.loading_bay() { 0.88 } else { 1.72 };
                let size = site
                    .construction
                    .and_then(|c| kit.building(c.archetype).lantern_size)
                    .unwrap_or([1.8, 1.8, 1.18, peak]);
                self.lantern(ridge, roof, kit, super::lantern_tile(kit, site, tile), size);
            }
        }
    }

    fn tower(
        &mut self,
        base: Vec3,
        height: f32,
        overhang: f32,
        peak: f32,
        tile: Paint,
        roof: &RoofFrame,
    ) {
        let center = base + UP * (height * 0.5);
        let crown = base + UP * height;
        self.block(center, Vec3::new(1.8, height, 1.8), roof.plaster);
        self.block(crown, Vec3::new(2. * overhang, 0.14, 2. * overhang), TIMBER);
        // Sink the posts into the roof and cap instead of sharing the
        // plaster's end faces.
        let post = if roof.fitted { height + 0.04 } else { height };
        for n in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
            let t = n.cross(UP);
            self.block(center + (n + t) * 0.86, Vec3::new(0.16, post, 0.16), TIMBER);
            let edge = crown + n * overhang;
            self.triangle(
                [edge - t * overhang, edge + t * overhang, crown + UP * peak],
                tile,
            );
        }
    }

    fn lantern(
        &mut self,
        ridge: Vec3,
        roof: &RoofFrame,
        kit: &crate::kit::BuildingKit,
        cap: Paint,
        [length, breadth, height, peak]: [f32; 4],
    ) {
        let along = roof.axis;
        let across = along.cross(UP);
        let size = |w, h, d| along.abs() * w + UP * h + across.abs() * d;
        let low = [-1., 1.]
            .into_iter()
            .flat_map(|u| {
                [-1., 1.].map(|v| {
                    roof.rise
                        - roof
                            .face_at(
                                kit,
                                along * (length * u * 0.5) + across * (breadth * v * 0.5),
                            )
                            .0
                        + 0.12
                })
            })
            .fold(0., f32::max);
        self.block(
            ridge + UP * ((height - low) * 0.5),
            size(length, height + low, breadth),
            TIMBER,
        );
        let crown = ridge + UP * height;
        self.block(crown, size(length + 0.3, 0.18, breadth + 0.3), super::OAK);
        for u in [-1., 1.] {
            for v in [-1., 1.] {
                self.block(
                    ridge
                        + along * (u * (length * 0.5 - 0.04))
                        + across * (v * (breadth * 0.5 - 0.04))
                        + UP * (height * 0.5),
                    size(0.16, height + 0.04, 0.16),
                    roof.plaster,
                );
            }
        }
        for (n, t, reach, span) in [
            (along, across, length, breadth),
            (-along, across, length, breadth),
            (across, along, breadth, length),
            (-across, along, breadth, length),
        ] {
            let edge = ridge + n * (reach * 0.5);
            // Dark recessed vents with broad, pale slats and corner posts:
            // the working void is legible even on the away-facing side.
            for h in [0.28, 0.53, 0.78] {
                self.block(
                    edge + UP * (h * height) + n * 0.025,
                    t.abs() * (span - 0.25) + n.abs() * 0.14 + UP * 0.1,
                    super::OAK,
                );
            }
        }
        // A long, low hipped cap rather than a pointed domestic cupola.
        // Lap the cap into its bearing beam; an air gap would leave the
        // zero-thickness slopes physically unsupported.
        let bed = crown + UP * (0.07 - peak * 0.03 / (breadth * 0.5 + 0.18));
        let top = bed + UP * peak;
        let ridge_end = along * ((length - breadth).max(0.) * 0.5);
        for side in [-1., 1.] {
            let toe = bed + across * (side * (breadth * 0.5 + 0.18));
            let end = along * (length * 0.5 + 0.18);
            if ridge_end.length_squared() > 0. {
                self.quad(
                    [top - ridge_end, top + ridge_end, toe + end, toe - end],
                    cap,
                );
            } else {
                self.triangle([top, toe + end, toe - end], cap);
            }
            let edge = bed + end * side;
            self.triangle(
                [
                    edge - across * (breadth * 0.5 + 0.18),
                    edge + across * (breadth * 0.5 + 0.18),
                    top + ridge_end * side,
                ],
                cap,
            );
        }
    }

    fn sails(&mut self, end: Vec3, roof: &RoofFrame) {
        let RoofFrame {
            axis: n,
            depth,
            rise,
            fitted,
            lip,
            ..
        } = *roof;
        let radius = (depth * 0.5).min(3.2);
        // Keep the 7.5 cm fascia allowance even with the new flush edge:
        // a 7.2 cm spar still has at least 2.3 cm to spare.
        let offset = if fitted { lip + 0.17 } else { 0.61 };
        // Seat the bearing on a timber-framed tower at the gable. The
        // outboard wheel stays above the walls even on a shallow roof.
        let hub = end + UP * (radius - 0.42) + n * offset;
        // Even the outer corners of the 94 cm half-frame sit 6 cm
        // inside the wall. Keep the hub at the eave, not on the tower.
        let post = end - n * if fitted { 1. } else { 0.85 };
        self.tower(
            post - UP * rise,
            radius + rise,
            1.02,
            0.88,
            painted("tile", [118, 57, 38]),
            roof,
        );
        self.block(post + UP * 0.33, Vec3::new(1.92, 0.16, 1.92), TIMBER);
        let bearing = if fitted { 0.40 } else { 0.34 };
        self.block(
            hub - n * bearing,
            Vec3::splat(0.36) + n.abs() * 0.68,
            painted("plain", [49, 50, 55]),
        );
        let side = UP.cross(n);
        for arm in 0..4 {
            let (s, c) = (34. + 90. * arm as f32).to_radians().sin_cos();
            let radial = side * c + UP * s;
            let tangent = UP * c - side * s;
            let spar = radial * radius;
            self.oriented_block(
                hub + spar * 0.5,
                spar * 0.5,
                tangent * 0.072,
                n * 0.072,
                TIMBER,
            );
            let cloth = hub + spar * 0.67 + tangent * (radius * 0.13);
            self.oriented_block(
                cloth,
                spar * 0.32,
                tangent * (radius * 0.12),
                n * 0.03,
                painted("plain", [255, 236, 178]),
            );
            for offset in [-0.31, 0., 0.31] {
                self.oriented_block(
                    cloth + spar * offset,
                    radial * 0.038,
                    tangent * (radius * 0.13),
                    n * 0.046,
                    TIMBER,
                );
            }
        }
        if fitted {
            // Shorten the axle, not the blades. Cap projects 21.5 cm.
            self.block(hub, Vec3::splat(0.49) - n.abs() * 0.21, TIMBER);
            self.block(
                hub + n * 0.155,
                Vec3::splat(0.25) - n.abs() * 0.13,
                painted("plain", [226, 159, 61]),
            );
        } else {
            self.block(hub, Vec3::splat(0.49), TIMBER);
            self.block(
                hub + n * 0.26,
                Vec3::splat(0.25),
                painted("plain", [226, 159, 61]),
            );
        }
    }
}
