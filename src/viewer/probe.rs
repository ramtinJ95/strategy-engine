//! A diagnostic overlay, not an actor or a change to the authored map.
use super::{Editor, INK, MUTED};
use crate::{Doorway, Hit};
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke, Ui};
use glam::Vec3;

const CLEAR: Color32 = Color32::from_rgb(113, 236, 178);
const BLOCKED: Color32 = Color32::from_rgb(255, 139, 103);
const RAIN: Color32 = Color32::from_rgb(120, 206, 255);

pub(super) struct Probe {
    enabled: bool,
    width: f64,
    height: f64,
    cached: Option<(String, Doorway)>,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            enabled: false,
            width: 0.6,
            height: 1.8,
            cached: None,
        }
    }
}

impl Probe {
    pub fn dimensions(&self) -> (f64, f64) {
        (self.width, self.height)
    }

    pub fn controls(&mut self, ui: &mut Ui) {
        ui.add_space(6.);
        ui.separator();
        ui.checkbox(&mut self.enabled, "Doorway probe")
            .on_hover_text("Check a straight approach and rain cover just inside this door.");
        if self.enabled {
            ui.spacing_mut().slider_width = 91.;
            for (name, value, range) in [
                ("Width", &mut self.width, 0.1..=2.),
                ("Height", &mut self.height, 0.5..=3.),
            ] {
                ui.add(
                    egui::Slider::new(value, range)
                        .step_by(0.05)
                        .suffix(" m")
                        .text(name),
                );
            }
        }
    }

    // Refresh after all pointer/keyboard edits, before the upload clears dirty.
    // Camera motion and lifting the roof have no effect on physical queries.
    pub fn refresh(&mut self, editor: &Editor) {
        let Some((id, _)) = editor
            .selection()
            .filter(|(_, s)| self.enabled && s.door.is_some() && editor.session.trial.is_none())
        else {
            self.cached = None;
            return;
        };
        if !editor.dirty
            && self.cached.as_ref().is_some_and(|(key, report)| {
                key == id && report.size.x == self.width && report.size.y == self.height
            })
        {
            return;
        }
        let report = editor
            .session
            .world
            .doorway(id, self.width, self.height)
            .expect("selected building and bounded probe sliders");
        self.cached = Some((id.to_owned(), report));
    }

    pub fn paint(&self, painter: &Painter, rect: Rect, project: impl Fn(Vec3) -> Pos2) {
        let Some((id, report)) = &self.cached else {
            return;
        };
        let (stop, color, label, status) = if let Some(hit) = &report.hit {
            let other = if &hit.site == id { "" } else { "Other " };
            (
                hit.position,
                BLOCKED,
                "Entry blocked",
                format!("{other}{:?} · {:.2} m", hit.part, hit.distance),
            )
        } else {
            (report.to, CLEAR, "Entry", "Clear".to_string())
        };

        // Wireframe at first contact (or the destination), never through a blocker.
        let line = |a, b| {
            let segment = [project(a), project(b)];
            painter.line_segment(segment, Stroke::new(3., INK));
            painter.line_segment(segment, Stroke::new(1.5, color));
        };
        let stop = stop.as_vec3();
        line(report.from.as_vec3(), stop);
        let half = report.size.as_vec3() * 0.5;
        for x in [-1., 1.] {
            for z in [-1., 1.] {
                let corner = |x, y, z| stop + Vec3::new(x, y, z) * half;
                line(corner(x, -1., z), corner(x, 1., z));
                for y in [-1., 1.] {
                    if x < 0. {
                        line(corner(x, y, z), corner(-x, y, z));
                    }
                    if z < 0. {
                        line(corner(x, y, z), corner(x, y, -z));
                    }
                }
            }
        }
        let sample = project(report.sample.as_vec3());
        painter.circle_filled(sample, 5., INK);
        painter.circle_filled(sample, 3., RAIN);

        let cover = |hit: &Option<Hit>| match hit {
            Some(h) => format!("Covered · {:?}", h.part),
            None => "Exposed".to_string(),
        };
        let origin = rect.left_top() + egui::vec2(12., 12.);
        let panel = Rect::from_min_size(origin, egui::vec2(263., 86.));
        painter.rect_filled(panel, 6., INK);
        for (i, (label, value, tint)) in [
            (label, status, color),
            ("Vertical rain", cover(&report.vertical), RAIN),
            ("Driven rain", cover(&report.driven), RAIN),
        ]
        .into_iter()
        .enumerate()
        {
            let pos = origin + egui::vec2(12., 18. + 25. * i as f32);
            let font = egui::FontId::proportional(14.);
            painter.text(pos, egui::Align2::LEFT_CENTER, label, font.clone(), MUTED);
            painter.text(
                pos + egui::vec2(97., 0.),
                egui::Align2::LEFT_CENTER,
                value,
                font,
                tint,
            );
        }
    }
}

#[test]
fn cached_probe_tracks_edit_resize_reset_and_cutaway() {
    let mut editor = Editor::map(include_str!("../../scenes/workshop.json")).unwrap();
    let mut probe = Probe::default();
    let report = |probe: &Probe| serde_json::to_value(&probe.cached.as_ref().unwrap().1).unwrap();
    probe.refresh(&editor);
    assert!(probe.cached.is_none());
    probe.enabled = true;
    probe.refresh(&editor);
    let initial = report(&probe);
    assert!(initial["hit"].is_null());
    editor.dirty = false;
    let toggle = super::controls::toggle_roof(&editor);
    super::controls::run(&mut editor, toggle);
    probe.refresh(&editor);
    assert_eq!(report(&probe), initial);
    probe.height = 2.2;
    probe.refresh(&editor);
    assert_eq!(report(&probe)["hit"]["part"], "wall");
    probe.height = 1.8;
    let mut hall = editor.selection().unwrap().1.clone();
    hall.door_angle = Some(0.);
    editor.apply("hall".into(), hall);
    probe.refresh(&editor);
    assert_eq!(report(&probe)["driven"]["part"], "door");
    editor.reset();
    probe.refresh(&editor);
    assert_eq!(report(&probe), initial);
    probe.enabled = false;
    probe.refresh(&editor);
    assert!(probe.cached.is_none());
}
