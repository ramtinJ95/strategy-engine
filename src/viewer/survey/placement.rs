//! Building selection, refitting and direct manipulation on the drawn terrain.
use super::{
    Action, GOLD, INK, Survey, Ui,
    controls::{self, Control, Stage},
    egui,
};
use crate::{
    Archetype, Side,
    regions::{RefitSite, SiteEdit, view::SiteTool},
};

fn refit(
    id: &str,
    previous: Option<&RefitSite>,
    door: Option<Side>,
    size: Option<[f64; 2]>,
    role: Option<Archetype>,
) -> Action {
    Action::PreviewSite {
        edit: SiteEdit::RefitSite(RefitSite {
            id: id.into(),
            door: door.or_else(|| previous?.door),
            size: size.or_else(|| previous?.size),
            role: role.or_else(|| previous?.role),
        }),
    }
}

fn refit_controls(ui: &mut Ui, id: &str, staged: Option<&RefitSite>) -> Option<Action> {
    let mut action = None;
    ui.menu_button("Size", |ui| {
        ui.label("Width × depth (m)");
        for x in 4..=6 {
            ui.horizontal(|ui| {
                for z in 4..=6 {
                    if ui.button(format!("{x} × {z}")).clicked() {
                        action = Some(refit(id, staged, None, Some([x.into(), z.into()]), None));
                        ui.close();
                    }
                }
            });
        }
    });
    ui.menu_button("Shell", |ui| {
        ui.label("Production unchanged");
        for role in Archetype::ALL {
            if ui
                .button(format!("Fit {}", format!("{role:?}").to_lowercase()))
                .clicked()
            {
                action = Some(refit(id, staged, None, None, Some(role)));
                ui.close();
            }
        }
    });
    action
}

impl Survey {
    pub(super) fn cancel_site(&mut self) {
        self.refitting = false;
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

    fn begin_move(&mut self, id: String, offset: glam::DVec2) {
        if self.can_move(&id) {
            self.live.clear_feedback();
            self.live.roads.tool = Some(SiteTool::Move { id, offset });
        }
    }

    fn vacate_block(&self, id: &str) -> Option<&'static str> {
        if !self.can_move(id) {
            Some("Busy with a delivery or production")
        } else if self
            .live
            .cache
            .delivery()
            .is_some_and(|t| t.references_site(id))
        {
            Some("Still assigned to a delivery")
        } else if self.entrances.len() <= 1 {
            Some("Keep one building")
        } else {
            None
        }
    }

