use super::{
    Action, GOLD, INK, MUTED, Survey, Ui,
    controls::{self, Control, Stage},
    egui,
};
use crate::harm::Target;
use crate::viewer::format::plural;
use crate::viewer::hud::{self, APPLY, BACK, CANCEL, MOVE, ROTATE, TURN, UNDO, VACATE};
use crate::{
    Role, Side,
    regions::{
        RefitSite, SiteEdit,
        view::{Drawn, SiteTool},
    },
    traffic::walk::Place,
};
use std::borrow::Cow;

fn refit(
    id: &str,
    previous: Option<&RefitSite>,
    door: Option<Side>,
    turn: Option<f64>,
    size: Option<[f64; 2]>,
    role: Option<Role>,
) -> Action {
    Action::PreviewSite {
        ordered: false,
        edit: SiteEdit::RefitSite(RefitSite {
            id: id.into(),
            door: door.or_else(|| previous?.door),
            turn: turn.or_else(|| previous?.turn),
            size: size.or_else(|| previous?.size),
            role: role.or_else(|| previous?.role),
        }),
    }
}

pub(super) const STEP: f64 = 15.;

#[derive(Clone, Copy)]
enum Rotate {
    Door,
    Step,
    To(f64),
}

impl Rotate {
    fn from(self, door: Side, turn: f64) -> (Side, f64) {
        match self {
            Self::Door => (Side::facing(door.normal().perp()), turn),
            Self::Step => {
                let next = ((turn / STEP).floor() + 1.) * STEP;
                (door, if next >= 180. { next - 360. } else { next })
            }
            Self::To(turn) => (door, turn),
        }
    }
}

fn angle(ui: &mut Ui, door: Side, turn: f64) -> Option<Rotate> {
    let faces = controls::compass(door, turn);
    let mut to = faces;
    let field = egui::DragValue::new(&mut to)
        .range(-360. ..=720.)
        .speed(0.5)
        .max_decimals(1)
        .suffix("°");
    let hint = format!("Turn the building · {} by {}°", TURN.name(), STEP);
    let changed = ui.add(field).on_hover_text(hint).changed() && to != faces;
    // Whole tenths, so a full circle comes back to the same angle.
    let tenths = ((turn + to - faces) * 10.).round() + 1800.;
    changed.then_some(Rotate::To((tenths.rem_euclid(3600.) - 1800.) / 10.))
}

fn refit_controls(ui: &mut Ui, id: &str, staged: Option<&RefitSite>) -> Option<Action> {
    let mut action = None;
    ui.menu_button("Size", |ui| {
        ui.label("Width × depth (m)");
        for x in 4..=6 {
            ui.horizontal(|ui| {
                for z in 4..=6 {
                    if ui.button(format!("{x} × {z}")).clicked() {
                        action = Some(refit(
                            id,
                            staged,
                            None,
                            None,
                            Some([x.into(), z.into()]),
                            None,
                        ));
                        ui.close();
                    }
                }
            });
        }
    });
    action
}

