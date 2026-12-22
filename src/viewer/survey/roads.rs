//! Draw on the displayed ground plane, then submit the same region actions
//! as the headless client. A draft can outlive a camera jump.
use super::{Action, GOLD, INK, Rect, Survey, Ui, controls::Stage, egui};
use crate::{Archetype, ClosureAction, regions::view::SiteTool};

impl Survey {
    pub(super) fn pick_road(&self, camera: super::Camera, pixel: glam::DVec2) -> Option<String> {
        let ground = self.live.cache.ground_pick(camera, pixel)?;
        let at = glam::dvec2(ground.x, ground.z);
        self.live
            .roads
            .lines
            .iter()
            .map(|(id, line)| (id, at.distance(crate::routes::closest(at, line))))
            .filter(|(_, d)| *d <= crate::routes::ROAD_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id.clone())
    }

    fn road_name(&self, id: &str) -> String {
        if let Some(n) = self.live.roads.gates.keys().position(|key| key == id) {
            return format!("Gate {}", n + 1);
        }
        let roads = &self.live.roads.lines;
        if roads.len() > 1
            && let Some(n) = roads.keys().position(|key| key == id)
        {
            format!("Road {}", n + 1)
        } else {
            "Road".into()
        }
    }

    pub(super) fn road_card(&mut self, ui: &mut Ui, id: &str) {
        self.card_title(ui, self.road_name(id));
        let closed = self.live.roads.closed_road.as_deref();
        let reopen = closed == Some(id);
        let label = if reopen {
            "Reopen road"
        } else {
            "Close road · carriers detour"
        };
        if ui
            .add_enabled(closed.is_none() || reopen, egui::Button::new(label))
            .on_disabled_hover_text("Reopen the closed road first")
            .clicked()
        {
            self.live.error = self
                .live
                .execute(Action::RoadClosure {
                    id: id.into(),
                    action: if reopen {
                        ClosureAction::Open
                    } else {
                        ClosureAction::Close
                    },
                })
                .err();
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn road_controls(&mut self, ui: &mut Ui) {
        let roads = &self.live.roads;
        if self.live.preparing() && !roads.checking {
            ui.label("Applying change…");
            return;
        }
        if let Some(tool) = &roads.tool {
            let title = match tool {
                SiteTool::Place { role, .. } => format!("Place {role:?}"),
                SiteTool::Move { id, .. } => format!("Move {}", self.site_name(id)),
            };
            ui.horizontal(|ui| {
                ui.label(title);
                if ui.button("Cancel").clicked() {
                    self.cancel_site();
                }
            });
            ui.label("R  Rotate door   ·   Esc  Cancel");
            if matches!(self.live.roads.tool, Some(SiteTool::Place { .. })) {
                ui.label("Shift-click to keep building");
            }
            return;
        }
        if self.refitting || roads.preview.is_some() {
            return;
        }
        let mut action = None;
        if self.live.roads.draft.is_none() {
            ui.colored_label(GOLD, "BUILD");
            ui.horizontal_wrapped(|ui| {
                for role in Archetype::ALL {
                    if ui.button(format!("{role:?}")).clicked() {
                        self.live.clear_feedback();
                        self.live.roads.tool = Some(SiteTool::Place {
                            id: self.live.new_site_id(),
                            role,
                            repeat: false,
                        });
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            if let Some(points) = &mut self.live.roads.draft {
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
                if !self.live.roads.gates.is_empty() {
                    ui.menu_button("Gates", |ui| {
                        for (index, (id, closed)) in self.live.roads.gates.iter().enumerate() {
                            let (verb, change) = if *closed {
                                ("Open", ClosureAction::Open)
                            } else {
                                ("Close", ClosureAction::Close)
                            };
                            if ui.button(format!("{verb} gate {}", index + 1)).clicked() {
                                action = Some(Action::GateClosure {
                                    id: id.clone(),
                                    action: change,
                                });
                                ui.close();
                            }
                        }
                    });
                }
            }
        });
        if let Some(action) = action {
            self.live.error = self.live.execute(action).err();
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn road_point(&mut self, camera: super::Camera, pixel: glam::DVec2) {
        let Some(ground) = self.live.cache.ground_pick(camera, pixel) else {
            self.live.error = Some("Click loaded ground".into());
            return;
        };
        let ground = glam::DVec2::new(ground.x, ground.z);
        let at = self.live.snap(ground).to_array();
        let points = self.live.roads.draft.as_mut().unwrap();
        if points.len() == 32 {
            self.live.error = Some("Road limit: 32 points".into());
        } else if points.last() != Some(&at) {
            points.push(at);
            self.live.clear_feedback();
        }
    }

    fn blocker(&self, reason: &str) -> String {
        if let Some(id) = reason.strip_prefix("sites require 1.5 m of clearance from ") {
            return format!("Too close to the {} · Leave 1.5 m", self.site_name(id));
        }
        if let Some(id) = reason.strip_prefix("building would block the approach to ") {
            return format!("Blocks the path to the {}", self.site_name(id));
        }
        if let Some((from, to)) = reason
            .strip_prefix("no road connection from ")
            .and_then(|route| route.split_once(" to "))
        {
            return format!(
                "No detour from the {} to the {}",
                self.site_name(from),
                self.site_name(to)
            );
        }
        match reason {
            "door steps overlap the road" => "Steps on the road · Move back",
            _ if reason.contains("the race of site") => "Too close to the millrace",
            "site too steep for a level foundation" => "Too steep · Find gentler ground",
            "door needs too many steps" => "Too steep at the door · Try R to turn it",
            "path would cross water" | "walking footprint crosses water; no bridge or ford" => {
                "Path crosses water · Move inland"
            }
            "path to the road is too steep"
            | "native road too steep for full-width foot clearance" => {
                "Path too steep · Try R to turn the door"
            }
            _ if reason.starts_with("tree would intersect")
                || reason.ends_with("would intersect a tree") =>
            {
                "Too close to a tree"
            }
            "at most 16 streamed buildings" => "Town full · Vacate a building first",
            "site footprint would enter the river" => "In the water · Move inland",
            "no road approach for this building" => "No path to the road · Try R to turn the door",
            "building needs a nearby road" => "Too far from a road",
            "point outside baked terrain" => "Outside the valley",
            _ if reason.starts_with("site would overlap a road") => "Too close to the road",
            _ if reason.starts_with("loaded approach") => "Not enough space for a delivery",
            _ => reason,
        }
        .to_owned()
    }

    pub(super) fn road_overlay(&self, p: &egui::Painter, rect: Rect, card: Rect) {
        let roads = &self.live.roads;
        let delivery = self.live.cache.delivery();
        let mut anchor = None;
        if let Some(camera) = self.displayed {
            if let Some(preview) = &roads.preview
                && let Some(site) = &preview.plan
                && let Some((_, Some(y))) = self.live.cache.ground_line(&[site.center], 0.).pop()
            {
                let bounds =
                    super::preview::ghost(p, rect, camera, preview, roads.checking, y as f32);
                if bounds.intersects(rect) {
                    anchor = Some(bounds);
                }
            } else if roads.draft.is_none() && roads.tool.is_none() {
                if let Some(id) = self
                    .selected
                    .as_ref()
                    .filter(|id| Some(*id) != self.hovered.as_ref())
                    && let Some(model) = self.live.cache.visible_building(id)
                {
                    super::preview::outline(
                        p,
                        rect,
                        camera,
                        model,
                        self.cutaway.as_ref() == Some(id),
                        true,
                    );
                }
                if let Some(id) = &self.hovered
                    && let Some(model) = self.live.cache.visible_building(id)
                {
                    let bounds = super::preview::outline(
                        p,
                        rect,
                        camera,
                        model,
                        self.cutaway.as_ref() == Some(id),
                        self.selected.as_ref() == Some(id),
                    );
                    let name = self.site_name(id);
                    let status = if self.can_move(id) {
                        "Drag to move"
                    } else {
                        "Working · Cannot move yet"
                    };
                    let board = delivery.and_then(|t| t.supply.as_ref());
                    let shortage = board
                        .and_then(|board| {
                            let job = board
                                .production
                                .iter()
                                .find(|job| &job.process.site == id)?;
                            job.missing(&board.stock)
                        })
                        .map_or_else(String::new, |item| format!("Needs {} · ", item.good));
                    let stock: String = board
                        .into_iter()
                        .flat_map(|board| &board.stock)
                        .filter(|bin| &bin.site == id)
                        .map(|bin| format!("  ·  {} {}", bin.units, bin.good))
                        .collect();
                    super::preview::caption(
                        p,
                        rect,
                        card,
                        bounds,
                        format!("{name}{stock}\n{shortage}{status}"),
                        egui::Color32::WHITE,
                    );
                }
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
            if roads.draft.is_none() && !self.live.editing_site() {
                for (id, width) in [(roads.hovered.as_ref(), 2.), (roads.selected.as_ref(), 4.)] {
                    if let Some(id) = id
                        && let Some(line) = roads.lines.get(id)
                    {
                        stroke(&on_ground(line), egui::Stroke::new(width, GOLD));
                    }
                }
                if let Some(id) = &roads.hovered
                    && let Some(pos) = p.ctx().pointer_hover_pos()
                {
                    let state = if roads.closed_road.as_ref() == Some(id) {
                        "Closed"
                    } else {
                        "Open"
                    };
                    super::preview::caption(
                        p,
                        rect,
                        card,
                        Rect::from_center_size(pos, egui::Vec2::ZERO),
                        format!("{} · {state}", self.road_name(id)),
                        egui::Color32::WHITE,
                    );
                }
            }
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
        let recent = roads
            .edit_tick
            .zip(delivery)
            .is_none_or(|(at, t)| t.tick < at + 5 * u64::from(crate::TICK_HZ));
        let note = if let Some(preview) = &roads.preview {
            if roads.checking {
                "Checking access…".into()
            } else if let Some(reason) = &preview.refusal {
                self.blocker(reason)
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
                let hint = match roads.tool {
                    Some(SiteTool::Place { .. }) => "Click to place",
                    Some(SiteTool::Move { .. }) if p.ctx().input(|i| i.pointer.primary_down()) => {
                        "Release to move"
                    }
                    Some(SiteTool::Move { .. }) => "Click to move",
                    None => "Click or Enter to refit",
                };
                format!(
                    "{hint}  ·  Door {:?}\n{role:?}  ·  {} × {} m{projection}{removed}",
                    site.door.unwrap(),
                    site.body().size.x,
                    site.body().size.y
                )
            }
        } else if let Some(error) = self.live.error.as_ref().filter(|_| delivery.is_some()) {
            error.clone()
        } else if let Some(SiteTool::Place { role, .. }) = &roads.tool {
            format!("Place {role:?}  ·  Choose level ground near a road")
        } else if let Some(fit) = &roads.last_refit
            && recent
        {
            let [x, z] = fit.size;
            format!(
                "{}  ·  {:?} shell  ·  {x} × {z} m  ·  Door {:?}  ·  Production unchanged{}",
                self.site_name(&fit.id),
                fit.shell,
                fit.door,
                still(&fit.dry)
            )
        } else if let Some(at) = &roads.last_place
            && recent
        {
            let dry = still(&at.dry);
            format!("{:?} built  ·  Approach connected{dry}", at.role)
        } else if let Some(site) = &roads.last_move
            && recent
        {
            format!(
                "{} moved  ·  Approach connected{}",
                self.site_name(&site.id),
                still(&site.dry)
            )
        } else if let Some(reply) = &roads.last_edit
            && recent
        {
            if let Some(no) = reply.stranded.first() {
                format!(
                    "{} unchanged  ·  {}",
                    self.road_name(&reply.id),
                    self.blocker(&no.error)
                )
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
                    self.road_name(&reply.id)
                )
            }
        } else if let Some(points) = &roads.draft {
            format!(
                "{} points  ·  Click graded ground to draw. Snap to roads and door paths.",
                points.len()
            )
        } else if roads.vacancy.is_some() && recent {
            "Plot vacant  ·  Approach removed".into()
        } else if let Some(id) = &roads.closed_road {
            format!("{} closed", self.road_name(id))
        } else {
            return;
        };
        if let Some(anchor) = anchor {
            let color = if roads.preview.as_ref().is_some_and(|p| p.refusal.is_some()) {
                egui::Color32::from_rgb(255, 154, 131)
            } else {
                GOLD
            };
            let keys = if matches!(roads.tool, Some(SiteTool::Place { .. })) {
                "R rotate · Shift repeat · Esc cancel"
            } else {
                "R rotate · Esc cancel"
            };
            super::preview::caption(p, rect, card, anchor, format!("{note}\n{keys}"), color);
            return;
        }
        let label = p.layout(
            note,
            egui::FontId::proportional(14.),
            GOLD,
            rect.width() - 40.,
        );
        let at = rect.right_top() + egui::vec2(-26. - label.size().x, 24.);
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
