use super::hud::{Binding, ORBIT, PAN};
use crate::{
    Camera,
    regions::{Cache, SURVEY_NEAR_SPAN, SURVEY_TILT},
};
use eframe::egui;
use glam::Vec2;

/// Tilt of the streamed camera once a view spans the whole land.
const FAR_TILT: f32 = 74.;
/// The widest view a camera takes.
const MAX_SPAN: f32 = 512.;
/// The widest land the streamed camera pulls back over. Larger packages
/// keep the near limit, which bounds the regions they hold.
const WHOLE_SIDE: i32 = 384;

/// A steady tilt near the ground, then steeper as the view widens, so the
/// far view reads like a map.
fn survey_tilt(span: f32, side: i32) -> f32 {
    let far = (span / SURVEY_NEAR_SPAN).ln() / (side as f32 / SURVEY_NEAR_SPAN).ln();
    let t = far.clamp(0., 1.);
    SURVEY_TILT + (FAR_TILT - SURVEY_TILT) * t * t * (3. - 2. * t)
}

/// The span that shows `size` metres of ground from any height the far
/// tilt reaches, at this heading and window shape.
fn fit_span(size: Vec2, yaw: f32, [w, h]: [u32; 2]) -> f32 {
    let (sin, cos) = yaw.to_radians().sin_cos();
    let (sin, cos) = (sin.abs(), cos.abs());
    let wide = cos * size.x + sin * size.y;
    let deep = sin * size.x + cos * size.y;
    wide.max(deep * FAR_TILT.to_radians().sin() * w as f32 / h as f32)
}

/// Keep an unwrapped heading so a smooth orbit across north is a short turn.
/// The camera given to the renderer is resolved only after interpolation.
#[derive(Default)]
pub(super) struct Navigation {
    current: Camera,
    goal: Camera,
    zoom_anchor: Option<(Vec2, f32)>,
    /// Side of the streamed land, whose camera tilts with its span.
    land: Option<i32>,
    /// The ground a streamed view of the present span may centre on.
    reach: Option<[Vec2; 2]>,
    wheel: Wheel,
}

/// Who a turn of the wheel belongs to: whatever it began over, until it
/// stops. What is left of one never spills into the scene.
#[derive(Default)]
struct Wheel {
    turning: bool,
    ours: bool,
}

impl Navigation {
    pub fn for_world(world: &crate::World) -> Self {
        let mut nav = Self::default();
        if world.relief.is_some() {
            nav.goal.span = 87.;
            nav.goal.target_y = 4.;
            nav.goal.tilt = Some(42.);
            if let Some(h) = world.hydrology {
                nav.goal.target = h.spillway.at.map(|v| v as f32);
                nav.goal.target_y = world.surface(h.spillway.at.map(f64::from).into()).0 as f32;
                nav.goal.span = 58.;
                nav.goal.tilt = Some(56.);
            }
            nav.current = nav.goal;
        }
        nav
    }

    pub fn camera(&self) -> Camera {
        self.resolved(self.current)
    }

    /// Where the camera is going.
    pub fn goal(&self) -> Camera {
        self.resolved(self.goal)
    }

    fn resolved(&self, mut camera: Camera) -> Camera {
        if let Some(side) = self.land {
            camera.tilt = Some(survey_tilt(camera.span, side));
        }
        camera.resolve_view().expect("bounded editor camera")
    }

    pub fn resize(&mut self, size: [u32; 2]) {
        self.current.size = size;
        self.goal.size = size;
    }

    pub fn home(&mut self) {
        self.current.tilt = None;
        self.goal = Camera {
            size: self.current.size,
            ..Camera::default()
        };
        self.goal.yaw += ((self.current.yaw - self.goal.yaw) / 360.).round() * 360.;
        self.zoom_anchor = None;
    }

    pub fn stop(&mut self) {
        self.goal = self.current;
        self.zoom_anchor = None;
    }

    pub fn frame_terrain(&mut self, side: u16) {
        self.home();
        self.goal.yaw = (self.current.yaw / 360.).round() * 360.;
        let [w, h] = self.current.size;
        self.current.tilt = Some(46.);
        self.goal.tilt = self.current.tilt;
        self.goal.target_y = 3.;
        let width = (84. * w as f32 / h as f32).max(106.);
        self.goal.span = (width * f32::from(side) / 96.).min(512.);
    }

