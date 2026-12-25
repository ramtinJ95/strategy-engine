//! Several people chosen for one order: the box that chooses them, what the
//! order would do before the click, the marks over whoever follows one, and
//! the list of who left which work.
use super::{
    Camera, GOLD, INK, MUTED, Rect, Survey, Ui,
    carriers::capital,
    controls::{Control, Stage},
    egui,
    preview::{BLOCKED, CLEAR},
};
use crate::{
    Kind, PersonId,
    harm::Target,
    kit::villagers::Shows,
    regions::Doing,
    traffic::{
        BODY, Traffic,
        group::{CANNOT, GroupOrder, Mustered, NEXT_REASON, Parted, Refused, Waits},
        strike::{Closing, Wait},
        walk::Place,
    },
    viewer::hud::{self, REPEAT},
};
use egui::{Color32, Painter, Pos2, Stroke};
use glam::{DVec2, DVec3, Vec3Swizzles};
use std::collections::{BTreeMap, BTreeSet};

/// What a click on somebody does.
pub(super) const PICK: &str = "Click for details · Shift-click for a group";
/// How many a line names before it only counts them.
const NAMED: usize = 3;

/// The people the player chose, which is view state: the engine only hears
/// of them with an order.
#[derive(Default)]
pub(super) struct Choice {
    /// Never beside a picked person, site or road.
    pub chosen: Vec<PersonId>,
    /// Whether the next click on the map sends them there.
    pub sending: bool,
    dragged: Option<Dragged>,
    /// Who could not follow the order that was aimed or given last. It stays
    /// while people are taken out of the choice, until the next order.
    refused: Vec<Refused>,
    /// The news of people leaving their group that the player has read.
    read: Vec<Parted>,
    /// The same of who left which work.
    pub left: Vec<super::jobs::LeftWork>,
}

/// A line over the ground, with its height where the land is loaded.
type Profile = [(DVec2, Option<f64>)];

/// A box on screen that chooses who is in it.
struct Dragged {
    from: Pos2,
    to: Pos2,
    /// To those chosen already.
    adds: bool,
}

impl Choice {
    pub fn start_box(&mut self, from: Pos2, adds: bool) {
        let to = from;
        self.dragged = Some(Dragged { from, to, adds });
    }

    pub fn drop_box(&mut self) -> bool {
        self.dragged.take().is_some()
    }

    pub fn drop_tool(&mut self) -> bool {
        self.refused.clear();
        std::mem::take(&mut self.sending)
    }
}

pub(super) fn title(group: u16) -> String {
    format!("Group {group}")
}

fn people(n: usize) -> String {
    match n {
        1 => "1 person".into(),
        n => format!("{n} people"),
    }
}

/// One person is a pick, with their own card.
fn choice(mut people: Vec<PersonId>) -> Control {
    match people.len() {
        1 => Control::SelectCarrier {
            id: people.remove(0),
        },
        _ => Control::ChoosePeople { people },
    }
}

/// Who cannot follow an order, from the engine's text of its refusal.
fn refusals(text: &str) -> Vec<Refused> {
    let mut refused: Vec<Refused> = Vec::new();
    for part in text.split(NEXT_REASON) {
        match (part.split_once(CANNOT), refused.last_mut()) {
            (Some((who, why)), _) => {
                let who = who.split(", ").filter_map(|id| id.parse().ok());
                refused.extend(who.map(|resident| Refused {
                    resident,
                    why: why.into(),
                }));
            }
            (None, Some(last)) => last.why += &format!("{NEXT_REASON}{part}"),
            (None, None) => {}
        }
    }
    refused
}

/// How far somebody is with what they were ordered, the furthest first: the
/// one answer that their mark, the cards and the notices give.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Follows {
    Strikes(Closing),
    Holds,
    Comes,
    /// They have no way there.
    Stopped,
    Nothing,
    Fallen,
}

impl Follows {
    fn of(t: &Traffic, seat: usize) -> Self {
        let a = &t.agents[seat];
        match () {
            () if a.fallen.is_some() => Self::Fallen,
            // Nobody who strikes is of a group.
            () if a.strikes() => Self::Strikes(t.closing(seat)),
            () if a.called.is_none() => Self::Nothing,
            () if t.no_way_there(seat) => Self::Stopped,
            () if t.holds_there(seat) => Self::Holds,
            () => Self::Comes,
        }
    }

    /// They are not there yet, and can get there as far as anyone knows.
    fn comes(self) -> bool {
        match self {
            Self::Strikes(Closing::Strikes | Closing::Looks) => false,
            Self::Strikes(_) => !self.stopped(),
            _ => self == Self::Comes,
        }
    }

    fn stopped(self) -> bool {
        matches!(
            self,
            Self::Stopped | Self::Strikes(Closing::Waits(Wait::Way))
        )
    }

