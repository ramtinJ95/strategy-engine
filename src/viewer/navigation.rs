use super::hud::{Binding, ORBIT, PAN};
use crate::Camera;
use eframe::egui;
use glam::Vec2;

/// Keep an unwrapped heading so a smooth orbit across north is a short turn.
/// The camera given to the renderer is resolved only after interpolation.
#[derive(Default)]
pub(super) struct Navigation {
    current: Camera,
    goal: Camera,
    zoom_anchor: Option<(Vec2, f32)>,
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
        self.current.resolve_view().expect("bounded editor camera")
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
        self.goal.span = (self.goal.span * factor).clamp(4., 512.);
        self.zoom_anchor = Some((pixel, elevation));
    }

    fn advance(&mut self, dt: f32) -> bool {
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
        self.current.span = follow(self.current.span, self.goal.span);
        self.current.target_y = follow(self.current.target_y, self.goal.target_y);
        if let Some((pixel, y)) = self.zoom_anchor {
            // Correct for both the changing span and the automatic tilt.
            let delta = old.plane(pixel, y) - self.camera().plane(pixel, y);
            self.pan(delta);
            self.current.target = (Vec2::from(self.current.target) + delta)
                .clamp(Vec2::splat(-10_000.), Vec2::splat(10_000.))
                .into();
            if self.current.span == self.goal.span {
                self.zoom_anchor = None;
            }
        }
        for i in 0..2 {
            self.current.target[i] = follow(self.current.target[i], self.goal.target[i]);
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
        if self.advance(dt) || active {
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
            tilt: Some(crate::regions::SURVEY_TILT),
            ..Camera::default()
        };
        // A bank street runs inland end first. Look up it from the water
        // and keep the waterfront in frame as more plots grow inland.
        if settlement
            && let Some(road) = live.roads.lines.get(crate::generate::PASS)
            && let [a, b] = &road[..]
        {
            let along = (*b - *a).as_vec2().normalize();
            // The full-width view between the strips is wider than tall.
            // Keep both rows and the river end clear of the dock; leave
            // room above the street for pitched roofs.
            camera.span = (a.distance(*b) as f32 + 16.).clamp(30., crate::regions::SURVEY_MAX_SPAN);
            // A deck continues the street out onto the water. Frame its
            // near landing as well as the approach through the gate.
            let centre = if live.roads.lines.values().any(crate::Road::decked) {
                b.as_vec2() - along * (camera.span * 0.15)
            } else {
                a.midpoint(*b).as_vec2()
            };
            camera.target = (centre + along.perp() * 2.).to_array();
            camera.yaw = along.x.atan2(along.y).to_degrees() + 67.5;
        }
        Self {
            current: camera,
            goal: camera,
            zoom_anchor: None,
        }
    }

    pub fn jump(&mut self, target: [f32; 2]) {
        self.focus(target, 0.);
        self.current.target = target;
    }

    pub fn survey_input(&mut self, response: &egui::Response, side: i32) -> bool {
        let [w, h] = self.current.size.map(|n| n as f32);
        let scale = Vec2::new(w / response.rect.width(), h / response.rect.height());
        let (dt, zoom, active) = self.controls(response, scale);
        let limit = crate::regions::SURVEY_MAX_SPAN * (w / h).min(1.);
        if response.hovered() {
            self.goal.span *= zoom;
        }
        self.current.span = self.current.span.min(limit);
        self.goal.span = self.goal.span.clamp(4., limit);
        for x in &mut self.goal.target {
            *x = x.clamp(-0.5 * side as f32, 0.5 * side as f32);
        }
        self.advance(dt) || active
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
            rig.advance(1. / 60.);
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
                rig.advance(1. / fps as f32);
            }
            let t = 1. - (-1.4f32).exp();
            assert!((rig.current.yaw - (-22. + 60. * t)).abs() < 0.001);
            assert!((rig.current.target[0] - 10. * t).abs() < 0.001);
        }
    }
}
