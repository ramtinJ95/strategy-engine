//! One overlay for every scalar land field: a muted colour ramp laid on the
//! ground. Each field is one row of `FIELDS`, read from what the land model
//! stores; nothing here recomputes the model. Presentation only.
use super::{Camera, Rect, egui};
use crate::Hydrology;
use crate::terrain::{Field, Lattice, Sample};
use glam::{DVec2, Vec3};

/// Metres between drawn and summarised points.
const STEP: usize = 2;

/// What the land model stores at one lattice point.
struct Ground {
    slope: f64,
    rain_mm: Option<f64>,
    soak_mm: Option<f64>,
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

const FIELDS: [Row; 5] = [
    Row("slope", "Slope", "m/m", false, |g| Some(g.slope)),
    Row("rain", "Rain", "mm/day", false, |g| g.rain_mm),
    Row("soak", "Soil soak", "mm/day", false, |g| g.soak_mm),
    // Section discharge counts only on wet ground, as the water query has it.
    Row("discharge", "Discharge", "L/s", true, |g| {
        g.water.map(|w| {
            if w.depth > 0. {
                w.discharge_lps.into()
            } else {
                0.
            }
        })
    }),
    Row("depth", "Water depth", "m", false, |g| {
        g.water.map(|w| w.depth.max(0.).into())
    }),
];

/// A field, each shown grid's stamp, first point and side, and the plan
/// whose paint scales the inputs.
type Key = (&'static str, Vec<(u64, DVec2, usize)>, Option<Hydrology>);

thread_local! {
    /// The last range scanned. Stamps never repeat, so a hit is that land.
    static RANGE: std::cell::RefCell<Option<(Key, Option<[f64; 2]>)>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The shown land: each grid with the square of metre points it owns
/// (first point and side), the solved relief when the scene keeps its
/// drainage graph, and the water plan with its painted inputs.
pub(super) struct Land<'a> {
    pub grids: Vec<(DVec2, usize, &'a Lattice)>,
    pub relief: Option<&'a Field>,
    pub hydrology: Option<Hydrology>,
}

/// A field over the shown land, as the frame state reports it.
#[derive(Debug, serde::Serialize)]
pub(super) struct Summary {
    field: &'static str,
    unit: &'static str,
    min: f64,
    max: f64,
    /// The lattice point nearest the camera target, and the field there.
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
        let plan = self.hydrology;
        let soil = self.relief.and_then(|r| r.soak_mm(p));
        (row.4)(&Ground {
            slope: grid.slope(p),
            rain_mm: plan.map(|h| h.rain_mm(p)),
            soak_mm: soil.map(|s| plan.map_or(s.into(), |h| h.soak_mm(s, p))),
            water: grid.sample(p).1,
        })
    }

    /// The grid that owns lattice point `p`. A point on the far edge of the
    /// shown land belongs to the grid inside it.
    fn owner(&self, p: DVec2) -> Option<&Lattice> {
        let within = |&&(min, side, _): &&(DVec2, usize, &Lattice), far: f64| {
            let q = p - min;
            q.min_element() >= 0. && q.max_element() < side as f64 + far
        };
        let grids = || self.grids.iter();
        let found = grids()
            .find(|g| within(g, 0.))
            .or_else(|| grids().find(|g| within(g, 1.)));
        found.map(|g| g.2)
    }

    /// The field over every lattice point the shown land owns, outer edges
    /// included; drawing samples more sparsely, but the range is exact.
    /// Painting and reporting share one scan until the field or a shown
    /// grid changes.
    fn range(&self, row: &Row) -> Option<[f64; 2]> {
        let key = (
            row.0,
            self.grids
                .iter()
                .map(|&(min, side, g)| (g.stamp(), min, side))
                .collect(),
            self.hydrology,
        );
        if let Some(range) = RANGE.with_borrow(|c| c.as_ref().filter(|c| c.0 == key).map(|c| c.1)) {
            return range;
        }
        #[cfg(test)]
        SCANS.set(SCANS.get() + 1);
        // Each grid's closed square, keeping the points it owns.
        let owned = self.grids.iter().flat_map(|&(min, side, grid)| {
            let n = side + 1;
            (0..n * n)
                .map(move |i| (grid, min + DVec2::new((i % n) as f64, (i / n) as f64)))
                .filter(|&(grid, p)| self.owner(p).is_some_and(|o| std::ptr::eq(o, grid)))
        });
        let range = owned
            .filter_map(|(grid, p)| self.value(row, grid, p))
            .fold(None, |r, v| {
                Some(r.map_or([v, v], |[a, b]: [f64; 2]| [a.min(v), b.max(v)]))
            });
        RANGE.set(Some((key, range)));
        range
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
        let at = DVec2::new(at[0].into(), at[1].into()).round();
        let value = self.owner(at).and_then(|grid| self.value(row, grid, at));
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
        let font = egui::FontId::proportional(super::hud::BODY);
        // Bottom right, clear of each scene's own badges.
        let text = painter.layout_no_wrap(label, font, egui::Color32::WHITE);
        let padding = egui::vec2(10., 6.);
        let at = rect.shrink(super::hud::MARGIN).right_bottom() - text.size() - padding;
        painter.rect_filled(
            Rect::from_min_size(at, text.size()).expand2(padding),
            5.,
            super::INK,
        );
        painter.galley(at, text, egui::Color32::WHITE);
    }
}

impl Land<'_> {
    /// Outline a brush on the shown ground: the ring where it fades out,
    /// the ring it paints at full strength inside (when it fades at all),
    /// and its centre.
    pub(super) fn footprint(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        camera: Camera,
        stroke: &crate::Stroke,
    ) {
        let Some((centre, core, radius)) = stroke.footprint() else {
            return;
        };
        let size = rect.size() / egui::vec2(camera.size[0] as f32, camera.size[1] as f32);
        let height = |p: DVec2| {
            let p = p.round();
            self.owner(p).map(|g| g.sample(p).0)
        };
        // Off the shown land a ring keeps the centre's height.
        let floor = height(centre).unwrap_or(0.);
        let ground = |p: DVec2| {
            let y = height(p).unwrap_or(floor) + 0.05;
            let at = camera.project(Vec3::new(p.x as f32, y, p.y as f32));
            rect.min + egui::vec2(at.x, at.y) * size
        };
        let ring = |r: f64| -> Vec<egui::Pos2> {
            (0..=72)
                .map(|i| {
                    let a = f64::from(i) / 72. * std::f64::consts::TAU;
                    ground(centre + DVec2::new(a.cos(), a.sin()) * r)
                })
                .collect()
        };
        let sand = egui::Color32::from_rgb(240, 226, 170);
        painter.add(egui::Shape::line(ring(radius), egui::Stroke::new(2., sand)));
        if core < radius {
            painter.add(egui::Shape::dashed_line(
                &ring(core),
                egui::Stroke::new(1.5, sand),
                6.,
                4.,
            ));
        }
        painter.circle_filled(ground(centre), 3., sand);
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
    const TERRAIN: &str = r#"{"op":"terrain","relief":{"seed":73,"side":384,"peak":14,"half_pass":10,"age":4},"hydrology":{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"rainfall_mm_day":30}}"#;
    let mut editor = super::editor::Editor::load(TERRAIN).unwrap();
    let world = serde_json::to_string(&editor.session.world).unwrap();
    let summary =
        |editor: &super::editor::Editor, id| editor.land().summary(id, [48., -40.]).unwrap();
    // Soak is the drainage graph's own per-cell value: within the soil of
    // land this old, and the river carries at least its release.
    let soak = summary(&editor, "soak");
    assert!(soak.min >= 0. && soak.max <= 0.1 * 40. + 0.25 * 2. * 40. && soak.max > soak.min);
    assert!(summary(&editor, "discharge").max >= 1450.);
    // Painted cells scale rain and soak where they lie, read from the plan.
    let painted = super::editor::Editor::load(&TERRAIN.replace(
        r#""rainfall_mm_day":30"#,
        r#""rainfall_mm_day":30,"paint":{"rain":[[15,9,200]],"soak":[[15,9,50]]}"#,
    ))
    .unwrap();
    let rain = summary(&painted, "rain");
    assert_eq!((rain.min, rain.max, rain.value), (30., 60., Some(60.)));
    let half = summary(&painted, "soak").value.unwrap();
    assert!(half > 0. && Some(half * 2.) == soak.value);
    assert!(summary(&editor, "depth").max > 0.);
    assert!(summary(&editor, "slope").max > 0.);
    // The range and point query cover every lattice point, not the drawn
    // ones: the steepest point reads the reported maximum.
    let land = editor.land();
    let (origin, stride) = land.grids[0].2.extent();
    let grid = land.grids[0].2;
    let points =
        (0..stride * stride).map(|i| origin + DVec2::new((i % stride) as f64, (i / stride) as f64));
    let steep = points
        .clone()
        .max_by(|&a, &b| grid.slope(a).total_cmp(&grid.slope(b)))
        .unwrap();
    let at = |land: &Land, p: DVec2, id| land.summary(id, p.as_vec2().to_array()).unwrap();
    let slope = at(&land, steep, "slope");
    // A second query of the same land reuses the scan.
    let scans = SCANS.get();
    assert_eq!(at(&land, DVec2::ZERO, "slope").max, slope.max);
    assert_eq!(SCANS.get(), scans);
    assert_eq!((slope.value, slope.at), (Some(slope.max), steep.to_array()));
    // Section discharge on a dry bank is not water.
    let dry = points.clone().find(|&p| {
        grid.sample(p)
            .1
            .is_some_and(|w| w.depth <= 0. && w.discharge_lps > 0.)
    });
    assert_eq!(at(&land, dry.unwrap(), "discharge").value, Some(0.));
    // Split the same land between two owners: points on either side of
    // the seam and on the outer edge resolve to an owner.
    let half = (stride - 1) / 2;
    let split = Land {
        grids: vec![
            (origin, half, grid),
            (origin + DVec2::new(half as f64, 0.), half, grid),
        ],
        relief: None,
        hydrology: None,
    };
    for dx in [
        half as f64 - 1.,
        half as f64 - 0.4,
        half as f64,
        2. * half as f64,
    ] {
        let p = origin + DVec2::new(dx, 7.);
        assert_eq!(
            at(&split, p, "slope").value,
            Some(grid.slope(p.round())),
            "{p}"
        );
    }
    // The control refuses an unknown field and leaves the shown one.
    for field in ["soak", "humidity"] {
        let field = Some(field.into());
        run(&mut editor, Control::Heatmap { field });
    }
    assert!(editor.error.is_some());
    assert_eq!(editor.heatmap(), Some("soak"));
    assert_eq!(serde_json::to_string(&editor.session.world).unwrap(), world);
}