    /// What one of them does, and what several do.
    fn words(self) -> [&'static str; 2] {
        match self {
            Self::Strikes(Closing::Strikes) => ["strikes", "strike"],
            Self::Strikes(Closing::Looks) => ["looks out to strike", "look out to strike"],
            Self::Strikes(Closing::Goes) => ["comes to strike", "come to strike"],
            Self::Strikes(Closing::Indoors) => {
                ["waits for them to come out", "wait for them to come out"]
            }
            Self::Strikes(Closing::Waits(Wait::Room)) => {
                ["waits for room to strike", "wait for room to strike"]
            }
            Self::Strikes(Closing::Waits(Wait::Way)) => {
                ["finds no way to strike", "find no way to strike"]
            }
            Self::Holds => ["holds", "hold"],
            Self::Comes => ["on the way"; 2],
            Self::Stopped => ["stopped"; 2],
            Self::Nothing => ["without an order"; 2],
            Self::Fallen => ["fallen"; 2],
        }
    }
}

/// What stands over somebody: the shape and color of their kind, and how far
/// they are with an order.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    kind: Kind,
    follows: Follows,
    /// They have no house and went without what they need.
    without: bool,
}

impl Mark {
    /// Who has a mark, and what it says.
    pub fn of(t: &Traffic, seat: usize) -> Option<Self> {
        let (kind, follows) = (t.agents[seat].kind, Follows::of(t, seat));
        let mut unhoused = t.supply.iter().flat_map(|b| b.unhoused());
        let without = unhoused.any(|e| e.person == t.agents[seat].person);
        let has = match follows {
            Follows::Fallen => false,
            Follows::Nothing => without || kind.mark().shows == Shows::Always,
            _ => true,
        };
        has.then_some(Self {
            kind,
            follows,
            without,
        })
    }

    /// One for each kind among them, for whoever is the furthest.
    fn each(of: &[(Kind, Follows)]) -> Vec<Self> {
        let mut first = BTreeMap::new();
        for &(kind, follows) in of.iter().filter(|who| who.1 < Follows::Nothing) {
            let most = first.entry(kind).or_insert(follows);
            *most = follows.min(*most);
        }
        let mark = |(kind, follows)| Self {
            kind,
            follows,
            without: false,
        };
        first.into_iter().map(mark).collect()
    }

    /// What it covers over a head.
    pub fn over(head: Pos2) -> Rect {
        Rect::from_center_size(head - egui::vec2(0., 16.), egui::Vec2::splat(24.))
    }

    /// Filled for whoever is there, hollow for whoever comes, with a red core
    /// for whoever cannot, before two blades for whoever strikes, and small
    /// for whoever has no order. A gold edge, as on a roof, for whoever went
    /// without.
    pub fn paint(self, p: &Painter, at: Pos2) {
        let crate::kit::villagers::Mark { color, corners, .. } = self.kind.mark();
        let [r, g, b] = color;
        let color = Color32::from_rgb(r, g, b);
        if matches!(self.follows, Follows::Strikes(_)) {
            let blades = [-1., 1.].map(|x| egui::vec2(12. * x, -12.));
            for (width, color) in [(5.5, INK), (2.5, Color32::WHITE)] {
                for up in blades {
                    p.line_segment([at - 0.8 * up, at + up], Stroke::new(width, color));
                }
            }
        }
        let shape = |r: f32, color| {
            let turn = std::f32::consts::TAU / f32::from(corners);
            // The first corner is the lowest.
            let corner =
                |i| at + r * egui::Vec2::angled(0.25 * std::f32::consts::TAU + turn * i as f32);
            let points = (0..corners).map(corner).collect();
            p.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
        };
        let r = match self.follows {
            Follows::Nothing => 5.5,
            _ => 8.,
        };
        if self.without {
            shape(r + 5.5, GOLD);
        }
        shape(r + 3., INK);
        shape(r, color);
        if self.follows.stopped() {
            // Dark round it, or it is lost in a mark of a like color.
            shape(5.5, INK);
            shape(3.2, BLOCKED);
        } else if self.follows.comes() {
            shape(4.2, INK);
        }
    }

    /// The same in a line of text.
    fn show(self, ui: &mut Ui) {
        let (_, room) = ui.allocate_space(egui::Vec2::splat(24.));
        self.paint(ui.painter(), room.center());
    }
}

/// A line of the notice that stays for as long as what it says does.
pub(super) struct Pressing {
    pub marks: Vec<Mark>,
    pub place: String,
    pub text: String,
    /// What a click on the place runs.
    pub go: Vec<Control>,
}

impl Pressing {
    /// Its row, and whether the place was clicked.
    pub fn show(&self, ui: &mut Ui) -> bool {
        ui.horizontal(|ui| {
            for mark in &self.marks {
                mark.show(ui);
            }
            let clicked = ui.button(&self.place).clicked();
            ui.colored_label(BLOCKED, &self.text);
            clicked
        })
        .inner
    }
}