    pub fn frame_sites(&mut self, world: &crate::World) {
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = -min;
        for site in world.sites.values() {
            let margin = site.size.as_vec2() * 0.5;
            min = min.min(site.center.as_vec2() - margin);
            max = max.max(site.center.as_vec2() + margin);
        }
        if world.sites.is_empty() {
            return;
        }
        self.home();
        self.focus(
            ((min + max) * 0.5)
                .clamp(Vec2::splat(-10_000.), Vec2::splat(10_000.))
                .into(),
            0.,
        );
        let size = max - min + Vec2::splat(12.);
        let [w, h] = self.current.size;
        let span = |x: f32, z: f32| x.max(z * w as f32 / h as f32);
        let (width, yaw) = if span(size.x, size.y) < span(size.y, size.x) {
            (span(size.x, size.y), 0.)
        } else {
            (span(size.y, size.x), 90.)
        };
        self.goal.yaw = yaw + ((self.current.yaw - yaw) / 360.).round() * 360.;
        self.goal.span = width.clamp(4., 512.);
    }

    pub fn focus(&mut self, target: [f32; 2], elevation: f32) {
        self.goal.target = target;
        self.goal.target_y = elevation;
        self.zoom_anchor = None;
    }

    pub fn frame_room(&mut self, target: [f32; 2], elevation: f32, diagonal: f32) {
        self.focus(target, elevation);
        self.current.tilt = Some(74.);
        self.goal.tilt = self.current.tilt;
        let [w, h] = self.current.size;
        // A 6 m wall projects up to 1.66 m above its footprint at this tilt.
        self.goal.span = ((diagonal + 3.75) * (w as f32 / h as f32).max(1.)).clamp(4., 512.);
    }

    fn pan(&mut self, delta: Vec2) {
        let target = Vec2::from(self.goal.target) + delta;
        self.goal.target = target
            .clamp(Vec2::splat(-10_000.), Vec2::splat(10_000.))
            .into();
    }

    fn zoom(&mut self, pixel: Vec2, elevation: f32, factor: f32) {
        self.goal.span = (self.goal.span * factor).clamp(4., MAX_SPAN);
        self.zoom_anchor = Some((pixel, elevation));
    }

    /// `rest` gives the ground a streamed view centres on, and `widen` lets
    /// it pull back further.
    fn advance(&mut self, dt: f32, rest: &dyn Fn([f32; 2]) -> Option<f32>, widen: bool) -> bool {
        let t = 1. - (-14. * dt).exp();
        let follow = |x: f32, y: f32| {
            let next = x + (y - x) * t;
            if (x - y).abs() < 0.001 || (next == x && t > 0.) {
                y
            } else {
                next
            }
        };
        let old = self.camera();
        self.current.yaw = follow(self.current.yaw, self.goal.yaw);
        if widen || self.goal.span < self.current.span {
            self.current.span = follow(self.current.span, self.goal.span);
        }
        self.current.target_y = follow(self.current.target_y, self.goal.target_y);
        if let Some((pixel, y)) = self.zoom_anchor {
            // Correct for both the changing span and the automatic tilt.
            let seen = |mut camera: Camera| {
                camera.target_y = rest(camera.target).unwrap_or(camera.target_y);
                camera.plane(pixel, y)
            };
            let fixed = seen(old);
            // Moving the centre changes the ground it rests on, so close in
            // on the point under the pointer.
            for _ in 0..3 {
                let delta = fixed - seen(self.camera());
                self.pan(delta);
                self.current.target = (Vec2::from(self.current.target) + delta)
                    .clamp(Vec2::splat(-10_000.), Vec2::splat(10_000.))
                    .into();
            }
            if self.current.span == self.goal.span {
                self.zoom_anchor = None;
            }
        }
        for i in 0..2 {
            self.current.target[i] = follow(self.current.target[i], self.goal.target[i]);
        }
        // Off the land there is nothing to load or rest on. At its edge the
        // point under the pointer gives way.
        if let Some(side) = self.land {
            let edge = Vec2::splat(0.5 * side as f32);
            for camera in [&mut self.current, &mut self.goal] {
                camera.target = Vec2::from(camera.target).clamp(-edge, edge).into();
            }
        }
        self.current.target != self.goal.target
            || self.current.target_y != self.goal.target_y
            || self.current.span != self.goal.span
            || self.current.yaw != self.goal.yaw
    }

