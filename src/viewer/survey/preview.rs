//! Project the worker's fitted plot, not a second placement solver.
use super::{Camera, GOLD, INK, Rect, egui};
use crate::regions::SitePreview;
use egui::{Color32, Painter, Pos2, Shape, Stroke};
use glam::{DVec2, Vec3Swizzles};

const CLEAR: Color32 = Color32::from_rgb(116, 255, 215);
const BLOCKED: Color32 = Color32::from_rgb(255, 102, 79);

pub(super) fn ghost(p: &Painter, rect: Rect, camera: Camera, preview: &SitePreview) {
    let (Some(site), Some([min, max])) = (&preview.plan, preview.reserved) else {
        return;
    };
    let tint = if preview.refusal.is_some() {
        BLOCKED
    } else {
        CLEAR
    };
    let project = |at: DVec2, y: f32| {
        let v = camera.project(glam::vec3(at.x as f32, y, at.y as f32));
        rect.min
            + egui::vec2(
                v.x * rect.width() / camera.size[0] as f32,
                v.y * rect.height() / camera.size[1] as f32,
            )
    };
    let ground = |at| project(at, 0.);
    let corners = |lo: DVec2, hi: DVec2| [lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)];
    let polygon = |points: Vec<Pos2>, color: Color32, alpha: u8| {
        p.add(Shape::convex_polygon(
            points,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha),
            Stroke::new(1.6, color),
        ));
    };
    // Outer clearance ring, then the actual canopy or wheel reservation.
    polygon(corners(min, max).map(ground).to_vec(), tint, 30);
    let walls = site.parcel(0.);
    let fitted = site.padded(0.);
    if fitted != walls {
        let mut a = fitted.min;
        let mut b = fitted.max;
        for i in 0..2 {
            if fitted.min[i] < walls.min[i] {
                b[i] = walls.min[i];
            }
            if fitted.max[i] > walls.max[i] {
                a[i] = walls.max[i];
            }
        }
        polygon(corners(a, b).map(ground).to_vec(), GOLD, 122);
    }
    let base = corners(walls.min, walls.max);
    let eaves = site.wall_height.unwrap_or(3.);
    let top = base.map(|at| project(at, eaves));
    for i in 0..4 {
        let j = (i + 1) % 4;
        polygon(
            vec![ground(base[i]), ground(base[j]), top[j], top[i]],
            tint,
            40,
        );
    }
    let ridge = project(site.center, eaves + site.rise());
    for i in 0..4 {
        polygon(vec![top[i], top[(i + 1) % 4], ridge], tint, 78);
    }
    let Some((door, outside)) = site.entrance() else {
        return;
    };
    // Show the actual 0.8 m sweep in plan view underneath the centreline.
    if let Some(loaded) = &preview.loaded {
        let width = loaded.size.x as f32 * rect.width() / camera.span;
        for pair in loaded.points.windows(2) {
            let line = [ground(pair[0].xz()), ground(pair[1].xz())];
            p.line_segment(line, Stroke::new(width, INK.gamma_multiply(0.65)));
        }
        if let crate::MotionStatus::Blocked { hit } = &loaded.status {
            p.circle_stroke(ground(hit.position.xz()), 8., Stroke::new(3., BLOCKED));
        }
    }
    for pair in preview.path.windows(2) {
        p.line_segment([ground(pair[0]), ground(pair[1])], Stroke::new(3., GOLD));
    }
    if let Some(&landing) = preview.path.last() {
        p.circle_filled(ground(landing), 5., GOLD);
        p.circle_stroke(ground(landing), 5., Stroke::new(1.5, INK));
    }
    let arrow = ground(door) - ground(outside);
    p.arrow(ground(outside), arrow, Stroke::new(3., tint));
    p.circle_filled(ground(door), 4., tint);
}
