//! One overlay for every scalar land field: a muted colour ramp laid on the
//! ground. Each field is one row of `FIELDS`, read from what the land model
//! stores; nothing here recomputes the model. Presentation only.
use super::{Camera, Rect, egui};
use crate::terrain::{Field, Lattice, Sample};
use glam::{DVec2, Vec3};

/// Metres between drawn and summarised points.
const STEP: usize = 2;

/// What the land model stores at one lattice point.
struct Ground {
    slope: f64,
    soak_mm: Option<u16>,
    water: Option<Sample>,
}

/// id, label, unit, whether the ramp is on ln(1 + value) for a field that
/// spans orders of magnitude, and the value at one point.
struct Row(
    &'static str,
    &'static str,
    &'static str,
    bool,
    fn(&Ground) -> Option<f64>,
);

const FIELDS: [Row; 4] = [
    Row("slope", "Slope", "m/m", false, |g| Some(g.slope)),
    Row("soak", "Soil soak", "mm/day", false, |g| {
        g.soak_mm.map(f64::from)
    }),
    Row("discharge", "Discharge", "L/s", true, |g| {
        g.water.map(|w| w.discharge_lps.into())
    }),
    Row("depth", "Water depth", "m", false, |g| {
        g.water.map(|w| w.depth.max(0.).into())
    }),
];

/// The shown land: each grid with the square of metre points it owns
/// (first point and side), and the solved relief when the scene keeps
/// its drainage graph.
pub(super) struct Land<'a> {
    pub grids: Vec<(DVec2, usize, &'a Lattice)>,
    pub relief: Option<&'a Field>,
}

/// A field over the shown land, as the frame state reports it.
#[derive(Debug, serde::Serialize)]
pub(super) struct Summary {
    field: &'static str,
    unit: &'static str,
    min: f64,
    max: f64,
    /// The camera target, and the field at its nearest drawn point.
    at: [f64; 2],
    value: Option<f64>,
}

fn row(id: &str) -> Result<&'static Row, String> {
    let ids = FIELDS.map(|r| r.0).join(", ");
    FIELDS
        .iter()
        .find(|r| r.0 == id)
        .ok_or_else(|| format!("unknown heatmap field {id}; one of {ids}"))
}

pub(super) fn choices() -> impl Iterator<Item = (&'static str, &'static str)> {
    FIELDS.iter().map(|r| (r.0, r.1))
}

