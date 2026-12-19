use crate::Camera;
use eframe::egui::{self, Key};
use glam::Vec2;

/// Keep an unwrapped heading so a smooth orbit across north is a short turn.
/// The camera given to the renderer is resolved only after interpolation.
#[derive(Default)]
pub(super) struct Navigation {
    current: Camera,
    goal: Camera,
    zoom_anchor: Option<Vec2>,
}

impl Navigation {
    pub fn camera(&self) -> Camera {
        self.current.resolve().expect("bounded editor camera")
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

    pub fn focus(&mut self, target: [f32; 2]) {
        self.goal.target = target;
        self.zoom_anchor = None;
    }

    pub fn frame_room(&mut self, target: [f32; 2], diagonal: f32) {
        self.focus(target);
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

    fn zoom(&mut self, pixel: Vec2, factor: f32) {
        self.goal.span = (self.goal.span * factor).clamp(4., 512.);
        self.zoom_anchor = Some(pixel);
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
        if let Some(pixel) = self.zoom_anchor {
            // Correct for both the changing span and the automatic tilt.
            let delta = old.ground(pixel) - self.camera().ground(pixel);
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
            || self.current.span != self.goal.span
            || self.current.yaw != self.goal.yaw
    }

    pub fn input(&mut self, response: &egui::Response, pixel: Option<Vec2>, scale: Vec2) {
        let camera = self.camera();
        let (dt, pan, turn, zoom) = response.ctx.input(|input| {
            let axis = |a, b| input.key_down(a) as i32 as f32 - input.key_down(b) as i32 as f32;
            (
                input.stable_dt.min(0.06),
                Vec2::new(axis(Key::D, Key::A), axis(Key::S, Key::W)).normalize_or_zero(),
                axis(Key::E, Key::Q),
                (-input.smooth_scroll_delta().y * 0.003).exp() / input.zoom_delta(),
            )
        });
        let delta = response.drag_delta();
        let mut shift = pan * camera.size[0] as f32 * dt * 0.6;
        if response.dragged_by(egui::PointerButton::Secondary) {
            shift -= Vec2::new(delta.x, delta.y) * scale;
        }
        if shift != Vec2::ZERO {
            self.pan(camera.ground(shift) - camera.ground(Vec2::ZERO));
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
        if let Some(pixel) = pixel
            && response.hovered()
            && zoom != 1.
        {
            self.zoom(pixel, zoom);
        }
        if self.advance(dt) || pan != Vec2::ZERO || turn != 0. {
            response.ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_anchor_survives_zoom_and_auto_tilt() {
        let mut rig = Navigation::default();
        let pixel = Vec2::new(740., 125.);
        let fixed = rig.camera().ground(pixel);
        rig.zoom(pixel, 0.4);
        for _ in 0..90 {
            rig.advance(1. / 60.);
            assert!(rig.camera().ground(pixel).distance(fixed) < 0.002);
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
