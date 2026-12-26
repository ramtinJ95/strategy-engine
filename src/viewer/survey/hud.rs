use super::{
    GOLD, INK, MUTED, Rect, Survey, Ui,
    controls::{self, Stage},
    egui,
    groups::Pressing,
};
use crate::{
    environment::hour,
    viewer::{
        hud::{self, ACCENT, CANCEL, CLOCK, HOME, INTERFACE, MARGIN, SCENES, VIEW},
        recording::Recorder,
        scenes::{BuiltinScene, Scenes},
    },
};

use controls::{Control, Drawer};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Ask {
    Clear,
    Start,
    Replace,
    Load,
    NewGame,
}

impl Hud {
    pub(super) fn ask(&mut self, ui: &mut Ui, ask: Ask, open: &str, why: &str, yes: &str) -> bool {
        let sure = ui.horizontal_wrapped(|ui| {
            if self.asking != Some(ask) {
                if ui.button(open).clicked() {
                    self.asking = Some(ask);
                }
                return false;
            }
            let keep = ui.button("Keep playing").clicked();
            let sure = ui.button(yes).clicked();
            if keep || sure {
                self.asking = None;
            }
            sure
        });
        ui.colored_label(MUTED, why);
        sure.inner
    }
}

#[derive(Default)]
pub(super) struct Hud {
    pub(super) drawer: Option<Drawer>,
    pub(super) asking: Option<Ask>,
    pub(super) debug_map: bool,
    pub(super) panels: Vec<Rect>,
    pub(super) card: usize,
    pub(super) selection: Option<Rect>,
    pub(super) marks: Vec<super::map::Mark>,
    pub(super) map: Option<(glam::Vec2, f32)>,
    pub(super) pins: Vec<super::pins::Pin>,
    pub(super) roof_points: Option<super::pins::RoofPoints>,
    pub(super) hidden: bool,
    pub(super) looked: std::collections::BTreeSet<String>,
    pub(super) hint_start: Option<f64>,
    stock_height: f32,
    dock_height: f32,
}

pub(super) const CARD_WIDTH: f32 = 352.;
pub(super) const PAD: f32 = 14.;
pub(super) const CARD: [egui::Align2; 4] = [
    egui::Align2::LEFT_BOTTOM,
    egui::Align2::LEFT_TOP,
    egui::Align2::RIGHT_BOTTOM,
    egui::Align2::RIGHT_TOP,
];

fn drawer_look(drawer: Drawer) -> (&'static [egui::Align2], Option<f32>) {
    const RIGHT_BOTTOM: &[egui::Align2] = &[egui::Align2::RIGHT_BOTTOM];
    match drawer {
        Drawer::Clock => (&CLOCK_SPOTS, Some(370.)),
        Drawer::Map => (&[egui::Align2::RIGHT_TOP], None),
        Drawer::Script => (RIGHT_BOTTOM, Some(470.)),
        Drawer::View | Drawer::Overlays | Drawer::Scenario | Drawer::Scenes => {
            (RIGHT_BOTTOM, Some(288.))
        }
    }
}

const CLOCK_SPOTS: [egui::Align2; 3] = [
    egui::Align2::CENTER_TOP,
    egui::Align2::RIGHT_TOP,
    egui::Align2::LEFT_TOP,
];

const NOTICE: [egui::Align2; 3] = [
    egui::Align2::RIGHT_TOP,
    egui::Align2::CENTER_TOP,
    egui::Align2::LEFT_TOP,
];

const PRESSING: usize = 4;

pub(super) fn clear_spot(
    rect: Rect,
    size: egui::Vec2,
    spots: &[egui::Align2],
    keep: usize,
    avoid: &[Rect],
) -> usize {
    let covered = |i: usize| -> f32 {
        let at = spots[i].align_size_within_rect(size, rect);
        avoid
            .iter()
            .map(|r| at.intersect(*r))
            .filter(|r| r.is_positive())
            .map(|r| r.area())
            .sum()
    };
    let best = (0..spots.len())
        .min_by(|&a, &b| covered(a).total_cmp(&covered(b)))
        .unwrap_or(keep);
    if covered(keep) <= covered(best) {
        keep
    } else {
        best
    }
}

pub(super) fn framed(area: egui::Area, ui: &Ui, body: impl FnOnce(&mut Ui)) -> Rect {
    let shown = area.show(ui.ctx(), |ui| {
        hud::style(ui);
        let frame = egui::Frame::NONE.fill(INK).corner_radius(6);
        frame.inner_margin(10).show(ui, body);
    });
    shown.response.rect
}