impl Survey {
    /// Who strikes what now or is on the way to it, a line for each target,
    /// and apart from them the lines of whoever cannot get to theirs.
    pub(super) fn strikes(&self) -> (Vec<Pressing>, Vec<Pressing>) {
        let Some(t) = self.live.cache.delivery() else {
            return Default::default();
        };
        let mut at: Vec<(&Target, Vec<(Kind, Follows)>)> = Vec::new();
        for (seat, a) in t.agents.iter().enumerate() {
            let Some(target) = a.strikes_at() else {
                continue;
            };
            let who = (a.kind, Follows::of(t, seat));
            let same = |of: &&mut (&Target, _)| match (of.0, target) {
                (Target::Part { site, .. }, Target::Part { site: s, .. }) => site == s,
                (a, b) => a == b,
            };
            match at.iter_mut().find(same) {
                Some((_, by)) => by.push(who),
                None => at.push((target, vec![who])),
            }
        }
        let shut_out = |by: &[(Kind, Follows)]| {
            let away = |f: Follows| f == Follows::Strikes(Closing::Indoors) || f.stopped();
            by.iter().all(|who| away(who.1))
        };
        let line = |(target, by): (&Target, Vec<_>)| {
            let (place, go) = match target {
                Target::Person(who) => (self.carrier_called(who), self.show_person(who)),
                Target::Part { site, .. } => (self.struck_name(site), self.show_site(site)),
                Target::Kinds(_) => (self.target_name(target), Vec::new()),
            };
            Pressing {
                marks: Mark::each(&by),
                place,
                text: tally(&by),
                go,
            }
        };
        let (out, near): (Vec<_>, Vec<_>) = at.into_iter().partition(|(_, by)| shut_out(by));
        let lines = |at: Vec<_>| at.into_iter().map(line).collect();
        (lines(near), lines(out))
    }

    /// What brings somebody into view, with their card. The view stays with
    /// them, as they may be on the move.
    fn show_person(&self, who: &PersonId) -> Vec<Control> {
        let id = who.clone();
        let seat = self.live.cache.delivery().and_then(|t| t.seat(who));
        vec![match seat.and_then(|seat| self.carrier_at(seat)) {
            Some(_) => Control::Follow { carrier: Some(id) },
            None => Control::SelectCarrier { id },
        }]
    }

    fn follows(&self, who: &PersonId) -> Follows {
        let t = self.live.cache.delivery();
        let seat = t.and_then(|t| Some((t, t.seat(who)?)));
        seat.map_or(Follows::Nothing, |(t, seat)| Follows::of(t, seat))
    }

    pub fn chosen(&self) -> &[PersonId] {
        &self.group.chosen
    }

    /// Who the list says cannot follow the last order, and why.
    pub fn refused_last(&self) -> &[Refused] {
        &self.group.refused
    }

    /// Keep who cannot follow the order in hand or the one just refused.
    pub(super) fn note_refused(&mut self) {
        let aim = self.live.roads.group_preview.as_ref();
        if let Some(aim) = aim.filter(|aim| aim.found) {
            self.group.refused.clone_from(&aim.look.refused);
        } else if let Some(text) = self.live.error.as_ref().filter(|e| e.contains(CANNOT)) {
            self.group.refused = refusals(text);
        }
    }

    /// Everyone a delivery took out of a group.
    fn parted(&self) -> Vec<Parted> {
        let groups = self.live.cache.groups().into_iter();
        groups.flat_map(|g| g.parted).collect()
    }

    /// Whether the notice still has news of people leaving their group.
    pub fn parted_unread(&self) -> bool {
        let parted = self.parted();
        !parted.is_empty() && parted != self.group.read
    }

    pub(super) fn read_parted(&mut self) {
        self.group.read = self.parted();
    }

    pub(super) fn choose(&mut self, people: Vec<PersonId>) -> Result<(), String> {
        let mut chosen: Vec<PersonId> = Vec::with_capacity(people.len());
        for id in people {
            let t = self.live.cache.delivery();
            if t.and_then(|t| t.seat(&id)).is_none() {
                return Err(format!("{id} has no work in this delivery"));
            }
            if !chosen.contains(&id) {
                chosen.push(id);
            }
        }
        // Fewer of the same: the reasons still say whom to take out.
        let fewer = chosen.iter().all(|id| self.group.chosen.contains(id));
        let refused = std::mem::take(&mut self.group.refused);
        self.set_selected(None);
        self.group.chosen = chosen;
        if fewer {
            self.group.refused = refused;
        }
        Ok(())
    }

    /// Who another one is added to.
    pub(super) fn chosen_so_far(&self) -> Vec<PersonId> {
        if self.group.chosen.is_empty() {
            let picked = self.carrier().and_then(|seat| self.person(seat));
            return picked.cloned().into_iter().collect();
        }
        self.group.chosen.clone()
    }

    /// What a click on somebody asks for: their card, or with Shift that they
    /// are one of the chosen, or no longer.
    pub(super) fn pick_or_add(&self, ctx: &egui::Context, id: PersonId) -> Control {
        if !ctx.input(|i| i.modifiers.contains(REPEAT.1)) {
            return Control::SelectCarrier { id };
        }
        let mut people = self.chosen_so_far();
        match people.iter().position(|p| *p == id) {
            Some(at) => drop(people.remove(at)),
            None => people.push(id),
        }
        choice(people)
    }

