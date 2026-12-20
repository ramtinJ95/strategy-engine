use glam::{Mat4, Vec2, Vec3, camera::rh};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

impl crate::World {
    pub(crate) fn height_bounds(&self) -> [f32; 2] {
        let floor = self.relief.as_ref().map_or(0., |f| f.grid.floor());
        [floor, self.ceiling()]
    }

    // Include a moving body (3 m plus clearance) at the highest walkable point.
    // Authored trees in particular have no fixed maximum height in metres.
    pub(crate) fn ceiling(&self) -> f32 {
        let surface = self.relief.as_ref().map_or_else(
            || self.terrace.map_or(0., |t| t.rise() as f32),
            |f| f.plan.peak,
        );
        let surface = self
            .spans
            .values()
            .map(|s| s.top() as f32)
            .fold(surface, f32::max);
        self.sites.values().fold(surface + 4., |top, site| {
            top.max(site.model.bounds[1].y as f32)
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Camera {
    /// Horizontal point [x,z] at the image centre, in metres.
    pub target: [f32; 2],
    /// Height at the image centre in metres, -16..16.
    pub target_y: f32,
    /// Orbit in degrees. At zero, north is up. Positive moves the eye east.
    pub yaw: f32,
    /// Horizontal field width in metres, 4..512.
    pub span: f32,
    /// Angle below horizontal in degrees, 30..80. Defaults to steeper at wider spans.
    pub tilt: Option<f32>,
    /// Output [width, height] in pixels, each 64..2048.
    pub size: [u32; 2],
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            target: [0., 0.],
            target_y: 0.,
            yaw: -22.,
            span: 44.,
            tilt: None,
            size: [960, 600],
        }
    }
}

impl Camera {
    pub(crate) fn resolve(mut self) -> Result<Self, &'static str> {
        if !self.size.iter().all(|n| (64..=2048).contains(n)) {
            return Err("camera size must be 64..2048 pixels per side");
        }
        if !self.target.iter().all(|v| v.abs() <= 10_000.) || !self.yaw.is_finite() {
            return Err("camera requires a finite yaw and a target within +/-10000 m");
        }
        if !(-16.0..=16.).contains(&self.target_y) {
            return Err("camera target_y must be -16..16 m");
        }
        if !(4.0..=512.0).contains(&self.span) {
            return Err("camera span must be 4..512 m");
        }
        let tilt = self.tilt.get_or_insert((32. + self.span * 0.42).min(76.));
        if !(30.0..=80.0).contains(tilt) {
            return Err("camera tilt must be 30..80 degrees");
        }
        self.yaw = self.yaw.rem_euclid(360.);
        Ok(self)
    }

    pub(super) fn center(self) -> Vec3 {
        Vec3::new(self.target[0], self.target_y, self.target[1])
    }

    // The camera is resolved before projection or picking. Pixel coordinates
    // start at the top left of the scene texture, excluding any editor panels.
    pub(super) fn ray(self, pixel: Vec2, bounds: [f32; 2]) -> (Vec3, Vec3) {
        let ndc = pixel / Vec2::new(self.size[0] as f32, self.size[1] as f32) * Vec2::new(2., -2.)
            + Vec2::new(-1., 1.);
        let inverse = self.view(bounds).inverse();
        let near = inverse.transform_point3(ndc.extend(0.));
        let step = inverse.transform_vector3(Vec3::Z);
        (near, step)
    }

    pub(crate) fn terrain<'w>(
        self,
        world: &'w crate::World,
        pixel: Vec2,
        cutaway: Option<&str>,
    ) -> (Vec3, f32, Option<crate::Part>, &'w str) {
        let (origin, step) = self.ray(pixel, world.height_bounds());
        if let Some((depth, part, level)) = world.visible_land_hit(
            crate::geometry::Cast {
                start: origin.as_dvec3(),
                delta: step.as_dvec3(),
                half: glam::DVec3::ZERO,
                limit: 1.,
            },
            cutaway,
        ) {
            return (
                origin + step * depth as f32,
                depth as f32,
                Some(part),
                level,
            );
        }
        let depth = -origin.y / step.y;
        let p = origin + step * depth;
        (
            Vec3::new(p.x, 0., p.z),
            depth.clamp(0., 1.),
            None,
            crate::terrain::GROUND,
        )
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn plane(self, pixel: Vec2, y: f32) -> Vec2 {
        let (origin, step) = self.ray(pixel, [y.min(0.), y.max(0.)]);
        let p = origin - step * ((origin.y - y) / step.y);
        Vec2::new(p.x, p.z)
    }

    #[cfg(any(feature = "viewer", test))]
    pub(crate) fn project(self, point: Vec3) -> Vec2 {
        let p = self
            .view([point.y.min(0.), point.y.max(0.)])
            .transform_point3(point);
        Vec2::new(
            (1. + p.x) * 0.5 * self.size[0] as f32,
            (1. - p.y) * 0.5 * self.size[1] as f32,
        )
    }

    /// The orthographic projection can't lengthen a displacement. Bound
    /// the shadow ray down to the terrain floor by its full 3D length per metre
    /// fallen. Keep the existing noon minimum for identical pose submissions.
    pub(crate) fn traffic_view(
        self,
        floor: f32,
        sun: Option<Vec3>,
    ) -> impl Fn(glam::DVec3) -> bool {
        let reach = sun.map_or(0., |sun| {
            debug_assert!(sun.y > 0. && sun.is_finite());
            (sun.length() / sun.y).max(1.4)
        });
        let view = self.view([floor, 0.]);
        let scale = Vec2::new(2. / self.span, 1. / self.half_height());
        move |p| {
            let clip = view.transform_point3(p.as_vec3());
            // 2 m covers the pack and stride, even the largest solo walker
            // (1.72 m to soles, <1 m sideways). Only traffic casts here.
            let radius = 2. + reach * (p.y as f32 - floor + 1.);
            clip.truncate()
                .abs()
                .cmple(Vec2::ONE + scale * radius)
                .all()
        }
    }

    fn half_height(self) -> f32 {
        self.span * 0.5 * self.size[1] as f32 / self.size[0] as f32
    }

    pub(super) fn extent(self) -> f32 {
        // At the minimum tilt of 30 degrees a pixel covers twice as much ground in Z.
        (self.span * 0.5).hypot(2. * self.half_height()) + 8.
    }

    pub(crate) fn region_radius(self, [floor, top]: [f32; 2]) -> f32 {
        // The target follows the terrain, between floor and 14 m. Bound each
        // horizontal axis at the receiver, then at its highest possible
        // caster. The displacement is linear in receiver height, so check
        // the extremes. Add 3 m for a plot straddling a region boundary.
        let tilt = self.tilt.unwrap().to_radians();
        let footprint = (self.span * 0.5).hypot(self.half_height() / tilt.sin());
        let sun = SUN.x.abs().max(SUN.z.abs()) / SUN.y;
        let view = tilt.tan().recip();
        footprint + ((top - floor) * view).max((14. - floor) * view + (top - floor) * sun) + 3.
    }

    pub(super) fn direction(self) -> Vec3 {
        let (sin, cos) = self.yaw.to_radians().sin_cos();
        let (up, horizontal) = self.tilt.unwrap().to_radians().sin_cos();
        Vec3::new(sin * horizontal, up, cos * horizontal)
    }

    fn rise(self, [floor, top]: [f32; 2]) -> f32 {
        (self.target_y - floor).max(top - self.target_y)
    }

    fn projection(self, dir: Vec3, w: f32, h: f32, bounds: [f32; 2]) -> Mat4 {
        // The top/bottom rays start at most h*cos(tilt) above/below
        // target_y. Follow each ray far enough to span the full height slab.
        let rise = self.rise(bounds);
        let depth = ((rise + h * dir.x.hypot(dir.z)) / dir.y + 1.).max(self.extent() * 2.);
        // Translate in view space so changing depth cannot rotate the camera.
        rh::proj::directx::orthographic(-w, w, -h, h, 0.1, 2. * depth)
            * Mat4::from_translation(-Vec3::Z * depth)
            * rh::view::look_at_mat4(Vec3::ZERO, -dir, Vec3::Y)
            * Mat4::from_translation(-self.center())
    }

    fn view(self, bounds: [f32; 2]) -> Mat4 {
        self.projection(
            self.direction(),
            self.span * 0.5,
            self.half_height(),
            bounds,
        )
    }

    pub(super) fn matrices(self, heights: [f32; 2], sun: Vec3) -> [Mat4; 2] {
        [self.view(heights), self.shadow_projection(heights, sun).0]
    }

    // Fitted projection and the half-width of its original light-space square.
    fn shadow_projection(self, heights: [f32; 2], sun: Vec3) -> (Mat4, f32) {
        debug_assert!(sun.y > 0. && sun.is_finite());
        // At fixed world Y the visible rectangle has half-height h/sin(tilt).
        // Its centre moves along the view ray as Y increases. Project both
        // end rectangles into the sun's basis. A caster shares the receiver's
        // light-space XY, and projection() covers their full depth interval.
        let dir = self.direction();
        let right = Vec3::Y.cross(dir).normalize();
        // Blend over 18 cm of horizontal shadow displacement per metre
        // of rise. Keep noon on the exact original path.
        let fit = ((sun / sun.y - SUN).length() / 0.18).min(1.);
        let sun = sun.normalize();
        let light = rh::view::look_at_mat4(Vec3::ZERO, -sun, Vec3::Y);
        let offset = light.transform_vector3(dir / dir.y);
        let radius = light.transform_vector3(right * (self.span * 0.5)).abs()
            + light
                .transform_vector3(right.cross(Vec3::Y) * (self.half_height() / dir.y))
                .abs();
        let bounds = radius + offset.abs() * self.rise(heights);
        // Blend the filtering margin with the fit, not separately per
        // box. Keep the exact noon square and the full-fit receiver guard.
        const SHADOW_MARGIN: f32 = 0.002;
        let factor = 1. + SHADOW_MARGIN * (1. + fit);
        let pad_shadow = |half: Vec2| half * factor + Vec2::splat(0.1);
        let side = self
            .extent()
            .max(pad_shadow(bounds.truncate()).max_element());
        let mut shadow = self.projection(sun, side, side, heights);
        if fit > 0. {
            // The two end rectangles have equal radii. Interpolate between
            // enclosing boxes in light space, preserving the original Z row
            // for upstream casters. Leave room for filtering at either edge.
            let [floor, top] = heights;
            let offset = offset.truncate();
            let center = offset * ((floor + top) * 0.5 - self.target_y) * fit;
            let half = radius.truncate() + offset.abs() * ((top - floor) * 0.5);
            let half = Vec2::splat(side).lerp(pad_shadow(half), fit);
            shadow = Mat4::from_translation((-center / half).extend(0.))
                * Mat4::from_scale((Vec2::splat(side) / half).extend(1.))
                * shadow;
        }
        (shadow, side)
    }
}

// The streamed survey only supports the noon coverage proof.
pub(super) const SUN: Vec3 = super::Light::NOON.direction;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "viewer")]
    #[test]
    fn survey_prefetch_covers_receivers_and_casters_in_two_rings() {
        for (span, size) in [(72., [1024, 1024]), (72., [2048, 64]), (4., [64, 1152])] {
            for yaw in (0..360).step_by(10) {
                for (floor, target_y) in [(0., 0.), (0., 14.), (-4., -4.), (-4., 14.)] {
                    let camera = Camera {
                        target_y,
                        span,
                        size,
                        yaw: yaw as f32,
                        tilt: Some(60.),
                        ..Camera::default()
                    }
                    .resolve()
                    .unwrap();
                    let radius = camera.region_radius([floor, 32.]);
                    assert!(radius <= 95.);
                    if floor == 0. {
                        assert!(radius + 8. < 96.);
                    }
                    for x in [0., size[0] as f32] {
                        for y in [0., size[1] as f32] {
                            for h in [floor, 14., 32.] {
                                let p = camera.plane(Vec2::new(x, y), h);
                                let caster = p + Vec2::new(SUN.x, SUN.z) * ((32. - h) / SUN.y);
                                for q in [p, caster] {
                                    assert!(q.abs().max_element() + 2.5 < radius);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn traffic_visibility_follows_the_floor_below_zero() {
        let camera = Camera {
            span: 4.,
            yaw: 0.,
            target_y: -8.,
            size: [128, 128],
            ..Camera::default()
        }
        .resolve()
        .unwrap();
        let visible = camera.traffic_view(-9., Some(SUN));
        assert!(visible(glam::DVec3::new(1.9, -8., 0.)));
        assert!(!visible(glam::DVec3::new(10., -8., 0.)));
    }

    #[test]
    fn shadow_fit_blends_from_exact_noon_to_the_padded_receiver_box() {
        let camera = Camera {
            size: [256; 2],
            span: 20.,
            yaw: 0.,
            tilt: Some(45.),
            ..Camera::default()
        };
        let heights = [-2., 6.];
        let side = 10_f32.hypot(20.) + 8.;
        let noon = camera.projection(SUN.normalize(), side, side, heights);
        let bits = |m: Mat4| m.to_cols_array().map(f32::to_bits);
        assert_eq!(bits(camera.matrices(heights, SUN)[1]), bits(noon));

        // A taller slab makes the legacy 0.2%-padded X radius dominate.
        // At yaw 0°, tilt 45°, the upper rectangle shifts 22 m along Z.
        let tall = [-16., 22.];
        let x = rh::view::look_at_mat4(Vec3::ZERO, -SUN.normalize(), Vec3::Y).row(0);
        // Keep the original f32 basis rounding: normalizing is not exact.
        let dir = camera.direction();
        let unit = Vec3::Y.cross(dir).normalize().x;
        let radius = x.x.abs() * (unit * 10.)
            + x.z.abs() * (unit * (10. / dir.y))
            + (x.z * (dir.z / dir.y)).abs() * 22.;
        let padded = radius * 1.002 + 0.1;
        assert!(padded > side);
        let noon = camera.projection(SUN.normalize(), padded, padded, tall);
        let actual = camera.matrices(tall, SUN)[1];
        assert_eq!(bits(actual), bits(noon));

        // Independent metric check: the far upper corner is 10 m east and
        // 22 + 10√2 m south. Project it onto noon's horizontal light axis,
        // perpendicular to the authored (-0.65, 0.42), in double precision.
        let far = 22. + 10. * std::f64::consts::SQRT_2;
        let half = (0.42 * 10. + 0.65 * far) / 0.42_f64.hypot(0.65) * 1.002 + 0.1;
        for axis in 0..2 {
            let row = actual.row(axis).as_dvec4();
            let width = row.truncate().length().recip();
            assert!((width - half).abs() < 1e-4);
            assert!((row.w * width).abs() < 1e-4);
        }

        // Half fit: 0.3% margin. Full fit: the original 0.4%.
        for (sun, weight, scale) in [
            (SUN + Vec3::X * 0.09, 0.5, 1.003),
            (Vec3::new(-0.56, 1., 0.96), 1., 1.004),
            (Vec3::new(-1.10, 1., 0.16), 1., 1.004),
        ] {
            // At 45 degrees each metre up shifts the rectangle 1 m
            // towards +Z. Measure the eight corners in world metres.
            let m = camera.matrices(heights, sun)[1];
            for axis in 0..2 {
                let row = m.row(axis);
                let normal = row.truncate().normalize();
                let mut min = f32::INFINITY;
                let mut max = f32::NEG_INFINITY;
                for x in [-10., 10.] {
                    for y in heights {
                        for z in [-10., 10.] {
                            let p = Vec3::new(x, y, y + z * std::f32::consts::SQRT_2);
                            min = min.min(p.dot(normal));
                            max = max.max(p.dot(normal));
                        }
                    }
                }
                let half = (max - min) * 0.5 * scale + 0.1;
                let expected = side + (half - side) * weight;
                assert!((row.truncate().length().recip() - expected).abs() < 1e-4);
                assert!((row.w * expected + (max + min) * 0.5 * weight).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn shadow_fit_stays_inside_the_padded_square_and_keeps_its_depth() {
        // The street slab is centred on the target: at 14:00 the fitted
        // X radius must exactly fill the padded square. The survey lens
        // exercises the other limit (8 m beyond the ground diagonal).
        for (span, yaw, tilt, size, target_y, heights) in [
            (36., -19., 35., [1440, 900], 3., [-16., 22.]),
            (84., -21., 49., [1440, 900], 3., [-4., 32.]),
            (24., -22., 65., [480, 320], 14., [-4., 32.]),
        ] {
            let camera = Camera {
                span,
                yaw,
                tilt: Some(tilt),
                size,
                target_y,
                ..Camera::default()
            }
            .resolve()
            .unwrap();
            let w = span / 2.;
            let h = w * size[1] as f32 / size[0] as f32;
            let minimum = w.hypot(2. * h) + 8.;
            let (s, c) = yaw.to_radians().sin_cos();
            let along = Vec3::new(s, 0., c);
            let across = Vec3::new(c, 0., -s);
            let tilt = tilt.to_radians();
            // Include the ambient-only turns even when no depth pass runs.
            for minute in crate::Environment::FIRST..=crate::Environment::LAST {
                let direction = crate::Environment::new(minute)
                    .unwrap()
                    .sample()
                    .light
                    .direction;
                let m = camera.matrices(heights, direction)[1];
                let (_, square) = camera.shadow_projection(heights, direction);
                // Exercise non-unit Y even for keys authored with Y = 1.
                // Doubling a direction is exact and must not change its map.
                let sun = direction * 2.;
                assert_eq!(m, camera.matrices(heights, sun)[1], "{span} m {minute}");
                // Project the eight corners in metres, relative to the
                // camera target. No use of the renderer's box calculation.
                let right = Vec3::Y.cross(sun).normalize();
                let up = sun.cross(right).normalize();
                let mut radius = 0_f32;
                for y in heights.map(|y| y - target_y) {
                    for x in [-w, w] {
                        for z in [-h, h] {
                            let p = across * x
                                + Vec3::Y * y
                                + along * (y / tilt.tan() + z / tilt.sin());
                            radius = radius.max(p.dot(right).abs()).max(p.dot(up).abs());
                        }
                    }
                }
                // Fit and caster travel depend on displacement per metre
                // of rise, not the magnitude of the authored direction.
                let per_rise = sun / sun.y;
                let fit = ((per_rise - SUN).length() / 0.18).min(1.);
                let side = minimum.max(radius * (1.002 + 0.002 * fit) + 0.1);
                let half = [0, 1].map(|i| m.row(i).truncate().length().recip());
                for (i, width) in half.into_iter().enumerate() {
                    let edge = (1. + m.transform_point3(camera.center())[i].abs()) * width;
                    assert!(
                        edge <= square + 1e-4,
                        "{span} m {minute}: {edge} > square {square}"
                    );
                    assert!(edge <= side + 1e-4, "{span} m {minute}: {edge} > {side}");
                }
                // Z spans 0.1 .. twice the eye-to-target distance.
                let depth = (m.row(2).truncate().length().recip() + 0.1) / 2.;
                let rise = (target_y - heights[0]).max(heights[1] - target_y);
                let expected =
                    (rise * per_rise.length() + side * per_rise.x.hypot(per_rise.z) + 1.)
                        .max(minimum * 2.);
                assert!(
                    (depth - expected).abs() < 1e-4,
                    "{span} m {minute}: {depth} vs {expected}"
                );
                if span == 36. {
                    let pin = match minute {
                        0 => [50.27564, 22.11227, 73.62812],
                        600 => [26.98621, 19.06874, 73.62812],
                        // 11:40: displacement (0.015, 0.09) m per metre of rise.
                        700 => [40.37957, 33.23554, 73.62812],
                        720 => [43.21047, 43.21047, 73.62812],
                        840 => [50.09878, 22.71013, 85.09723],
                        _ => continue,
                    };
                    for (n, want) in [half[0], half[1], depth].into_iter().zip(pin) {
                        assert!((n - want).abs() < 1e-4, "{minute}: {n} vs {want}");
                    }
                }
            }
        }
    }

    #[test]
    fn both_passes_cover_the_visible_height_slab() {
        for minute in [600, 720, 840] {
            check_slab(crate::Environment::new(minute).unwrap().light().direction);
        }
        for elevation in [30_f32, 15., 8.] {
            for azimuth in [-57_f32, 0.] {
                let (x, z) = azimuth.to_radians().sin_cos();
                check_slab(Vec3::new(x, elevation.to_radians().tan(), z));
            }
        }
    }

    fn check_slab(sun: Vec3) {
        let top = 29.;
        for (span, tilt, size) in [
            (4., 30., [256, 160]),
            (12., 80., [160, 256]),
            (512., 30., [64, 2048]),
        ] {
            for yaw in (0..360).step_by(15) {
                for (floor, target_y) in [(0., 0.), (0., 16.), (-16., -16.), (-16., 16.)] {
                    let camera = Camera {
                        target_y,
                        span,
                        tilt: Some(tilt),
                        size,
                        yaw: yaw as f32,
                        ..Camera::default()
                    }
                    .resolve()
                    .unwrap();
                    let [view, light] = camera.matrices([floor, top], sun);
                    for x in [-1., 1.] {
                        for y in [-1., 1.] {
                            let p = view.inverse().transform_point3(Vec3::new(x, y, 0.5));
                            let eye = camera.direction();
                            for h in [floor, top] {
                                let receiver = p + eye * ((h - p.y) / eye.y);
                                assert!((0.0..1.).contains(&view.transform_point3(receiver).z));
                                for q in [receiver, receiver + sun * ((top - h) / sun.y)] {
                                    let s = light.transform_point3(q);
                                    assert!(
                                        s.truncate().abs().max_element() < 1.
                                            && (0.0..1.).contains(&s.z),
                                        "{camera:?}: {s}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn orbit_keeps_target_centered_and_north_up_at_zero() {
        for yaw in [0., 90., 180., 270., 360.] {
            let camera = Camera {
                target: [13., -7.],
                yaw,
                ..Camera::default()
            }
            .resolve()
            .unwrap();
            let [view, _] = camera.matrices([0., 16.], SUN);
            let center = view.transform_point3(camera.center());
            assert!(center.truncate().length() < 1e-5 && (0.0..1.0).contains(&center.z));
            if yaw == 0. || yaw == 360. {
                assert!(view.transform_vector3(-Vec3::Z).y > 0.);
                assert!((view.transform_vector3(Vec3::X * camera.span * 0.5).x - 1.).abs() < 1e-5);
            }
        }
        let angle = |span| {
            Camera {
                span,
                ..Camera::default()
            }
            .resolve()
            .unwrap()
            .tilt
            .unwrap()
        };
        assert!(angle(10.) < angle(60.));
    }
}
