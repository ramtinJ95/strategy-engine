//! Draw on the displayed ground plane, then submit the same region actions
//! as the headless client. A draft can outlive a camera jump.
use super::{
    Action, GOLD, INK, MUTED, Rect, Survey, Ui,
    controls::Stage,
    egui,
    map::{Place, Thing},
    placement::plural,
    works::NOT_BUILT,
};
use crate::viewer::hud::{self, APPLY, BACK, CANCEL, ROTATE, TURN, UNDO};
use crate::{
    ClosureAction, PersonId, Role,
    regions::{
        SiteEdit,
        view::{LinkChange, SiteTool},
    },
};

/// Road widths by name, in metres. Lane is the least a cart needs.
const WIDTHS: [(&str, f64); 3] = [("Lane", 1.2), ("Road", 2.), ("High road", 3.)];

/// What the dock's build bar has in hand.
#[derive(Clone, Copy, PartialEq)]
enum Dock {
    None,
    Road,
    Wall,
    Gate,
    Build(Role),
}

impl Survey {
    pub(super) fn pick_road(&self, camera: super::Camera, pixel: glam::DVec2) -> Option<String> {
        let ground = self.live.cache.ground_pick(camera, pixel)?;
        self.road_under(glam::dvec2(ground.x, ground.z))
    }