    /// Nobody stays chosen once they are gone.
    pub(super) fn check_group(&mut self) {
        let t = self.live.cache.delivery();
        let here = |id: &PersonId| t.is_some_and(|t| t.seat(id).is_some());
        self.group.chosen.retain(here);
        if self.group.chosen.is_empty() && self.group.sending {
            self.stop_sending();
        }
    }

    /// Where everyone is drawn, by seat: the ground under them, or the
    /// middle of the building they are in.
    fn whereabouts(&self) -> Vec<(usize, DVec3, bool)> {
        let cache = &self.live.cache;
        let Some(t) = cache.delivery() else {
            return Vec::new();
        };
        let out: BTreeMap<_, _> = t.figures().map(|(seat, at, _)| (seat, at)).collect();
        let at = |seat: usize| {
            if let Some(at) = out.get(&seat) {
                return Some((seat, *at - DVec3::Y * (BODY.y * 0.5), true));
            }
            let site = cache.loaded_site(t.inside(seat).ok()?)?;
            let (at, y) = cache.ground_line(&[site.center], 0.).pop()?;
            Some((seat, DVec3::new(at.x, y?, at.y), false))
        };
        (0..t.agents.len()).filter_map(at).collect()
    }

    /// Drag the box on, and choose who is in it once it is let go. Whether
    /// there is one.
    pub(super) fn box_input(
        &mut self,
        response: &egui::Response,
        camera: Camera,
        dropped: bool,
    ) -> bool {
        let Some(drag) = &mut self.group.dragged else {
            return false;
        };
        let (at, down) =
            (response.ctx).input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
        if let Some(at) = at {
            drag.to = response.rect.clamp(at);
        }
        response.ctx.request_repaint();
        if down && !dropped {
            return true;
        }
        let drag = self.group.dragged.take().expect("just seen");
        if !dropped {
            return false;
        }
        let area = Rect::from_two_pos(drag.from, drag.to);
        let scale = response.rect.size() / egui::vec2(camera.size[0] as f32, camera.size[1] as f32);
        let mut people = if drag.adds {
            self.chosen_so_far()
        } else {
            Vec::new()
        };
        let t = self.live.cache.delivery();
        // Whoever is indoors for no crew is picked by name: a box over the
        // roofs means those who are about.
        let up = |seat: usize, out: bool| {
            let a = t.map(|t| &t.agents[seat]);
            a.is_some_and(|a| a.fallen.is_none() && (out || a.lane.is_some()))
        };
        for (seat, at, out) in self.whereabouts() {
            let at = camera.project((at + DVec3::Y * (BODY.y * 0.5)).as_vec3());
            let at = response.rect.min + egui::vec2(at.x, at.y) * scale;
            if area.contains(at)
                && up(seat, out)
                && let Some(id) = self.person(seat)
                && !people.contains(id)
            {
                people.push(id.clone());
            }
        }
        self.control(choice(people));
        true
    }

    /// The pointer while the next click sends the chosen somewhere.
    pub(super) fn group_input(
        &mut self,
        response: &egui::Response,
        camera: Camera,
        at: DVec2,
        clicked: bool,
    ) {
        response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        if self.ordered {
            return;
        }
        let Some(to) = self.place_at(camera, at) else {
            self.live.roads.group_preview = None;
            return;
        };
        match &to {
            Place::Site(id) => self.hovered = Some(id.clone()),
            Place::Ground(at) => self.live.roads.hovered = self.road_under((*at).into()),
        }
        let (people, order) = (self.group.chosen.clone(), GroupOrder::Go(to));
        if clicked {
            self.control(Control::Group { people, order });
            response.ctx.request_repaint();
        } else {
            self.control(Control::AimGroup { people, order });
        }
    }

    /// The chosen as a line has them.
    pub(super) fn chosen_called(&self) -> String {
        match self.group.chosen.as_slice() {
            [one] => self.carrier_called(one),
            many => people(many.len()),
        }
    }