pub(super) struct Fade(f64);

impl Fade {
    pub fn of(ui: &Ui, start: &mut Option<f64>, seconds: f64) -> Option<Self> {
        let now = ui.input(|i| i.time);
        let left = seconds - (now - *start.get_or_insert(now));
        (left > 0.).then_some(Self(left))
    }

    pub fn opacity(&self) -> f32 {
        (self.0 * 3.).min(1.) as f32
    }

    pub fn repaint(&self, ui: &Ui) {
        let wake = std::time::Duration::from_secs_f64((self.0 - 0.35).max(0.));
        ui.ctx().request_repaint_after(wake);
    }
}

pub(super) fn notice(ui: &Ui, id: egui::Id, rect: Rect, panels: &[Rect]) -> egui::Area {
    let rect = rect.shrink(MARGIN);
    let size = ui
        .ctx()
        .memory(|m| m.area_rect(id))
        .map_or(egui::Vec2::ZERO, |r| r.size());
    let spot = NOTICE[clear_spot(rect, size, &NOTICE, 0, panels)];
    egui::Area::new(id)
        .fixed_pos(spot.pos_in_rect(&rect))
        .pivot(spot)
        .movable(false)
        .fade_in(false)
}

#[derive(Clone)]
pub(super) struct Waits {
    text: String,
    color: egui::Color32,
    missing: Vec<(String, String, crate::PersonId)>,
}

impl Survey {
    pub(super) fn pressing(&self) -> std::sync::Arc<Vec<Pressing>> {
        let places_key = self.places_key();
        if let Some(((cached_places, cached_looked), lines)) = &self.derived.borrow().pressing
            && *cached_places == places_key
            && *cached_looked == self.hud.looked
        {
            return std::sync::Arc::clone(lines);
        }
        let (mut lines, shut_out) = self.strikes();
        lines.extend(self.unseen_breaches());
        lines.extend(shut_out);
        let lines = std::sync::Arc::new(lines);
        self.derived.borrow_mut().pressing = Some((
            (places_key, self.hud.looked.clone()),
            std::sync::Arc::clone(&lines),
        ));
        lines
    }

    pub(super) fn look_at_breaches(&mut self) {
        let breached = &self.live.roads.breached;
        let looks = (self.selected_site()).filter(|id| breached.contains_key(*id));
        let looks = looks.cloned();
        self.hud.looked.retain(|id| breached.contains_key(id));
        self.hud.looked.extend(looks);
    }

    pub(super) fn show_site(&self, id: &str) -> Vec<Control> {
        let mut show = vec![Control::Focus { id: id.into() }];
        if self.site(id).is_some() {
            let id = Some(id.into());
            show.push(Control::Select { id });
        }
        show
    }

    pub(super) fn notice_panel(
        &mut self,
        ui: &Ui,
        id: &str,
        rect: Rect,
        lines: &[Pressing],
        rest: impl FnOnce(&mut Self, &mut Ui),
    ) {
        let area = notice(ui, egui::Id::unique(id), rect, &self.hud.panels);
        let shown = framed(area, ui, |ui| {
            let mut go = Vec::new();
            for line in lines.iter().take(PRESSING) {
                if line.show(ui) {
                    go.clone_from(&line.go);
                }
            }
            if lines.len() > PRESSING {
                let more = format!("{} more", lines.len() - PRESSING);
                ui.colored_label(super::preview::BLOCKED, more);
            }
            rest(self, ui);
            for control in go {
                self.control(control);
            }
        });
        self.hud.panels.push(shown);
    }

    fn waits(&self) -> Option<std::sync::Arc<Waits>> {
        let places_key = self.places_key();
        let rule = self.live.cache.rule();
        let identity = rule.identity.as_deref();
        if let Some(((cached_places, cached_seen, cached_id), cached)) =
            &self.derived.borrow().waits
            && *cached_places == places_key
            && *cached_seen == self.result_seen
            && cached_id.as_deref() == identity
        {
            return cached.as_ref().map(std::sync::Arc::clone);
        }
        let built = self.build_waits().map(std::sync::Arc::new);
        self.derived.borrow_mut().waits = Some((
            (places_key, self.result_seen, identity.map(str::to_owned)),
            built.as_ref().map(std::sync::Arc::clone),
        ));
        built
    }

