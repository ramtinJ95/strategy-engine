use super::{
    INK, MUTED, Rect, Survey, Ui,
    controls::Control,
    egui::{self, Color32, Pos2, Stroke},
    map::{Place, Sign, Thing},
};
use crate::{
    Camera, PersonId,
    environment::hour,
    regions::sightings::Territory,
    script::News,
    sightings::{Moment, Sighting, rules},
};
use glam::DVec2;
use std::collections::BTreeMap;

const TOGETHER: f64 = 8.;
const LINES: usize = 4;
const NEWS: u64 = 30;

const UNTOLD: Color32 = Color32::from_black_alpha(140);
const STALE: u8 = 70;
const EDGE: Color32 = Color32::from_rgb(168, 206, 232);

type ReportedKey = (Camera, [u32; 4], super::ToldKey, u64, u64);
type MapReportsKey = ([u32; 4], [u32; 3], super::ToldKey);

struct Shaded {
    mesh: egui::Mesh,
    edges: Vec<[Pos2; 2]>,
}

#[derive(Default)]
pub(super) struct Reports {
    pub shown: bool,
    heard: BTreeMap<PersonId, Moment>,
    said: Option<(String, Vec<Sighting>)>,
    news_key: Option<super::ToldKey>,
    reported_mesh: std::cell::RefCell<Option<(ReportedKey, Shaded)>>,
    map_mesh: std::cell::RefCell<Option<(MapReportsKey, Option<Shaded>)>>,
}

fn long(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h @ 24.., _) => format!("{} d {} h", h / 24, h % 24),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

fn span(group: &[Sighting]) -> String {
    let ages = || group.iter().map(|s| s.age_minutes);
    let (new, old) = (ages().min().unwrap_or(0), ages().max().unwrap_or(0));
    match new {
        _ if new == old => ago(old),
        0 => format!("up to {}", ago(old)),
        _ => format!("{} to {}", long(new), ago(old)),
    }
}

fn not_there(minutes: u64) -> String {
    format!(" · not there {}", ago(minutes))
}

fn ago(minutes: u64) -> String {
    match minutes {
        0 => "just now".into(),
        _ => long(minutes) + " ago",
    }
}

impl Survey {
    fn titled(&self, s: Sighting) -> Sighting {
        Sighting {
            name: self.carrier_called(&s.who),
            ..s
        }
    }

    pub(super) fn seen(&self, people: &[Sighting]) -> String {
        let people: Vec<_> = people.iter().map(|s| self.titled(s.clone())).collect();
        who(&people)
    }

    fn groups(&self) -> Vec<Vec<Sighting>> {
        let Ok(told) = self.cached_told() else {
            return Vec::new();
        };
        let mut groups: Vec<Vec<Sighting>> = Vec::new();
        for s in &told.sightings {
            let s = self.titled(s.clone());
            let at = DVec2::from(s.at);
            let alike = |g: &&mut Vec<Sighting>| {
                at.distance(g[0].at.into()) <= TOGETHER
                    && g[0].gone_minutes.is_some() == s.gone_minutes.is_some()
            };
            match groups.iter_mut().find(alike) {
                Some(group) => group.push(s),
                None => groups.push(vec![s]),
            }
        }
        groups
    }

    pub(super) fn last_seen(&self) -> Vec<Place> {
        let place = |group: Vec<Sighting>| {
            let (newest, oldest) = (&group[0], &group[group.len() - 1]);
            let mut age = span(&group);
            if let Some(gone) = group.iter().filter_map(|s| s.gone_minutes).min() {
                age += &not_there(gone);
            }
            Place {
                name: format!("{} {} here", who(&group), were(&group)),
                at: DVec2::from(newest.at).as_vec2(),
                span: 48.,
                thing: Thing::Ground,
                sign: Some(Sign::Seen {
                    age,
                    faded: oldest.age_minutes as f32 / rules().fades as f32,
                }),
            }
        };
        self.groups().into_iter().map(place).collect()
    }

    pub(super) fn untold(&self, person: &PersonId) -> Option<String> {
        let untold = self.live.cache.untold(person).ok()??;
        let mut seen: Vec<_> = (untold.people.into_iter())
            .map(|s| self.titled(s))
            .map(|s| format!("{} {}", s.name, ago(s.age_minutes)))
            .collect();
        if untold.more > 0 {
            seen.push(format!("{} more", untold.more));
        }
        if seen.is_empty() {
            seen.push("Nobody".into());
        }
        Some(seen.join(", ") + " · Not told yet")
    }