    /// Their names, or the first of them and how many more.
    fn listed<'a>(&self, who: impl IntoIterator<Item = &'a PersonId>, most: usize) -> String {
        shortened(
            who.into_iter().map(|id| self.carrier_called(id)).collect(),
            most,
        )
    }

    /// Who cannot follow an order, a line for each reason.
    fn refused(&self, refused: &[Refused]) -> String {
        let mut why: Vec<&str> = Vec::new();
        for r in refused {
            if !why.contains(&r.why.as_str()) {
                why.push(&r.why);
            }
        }
        let line = |why: &str| {
            let who = refused.iter().filter(|r| r.why == why);
            let who = self.listed(who.map(|r| &r.resident), NAMED);
            format!("{who} cannot · {}", self.blocker(why))
        };
        why.into_iter().map(line).collect::<Vec<_>>().join("\n")
    }

    /// The same from the engine's text of a refused order.
    pub(super) fn group_blocker(&self, text: &str) -> String {
        format!("Nobody was ordered\n{}", self.refused(&refusals(text)))
    }

    /// The box, the marks of the chosen and of whoever is in a group, and
    /// what the order in hand would do, with its caption.
    pub(super) fn group_overlay(
        &self,
        p: &Painter,
        camera: Camera,
        pixel: &dyn Fn(DVec3) -> Pos2,
        stroke: &dyn Fn(&Profile, Stroke),
    ) -> Option<(Rect, String, Color32)> {
        if let Some(drag) = &self.group.dragged {
            let area = Rect::from_two_pos(drag.from, drag.to);
            p.rect_filled(area, 2., CLEAR.gamma_multiply(0.12));
            for (width, color) in [(3., INK), (1.5, CLEAR)] {
                p.rect_stroke(
                    area,
                    2.,
                    Stroke::new(width, color),
                    egui::StrokeKind::Middle,
                );
            }
        }
        let t = self.live.cache.delivery()?;
        let aim = self.live.roads.group_preview.as_ref();
        let profile = |way: &[DVec3]| -> Vec<_> {
            let raised = |p: &DVec3| (p.xz(), Some(p.y + 0.1));
            way.iter().map(raised).collect()
        };
        let outlined = |way: &[DVec3], width: f32, color| {
            let line = profile(way);
            stroke(&line, Stroke::new(width + 3., INK));
            stroke(&line, Stroke::new(width, color));
        };
        let metre = pixel(DVec3::ZERO).distance(pixel(camera_right(camera)));
        let ring = |at: Pos2, r: f32, color| {
            p.circle_stroke(at, r, Stroke::new(5., INK));
            p.circle_stroke(at, r, Stroke::new(2.5, color));
        };
        // Those in one building stand side by side over it.
        let mut indoors: BTreeMap<[u64; 2], u32> = BTreeMap::new();
        for (seat, at, out) in self.whereabouts() {
            let agent = &t.agents[seat];
            let Some(id) = &agent.person else { continue };
            let chosen = self.group.chosen.contains(id);
            let mark = Mark::of(t, seat);
            if !chosen && mark.is_none() {
                continue;
            }
            let mut foot = pixel(at);
            let mut head = pixel(at + DVec3::Y * BODY.y);
            if !out {
                let n = indoors.entry([at.x.to_bits(), at.z.to_bits()]).or_default();
                let aside = egui::vec2(22. * *n as f32, 0.);
                (foot, head) = (foot + aside, foot + aside);
                *n += 1;
            }
            let refused = self.group.refused.iter().any(|r| r.resident == *id);
            if chosen {
                let color = if refused { BLOCKED } else { Color32::WHITE };
                ring(foot, (0.8 * metre).max(8.), color);
            }
            let Some(mark) = mark else { continue };
            if chosen && mark.follows.comes() && aim.is_none() {
                let line = profile(&t.line_ahead(seat));
                stroke(&line, Stroke::new(3., CLEAR.gamma_multiply(0.6)));
            }
            mark.paint(p, Mark::over(head).center());
        }
        let aim = aim?;
        let color = match (aim.look.refused.is_empty(), aim.found) {
            (false, _) => BLOCKED,
            (_, false) => GOLD,
            _ => CLEAR,
        };
        for way in &aim.look.ways {
            outlined(&way.points, 2.5, color);
        }
        // The caption stands clear of them all.
        let mut bounds = Rect::NOTHING;
        for end in aim.look.ways.iter().filter_map(|w| w.points.last()) {
            let r = (0.5 * metre).max(6.);
            ring(pixel(*end), r, color);
            bounds |= Rect::from_center_size(pixel(*end), egui::Vec2::splat(2. * r));
        }
        // Standing down has its words on the card.
        let GroupOrder::Go(to) = &aim.look.order else {
            return None;
        };
        let there = match to {
            Place::Ground(at) => DVec2::from(*at),
            Place::Site(id) => self.live.cache.loaded_site(id)?.center,
        };
        let (at, y) = self.live.cache.ground_line(&[there], 0.).pop()?;
        let center = pixel(DVec3::new(at.x, y?, at.y));
        if !aim.look.refused.is_empty() {
            super::preview::cross(p, center);
        }
        bounds |= Rect::from_center_size(center, egui::Vec2::splat(24.));
        Some((bounds, self.go_text(aim, to), color))
    }

    fn go_text(&self, aim: &crate::regions::view::GroupAim, to: &Place) -> String {
        let who = self.chosen_called();
        if !aim.found {
            return format!("{who}\nLooking for the ways…");
        }
        if !aim.look.refused.is_empty() {
            return format!("Nobody goes\n{}", self.refused(&aim.look.refused));
        }
        let long = |way: &crate::traffic::group::WayThere| -> f64 {
            way.points.windows(2).map(|w| w[0].distance(w[1])).sum()
        };
        let far = aim.look.ways.iter().map(long).fold(0., f64::max);
        let place = match to {
            Place::Site(id) => self.site_name(id) + "\n",
            Place::Ground(_) => String::new(),
        };
        format!("{place}Click to send {who} here\nThe longest way is {far:.0} m")
    }

    fn wait_lines<'a>(&self, waits: impl IntoIterator<Item = &'a Waits>) -> Vec<String> {
        let t = self.live.cache.delivery();
        let board = t.and_then(|t| t.supply.as_deref());
        let lies = |site: &str, good: &str| {
            let mut bins = board.into_iter().flat_map(|b| &b.stock);
            bins.find(|b| b.site == site && b.good == good)
                .map_or(0, |b| b.units)
        };
        wait_lines(waits, lies, |id| self.site_name(id))
    }

    fn parted_text(&self, parted: &Parted) -> String {
        let why = if parted.next {
            "Another delivery began"
        } else {
            "The delivery ended"
        };
        match &parted.site {
            Some(site) => format!("{why} · Back at {}", self.site_name(site)),
            None => why.into(),
        }
    }

    /// The way from somebody's card to those they are ordered with.
    pub(super) fn group_button(&mut self, ui: &mut Ui, seat: usize) {
        let t = self.live.cache.delivery();
        let called = t.and_then(|t| t.agents.get(seat)?.called.as_ref());
        let Some(group) = called.map(|c| c.group) else {
            return;
        };
        if ui
            .button(format!("Choose all of {}", title(group)))
            .clicked()
        {
            self.control(self.all_of(group));
        }
    }

    fn all_of(&self, group: u16) -> Control {
        let t = self.live.cache.delivery();
        let called = t.into_iter().flat_map(|t| t.called());
        let people = called.filter(|c| c.1 == group).map(|c| c.0.clone());
        Control::ChoosePeople {
            people: people.collect(),
        }
    }

    /// The chosen: one order for all of them, and what each left.
    pub(super) fn group_card(&mut self, ui: &mut Ui) {
        let Some(t) = self.live.cache.delivery() else {
            return;
        };
        let rows: Vec<(Mustered, Option<u16>, bool, usize)> = (self.group.chosen.iter())
            .filter_map(|id| {
                let seat = t.seat(id)?;
                let a = &t.agents[seat];
                let group = a.called.as_ref().map(|c| c.group);
                Some((t.mustered(seat)?, group, a.off, seat))
            })
            .collect();
        let groups: BTreeSet<_> = rows.iter().filter_map(|r| r.1).collect();
        // Every one of a group and nobody else.
        let whole = groups.first().filter(|&&group| {
            let size = t.called().filter(|c| c.1 == group).count();
            size == rows.len() && rows.iter().all(|r| r.1 == Some(group))
        });
        let count = people(rows.len());
        let heading = match whole {
            Some(group) => format!("{} · {count}", title(*group)),
            None => format!("{count} chosen"),
        };
        let all = self.live.cache.groups();
        let parted: Vec<_> = (all.into_iter())
            .filter(|g| groups.contains(&g.group))
            .flat_map(|g| g.parted)
            .collect();
        let any_off = rows.iter().any(|r| t.stands_down(r.3));
        let all: Vec<_> = (rows.iter().map(|r| (r.0.kind, Follows::of(t, r.3)))).collect();
        let strikes = |f| matches!(f, Follows::Strikes(_));
        let told = !groups.is_empty() || all.iter().any(|who| strikes(who.1));
        self.card_title(ui, heading);
        if told {
            ui.colored_label(MUTED, tally(&all));
        }
        self.group_orders(ui, any_off);
        ui.separator();
        let mut pick = None;
        for ((who, group, off, seat), (_, follows)) in rows.iter().zip(all) {
            let ordered = group.is_some() || strikes(follows);
            ui.horizontal_wrapped(|ui| {
                let name = self.carrier_called(&who.resident);
                if ui.link(name).on_hover_text(PICK).clicked() {
                    pick = Some(self.pick_or_add(ui.ctx(), who.resident.clone()));
                }
                let now = self.strike_now(*seat).map(|(_, now)| now);
                let now = now.unwrap_or_else(|| state(who, ordered, *off).into());
                ui.colored_label(Color32::WHITE, now);
            });
            let mut refused = self.group.refused.iter();
            if let Some(no) = refused.find(|r| r.resident == who.resident) {
                let why = self.blocker(&no.why);
                ui.colored_label(BLOCKED, format!("Cannot follow the order · {why}"));
            }
            if let Some(site) = &who.site {
                let tie = if ordered { "Left work" } else { "Work" };
                let site = self.site_name(site);
                let work = match &who.makes {
                    Some(good) => format!("{tie} · makes {good} at {site}"),
                    None => format!("{tie} · carries from {site}"),
                };
                ui.colored_label(MUTED, work);
            }
            for line in self.wait_lines(who.waits.iter().filter(|_| ordered)) {
                ui.colored_label(GOLD, line);
            }
        }
        for gone in &parted {
            ui.colored_label(Color32::WHITE, self.carrier_called(&gone.resident));
            ui.colored_label(
                MUTED,
                format!("Left the group · {}", self.parted_text(gone)),
            );
        }
        if let Some(control) = pick {
            self.control(control);
        }
    }

    fn group_orders(&mut self, ui: &mut Ui, any_off: bool) {
        let mut order = None;
        let back = GroupOrder::StandDown;
        let aims_back = |s: &Self| {
            let aim = s.live.roads.group_preview.as_ref();
            aim.is_some_and(|a| a.look.order == GroupOrder::StandDown)
        };
        let mut hint = "They go back to the work or the place they left".to_owned();
        if let Some(aim) = &self.live.roads.group_preview
            && aim.look.order == back
        {
            if !aim.look.were_off.is_empty() {
                let who = self.listed(&aim.look.were_off, NAMED);
                hint += &format!("\nAlso puts back to work, off it before the group · {who}");
            }
            if !aim.look.refused.is_empty() {
                hint = self.refused(&aim.look.refused);
            }
        }
        ui.horizontal(|ui| {
            let send = egui::Button::new("Send").selected(self.group.sending);
            if ui
                .add(send)
                .on_hover_text("Then click a building or the ground · They hold there")
                .clicked()
            {
                let sending = self.group.sending;
                self.stop_sending();
                self.group.sending = !sending;
            }
            if ui
                .button("Hold")
                .on_hover_text("Off the job · They stay where they are or were sent")
                .clicked()
            {
                order = Some(GroupOrder::Hold);
            }
            let button = ui.add_enabled(any_off, egui::Button::new("Stand down"));
            if button.clicked() {
                order = Some(back.clone());
            } else if button.hovered() && any_off {
                if !self.group.sending && !self.ordered && !aims_back(self) {
                    let people = self.group.chosen.clone();
                    let order = back.clone();
                    self.control(Control::AimGroup { people, order });
                }
            } else if aims_back(self) {
                self.live.roads.group_preview = None;
            }
            button.on_hover_text(hint);
        });
        if let Some(order) = order {
            let people = self.group.chosen.clone();
            self.control(Control::Group { people, order });
        }
    }

    /// Every group there is, what waits for its people, and who a delivery
    /// took out of one, until the player has read it.
    pub(super) fn group_notice(&mut self, ui: &Ui, rect: Rect) {
        if self.hud.drawer.is_some() {
            return;
        }
        let groups = self.live.cache.groups();
        let news = self.parted_unread();
        let chosen = &self.group.chosen;
        // The card of the chosen says it all of them, and nobody orders a
        // group of whom all have fallen.
        let shown = |g: &&crate::traffic::group::Group| {
            g.people.iter().any(|p| !p.fallen)
                && !g.people.iter().all(|p| chosen.contains(&p.resident))
        };
        let mut rows: Vec<_> = groups.iter().filter(shown).collect();
        // By who is in them: the numbers follow the order they were made in.
        rows.sort_by_key(|g| g.people.iter().map(|p| (p.kind, &p.resident)).min());
        let (left, coming) = (self.left_unread(), self.coming_lines());
        if rows.is_empty() && !news && left.is_empty() && coming.is_empty() {
            return;
        }
        let mut control = None;
        let id = egui::Id::unique("groups");
        let area = super::hud::notice(ui, id, rect, &self.hud.panels);
        let shown = area.show(ui.ctx(), |ui| {
            hud::style(ui);
            egui::Frame::NONE
                .fill(INK)
                .corner_radius(6)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_max_width(360.);
                    for g in rows {
                        ui.horizontal(|ui| {
                            if ui.button(title(g.group)).clicked() {
                                control = Some(self.all_of(g.group));
                            }
                            let who = |p: &Mustered| (p.kind, self.follows(&p.resident));
                            let all: Vec<_> = g.people.iter().map(who).collect();
                            for mark in Mark::each(&all) {
                                mark.show(ui);
                            }
                            ui.colored_label(Color32::WHITE, tally(&all));
                        });
                        let mut waits: Vec<_> = Vec::new();
                        for w in g.people.iter().flat_map(|p| &p.waits) {
                            if !waits.contains(&w) {
                                waits.push(w);
                            }
                        }
                        let waits = self.wait_lines(waits);
                        for line in waits.iter().take(NAMED) {
                            ui.colored_label(GOLD, line);
                        }
                        if waits.len() > NAMED {
                            ui.colored_label(GOLD, format!("{} more wait", waits.len() - NAMED));
                        }
                    }
                    let mut changes: Vec<_> = left.iter().map(|l| self.left_line(l)).collect();
                    let more = changes.len().saturating_sub(NAMED + 1);
                    if more > 0 {
                        changes.truncate(NAMED);
                        changes.push(format!("{} more left their work", more + 1));
                    }
                    for line in coming.into_iter().chain(changes) {
                        let text = egui::RichText::new(line).color(Color32::WHITE);
                        ui.add(egui::Label::new(text).wrap());
                    }
                    if !news && left.is_empty() {
                        return;
                    }
                    let whys = [
                        (false, "the delivery ended"),
                        (true, "another delivery began"),
                    ];
                    for (g, (next, why)) in groups.iter().flat_map(|g| whys.map(|w| (g, w))) {
                        let gone = g.parted.iter().filter(|p| p.next == next);
                        let who = self.listed(gone.map(|p| &p.resident), 8);
                        if who.is_empty() {
                            continue;
                        }
                        let text = format!("No longer in {}, as {why} · {who}", title(g.group));
                        let text = egui::RichText::new(text).color(GOLD);
                        ui.add(egui::Label::new(text).wrap());
                    }
                    if ui.button("Got it").clicked() {
                        control = Some(Control::ReadParted {});
                    }
                });
        });
        self.hud.panels.push(shown.response.rect);
        if let Some(control) = control {
            self.control(control);
        }
    }
}