    pub fn input(
        &mut self,
        response: &egui::Response,
        pixel: Option<Vec2>,
        scale: Vec2,
        world: &crate::World,
        cutaway: Option<&str>,
    ) {
        let camera = self.camera();
        let (dt, zoom, active) = self.controls(response, scale);
        if let Some(pixel) = pixel
            && response.hovered()
            && zoom != 1.
        {
            let (anchor, _, _, _) = camera.terrain(world, pixel, cutaway);
            self.zoom(pixel, anchor.y, zoom);
        }
        if self.advance(dt, &|_| None, true) || active {
            response.ctx.request_repaint();
        }
    }

    fn controls(&mut self, response: &egui::Response, scale: Vec2) -> (f32, f32, bool) {
        let camera = self.camera();
        let (dt, pan, turn, zoom) = response.ctx.input(|input| {
            let axis =
                |a: Binding, b: Binding| a.held(input) as i32 as f32 - b.held(input) as i32 as f32;
            let [up, left, down, right] = PAN;
            (
                input.stable_dt.min(0.06),
                Vec2::new(axis(right, left), axis(down, up)).normalize_or_zero(),
                axis(ORBIT[1], ORBIT[0]),
                (-input.smooth_scroll_delta().y * 0.003).exp() / input.zoom_delta(),
            )
        });
        let delta = response.drag_delta();
        let mut shift = pan * camera.size[0] as f32 * dt * 0.6;
        if response.dragged_by(egui::PointerButton::Secondary) {
            shift -= Vec2::new(delta.x, delta.y) * scale;
        }
        if shift != Vec2::ZERO {
            self.pan(camera.plane(shift, 0.) - camera.plane(Vec2::ZERO, 0.));
        }
        let orbit = turn * 95. * dt
            + if response.dragged_by(egui::PointerButton::Middle) {
                delta.x * 0.35
            } else {
                0.
            };
        if orbit != 0. {
            self.goal.yaw += orbit;
            self.zoom_anchor = None;
        }
        (dt, zoom, pan != Vec2::ZERO || turn != 0.)
    }

    pub fn survey(live: &crate::regions::view::Live, settlement: bool) -> Self {
        let mut camera = Camera {
            span: if settlement { 30. } else { 54. },
            tilt: Some(SURVEY_TILT),
            ..Camera::default()
        };
        // A bank street runs inland end first. Look up it from the water
        // and keep the waterfront in frame as more plots grow inland.
        if settlement
            && let Some(road) = live.roads.lines.get(crate::generate::PASS)
            && let [a, b] = &road[..]
        {
            let b = live
                .roads
                .lines
                .get(crate::generate::RAMP)
                .and_then(|r| r.first())
                .unwrap_or(b);
            let along = (*b - *a).as_vec2().normalize();
            // The full-width view between the strips is wider than tall.
            // Keep both rows and the river end clear of the dock; leave
            // room above the street for pitched roofs.
            camera.span = (a.distance(*b) as f32 + 16.).clamp(30., SURVEY_NEAR_SPAN);
            camera.target = (a.midpoint(*b).as_vec2() + along.perp() * 2.).to_array();
            camera.yaw = along.x.atan2(along.y).to_degrees() + 67.5;
        }
        Self {
            current: camera,
            goal: camera,
            zoom_anchor: None,
            land: Some(live.cache.side()),
            reach: None,
            wheel: Wheel::default(),
        }
    }

    /// Ignore the rest of a wheel turn that began before a click.
    pub fn drop_wheel(&mut self) {
        self.wheel.ours = false;
    }

    /// Give up a pose that cannot be shown for the one on screen.
    pub fn restore(&mut self, shown: Camera) {
        let target_y = self.goal.target_y;
        self.current = Camera { target_y, ..shown };
        self.goal = self.current;
        self.zoom_anchor = None;
    }

    /// Go to another pose. Glide there when either view shows the other's
    /// centre; cut to it otherwise, as nothing in between is loaded.
    pub fn travel(&mut self, to: Camera) {
        self.drop_wheel();
        let size = self.current.size;
        self.goal = Camera { size, ..to };
        // Turn the short way, and end on the exact heading asked for.
        let turn = (self.current.yaw - self.goal.yaw + 180.).rem_euclid(360.) - 180.;
        self.current.yaw = self.goal.yaw + turn;
        let apart = Vec2::from(self.current.target).distance(self.goal.target.into());
        if apart > 0.5 * self.current.span.max(self.goal.span) {
            self.current = self.goal;
        }
        self.zoom_anchor = None;
    }

