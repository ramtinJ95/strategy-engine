//! A read-only moving lens over a baked map. The scene uses the viewer's
//! existing device and texture; the grid shows residency, not a second map.
use super::{
    Camera, GOLD, INK, MUTED, Navigation, Poses, Rect, Renderer, Target, Ui, egui, heading,
};
use crate::{
    DrawStats,
    regions::{Cache, view::Status},
};
use egui::{Color32, RichText};
use std::path::Path;

const LOADED: Color32 = Color32::from_rgb(79, 159, 144);

pub(super) struct Survey {
    cache: Cache,
    navigation: Navigation,
    pub status: Option<Status>,
    pub displayed: Option<Camera>,
    panel: Option<(egui::Painter, Rect)>,
    moving: bool,
}

impl Survey {
    pub fn new(path: &Path, renderer: &Renderer) -> Result<Self, String> {
        Ok(Self {
            cache: Cache::open(path, Some(renderer))?,
            navigation: Navigation::survey(),
            status: None,
            displayed: None,
            panel: None,
            moving: false,
        })
    }

    pub fn ready(&self) -> bool {
        !self.moving && self.status.as_ref().is_some_and(|s| s.ready)
    }

    pub fn stage(&mut self, deadline: std::time::Instant) -> Result<(), String> {
        self.cache.stage(deadline)
    }

    pub fn prepare(
        &mut self,
        renderer: &Renderer,
        response: &egui::Response,
        [w, h]: [u32; 2],
    ) -> Result<Option<Camera>, String> {
        // Never repeat input or uploads during a layout rerun. If the final
        // viewport changed, schedule a fresh frame before taking a screenshot.
        let size = [w.max(h.div_ceil(18)), h];
        if response.ctx.current_pass_index() != 0 {
            if size != self.navigation.camera().size {
                self.moving = true;
                response.ctx.request_repaint();
            }
            return Ok(None);
        }
        // Keep both axes within 72 m, even in a tall portrait viewport.
        self.navigation.resize(size);
        self.moving = self.navigation.survey_input(response, self.cache.side());
        let (status, camera) = self.cache.follow(renderer, self.navigation.camera())?;
        self.status = Some(status);
        if !self.ready() {
            response.ctx.request_repaint();
        }
        Ok(camera)
    }

    pub fn held(
        &self,
        renderer: &Renderer,
        target: Option<&Target>,
        previous: DrawStats,
    ) -> DrawStats {
        DrawStats {
            last_static: previous.last_static,
            ..renderer.resident_stats(self.cache.scene(), target)
        }
    }

    pub fn draw(
        &mut self,
        renderer: &mut Renderer,
        camera: Camera,
        target: &Target,
        previous: DrawStats,
    ) -> DrawStats {
        // The package is immutable here. New pages outside a previously
        // covered lens cannot change its image, only its residency counters.
        if self.displayed == Some(camera) {
            return self.held(renderer, Some(target), previous);
        }
        self.displayed = Some(camera);
        renderer.draw(self.cache.scene(), camera, target, None, &Poses::default())
    }

