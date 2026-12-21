//! A read-only moving lens over a baked map. The scene uses the viewer's
//! existing device and texture; the grid shows residency, not a second map.
use super::{
    Camera, Frame, GOLD, INK, MUTED, Navigation, Rect, Renderer, Target, Ui, egui, heading,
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
    relief: Option<egui::TextureHandle>,
    moving: bool,
}

impl Survey {
    pub fn new(path: &Path, renderer: &Renderer) -> Result<Self, String> {
        let cache = Cache::open(path, Some(renderer))?;
        let mut navigation = Navigation::survey();
        if let Some(at) = cache.spillway {
            navigation.jump(at.map(|v| v as f32));
        }
        Ok(Self {
            cache,
            navigation,
            status: None,
            displayed: None,
            panel: None,
            relief: None,
            moving: false,
        })
    }

    pub fn ready(&self) -> bool {
        !self.moving && self.status.as_ref().is_some_and(|s| s.ready)
    }

    pub fn fixed_geometry_bytes(&self) -> u64 {
        self.cache.fixed_geometry_bytes()
    }

    pub fn stage(&mut self, deadline: std::time::Instant) -> Result<(), String> {
        self.cache.stage(deadline)
    }

    pub fn prepare(
        &mut self,
        renderer: &Renderer,
        response: &egui::Response,
        [w, h]: [u32; 2],
        region_bytes: Option<&mut u64>,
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
        let (status, camera) = self.cache.follow(
            renderer,
            self.navigation.camera(),
            self.status.as_ref(),
            region_bytes,
        )?;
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
        recording: &mut super::recording::Recorder,
    ) -> DrawStats {
        // The package is immutable here. New pages outside a previously
        // covered lens cannot change its image, only its residency counters.
        if self.displayed == Some(camera) {
            return self.held(renderer, Some(target), previous);
        }
        self.displayed = Some(camera);
        recording
            .scene(|| renderer.draw(self.cache.scene(), camera, target, None, &Frame::default()))
    }

    pub fn sidebar(&mut self, ui: &mut Ui) {
        if let Some((width, pixels)) = self.cache.take_overview() {
            self.relief = Some(ui.ctx().load_texture(
                "baked highlands",
                relief_map(width, &pixels),
                egui::TextureOptions::LINEAR,
            ));
        }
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
            format!("{} m  ·  Save {}  ·  Read only", s.side, s.revision),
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
        let patch = |[x, z]: [i32; 2]| {
            Rect::from_min_size(
                map.min + egui::vec2(x as f32, z as f32) * cell,
                egui::Vec2::splat(cell),
            )
        };
        // On wide maps draw one terrain image instead of thousands of
        // empty cells. Only the small active window changes between frames.
        let (gap, round) = if let Some(image) = &self.relief {
            p.image(
                image.id(),
                *map,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
            (0.25, 0.)
        } else {
            for z in 0..s.cells {
                for x in 0..s.cells {
                    p.rect_filled(patch([x, z]).shrink(1.), 2., Color32::from_rgb(51, 70, 76));
                }
            }
            (1., 2.)
        };
        for key in &s.resident {
            p.rect_filled(patch(*key).shrink(gap), round, LOADED);
        }
        for key in &s.missing {
            p.rect_filled(patch(*key).shrink(gap), round, MUTED);
        }
        // After a jump the worker may still be finishing an old request.
        if let Some(key) = s.pending {
            p.rect_filled(patch(key).shrink(gap), round, GOLD);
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

// Elevation tint and northwest hillshade are a navigation aid, not
// lighting inputs. North is at the top, like the residency overlay.
fn relief_map(width: usize, heights: &[u8]) -> egui::ColorImage {
    let mut rgb = Vec::with_capacity(heights.len() * 3);
    for (i, &height) in heights.iter().enumerate() {
        let v = f32::from(height);
        let west = if i % width == 0 {
            v
        } else {
            f32::from(heights[i - 1])
        };
        let north = if i < width {
            v
        } else {
            f32::from(heights[i - width])
        };
        let sun = ((2. * v - west - north) * 0.45).clamp(-46., 54.);
        let color = [47. + v * 0.61, 69. + v * 0.46, 65. + v * 0.32];
        rgb.extend(color.map(|c| (c + sun) as u8));
    }
    egui::ColorImage::from_rgb([width, width], &rgb)
}