    fn build_waits(&self) -> Option<Waits> {
        use crate::traffic::TrafficStatus;
        let t = self.live.cache.delivery()?;
        let mut missing = Vec::new();
        let lacks = |site: String, seat: usize| {
            if t.agents[seat].fallen.is_some() {
                format!("{site} stands still · Fallen:")
            } else {
                format!("{site} waits for")
            }
        };
        let alone = |seat: &usize| {
            let a = &t.agents[*seat];
            a.called.is_none() || a.fallen.is_some()
        };
        let waits = t
            .unstaffed()
            .filter(|(.., off)| off.is_empty() || off.iter().any(alone));
        let waits = waits.map(|(order, units, off)| {
            let from = self.site_name(&order.from);
            for seat in off {
                if let Some(who) = t.agents[seat].person.clone().filter(|_| alone(&seat)) {
                    missing.push((lacks(from.clone(), seat), self.carrier_name(seat), who));
                }
            }
            format!("{units} {} at {from} waits for a carrier", order.good)
        });
        for job in t.supply.iter().flat_map(|b| &b.production) {
            for seat in t.waits_for(job) {
                let a = &t.agents[seat];
                if let Some(who) = (a.person.clone()).filter(|_| a.off && alone(&seat)) {
                    let site = self.site_name(&job.process.site);
                    missing.push((lacks(site, seat), self.carrier_name(seat), who));
                }
            }
        }
        for (script, who) in self.left_behind() {
            if !missing.iter().any(|m| m.2 == who)
                && let Some(seat) = t.seat(&who)
            {
                let why = format!("{script} no longer runs · Still off the job");
                missing.push((why, self.carrier_name(seat), who));
            }
        }
        let held_up = t.holds_up();
        let mut shortfall_cache: Option<Option<String>> = None;
        let mut unserved_cache: Option<Option<String>> = None;
        let text = if let Some(id) = held_up {
            format!("{} is held up · Send them elsewhere", self.carrier_name(id))
        } else if let Some(waits) = waits {
            waits
        } else if self.live.cache.hauling().is_none() {
            return None;
        } else {
            let short = matches!(
                t.status,
                TrafficStatus::Running | TrafficStatus::Complete | TrafficStatus::Shortage
            )
            .then(|| {
                shortfall_cache
                    .get_or_insert_with(|| self.shortfall())
                    .clone()
            })
            .flatten();
            if let Some(short) = short {
                short
            } else if !missing.is_empty() {
                String::new()
            } else {
                match t.status {
                    TrafficStatus::Running => return None,
                    TrafficStatus::Shortage => (self.live.works())
                        .find(|b| b.phase == crate::traffic::build::Phase::Gathers)
                        .map(|b| {
                            format!("{} · {}", self.job_name(&b.work), self.work_sign(b).says())
                        })
                        .or_else(|| {
                            let row = t.stopped(t.supply.as_deref()?.waits(t)?);
                            let why =
                                crate::viewer::format::cause(&row, true, |id| self.site_name(id));
                            let site = self.site_name(row.site?);
                            Some(format!("{site} waits for {} · {why}", row.good))
                        })
                        .unwrap_or_else(|| "Delivery short of supplies".into()),
                    TrafficStatus::Stalled => "Delivery blocked".into(),
                    TrafficStatus::Complete => {
                        let unserved = unserved_cache
                            .get_or_insert_with(|| self.unserved())
                            .clone();
                        if let Some(unserved) = unserved {
                            unserved
                        } else if self.result_seen {
                            return None;
                        } else {
                            "Delivery complete".into()
                        }
                    }
                }
            }
        };
        let color = if t.status == TrafficStatus::Complete
            && shortfall_cache
                .get_or_insert_with(|| self.shortfall())
                .is_none()
            && unserved_cache
                .get_or_insert_with(|| self.unserved())
                .is_none()
        {
            ACCENT
        } else {
            GOLD
        };
        if held_up.is_some() {
            missing.clear();
        }
        Some(Waits {
            text,
            color,
            missing,
        })
    }

