//! Where the world falls on the viewport, and points along drawn lines.
use super::{Camera, Rect, egui};
use glam::{DVec2, DVec3, Vec3};

/// Places world points on the viewport rectangle that shows a camera's
/// picture. Every overlay drawn over the scene projects through it.
#[derive(Clone, Copy)]
pub(super) struct ViewportProjector {
    camera: Camera,
    rect: Rect,
    scale: egui::Vec2,
}

impl ViewportProjector {
    pub fn new(camera: Camera, rect: Rect) -> Self {
        let scale = rect.size() / egui::vec2(camera.size[0] as f32, camera.size[1] as f32);
        Self {
            camera,
            rect,
            scale,
        }
    }

    pub fn at(&self, point: Vec3) -> egui::Pos2 {
        let p = self.camera.project(point);
        self.rect.min + egui::vec2(p.x, p.y) * self.scale
    }

    pub fn at_d(&self, point: DVec3) -> egui::Pos2 {
        self.at(point.as_vec3())
    }

    /// A point of the plan at a height.
    pub fn ground(&self, at: DVec2, y: f32) -> egui::Pos2 {
        self.at(Vec3::new(at.x as f32, y, at.y as f32))
    }
}

/// The point a fraction `t` of the way along a profile, by ground distance.
/// It has a height only where both ends of its piece have one.
pub(super) fn along(profile: &[(DVec2, Option<f64>)], t: f64) -> Option<(DVec2, Option<f64>)> {
    let total: f64 = profile.windows(2).map(|w| w[0].0.distance(w[1].0)).sum();
    let mut left = total * t;
    for w in profile.windows(2) {
        let ((a, ya), (b, yb)) = (w[0], w[1]);
        let step = a.distance(b);
        if left <= step && step > 0. {
            let f = left / step;
            return Some((a.lerp(b, f), ya.zip(yb).map(|(ya, yb)| ya + (yb - ya) * f)));
        }
        left -= step;
    }
    profile.last().copied()
}