/// What stands still because somebody left. Orders for one good from one
/// place share a line: together they wait for no more than `lies` there.
fn wait_lines<'a>(
    waits: impl IntoIterator<Item = &'a Waits>,
    lies: impl Fn(&str, &str) -> u32,
    name: impl Fn(&str) -> String,
) -> Vec<String> {
    /// A line: a good, where it lies, and who waits for how much of it.
    enum Line<'a> {
        Said(String),
        Left(&'a str, &'a str, Vec<&'a str>, u32),
    }
    let mut lines: Vec<Line> = Vec::new();
    for wait in waits {
        match wait {
            Waits::Process { site, good, left } => {
                let site = name(site);
                lines.push(Line::Said(format!("{site} makes no {good} · {left} to go")));
            }
            Waits::Order {
                good,
                from,
                to,
                units,
                ..
            } => {
                let same = lines.iter_mut().find_map(|line| match line {
                    Line::Left(g, f, to, n) if *g == good && *f == from => Some((to, n)),
                    _ => None,
                });
                match same {
                    Some((all, n)) => {
                        all.push(to);
                        *n = n.saturating_add(*units);
                    }
                    None => lines.push(Line::Left(good, from, vec![to], *units)),
                }
            }
        }
    }
    let say = |line| match line {
        Line::Said(text) => text,
        Line::Left(good, from, to, units) => {
            let units = units.min(lies(from, good));
            let to = shortened(to.into_iter().map(&name).collect(), NAMED);
            format!("{units} {good} for {to} left at {}", name(from))
        }
    };
    lines.into_iter().map(say).collect()
}