    pub fn sidebar(&mut self, ui: &mut Ui) {
        heading(ui, "STRATEGY ENGINE   /   SURVEY");
        ui.label(
            RichText::new("Highlands")
                .size(30.)
                .strong()
                .color(Color32::WHITE),
        );
        let Some(s) = &self.status else {
            ui.label("Opening region package…");
            return;
        };
        ui.colored_label(
            MUTED,
            format!("{} m square  ·  Save {}  ·  Read only", s.side, s.revision),
        );
        ui.add_space(12.);
        heading(ui, "GO TO LOCATION");
        let (map, response) =
            ui.allocate_exact_size(egui::Vec2::splat(200.), egui::Sense::click_and_drag());
        let first = ui.ctx().current_pass_index() == 0;
        if first
            && (response.clicked() || response.dragged())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let target = (map.clamp(pos) - map.center()) * (s.side as f32 / map.width());
            self.navigation.jump(target.into());
        }
        ui.allocate_space(egui::vec2(map.width(), 60.));
        self.panel = Some((ui.painter().clone(), map));
        ui.add_space(10.);
        if ui.button("Return to pass").clicked() && first {
            self.navigation = Navigation::survey();
        }
        ui.add_space(10.);
        heading(ui, "CAMERA");
        for line in [
            "WASD or right drag  ·  Pan",
            "Q / E or middle drag  ·  Orbit",
            "Scroll  ·  Zoom",
            "Home  ·  Reset     F4  ·  Stats",
        ] {
            ui.colored_label(MUTED, line);
        }
    }

    // Input precedes streaming, but the grid and F4 must show the same
    // post-pump counts as the image and the driver reply.
    fn paint_map(&self, s: &Status) {
        let Some((p, map)) = &self.panel else { return };
        let p = p.with_clip_rect(p.clip_rect().intersect(map.expand2(egui::vec2(0., 64.))));

        let cell = map.width() / s.cells as f32;
        for z in 0..s.cells {
            for x in 0..s.cells {
                let key = [x, z];
                let r = Rect::from_min_size(
                    map.min + egui::vec2(x as f32, z as f32) * cell,
                    egui::Vec2::splat(cell),
                );
                let color = if s.resident.contains(&key) {
                    LOADED
                } else if s.pending == Some(key) {
                    GOLD
                } else if s.missing.contains(&key) {
                    MUTED
                } else {
                    Color32::from_rgb(51, 70, 76)
                };
                p.rect_filled(r.shrink(1.), 2., color);
            }
        }
        let point =
            |[x, z]: [f32; 2]| map.center() + egui::vec2(x, z) * (map.width() / s.side as f32);
        if let Some(shown) = self.displayed {
            let [w, h] = shown.size.map(|n| n as f32);
            let corners = [[0., 0.], [w, 0.], [w, h], [0., h]]
                .map(|xy| point(shown.plane(xy.into(), shown.target_y).into()));
            p.with_clip_rect(p.clip_rect().intersect(*map))
                .add(egui::Shape::closed_line(
                    corners.to_vec(),
                    egui::Stroke::new(1.5, Color32::WHITE),
                ));
            let at = point(shown.target);
            p.circle_filled(at, 5., INK);
            p.circle_filled(at, 3.5, Color32::WHITE);
        }
        if !s.covered {
            p.circle_stroke(point(s.requested), 6., egui::Stroke::new(2., GOLD));
        }
        for (i, label) in [
            format!(
                "{} / {} regions loaded",
                s.resident.len(),
                s.cells * s.cells
            ),
            format!("{} waiting  ·  {} evicted", s.missing.len(), s.evicted),
            format!("{:.2} MiB static geometry", s.gpu_bytes as f64 / 1048576.),
        ]
        .into_iter()
        .enumerate()
        {
            p.text(
                map.left_bottom() + egui::vec2(0., 6. + i as f32 * 19.),
                egui::Align2::LEFT_TOP,
                label,
                egui::FontId::proportional(13.),
                if i == 0 { LOADED } else { MUTED },
            );
        }
    }

    pub fn overlay(&self, ui: &Ui, rect: Rect) {
        let Some(s) = &self.status else { return };
        self.paint_map(s);
        let text = if !s.covered {
            format!("Loading  ·  {:.0}, {:.0} m", s.requested[0], s.requested[1])
        } else if let Some(c) = self.displayed {
            format!(
                "{:.1}, {:.1} m   /   {:.1} m wide   /   {:.0}°",
                c.target[0], c.target[1], c.span, c.yaw
            )
        } else {
            return;
        };
        let p = ui.painter_at(rect);
        let label = p.layout_no_wrap(
            text,
            egui::FontId::proportional(14.),
            if s.covered { Color32::WHITE } else { GOLD },
        );
        let at = rect.left_top() + egui::vec2(20., 16.);
        p.rect_filled(
            Rect::from_min_size(at, label.size()).expand2(egui::vec2(10., 6.)),
            5.,
            INK,
        );
        p.galley(at, label, Color32::WHITE);
    }
}