    pub(super) fn delivery_notice(&mut self, ui: &Ui, rect: Rect) {
        if self.hud.drawer.is_some() {
            return;
        }
        let (pressing, waits) = (self.pressing(), self.waits());
        if pressing.is_empty() && waits.is_none() {
            return;
        }
        self.notice_panel(ui, "delivery status", rect, &pressing, |s, ui| {
            ui.set_max_width(rect.width() - CARD_WIDTH - 3. * MARGIN - 20.);
            let Some(waits) = waits else { return };
            if !waits.text.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(waits.color, &waits.text);
                    if ui.button("Orders").clicked() {
                        s.toggle(Drawer::Scenario);
                    }
                });
            }
            for (site, name, id) in &waits.missing {
                ui.horizontal(|ui| {
                    ui.colored_label(GOLD, site);
                    if ui.button(name).clicked() {
                        s.control(Control::SelectCarrier { id: id.clone() });
                    }
                });
            }
        });
    }

    pub(super) fn way_back(&mut self, ui: &Ui, rect: Rect) {
        let Some(fade) = Fade::of(ui, &mut self.hud.hint_start, 4.) else {
            return;
        };
        let area = egui::Area::new(egui::Id::unique("way back"))
            .fixed_pos(rect.shrink(2. * MARGIN).center_bottom())
            .pivot(egui::Align2::CENTER_BOTTOM)
            .interactable(false)
            .fade_in(false);
        framed(area, ui, |ui| {
            ui.set_opacity(fade.opacity());
            let keys = [INTERFACE, CANCEL].map(hud::Binding::name).join(" or ");
            ui.label(format!("{keys} brings the interface back"));
        });
        fade.repaint(ui);
    }

    fn toggle(&mut self, drawer: Drawer) {
        let panel = (self.hud.drawer != Some(drawer)).then_some(drawer);
        self.control(Control::Drawer { panel });
    }
}

fn strip(panel: egui::Panel, ui: &mut Ui, height: f32, draw: impl FnOnce(&mut Ui)) {
    panel
        .exact_size(height)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::NONE.fill(INK))
        .show(ui, |ui| {
            hud::strip_style(ui);
            let rect = ui.max_rect().shrink2(egui::vec2(MARGIN, 0.));
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                draw,
            );
        });
}

fn clock(minute: u16) -> String {
    let light = match minute {
        330..480 => "Dawn",
        480..690 => "Morning",
        690..750 => "Noon",
        750..960 => "Afternoon",
        960..1110 => "Dusk",
        _ => "Night",
    };
    format!("{} · {light}", hour(minute))
}

