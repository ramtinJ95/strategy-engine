use crate::geometry::Cast;
use glam::{DVec2, DVec3, Mat4, Vec2, Vec3, camera::rh};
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
            |f| {
                f.fills
                    .iter()
                    .fold(f.plan.peak, |h, fill| h.max(fill.top as f32))
            },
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

// Keep the wire shape and defaults shared. Rendering stays in f32; a
// pick must not round its aim on the way to the f64 terrain cast.
macro_rules! camera {
    ($name:ident, $coord:ty) => {
        #[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct $name {
            /// Horizontal point [x,z] at the image centre, in metres.
            pub target: [$coord; 2],
            /// Height at the image centre in metres, -16..16.
            pub target_y: $coord,
            /// Orbit in degrees. At zero, north is up. Positive moves the eye east.
            pub yaw: f32,
            /// Horizontal field width in metres, 4..512.
            pub span: f32,
            /// Angle below horizontal in degrees, 30..80. Defaults to steeper at wider spans.
            pub tilt: Option<f32>,
            /// Output [width, height] in pixels, each 64..2048.
            pub size: [u32; 2],
        }
    };
}

camera!(Camera, f32);
camera!(PickCamera, f64);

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

fn validate_size(size: [u32; 2]) -> Result<(), &'static str> {
    if !size.iter().all(|n| (64..=2048).contains(n)) {
        return Err("camera size must be 64..2048 pixels per side");
    }
    Ok(())
}

impl Default for PickCamera {
    fn default() -> Self {
        Camera::default().into()
    }
}

impl From<Camera> for PickCamera {
    fn from(camera: Camera) -> Self {
        Self {
            target: camera.target.map(f64::from),
            target_y: camera.target_y.into(),
            yaw: camera.yaw,
            span: camera.span,
            tilt: camera.tilt,
            size: camera.size,
        }
    }
}

impl PickCamera {
    pub(crate) fn resolve(self) -> Result<Self, &'static str> {
        validate_size(self.size)?;
        self.resolve_view()
    }

    fn resolve_view(mut self) -> Result<Self, &'static str> {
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

    // The camera is resolved before projection or picking. Pixel coordinates
    // start at the top left of the scene texture, excluding any editor panels.
    fn ray(self, pixel: DVec2, [floor, top]: [f32; 2]) -> (Cast, DVec3) {
        // Keep cardinal views parallel to edges, even one ULP from a rim.
        let (sin, cos) = match self.yaw {
            0. | 360. => (0., 1.),
            90. => (1., 0.),
            180. => (0., -1.),
            270. => (-1., 0.),
            yaw => f64::from(yaw).to_radians().sin_cos(),
        };
        let (up, horizontal) = f64::from(self.tilt.unwrap()).to_radians().sin_cos();
        let eye = DVec3::new(sin * horizontal, up, cos * horizontal);
        let right = DVec3::new(cos, 0., -sin);
        let center = DVec3::new(self.target[0], self.target_y, self.target[1]);
        let [width, height] = self.size.map(f64::from);
        let scale = f64::from(self.span) / width;
        let offset = (pixel - DVec2::new(width, height) * 0.5) * scale;
        let point = center + right * offset.x - eye.cross(right) * offset.y;

        // Same orthographic clip slab as projection(), without inverting
        // its rounded GPU matrix.
        let h = height * 0.5 * scale;
        let extent = (f64::from(self.span) * 0.5).hypot(2. * h) + 8.;
        let rise = (center.y - f64::from(floor)).max(f64::from(top) - center.y);
        let depth = ((rise + h * horizontal) / up + 1.).max(extent * 2.);
        // Parameterize by the pixel's point on the target plane, not
        // the far plane. Aiming at a corner now gives t=1 on both slabs:
        // each clip divides (point - start) by that very same difference.
        let start = point + eye * (depth - 0.1);
        let ray = Cast {
            start,
            delta: point - start,
            half: DVec3::ZERO,
            limit: (2. * depth - 0.1) / (depth - 0.1),
        };
        (ray, point)
    }

    pub(crate) fn terrain<'w>(
        self,
        world: &'w crate::World,
        pixel: DVec2,
        cutaway: Option<&str>,
    ) -> (DVec3, Cast, Option<crate::Part>, &'w str) {
        let (ray, aim) = self.ray(pixel, world.height_bounds());
        let hit = world.visible_land_hit(ray, cutaway, Some(aim));
        if let Some((1., _, _)) = hit
            && let Some((point, part, owner)) = world.land_at_aim(ray, aim, cutaway)
        {
            return (point, Cast { limit: 1., ..ray }, part, owner);
        }
        Self::terrain_point(ray, aim, hit)
    }

    fn terrain_point(
        mut ray: Cast,
        aim: DVec3,
        hit: Option<(f64, crate::Part, &str)>,
    ) -> (DVec3, Cast, Option<crate::Part>, &str) {
        if let Some((depth, part, level)) = hit {
            ray.limit = depth;
            // At t = 1 we already know the exact pixel aim. Rebuilding
            // it from the distant start can put it across a closed rim.
            let point = if depth == 1. {
                aim
            } else {
                ray.start + ray.delta * depth
            };
            return (point, ray, Some(part), level);
        }
        let depth = -ray.start.y / ray.delta.y;
        let p = ray.start + ray.delta * depth;
        ray.limit = depth.clamp(0., ray.limit);
        (DVec3::new(p.x, 0., p.z), ray, None, crate::terrain::GROUND)
    }
}