/// All of these names, or the first of them and how many more.
fn shortened(names: Vec<String>, most: usize) -> String {
    match names.len() {
        n if n > most + 1 => format!("{} and {} more", names[..most].join(", "), n - most),
        _ => names.join(", "),
    }
}

/// A metre to the right on screen.
fn camera_right(camera: Camera) -> DVec3 {
    let eye = camera.direction();
    glam::Vec3::Y
        .cross(eye)
        .normalize_or(glam::Vec3::X)
        .as_dvec3()
}

fn state(who: &Mustered, ordered: bool, off: bool) -> &'static str {
    match who.doing {
        _ if who.fallen => "Fallen",
        Doing::Carrying if who.stopped => "Sees to the load first · No way there",
        Doing::Working if who.stopped => "Finishes up first · No way there",
        _ if who.stopped => "Stopped · No way there",
        _ if ordered && who.holds => "Holds",
        Doing::Carrying if off => "Sees to the load first",
        _ if ordered => "On the way",
        Doing::Waiting => "Waits",
        Doing::Walking => "Walks",
        _ if off => "Off the job",
        Doing::Idle => "Waits for work",
        _ => "At work",
    }
}

/// How many of each kind strike, hold, come and have not been ordered. The
/// kind is said once where they are all of one.
fn tally(people: &[(Kind, Follows)]) -> String {
    let mut by: BTreeMap<_, BTreeMap<Kind, usize>> = BTreeMap::new();
    for &(kind, follows) in people {
        *by.entry(follows).or_default().entry(kind).or_default() += 1;
    }
    let alike = people.iter().all(|who| who.0 == people[0].0);
    let line = |(i, (follows, who)): (usize, (Follows, BTreeMap<Kind, usize>))| {
        let word = follows.words()[usize::from(who.values().sum::<usize>() > 1)];
        let who = who.into_iter().map(|(kind, n)| match alike && i > 0 {
            true => n.to_string(),
            false => format!("{n} {}", capital(kind.called(n))),
        });
        format!("{} {word}", who.collect::<Vec<_>>().join(", "))
    };
    let said = by.into_iter().enumerate().map(line);
    said.collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_orders_for_one_good_wait_on_one_line_for_what_lies_there() {
        let order = |request: usize, good: &str| Waits::Order {
            request,
            good: good.into(),
            from: "s".into(),
            to: format!("h{request}"),
            units: 2,
        };
        let mut waits: Vec<_> = (1..10).map(|n| order(n, "a")).collect();
        waits.insert(1, order(0, "b"));
        let lines = wait_lines(&waits, |_, _| 2, str::to_owned);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("2 a ") && lines[0].contains("h1"));
        assert!(lines[1].starts_with("2 b ") && lines[1].contains("h0"));
    }
}
