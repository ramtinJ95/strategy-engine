use super::{
    Camera, GOLD, INK, MUTED, Rect, Survey, Ui,
    controls::{Control, Stage as _, kind},
    egui,
    preview::{self, BLOCKED, CLEAR},
};
use crate::viewer::format::title;
use crate::viewer::hud::{self, BACK, CANCEL, VACATE};
use crate::{
    ClosureAction, Site,
    regions::{Cache, WallEdit, view::SiteTool},
    traffic::build::Job,
    wall::line_of,
};
use glam::{DVec2, Vec3Swizzles};

const GATE_REACH: f32 = 60.;
const ROAD_PULL: i32 = 2;
const DOOR_BESIDE: f64 = 5.;
const WALL_HEIGHT: f32 = 4.;

fn part_list(cache: &Cache, id: &str, site: &Site, parts: &[String]) -> String {
    let mut names: Vec<String> = Vec::new();
    for part in parts {
        let name = match part.split_once('/') {
            Some((prop, _)) => cache
                .loaded_site(&format!("{id}/{prop}"))
                .map_or_else(|| prop.into(), |prop| kind(prop).into()),
            None => site.part_called(part),
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(", ")
}

pub(super) fn state(site: &Site) -> Option<&'static str> {
    Some(if site.broken.is_empty() {
        match (site.gate(), site.gate_closed()) {
            (true, true) => "Closed",
            (true, false) => "Open",
            _ => return None,
        }
    } else if site.standing_parts().is_empty() {
        if site.dressing().is_some() {
            "Broken"
        } else {
            "In ruins"
        }
    } else if site.gate() && !site.can_close() {
        "Broken open"
    } else if site.gate_closed() {
        "Damaged · Closed"
    } else {
        "Damaged"
    })
}

pub(super) fn line_name(line: &str) -> String {
    let name = title(line);
    if line.starts_with("wall") {
        name
    } else {
        format!("{name} wall")
    }
}

pub(super) fn focus_button(ui: &mut Ui, id: &str) -> Option<Control> {
    ui.button("Focus")
        .clicked()
        .then(|| Control::Focus { id: id.into() })
}

pub(super) fn break_menu(
    ui: &mut Ui,
    cache: &Cache,
    id: &str,
    site: &Site,
) -> (Option<Control>, Vec<(String, String)>) {
    let (mut control, mut falling) = (None, Vec::new());
    ui.add_enabled_ui(!site.standing_parts().is_empty(), |ui| {
        ui.menu_button("Break", |ui| {
            for (part, mut dropped) in site.breakable() {
                dropped.extend(cache.dropped_beside(id, part));
                let name = title(&site.part_called(part));
                let label = match dropped.as_slice() {
                    [] => name,
                    dropped => {
                        let list = part_list(cache, id, site, dropped);
                        format!("{name} · brings down {list}")
                    }
                };
                let entry = ui.button(label);
                if entry.hovered() {
                    let falls = dropped.into_iter().chain([part.into()]);
                    let falls = falls.map(|part| match part.split_once('/') {
                        Some((prop, part)) => (format!("{id}/{prop}"), part.into()),
                        None => (id.to_owned(), part),
                    });
                    falling = falls.collect();
                }
                if entry.clicked() {
                    control = Some(Control::Break {
                        id: id.into(),
                        part: part.into(),
                    });
                    ui.close();
                }
            }
        });
    });
    (control, falling)
}

impl Survey {
    pub(super) fn break_repair_menus(
        &self,
        ui: &mut Ui,
        id: &str,
        site: &Site,
    ) -> (Option<Control>, Vec<(String, String)>) {
        let (broken, falling) = break_menu(ui, &self.live.cache, id, site);
        let mended = super::works::repair_menu(ui, id, site);
        (mended.or(broken), falling)
    }

    pub(super) fn barrier_name(&self, id: &str) -> String {
        let (line, piece) = line_of(id);
        match piece {
            None => format!("{} tower", title(line)),
            Some(piece) if piece.starts_with("gate") => {
                let gates = self.live.roads.gates.keys();
                let alone = gates.filter(|g| line_of(g).0 == line).count() < 2;
                let number = if alone {
                    String::new()
                } else {
                    format!(" {}", &piece["gate".len()..])
                };
                format!("{} gate{number}", title(line))
            }
            Some(_) => line_name(line),
        }
    }

    pub(super) fn gate_at(&self, camera: Camera, pixel: DVec2) -> Option<String> {
        let ground = self.live.cache.ground_pick(camera, pixel)?;
        let at = glam::dvec2(ground.x, ground.z);
        self.live
            .cache
            .barriers()
            .find(|(_, site)| site.gate() && site.parcel(0.).contains(at))
            .map(|(id, _)| id.clone())
    }

    pub(super) fn is_barrier(&self, id: &str) -> bool {
        self.live.cache.loaded_site(id).is_some_and(Site::defence)
    }

    pub(super) fn is_prop(&self, id: &str) -> bool {
        let site = self.live.cache.loaded_site(id);
        site.is_some_and(|site| site.dressing().is_some())
    }

    pub(super) fn wall_outcome(&self) -> Option<String> {
        if let Some(taken) = &self.live.roads.last_order {
            let who = match &taken.worker {
                Some(id) => format!("{} builds it", self.person_name(id)),
                None => "Nobody is free to build it".into(),
            };
            let goods: Vec<_> = (taken.takes.goods.iter().zip(&taken.from))
                .map(|(a, from)| format!("{} {} from {}", a.units, a.good, self.site_name(from)))
                .collect();
            let goods = goods.join(", ");
            return Some(format!(
                "Ordered · {} · {goods} · {who}",
                self.job_name(&taken.work)
            ));
        }
        if let Some(repaired) = &self.live.roads.last_repair {
            let site = self.live.cache.loaded_site(&repaired.id)?;
            let with = match repaired.raised.as_slice() {
                [] => String::new(),
                raised => format!(
                    " · With it: {}",
                    part_list(&self.live.cache, &repaired.id, site, raised)
                ),
            };
            return Some(format!(
                "{} · {} repaired{with}",
                self.site_name(&repaired.id),
                title(&site.part_called(&repaired.part)),
            ));
        }
        if let Some(broken) = &self.live.roads.last_break {
            let site = self.live.cache.loaded_site(&broken.id)?;
            let also = match broken.dropped.as_slice() {
                [] => String::new(),
                dropped => {
                    let list = part_list(&self.live.cache, &broken.id, site, dropped);
                    format!(" · Down with it: {list}")
                }
            };
            let moved: usize = broken.rerouted.iter().map(|g| g.ids.len()).sum();
            let moved = match moved {
                0 => String::new(),
                n => format!(" · {n} rerouted"),
            };
            return Some(format!(
                "{} · {} broken{also}{moved}",
                self.site_name(&broken.id),
                title(&site.part_called(&broken.part)),
            ));
        }
        let change = self.live.roads.last_wall.as_ref()?;
        let tower = change.added.iter().find(|id| line_of(id).1.is_none());
        if let Some(tower) = tower {
            let gates = change.added.iter().filter(|id| gate(id)).count();
            let fitted = match gates {
                0 => String::new(),
                1 => " · Gate on the road".into(),
                n => format!(" · {n} gates on the road"),
            };
            return Some(format!("{} built{fitted}", line_name(tower)));
        }
        if let Some(id) = change.added.iter().find(|id| gate(id)) {
            return Some(format!("{} fitted", self.barrier_name(id)));
        }
        Some(match change.removed.as_slice() {
            [id] => format!("{} taken down", self.barrier_name(id)),
            [id, ..] => format!("{} taken down", line_name(line_of(id).0)),
            [] => return None,
        })
    }

    fn piece_card(
        &mut self,
        ui: &mut Ui,
        id: &str,
        heading: String,
        subtitle: impl FnOnce(&Self, &Site) -> String,
        with_roof: bool,
        extra: impl FnOnce(&mut Self, &mut Ui, &Site) -> Option<Control>,
    ) {
        self.card_title(ui, heading);
        let Some(site) = self.live.cache.loaded_site(id).cloned() else {
            return;
        };
        let state = state(&site).map_or_else(String::new, |s| format!(" · {s}"));
        ui.colored_label(MUTED, format!("{}{state}", subtitle(self, &site)));
        self.harm_lines(ui, id);
        let mut control = extra(self, ui, &site);
        let mut falling = Vec::new();
        ui.horizontal(|ui| {
            if with_roof {
                control = super::controls::roof_button(ui, self, id).or(control.take());
            }
            let (action, aimed) = self.break_repair_menus(ui, id, &site);
            (control, falling) = (action.or(control.take()), aimed);
            control = focus_button(ui, id).or(control.take());
        });
        control = self.work_rows(ui, Some(id)).or(control);
        if site.tower() {
            let sight = self.sight_button(ui, crate::regions::Viewer::Tower(id.into()));
            control = sight.or(control);
        }
        self.aim_break(ui, falling);
        if let Some(control) = control {
            self.control(control);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn barrier_controls(&mut self, ui: &mut Ui, id: &str) {
        let heading = self.barrier_name(id);
        self.piece_card(
            ui,
            id,
            heading,
            |_, site| title(site.barrier.as_ref().map_or("", |b| b.kit.name())),
            true,
            |s, ui, site| {
                let (is_gate, closed) = (site.gate(), site.gate_closed());
                let hung = !is_gate || site.can_close();
                let line = line_of(id).0;
                let shut = |id: &str| s.live.roads.gates.get(id) == Some(&true);
                let line_shut =
                    (s.live.roads.gates.keys()).any(|g| line_of(g).0 == line && shut(g));
                let mut control = None;
                if is_gate && hung {
                    let (label, action) = if closed {
                        ("Reopen gate", ClosureAction::Open)
                    } else {
                        ("Close gate · carriers detour", ClosureAction::Close)
                    };
                    let primary =
                        egui::Button::new(label).fill(egui::Color32::from_rgb(32, 99, 90));
                    if ui.add(primary).clicked() {
                        control = Some(Control::Gate {
                            id: id.into(),
                            action,
                        });
                    }
                    if let Some(by) = s.closed_by(id) {
                        ui.colored_label(MUTED, format!("Told by {by}"));
                    }
                }
                ui.horizontal(|ui| {
                    for (label, help, whole, blocked) in [
                        (
                            VACATE.label("Remove piece"),
                            "Take down only this piece",
                            false,
                            closed,
                        ),
                        (
                            "Remove wall".into(),
                            "Take down the whole line with its tower and gates",
                            true,
                            line_shut,
                        ),
                    ] {
                        if ui
                            .add_enabled(!blocked, egui::Button::new(label))
                            .on_hover_text(help)
                            .on_disabled_hover_text("Reopen the gate first")
                            .clicked()
                        {
                            control = Some(Control::RemoveWall {
                                id: id.into(),
                                line: whole,
                            });
                        }
                    }
                });
                control
            },
        );
    }

    pub(super) fn harm_lines(&self, ui: &mut Ui, id: &str) {
        let Some(plan) = self.live.cache.loaded_site(id) else {
            return;
        };
        for harmed in self.live.cache.harmed().filter(|h| h.site == id) {
            let condition = self.condition(harmed.left, Some(harmed.struck_by));
            let name = title(&plan.part_called(harmed.part));
            ui.colored_label(GOLD, format!("{name} · {condition}"));
            if let Some(why) = harmed.waits {
                ui.colored_label(GOLD, format!("About to come down · {}", self.blocker(why)));
            }
        }
    }

    pub(super) fn prop_controls(&mut self, ui: &mut Ui, id: &str) {
        let heading = self.site_name(id);
        self.piece_card(
            ui,
            id,
            heading,
            |s, _| {
                crate::dressing::host(id).map_or_else(
                    || "By the street".into(),
                    |host| format!("Beside {}", s.site_name(host)),
                )
            },
            false,
            |_, _, _| None,
        );
    }

    pub(super) fn aim_break(&mut self, ui: &Ui, falling: Vec<(String, String)>) {
        if self.falling != falling {
            self.falling = falling;
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn wall_choices(&mut self, ui: &mut Ui) {
        let Some(SiteTool::Wall { kit, gates, .. }) = &mut self.live.roads.tool else {
            return;
        };
        ui.horizontal(|ui| {
            for name in crate::barrier::kit_names() {
                if ui
                    .add(egui::Button::new(title(name)).selected(kit == name))
                    .clicked()
                {
                    *kit = name.to_owned();
                }
            }
            ui.checkbox(gates, "Gates at roads")
                .on_hover_text("Fit a gate wherever a road crosses the wall squarely");
        });
    }

    pub(super) fn barrier_input(
        &mut self,
        camera: Camera,
        pixel: Option<glam::Vec2>,
        click: Option<bool>,
    ) {
        let gate = matches!(self.live.roads.tool, Some(SiteTool::Gate { .. }));
        if self.live.roads.confirming && (gate || click.is_none()) {
            return;
        }
        let result = if gate {
            match pixel.and_then(|at| self.gate_under(camera, at)) {
                Some((edit, piece)) => self.live.aim_barrier(edit, vec![piece], click),
                None => {
                    self.live.roads.wall_preview = None;
                    Ok(())
                }
            }
        } else {
            match pixel.and_then(|at| self.live.cache.ground_pick(camera, at.as_dvec2())) {
                Some(at) => self.live.aim_wall(glam::dvec2(at.x, at.z), click),
                None if self.live.roads.confirming => Ok(()),
                None => {
                    self.live.roads.wall_preview = None;
                    Ok(())
                }
            }
        };
        if let Err(error) = result {
            self.live.clear_feedback();
            self.live.error = Some(error);
        }
    }

    fn gate_under(&self, camera: Camera, at: glam::Vec2) -> Option<(WallEdit, (String, Site))> {
        let far = |spot: [i32; 2], site: &Site| -> Option<f32> {
            let foot = self.ground_y(site.center)?;
            let p = |y| camera.project(glam::vec3(spot[0] as f32, y, spot[1] as f32));
            let [a, b] = [p(foot), p(foot + WALL_HEIGHT)].map(|v| glam::vec2(v.x, v.y));
            let t = ((at - a).dot(b - a) / a.distance_squared(b).max(1e-3)).clamp(0., 1.);
            Some(at.distance(a.lerp(b, t)))
        };
        let (_, line, mut spot, site) = self
            .live
            .gate_spots()
            .filter_map(|(line, spot, site)| Some((far(spot, site)?, line, spot, site)))
            .filter(|(d, ..)| *d <= GATE_REACH)
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        let axis = site.line_axis();
        let pull = |road: &[i32; 2]| (road[axis] - spot[axis]).abs();
        if let Some(road) = self
            .live
            .road_gates()
            .into_iter()
            .filter(|road| road[1 - axis] == spot[1 - axis] && pull(road) <= ROAD_PULL)
            .min_by_key(pull)
        {
            spot = road;
        }
        let kit = site.barrier.as_ref()?.kit;
        let edit = WallEdit::FitOpening {
            wall: line.into(),
            at: spot,
        };
        Some((edit, (line.into(), crate::wall::opening(kit, spot, axis))))
    }

    fn ground_y(&self, at: DVec2) -> Option<f32> {
        let (_, y) = self.live.cache.ground_line(&[at], 0.).pop()?;
        Some(y? as f32)
    }

    pub(super) fn barrier_overlay(
        &self,
        p: &egui::Painter,
        rect: Rect,
        card: Rect,
        camera: Camera,
    ) -> Rect {
        let roads = &self.live.roads;
        let projector = crate::viewer::geometry::ViewportProjector::new(camera, rect);
        let pixel = |at: DVec2, lift: f32| Some(projector.ground(at, self.ground_y(at)? + lift));
        let metres = |at: [i32; 2]| glam::IVec2::from(at).as_dvec2();
        let placed: &[[i32; 2]] = match &roads.tool {
            Some(SiteTool::Wall { points, .. }) => points,
            _ => {
                for at in self.live.road_gates() {
                    if let Some(at) = pixel(metres(at), 0.05) {
                        p.circle_filled(at, 9., INK);
                        p.circle_stroke(at, 6., egui::Stroke::new(3., GOLD));
                    }
                }
                &[]
            }
        };
        let cursor = p.ctx().pointer_hover_pos().filter(|&at| rect.contains(at));
        let Some(aim) = &roads.wall_preview else {
            if let (Some(at), Some(SiteTool::Gate { .. })) = (cursor, &roads.tool) {
                let planned = self.work_at(rect, camera, at);
                let says = match planned.map(|b| &b.work) {
                    Some(Job::Wall { .. }) => "This wall is not built yet",
                    _ => "Point at a wall",
                };
                preview::caption(
                    p,
                    rect,
                    card,
                    Rect::from_center_size(at, egui::Vec2::ZERO),
                    format!("{says}\n{} cancel", CANCEL.name()),
                    egui::Color32::WHITE,
                );
            }
            return Rect::NOTHING;
        };
        let refusal = aim.preview.refusal.as_deref();
        let color = if refusal.is_some() {
            BLOCKED
        } else if roads.checking {
            GOLD
        } else {
            CLEAR
        };
        let mut bounds = Rect::NOTHING;
        // Far pieces first: each ghost piece only sorts its own faces.
        let eye = camera.direction();
        let mut pieces: Vec<_> = aim.pieces.iter().collect();
        let depth = |site: &Site| eye.dot(site.center.as_vec2().extend(0.).xzy());
        pieces.sort_by(|a, b| depth(&a.1).total_cmp(&depth(&b.1)));
        for (_, site) in &pieces {
            let (Some(barrier), Some(seat)) = (&site.barrier, self.live.cache.seat(site)) else {
                continue;
            };
            let model = crate::geometry::Model::barrier(site, barrier, &seat);
            preview::shell(p, rect, camera, &model, color);
        }
        for (_, site) in &pieces {
            let plot = site.parcel(0.);
            let [Some(a), Some(b), Some(c), Some(d)] = plot.corners().map(|at| pixel(at, 0.02))
            else {
                continue;
            };
            let base = [a, b, c, d];
            bounds = bounds.union(Rect::from_points(&base));
            if refusal.is_some() {
                preview::hatch(p, base, BLOCKED);
            }
        }
        if let Some(goods) = &aim.preview.goods {
            super::works::ahead(p, rect, camera, goods, CLEAR);
        }
        let beside = |path: &[DVec2]| {
            pieces.iter().any(|(_, site)| {
                let plot = site.parcel(DOOR_BESIDE);
                path.windows(2).any(|p| plot.cuts(p[0], p[1]))
            })
        };
        for door in &aim.preview.doors {
            if !door.blocked && !beside(&door.path) {
                continue;
            }
            let color = if door.blocked { BLOCKED } else { GOLD };
            let line: Vec<_> = door.path.iter().filter_map(|&at| pixel(at, 0.02)).collect();
            p.add(egui::Shape::line(line.clone(), egui::Stroke::new(6., INK)));
            p.add(egui::Shape::line(line, egui::Stroke::new(3., color)));
        }
        for &at in placed {
            if let Some(at) = pixel(metres(at), 0.02) {
                p.circle_filled(at, 6., INK);
                p.circle_filled(at, 4., GOLD);
            }
        }
        let (at, text) = match &aim.preview.edit {
            WallEdit::Break { .. } => return Rect::NOTHING,
            WallEdit::FitOpening { at, .. } => (*at, "Click to fit a gate".into()),
            WallEdit::Wall {
                points, openings, ..
            } => {
                let at = *points.last().expect("an aimed point");
                let length = |a, b| metres(a).distance(metres(b));
                let text = match points.as_slice() {
                    [_] => "Click to start the wall".into(),
                    [a, b] => format!("Click to set the tower · {} m", length(*a, *b)),
                    [_, b, c, ..] => format!("Click to build · {} m", length(*b, *c)),
                    [] => unreachable!("an aimed point"),
                };
                let gates = match openings.len() {
                    0 => String::new(),
                    1 => "\nGate on the road".into(),
                    n => format!("\n{n} gates on the road"),
                };
                (at, text + &gates)
            }
        };
        let Some(center) = pixel(metres(at), 0.02) else {
            return bounds;
        };
        if refusal.is_some() {
            preview::cross(p, center);
        } else {
            p.circle_filled(center, 7., INK);
            p.circle_stroke(center, 5., egui::Stroke::new(2., color));
        }
        let text = match refusal {
            Some(reason) => self.wall_blocker(&aim.preview.edit, reason),
            None if roads.checking => "Checking wall…".into(),
            None => text,
        };
        let keys = if placed.is_empty() {
            format!("{} cancel", CANCEL.name())
        } else {
            format!("{} back · {} cancel", BACK.name(), CANCEL.name())
        };
        let repeat = if placed.is_empty() && aim.preview.edit.commit().is_some() {
            format!("{} repeat · ", hud::REPEAT.0)
        } else {
            String::new()
        };
        let mut anchor = Rect::from_center_size(center, egui::Vec2::ZERO);
        if let Some(at) = cursor {
            anchor.extend_with(at);
        }
        if let Some(last) = placed.last().and_then(|&at| pixel(metres(at), 0.02)) {
            let delta = last - center;
            anchor.extend_with(center + delta.normalized() * delta.length().min(80.));
        }
        preview::caption(
            p,
            rect,
            card,
            anchor,
            format!("{text}\n{repeat}{keys}"),
            color,
        );
        bounds
    }

    pub(super) fn barrier_tool(&self) -> bool {
        matches!(
            self.live.roads.tool,
            Some(SiteTool::Wall { .. } | SiteTool::Gate { .. })
        )
    }
}

fn gate(id: &str) -> bool {
    line_of(id).1.is_some_and(|piece| piece.starts_with("gate"))
}