    pub(super) fn selection(&mut self, ui: &Ui, rect: egui::Rect) -> egui::Rect {
        if self.live.roads.tool.is_some()
            || self.live.roads.draft.is_some()
            || (self.selected.is_none()
                && self.live.roads.selected.is_none()
                && self.cutaway.is_none())
        {
            return egui::Rect::NOTHING;
        }
        egui::Area::new(egui::Id::unique("selection"))
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(rect.left_bottom() + egui::vec2(16., -16.))
            .movable(false)
            .fade_in(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::NONE
                    .fill(INK)
                    .corner_radius(8)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(328.);
                        ui.spacing_mut().interact_size.y = 32.;
                        ui.visuals_mut().widgets.active.bg_stroke.width = 2.;
                        ui.add_enabled_ui(
                            !self.busy() && (!self.live.preparing() || self.live.roads.checking),
                            |ui| {
                                if let Some(id) = self.selected.clone() {
                                    self.building_controls(ui, &id);
                                } else if let Some(id) = self.live.roads.selected.clone() {
                                    self.road_card(ui, &id);
                                }
                                if let Some(command) = controls::lower_other_roof(ui, self) {
                                    self.control(command);
                                }
                            },
                        );
                    });
            })
            .response
            .rect
    }

    pub(super) fn card_title(&mut self, ui: &mut Ui, title: String) {
        ui.horizontal(|ui| {
            ui.heading(egui::RichText::new(title).color(egui::Color32::WHITE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("Dismiss")
                    .on_hover_text("Esc or right-click")
                    .clicked()
                {
                    self.control(Control::Select { id: None });
                }
            });
        });
    }

    fn building_controls(&mut self, ui: &mut Ui, id: &str) {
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
        let mut action = None;
        let mut control = None;
        let mut moving = false;
        let mut cancel = false;
        if self.entrances.iter().any(|name| name == id) {
            let enabled = self.can_move(id);
            if staged.is_none() && !self.refitting {
                let reason = self.vacate_block(id);
                ui.horizontal(|ui| {
                    moving = ui
                        .add_enabled(enabled, egui::Button::new("Move  M"))
                        .on_hover_text("Press M or drag this building")
                        .clicked();
                    if ui
                        .add_enabled(enabled, egui::Button::new("Refit"))
                        .on_hover_text("Door, size or shell · R rotates the door")
                        .clicked()
                    {
                        self.refitting = true;
                    }
                    if ui
                        .add_enabled(reason.is_none(), egui::Button::new("Vacate  Delete"))
                        .on_hover_text("Delete or Backspace · Remove building and keep the plot")
                        .on_disabled_hover_text(reason.unwrap_or_default())
                        .clicked()
                    {
                        action = Some(Action::VacateSite { id: id.into() });
                    }
                });
                if let Some(reason) = reason {
                    ui.colored_label(
                        GOLD,
                        if enabled {
                            format!("Cannot vacate · {reason}")
                        } else {
                            reason.to_owned()
                        },
                    );
                }
            } else {
                let side = staged.and_then(|fit| fit.door).or(site.door);
                ui.horizontal(|ui| {
                    ui.label("Door  R").on_hover_text("R rotates the door");
                    for (name, door) in [
                        ("N", Side::North),
                        ("E", Side::East),
                        ("S", Side::South),
                        ("W", Side::West),
                    ] {
                        if ui
                            .add_sized(
                                [36., 32.],
                                egui::Button::selectable(side == Some(door), name),
                            )
                            .on_hover_text(format!("Face {door:?}  ·  R rotates"))
                            .clicked()
                        {
                            action = Some(refit(id, staged, Some(door), None, None));
                        }
                    }
                });
                ui.horizontal(|ui| {
                    action = refit_controls(ui, id, staged).or(action.take());
                    cancel = ui.button("Cancel").clicked();
                });
                if staged.is_some() {
                    ui.label("Click on map or Enter to apply");
                }
            }
        }
        if !self.refitting && staged.is_none() {
            ui.horizontal(|ui| {
                control = controls::roof_button(ui, self, id);
                if ui.button("Focus").clicked() {
                    control = Some(Control::Focus { id: id.into() });
                }
            });
            ui.collapsing("Details", |ui| controls::details(ui, self, id, site));
        }
        if cancel {
            self.cancel_site();
        } else if moving {
            self.begin_move(id.into(), glam::DVec2::ZERO);
        } else if let Some(action) = action {
            self.live.error = self.live.execute(action).err();
            self.refitting = false;
            ui.ctx().request_repaint();
        } else if let Some(control) = control {
            self.control(control);
        }
    }

    pub(super) fn site_input(&mut self, response: &egui::Response) {
        let scene_keys = response.ctx.memory(|m| m.focused().is_none());
        let (cancel, rotate, moving, vacate, enter, undo, back, origin) = response.ctx.input(|i| {
            let key = |k| scene_keys && super::super::pressed_once(i, k);
            (
                key(egui::Key::Escape),
                key(egui::Key::R),
                key(egui::Key::M),
                key(egui::Key::Delete) || key(egui::Key::Backspace),
                key(egui::Key::Enter),
                key(egui::Key::Z)
                    && (i.modifiers.ctrl || i.modifiers.command)
                    && !i.modifiers.shift,
                key(egui::Key::Backspace),
                i.pointer.press_origin(),
            )
        });
        self.hovered = None;
        self.live.roads.hovered = None;
        if cancel || response.secondary_clicked() {
            if self.refitting || self.live.editing_site() || self.live.roads.draft.is_some() {
                self.live.roads.draft = None;
                self.cancel_site();
            } else if self.selected.is_some() || self.live.roads.selected.is_some() {
                self.control(super::controls::Control::Select { id: None });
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
        if undo || (back && self.live.roads.draft.is_some()) {
            self.undo_action();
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
                self.live.error = self.live.finish_road().err();
            } else if !self.live.roads.confirming {
                let pos = response
                    .hover_pos()
                    .or_else(|| response.interact_pointer_pos());
                if let Some(at) = pos.and_then(|pos| {
                    let p = self.live.cache.ground_pick(camera, pixel(pos).as_dvec2())?;
                    Some(self.live.snap(glam::dvec2(p.x, p.z)).to_array())
                }) {
                    if let Err(error) = self.live.aim_road(at, clicked, double) {
                        self.live.error = Some(error);
                    }
                } else {
                    self.live.roads.road_preview = None;
                }
            }
            if clicked || enter {
                response.ctx.request_repaint();
            }
            return;
        }
        if self.live.roads.confirming {
            return;
        }
        if self.live.roads.tool.is_none() {
            if rotate {
                self.rotate_selection();
                response.ctx.request_repaint();
                return;
            }
            if self.live.roads.preview.is_some() {
                if clicked || enter {
                    self.live.error = self.live.confirm().err();
                    response.ctx.request_repaint();
                }
                return;
            }
            if self.refitting {
                return;
            }
            if vacate
                && let Some(id) = self.selected.clone()
                && self.vacate_block(&id).is_none()
            {
                self.live.error = self.live.execute(Action::VacateSite { id }).err();
                response.ctx.request_repaint();
                return;
            }
            if moving && let Some(id) = self.selected.clone() {
                self.begin_move(id, glam::DVec2::ZERO);
                response.ctx.request_repaint();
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
            let at = pixel(pos);
            let id = self
                .live
                .cache
                .pick_site(camera, at.as_dvec2(), self.cutaway.as_deref());
            if id.is_none()
                && !dragging
                && let Some(road) = self.pick_road(camera, at.as_dvec2())
            {
                if clicked {
                    self.control(Control::SelectRoad { id: road });
                } else {
                    self.live.roads.hovered = Some(road);
                    response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                return;
            }
            if !clicked && !dragging {
                self.hovered = id.filter(|id| self.entrances.contains(id));
                if self.hovered.as_ref().is_some_and(|id| self.can_move(id)) {
                    response.ctx.set_cursor_icon(egui::CursorIcon::Grab);
                }
                return;
            }
            self.control(super::controls::Control::Select { id: id.clone() });
            response.ctx.request_repaint();
            let Some(id) = id.filter(|id| dragging && self.can_move(id)) else {
                return;
            };
            let site = self.live.cache.loaded_site(&id).expect("picked site");
            // Keep the grabbed point under the pointer, even for roof hits.
            let Some(grab) = self.live.cache.ground_pick(camera, at.as_dvec2()) else {
                return;
            };
            let offset = site.center - glam::dvec2(grab.x, grab.z);
            self.begin_move(id, offset);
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
            *repeat = response.ctx.input(|i| i.modifiers.shift);
        }
        let result = self.aim_site(center, rotate, clicked || dropped);
        if let Err(error) = result {
            self.live.clear_feedback();
            self.live.error = Some(error);
        }
        if rotate || clicked || dropped {
            response.ctx.request_repaint();
        }
    }

    fn aim_site(&mut self, center: [f64; 2], rotate: bool, commit: bool) -> Result<(), String> {
        let roads = &self.live.roads;
        let door = roads.preview.as_ref().and_then(|p| match p.edit {
            SiteEdit::PlaceSite { door, .. } | SiteEdit::MoveSite { door, .. } => door,
            _ => None,
        });
        let mut edit = match roads.tool.as_ref().expect("active placement") {
            SiteTool::Place { id, role, .. } => SiteEdit::PlaceSite {
                id: id.clone(),
                role: *role,
                center,
                door,
            },
            SiteTool::Move { id, .. } => SiteEdit::MoveSite {
                id: id.clone(),
                center,
                door,
            },
        };
        self.live
            .execute(Action::PreviewSite { edit: edit.clone() })?;
        if rotate {
            let side = self
                .live
                .roads
                .preview
                .as_ref()
                .and_then(|p| p.plan.as_ref())
                .and_then(|site| site.door)
                .ok_or("no door to rotate")?;
            match &mut edit {
                SiteEdit::PlaceSite { door, .. } | SiteEdit::MoveSite { door, .. } => {
                    *door = Some(Side::facing(side.normal().perp()));
                }
                _ => unreachable!(),
            }
            self.live.execute(Action::PreviewSite { edit })?;
        }
        if commit {
            self.live.confirm()?;
        }
        Ok(())
    }

    fn rotate_selection(&mut self) {
        let Some(id) = self.selected.as_ref().filter(|id| self.can_move(id)) else {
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
        let Some(side) = staged
            .and_then(|fit| fit.door)
            .or_else(|| self.live.cache.loaded_site(id)?.door)
        else {
            return;
        };
        let edit = refit(
            id,
            staged,
            Some(Side::facing(side.normal().perp())),
            None,
            None,
        );
        self.refitting = false;
        self.live.error = self.live.execute(edit).err();
    }
}