fn role_menu(
    ui: &mut Ui,
    id: &str,
    now: Option<Role>,
    staged: Option<&RefitSite>,
    block: Option<&str>,
) -> Option<Action> {
    let mut action = None;
    ui.add_enabled_ui(block.is_none(), |ui| {
        ui.menu_button("Role", |ui| {
            for role in Role::all().filter(|r| Some(*r) != now) {
                if ui
                    .button(format!("Make it a {}", role.entry().name.to_lowercase()))
                    .on_hover_text(&role.entry().purpose)
                    .clicked()
                {
                    action = Some(refit(id, staged, None, None, None, Some(role)));
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text("Fit the building for another use")
        .on_disabled_hover_text(block.unwrap_or_default());
    });
    action
}

impl Survey {
    pub(super) fn cancel_site(&mut self) {
        self.set_refitting(false);
        self.live.roads.tool = None;
        self.live.clear_feedback();
    }

    pub(super) fn can_move(&self, id: &str) -> bool {
        self.entrances.iter().any(|name| name == id)
            && !self
                .live
                .cache
                .delivery()
                .is_some_and(|t| t.site_in_use(id))
    }

    fn whole(&self, id: &str) -> bool {
        (self.live.cache.loaded_site(id)).is_none_or(|site| site.broken.is_empty())
    }

    fn begin_move(&mut self, id: String, offset: glam::DVec2) {
        if self.can_move(&id) && !self.whole(&id) {
            self.live.clear_feedback();
            self.live.error = Some(crate::regions::built_anew(&id));
        } else if self.can_move(&id) {
            self.live.clear_feedback();
            self.live.roads.tool = Some(SiteTool::Move {
                id,
                offset,
                square: true,
            });
        }
    }

    fn assigned(&self, id: &str) -> Option<Cow<'static, str>> {
        use crate::traffic::Bound;
        if !self.can_move(id) {
            return Some("Busy with a delivery or production".into());
        }
        match self.live.cache.delivery()?.keeps(id).err()? {
            Bound::Busy => Some("Busy with a delivery or production".into()),
            Bound::Assigned => Some("Still assigned to a delivery".into()),
        }
    }

    fn vacate_block(&self, id: &str) -> Option<Cow<'static, str>> {
        if let Some(reason) = self.assigned(id) {
            Some(reason)
        } else if self.entrances.len() <= 1 {
            Some("Keep one building".into())
        } else {
            None
        }
    }

    fn tool_actions(&mut self, ui: &mut Ui) {
        self.wall_choices(ui);
        self.crossing_choices(ui);
        if matches!(self.live.roads.tool, Some(SiteTool::Gate { .. })) {
            ui.label("Click a wall · Rings mark where a road points at it");
        }
        if self.live.roads.draft.is_some() {
            self.width_choices(ui, None);
        }
        ui.horizontal(|ui| {
            if let Some(points) = &self.live.roads.draft {
                let n = points.len();
                if ui
                    .add_enabled(n >= 2, egui::Button::new(APPLY.label("Finish")))
                    .on_hover_text(APPLY.label("Finish drawing this road"))
                    .clicked()
                {
                    let error = self.live.finish_road().err();
                    self.set_error(error);
                }
                if ui
                    .add_enabled(n > 0, egui::Button::new(BACK.label("Back")))
                    .on_hover_text(BACK.label("Remove last point"))
                    .clicked()
                {
                    self.point_back();
                }
            } else if self.barrier_tool() {
                if let Some(SiteTool::Wall { points, .. }) = &self.live.roads.tool
                    && ui
                        .add_enabled(!points.is_empty(), egui::Button::new(BACK.label("Back")))
                        .on_hover_text(BACK.label("Remove last point"))
                        .clicked()
                {
                    self.point_back();
                }
            } else {
                let preview = self.live.roads.preview.as_ref();
                let center = preview.and_then(|p| match p.edit {
                    SiteEdit::PlaceSite { center, .. } | SiteEdit::MoveSite { center, .. } => {
                        Some(center)
                    }
                    _ => None,
                });
                let stands = preview.and_then(|p| {
                    let site = p.plan.as_ref()?;
                    Some((site.door?, site.turn))
                });
                if ui
                    .add_enabled(center.is_some(), egui::Button::new(ROTATE.label("Rotate")))
                    .on_hover_text(ROTATE.label("Door to the next wall"))
                    .on_disabled_hover_text("Point at the site first")
                    .clicked()
                    && let Some(center) = center
                {
                    self.live.error = self.aim_site(center, Some(Rotate::Door), false).err();
                }
                if let (Some(center), Some((door, turn))) = (center, stands)
                    && let Some(to) = angle(ui, door, turn)
                {
                    self.live.error = self.aim_site(center, Some(to), false).err();
                }
            }
            if ui
                .button(CANCEL.label("Cancel"))
                .on_hover_text(CANCEL.label("Cancel tool"))
                .clicked()
            {
                self.live.roads.draft = None;
                self.cancel_site();
            }
        });
    }

    pub(super) fn selection(&mut self, ui: &Ui, rect: egui::Rect) -> egui::Rect {
        let tool = self.live.roads.tool.is_some() || self.live.roads.draft.is_some();
        if !tool
            && self.selected_site().is_none()
            && self.live.roads.selected.is_none()
            && self.carrier().is_none()
            && self.chosen().is_empty()
            && self.cutaway.is_none()
        {
            return egui::Rect::NOTHING;
        }
        let corner = super::hud::CARD[self.hud.card];
        let room = rect.height() - 2. * hud::MARGIN - 24.;
        egui::Area::new(egui::Id::unique("selection"))
            .pivot(corner)
            .fixed_pos(corner.pos_in_rect(&rect.shrink(hud::MARGIN)))
            .movable(false)
            .fade_in(false)
            .show(ui.ctx(), |ui| {
                hud::style(ui);
                egui::Frame::NONE
                    .fill(INK)
                    .corner_radius(8)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(super::hud::CARD_WIDTH - 24.);
                        ui.spacing_mut().interact_size.y = 32.;
                        ui.set_max_height(room);
                        egui::ScrollArea::vertical()
                            .max_height(room)
                            .show(ui, |ui| {
                                if tool {
                                    ui.add_enabled_ui(
                                        !self.busy() && !self.live.committing(),
                                        |ui| self.tool_actions(ui),
                                    );
                                    return;
                                }
                                ui.add_enabled_ui(
                                    !self.busy()
                                        && (!self.live.preparing() || self.live.roads.checking),
                                    |ui| {
                                        let shown = self.selected_site();
                                        let shown = shown.or(self.live.roads.selected.as_ref());
                                        if let Some(id) = shown.cloned()
                                            && self.exhibit(&id).is_some()
                                        {
                                            self.kit_card(ui, &id);
                                        } else if let Some(id) = self.selected_site().cloned() {
                                            self.building_controls(ui, &id);
                                        } else if let Some(id) = self.live.roads.selected.clone() {
                                            self.road_card(ui, &id);
                                        } else if let Some(id) = self.carrier() {
                                            self.carrier_card(ui, id);
                                        } else if !self.chosen().is_empty() {
                                            self.group_card(ui);
                                        }
                                        if let Some(command) = controls::lower_other_roof(ui, self)
                                        {
                                            self.control(command);
                                        }
                                    },
                                );
                            });
                    });
            })
            .response
            .rect
    }

    fn kit_card(&mut self, ui: &mut Ui, id: &str) {
        let Some(kit) = self.exhibit(id) else { return };
        let (name, at) = (kit.name.clone(), kit.name.clone());
        let facts = kit.facts.clone();
        self.card_title(ui, name);
        egui::Grid::new("kit").spacing([18., 6.]).show(ui, |ui| {
            for (label, value) in facts {
                ui.colored_label(MUTED, label);
                ui.colored_label(egui::Color32::WHITE, value);
                ui.end_row();
            }
        });
        let mut control = None;
        ui.horizontal(|ui| {
            if ui.button("Go to").clicked() {
                control = Some(Control::GoTo { place: at });
            }
            control = controls::roof_button(ui, self, id).or(control.take());
        });
        if let Some(control) = control {
            self.control(control);
        }
    }

    pub(super) fn card_title(&mut self, ui: &mut Ui, title: String) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(CANCEL.label("Dismiss"))
                    .on_hover_text(format!("{} or right-click", CANCEL.name()))
                    .clicked()
                {
                    self.control(self.dismiss());
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let title = egui::RichText::new(title).heading();
                    ui.add(egui::Label::new(title.color(egui::Color32::WHITE)).wrap());
                });
            });
        });
    }

    fn building_controls(&mut self, ui: &mut Ui, id: &str) {
        if let Some(name) = self.work_name(id) {
            self.card_title(ui, name);
            if let Some(control) = self.work_rows(ui, Some(id)) {
                self.control(control);
            }
            return;
        }
        if self.is_barrier(id) {
            return self.barrier_controls(ui, id);
        }
        if self.is_prop(id) {
            return self.prop_controls(ui, id);
        }
        self.card_title(ui, self.site_name(id));
        let Some(site) = self.live.cache.loaded_site(id) else {
            ui.label("Outside the loaded area");
            return;
        };
        let staged = self
            .live
            .roads
            .preview
            .as_ref()
            .and_then(|p| match &p.edit {
                SiteEdit::RefitSite(fit) => Some(fit),
                _ => None,
            });
        let linking = matches!(
            self.live.roads.preview.as_ref().map(|p| &p.edit),
            Some(SiteEdit::ConnectSite { .. })
        );
        let role = self.live.role(id);
        let mut action = None;
        let mut control = None;
        let mut falling = Vec::new();
        let mut moving = false;
        let mut cancel = false;
        let mut rotate = None;
        let mut apply = false;
        let mut marked = None;
        if self.entrances.iter().any(|name| name == id) {
            let enabled = self.can_move(id);
            let connected = !site.disconnected;
            let whole = self.whole(id);
            let loses = self.loses(id, true);
            if let Some(state) = super::barriers::state(site) {
                ui.colored_label(GOLD, state);
            }
            self.harm_lines(ui, id);
            ui.colored_label(
                if connected { MUTED } else { GOLD },
                match self.live.roads.reaches.get(id) {
                    _ if !connected => "No path to a road · Carriers cannot come".into(),
                    Some(&n) if n > 0 => {
                        format!("On the road · Reaches {n} building{}", plural(n))
                    }
                    _ => "On the road · Reaches no other building".into(),
                },
            );
            if linking {
                ui.horizontal(|ui| {
                    apply = ui
                        .button(APPLY.label("Apply"))
                        .on_hover_text(APPLY.label("Apply changes or click in the scene"))
                        .clicked();
                    cancel = ui
                        .button(CANCEL.label("Cancel"))
                        .on_hover_text(CANCEL.label("Discard changes"))
                        .clicked();
                });
            } else if staged.is_none() && !self.refitting() {
                control = self.household_lines(ui);
                let reason = self.vacate_block(id);
                let assigned = self.assigned(id);
                let assigned = assigned.as_deref();
                let mut start_refit = false;
                ui.horizontal_wrapped(|ui| {
                    moving = ui
                        .add_enabled(
                            enabled && whole,
                            egui::Button::new(MOVE.label("Move"))
                                .fill(egui::Color32::from_rgb(32, 99, 90)),
                        )
                        .on_hover_text(format!("Press {} or drag this building", MOVE.name()))
                        .clicked();
                    start_refit = ui
                        .add_enabled(enabled && whole, egui::Button::new("Refit"))
                        .on_hover_text(format!(
                            "Door side, angle or size · {} rotates the door",
                            ROTATE.name()
                        ))
                        .clicked();
                    action = role_menu(ui, id, role, None, assigned);
                    if ui
                        .add_enabled(reason.is_none(), egui::Button::new(VACATE.label("Vacate")))
                        .on_hover_text(format!(
                            "{} or {} · Remove building and keep the plot{loses}",
                            VACATE.name(),
                            BACK.name()
                        ))
                        .on_disabled_hover_text(reason.as_deref().unwrap_or_default())
                        .clicked()
                    {
                        action = Some(Action::VacateSite { id: id.into() });
                    }
                    let (label, help) = if connected {
                        ("Disconnect", "Take up the path · Building stays")
                    } else {
                        ("Connect", "Lay a path from the door to the road")
                    };
                    let block = assigned.filter(|_| connected);
                    if ui
                        .add_enabled(enabled && block.is_none(), egui::Button::new(label))
                        .on_hover_text(help)
                        .on_disabled_hover_text(block.or(assigned).unwrap_or_default())
                        .clicked()
                    {
                        action = Some(Action::PreviewSite {
                            ordered: false,
                            edit: SiteEdit::ConnectSite {
                                id: id.into(),
                                connected: !connected,
                            },
                        });
                    }
                    let (action, parts) = self.break_repair_menus(ui, id, site);
                    control = action.or(control.take());
                    falling = parts;
                });
                if start_refit && let super::Selection::Site { refitting, .. } = &mut self.selection
                {
                    *refitting = true;
                }
                control = self.work_rows(ui, Some(id)).or(control.take());
                if let Some(reason) = reason {
                    ui.colored_label(
                        GOLD,
                        if enabled {
                            format!("Cannot vacate · {reason}")
                        } else {
                            reason.into_owned()
                        },
                    );
                }
            } else {
                let side = staged.and_then(|fit| fit.door).or(site.door);
                let turn = staged.and_then(|fit| fit.turn).unwrap_or(site.turn);
                ui.horizontal(|ui| {
                    if ui
                        .button(ROTATE.label("Rotate"))
                        .on_hover_text(ROTATE.label("Door to the next wall"))
                        .clicked()
                    {
                        rotate = Some(Rotate::Door);
                    }
                    if let Some(side) = side {
                        rotate = angle(ui, side, turn).or(rotate);
                    }
                    for (name, door) in [
                        ("N", Side::North),
                        ("E", Side::East),
                        ("S", Side::South),
                        ("W", Side::West),
                    ] {
                        if ui
                            .add_sized(
                                [36., 32.],
                                egui::Button::selectable(side == Some(door) && turn == 0., name),
                            )
                            .on_hover_text(format!("Face {door:?}  ·  {} rotates", ROTATE.name()))
                            .clicked()
                        {
                            let turn = (turn != 0.).then_some(0.);
                            action = Some(refit(id, staged, Some(door), turn, None, None));
                        }
                    }
                    let road = self.live.cache.facing(id, side);
                    let faces = egui::Button::selectable(road == Some(turn), "Road");
                    if ui
                        .add_sized([52., 32.], faces)
                        .on_hover_text("Face the nearest road")
                        .clicked()
                        && road != Some(turn)
                    {
                        action = Some(refit(id, staged, None, road, None, None));
                    }
                });
                ui.horizontal(|ui| {
                    action = refit_controls(ui, id, staged).or(action.take());
                    let block = self.assigned(id);
                    action = role_menu(ui, id, role, staged, block.as_deref()).or(action.take());
                    cancel = ui
                        .button(CANCEL.label("Cancel"))
                        .on_hover_text(CANCEL.label("Discard changes"))
                        .clicked();
                });
                if staged.is_some() {
                    apply = ui
                        .button(APPLY.label("Apply"))
                        .on_hover_text(APPLY.label("Apply changes or click in the scene"))
                        .clicked();
                }
            }
        }
        if !self.refitting() && staged.is_none() && !linking {
            let (open, yes) = ("Start again…", "Start work again");
            if self.work_card(ui, id)
                && (self.hud).ask(ui, super::hud::Ask::Start, open, super::AGAIN, yes)
            {
                control = Some(Control::StartWork {});
            }
            control = self.needs_card(ui, id).or(control.take());
            ui.collapsing("Details", |ui| {
                controls::details(ui, self, id, site);
                ui.horizontal(|ui| {
                    control = controls::roof_button(ui, self, id).or(control.take());
                    control = super::barriers::focus_button(ui, id).or(control.take());
                });
            });
            // Last, so that it moves no row of the card out of sight.
            if self.entrances.iter().any(|name| name == id) {
                marked = self.mark_toggles(ui, &[], &[id.to_owned()]);
            }
        }
        self.aim_break(ui, falling);
        if cancel {
            self.cancel_site();
        } else if let Some(rotate) = rotate {
            self.rotate_selection(rotate);
        } else if apply {
            self.live.error = self.live.confirm().err();
        } else if moving {
            self.begin_move(id.into(), glam::DVec2::ZERO);
        } else if let Some(action) = action {
            self.live.error = self.live.execute(action).err();
            self.set_refitting(false);
            ui.ctx().request_repaint();
        } else if let Some(control) = control.or(marked) {
            self.control(control);
        }
    }

    pub(super) fn site_input(&mut self, response: &egui::Response) {
        let scene_keys = response.ctx.memory(|m| m.focused().is_none());
        let (cancel, rotate, moving, vacate, enter, undo, back, origin) = response.ctx.input(|i| {
            let key = |k: hud::Binding| scene_keys && k.hit(i);
            (
                key(CANCEL),
                key(TURN)
                    .then_some(Rotate::Step)
                    .or(key(ROTATE).then_some(Rotate::Door)),
                key(MOVE),
                key(VACATE),
                key(APPLY),
                key(UNDO),
                key(BACK),
                i.pointer.press_origin(),
            )
        });
        self.hover = super::Hover::Nothing;
        self.live.roads.hovered = None;
        if self.hud.hidden {
            if cancel {
                self.control(Control::Interface { shown: true });
            } else if response.clicked() {
                self.hud.hint_start = None;
            }
            return;
        }
        if self.putting().is_some() && self.hud.drawer != Some(controls::Drawer::Scenario) {
            self.stop_sending();
        }
        if (cancel || response.secondary_clicked())
            && (self.group.drop_box() || self.stop_sending())
        {
            response.ctx.request_repaint();
            return;
        }
        if cancel || response.secondary_clicked() {
            if self.hud.drawer.is_some() {
                self.control(Control::Drawer { panel: None });
            } else if self.refitting()
                || self.live.editing_site()
                || self.live.roads.draft.is_some()
            {
                self.live.roads.draft = None;
                self.cancel_site();
            } else if self.selected_site().is_some()
                || self.live.roads.selected.is_some()
                || self.carrier().is_some()
                || !self.chosen().is_empty()
            {
                self.control(self.dismiss());
            }
            response.ctx.request_repaint();
            return;
        }
        if !response.ctx.input(|i| i.focused) {
            if self.live.roads.tool.is_some() {
                self.cancel_site();
            }
            return;
        }
        if self.live.committing()
            || self.valley.as_ref().is_some_and(super::land::Valley::busy)
            || !self.status.as_ref().is_some_and(|s| s.covered)
        {
            return;
        }
        if let Some(why) = self.live.locked
            && (rotate.is_some() || moving || vacate || undo)
        {
            self.live.error = Some(why.into());
            response.ctx.request_repaint();
            return;
        }
        let drawing = self.live.roads.draft.is_some() || self.barrier_tool();
        if undo || (back && drawing) {
            if undo {
                self.undo_action();
            } else {
                self.point_back();
            }
            response.ctx.request_repaint();
            return;
        }
        let Some(camera) = self.displayed else { return };
        let pixel = |pos: egui::Pos2| {
            let offset = pos - response.rect.min;
            glam::vec2(
                offset.x * camera.size[0] as f32 / response.rect.width(),
                offset.y * camera.size[1] as f32 / response.rect.height(),
            )
        };
        let primary = egui::PointerButton::Primary;
        let clicked = response.clicked_by(primary);
        let dropped = response.drag_stopped_by(primary);
        if self.live.roads.draft.is_some() {
            let double = response.double_clicked_by(primary) || response.triple_clicked_by(primary);
            if enter || (double && self.live.roads.confirming) {
                let error = self.live.finish_road().err();
                self.set_error(error);
            } else if clicked || !self.live.roads.confirming {
                let pos = response
                    .hover_pos()
                    .or_else(|| response.interact_pointer_pos());
                if let Some(at) = pos.and_then(|pos| {
                    let p = self.live.cache.ground_pick(camera, pixel(pos).as_dvec2())?;
                    Some(self.live.snap(glam::dvec2(p.x, p.z)).to_array())
                }) {
                    if let Err(error) = self.live.aim_road(at, clicked, double) {
                        self.set_error(Some(error));
                    }
                } else if !self.live.roads.confirming {
                    self.live.roads.road_preview = None;
                }
            }
            if clicked || enter {
                response.ctx.request_repaint();
            }
            return;
        }
        if self.barrier_tool() {
            let keep = response.ctx.input(|i| i.modifiers.contains(hud::REPEAT.1));
            let pos = response
                .hover_pos()
                .or_else(|| response.interact_pointer_pos())
                .filter(|&p| response.rect.contains(p));
            self.barrier_input(camera, pos.map(pixel), clicked.then_some(keep));
            if clicked {
                response.ctx.request_repaint();
            }
            return;
        }
        if self.live.roads.confirming {
            return;
        }
        if self.live.roads.tool.is_none() {
            if let Some(rotate) = rotate {
                self.rotate_selection(rotate);
                response.ctx.request_repaint();
                return;
            }
            if self.live.roads.preview.is_some() || self.live.roads.width_preview.is_some() {
                if clicked || enter {
                    self.live.error = self.live.confirm().err();
                    response.ctx.request_repaint();
                }
                return;
            }
            if self.refitting() {
                return;
            }
            if vacate
                && let Some(id) = self.selected_site().cloned()
                && self.is_barrier(&id)
            {
                if !self.live.roads.gates.get(&id).is_some_and(|closed| *closed) {
                    self.control(Control::RemoveWall { id, line: false });
                    response.ctx.request_repaint();
                }
                return;
            }
            if vacate
                && let Some(id) = self.selected_site().cloned()
                && self.vacate_block(&id).is_none()
            {
                self.live.error = self.live.execute(Action::VacateSite { id }).err();
                response.ctx.request_repaint();
                return;
            }
            if moving && let Some(id) = self.selected_site().cloned() {
                self.begin_move(id, glam::DVec2::ZERO);
                response.ctx.request_repaint();
                return;
            }
            if self.box_input(response, camera, dropped) {
                return;
            }
            let dragging = response.drag_started_by(primary);
            let Some(pos) = (if dragging {
                origin
            } else {
                response
                    .hover_pos()
                    .or_else(|| response.interact_pointer_pos())
            }) else {
                return;
            };
            if self.hud.pins.iter().any(|pin| pin.0.contains(pos)) {
                return;
            }
            let at = pixel(pos);
            if let Some(kind) = self.putting() {
                response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                match self.ground_at(camera, at.as_dvec2()) {
                    Some(at) if clicked => {
                        self.control(Control::PutPerson { kind, at });
                        response.ctx.request_repaint();
                    }
                    Some(at) => self.control(Control::AimPut { kind, at }),
                    None => self.live.roads.put_preview = None,
                }
                return;
            }
            if let Some(carrier) = self.sending() {
                response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                let carrier = self.person(carrier).expect("a picked carrier").clone();
                if self.ordered {
                    return;
                }
                if self.striking() {
                    match self.target_at(camera, at.as_dvec2()) {
                        Some(target) if clicked => {
                            let target = Some(target);
                            self.control(Control::Strike { carrier, target });
                            response.ctx.request_repaint();
                        }
                        Some(Target::Person(who)) => {
                            let t = self.live.cache.delivery();
                            if let Some(seat) = t.and_then(|t| t.seat(&who)) {
                                self.hover = super::Hover::Carrier(seat);
                            }
                        }
                        Some(Target::Part { site, .. }) => self.hover = super::Hover::Site(site),
                        None if clicked => {
                            self.live.error = Some("There is nothing to strike here".into());
                        }
                        _ => {}
                    }
                    return;
                }
                let to = self.place_at(camera, at.as_dvec2());
                match &to {
                    Some(Place::Site(id)) => self.hover = super::Hover::Site(id.clone()),
                    Some(Place::Ground(at)) => {
                        self.live.roads.hovered = self.road_under((*at).into());
                    }
                    None => self.live.roads.send_preview = None,
                }
                if let Some(to) = to {
                    if clicked {
                        self.control(Control::Send { carrier, to });
                        response.ctx.request_repaint();
                    } else {
                        self.control(Control::AimSend { carrier, to });
                    }
                }
                return;
            }
            if self.sending_group() {
                self.group_input(response, camera, at.as_dvec2(), clicked);
                return;
            }
            let hover_key = (!clicked && !dragging).then(|| super::HoverKey {
                pos: [pos.x.to_bits(), pos.y.to_bits()],
                rect: [
                    response.rect.min.x.to_bits(),
                    response.rect.min.y.to_bits(),
                    response.rect.max.x.to_bits(),
                    response.rect.max.y.to_bits(),
                ],
                camera,
                cutaway: self.cutaway.clone(),
                cache_id: self.live.cache.cache_id(),
                revision: self.live.cache.revision(),
                layout_gen: self.live.cache.layout_gen(),
                published: self.live.cache.published(),
                evicted: self.live.cache.evicted(),
                state_gen: self.live.state_gen,
                delivery_tick: self.live.cache.delivery().map(|t| t.tick),
                env_minute: self.live.cache.environment.minute(),
                kits_len: self.kits.len(),
            });
            if let Some(ref key) = hover_key
                && let Some((cached_key, outcome)) = self.derived.borrow().hover.as_ref()
                && cached_key == key
            {
                match outcome {
                    super::HoverOutcome::Carrier(id) => {
                        self.hover = super::Hover::Carrier(*id);
                        response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    super::HoverOutcome::Work => {
                        response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    super::HoverOutcome::Road(road) => {
                        self.live.roads.hovered = Some(road.clone());
                        response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    super::HoverOutcome::Site(id, icon) => {
                        self.hover = super::Hover::Site(id.clone());
                        if let Some(icon) = icon {
                            response.ctx.set_cursor_icon(*icon);
                        }
                    }
                    super::HoverOutcome::Nothing => {}
                }
                return;
            }
            let (cache, spot) = (&self.live.cache, at.as_dvec2());
            let cutaway = self.cutaway.as_deref();
            let hit = cache.pixel_ray(camera, spot);
            let ground = cache.ground_from(hit);
            let under = if dragging {
                cache.pick_site_from(hit, cutaway).map(Drawn::Site)
            } else {
                cache.pick_from(camera, spot, hit, cutaway)
            };
            let under = under
                .or_else(|| self.gate_at_ground(ground).map(Drawn::Site))
                .or_else(|| {
                    let near = || cache.carrier_near(camera, spot, cutaway);
                    (!dragging).then(near)?.map(Drawn::Carrier)
                });
            let id = match under {
                Some(Drawn::Carrier(id)) => {
                    if clicked && let Some(id) = self.person(id).cloned() {
                        self.control(self.pick_or_add(&response.ctx, id));
                        response.ctx.request_repaint();
                    } else {
                        self.hover = super::Hover::Carrier(id);
                        if let Some(key) = hover_key {
                            self.derived.borrow_mut().hover =
                                Some((key, super::HoverOutcome::Carrier(id)));
                        }
                    }
                    response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    return;
                }
                Some(Drawn::Site(id)) => Some(id),
                None => None,
            };
            if id.is_none()
                && !dragging
                && let Some(order) = self.work_at(response.rect, camera, pos)
            {
                let id = Some(order.card().into());
                response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                if clicked {
                    self.control(Control::Select { id });
                    response.ctx.request_repaint();
                } else if let Some(key) = hover_key {
                    self.derived.borrow_mut().hover = Some((key, super::HoverOutcome::Work));
                }
                return;
            }
            if id.is_none()
                && !dragging
                && let Some(road) = ground.and_then(|g| self.road_under(glam::dvec2(g.x, g.z)))
            {
                if clicked {
                    self.control(Control::SelectRoad { id: road });
                } else {
                    if let Some(key) = hover_key {
                        self.derived.borrow_mut().hover =
                            Some((key, super::HoverOutcome::Road(road.clone())));
                    }
                    self.live.roads.hovered = Some(road);
                    response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                return;
            }
            if !clicked && !dragging {
                let id = id.filter(|id| {
                    self.entrances.contains(id)
                        || self.is_barrier(id)
                        || self.is_prop(id)
                        || self.exhibit(id).is_some()
                });
                let icon = id.as_ref().and_then(|id| {
                    if self.is_barrier(id) || self.is_prop(id) || self.exhibit(id).is_some() {
                        Some(egui::CursorIcon::PointingHand)
                    } else if self.can_move(id) && self.whole(id) {
                        Some(egui::CursorIcon::Grab)
                    } else {
                        None
                    }
                });
                if let Some(icon) = icon {
                    response.ctx.set_cursor_icon(icon);
                }
                let outcome = match &id {
                    Some(id) => super::HoverOutcome::Site(id.clone(), icon),
                    None => super::HoverOutcome::Nothing,
                };
                if let Some(key) = hover_key {
                    self.derived.borrow_mut().hover = Some((key, outcome));
                }
                self.hover = id.map_or(super::Hover::Nothing, super::Hover::Site);
                return;
            }
            let adds = response.ctx.input(|i| i.modifiers.contains(hud::REPEAT.1));
            if dragging && (adds || id.is_none()) {
                self.group.start_box(pos, adds);
                return;
            }
            if adds && let Some(site) = id.clone().filter(|id| self.holds_people(id)) {
                self.control(Control::ChooseInside { site });
                response.ctx.request_repaint();
                return;
            }
            // Shift on what holds nobody keeps the choice and says nothing.
            if adds && !self.chosen_so_far().is_empty() {
                return;
            }
            self.control(super::controls::Control::Select { id: id.clone() });
            response.ctx.request_repaint();
            let Some(id) = id.filter(|id| dragging && self.can_move(id)) else {
                return;
            };
            let site = self.live.cache.loaded_site(&id).expect("picked site");
            // Keep the grabbed point under the pointer, even for roof hits.
            let Some(grab) = ground else {
                return;
            };
            let offset = site.center - glam::dvec2(grab.x, grab.z);
            self.begin_move(id, offset);
        }
        if self.live.roads.tool.is_none() {
            return;
        }
        let pos = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
            .filter(|&p| response.rect.contains(p));
        let Some(pos) = pos else {
            if dropped {
                self.cancel_site();
            }
            return;
        };
        let at = pixel(pos);
        let Some(ground) = self.live.cache.ground_pick(camera, at.as_dvec2()) else {
            // The just-built page can be reloading under a repeat tool.
            // Keep the accepted result; only the unsent aim is stale.
            self.live.roads.preview = None;
            self.live.error = Some("Choose loaded ground".into());
            return;
        };
        let mut target = glam::dvec2(ground.x, ground.z);
        if let Some(SiteTool::Move { offset, .. }) = &self.live.roads.tool {
            target += *offset;
        }
        let center = ((target * 10.).round() / 10.).to_array();
        if (clicked || dropped)
            && let Some(SiteTool::Place { repeat, .. }) = &mut self.live.roads.tool
        {
            *repeat = response.ctx.input(|i| i.modifiers.contains(hud::REPEAT.1));
        }
        let result = self.aim_site(center, rotate, clicked || dropped);
        if let Err(error) = result {
            self.live.clear_feedback();
            self.live.error = Some(error);
        }
        if rotate.is_some() || clicked || dropped {
            response.ctx.request_repaint();
        }
    }

    fn aim_site(
        &mut self,
        center: [f64; 2],
        rotate: Option<Rotate>,
        commit: bool,
    ) -> Result<(), String> {
        let roads = &self.live.roads;
        let (door, mut turn) = (roads.preview.as_ref())
            .and_then(|p| match p.edit {
                SiteEdit::PlaceSite { door, turn, .. } | SiteEdit::MoveSite { door, turn, .. } => {
                    Some((door, turn))
                }
                _ => None,
            })
            .unwrap_or_default();
        match roads.tool.as_ref() {
            // A new building with no door named faces its street by itself.
            Some(SiteTool::Place { square: true, .. }) if door.is_some() => {
                turn = self.live.cache.squared(center.into());
            }
            Some(SiteTool::Move {
                square: true, id, ..
            }) => turn = self.live.cache.restood(id, center.into()),
            _ => {}
        }
        let mut edit = match roads.tool.as_ref() {
            Some(SiteTool::Place { id, role, .. }) => SiteEdit::PlaceSite {
                id: id.clone(),
                role: *role,
                center,
                door,
                turn,
            },
            Some(SiteTool::Move { id, .. }) => SiteEdit::MoveSite {
                id: id.clone(),
                center,
                door,
                turn,
            },
            Some(SiteTool::Wall { .. } | SiteTool::Gate { .. }) | None => return Ok(()),
        };
        let ordered = self.live.roads.as_work;
        self.live.execute(Action::PreviewSite {
            edit: edit.clone(),
            ordered,
        })?;
        if let Some(rotate) = rotate {
            let roads = &mut self.live.roads;
            let (side, stands) = (roads.preview.as_ref())
                .and_then(|p| p.plan.as_ref())
                .and_then(|site| Some((site.door?, site.turn)))
                .ok_or("no door to rotate")?;
            if !matches!(rotate, Rotate::Door)
                && let Some(SiteTool::Place { square, .. } | SiteTool::Move { square, .. }) =
                    &mut roads.tool
            {
                *square = false;
            }
            match &mut edit {
                SiteEdit::PlaceSite { door, turn, .. } | SiteEdit::MoveSite { door, turn, .. } => {
                    let (to, angle) = rotate.from(side, stands);
                    *door = Some(to);
                    *turn = Some(angle);
                }
                _ => unreachable!(),
            }
            self.live.execute(Action::PreviewSite { edit, ordered })?;
        }
        if commit {
            self.live.confirm()?;
        }
        Ok(())
    }

    fn rotate_selection(&mut self, rotate: Rotate) {
        let movable = |id: &&String| self.can_move(id) && self.whole(id);
        let Some(id) = self.selected_site().filter(movable) else {
            return;
        };
        let staged = self
            .live
            .roads
            .preview
            .as_ref()
            .and_then(|p| match &p.edit {
                SiteEdit::RefitSite(fit) => Some(fit),
                _ => None,
            });
        let Some((side, stands)) = (self.live.cache.loaded_site(id))
            .and_then(|site| Some((site.door?, site.turn)))
            .map(|(side, stands)| match staged {
                Some(fit) => (fit.door.unwrap_or(side), fit.turn.unwrap_or(stands)),
                None => (side, stands),
            })
        else {
            return;
        };
        let (door, turn) = rotate.from(side, stands);
        let edit = refit(
            id,
            staged,
            Some(door).filter(|&d| d != side),
            Some(turn).filter(|&t| t != stands),
            None,
            None,
        );
        self.set_refitting(false);
        self.live.error = self.live.execute(edit).err();
    }
}
