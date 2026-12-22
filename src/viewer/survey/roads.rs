//! Draw on the displayed ground plane, then submit the same region actions
//! as the headless client. A draft can outlive a camera jump.
use super::{Action, GOLD, INK, Rect, Survey, Ui, egui};
use crate::{
    Archetype, ClosureAction, Side,
    regions::{RefitSite, SiteEdit},
};

fn shells(ui: &mut Ui, verb: &str) -> Option<Archetype> {
    use Archetype::*;
    for (name, role) in [
        ("house", House),
        ("store", Store),
        ("bakery", Bakery),
        ("mill", Mill),
        ("watermill", Watermill),
    ] {
        if ui.button(format!("{verb} {name}")).clicked() {
            ui.close();
            return Some(role);
        }
    }
    None
}

fn refit_controls(ui: &mut Ui, id: &str, staged: Option<&RefitSite>) -> Option<Action> {
    let mut edit = RefitSite {
        id: id.into(),
        door: None,
        size: None,
        role: None,
    };
    ui.menu_button("Door", |ui| {
        for side in [Side::North, Side::East, Side::South, Side::West] {
            if ui.button(format!("Door {side:?}")).clicked() {
                edit.door = Some(side);
                ui.close();
            }
        }
    });
    ui.menu_button("Size", |ui| {
        ui.label("Width × depth (m)");
        for x in 4..=6 {
            ui.horizontal(|ui| {
                for z in 4..=6 {
                    if ui.button(format!("{x} × {z}")).clicked() {
                        edit.size = Some([x.into(), z.into()]);
                        ui.close();
                    }
                }
            });
        }
    });
    ui.menu_button("Shell", |ui| {
        ui.label("Production unchanged");
        edit.role = shells(ui, "Fit");
    });
    if edit.door.is_none() && edit.size.is_none() && edit.role.is_none() {
        return None;
    }
    if let Some(previous) = staged {
        edit.door = edit.door.or(previous.door);
        edit.size = edit.size.or(previous.size);
        edit.role = edit.role.or(previous.role);
    }
    Some(Action::PreviewSite {
        edit: SiteEdit::RefitSite(edit),
    })
}

impl Survey {
    fn place_site(&self, center: [f64; 2]) -> Action {
        let id = self.live.new_site_id();
        Action::PreviewSite {
            edit: SiteEdit::PlaceSite {
                id,
                role: self.live.roads.placing.expect("placing a building"),
                center,
                door: None,
            },
        }
    }