impl Survey {
    fn stock(&self, ui: &mut Ui) -> Option<f32> {
        let board = self.live.cache.hauling().and_then(|t| t.supply.as_ref());
        let Some(board) = board else {
            ui.add(egui::Label::new(&self.title).truncate());
            return None;
        };
        let roles = self.live.cache.roles();
        let height = ui.text_style_height(&egui::TextStyle::Body);
        ui.spacing_mut().interact_size.y = height;
        let measured = ui
            .horizontal_wrapped(|ui| {
                for good in crate::roles::goods() {
                    let keeps = |id: &str| {
                        let mut at = roles.iter().filter(|(site, _)| *site == id);
                        at.any(|(_, role)| role.entry().keeps.contains(&good.id))
                    };
                    let mut kept = (board.stock.iter())
                        .filter(|b| b.good == good.id && keeps(&b.site))
                        .peekable();
                    let starts = |(id, role): &(&str, crate::Role)| {
                        keeps(id) && role.entry().stock.iter().any(|a| a.good == good.id)
                    };
                    if kept.peek().is_none() && !roles.iter().any(starts) {
                        continue;
                    }
                    let units: u32 = kept.map(|b| b.units).sum();
                    // Keep each good with its count when the stock strip wraps.
                    let strong = ui.visuals().strong_text_color();
                    let (name_galley, count_galley) = ui.fonts_mut(|fonts| {
                        (
                            fonts.layout_no_wrap(
                                good.name.clone(),
                                egui::FontId::proportional(hud::BODY),
                                MUTED,
                            ),
                            fonts.layout_no_wrap(
                                units.to_string(),
                                egui::FontId::monospace(hud::BODY),
                                strong,
                            ),
                        )
                    });
                    let width =
                        name_galley.size().x + count_galley.size().x + ui.spacing().item_spacing.x;
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, height),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(egui::Label::new(name_galley).extend());
                            ui.add(egui::Label::new(count_galley).extend())
                                .on_hover_text(format!("{units} {} in storage", good.id));
                        },
                    );
                    ui.add_space(6.);
                }
            })
            .response
            .rect
            .height();
        (measured > 0.).then_some(measured)
    }

    fn compass(&mut self, ui: &mut Ui) {
        let (r, needle) = ui.allocate_exact_size(egui::vec2(34., 36.), egui::Sense::click());
        let p = ui.painter();
        let c = r.center();
        let camera = self.navigation.camera();
        let north = camera.project(glam::Vec3::NEG_Z) - camera.project(glam::Vec3::ZERO);
        let d = egui::vec2(north.x, north.y).normalized();
        let w = egui::vec2(-d.y, d.x) * 3.5;
        p.circle_stroke(c, 14., egui::Stroke::new(1., MUTED));
        for (v, color) in [(d, ACCENT), (-d, MUTED)] {
            p.add(egui::Shape::convex_polygon(
                vec![c + v * 12., c - w, c + w],
                color,
                egui::Stroke::NONE,
            ));
        }
        if ui
            .add(
                egui::Button::new("Map")
                    .selected(self.hud.drawer == Some(Drawer::Map))
                    .min_size(egui::vec2(52., 32.)),
            )
            .clicked()
            || needle.on_hover_text("North · Open map").clicked()
        {
            self.toggle(Drawer::Map);
        }
        if ui
            .add(egui::Button::new(HOME.name()).min_size(egui::vec2(60., 32.)))
            .on_hover_text(HOME.label("Return to settlement"))
            .clicked()
        {
            self.control(Control::Home {});
        }
    }

    pub(in crate::viewer) fn strips(
        &mut self,
        ui: &mut Ui,
        recording: &mut Recorder,
        profiler: &mut crate::viewer::Profiler,
        sound: &mut crate::viewer::sound::Sound,
        scenes: Option<&Scenes>,
    ) -> Option<BuiltinScene> {
        let debug = profiler.enabled();
        hud::style(ui);
        self.navigation.wheel.begin(ui.ctx());
        self.panel = None;
        self.brush = None;
        self.hud.panels.clear();
        let first = ui.ctx().current_pass_index() == 0;
        let keys = first && ui.memory(|m| m.focused().is_none());
        if keys && ui.input(|i| INTERFACE.hit(i)) {
            let shown = self.hud.hidden;
            self.control(Control::Interface { shown });
        }
        if keys && ui.input(|i| HOME.hit(i)) {
            self.control(Control::Home {});
        }
        if self.hud.hidden {
            if keys && !self.busy() && !self.live.committing() {
                self.playback
                    .clock_keys(ui, &mut (&mut self.live, &mut self.toast), recording);
            }
            return None;
        }
        if first {
            crate::viewer::controls::keys(ui, self);
            if ui.input(|i| CLOCK.hit(i)) {
                self.toggle(Drawer::Clock);
            }
            if ui.input(|i| VIEW.hit(i)) {
                self.toggle(Drawer::View);
            }
        }
        let body_height = ui.text_style_height(&egui::TextStyle::Body);
        // A package title is not a stock block: its truncated label can have
        // different metrics, and must never drive stock reflow or discards.
        let stock_height = self
            .live
            .cache
            .hauling()
            .and_then(|t| t.supply.as_ref())
            .map_or(body_height, |_| self.hud.stock_height.max(body_height));
        strip(
            egui::Panel::top("status"),
            ui,
            (stock_height + 4.).max(66.),
            |ui| {
                let r = ui.max_rect();
                let stock = Rect::from_min_max(
                    egui::pos2(r.left(), r.center().y - stock_height * 0.5),
                    r.center_bottom() - egui::vec2(203., 0.),
                );
                let shown = ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(stock)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |ui| self.stock(ui),
                );
                // Centre the whole wrapped block, not just its first row. If data
                // needs more height, reserve it before projecting the world below.
                if let Some(height) = shown.inner
                    && height != stock_height
                {
                    self.hud.stock_height = height;
                    ui.ctx()
                        .request_discard("fit the complete stock block in the status strip");
                }
                let center = Rect::from_center_size(r.center(), egui::vec2(392., r.height()));
                // Fine rules separate status, transport and navigation without
                // turning each action into another dark tile.
                for x in [center.left() - 7., r.right() - 174.] {
                    ui.painter().line_segment(
                        [
                            egui::pos2(x, r.top() + 20.),
                            egui::pos2(x, r.bottom() - 20.),
                        ],
                        egui::Stroke::new(1., hud::RULE),
                    );
                }
                ui.scope_builder(egui::UiBuilder::new().max_rect(center), |ui| {
                    let now = self.environment();
                    let mut label = egui::text::LayoutJob::default();
                    let line = |size, color| {
                        egui::TextFormat::simple(egui::FontId::proportional(size), color)
                    };
                    let text = ui.visuals().text_color();
                    let hour = CLOCK.label(&clock(now.minute()));
                    label.append(&hour, 0., line(hud::BODY, text));
                    let aside =
                        (self.thinking().map(str::to_owned)).or_else(|| now.aside(self.advances()));
                    if let Some(aside) = &aside {
                        label.append(&format!("\n{aside}"), 0., line(hud::SMALL, ACCENT));
                    }
                    label.halign = egui::Align::Center;
                    let height = if aside.is_some() { 44. } else { 34. };
                    let button = egui::Button::new(label);
                    if ui
                        .add_sized(
                            [152., height],
                            button.selected(self.hud.drawer == Some(Drawer::Clock)),
                        )
                        .on_hover_text(CLOCK.label("Time, light and air"))
                        .clicked()
                    {
                        self.toggle(Drawer::Clock);
                    }
                    ui.add_enabled_ui(!self.busy() && !self.live.committing(), |ui| {
                        self.playback.clock_controls(
                            ui,
                            &mut (&mut self.live, &mut self.toast),
                            recording,
                        );
                        if let Some(rate) = self.playback.rate_button(ui) {
                            self.control(Control::Speed { rate });
                        }
                    });
                });
                let right =
                    Rect::from_min_max(r.right_top() - egui::vec2(166., 0.), r.right_bottom());
                ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
                    self.compass(ui)
                });
            },
        );
        let dock_height = self.hud.dock_height.max(72.);
        strip(egui::Panel::bottom("build dock"), ui, dock_height, |ui| {
            let r = ui.max_rect();
            let tools = Rect::from_min_max(r.right_top() - egui::vec2(270., 0.), r.right_bottom());
            ui.painter().line_segment(
                [
                    egui::pos2(tools.left() - 4., r.top() + MARGIN),
                    egui::pos2(tools.left() - 4., r.bottom() - MARGIN),
                ],
                egui::Stroke::new(1., hud::RULE),
            );
            // A fixed tools column leaves wrapping build controls a disjoint region.
            // Start with one button-high row, independent of the previous panel height,
            // so resizing back to a wide window also restores the original framing.
            let build = Rect::from_min_max(
                r.left_top() + egui::vec2(0., MARGIN),
                egui::pos2(
                    tools.left() - ui.spacing().item_spacing.x,
                    r.top() + MARGIN + 40.,
                ),
            );
            let built = ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(build)
                    .layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true)),
                |ui| {
                    if !self.live.roads.lines.is_empty() || self.live.locked.is_some() {
                        ui.add_enabled_ui(!self.busy() && !self.live.committing(), |ui| {
                            self.build_bar(ui)
                        });
                    }
                },
            );
            let needed = (built.response.rect.height() + 2. * MARGIN).max(72.);
            if needed != dock_height {
                self.hud.dock_height = needed;
                ui.ctx()
                    .request_discard("fit the wrapped build dock before laying out the valley");
            }
            // Lay out in reading order so Tab follows the visible dock.
            ui.scope_builder(egui::UiBuilder::new().max_rect(tools), |ui| {
                for (drawer, name) in [
                    (Drawer::Overlays, "Overlays".to_owned()),
                    (Drawer::View, VIEW.label("View")),
                    match self.kits.is_empty() {
                        true => (Drawer::Scenario, "Scenario".to_owned()),
                        false => (Drawer::Scenes, SCENES.label("Scenes")),
                    },
                ] {
                    if ui
                        .add_enabled(
                            drawer != Drawer::Scenario || self.entrances.len() >= 2,
                            egui::Button::new(&name)
                                .selected(self.hud.drawer == Some(drawer))
                                .min_size(egui::vec2(86., 40.)),
                        )
                        .on_disabled_hover_text("Connect two buildings for a delivery")
                        .on_hover_text(name)
                        .clicked()
                    {
                        self.toggle(drawer);
                    }
                }
            });
        });
        let rect = ui.available_rect_before_wrap().shrink(MARGIN);
        self.hud.debug_map = debug && self.hud.drawer != Some(Drawer::Map);
        if debug {
            let panel = popup(
                ui,
                "development",
                rect.left_top(),
                egui::Align2::LEFT_TOP,
                310.,
                rect.height(),
                |ui| {
                    ui.heading(&self.title);
                    if let Some(s) = &self.status {
                        ui.label(format!(
                            "{} m · Save {} · {:.1}, {:.1}",
                            s.side, s.revision, s.requested[0], s.requested[1]
                        ));
                    }
                    if self.hud.debug_map {
                        let _ = self.overview(ui, 180.);
                        ui.allocate_space(egui::vec2(210., 62.));
                    }
                    if self.valley.is_some() {
                        self.valley_controls(ui);
                    }
                    if let Some(t) = self.live.cache.hauling() {
                        self.playback.traffic_status(ui, t, self.live.committing());
                        if self.hud.drawer != Some(Drawer::Scenario) {
                            let enabled = !self.busy() && self.live.idle();
                            let names = self.names();
                            if let Some(control) =
                                (self.playback).supply_controls(ui, &self.live, enabled, &names)
                            {
                                self.control(control);
                            }
                        }
                    }
                },
            );
            self.hud.panels.push(panel);
        }
        let mut switch = None;
        if let Some(drawer) = self.hud.drawer {
            let (spots, width) = drawer_look(drawer);
            let mut avoid = self.hud.panels.clone();
            avoid.extend(self.hud.selection);
            let place = |size| spots[clear_spot(rect, size, spots, 0, &avoid)];
            let last = ui.ctx().memory(|m| m.area_rect(popup_id(drawer)));
            let pivot = place(last.map_or(egui::Vec2::ZERO, |r| r.size()));
            let width = width.unwrap_or_else(|| super::map::width(rect.width()));
            let panel = popup(
                ui,
                drawer,
                pivot.pos_in_rect(&rect),
                pivot,
                width,
                rect.height(),
                |ui| match drawer {
                    Drawer::Clock => {
                        ui.spacing_mut().item_spacing.y = 4.;
                        let _refresh = controls::environment(ui, self);
                        sound.rows(ui);
                    }
                    Drawer::Map => {
                        if let Some(place) = self.map_panel(ui) {
                            self.control(Control::GoTo { place });
                        }
                    }
                    Drawer::View => {
                        if scenes.is_some()
                            && ui
                                .button(SCENES.label("Scenes"))
                                .on_hover_text("The Terrace and every kit side by side")
                                .clicked()
                        {
                            self.toggle(Drawer::Scenes);
                            // This drawer is drawn already; show the next.
                            ui.ctx().request_discard("scenes replace the view drawer");
                        }
                        if ui
                            .add(egui::Button::new(hud::STATS.label("Developer")).selected(debug))
                            .on_hover_text(
                                hud::STATS.label("Region grid, delivery ledger and timings"),
                            )
                            .clicked()
                        {
                            profiler.toggle();
                            self.hud.drawer = None;
                            ui.ctx().request_repaint();
                        }
                        if ui
                            .button(INTERFACE.label("Hide interface"))
                            .on_hover_text(INTERFACE.label("Show only the valley"))
                            .clicked()
                        {
                            self.control(Control::Drawer { panel: None });
                            self.control(Control::Interface { shown: false });
                        }
                        controls::graphics(ui, self);
                        if self.live.roads.draft.is_none()
                            && ui
                                .add_enabled(
                                    self.live.roads.undo_depth > 0
                                        && !self.busy()
                                        && !self.live.committing(),
                                    egui::Button::new(hud::UNDO.label("Undo layout")),
                                )
                                .on_hover_text(hud::UNDO.label("Undo the last layout change"))
                                .clicked()
                        {
                            self.undo_action();
                        }
                        Self::camera_help(ui);
                    }
                    Drawer::Scenes => {
                        ui.heading("Scenes");
                        switch = scenes.and_then(|s| s.menu(ui, self.ready()));
                        if let Some(error) = &self.live.error {
                            ui.colored_label(GOLD, self.with_names(error));
                        }
                    }
                    Drawer::Overlays => {
                        ui.heading("Overlays");
                        for (id, name) in std::iter::once((None, "None")).chain(
                            crate::viewer::heatmap::choices().map(|(id, name)| (Some(id), name)),
                        ) {
                            let clear = id.is_none();
                            let other = self.sighted().is_some() || self.reports.shown;
                            let on = self.heatmap() == id && !(clear && other);
                            if ui.selectable_label(on, name).clicked() {
                                if clear {
                                    self.control(controls::Control::Sight { viewer: None });
                                    self.control(controls::Control::Reports { shown: false });
                                }
                                self.control(controls::Control::Heatmap {
                                    field: id.map(str::to_owned),
                                });
                                self.hud.drawer = None;
                            }
                        }
                        let sight = self.sight_row(ui);
                        if let Some(control) = sight.or(self.reports_row(ui)) {
                            self.control(control);
                            self.hud.drawer = None;
                        }
                    }
                    Drawer::Script => self.script_panel(ui),
                    Drawer::Scenario => {
                        ui.set_min_height(216.);
                        ui.heading("Scenario");
                        if self.entrances.len() >= 2 {
                            ui.add_enabled_ui(!self.busy() && self.live.idle(), |ui| {
                                self.delivery_controls(ui)
                            });
                        }
                        if ui
                            .button("Crew script…")
                            .on_hover_text("The rule that decides what crews carry")
                            .clicked()
                        {
                            self.toggle(Drawer::Script);
                            // This drawer is drawn already; show the next.
                            ui.ctx()
                                .request_discard("the script replaces the scenario drawer");
                        }
                        self.losses_menu(ui);
                        ui.add_enabled_ui(!self.busy(), |ui| {
                            self.save_controls(ui);
                            self.game_controls(ui);
                        });
                        if let Some(error) = &self.live.error {
                            ui.colored_label(GOLD, self.with_names(error));
                        }
                    }
                },
            );
            if place(panel.size()) != pivot {
                ui.ctx().request_discard("drawer opens clear of the card");
            }
            self.hud.panels.push(panel);
        }
        switch
    }
}

