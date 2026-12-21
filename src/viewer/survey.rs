//! A live moving lens over a baked map. The scene uses the viewer's
//! existing device and texture; the grid shows residency, not a second map.
use super::{
    Camera, Frame, GOLD, INK, MUTED, Navigation, Playback, Rect, Renderer, Target, Ui, egui,
    heading, playback::PlaybackTarget, recording::Recorder,
};
use crate::{
    ClosureAction, DrawStats, Trial,
    regions::{
        Action, Cache,
        view::{Live, RoadEdit, Status},
    },
    traffic::{Crew, Demand, Stock, SupplyPlan},
};
use egui::{Color32, RichText};
use std::path::Path;

const LOADED: Color32 = Color32::from_rgb(79, 159, 144);

pub(super) fn package_name(path: &Path) -> String {
    path.file_stem()
        .expect("SQLite package name")
        .to_string_lossy()
        .into_owned()
}

// Bind only site identities. The resident street supplies the crews, goods,
// batch timings and fuel shortfall; the package supplies every physical leg.
fn bread_delivery(store: &str, mill: &str, bakery: &str) -> Result<Action, String> {
    let source = include_str!("../../scenes/production.jsonl");
    let Action::Supply { mut plan } =
        serde_json::from_str(source.lines().last().expect("production scene"))
            .map_err(|e| format!("production plan: {e}"))?
    else {
        return Err("production scene must end with a supply plan".into());
    };
    let bind = |site: &mut String| -> Result<(), String> {
        *site = match site.as_str() {
            "store" => store,
            "mill" => mill,
            "bakery" => bakery,
            _ => return Err(format!("unknown production site: {site}")),
        }
        .into();
        Ok(())
    };
    for crew in &mut plan.crews {
        bind(&mut crew.home)?;
    }
    for bin in &mut plan.stock {
        bind(&mut bin.site)?;
    }
    for order in &mut plan.requests {
        bind(&mut order.from)?;
        bind(&mut order.to)?;
    }
    for job in &mut plan.production {
        bind(&mut job.site)?;
    }
    Ok(Action::Supply { plan })
}

impl PlaybackTarget for Live {
    fn trial(&self) -> Option<&Trial> {
        self.cache.trial()
    }
    fn step(&mut self, ticks: u32) -> Result<(), String> {
        self.execute(Action::Step { ticks })
    }
    fn restock(&mut self, stock: Stock) {
        self.error = self.execute(Action::Restock { stock }).err();
    }
    fn reorder(&mut self, request: usize) {
        self.error = self.execute(Action::Reorder { request, units: 1 }).err();
    }
    fn clear(&mut self) {
        self.error = self.execute(Action::ClearMotion {}).err();
    }
    fn show_error(&mut self, error: String) {
        self.error = Some(error);
    }
}

pub(super) struct Survey {
    pub live: Live,
    pub playback: Playback,
    title: String,
    entrances: Vec<String>,
    from: usize,
    to: usize,
    bakery: usize,
    frame: Frame,
    last_frame: Frame,
    road_dirty: bool,
    navigation: Navigation,
    pub status: Option<Status>,
    pub displayed: Option<Camera>,
    panel: Option<(egui::Painter, Rect)>,
    relief: Option<egui::TextureHandle>,
    moving: bool,
}

