//! Walls and gates in the live view: the Wall and Gate tools, the ghost
//! they aim, the card of a standing piece and the names both go by. Every
//! size comes from the kit and every verdict from the storage owner.
use super::{
    Camera, GOLD, INK, MUTED, Rect, Survey, Ui,
    controls::{Control, Stage as _, kind},
    egui,
    preview::{self, BLOCKED, CLEAR},
};
use crate::viewer::hud::{self, BACK, CANCEL, VACATE};
use crate::{
    ClosureAction, Site,
    regions::{Cache, WallEdit, view::SiteTool},
    traffic::build::{Job, ORDER},
    wall::line_of,
};
use glam::{DVec2, Vec3Swizzles};

/// How close in image pixels the cursor must come to a wall to aim a gate at it.
const GATE_REACH: f32 = 60.;
/// Metres along a wall within which a gate takes the place a road points at.
const ROAD_PULL: i32 = 2;
/// How near a door path runs to a ghost piece to be drawn while it is clear.
const DOOR_BESIDE: f64 = 5.;
/// The part of a wall's height the cursor can point at, in metres.
const WALL_HEIGHT: f32 = 4.;

/// `wall12` as the player reads it: "Wall 12".
pub(super) fn title(id: &str) -> String {
    let name = id.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = &id[name.len()..];
    let mut words: String = name.replace(['-', '_'], " ").trim().into();
    if let Some(first) = words.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    if number.is_empty() {
        words
    } else {
        format!("{words} {number}")
    }
}

/// Parts as the player reads them. A prop that came off a wall of `site`, as
/// `sign/board`, goes by its own name, however many parts it had.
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

/// What a player sees of a piece: a gate's leaves, or that it is damaged.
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