    pub(super) fn road_controls(&mut self, ui: &mut Ui) {
        if self.live.preparing() {
            ui.label("Checking routes…");
            return;
        }
        if let Some(preview) = &self.live.roads.preview {
            let ready = preview.refusal.is_none();
            let mut action = None;
            if let SiteEdit::RefitSite(edit) = &preview.edit {
                ui.horizontal(|ui| {
                    action = refit_controls(ui, &edit.id, Some(edit));
                });
            } else {
                ui.label("Click again to reposition");
            }
            ui.horizontal(|ui| {
                let commit = ui.add_enabled(ready, egui::Button::new("Commit")).clicked();
                if commit || ui.button("Cancel").clicked() {
                    let preview = self.live.roads.preview.take().unwrap();
                    self.live.roads.placing = None;
                    self.live.roads.moving_site = None;
                    if commit {
                        action = Some(preview.edit.into());
                    }
                }
            });
            if let Some(action) = action {
                self.live.error = self.live.execute(action).err();
                ui.ctx().request_repaint();
            }
            return;
        }
        let mut action = None;
        ui.horizontal(|ui| {
            if let Some(id) = &self.live.roads.refitting {
                action = refit_controls(ui, id, None);
                if ui.button("Done").clicked() {
                    self.live.roads.refitting = None;
                    self.live.clear_feedback();
                }
            } else if let Some(role) = self.live.roads.placing {
                if let Some(site) = &self.live.roads.vacancy {
                    if ui.button(format!("Use {}", site.id)).clicked() {
                        action = Some(self.place_site(site.center));
                    }
                } else {
                    ui.label(format!("Place {role:?}"));
                }
                if ui.button("Cancel").clicked() {
                    self.live.roads.placing = None;
                }
            } else if let Some(id) = &self.live.roads.moving_site {
                ui.label(format!("Moving {id}"));
                if ui.button("Cancel").clicked() {
                    self.live.roads.moving_site = None;
                    self.live.clear_feedback();
                }
            } else if let Some(points) = &mut self.live.roads.draft {
                if ui
                    .add_enabled(points.len() >= 2, egui::Button::new("Build road"))
                    .clicked()
                {
                    let id = (1..)
                        .map(|i| format!("road{i}"))
                        .find(|id| !self.live.roads.lines.contains_key(id))
                        .unwrap();
                    action = Some(Action::Road {
                        id,
                        level: None,
                        points: points.clone(),
                    });
                }
                if ui.button("Undo").clicked() {
                    points.pop();
                    self.live.clear_feedback();
                }
                if ui.button("Cancel").clicked() {
                    self.live.roads.draft = None;
                    self.live.clear_feedback();
                }
            } else {
                if ui.button("Draw road").clicked() {
                    self.live.roads.draft = Some(Vec::new());
                    self.live.clear_feedback();
                }
                ui.menu_button("Move", |ui| {
                    for id in &self.entrances {
                        if ui.button(format!("Move {id}")).clicked() {
                            self.live.clear_feedback();
                            self.live.roads.moving_site = Some(id.clone());
                            ui.close();
                        }
                    }
                });
                ui.menu_button("Roads", |ui| {
                    for (id, closed) in &self.live.roads.gates {
                        let (verb, change) = if *closed {
                            ("Open", ClosureAction::Open)
                        } else {
                            ("Close", ClosureAction::Close)
                        };
                        if ui.button(format!("{verb} gate: {id}")).clicked() {
                            action = Some(Action::GateClosure {
                                id: id.clone(),
                                action: change,
                            });
                            ui.close();
                        }
                    }
                    let closed = self.live.roads.closed_road.as_ref();
                    for id in self.live.roads.lines.keys() {
                        let (verb, change) = if Some(id) == closed {
                            ("Reopen", ClosureAction::Open)
                        } else {
                            ("Close", ClosureAction::Close)
                        };
                        if ui
                            .add_enabled(
                                closed.is_none() || closed == Some(id),
                                egui::Button::new(format!("{verb} {id}")),
                            )
                            .clicked()
                        {
                            action = Some(Action::RoadClosure {
                                id: id.clone(),
                                action: change,
                            });
                            ui.close();
                        }
                    }
                });
            }
        });
        if let Some(id) = &self.live.roads.refitting {
            ui.label(format!("Refit {id}  ·  Jobs unchanged"));
        } else if self.live.roads.draft.is_none()
            && self.live.roads.moving_site.is_none()
            && self.live.roads.placing.is_none()
        {
            ui.horizontal(|ui| {
                ui.menu_button("Place", |ui| {
                    if let Some(role) = shells(ui, "Place") {
                        self.live.clear_feedback();
                        self.live.roads.placing = Some(role);
                    }
                });
                ui.menu_button("Refit", |ui| {
                    for id in &self.entrances {
                        if ui.button(format!("Refit {id}")).clicked() {
                            self.live.clear_feedback();
                            self.live.roads.refitting = Some(id.clone());
                            ui.close();
                        }
                    }
                });
                ui.menu_button("Vacate", |ui| {
                    for id in &self.entrances {
                        if ui.button(format!("Vacate {id}")).clicked() {
                            action = Some(Action::VacateSite { id: id.clone() });
                            ui.close();
                        }
                    }
                });
            });
        }
        if let Some(action) = action {
            self.live.error = self.live.execute(action).err();
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn scene_click(&mut self, response: &egui::Response) {
        if self.live.preparing()
            || self.valley.as_ref().is_some_and(super::land::Valley::busy)
            || !response.clicked()
            || !self.status.as_ref().is_some_and(|s| s.covered)
        {
            return;
        }
        let (Some(pos), Some(camera)) = (response.interact_pointer_pos(), self.displayed) else {
            return;
        };
        let offset = pos - response.rect.min;
        let pixel = glam::vec2(
            offset.x * camera.size[0] as f32 / response.rect.width(),
            offset.y * camera.size[1] as f32 / response.rect.height(),
        );
        let roads = &self.live.roads;
        if roads.draft.is_none() && roads.moving_site.is_none() && roads.placing.is_none() {
            // Outside an edit a click selects the building under the pointer.
            if roads.refitting.is_none() && roads.preview.is_none() {
                let id =
                    self.live
                        .cache
                        .pick_site(camera, pixel.as_dvec2(), self.cutaway.as_deref());
                super::controls::run(self, super::controls::Control::Select { id });
                response.ctx.request_repaint();
            }
            return;
        }
        // Pick on the same drawn ground the overlays are drawn on.
        let Some(ground) = self.live.cache.ground_pick(camera, pixel.as_dvec2()) else {
            self.live.error = Some("Click loaded ground".into());
            return;
        };
        let ground = glam::DVec2::new(ground.x, ground.z);
        if self.live.roads.draft.is_none() {
            let center = ((ground * 10.).round() / 10.).to_array();
            let action = match self.live.roads.moving_site.clone() {
                Some(id) => Action::PreviewSite {
                    edit: SiteEdit::MoveSite {
                        id,
                        center,
                        door: None,
                    },
                },
                None => self.place_site(center),
            };
            self.live.error = self.live.execute(action).err();
            response.ctx.request_repaint();
            return;
        }
        let at = self.live.snap(ground).to_array();
        let points = self.live.roads.draft.as_mut().unwrap();
        if points.len() == 32 {
            self.live.error = Some("Road limit: 32 points".into());
        } else if points.last() != Some(&at) {
            points.push(at);
            self.live.clear_feedback();
        }
    }

    pub(super) fn road_overlay(&self, p: &egui::Painter, rect: Rect) {
        let roads = &self.live.roads;
        if let Some(camera) = self.displayed {
            if let Some(preview) = &roads.preview {
                super::preview::ghost(p, rect, camera, preview);
            }
            let pixel = |v: glam::DVec3| {
                let v = camera.project(v.as_vec3());
                rect.min
                    + egui::vec2(
                        v.x * rect.width() / camera.size[0] as f32,
                        v.y * rect.height() / camera.size[1] as f32,
                    )
            };
            let at =
                |(p, y): (glam::DVec2, Option<f64>)| y.map(|y| pixel(glam::dvec3(p.x, y, p.y)));
            // Anything drawn on a road sits on the ground its ribbon is
            // painted on, split at the same grid lines. Missing pages leave
            // gaps, never a guessed height.
            let on_ground = |line: &[glam::DVec2]| self.live.cache.ground_line(line, 0.02);
            let stroke = |profile: &[(glam::DVec2, Option<f64>)], stroke: egui::Stroke| {
                for run in profile.split(|(_, y)| y.is_none()) {
                    let line: Vec<_> = run.iter().filter_map(|&v| at(v)).collect();
                    if line.len() > 1 {
                        p.add(egui::Shape::line(line, stroke));
                    }
                }
            };
            if let Some(id) = &roads.closed_road {
                for edge in roads.lines[id].windows(2) {
                    let profile = on_ground(edge);
                    stroke(&profile, egui::Stroke::new(2., INK));
                    // Space the markers by the edge's length on screen.
                    let [a, b] = [edge[0], edge[1]].map(|p| pixel(glam::dvec3(p.x, 0., p.y)));
                    let count = (a.distance(b) / 110.).ceil().max(1.) as usize;
                    for i in 0..count {
                        let Some(center) =
                            along(&profile, (i as f64 + 0.5) / count as f64).and_then(at)
                        else {
                            continue;
                        };
                        if !rect.contains(center) {
                            continue;
                        }
                        p.circle_filled(center, 7., INK);
                        for d in [egui::vec2(3.5, 3.5), egui::vec2(3.5, -3.5)] {
                            p.line_segment([center - d, center + d], egui::Stroke::new(2., GOLD));
                        }
                    }
                }
            }
            if let Some(points) = &roads.draft {
                let line: Vec<glam::DVec2> = points.iter().map(|&p| p.into()).collect();
                stroke(&on_ground(&line), egui::Stroke::new(3., GOLD));
                for &point in &line {
                    let Some(center) = on_ground(&[point]).pop().and_then(at) else {
                        continue;
                    };
                    p.circle_filled(center, 6., INK);
                    p.circle_filled(center, 4., GOLD);
                }
            }
        }
        let delivery = self.live.cache.delivery();
        let recent = roads
            .edit_tick
            .zip(delivery)
            .is_none_or(|(at, t)| t.tick < at + 5 * u64::from(crate::TICK_HZ));
        let note = if let Some(preview) = &roads.preview {
            if let Some(reason) = &preview.refusal {
                format!("Blocked  ·  {reason}")
            } else {
                let site = preview.plan.as_ref().expect("fitted preview");
                let role = site.construction.map_or(Archetype::House, |c| c.archetype);
                let projection = if site.loading_bay() {
                    "  ·  Canopy reserved"
                } else if site.watermill() {
                    "  ·  Wheel reserved"
                } else {
                    ""
                };
                let removed: String = (preview.wings_removed.iter())
                    .map(|side| format!("  ·  {side:?} wing comes off"))
                    .collect();
                format!(
                    "{role:?}  ·  {} × {} m  ·  Door {:?}{projection}{removed}  ·  Loaded path clear",
                    site.body().size.x,
                    site.body().size.y,
                    site.door.unwrap()
                )
            }
        } else if let Some(error) = self.live.error.as_ref().filter(|_| delivery.is_some()) {
            error.clone()
        } else if let Some(role) = roads.placing {
            format!("Place {role:?}  ·  Click free, graded ground near a road.")
        } else if let Some(fit) = &roads.last_refit
            && recent
        {
            let [x, z] = fit.size;
            format!(
                "{}  ·  {:?} shell  ·  {x} × {z} m  ·  Door {:?}  ·  Production unchanged{}",
                fit.id,
                fit.shell,
                fit.door,
                still(&fit.dry)
            )
        } else if let Some(at) = &roads.last_place
            && recent
        {
            let dry = still(&at.dry);
            format!("{:?} {} built  ·  Approach connected{dry}", at.role, at.id)
        } else if let Some(id) = &roads.moving_site {
            format!("Move {id}  ·  Click the new centre on graded ground in the same region.")
        } else if let Some(site) = &roads.last_move
            && recent
        {
            let [x, z] = site.center;
            format!(
                "{} moved to {x:.1}, {z:.1} m  ·  Approach connected{}",
                site.id,
                still(&site.dry)
            )
        } else if let Some(reply) = &roads.last_edit
            && recent
        {
            if let Some(no) = reply.stranded.first() {
                format!("{} unchanged  ·  {}", reply.id, no.error)
            } else {
                let moved: usize = reply.rerouted.iter().map(|g| g.ids.len()).sum();
                let past: usize = reply.past_fork.iter().map(|g| g.ids.len()).sum();
                let state = if roads.added {
                    "built"
                } else if reply.closed {
                    "closed"
                } else {
                    "open"
                };
                format!(
                    "{} {state}  ·  {moved} rerouted  ·  {past} past fork",
                    reply.id
                )
            }
        } else if let Some(points) = &roads.draft {
            format!(
                "{} points  ·  Click graded ground to draw. Snap to roads and door paths.",
                points.len()
            )
        } else if let Some(site) = &roads.vacancy
            && recent
        {
            format!("{} vacant  ·  Approach removed", site.id)
        } else if let Some(id) = &roads.closed_road {
            format!("{id} closed")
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

// The point a fraction `t` of the way along a profile, by ground distance.
// It has a height only where both ends of its piece have one.
fn along(profile: &[(glam::DVec2, Option<f64>)], t: f64) -> Option<(glam::DVec2, Option<f64>)> {
    let total: f64 = profile.windows(2).map(|w| w[0].0.distance(w[1].0)).sum();
    let mut left = total * t;
    for w in profile.windows(2) {
        let ((a, ya), (b, yb)) = (w[0], w[1]);
        let step = a.distance(b);
        if left <= step && step > 0. {
            let f = left / step;
            return Some((a.lerp(b, f), ya.zip(yb).map(|(ya, yb)| ya + (yb - ya) * f)));
        }
        left -= step;
    }
    profile.last().copied()
}

/// A wheel's reason to stand still, appended to a site edit's line.
fn still(dry: &Option<String>) -> String {
    dry.as_ref()
        .map_or_else(String::new, |why| format!("  ·  {why}"))
}