    /// The road this point is on.
    pub(super) fn road_under(&self, at: glam::DVec2) -> Option<String> {
        self.live
            .roads
            .lines
            .iter()
            .map(|(id, line)| (id, at.distance(crate::routes::closest(at, line))))
            .filter(|(id, d)| *d <= self.live.roads.lines[*id].width() * 0.5)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id.clone())
    }

    pub(super) fn road_name(&self, id: &str) -> String {
        if let Some(kit) = self.exhibit(id) {
            return kit.name.clone();
        }
        if self.live.roads.gates.contains_key(id) {
            return self.barrier_name(id);
        }
        // A road with one crossing goes by its name, as on the map.
        let crossings = self.crossings();
        let crossing = |id: &str| {
            let on = |p: &&Place| matches!(&p.thing, Thing::Road(road) if road == id);
            let mut on = crossings.iter().filter(on);
            on.next().filter(|_| on.next().is_none())
        };
        if let Some(place) = crossing(id) {
            return place.name.clone();
        }
        let roads = &self.live.roads.lines;
        let plain: Vec<_> = roads.keys().filter(|id| crossing(id).is_none()).collect();
        if plain.len() > 1
            && let Some(n) = plain.iter().position(|key| *key == id)
        {
            format!("Road {}", n + 1)
        } else {
            "Road".into()
        }
    }

    /// The widths to choose from: for the road being drawn, or a preview on
    /// a standing one.
    pub(super) fn width_choices(&mut self, ui: &mut Ui, id: Option<&str>) {
        let roads = &self.live.roads;
        let aimed = roads.width_preview.as_ref().map(|p| p.width);
        let now = id.map_or(roads.width, |id| aimed.unwrap_or(roads.lines[id].width()));
        let mut pick = None;
        ui.horizontal(|ui| {
            for (name, width) in WIDTHS {
                if ui
                    .add(egui::Button::selectable(
                        now == width,
                        format!("{name} {width} m"),
                    ))
                    .on_hover_text(match name {
                        "Lane" => "The narrowest a cart can ride",
                        "Road" => "Fits a gate",
                        _ => "Too wide for a gate",
                    })
                    .clicked()
                {
                    pick = Some(width);
                }
            }
        });
        if let Some(width) = pick {
            let result = self.live.aim_width(id.map(str::to_owned), width);
            self.live.error = result.err();
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn road_card(&mut self, ui: &mut Ui, id: &str) {
        self.card_title(ui, self.road_name(id));
        let Some(road) = self.live.roads.lines.get(id) else {
            return;
        };
        if road.foot_only() {
            ui.colored_label(MUTED, "Steps · On foot only, carts go round");
        } else if matches!(road, crate::Road::Native { .. }) {
            let (kind, onto) = match crossing_label(road) {
                Some(kit) => (kit, "banks"),
                None => ("Old road", "land"),
            };
            let text = format!("{kind} · Fitted to the {onto}, keeps its line and width");
            ui.colored_label(MUTED, text);
        } else {
            self.width_choices(ui, Some(id));
            if self.live.roads.width_preview.is_some() {
                let mut apply = false;
                let mut cancel = false;
                ui.horizontal(|ui| {
                    apply = ui.button(APPLY.label("Apply")).clicked();
                    cancel = ui.button(CANCEL.label("Cancel")).clicked();
                });
                if apply {
                    self.live.error = self.live.confirm().err();
                } else if cancel {
                    self.live.clear_feedback();
                }
                return;
            }
            let pinned = self.live.roads.pinned.contains(id);
            let (label, help) = if pinned {
                (
                    "Unpin · may bend",
                    "Let it bend round a building placed on it",
                )
            } else {
                (
                    "Pin · keeps its line",
                    "Buildings can no longer push it aside",
                )
            };
            if ui.button(label).on_hover_text(help).clicked() {
                self.control(super::controls::Control::PinRoad {
                    id: id.into(),
                    pinned: !pinned,
                });
            }
        }
        if let Some(by) = self.closed_by(id) {
            ui.colored_label(MUTED, format!("Told by {by}"));
        }
        let closed = self.live.roads.closed_road.as_deref();
        let reopen = closed == Some(id);
        // The ground of a closed road can still be walked on, water cannot.
        let crosses = (self.live.roads.lines.get(id)).is_some_and(|l| crossing_label(l).is_some());
        let label = match (reopen, crosses) {
            (true, _) => "Reopen road",
            (_, true) => "Close road · carriers detour",
            (_, false) => "Close road · leaves open ground",
        };
        if ui
            .add_enabled(closed.is_none() || reopen, egui::Button::new(label))
            .on_disabled_hover_text("Reopen the closed road first")
            .clicked()
        {
            self.control(super::controls::Control::CloseRoad {
                id: id.into(),
                action: if reopen {
                    ClosureAction::Open
                } else {
                    ClosureAction::Close
                },
            });
        }
    }

    pub(super) fn build_bar(&mut self, ui: &mut Ui) {
        let current = match &self.live.roads.tool {
            _ if self.live.roads.draft.is_some() => Dock::Road,
            Some(SiteTool::Wall { .. }) => Dock::Wall,
            Some(SiteTool::Gate { .. }) => Dock::Gate,
            Some(SiteTool::Place { role, .. }) => Dock::Build(*role),
            Some(SiteTool::Move { .. }) | None => Dock::None,
        };
        let as_work = self.live.roads.as_work;
        for (work, name, help) in [
            (
                false,
                "At once",
                "What you place stands at once and costs nothing",
            ),
            (
                true,
                "As work",
                "What you place waits for goods and somebody to build it",
            ),
        ] {
            let button = egui::Button::new(name)
                .selected(as_work == work)
                .min_size(egui::vec2(64., 40.));
            if ui.add(button).on_hover_text(help).clicked() {
                self.control(super::controls::Control::BuildAs { work });
            }
        }
        ui.separator();
        let mut pick = None;
        if ui
            .add_sized(
                [92., 40.],
                egui::Button::new("Draw road").selected(current == Dock::Road),
            )
            .on_hover_text(format!(
                "Click to add points · Double-click or {} to finish",
                APPLY.name()
            ))
            .clicked()
        {
            pick = Some(Dock::Road);
        }
        for (tool, name, help) in [
            (
                Dock::Wall,
                "Wall",
                "Click an end, the tower and the other end",
            ),
            (Dock::Gate, "Gate", "Click a wall to fit a gate"),
        ] {
            if ui
                .add(
                    egui::Button::new(name)
                        .selected(current == tool)
                        .min_size(egui::vec2(52., 40.)),
                )
                .on_hover_text(format!("{help} · {} repeats", hud::REPEAT.0))
                .clicked()
            {
                pick = Some(tool);
            }
        }
        let active = |role| current == Dock::Build(role);
        let mut building = |ui: &mut Ui, role: Role| {
            if ui
                .add(
                    egui::Button::new(&role.entry().name)
                        .selected(active(role))
                        .min_size(egui::vec2(64., 40.)),
                )
                .on_hover_text(format!(
                    "{}\nClick to build · {} rotates · {} repeats",
                    role.entry().purpose,
                    ROTATE.name(),
                    hud::REPEAT.0
                ))
                .clicked()
            {
                pick = Some(Dock::Build(role));
                ui.close_kind(egui::UiKind::Menu);
            }
        };
        // At most seven choices: a use with several buildings opens a menu, one
        // with a single building is its own button.
        let mut groups: Vec<&str> = Vec::new();
        for role in Role::all() {
            let group = role.entry().group.as_str();
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
        for name in groups {
            let roles: Vec<_> = Role::all().filter(|r| r.entry().group == name).collect();
            if let [role] = roles[..] {
                building(ui, role);
                continue;
            }
            let button = egui::Button::new(name)
                .selected(roles.iter().copied().any(active))
                .min_size(egui::vec2(72., 40.));
            egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                for role in roles {
                    building(ui, role);
                }
            });
        }
        if let Some(tool) = pick {
            let active = tool == current;
            self.control(super::controls::Control::Drawer { panel: None });
            self.cancel_site();
            self.live.roads.draft = None;
            if active {
                return;
            }
            if let Some(why) = self.live.locked {
                self.live.error = Some(why.into());
                return;
            }
            self.live.roads.tool = Some(match tool {
                Dock::Road => {
                    self.live.roads.draft = Some(Vec::new());
                    return;
                }
                Dock::Wall => SiteTool::Wall {
                    points: Vec::new(),
                    kit: crate::barrier::default_kit(),
                    gates: true,
                    repeat: false,
                },
                Dock::Gate => SiteTool::Gate { repeat: false },
                Dock::Build(role) => SiteTool::Place {
                    id: self.live.new_site_id(),
                    role,
                    square: true,
                    repeat: false,
                },
                Dock::None => return,
            });
        }
    }

    /// What carries the road being drawn where it meets water.
    pub(super) fn crossing_choices(&mut self, ui: &mut Ui) {
        if self.live.roads.draft.is_none() || self.live.cache.land.is_none() {
            return;
        }
        let kits = crate::DeckPlan::over_water(true);
        let choices = std::iter::once((None, "Best fit"))
            .chain((kits.iter()).map(|kit| (Some(*kit), crate::DeckPlan::label(kit))));
        ui.horizontal(|ui| {
            ui.label("Over water");
            for (kit, label) in choices {
                let chosen = &mut self.live.roads.crossing.kit;
                if ui
                    .add(egui::Button::new(label).selected(chosen.as_deref() == kit))
                    .clicked()
                {
                    *chosen = kit.map(str::to_owned);
                }
            }
        });
    }

    /// Take back the last point of the road or wall being drawn, or a wall
    /// click still being checked. False when there is none: only undo may
    /// go on to the layout.
    pub(super) fn point_back(&mut self) -> bool {
        let roads = &mut self.live.roads;
        let back = match (&mut roads.draft, &mut roads.tool) {
            (Some(points), _) => {
                points.pop();
                true
            }
            (_, Some(SiteTool::Wall { points, .. })) => points.pop().is_some() || roads.confirming,
            _ => false,
        };
        if back {
            self.live.clear_feedback();
        }
        back
    }

    /// Undo edits the stroke until it is finished. In the scene, it always
    /// means the most recent accepted layout change.
    pub(super) fn undo_action(&mut self) {
        if self.point_back() {
            return;
        }
        self.refitting = false;
        self.live.roads.tool = None;
        self.live.error = self.live.after_preview(Action::UndoLayout {}).err();
    }

    pub(super) fn outcome_toast(&mut self, ui: &Ui, rect: Rect) {
        let roads = &self.live.roads;
        // An order is called off, not undone.
        let mut offer_undo = roads.undo_depth > 0 && roads.last_order.is_none();
        let note = if let Some(error) = &self.live.error {
            offer_undo = false;
            self.blocker(error)
        } else if let Some(note) = &self.live.note {
            offer_undo = false;
            note.clone()
        } else if roads.undone.is_some() {
            format!("Undone · {}", roads.undone_edit.unwrap_or("Last change"))
        } else if let Some(fit) = &roads.last_refit {
            format!(
                "{} changed · Door {}{}",
                self.site_name(&fit.id),
                crate::viewer::controls::bearing(fit.door, fit.turn),
                still(&fit.dry)
            )
        } else if let Some(change) = &roads.last_link {
            match change {
                LinkChange::Width { id, width } => {
                    format!("{} is now {width} m wide", self.road_name(id))
                }
                LinkChange::Pinned { id, pinned: true } => {
                    format!("{} pinned · Keeps its line", self.road_name(id))
                }
                LinkChange::Pinned { id, .. } => {
                    format!("{} unpinned · May bend", self.road_name(id))
                }
                LinkChange::Connected {
                    id,
                    connected: true,
                    reaches: n,
                } => format!(
                    "{} connected · Reaches {n} building{}",
                    self.site_name(id),
                    plural(*n)
                ),
                LinkChange::Connected { id, .. } => {
                    format!("{} disconnected · Building kept", self.site_name(id))
                }
            }
        } else if let Some(at) = &roads.last_place {
            format!("{} built{}", at.role.entry().name, still(&at.dry))
        } else if let Some(site) = &roads.last_move {
            format!("{} moved{}", self.site_name(&site.id), still(&site.dry))
        } else if let Some(reply) = &roads.last_edit {
            let name = self.road_name(&reply.id);
            if let Some(no) = reply.stranded.first() {
                offer_undo = false;
                format!("{name} unchanged · {}", self.blocker(&no.error))
            } else {
                let moved: usize = reply.rerouted.iter().map(|g| g.ids.len()).sum();
                let carried = roads.lines.get(&reply.id).and_then(crossing_label);
                let state = if let Some(kit) = carried.filter(|_| roads.added) {
                    &format!("built over a {}", kit.to_lowercase())
                } else if roads.added {
                    "built"
                } else if reply.closed {
                    "closed"
                } else {
                    "reopened"
                };
                if moved > 0 {
                    format!("{name} {state} · {moved} rerouted")
                } else {
                    format!("{name} {state}")
                }
            }
        } else if let Some(note) = self.wall_outcome() {
            note
        } else if let Some(at) = (roads.vacancy.as_ref()).filter(|_| self.live.last_vacated) {
            let board = (self.live.cache.delivery()).and_then(|t| t.supply.as_deref());
            let mut orders = board.iter().flat_map(|b| &b.requests);
            if orders.any(|r| r.closed && r.demand.to == at.id) {
                "Building vacated · Its goods, needs and orders went with it".into()
            } else {
                "Building vacated · Plot kept".into()
            }
        } else {
            return self.delivery_notice(ui, rect);
        };
        // One actionable notice, always for the top of the undo stack. Use
        // display time, not simulation ticks: Pause must not pin it forever.
        let now = ui.input(|i| i.time);
        let start = *self.live.roads.toast_start.get_or_insert(now);
        let left = 6. - (now - start);
        if left <= 0. {
            return self.delivery_notice(ui, rect);
        }
        let mut undo = false;
        let id = egui::Id::unique("layout outcome");
        let area = super::hud::notice(ui, id, rect, &self.hud.panels);
        let shown = area.show(ui.ctx(), |ui| {
            hud::style(ui);
            ui.set_opacity((left * 3.).min(1.) as f32);
            egui::Frame::NONE
                .fill(INK)
                .corner_radius(6)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_max_width(if offer_undo { 254. } else { 360. });
                        ui.add(
                            egui::Label::new(egui::RichText::new(note).color(egui::Color32::WHITE))
                                .wrap(),
                        );
                        if offer_undo {
                            let button = ui
                                .add_enabled(
                                    !self.busy() && !self.live.committing(),
                                    egui::Button::new("Undo")
                                        .shortcut_text(UNDO.name())
                                        .min_size(egui::vec2(98., 32.)),
                                )
                                .on_hover_text(UNDO.label("Undo the last layout change"));
                            // Keep the action name stable across platform-specific shortcut legends.
                            button.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::Role::Button,
                                    button.enabled(),
                                    "Undo",
                                )
                            });
                            undo = button.clicked();
                        }
                    });
                });
        });
        self.hud.panels.push(shown.response.rect);
        if undo {
            self.undo_action();
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64((left - 0.35).max(0.)));
    }

    pub(in crate::viewer) fn blocker(&self, reason: &str) -> String {
        if let Some(why) = reason.strip_prefix("cannot undo: ") {
            return format!("Not undone · {}", self.blocker(why));
        }
        if reason.contains(crate::traffic::group::CANNOT) {
            return self.group_blocker(reason);
        }
        let edit = (reason.strip_prefix("cannot edit ")).and_then(|rest| rest.split_once(": "));
        let new = |id| {
            self.live.cache.loaded_site(id).is_none() && !self.live.roads.lines.contains_key(id)
        };
        if let Some((_, why)) = edit.filter(|e| new(e.0)) {
            return format!("{NOT_BUILT} · {}", self.blocker(why));
        }
        let reason = self.with_names(reason);
        let reason = reason.as_str();
        let named = (reason.strip_prefix("road ")).and_then(|r| r.split_once(": "));
        let reason = named.map_or(reason, |(_, why)| why);
        let name = |id: &str| match id {
            // Walls, gates and people have their names by now.
            _ if id.contains(' ') => id.into(),
            // Or lie where nothing is loaded.
            _ if crate::wall::line_of(id).1.is_some() => self.barrier_name(id),
            _ if self.live.roads.lines.contains_key(id) => self.road_name(id),
            _ => self.site_name(id),
        };
        if let Some(words) = super::barriers::refusal(reason, &name) {
            return words;
        }
        if let Some(id) = reason.strip_prefix("road would cross site ") {
            return format!("Road overlaps the {}", self.site_name(id));
        }
        if let Some(id) = reason
            .strip_prefix("new approach would disconnect ")
            .and_then(|s| s.strip_suffix(" from its road"))
        {
            return format!("Would cut off the {}", self.site_name(id));
        }
        if let Some((what, id)) = reason.split_once(crate::regions::SHUT_BY) {
            return format!("{what}{} is in the way", name(id));
        }
        if let Some(id) = reason.strip_prefix("sites require 1.5 m of clearance from ") {
            return format!("Too close to {} · 1.5\u{a0}m gap", self.site_name(id));
        }
        if let Some(id) = reason.strip_prefix("building would block the approach to ") {
            return format!("Blocks the path to the {}", self.site_name(id));
        }
        for (prefix, words) in [
            ("building would cover the end of road ", "Covers the end of"),
            (
                "building would cover a junction of road ",
                "Covers a junction of",
            ),
            ("no way round the building for road ", "No room to bend"),
        ] {
            if let Some(id) = reason.strip_prefix(prefix) {
                return format!("{words} {}", self.road_name(id));
            }
        }
        if let Some((from, to)) = reason
            .strip_prefix("no road connection from ")
            .or_else(|| reason.strip_prefix("no open way from "))
            .and_then(|route| route.split_once(" to "))
        {
            return format!(
                "No way from the {} to the {}",
                self.site_name(from),
                self.site_name(to)
            );
        }
        match reason {
            _ if reason.starts_with("gate ") && reason.ends_with("up to 2 m wide") => {
                "Too wide for the gate · 2\u{a0}m at most"
            }
            _ if reason.ends_with("out of its gate") => "The road must stay in its gate",
            _ if reason.ends_with("is still part of the current trial") => {
                "Still assigned to a delivery"
            }
            _ if named.is_some() && reason.contains("too steep") => "Too steep for a road",
            _ if reason.contains("would not meet the bank before the road turns") => {
                "Bridge needs a longer run · Click farther from the water"
            }
            _ if reason.contains("deck would stand in the deck of road") => {
                "A bridge stands here · Join its road past either end"
            }
            _ if reason.contains("deck would span") || reason.contains("wider than its kit's") => {
                "Too wide to bridge here"
            }
            _ if reason.contains("too much of the river with its piers") => {
                "Piers would block the river · Try timber"
            }
            _ if reason.contains("too narrow a stream for an arch") => {
                "Too narrow for an arch · Try timber"
            }
            _ if reason.contains("seat would rest on") => "Bank too steep for a bridge",
            _ if reason.contains("has no water to cross") => "Too close to the water",
            _ if reason.contains("walking footprint meets a deck") => {
                "Meets the bridge off its ends"
            }
            _ if reason.contains("cart road exceeds 10% grade") => "Too steep for carts",
            "door steps overlap the road" => "Steps on the road · Move back",
            _ if reason.contains("the race of site") => "Too close to the millrace",
            "site too steep for a level foundation" => "Too steep · Find gentler ground",
            "door needs too many steps" => {
                return format!("Too steep at the door · Try {} to turn it", ROTATE.name());
            }
            "path would cross water" | "walking footprint crosses water; no bridge or ford" => {
                "Path crosses water · Move inland"
            }
            "path to the road is too steep"
            | "native road too steep for full-width foot clearance" => {
                return format!("Path too steep · Try {} to turn the door", ROTATE.name());
            }
            _ if reason.starts_with("tree would intersect")
                || reason.ends_with("would intersect a tree") =>
            {
                "Too close to a tree"
            }
            "road would enter an ungraded relief band" => "Too steep for a road",
            "road would intersect a site or its setback" => "Road too close to a building or tree",
            "road would cross water" => "Road crosses water",
            "a road can cross a wall only straight through a gate" => {
                "Go straight through the gate"
            }
            "road segments must be at least 0.01 m long" => "Move farther from the last point",
            "a streamed road needs 2..32 points" => {
                return format!("Road full · Finish with {}", APPLY.name());
            }
            "at most 16 streamed roads" => "No more roads fit in the valley",
            "at most 16 streamed buildings" => "Town full · Vacate a building first",
            _ if reason.starts_with("at most 16 streamed buildings,") => {
                "Town full with what is ordered · Call a building off or vacate one first"
            }
            "site footprint would enter the river" => "In the water · Move inland",
            "building would stand on a retaining wall" => "On the terrace wall · Move clear",
            "the path to the road would cross a retaining wall" => {
                return format!("Door path meets a wall · Try {}", ROTATE.name());
            }
            "no road approach for this building" => {
                return format!(
                    "No path to the road · Try {} to turn the door",
                    ROTATE.name()
                );
            }
            "building needs a nearby road" => "Too far from a road",
            "point outside baked terrain" => "Outside the valley",
            _ if reason.starts_with("site would overlap a road") => "Too close to the road",
            _ if reason.starts_with("loaded approach") => "Not enough space for a delivery",
            _ => return self.with_sites(reason),
        }
        .to_owned()
    }

    /// Returns what the player is working on, on screen: the building being
    /// placed or moved, or the selected one.
    /// Returns what the player is working on and the caption for what is
    /// under the pointer, which goes over everything in the scene.
    pub(super) fn road_overlay(
        &self,
        p: &egui::Painter,
        rect: Rect,
        card: Rect,
    ) -> (Rect, Option<(Rect, String, egui::Color32)>) {
        let mut hint = None;
        let roads = &self.live.roads;
        let delivery = self.live.cache.delivery();
        let mut anchor = None;
        let mut subject = Rect::NOTHING;
        let send = (self.sending().map(|id| self.carrier_name(id)))
            .or_else(|| (self.group.sending).then(|| self.chosen_called()))
            .map(|who| {
                if self.striking {
                    format!("Click what {who} is to strike")
                } else {
                    format!("Click to send {who} here")
                }
            });
        if let Some(camera) = self.displayed {
            if let Some(preview) = &roads.preview
                && let Some(site) = &preview.plan
                && let Some((_, Some(y))) = self.live.cache.ground_line(&[site.center], 0.).pop()
            {
                let bounds =
                    super::preview::ghost(p, rect, camera, preview, roads.checking, y as f32);
                if let Some(goods) = &preview.goods {
                    super::works::ahead(p, rect, camera, goods, super::preview::CLEAR);
                }
                subject = bounds;
                if bounds.intersects(rect) {
                    anchor = Some(bounds);
                }
            } else if self.barrier_tool() {
                return (self.barrier_overlay(p, rect, card, camera), None);
            } else if roads.draft.is_none() && roads.tool.is_none() {
                if let Some(id) = self
                    .selected
                    .as_ref()
                    .filter(|id| Some(*id) != self.hovered.as_ref())
                    && let Some(model) = self.live.cache.visible_model(id)
                {
                    subject = super::preview::outline(
                        p,
                        rect,
                        camera,
                        model,
                        self.cutaway.as_ref() == Some(id),
                        true,
                    );
                    for falls in self.falling.chunk_by(|a, b| a.0 == b.0) {
                        let of = &falls[0].0;
                        if let Some(model) = self.live.cache.visible_model(of) {
                            let parts = falls.iter().map(|(_, part)| part.as_str());
                            let parts: Vec<_> = parts.collect();
                            super::preview::falling(p, rect, camera, model, &parts);
                        }
                    }
                }
                if let Some(id) = &self.hovered
                    && let Some(model) = self.live.cache.visible_model(id)
                {
                    let bounds = super::preview::outline(
                        p,
                        rect,
                        camera,
                        model,
                        self.cutaway.as_ref() == Some(id),
                        self.selected.as_ref() == Some(id),
                    );
                    if self.selected.as_ref() == Some(id) {
                        subject = bounds;
                    }
                    let name = self.site_name(id);
                    let state = (self.live.cache.loaded_site(id)).and_then(super::barriers::state);
                    let status = if let Some(send) = &send {
                        send
                    } else if self.live.locked.is_some() {
                        "Click for details"
                    } else if let Some(state) = state {
                        &format!("{state} · Click for options")
                    } else if self.is_barrier(id) || self.is_prop(id) {
                        "Click for options"
                    } else if self.can_move(id) {
                        "Drag to move"
                    } else {
                        "Cannot move yet"
                    };
                    let board = delivery.and_then(|t| t.supply.as_ref());
                    let doing = delivery.and_then(|t| {
                        let job = super::super::playback::station_at(id, t)?;
                        let who = |id: &PersonId| self.person_name(id);
                        let mut says = super::super::playback::activity(job, board?, t, who);
                        says[..1].make_ascii_uppercase();
                        Some(says)
                    });
                    let short = (self.short_of(id)).map(|good| format!("Needs {good}"));
                    let short = short.filter(|says| doing.as_ref() != Some(says));
                    let doing: String = (doing.into_iter().chain(short))
                        .map(|says| says + " · ")
                        .collect();
                    let stock: String = board
                        .into_iter()
                        .flat_map(|board| &board.stock)
                        .filter(|bin| &bin.site == id)
                        .map(|bin| format!("  ·  {} {}", bin.units, bin.good))
                        .collect();
                    let text = format!("{name}{stock}\n{doing}{status}");
                    hint = Some((bounds, text, egui::Color32::WHITE));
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
                    let crosses = |id| roads.lines.get(id).and_then(crossing_label).is_some();
                    let state = match roads.closed_road.as_ref() == Some(id) {
                        true if crosses(id) => "Closed",
                        true => "Closed · Walked as open ground",
                        false => "Open",
                    };
                    let at = Rect::from_center_size(pos, egui::Vec2::ZERO);
                    let name = self.road_name(id);
                    let text = match &send {
                        Some(send) => format!("{name}\n{send}"),
                        None => format!("{name} · {state}"),
                    };
                    hint = Some((at, text, egui::Color32::WHITE));
                }
                if let Some(id) = self.hovered_carrier
                    && let Some(pos) = p.ctx().pointer_hover_pos()
                {
                    let at = Rect::from_center_size(pos, egui::Vec2::ZERO);
                    let name = self.carrier_name(id);
                    let text = format!("{name}\n{}", super::groups::PICK);
                    hint = Some((at, text, egui::Color32::WHITE));
                }
            }
            // A road as wide as it is paved, seen from this camera.
            let paved = |width: f64| width as f32 * rect.width() / camera.span;
            if let Some(aim) = &roads.width_preview
                && let Some(line) = roads.lines.get(&aim.id)
            {
                let color = if aim.refusal.is_some() {
                    super::preview::BLOCKED
                } else if roads.checking {
                    GOLD
                } else {
                    super::preview::CLEAR
                };
                let profile = on_ground(line);
                stroke(
                    &profile,
                    egui::Stroke::new(paved(aim.width), color.gamma_multiply(0.55)),
                );
                stroke(&profile, egui::Stroke::new(2., color));
                let text = if let Some(no) = &aim.refusal {
                    self.blocker(no)
                } else if roads.checking {
                    "Checking road…".into()
                } else {
                    let now = line.width();
                    format!(
                        "From {now} to {} m wide · {} to pave",
                        aim.width,
                        APPLY.name()
                    )
                };
                // Beside the shown part of the road, never off screen.
                let shown = profile.iter().filter_map(|&v| at(v));
                let near = shown.filter(|p| rect.contains(*p)).min_by(|a, b| {
                    let d = |p: &egui::Pos2| p.distance_sq(rect.center());
                    d(a).total_cmp(&d(b))
                });
                if let Some(center) = near {
                    let bounds =
                        Rect::from_center_size(center, egui::Vec2::splat(paved(aim.width)));
                    let text = format!("{text}\n{} cancel", CANCEL.name());
                    super::preview::caption(p, rect, card, bounds, text, color);
                }
            }
            let profile = |way: &[glam::DVec3]| -> Vec<_> {
                let raised = |p: &glam::DVec3| (glam::dvec2(p.x, p.z), Some(p.y + 0.1));
                way.iter().map(raised).collect()
            };
            // The rest of the way of whoever is picked.
            if roads.send_preview.is_none()
                && let Some(id) = self.carrier()
                && let Some(t) = self.live.cache.delivery()
                && !t.no_way_there(id)
            {
                let line = match t.crew_ahead(id) {
                    Some(ahead) if ahead.stopped => Vec::new(),
                    Some(ahead) => profile(&ahead.line),
                    None => profile(&t.line_ahead(id)),
                };
                let color = super::preview::CLEAR.gamma_multiply(0.6);
                stroke(&line, egui::Stroke::new(3., color));
            }
            if let Some(aim) = &roads.send_preview {
                let refused = aim.way.refusal.is_some();
                let color = match (refused, aim.found) {
                    (true, _) => super::preview::BLOCKED,
                    (_, false) => GOLD,
                    _ => super::preview::CLEAR,
                };
                // The way as it lies on the ground, then where it ends.
                let line = profile(&aim.way.points);
                if !refused {
                    stroke(&line, egui::Stroke::new(7., INK));
                    stroke(&line, egui::Stroke::new(4., color));
                }
                let there = match &aim.way.to {
                    crate::traffic::walk::Place::Ground(p) => {
                        self.live.cache.ground_line(&[(*p).into()], 0.).pop()
                    }
                    crate::traffic::walk::Place::Site(id) => (self.live.cache.loaded_site(id))
                        .and_then(|s| self.live.cache.ground_line(&[s.center], 0.).pop()),
                };
                let end = line.last().copied().filter(|_| !refused && aim.found);
                if let Some(center) = end.or(there).and_then(&at) {
                    if refused {
                        super::preview::cross(p, center);
                    } else {
                        p.circle_stroke(center, 9., egui::Stroke::new(6., INK));
                        p.circle_stroke(center, 9., egui::Stroke::new(3., color));
                    }
                    let bounds = Rect::from_center_size(center, egui::Vec2::splat(24.));
                    // In place of the card of what is under the pointer.
                    hint = Some((bounds, self.send_text(aim), color));
                }
            }
            if let Some(aim) = self.group_overlay(p, camera, &pixel, &stroke) {
                // The card keeps off the places the click is about.
                if aim.0.intersects(rect) {
                    subject = aim.0;
                }
                hint = Some(aim);
            }
            if let Some(aim) = &roads.put_preview {
                let refused = aim.landing.refusal.is_some();
                let color = match (refused, aim.found) {
                    (true, _) => super::preview::BLOCKED,
                    (_, false) => GOLD,
                    _ => super::preview::CLEAR,
                };
                let spot = aim.landing.spot.unwrap_or(aim.landing.at);
                let there = self.live.cache.ground_line(&[spot.into()], 0.).pop();
                if let Some(center) = there.and_then(&at) {
                    if refused {
                        super::preview::cross(p, center);
                    } else {
                        p.circle_stroke(center, 9., egui::Stroke::new(6., INK));
                        p.circle_stroke(center, 9., egui::Stroke::new(3., color));
                    }
                    let bounds = Rect::from_center_size(center, egui::Vec2::splat(24.));
                    let text = format!("{}\n{} cancel", self.put_text(aim), CANCEL.name());
                    hint = Some((bounds, text, color));
                }
            }
            if let Some(preview) = &roads.preview {
                for line in preview.bent.values() {
                    let profile = on_ground(line);
                    stroke(&profile, egui::Stroke::new(5., INK));
                    stroke(&profile, egui::Stroke::new(3., super::preview::CLEAR));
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
                if let Some(aim) = &roads.road_preview {
                    let end = glam::DVec2::from(*aim.points.last().expect("road aim"));
                    let blocked = aim.refusal.is_some();
                    let color = if blocked {
                        super::preview::BLOCKED
                    } else if roads.checking {
                        GOLD
                    } else {
                        super::preview::CLEAR
                    };
                    let origin = line.last().and_then(|&start| {
                        let profile = on_ground(&[start, end]);
                        let width = paved(match aim.crossing {
                            Some(_) => crate::routes::CART_WIDTH,
                            None => roads.width,
                        });
                        stroke(&profile, egui::Stroke::new(width, INK.gamma_multiply(0.5)));
                        stroke(&profile, egui::Stroke::new(6., INK));
                        stroke(&profile, egui::Stroke::new(3., color));
                        profile.first().copied().and_then(at)
                    });
                    // The crossing's own top, over the bed it clears.
                    for deck in aim.crossing.iter().flat_map(|c| &c.decks) {
                        let line: Vec<_> = deck.iter().map(|&v| pixel(v)).collect();
                        p.add(egui::Shape::line(line.clone(), egui::Stroke::new(9., INK)));
                        p.add(egui::Shape::line(line, egui::Stroke::new(5., color)));
                    }
                    if let Some(center) = on_ground(&[end]).pop().and_then(at) {
                        if blocked {
                            super::preview::cross(p, center);
                        } else {
                            p.circle_filled(center, 7., INK);
                            p.circle_stroke(center, 5., egui::Stroke::new(2., color));
                        }
                        // Keep the hint off the last stretch, even for
                        // a short stroke whose start is near the cursor.
                        let mut bounds = Rect::from_center_size(center, egui::Vec2::ZERO);
                        if let Some(origin) = origin {
                            let delta = origin - center;
                            bounds
                                .extend_with(center + delta.normalized() * delta.length().min(80.));
                        }
                        let text = if let Some(no) = &aim.refusal {
                            self.blocker(no)
                        } else if roads.checking {
                            "Checking road…".into()
                        } else if line.is_empty() {
                            "Click to start road".into()
                        } else {
                            "Click to add · Double-click to finish".into()
                        };
                        let text = match &aim.crossing {
                            Some(c) => {
                                let kit = crate::DeckPlan::label(&c.kit);
                                // The cart road's width, not the chosen one.
                                let width = crate::routes::CART_WIDTH;
                                let length = length(&c.decks);
                                format!("{kit} · {length:.0}\u{a0}m · {width}\u{a0}m wide\n{text}")
                            }
                            None => text,
                        };
                        super::preview::caption(
                            p,
                            rect,
                            card,
                            bounds,
                            format!(
                                "{text}\n{} finish · {} undo · {} cancel",
                                APPLY.name(),
                                BACK.name(),
                                CANCEL.name()
                            ),
                            color,
                        );
                    }
                }

                for &point in &line {
                    let Some(center) = on_ground(&[point]).pop().and_then(at) else {
                        continue;
                    };
                    p.circle_filled(center, 6., INK);
                    p.circle_filled(center, 4., GOLD);
                }
            }
        }
        let note = if let Some(preview) = &roads.preview {
            if roads.checking {
                "Checking access…".into()
            } else if let Some(reason) = &preview.refusal {
                self.blocker(reason)
            } else {
                let site = preview.plan.as_ref().expect("fitted preview");
                let role = site.role().entry();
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
                let removed = preview.bent.keys().fold(removed, |text, id| {
                    format!("{text}  ·  {} bends round it", self.road_name(id))
                });
                let changed = match &preview.edit {
                    SiteEdit::ConnectSite { id, connected } => Some(format!(
                        "{} {}\n{}",
                        if *connected { "Connect" } else { "Disconnect" },
                        self.site_name(id),
                        match preview.reaches {
                            _ if !connected => {
                                format!("Path goes · Carriers cannot come{}", self.loses(id))
                            }
                            n => format!("Path to the road · Reaches {n} building{}", plural(n)),
                        }
                    )),
                    SiteEdit::RefitSite(fit) if fit.role.is_some() => {
                        let was = self.live.role(&fit.id);
                        was.filter(|was| *was != site.role()).map(|was| {
                            let was = &was.entry().name;
                            let loses = self.loses(&fit.id);
                            format!("{was} becomes {}\n{}{loses}", role.name, role.purpose)
                        })
                    }
                    _ => None,
                };
                let hint = match roads.tool {
                    Some(SiteTool::Place { .. }) => "Click to place",
                    Some(SiteTool::Move { .. }) if p.ctx().input(|i| i.pointer.primary_down()) => {
                        "Release to move"
                    }
                    Some(SiteTool::Move { .. }) => "Click to move",
                    _ if changed.is_some() => &format!("Click or {} to apply", APPLY.name()),
                    _ => &format!("Click or {} to refit", APPLY.name()),
                };
                if let Some(changed) = changed {
                    format!("{changed}{projection}{removed}\n{hint}")
                } else {
                    format!(
                        "{hint}  ·  Door {}\n{}  ·  {} × {} m{projection}{removed}",
                        crate::viewer::controls::bearing(site.door.expect("a building"), site.turn),
                        role.name,
                        site.body().size.x,
                        site.body().size.y
                    )
                }
            }
        } else if let Some(error) = self.valley.as_ref().and_then(|v| v.error.as_ref()) {
            error.clone()
        } else {
            return (subject, hint);
        };
        if let Some(anchor) = anchor {
            let color = if roads.preview.as_ref().is_some_and(|p| p.refusal.is_some()) {
                egui::Color32::from_rgb(255, 154, 131)
            } else {
                GOLD
            };
            let repeat = if matches!(roads.tool, Some(SiteTool::Place { .. })) {
                &format!(" · {} repeat", hud::REPEAT.0)
            } else {
                ""
            };
            let turns = !matches!(
                roads.preview.as_ref().map(|p| &p.edit),
                Some(SiteEdit::ConnectSite { .. })
            );
            let keys = format!(
                "{}{} cancel",
                if turns {
                    format!(
                        "{} rotate · {} {}°{repeat} · ",
                        ROTATE.name(),
                        TURN.name(),
                        super::placement::STEP
                    )
                } else {
                    String::new()
                },
                CANCEL.name()
            );
            super::preview::caption(p, rect, card, anchor, format!("{note}\n{keys}"), color);
        }
        (subject, hint)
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

/// The kit that carries a road, as the player reads it.
fn crossing_label(road: &crate::Road) -> Option<&str> {
    match road {
        crate::Road::Native {
            deck: Some(plan), ..
        } => Some(crate::DeckPlan::label(&plan.kit)),
        _ => None,
    }
}

/// The longest deck of a crossing.
fn length(decks: &[Vec<glam::DVec3>]) -> f64 {
    let ends = decks.iter().filter_map(|d| Some((d.first()?, d.last()?)));
    ends.map(|(a, b)| a.distance(*b)).fold(0., f64::max)
}

/// A wheel's reason to stand still, appended to a site edit's line.
fn still(dry: &Option<String>) -> &'static str {
    if dry.is_some() {
        "\nWheel idle · No water here"
    } else {
        ""
    }
}