    /// Travel to a point at a span, keeping the heading.
    pub fn visit(&mut self, target: [f32; 2], span: f32) {
        self.travel(Camera {
            target,
            span,
            ..self.goal
        });
    }

    /// Travel out until this rectangle of ground is in view.
    pub fn frame(&mut self, [min, max]: [Vec2; 2]) {
        let span = fit_span(max - min, self.goal.yaw, self.current.size) * 1.12;
        self.visit(((min + max) * 0.5).into(), span.clamp(30., MAX_SPAN));
    }

    /// Cut to a point, or as near it as a view this wide may centre.
    pub fn jump(&mut self, target: [f32; 2]) {
        let at = Vec2::from(target);
        let at = self.reach.map_or(at, |[min, max]| at.clamp(min, max));
        self.focus(at.into(), 0.);
        self.current.target = self.goal.target;
    }

    /// `shown` is the picture on screen, which a zoom holds still under the
    /// pointer. Until the ground of this view is loaded it widens no more.
    pub fn survey_input(
        &mut self,
        response: &egui::Response,
        cache: &Cache,
        shown: Option<Camera>,
        covered: bool,
        middle: Vec2,
    ) -> bool {
        let [w, h] = self.current.size.map(|n| n as f32);
        let scale = Vec2::new(w / response.rect.width(), h / response.rect.height());
        let (dt, zoom, active) = self.controls(response, scale);
        let turning = response.ctx.input(egui::InputState::is_scrolling);
        if turning && !self.wheel.turning {
            self.wheel.ours = response.hovered();
        }
        self.wheel.turning = turning;
        let zoom = if turning && !self.wheel.ours {
            1.
        } else {
            zoom
        };
        // Keep both axes of a near view within 72 m, even in a tall window.
        let near = SURVEY_NEAR_SPAN * (w / h).min(1.);
        let side = cache.side();
        let whole = if side <= WHOLE_SIDE {
            fit_span(Vec2::splat(side as f32), self.goal.yaw, self.current.size)
        } else {
            near
        };
        let limit = whole.min(MAX_SPAN);
        if zoom != 1.
            && response.hovered()
            && let (Some(at), Some(shown)) = (response.hover_pos(), shown)
        {
            let at = at - response.rect.min;
            let pixel = Vec2::new(at.x, at.y) * scale;
            let ground = cache.ground_pick(shown, pixel.as_dvec2());
            self.zoom(pixel, ground.map_or(shown.target_y, |p| p.y as f32), zoom);
        }
        self.current.span = self.current.span.min(limit);
        self.goal.span = self.goal.span.clamp(4., limit);
        // The wider the view, the closer it stays to the valley's middle,
        // so pulling back ends on the valley and not beside it.
        let room = if whole > near {
            ((whole - self.goal.span) / (whole - near)).clamp(0., 1.)
        } else {
            1.
        };
        let reach = 0.5 * side as f32 * room;
        let middle = middle * (1. - room);
        let [min, max] = [middle - reach, middle + reach];
        self.reach = Some([min, max]);
        self.goal.target = Vec2::from(self.goal.target).clamp(min, max).into();
        let rest = |at: [f32; 2]| cache.rest(glam::Vec2::from(at).as_dvec2());
        self.advance(dt, &rest, covered) || active
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_anchor_survives_zoom_and_auto_tilt() {
        let mut rig = Navigation::default();
        let pixel = Vec2::new(740., 125.);
        let fixed = rig.camera().plane(pixel, 2.88);
        rig.zoom(pixel, 2.88, 0.4);
        for _ in 0..90 {
            rig.advance(1. / 60., &|_| None, true);
            assert!(rig.camera().plane(pixel, 2.88).distance(fixed) < 0.002);
        }
        assert_eq!(rig.camera().span, 44. * 0.4);
    }

    #[test]
    fn damping_does_not_depend_on_frame_rate() {
        for fps in [30, 60, 120] {
            let mut rig = Navigation::default();
            rig.goal.yaw = 38.;
            rig.pan(Vec2::new(10., 0.));
            for _ in 0..fps / 10 {
                rig.advance(1. / fps as f32, &|_| None, true);
            }
            let t = 1. - (-1.4f32).exp();
            assert!((rig.current.yaw - (-22. + 60. * t)).abs() < 0.001);
            assert!((rig.current.target[0] - 10. * t).abs() < 0.001);
        }
    }
}