pub(in crate::viewer) fn waiting<T>(
    ui: &mut Ui,
    drawer: Drawer,
    menu: impl FnOnce(&mut Ui) -> T,
) -> Option<T> {
    hud::style(ui);
    strip(egui::Panel::top("status"), ui, 66., |_| {});
    strip(egui::Panel::bottom("build dock"), ui, 72., |_| {});
    let rect = ui.available_rect_before_wrap().shrink(MARGIN);
    let mut out = None;
    popup(
        ui,
        drawer,
        rect.right_bottom(),
        egui::Align2::RIGHT_BOTTOM,
        288.,
        rect.height(),
        |ui| {
            ui.heading(if drawer == Drawer::Scenes {
                "Scenes"
            } else {
                "Scenario"
            });
            out = Some(menu(ui));
        },
    );
    out
}

fn popup_id(id: impl std::hash::Hash + std::fmt::Debug) -> egui::Id {
    egui::Id::unique(("live drawer", id))
}

fn popup(
    ui: &Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    at: egui::Pos2,
    pivot: egui::Align2,
    width: f32,
    height: f32,
    draw: impl FnOnce(&mut Ui),
) -> Rect {
    egui::Area::new(popup_id(id))
        .fixed_pos(at)
        .pivot(pivot)
        .movable(false)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            hud::style(ui);
            egui::Frame::NONE
                .fill(INK)
                .corner_radius(8)
                .inner_margin(PAD)
                .show(ui, |ui| {
                    ui.set_width(width);
                    // A previous, shorter layout must not cap the next one.
                    ui.set_max_height(height - 2. * PAD);
                    egui::ScrollArea::vertical()
                        .max_height(height - 2. * PAD)
                        .show(ui, draw);
                });
        })
        .response
        .rect
}