impl Land<'_> {
    fn value(&self, row: &Row, grid: &Lattice, p: DVec2) -> Option<f64> {
        (row.4)(&Ground {
            slope: grid.slope(p),
            soak_mm: self.relief.and_then(|r| r.soak_mm(p)),
            water: grid.sample(p).1,
        })
    }

    /// The field over the points each grid owns.
    fn range(&self, row: &Row) -> Option<[f64; 2]> {
        let owned = self.grids.iter().flat_map(|&(min, side, grid)| {
            (0..side * side / STEP / STEP).map(move |i| {
                let n = side / STEP;
                (
                    grid,
                    min + DVec2::new((i % n * STEP) as f64, (i / n * STEP) as f64),
                )
            })
        });
        owned
            .filter_map(|(grid, p)| self.value(row, grid, p))
            .fold(None, |r, v| {
                Some(r.map_or([v, v], |[a, b]: [f64; 2]| [a.min(v), b.max(v)]))
            })
    }

    /// Refuse a field this land does not store anywhere.
    pub(super) fn check(&self, id: &str) -> Result<(), String> {
        let row = row(id)?;
        let missing = || format!("{} is not stored on this land", row.1);
        self.range(row).map(|_| ()).ok_or_else(missing)
    }

    pub(super) fn summary(&self, id: &str, at: [f32; 2]) -> Option<Summary> {
        let row = row(id).ok()?;
        let [min, max] = self.range(row)?;
        let at = DVec2::new(at[0].into(), at[1].into());
        let value = self.grids.iter().find_map(|&(min, side, grid)| {
            let q = ((at - min) / STEP as f64).round() * STEP as f64;
            (q.min_element() >= 0. && q.max_element() < side as f64)
                .then(|| self.value(row, grid, min + q))?
        });
        let (field, unit, at) = (row.0, row.2, at.to_array());
        Some(Summary {
            field,
            unit,
            min,
            max,
            at,
            value,
        })
    }

    /// Lay the field on the ground as one vertex-coloured mesh over the
    /// scene, far edges included so neighbouring grids meet. It is not
    /// depth tested, so whatever stands on the land is tinted with it.
    pub(super) fn paint(&self, painter: &egui::Painter, rect: Rect, camera: Camera, id: &str) {
        let Ok(row) = row(id) else { return };
        let Some([min, max]) = self.range(row) else {
            return;
        };
        let scale = |v: f64| if row.3 { v.ln_1p() } else { v };
        let span = scale(max - min).max(f64::EPSILON);
        let size = rect.size() / egui::vec2(camera.size[0] as f32, camera.size[1] as f32);
        let mut mesh = egui::Mesh::default();
        for &(min_p, side, grid) in &self.grids {
            let (first, n) = (mesh.vertices.len() as u32, (side / STEP + 1) as u32);
            for i in 0..n * n {
                let p = min_p + DVec2::new((i % n) as f64, (i / n) as f64) * STEP as f64;
                let color = self
                    .value(row, grid, p)
                    .map_or(egui::Color32::TRANSPARENT, |v| {
                        ramp((scale(v - min) / span) as f32)
                    });
                let at = camera.project(Vec3::new(p.x as f32, grid.sample(p).0 + 0.05, p.y as f32));
                mesh.colored_vertex(rect.min + egui::vec2(at.x, at.y) * size, color);
                if !i.is_multiple_of(n) && i / n > 0 {
                    let [a, b, c, d] = [i - n - 1, i - n, i - 1, i].map(|k| k + first);
                    mesh.add_triangle(a, b, d);
                    mesh.add_triangle(a, d, c);
                }
            }
        }
        painter.add(mesh);
        let label = format!("{}  {min:.2} – {max:.2} {}", row.1, row.2);
        let font = egui::FontId::proportional(14.);
        // Bottom right, clear of each scene's own badges.
        let corner = rect.right_bottom() + egui::vec2(-20., -16.);
        painter.text(
            corner,
            egui::Align2::RIGHT_BOTTOM,
            label,
            font,
            egui::Color32::WHITE,
        );
    }
}

/// Slate blue through pale sand to brick, more opaque as it rises.
fn ramp(t: f32) -> egui::Color32 {
    let t = t.clamp(0., 1.);
    let stops = [[62., 92., 128.], [214., 200., 140.], [168., 72., 48.]];
    let (a, b, f) = if t < 0.5 {
        (stops[0], stops[1], t * 2.)
    } else {
        (stops[1], stops[2], t * 2. - 1.)
    };
    let [r, g, b] = std::array::from_fn(|i| (a[i] + (b[i] - a[i]) * f) as u8);
    egui::Color32::from_rgba_unmultiplied(r, g, b, (35. + 135. * t) as u8)
}

#[test]
fn every_field_reads_the_solved_land_and_changes_nothing() {
    use super::controls::{Control, Stage, run};
    let mut editor = super::editor::Editor::load(
        r#"{"op":"terrain","relief":{"seed":73,"side":384,"peak":14,"half_pass":10,"age":4},"hydrology":{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"rainfall_mm_day":30}}"#,
    )
    .unwrap();
    let world = serde_json::to_string(&editor.session.world).unwrap();
    let summary =
        |editor: &super::editor::Editor, id| editor.land().summary(id, [48., -40.]).unwrap();
    // Soak is the drainage graph's own per-cell value: within the soil of
    // land this old, and the river carries at least its release.
    let soak = summary(&editor, "soak");
    assert!(soak.min >= 0. && soak.max <= 0.1 * 40. + 0.25 * 2. * 40. && soak.max > soak.min);
    assert!(summary(&editor, "discharge").max >= 1450.);
    assert!(summary(&editor, "depth").max > 0.);
    assert!(summary(&editor, "slope").max > 0.);
    // The control refuses an unknown field and leaves the shown one.
    for field in ["soak", "rain"] {
        let field = Some(field.into());
        run(&mut editor, Control::Heatmap { field });
    }
    assert!(editor.error.is_some());
    assert_eq!(editor.heatmap(), Some("soak"));
    assert_eq!(serde_json::to_string(&editor.session.world).unwrap(), world);
}