    pub(super) fn tell_news(&mut self) {
        let key = self.told_key();
        let lost = self.live.cache.lost_news();
        if self.reports.news_key == Some(key) && lost.is_empty() {
            return;
        }
        let heard = std::mem::take(&mut self.reports.heard);
        let Ok(told_rc) = self.cached_told() else {
            self.reports.news_key = None;
            return;
        };
        self.reports.news_key = Some(key);
        self.reports.heard = told_rc
            .sightings
            .iter()
            .map(|s| (s.who.clone(), s.seen))
            .collect();
        let fresh =
            |s: &&Sighting| (heard.get(&s.who)).is_none_or(|then| s.seen.since(then.lived) >= NEWS);
        let mut news: BTreeMap<_, Vec<_>> = BTreeMap::new();
        let told: Vec<_> = told_rc.sightings.iter().filter(fresh).cloned().collect();
        for s in told.iter().cloned() {
            news.entry(s.by_name.clone().unwrap_or("Someone".into()))
                .or_default()
                .push(self.titled(s));
        }
        let lines = news.iter().map(|(by, seen)| {
            let (who, were) = (who(seen), were(seen));
            format!("{by} tells: {who} {were} seen {}", span(seen))
        });
        let mut lines: Vec<_> = lines.collect();
        if !lost.is_empty() {
            // They may well be home: a delivery ended before they told it.
            let who: Vec<_> = lost.iter().map(|id| self.person_name(id)).collect();
            lines.push(format!(
                "Never told, and lost · What {} saw",
                who.join(", ")
            ));
        }
        if !lines.is_empty() {
            let note = lines.join("\n");
            self.reports.said = Some((note.clone(), told));
            self.note(note);
        }
    }

    pub(super) fn said(&self, on: &News) -> Option<&str> {
        let News::Sighting(report) = on else {
            return None;
        };
        let (note, told) = self.reports.said.as_ref()?;
        let same = |s: &Sighting| {
            let mut told = told.iter();
            told.any(|t| (&t.who, t.reported) == (&s.who, s.reported))
        };
        report.people.iter().any(same).then_some(note)
    }

    pub(super) fn catch_up(&mut self) {
        self.reports.news_key = None;
        let told = self.cached_told();
        self.reports.heard = told
            .iter()
            .flat_map(|told| told.sightings.iter())
            .map(|s| (s.who.clone(), s.seen))
            .collect();
    }

    pub(super) fn reports_row(&self, ui: &mut Ui) -> Option<Control> {
        let shown = self.reports.shown;
        let row = ui.selectable_label(shown, "Reported ground");
        let row = row.on_hover_text("Dark ground is what nobody has told of");
        (row.clicked()).then_some(Control::Reports { shown: !shown })
    }

    pub(super) fn sightings_list(&self, ui: &mut Ui) {
        let small = |text: String| egui::RichText::new(text).size(crate::viewer::hud::SMALL);
        let told = self.cached_told();
        let total = told.as_ref().map_or(0, |told| told.sightings.len());
        let more = total.saturating_sub(LINES);
        for s in told
            .iter()
            .flat_map(|told| told.sightings.iter())
            .take(LINES)
            .map(|s| self.titled(s.clone()))
        {
            let by = s.by_name.map_or(String::new(), |by| format!(" by {by}"));
            ui.label(small(format!(
                "{} · Seen {}{by} · Told {} · {}{}",
                s.name,
                hour(s.seen.minute),
                hour(s.reported.map_or(0, |r| r.minute)),
                ago(s.age_minutes),
                s.gone_minutes.map_or(String::new(), not_there)
            )));
        }
        if more > 0 {
            ui.label(small(format!("{more} more")));
        }
        let ground = match self.live.cache.territory().any() {
            true => "Dark ground · Nobody has told of it",
            false => "Nobody has reported on any ground yet",
        };
        ui.label(small(ground.into()).color(MUTED));
    }

    pub(super) fn paint_reports(&self, p: &egui::Painter, map: Rect) {
        let (middle, side) = self.window();
        let key = (
            rect_bits(map),
            [middle.x.to_bits(), middle.y.to_bits(), side.to_bits()],
            self.told_key(),
        );
        let mut cache = self.reports.map_mesh.borrow_mut();
        if cache.as_ref().is_none_or(|(k, _)| *k != key) {
            let land = self.live.cache.territory();
            let built = land
                .any()
                .then(|| build_shaded(map, &land, |at| self.on_map(map, at.as_vec2())));
            *cache = Some((key, built));
        }
        if let Some((_, Some(shaded))) = cache.as_ref() {
            draw_shaded(p, shaded, 1.);
        }
    }