impl Camera {
    pub(crate) fn resolve(self) -> Result<Self, &'static str> {
        validate_size(self.size)?;
        self.resolve_view()
    }

    // The viewer host bounds its viewport. Navigation resolves it here
    // for both drawing and selection; public pick and capture validate size first.
    pub(crate) fn resolve_view(self) -> Result<Self, &'static str> {
        let view = PickCamera::from(self).resolve_view()?;
        Ok(Self {
            yaw: view.yaw,
            tilt: view.tilt,
            ..self
        })
    }

    pub(super) fn center(self) -> Vec3 {
        Vec3::new(self.target[0], self.target_y, self.target[1])
    }

    #[cfg(any(feature = "viewer", test))]
    pub(crate) fn ray(self, pixel: DVec2, bounds: [f32; 2]) -> Cast {
        PickCamera::from(self).ray(pixel, bounds).0
    }

    #[cfg(any(feature = "viewer", test))]
    pub(crate) fn terrain<'w>(
        self,
        world: &'w crate::World,
        pixel: Vec2,
        cutaway: Option<&str>,
    ) -> (Vec3, Cast, Option<crate::Part>, &'w str) {
        let (point, ray, part, owner) =
            PickCamera::from(self).terrain(world, pixel.as_dvec2(), cutaway);
        (point.as_vec3(), ray, part, owner)
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn ground_drag(self, world: &crate::World, pixel: Vec2) -> Vec3 {
        // Explicit levels require dry spans without relief or a terrace.
        // On ground only a bank can intercept the ray before the floor.
        let (ray, aim) = PickCamera::from(self).ray(pixel.as_dvec2(), world.height_bounds());
        PickCamera::terrain_point(ray, aim, world.bank_hit(ray))
            .0
            .as_vec3()
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn plane(self, pixel: Vec2, y: f32) -> Vec2 {
        // Pan and zoom track the displayed f32 transform, not a scene pick.
        let ndc = pixel / Vec2::new(self.size[0] as f32, self.size[1] as f32) * Vec2::new(2., -2.)
            + Vec2::new(-1., 1.);
        let inverse = self.view([y.min(0.), y.max(0.)]).inverse();
        let origin = inverse.transform_point3(ndc.extend(0.));
        let step = inverse.transform_vector3(Vec3::Z);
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
    #[cfg(test)]
    pub(crate) fn traffic_view(
        self,
        floor: f32,
        sun: Option<Vec3>,
    ) -> impl Fn(glam::DVec3) -> bool {
        let view = self.reaching_view(floor, sun);
        move |p| view(p, 0.)
    }

    /// As `traffic_view`, for a walker with something reaching `far` metres
    /// from its centre, such as a towed vehicle.
    pub(crate) fn reaching_view(
        self,
        floor: f32,
        sun: Option<Vec3>,
    ) -> impl Fn(glam::DVec3, f32) -> bool {
        let reach = sun.map_or(0., |sun| {
            debug_assert!(sun.y > 0. && sun.is_finite());
            (sun.length() / sun.y).max(1.4)
        });
        let view = self.view([floor, 0.]);
        let scale = Vec2::new(2. / self.span, 1. / self.half_height());
        move |p, far: f32| {
            let clip = view.transform_point3(p.as_vec3());
            // Traffic only (0.6 × 1.8 m). Larger solo walkers bypass this guard.
            // Even saturated traffic soles reach at most 0.5 m per axis
            // plus (0.069, 0.045) corners, <0.80 m after heading rounding.
            // Y is -0.9 +/- 0.8 m: hypot(0.80, 1.7) < 2, and the head
            // (+0.9) still bounds shadow travel from above.
            let radius = far.max(2.) + reach * (p.y as f32 - floor + 1.);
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

    /// How far west and north (first) and east and south (second) of the
    /// target the ground can appear in this view or cast a shadow into it
    /// under `sun` (horizontal metres per metre of rise), where no plot is
    /// longer than `plot`. Casters stand sunward of their receivers, so
    /// only the sunward sides grow.
    pub(crate) fn region_reach(self, [floor, top]: [f32; 2], plot: f32, sun: Vec3) -> [Vec2; 2] {
        // The target follows the terrain, between floor and 14 m. Bound each
        // horizontal axis at the receiver, then at its highest possible
        // caster. The displacement is linear in receiver height, so check
        // the extremes. Add half the longest plot and its eaves for a plot
        // straddling a region boundary.
        debug_assert!(sun.y > 0. && sun.is_finite());
        let tilt = self.tilt.unwrap().to_radians();
        let footprint = (self.span * 0.5).hypot(self.half_height() / tilt.sin());
        let view = tilt.tan().recip();
        let cast = Vec2::new(sun.x, sun.z) * ((top - floor) / sun.y);
        let straddle = plot * 0.5 + 0.5;
        let side = |c: f32| {
            footprint + ((top - floor) * view).max((14. - floor) * view + c.max(0.)) + straddle
        };
        [
            Vec2::new(side(-cast.x), side(-cast.y)),
            Vec2::new(side(cast.x), side(cast.y)),
        ]
    }

    pub(crate) fn direction(self) -> Vec3 {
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

    pub(crate) fn view(self, bounds: [f32; 2]) -> Mat4 {
        self.projection(
            self.direction(),
            self.span * 0.5,
            self.half_height(),
            bounds,
        )
    }

    /// The sky pass's level square, looking straight down, in coordinates
    /// local to `origin`. It reaches past all the ground this view can
    /// show, its side steps in quarter octaves, and its centre snaps to
    /// whole texels of a `side`-texel map, so the grid stays put on the
    /// ground while the camera pans and only a zoom across a step moves it.
    /// Depth runs down from 20 m above the highest ground.
    pub(super) fn sky(self, [floor, top]: [f32; 2], origin: [f32; 2], side: u32) -> Mat4 {
        let half = 2_f32.powf(((self.extent() * 1.2).log2() * 4.).ceil() / 4.);
        let texel = f64::from(2. * half / side as f32);
        let [x, z] = [0, 1].map(|i| {
            let snapped = (f64::from(self.target[i]) / texel).round() * texel;
            (snapped - f64::from(origin[i])) as f32
        });
        let (high, range) = (top + 20., top + 21. - floor);
        Mat4::from_cols(
            glam::Vec4::new(1. / half, 0., 0., 0.),
            glam::Vec4::new(0., 0., -1. / range, 0.),
            glam::Vec4::new(0., 1. / half, 0., 0.),
            glam::Vec4::new(-x / half, -z / half, high / range, 1.),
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

pub(super) const SUN: Vec3 = super::Light::NOON.direction;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_rays_match_hand_computed_near_and_far() {
        // Half-width 3, half-height 2: extent = 5 + 8, eye 26 m out.
        // (128,48) is one metre right and half a metre up from centre.
        let r = 0.5_f64.sqrt();
        for (yaw, tilt, eye, offset) in [
            (
                0.,
                30.,
                DVec3::new(0., 0.5, 3_f64.sqrt() / 2.),
                DVec3::new(1., 3_f64.sqrt() / 4., -0.25),
            ),
            (
                45.,
                45.,
                DVec3::new(0.5, r, 0.5),
                DVec3::new(r - 0.25, r / 2., -r - 0.25),
            ),
        ] {
            let camera = Camera {
                target: [7., -4.],
                target_y: 1.,
                size: [192, 128],
                span: 6.,
                yaw,
                tilt: Some(tilt),
            };
            let ray = camera.ray(DVec2::new(128., 48.), [0., 4.]);
            let point = DVec3::new(7., 1., -4.) + offset;
            assert!(ray.start.distance(point + eye * 25.9) < 1e-13);
            assert!(ray.delta.distance(-eye * 25.9) < 1e-13);
            assert!((ray.start + ray.delta * ray.limit).distance(point - eye * 26.) < 1e-13);
            assert_eq!(ray.half, DVec3::ZERO);
        }
    }

    fn load_map(input: &str) -> crate::Session {
        let mut s = crate::Session::default();
        s.execute(serde_json::from_str(input).unwrap()).unwrap();
        s
    }

    fn low_pick(
        target: [f64; 2],
        target_y: f64,
        yaw: f32,
        x: f64,
        cutaway: Option<&str>,
    ) -> crate::Command {
        crate::Command::Pick {
            camera: PickCamera {
                target,
                target_y,
                yaw,
                span: 4.,
                tilt: Some(30.),
                size: [64; 2],
            },
            pixel: [x, 32.],
            cutaway: cutaway.map(str::to_owned),
        }
    }

    #[test]
    fn pick_validates_the_full_aim_before_casting() {
        use crate::{Command, Session};
        let mut s = Session::default();
        for line in include_str!("../../scenes/terrace-rim.jsonl").lines() {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        let state = |s: &mut Session| {
            [Command::Inspect {}, Command::Fingerprint {}]
                .map(|cmd| serde_json::to_value(s.execute(cmd).unwrap()).unwrap())
        };
        let before = state(&mut s);
        let camera = PickCamera {
            size: [100; 2],
            ..Default::default()
        };
        let pick = |camera, pixel| Command::Pick {
            camera,
            pixel,
            cutaway: None,
        };
        s.execute(pick(camera, [-0., 99.999999])).unwrap();
        s.execute(pick(camera, [99.999999, -0.])).unwrap();
        for p in [100., f64::NAN, -f64::MIN_POSITIVE] {
            for pixel in [[p, 0.], [0., p]] {
                assert_eq!(
                    s.execute(pick(camera, pixel)).unwrap_err(),
                    "pixel is outside the camera image"
                );
            }
        }
        for invalid in [
            PickCamera {
                target: [10000_f64.next_up(), 0.],
                ..camera
            },
            PickCamera {
                target_y: 16_f64.next_up(),
                ..camera
            },
        ] {
            assert!(s.execute(pick(invalid, [50.; 2])).is_err());
        }
        assert_eq!(state(&mut s), before);
    }

    #[test]
    fn pixel_rays_stop_at_the_deck_until_the_cap_is_lifted() {
        use crate::{Part, Reply};
        let map = include_str!("../../scenes/ridge.jsonl")
            .lines()
            .next()
            .unwrap();
        let mut s = load_map(map);
        // Through the cap at [1,5,-5], then 6.5 m north to the wall at
        // y = 5 - 6.5 / sqrt(3), well below the top of the wall.
        let pick = |cutaway| low_pick([1., -5.], 5., 0., 32., cutaway);
        let Reply::Pick {
            site,
            part,
            ground,
            elevation,
            terrain,
            level,
        } = s.execute(pick(None)).unwrap()
        else {
            panic!()
        };
        assert_eq!((site, part), (None, None));
        assert_eq!((level, terrain), (Some("ridge"), Some(Part::Span)));
        assert_eq!((ground, elevation), ([1., -5.], 5.));

        let Reply::Pick { site, part, .. } = s.execute(pick(Some("ridge"))).unwrap() else {
            panic!()
        };
        assert_eq!((site.as_deref(), part), (Some("north"), Some(Part::Wall)));
    }

    #[test]
    fn pixel_rays_clip_rock_triangles_even_when_the_box_reaches_the_hill() {
        use crate::{Part, Reply};
        let mut s = load_map(
            r#"{"op":"map","plan":{
                "relief":{"seed":73,"peak":12,"half_pass":10},
                "sites":{"rock":{"center":[14,0],"size":[4,4],"prop":"boulder"}}
            }}"#,
        );
        let pick = |yaw| low_pick([15., 0.], 4., yaw, 32., None);
        let Reply::Pick {
            site,
            part,
            ground,
            elevation,
            terrain,
            level,
        } = s.execute(pick(180.)).unwrap()
        else {
            panic!()
        };
        assert_eq!((site, part), (None, None));
        assert_eq!((level, terrain), (None, Some(Part::Relief)));
        // At x=15 the slope rises from 4.380535 at z=0 to 4.400644
        // at z=-1. The ray y=4-z/sqrt(3) meets it near z=-0.683.
        assert_eq!(ground[0], 15.);
        assert!((-0.684..-0.682).contains(&ground[1]));
        assert!((4.394..4.395).contains(&elevation));

        let Reply::Pick { site, part, .. } = s.execute(pick(0.)).unwrap() else {
            panic!()
        };
        assert_eq!((site.as_deref(), part), (Some("rock"), Some(Part::Rock)));
    }

    #[test]
    fn pixel_rays_graze_a_rounded_basin_corner_far_from_the_origin() {
        use crate::{Part, Reply};
        let mut s = load_map(
            r#"{"op":"map","plan":{
                "sites":{"pool":{"center":[8192,0],"size":[3.3,4]}}
            }}"#,
        );
        // The model ends at x ~= 8193.65, but the drawn f32 corner is
        // 8193.650390625. At 16 px/m, one ray just grazes that sliver.
        for (x, expected) in [(58.405, Some("pool")), (58.407, None)] {
            let Reply::Pick { site, part, .. } =
                s.execute(low_pick([8192., 0.], 0., 0., x, None)).unwrap()
            else {
                panic!()
            };
            assert_eq!(site.as_deref(), expected, "pixel {x}");
            assert_eq!(part, expected.map(|_| Part::Basin));
        }
    }

    #[test]
    fn unit_depth_is_not_permission_to_pick_through_a_riser() {
        let map = include_str!("../../scenes/terrace-rim.jsonl")
            .lines()
            .next()
            .unwrap();
        let world = load_map(map).world;
        let pick = |z, y| {
            PickCamera {
                target: [-12., z],
                target_y: y,
                yaw: 0.,
                tilt: Some(30.),
                span: 44.,
                size: [100; 2],
            }
            .terrain(&world, DVec2::splat(50.), None)
        };

        // At the toe the walk surface is the floor. The front of the
        // bottom riser, 10 cm up, is not that floor.
        let (p, ray, part, _) = pick(2., 0.1);
        assert_eq!(ray.limit, 1.);
        assert_eq!(part, Some(crate::Part::Stairs));
        assert_eq!(p, DVec3::new(-12., 0.1, 2.));
        assert_eq!(world.surface([-12., 2.].into()), (0., None));

        // The shelf face at z=-8 would also clip at t=1, behind the stairs.
        let (p, ray, part, _) = pick(-8., 1.);
        assert!(ray.limit < 1.);
        assert_eq!(part, Some(crate::Part::Stairs));
        assert!(p.z > -8. && p.y > 1.);
    }

    #[test]
    fn unit_depth_picks_use_the_closed_footprint_at_the_reported_point() {
        let shelf = include_str!("../../scenes/terrace-rim.jsonl")
            .lines()
            .next()
            .unwrap();
        let grade = include_str!("../../scenes/grade.jsonl")
            .lines()
            .next()
            .unwrap();
        let turned = include_str!("../../scenes/turned-grade.jsonl")
            .lines()
            .next()
            .unwrap();
        let decimal = r#"{"op":"map","plan":{"sites":{},
            "terrace":{"edge_z":-7.9,"stair_x":-12,"steps":20},
            "spans":{"pass":{"center":[0,0.2],"size":[16.2,12],"height":3.6,
            "clear_height":3.25,"opening_width":5,"orientation":"north_south",
            "north_terrace_x":1}}}}"#;
        let top = 20. * 0.18_f64;
        // At half a metre per pixel the camera looks beyond the deck,
        // but the pixel twelve places left aims at the shared rim.
        let camera = PickCamera {
            target: [7., -8.],
            target_y: top,
            yaw: 0.,
            tilt: Some(30.),
            span: 50.,
            size: [100; 2],
        };
        let world = load_map(shelf).world;
        let (p, ray, part, owner) = camera.terrain(&world, DVec2::new(38., 50.), None);
        assert_eq!(ray.limit, 1.);
        assert_eq!(p, DVec3::new(1., top, -8.));
        assert_eq!((owner, part), ("pass", Some(crate::Part::Span)));

        for (scene, axis, centre, height) in [
            (decimal, 1, [1., -7.9_f64], top),
            (shelf, 1, [1., -8.], top),
            (shelf, 1, [-6., -8.], top),
            (shelf, 1, [6., -8.], top),
            (shelf, 1, [9., -8.], top),
            (grade, 0, [-8., 0.], 5.),
            (turned, 1, [0., -8.], 5.),
        ] {
            let world = load_map(scene).world;
            let edge = centre[axis];
            for (at, target_y) in [
                (edge, height),
                (edge.next_down(), height),
                (edge.next_down().next_down(), height),
                (edge.next_up(), height),
                (edge.next_up().next_up(), height),
                (edge, height.next_down()),
                (edge, height.next_up()),
            ] {
                let mut target = centre;
                target[axis] = at;
                for yaw in [0., 22., 45., 90., 135., 180., 225., 249., 270., 300., 315.] {
                    for tilt in [30., 45., 75., 80.] {
                        for span in [4., 44., 204.] {
                            let camera = PickCamera {
                                target,
                                target_y,
                                yaw,
                                tilt: Some(tilt),
                                span,
                                size: [100; 2],
                            };
                            let (p, ray, part, owner) =
                                camera.terrain(&world, DVec2::splat(50.), None);
                            // Beyond the lone edge a later hit may be on a vertical wall.
                            let off_shelf = centre[0] == 9. && at > edge;
                            // Only the lone shelf edge can clip at t=1 with
                            // no candidate footprint containing the pixel aim.
                            if ray.limit == 1. && !off_shelf {
                                assert_eq!([p.x, p.z], target, "{camera:?}");
                            }
                            if ray.limit == 1. || (target_y == height && !off_shelf) {
                                let surface = world.surface_at([p.x, p.z].into(), None).unwrap();
                                assert_eq!(
                                    (owner, part),
                                    (surface.level, surface.part),
                                    "{camera:?}: {p}"
                                );
                            }
                            if target_y == height && at == edge {
                                assert_eq!(
                                    p,
                                    DVec3::new(target[0], height, target[1]),
                                    "{camera:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn pixel_rays_respect_closed_edges_at_adjacent_floats() {
        use crate::{Command, Part, Reply};
        const GRADE: &str = include_str!("../../scenes/grade.jsonl");
        const TURNED: &str = include_str!("../../scenes/turned-grade.jsonl");
        const SHELF: &str = include_str!("../../scenes/terrace-rim.jsonl");
        const CROSSING: &str = include_str!("../../scenes/crossing.jsonl");
        let deck = ("pass", Some(Part::Span));
        let shelf = ("ground", Some(Part::Terrace));
        let lone_edge = [shelf, shelf, ("ground", None)];
        for (scene, axis, target, height, owners) in [
            (GRADE, 0, [-8., 0.], 5., [shelf, deck, deck]),
            (TURNED, 1, [0., -8.], 5., [shelf, deck, deck]),
            (SHELF, 1, [9., -8.], 20. * 0.18, lone_edge),
            (SHELF, 1, [1., -8.], 20. * 0.18, [shelf, deck, deck]),
            (CROSSING, 1, [9., -3.], 16. * 0.18, lone_edge),
        ] {
            let mut session = load_map(scene.lines().next().unwrap());
            // Screen right is -X or -Z. Scale both neighbours of the centre
            // pixel to the adjacent f64s at the edge: 48/16 = 3, 32/4 = 8.
            let (size, span) = if scene == CROSSING {
                (96, 6.)
            } else {
                (64, 16.)
            };
            let camera = Camera {
                target,
                target_y: height as f32,
                size: [size; 2],
                span,
                yaw: if axis == 0 { 180. } else { 90. },
                tilt: Some(75.),
            };
            let center = f64::from(size) / 2.;
            let aim = target[axis];
            let edge = f64::from(aim);
            let samples = [
                (center.next_up(), edge.next_down(), aim.next_down()),
                (center, edge, aim),
                (center.next_down(), edge.next_up(), aim.next_up()),
            ];
            for ((owner, part), (p, coord, input)) in owners.into_iter().zip(samples) {
                // With no spans the surface is still ground, but hits omit the level.
                let tag = (scene != CROSSING).then_some(owner);
                let mut shifted = camera;
                shifted.target[axis] = input;
                for (cam, x, at) in [(camera, p, coord), (shifted, center, f64::from(input))] {
                    let reply = session
                        .execute(Command::Pick {
                            camera: cam.into(),
                            pixel: [x, center],
                            cutaway: None,
                        })
                        .unwrap();
                    let Reply::Pick {
                        ground,
                        elevation,
                        terrain,
                        level,
                        ..
                    } = reply
                    else {
                        panic!()
                    };
                    assert_eq!((level, terrain), (tag, part), "{cam:?} at {at}");
                    assert_eq!(ground[axis], at);
                    let y = if part.is_some() { height } else { 0. };
                    assert!((elevation - y).abs() < 1e-12);

                    let world = &session.world;
                    let ray = cam.ray(DVec2::new(x, center), world.height_bounds());
                    let hit = world.sweep_cast(ray);
                    let point = hit.as_ref().map_or_else(
                        || ray.start - ray.delta * (ray.start.y / ray.delta.y),
                        |(_, hit)| hit.position,
                    );
                    let pos = DVec2::new(point.x, point.z);
                    assert_eq!(pos[axis], at);
                    let support = world.surface_at(pos, None).unwrap();
                    assert_eq!((support.level, support.part), (owner, part));
                    assert_eq!(support.elevation, y);
                    assert!((support.elevation - point.y).abs() < 1e-12);
                    let cover = world.shelter([point.x, 1., point.z], [0.; 2]).unwrap();
                    for probe in [hit.map(|(_, h)| h), cover] {
                        assert_eq!(
                            probe.as_ref().map(|h| (h.level.as_deref(), h.part)),
                            part.map(|kind| (tag, kind))
                        );
                    }
                }
            }
        }
    }

    #[cfg(feature = "viewer")]
    #[test]
    fn survey_prefetch_covers_receivers_and_casters_in_two_rings() {
        // Any package: its longest plot is at most the baked limit.
        let plot = crate::MAX_BAKED_PARCEL as f32;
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
                    let [lo, hi] = camera.region_reach([floor, 32.], plot, SUN);
                    assert!(lo.max(hi).max_element() <= 95.);
                    if floor == 0. {
                        assert!(lo.max(hi).max_element() + 8. < 96.);
                    }
                    // A low evening sun grows only the sunward (west, south) sides.
                    let dusk = Vec3::new(-3.693186, 1., 0.537191);
                    for sun in [SUN, dusk] {
                        let [lo, hi] = camera.region_reach([floor, 32.], plot, sun);
                        for x in [0., size[0] as f32] {
                            for y in [0., size[1] as f32] {
                                for h in [floor, 14., 32.] {
                                    let p = camera.plane(Vec2::new(x, y), h);
                                    let caster = p + Vec2::new(sun.x, sun.z) * ((32. - h) / sun.y);
                                    // Half a plot straddling the region edge.
                                    let half = plot * 0.5;
                                    for q in [p, caster] {
                                        assert!(
                                            (-q + half).cmplt(lo).all()
                                                && (q + half).cmplt(hi).all()
                                        );
                                    }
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
                let direction = crate::Environment::new(minute).unwrap().light().direction;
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