impl Survey {
    pub fn new(path: &Path, renderer: &Renderer) -> Result<Self, String> {
        let live = Live::new(Cache::open(path, Some(renderer))?);
        let entrances = live.entrances();
        let mut navigation = Navigation::survey(entrances.len() >= 2);
        if entrances.len() < 2
            && let Some(at) = live.cache.spillway
        {
            navigation.jump(at.map(|v| v as f32));
        }
        Ok(Self {
            live,
            playback: Playback::default(),
            title: package_name(path),
            entrances,
            from: 0,
            to: 1,
            bakery: 2,
            frame: Frame::default(),
            last_frame: Frame::default(),
            road_dirty: false,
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

    pub fn begin_frame(&mut self, ui: &Ui, recording: &mut Recorder) {
        self.live.poll();
        self.playback.begin_frame(ui, &mut self.live, recording);
    }

    pub fn fixed_geometry_bytes(&self) -> u64 {
        self.live.cache.fixed_geometry_bytes()
    }

    pub fn stage(&mut self, deadline: std::time::Instant) -> Result<(), String> {
        self.live.stage(deadline)
    }

    pub fn prepare(
        &mut self,
        renderer: &Renderer,
        response: &egui::Response,
        [w, h]: [u32; 2],
        mut region_bytes: Option<&mut u64>,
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
        if response.ctx.input(|i| i.key_pressed(egui::Key::Home)) {
            self.navigation = Navigation::survey(self.entrances.len() >= 2);
        }
        self.navigation.resize(size);
        self.moving = self
            .navigation
            .survey_input(response, self.live.cache.side());
        self.road_dirty |= self
            .live
            .upload_road(renderer, region_bytes.as_deref_mut())?;
        let (mut status, camera) = self.live.cache.follow(
            renderer,
            self.navigation.camera(),
            self.status.as_ref(),
            region_bytes,
        )?;
        status.ready &= !self.live.preparing();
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
            ..renderer.resident_stats(self.live.cache.scene(), target)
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
        // Off-camera jobs keep ticking without forcing an unchanged scene
        // to redraw. Compare poses too: the camera may be stationary.
        self.live.cache.prepare_frame(&mut self.frame, camera);
        if !self.road_dirty && self.displayed == Some(camera) && self.frame == self.last_frame {
            return self.held(renderer, Some(target), previous);
        }
        self.road_dirty = false;
        self.displayed = Some(camera);
        std::mem::swap(&mut self.frame, &mut self.last_frame);
        recording.scene(|| {
            renderer.draw(
                self.live.cache.scene(),
                camera,
                target,
                None,
                &self.last_frame,
            )
        })
    }

    pub fn sidebar(&mut self, ui: &mut Ui, recording: &mut Recorder) {
        if let Some((width, pixels)) = self.live.cache.take_overview() {
            self.relief = Some(ui.ctx().load_texture(
                "baked overview",
                relief_map(width, &pixels),
                egui::TextureOptions::LINEAR,
            ));
        }
        let playable = self.entrances.len() >= 2;
        heading(
            ui,
            if playable {
                "STRATEGY ENGINE   /   LIVE"
            } else {
                "STRATEGY ENGINE   /   SURVEY"
            },
        );
        ui.add(
            egui::Label::new(
                RichText::new(&self.title)
                    .size(30.)
                    .strong()
                    .color(Color32::WHITE),
            )
            .truncate(),
        )
        .on_hover_text(&self.title);
        let Some(s) = &self.status else {
            ui.label("Opening region package…");
            return;
        };
        ui.colored_label(
            MUTED,
            format!(
                "{} m  ·  Save {}  ·  {}",
                s.side,
                s.revision,
                if playable {
                    "Unsaved play"
                } else {
                    "Read only"
                }
            ),
        );
        // Keep the station status and shortage action in reach at settlement zoom.
        let producing = self
            .live
            .cache
            .delivery()
            .and_then(|t| t.supply.as_ref())
            .is_some_and(|board| !board.production.is_empty());
        if !producing {
            ui.add_space(12.);
            heading(ui, "GO TO LOCATION");
        }
        const OVERVIEW_WIDTH: f32 = 200.;
        let side = if producing { 132. } else { OVERVIEW_WIDTH };
        let (map, response) =
            ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click_and_drag());
        let first = ui.ctx().current_pass_index() == 0;
        if first
            && (response.clicked() || response.dragged())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let target = (map.clamp(pos) - map.center()) * (s.side as f32 / map.width());
            self.navigation.jump(target.into());
        }
        ui.allocate_space(egui::vec2(OVERVIEW_WIDTH, 60.));
        self.panel = Some((ui.painter().clone(), map));
        let active = self.live.cache.delivery().is_some();
        ui.horizontal(|ui| {
            if ui.button("Return to pass").clicked() && first {
                self.navigation = Navigation::survey(playable);
            }
            if active {
                ui.menu_button("Camera", Self::camera_help);
            }
        });
        if playable {
            if active || (self.live.roads.bypass.is_some() && !self.live.preparing()) {
                self.road_controls(ui);
            }
            if !active {
                ui.add_space(10.);
                heading(ui, "SUPPLY");
            }
            self.delivery_controls(ui, recording);
        }
        if !active {
            ui.add_space(10.);
            heading(ui, "CAMERA");
            Self::camera_help(ui);
        }
    }

    fn camera_help(ui: &mut Ui) {
        for line in [
            "WASD or right drag  ·  Pan",
            "Q / E or middle drag  ·  Orbit",
            "Scroll  ·  Zoom",
            "Home  ·  Reset     F4  ·  Stats",
        ] {
            ui.colored_label(MUTED, line);
        }
    }

    fn road_controls(&mut self, ui: &mut Ui) {
        let closed = self.live.roads.closed_road.is_some();
        let (label, action) = if closed {
            ("Reopen pass", ClosureAction::Open)
        } else {
            ("Close pass", ClosureAction::Close)
        };
        ui.horizontal(|ui| {
            if ui
                .button(label)
                .on_hover_text("Change admission for new trips and carriers before the fork")
                .clicked()
            {
                self.live.error = self.live.edit(RoadEdit::Pass(action)).err();
                ui.ctx().request_repaint();
            }
            if self.live.roads.bypass.is_none() {
                if ui
                    .button("Build bypass")
                    .on_hover_text("Connect the two landings west of the pass")
                    .clicked()
                {
                    self.live.error = self.live.edit(RoadEdit::BuildBypass).err();
                    ui.ctx().request_repaint();
                }
            } else {
                ui.colored_label(LOADED, "Bypass built");
            }
        });
    }

    fn delivery_controls(&mut self, ui: &mut Ui, recording: &mut Recorder) {
        if let Some(t) = self.live.cache.delivery() {
            if let Some(board) = &t.supply {
                if board.production.is_empty() {
                    let (from, to) = board.bins(0);
                    ui.label(format!(
                        "{} to {}  ·  {} in store",
                        from.site, to.site, to.units
                    ));
                } else {
                    let (_, store) = board.bins(board.requests.len() - 1);
                    ui.label(format!(
                        "{} · {} {} in store",
                        store.site, store.units, store.good
                    ));
                }
            }
            self.playback.traffic_status(ui, t);
            self.playback.transport(ui, &mut self.live, recording);
            self.playback
                .supply_controls(ui, &mut self.live, ui.input(|i| i.focused));
        } else if self.live.preparing() {
            ui.label("Checking loaded and return routes…");
        } else {
            let chain = self.entrances.len() >= 3;
            let mut site = |name: &str, selected: &mut usize| {
                egui::ComboBox::from_label(name)
                    .selected_text(&self.entrances[*selected])
                    .show_ui(ui, |ui| {
                        for (i, id) in self.entrances.iter().enumerate() {
                            if ui.selectable_value(selected, i, id).changed() {
                                self.live.error = None;
                            }
                        }
                    });
            };
            if chain {
                site("Store", &mut self.from);
                site("Mill", &mut self.to);
                site("Bakery", &mut self.bakery);
            } else {
                site("From", &mut self.from);
                site("To", &mut self.to);
            }
            if ui
                .add_enabled(self.from != self.to, egui::Button::new("Deliver 2 grain"))
                .clicked()
            {
                let from = self.entrances[self.from].clone();
                let to = self.entrances[self.to].clone();
                let plan = SupplyPlan {
                    right_of_way: true,
                    crews: vec![Crew {
                        home: from.clone(),
                        count: 2,
                    }],
                    stock: vec![Stock {
                        site: from.clone(),
                        good: "grain".into(),
                        units: 2,
                    }],
                    requests: vec![Demand {
                        from,
                        to,
                        good: "grain".into(),
                        units: 2,
                    }],
                    production: vec![],
                };
                self.live.error = self.live.execute(Action::Supply { plan }).err();
                ui.ctx().request_repaint();
            }
            if chain {
                let distinct =
                    self.from != self.to && self.bakery != self.from && self.bakery != self.to;
                if ui
                    .add_enabled(distinct, egui::Button::new("Make bread"))
                    .on_hover_text("Six carriers · Grain to mill, flour to bakery, bread to store")
                    .on_disabled_hover_text("Choose three different buildings")
                    .clicked()
                {
                    self.live.error = bread_delivery(
                        &self.entrances[self.from],
                        &self.entrances[self.to],
                        &self.entrances[self.bakery],
                    )
                    .and_then(|action| self.live.execute(action))
                    .err();
                    ui.ctx().request_repaint();
                }
            }
        }
        if self.live.cache.delivery().is_none()
            && let Some(error) = &self.live.error
        {
            ui.colored_label(GOLD, error);
        }
    }

    // Input precedes streaming, but the grid and F4 must show the same
    // post-pump counts as the image and the driver reply.
    fn paint_map(&self, s: &Status) {
        let Some((p, map)) = &self.panel else { return };
        let p = p.with_clip_rect(p.clip_rect().intersect(map.expand(64.)));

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
        for key in &s.pins {
            p.rect_stroke(
                patch(*key).shrink(gap),
                round,
                egui::Stroke::new(2., GOLD),
                egui::StrokeKind::Inside,
            );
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
            if s.pins.is_empty() {
                format!(
                    "{} / {} regions loaded",
                    s.resident.len(),
                    s.cells * s.cells
                )
            } else {
                format!(
                    "{} loaded  ·  Work pins: {}",
                    s.resident.len(),
                    s.pins.len()
                )
            },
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

        let roads = &self.live.roads;
        if roads.closed_road.is_some()
            && let Some(camera) = self.displayed
        {
            for z in [-2., 2.] {
                let center =
                    rect.min + egui::Vec2::from(camera.project(glam::vec3(0., 0.02, z)).to_array());
                p.circle_filled(center, 8., INK);
                for d in [egui::vec2(4., 4.), egui::vec2(4., -4.)] {
                    p.line_segment([center - d, center + d], egui::Stroke::new(2., GOLD));
                }
            }
        }
        // Show the decision briefly, then only current admission. A past
        // refusal or fork count doesn't describe the next convoy.
        let delivery = self.live.cache.delivery();
        let note = if let Some(error) = self.live.error.as_ref().filter(|_| delivery.is_some()) {
            error.clone()
        } else if let Some(reply) = &roads.last_closure
            && let Some((at, t)) = roads.closure_tick.zip(delivery)
            && t.tick < at + 5 * u64::from(crate::TICK_HZ)
        {
            if let Some(no) = reply.stranded.first() {
                format!("Pass unchanged  ·  {}", no.error)
            } else {
                let moved: usize = reply.rerouted.iter().map(|g| g.ids.len()).sum();
                let past: usize = reply.past_fork.iter().map(|g| g.ids.len()).sum();
                format!(
                    "Pass {}  ·  {moved} rerouted  ·  {past} past fork",
                    if reply.closed { "closed" } else { "open" }
                )
            }
        } else if roads.closed_road.is_some() {
            "Pass closed  ·  Bypass in use".into()
        } else if roads.bypass.is_some() {
            "Pass open  ·  Bypass ready".into()
        } else {
            return;
        };
        let label = p.layout(
            note,
            egui::FontId::proportional(14.),
            GOLD,
            rect.width() - 40.,
        );
        let at = rect.left_bottom() + egui::vec2(20., -20. - label.size().y);
        p.rect_filled(
            Rect::from_min_size(at, label.size()).expand2(egui::vec2(10., 6.)),
            5.,
            INK,
        );
        p.galley(at, label, GOLD);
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
