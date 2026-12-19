use glam::{Mat4, Vec2, Vec3, camera::rh};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Camera {
    /// Horizontal point [x,z] at the image centre, in metres.
    pub target: [f32; 2],
    /// Height at the image centre in metres, 0..16.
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
        if !(0.0..=16.).contains(&self.target_y) {
            return Err("camera target_y must be 0..16 m");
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
    pub(super) fn ray(self, pixel: Vec2) -> (Vec3, Vec3) {
        let ndc = pixel / Vec2::new(self.size[0] as f32, self.size[1] as f32) * Vec2::new(2., -2.)
            + Vec2::new(-1., 1.);
        let inverse = self.matrices()[0].inverse();
        let near = inverse.transform_point3(ndc.extend(0.));
        let step = inverse.transform_vector3(Vec3::Z);
        (near, step)
    }

    pub(crate) fn terrain(
        self,
        world: &crate::World,
        pixel: Vec2,
    ) -> (Vec3, f32, Option<crate::Part>) {
        let (origin, step) = self.ray(pixel);
        if let Some((depth, part)) = world.land_hit(crate::geometry::Cast {
            start: origin.as_dvec3(),
            delta: step.as_dvec3(),
            half: glam::DVec3::ZERO,
            limit: 1.,
        }) {
            return (origin + step * depth as f32, depth as f32, Some(part));
        }
        let depth = -origin.y / step.y;
        let p = origin + step * depth;
        (Vec3::new(p.x, 0., p.z), depth, None)
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn plane(self, pixel: Vec2, y: f32) -> Vec2 {
        let (origin, step) = self.ray(pixel);
        let p = origin - step * ((origin.y - y) / step.y);
        Vec2::new(p.x, p.z)
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn project(self, point: Vec3) -> Vec2 {
        let p = self.matrices()[0].transform_point3(point);
        Vec2::new(
            (1. + p.x) * 0.5 * self.size[0] as f32,
            (1. - p.y) * 0.5 * self.size[1] as f32,
        )
    }

    /// Conservative traffic culling in camera space. Keep off-screen
    /// casters if their shadow can still reach a visible point. The sun
    /// travels less than 1 m horizontally per metre of height; include
    /// the vertical displacement as well as a body/pack radius.
    pub(crate) fn traffic_view(self) -> impl Fn(glam::DVec3) -> bool {
        let view = self.matrices()[0];
        let scale = Vec2::new(2. / self.span, 1. / self.half_height());
        move |p| {
            let clip = view.transform_point3(p.as_vec3());
            let radius = 2. + 1.4 * (p.y as f32 + 1.);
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

    pub(super) fn matrices(self) -> [Mat4; 2] {
        let (sin, cos) = self.yaw.to_radians().sin_cos();
        let (up, horizontal) = self.tilt.unwrap().to_radians().sin_cos();
        let extent = self.extent();
        let view = |dir: Vec3, w: f32, h: f32| {
            let eye = self.center() + dir * (extent * 2.);
            // WebGPU uses Y-up and a [0,1] clip depth on every backend.
            rh::proj::directx::orthographic(-w, w, -h, h, 0.1, extent * 4.)
                * rh::view::look_at_mat4(eye, self.center(), Vec3::Y)
        };
        let direction = Vec3::new(sin * horizontal, up, cos * horizontal);
        [
            view(direction, self.span * 0.5, self.half_height()),
            view(SUN.normalize(), extent, extent),
        ]
    }
}

pub(super) const SUN: Vec3 = Vec3::new(-0.65, 1., 0.42);

#[cfg(test)]
mod tests {
    use super::*;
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
            let [view, _] = camera.matrices();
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
