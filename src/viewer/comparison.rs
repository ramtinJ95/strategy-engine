//! A pinned trip keeps its original body and speed even when selection,
//! the layout or the active playback changes. Never edit the live trial.
use super::{Editor, GOLD, INK};
use crate::{Motion, MotionStatus, Route, TICK_HZ, World};
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke};
use glam::Vec3;
use serde::Serialize;

pub(super) const CLEAR: Color32 = Color32::from_rgb(89, 234, 224);
const STOP: Color32 = Color32::from_rgb(255, 121, 97);

#[derive(Serialize)]
#[serde(untagged)]
enum Outcome {
    Trip(Box<Motion>),
    Unavailable { error: String },
}

#[derive(Serialize)]
pub(super) struct Comparison {
    baseline: Motion,
    current: Outcome,
}

fn predict(world: &World, source: &Motion) -> Result<Motion, String> {
    let [from, to] = source.between.clone().expect("only pin between buildings");
    Motion::forecast(
        world,
        Route::Between { from, to },
        source.speed,
        source.size.x,
        source.size.y,
    )
}

pub(super) fn draw_route(
    painter: &Painter,
    project: &impl Fn(Vec3) -> Pos2,
    trip: &Motion,
    width: f32,
    color: Color32,
) {
    // Draw at the feet rather than the centre of the body.
    let drop = Vec3::Y * (trip.size.y * 0.5 + crate::geometry::BODY_CLEARANCE) as f32;
    let path: Vec<_> = trip
        .travelled()
        .map(|p| project(p.as_vec3() - drop))
        .collect();
    for stroke in [Stroke::new(width + 2., INK), Stroke::new(width, color)] {
        painter.add(egui::Shape::line(path.clone(), stroke));
    }
}

impl Comparison {
    pub fn pin(world: &World, source: &Motion) -> Self {
        let baseline = predict(world, source).expect("active trip on this layout");
        Self {
            current: Outcome::Trip(Box::new(baseline.clone())),
            baseline,
        }
    }

    pub fn refresh(&mut self, editor: &Editor) {
        if editor.dirty {
            self.current = match predict(&editor.session.world, &self.baseline) {
                Ok(trip) => Outcome::Trip(Box::new(trip)),
                Err(error) => Outcome::Unavailable { error },
            };
        }
    }

    pub fn paint(&self, painter: &Painter, rect: Rect, project: impl Fn(Vec3) -> Pos2) {
        let draw =
            |trip: &Motion, width: f32, color| draw_route(painter, &project, trip, width, color);
        let drop = Vec3::Y * (self.baseline.size.y * 0.5 + crate::geometry::BODY_CLEARANCE) as f32;
        let project = |p: glam::DVec3| project(p.as_vec3() - drop);
        let report = |m: &Motion| match &m.status {
            MotionStatus::Blocked { hit } => format!("Blocked · {} / {:?}", hit.site, hit.part),
            MotionStatus::Arrived => format!(
                "{:.2} m  ·  {:.2} s",
                m.distance,
                m.tick as f64 / f64::from(TICK_HZ)
            ),
            MotionStatus::Moving => unreachable!("forecasts are terminal"),
        };
        draw(&self.baseline, 1.8, GOLD);
        let (now, color) = match &self.current {
            Outcome::Unavailable { error } => (error.clone(), STOP),
            Outcome::Trip(m) => {
                let blocked = matches!(m.status, MotionStatus::Blocked { .. });
                let color = if blocked { STOP } else { CLEAR };
                draw(m, 3.2, color);
                let start = project(m.points[0]);
                let end = project(m.position);
                painter.circle_filled(start, 6., INK);
                painter.circle_stroke(start, 4., Stroke::new(2., color));
                if blocked {
                    painter.circle_filled(end, 10., INK);
                    for y in [-7., 7.] {
                        let d = egui::vec2(7., y);
                        painter.line_segment([end - d, end + d], Stroke::new(3., STOP));
                    }
                } else {
                    painter.circle_filled(end, 7., INK);
                    painter.circle_filled(end, 5., color);
                }
                let mut label = report(m);
                if !blocked && matches!(self.baseline.status, MotionStatus::Arrived) {
                    let delta = m.tick as i64 - self.baseline.tick as i64;
                    if delta != 0 {
                        let dt = delta.unsigned_abs() as f64 / f64::from(TICK_HZ);
                        let change = if delta < 0 { "faster" } else { "slower" };
                        label.push_str(&format!("  ({dt:.2} s {change})"));
                    }
                }
                (label, color)
            }
        };
        let [from, to] = self.baseline.between.as_ref().unwrap();
        let origin = rect.left_top() + egui::vec2(12., 12.);
        let rows = [
            (format!("{from} to {to}"), Color32::WHITE),
            (format!("Pinned    {}", report(&self.baseline)), GOLD),
            (format!("Now       {now}"), color),
        ]
        .map(|(line, color)| painter.layout(line, egui::FontId::proportional(14.), color, 300.));
        let height = rows.iter().map(|row| row.size().y + 6.).sum::<f32>() + 14.;
        painter.rect_filled(
            Rect::from_min_size(origin, egui::vec2(320., height)),
            6.,
            INK,
        );
        let mut p = origin + egui::vec2(10., 10.);
        for row in rows {
            let dy = row.size().y + 6.;
            painter.galley(p, row, Color32::WHITE);
            p.y += dy;
        }
    }
}