#[cfg(test)]
mod tests {
    use super::{CARD, CLOCK_SPOTS, Rect, clear_spot, egui};

    #[test]
    fn card_moves_only_when_the_selection_is_under_it() {
        let scene = Rect::from_min_size(egui::pos2(0., 66.), egui::vec2(1160., 602.));
        let card = egui::vec2(352., 190.);
        let bakery = Rect::from_min_max(egui::pos2(150., 345.), egui::pos2(280., 500.));
        let left_top = clear_spot(scene, card, &CARD, 0, &[bakery]);
        assert_eq!(CARD[left_top], egui::Align2::LEFT_TOP);
        // Nothing under the card: it stays, even where it would not start.
        assert_eq!(clear_spot(scene, card, &CARD, left_top, &[]), left_top);
        assert_eq!(clear_spot(scene, card, &CARD, 0, &[]), 0);
        // A drawer and the selection both on the left send it right.
        let drawer = Rect::from_min_size(scene.left_top(), egui::vec2(340., 200.));
        let spot = clear_spot(scene, card, &CARD, 0, &[bakery, drawer]);
        assert!(CARD[spot].x() == egui::Align::Max, "{:?}", CARD[spot]);
        // In the smallest window the time panel goes beside a card.
        let scene = Rect::from_min_size(egui::pos2(16., 82.), egui::vec2(758., 420.));
        let panel = egui::vec2(398., 284.);
        for corner in [egui::Align2::LEFT_BOTTOM, egui::Align2::RIGHT_BOTTOM] {
            let card = corner.align_size_within_rect(card, scene);
            let spot = CLOCK_SPOTS[clear_spot(scene, panel, &CLOCK_SPOTS, 0, &[card])];
            let panel = spot.align_size_within_rect(panel, scene);
            assert!(!panel.intersects(card), "{spot:?}");
        }
    }
}