    pub(super) fn paint_reported(&self, p: &egui::Painter, rect: Rect, camera: Camera) {
        if !self.reports.shown {
            return;
        }
        let key = (
            camera,
            rect_bits(rect),
            self.told_key(),
            self.live.cache.published(),
            self.live.cache.evicted(),
        );
        let mut cache = self.reports.reported_mesh.borrow_mut();
        if cache.as_ref().is_none_or(|(k, _)| *k != key) {
            let projector = crate::viewer::geometry::ViewportProjector::new(camera, rect);
            let on = |at: DVec2| {
                projector.ground(at, self.live.cache.rest(at).unwrap_or(camera.target_y))
            };
            let built = build_shaded(rect, &self.live.cache.territory(), on);
            *cache = Some((key, built));
        }
        if let Some((_, shaded)) = cache.as_ref() {
            draw_shaded(p, shaded, 2.);
        }
    }
}

fn rect_bits(rect: Rect) -> [u32; 4] {
    [
        rect.min.x.to_bits(),
        rect.min.y.to_bits(),
        rect.max.x.to_bits(),
        rect.max.y.to_bits(),
    ]
}

fn who(group: &[Sighting]) -> String {
    match group {
        [one] => one.name.clone(),
        [one, other] => format!("{} and {}", one.name, other.name),
        [one, rest @ ..] => format!("{} and {} more", one.name, rest.len()),
        [] => "Nobody".into(),
    }
}

fn were(group: &[Sighting]) -> &'static str {
    if group.len() > 1 { "were" } else { "was" }
}

fn build_shaded(rect: Rect, land: &Territory, on: impl Fn(DVec2) -> Pos2) -> Shaded {
    let row = land.across + 1;
    let spots: Vec<Pos2> = (0..row * row)
        .map(|i| on(land.corner([i % row, i / row])))
        .collect();
    let mut mesh = egui::Mesh::default();
    for (i, age) in land.ages.iter().enumerate() {
        let color = match age {
            None => UNTOLD,
            Some(age) => {
                let old = (*age as f32 / rules().fades as f32).min(1.);
                Color32::from_black_alpha((f32::from(STALE) * old) as u8)
            }
        };
        let a = i / land.across * row + i % land.across;
        let corners = [a, a + 1, a + row, a + row + 1].map(|i| spots[i]);
        if !rect.intersects(Rect::from_points(&corners)) {
            continue;
        }
        let first = mesh.vertices.len() as u32;
        for at in corners {
            mesh.colored_vertex(at, color);
        }
        mesh.add_triangle(first, first + 1, first + 3);
        mesh.add_triangle(first, first + 3, first + 2);
    }
    let mut edges = Vec::new();
    for i in 0..land.ages.len() {
        let a = i / land.across * row + i % land.across;
        let differs = |j: usize| land.ages[i].is_some() != land.ages[j].is_some();
        let west = !i.is_multiple_of(land.across) && differs(i - 1);
        let north = i >= land.across && differs(i - land.across);
        for (edge, b) in [(west, a + row), (north, a + 1)] {
            let ends = [spots[a], spots[b]];
            if edge && rect.intersects(Rect::from_two_pos(ends[0], ends[1])) {
                edges.push(ends);
            }
        }
    }
    Shaded { mesh, edges }
}

fn draw_shaded(p: &egui::Painter, shaded: &Shaded, line: f32) {
    p.add(shaded.mesh.clone());
    let stroke = Stroke::new(line, EDGE);
    for &ends in &shaded.edges {
        p.line_segment(ends, stroke);
    }
}

pub(super) fn eye(p: &egui::Painter, at: Pos2, faded: f32) {
    let fill = EDGE.lerp_to_gamma(Color32::from_rgb(118, 128, 134), faded.min(1.));
    p.circle(at, 6.5, fill, Stroke::new(1., INK));
    let lid = |y: f32| {
        let x = [-4.2, -2., 0., 2., 4.2];
        let up = [0., 0.8, 1., 0.8, 0.];
        let points = (0..5).map(|i| at + egui::vec2(x[i], y * up[i])).collect();
        egui::Shape::line(points, Stroke::new(1.2, INK))
    };
    p.add(lid(-2.8));
    p.add(lid(2.8));
    p.circle_filled(at, 1.4, INK);
}