/// Every standing part of a site to break, with what comes down with it: the
/// break clicked, and the parts of the entry under the cursor by their site.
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
    /// A piece by the line it stands in, so a gate keeps its name when
    /// another wall goes up or comes down.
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

    /// The gate whose passage is under the cursor: through its open leaves
    /// a click would otherwise only find the road.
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

    /// What the last wall edit did, for the notice.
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
        // Only a new line lays a tower; a gate re-lays the panels beside it.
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

    /// The whole line of a standing piece and the piece itself come down
    /// from here, and a gate shuts and opens.
    pub(super) fn barrier_controls(&mut self, ui: &mut Ui, id: &str) {
        self.card_title(ui, self.barrier_name(id));
        let Some(site) = self.live.cache.loaded_site(id).cloned() else {
            return;
        };
        let kit = site.barrier.as_ref().map_or("", |b| b.kit.name());
        let (is_gate, closed) = (site.gate(), site.gate_closed());
        let hung = !is_gate || site.can_close();
        let state = state(&site).map_or_else(String::new, |s| format!(" · {s}"));
        ui.colored_label(MUTED, format!("{}{state}", title(kit)));
        self.harm_lines(ui, id);
        let line = line_of(id).0;
        let shut = |id: &str| self.live.roads.gates.get(id) == Some(&true);
        let line_shut = (self.live.roads.gates.keys()).any(|g| line_of(g).0 == line && shut(g));
        let (mut control, mut falling) = (None, Vec::new());
        if is_gate && hung {
            let (label, action) = if closed {
                ("Reopen gate", ClosureAction::Open)
            } else {
                ("Close gate · carriers detour", ClosureAction::Close)
            };
            let primary = egui::Button::new(label).fill(egui::Color32::from_rgb(32, 99, 90));
            if ui.add(primary).clicked() {
                control = Some(Control::Gate {
                    id: id.into(),
                    action,
                });
            }
            if let Some(by) = self.closed_by(id) {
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
        ui.horizontal(|ui| {
            control = super::controls::roof_button(ui, self, id).or(control.take());
            let (broken, aimed) = break_menu(ui, &self.live.cache, id, &site);
            (control, falling) = (broken.or(control.take()), aimed);
            let mended = super::works::repair_menu(ui, id, &site);
            control = mended.or(control.take());
            if ui.button("Focus").clicked() {
                control = Some(Control::Focus { id: id.into() });
            }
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

    /// Every part of a site that was hit and stands: what is left of it, who
    /// struck it last, and why it does not come down when nothing is.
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

    /// What is set out beside a building or a street, to look at and break.
    pub(super) fn prop_controls(&mut self, ui: &mut Ui, id: &str) {
        self.card_title(ui, self.site_name(id));
        let Some(site) = self.live.cache.loaded_site(id) else {
            return;
        };
        let beside = crate::dressing::host(id).map_or_else(
            || "By the street".into(),
            |host| format!("Beside {}", self.site_name(host)),
        );
        let state = state(site).map_or_else(String::new, |s| format!(" · {s}"));
        ui.colored_label(MUTED, format!("{beside}{state}"));
        self.harm_lines(ui, id);
        let (mut control, mut falling) = (None, Vec::new());
        ui.horizontal(|ui| {
            (control, falling) = break_menu(ui, &self.live.cache, id, site);
            let mended = super::works::repair_menu(ui, id, site);
            control = mended.or(control.take());
            if ui.button("Focus").clicked() {
                control = Some(Control::Focus { id: id.into() });
            }
        });
        control = self.work_rows(ui, Some(id)).or(control);
        self.aim_break(ui, falling);
        if let Some(control) = control {
            self.control(control);
            ui.ctx().request_repaint();
        }
    }

    /// Show on the model what the menu entry under the cursor brings down.
    pub(super) fn aim_break(&mut self, ui: &Ui, falling: Vec<(String, String)>) {
        if self.falling != falling {
            self.falling = falling;
            ui.ctx().request_repaint();
        }
    }

    /// The Wall tool's own choices, above Back and Cancel.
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

    /// Aim the active barrier tool under the cursor. `click` holds whether
    /// the click also keeps the tool.
    pub(super) fn barrier_input(
        &mut self,
        camera: Camera,
        pixel: Option<glam::Vec2>,
        click: Option<bool>,
    ) {
        let gate = matches!(self.live.roads.tool, Some(SiteTool::Gate { .. }));
        // A pinned aim is being checked: only a wall's next click matters.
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

    /// The gate the cursor asks for: the whole metre of the nearest drawn
    /// wall, or the place beside it that a road points at.
    fn gate_under(&self, camera: Camera, at: glam::Vec2) -> Option<(WallEdit, (String, Site))> {
        // Measure on screen against the full height of the wall, so its
        // face, its top and the ground before it all aim at it.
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

    /// Draw the active barrier tool. Returns what it covers on screen.
    pub(super) fn barrier_overlay(
        &self,
        p: &egui::Painter,
        rect: Rect,
        card: Rect,
        camera: Camera,
    ) -> Rect {
        let roads = &self.live.roads;
        let pixel = |at: DVec2, lift: f32| {
            let v = camera.project(glam::vec3(
                at.x as f32,
                self.ground_y(at)? + lift,
                at.y as f32,
            ));
            Some(
                rect.min
                    + egui::vec2(
                        v.x * rect.width() / camera.size[0] as f32,
                        v.y * rect.height() / camera.size[1] as f32,
                    ),
            )
        };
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
        // A clear path is worth showing only right beside the line.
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
        // Keep the words off the cursor and the stretch just drawn.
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

    /// A wall refusal in the player's words. The tool knows which line it
    /// draws, so a line in its own way reads differently from a neighbour.
    fn wall_blocker(&self, edit: &WallEdit, reason: &str) -> String {
        if let (WallEdit::Wall { id, .. }, Some(other)) = (
            edit,
            reason.strip_prefix("sites require 1.5 m of clearance from "),
        ) && line_of(other).0 == id
        {
            return "Doubles back · Go on or turn at the tower".into();
        }
        if reason.contains("wall crosses road")
            && !reason.contains("too wide for a gate")
            && matches!(
                self.live.roads.tool,
                Some(SiteTool::Wall { gates: true, .. })
            )
        {
            return "No gate fits this crossing · Try a straight, square stretch".into();
        }
        self.blocker(reason)
    }

    /// Whether a wall or a gate is being aimed.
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

/// A refusal over someone in the way, by the name on their card.
pub(super) fn person_refusal(reason: &str) -> Option<String> {
    let rest = reason.rsplit(": ").next()?;
    let rest = rest.strip_prefix("wait for ").unwrap_or(rest);
    // A name can hold a space.
    [
        (" to pass", "has to pass first · Try again soon"),
        (" to turn back", "is about to turn back · Try again soon"),
        (" to clear the crossing", "is in the way · Try again soon"),
        (" to clear the gate", "is under it · Try again soon"),
        (
            " stands in the way",
            "stands in the way · Send them on first",
        ),
        (
            " is to stand there",
            "is on the way there · Send them elsewhere first",
        ),
        (" stands there", "waits there · Send them on first"),
        (" lies there", "fell there"),
        (
            " is still on the old route there",
            "is still on the way through · Try again soon",
        ),
    ]
    .iter()
    .find_map(|(what, says)| Some(format!("{} {says}", rest.strip_suffix(what)?)))
}

/// Refusals of the wall rules in the player's words, or None for a rule
/// that is not about walls. `comes` tells of ordered work whether somebody
/// has goods for it in hand, and so cannot be called off yet.
pub(super) fn refusal(
    reason: &str,
    name: &dyn Fn(&str) -> String,
    comes: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let has = |text: &str| reason.contains(text);
    if let Some((id, why)) =
        (reason.strip_prefix("cannot edit ")).and_then(|rest| rest.split_once(": "))
    {
        let edited = name(id);
        // All it can say more is what work it bars.
        let named = |id: &str| match id.starts_with(ORDER) {
            true => name(id),
            false => edited.clone(),
        };
        let why = refusal(why, &named, comes)?;
        return Some(format!("{edited} unchanged · {why}"));
    }
    if has(" is ordered · ") {
        return Some(reason.into());
    }
    if let Some(words) = person_refusal(reason) {
        return Some(words);
    }
    if let Some(id) = reason
        .strip_prefix("the leaves of gate ")
        .and_then(|rest| rest.strip_suffix(" are off their hinges"))
    {
        return Some(format!("{} cannot close · A leaf is down", name(id)));
    }
    for (before, after, says) in [
        (
            "gate ",
            " is already in that position",
            " stands that way already",
        ),
        ("road ", " is already closed", " is closed already"),
        (
            "",
            " takes no more than it needs",
            " takes no more than it needs",
        ),
    ] {
        let id = (reason.strip_prefix(before)).and_then(|rest| rest.strip_suffix(after));
        if let Some(id) = id {
            return Some(name(id) + says);
        }
    }
    if let Some(id) = (reason.strip_prefix("unknown authored road "))
        .or_else(|| reason.strip_prefix("unknown gate "))
    {
        return Some(format!("There is no {id} here"));
    }
    if let Some((_, id)) = reason.split_once(" would block the approach to ") {
        return Some(format!("Blocks the path to the {}", name(id)));
    }
    if let Some((id, _)) = reason
        .strip_prefix("would cut ")
        .and_then(|rest| rest.split_once(" off from its road"))
        .or_else(|| reason.split_once(" needs a road approach;"))
    {
        return Some(format!("Cuts off the {}", name(id)));
    }
    if (has("no road connection from ") || has("no open way from "))
        && let Some(order) = reason.split(' ').find(|word| word.starts_with(ORDER))
    {
        let when = match comes(order) {
            true => "once its goods have come",
            false => "first",
        };
        return Some(format!(
            "Goods come this way for {} · Call it off {when}",
            name(order)
        ));
    }
    let words = if has("too wide for a gate") {
        "Too wide for a gate · Repave the road to 2 m first"
    } else if has("wall crosses road") {
        "Crosses the road · Needs a gate"
    } else if has("gate ") && has(" is on too steep a slope:") {
        "Too steep for a gate · Find a level stretch"
    } else if has("tower ") && has(" is on too steep a slope:") {
        "Too steep for a tower · Set it on flatter ground"
    } else if has(" is on too steep a slope for a ") {
        "Too steep for this wall · Go round the slope"
    } else if has(" would stand on a retaining wall") {
        "On the terrace wall · Move clear"
    } else if has(" would stand on a bridge or stairs") {
        "On a bridge or stairs · Move clear"
    } else if has("needs level ground") {
        "Too near a slope · This wall needs level ground"
    } else if has(" would enter the river") {
        "In the water · Move inland"
    } else if has("wall arms must be cardinal") {
        "Keep 4–82 m from the tower"
    } else if has("of panel or meet the opening flush") {
        "Gate too near a tower, gate or wall end · Leave 2 m of wall"
    } else if has("openings on one arm must be") {
        "Too close to the next gate"
    } else if has("an opening must lie on an arm") {
        "Too close to the tower or wall end"
    } else if has(" already has an opening at ") {
        "There is a gate here already"
    } else if has("is not the tower of a laid line") || has("was edited piece by piece") {
        "This wall has gaps · Remove it and draw it again"
    } else if has(" before taking it down") {
        "Reopen the gate first"
    } else if has("no road connection from ") || has("no open way from ") {
        "A delivery needs this way"
    } else if has("is broken and cannot be laid again") {
        "The wall is broken here · Remove the broken piece first"
    } else if has("is broken and cannot be built anew") {
        "The building is broken · Undo the break or vacate it first"
    } else {
        return None;
    };
    Some(words.into())
}
