//! What the valley has been told: where people were last seen and how long
//! ago, and which ground anyone has reported on. What somebody has seen and
//! not told yet stands on their own card and nowhere else.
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
    sightings::{Moment, Sighting, rules},
};
use glam::{DVec2, Vec2, Vec3};
use std::collections::BTreeMap;

/// Marks no further apart than this many metres are one.
const TOGETHER: f64 = 8.;
/// Lines under the map before the rest are counted.
const LINES: usize = 4;
/// Someone seen again after this many civil minutes is news.
const NEWS: u64 = 30;

/// Ground nobody has told of, ground told of as long ago as counts, and the
/// line between what was told of and what was not.
const UNTOLD: Color32 = Color32::from_black_alpha(140);
const STALE: u8 = 70;
const EDGE: Color32 = Color32::from_rgb(168, 206, 232);

#[derive(Default)]
pub(super) struct Reports {
    /// Whether the scene shows which ground was told of.
    pub shown: bool,
    /// When everyone the player has heard of was seen.
    heard: BTreeMap<PersonId, Moment>,
}

/// Civil minutes as a player reads them.
fn long(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) if h < 24 => format!("{h} h {m} min"),
        (h, _) => format!("{} d {} h", h / 24, h % 24),
    }
}

fn ago(minutes: u64) -> String {
    match minutes {
        0 => "just now".into(),
        _ => long(minutes) + " ago",
    }
}

impl Survey {
    /// The last known places, newest first, each of all who were seen there.
    fn groups(&self) -> Vec<Vec<Sighting>> {
        let told = self.live.cache.told(None, None);
        let mut groups: Vec<Vec<Sighting>> = Vec::new();
        for s in told.into_iter().flat_map(|told| told.sightings) {
            let at = DVec2::from(s.at);
            let near = |g: &&mut Vec<Sighting>| at.distance(g[0].at.into()) <= TOGETHER;
            match groups.iter_mut().find(near) {
                Some(group) => group.push(s),
                None => groups.push(vec![s]),
            }
        }
        groups
    }

    /// Where someone was last seen, as places of the map and the scene.
    pub(super) fn last_seen(&self) -> Vec<Place> {
        let place = |group: Vec<Sighting>| {
            let newest = &group[0];
            let mut age = ago(newest.age_minutes);
            if let Some(gone) = newest.gone_minutes {
                age += &format!(" · not there {}", ago(gone));
            }
            Place {
                name: format!("{} {} here", who(&group), were(&group)),
                at: DVec2::from(newest.at).as_vec2(),
                span: 48.,
                thing: Thing::Ground,
                sign: Some(Sign::Seen {
                    age,
                    faded: newest.age_minutes as f32 / rules().fades as f32,
                }),
            }
        };
        self.groups().into_iter().map(place).collect()
    }

    /// What someone has seen and still has to tell, for their card.
    pub(super) fn untold(&self, person: &PersonId) -> Option<String> {
        let told = self.live.cache.told(Some(person), None).ok()?;
        if told.sightings.is_empty() && told.squares[0] == 0 {
            return None;
        }
        let mut seen: Vec<_> = (told.sightings.iter().take(3))
            .map(|s| format!("{} {}", s.name, ago(s.age_minutes)))
            .collect();
        let more = told.sightings.len() - seen.len();
        if more > 0 {
            seen.push(format!("{more} more"));
        }
        if seen.is_empty() {
            seen.push("Nobody".into());
        }
        Some(seen.join(", ") + " · Not told yet")
    }

    /// Say it when somebody comes with news. Whoever only keeps an eye on
    /// someone from where reports are handed in says so once.
    pub(super) fn tell_news(&mut self) {
        let heard = std::mem::take(&mut self.reports.heard);
        self.catch_up();
        let fresh =
            |s: &Sighting| (heard.get(&s.who)).is_none_or(|then| s.seen.since(then.lived) >= NEWS);
        let Ok(told) = self.live.cache.told(None, None) else {
            return;
        };
        let news: Vec<_> = told.sightings.into_iter().filter(fresh).collect();
        if let Some(first) = news.first() {
            self.note(format!(
                "{} tells: {} {} seen {}",
                first.by_name,
                who(&news),
                were(&news),
                ago(first.age_minutes)
            ));
        }
    }

    /// Take what the valley knows as heard, as after a load.
    pub(super) fn catch_up(&mut self) {
        let told = self.live.cache.told(None, None);
        self.reports.heard = (told.into_iter().flat_map(|told| told.sightings))
            .map(|s| (s.who, s.seen))
            .collect();
    }

    /// The Overlays drawer's way to it.
    pub(super) fn reports_row(&self, ui: &mut Ui) -> Option<Control> {
        let shown = self.reports.shown;
        let row = ui.selectable_label(shown, "Reported ground");
        let row = row.on_hover_text("Dark ground is what nobody has told of");
        (row.clicked()).then_some(Control::Reports { shown: !shown })
    }

    /// Who was seen where, by whom, and what the shades of the map mean.
    pub(super) fn sightings_list(&self, ui: &mut Ui) {
        let small = |text: String| egui::RichText::new(text).size(crate::viewer::hud::SMALL);
        let groups = self.groups();
        for group in groups.iter().take(LINES) {
            let s = &group[0];
            let told = s.reported.map_or(0, |r| r.minute);
            ui.label(small(format!(
                "{} · Seen {} by {} · Told {} · {}",
                who(group),
                hour(s.seen.minute),
                s.by_name,
                hour(told),
                ago(s.age_minutes)
            )));
        }
        if groups.len() > LINES {
            ui.label(small(format!("{} more", groups.len() - LINES)));
        }
        let ground = match self.live.cache.territory().any() {
            true => "Dark ground · Nobody has told of it",
            false => "Nobody has reported on any ground yet",
        };
        ui.label(small(ground.into()).color(MUTED));
    }

    /// The map's ground by who has told of it. Until anyone has, the map
    /// stays as it is.
    pub(super) fn paint_reports(&self, p: &egui::Painter, map: Rect) {
        let land = self.live.cache.territory();
        if land.any() {
            shade(p, map, &land, |at| self.on_map(map, at.as_vec2()), 1.);
        }
    }

    /// The same on the ground of the scene, while the overlay is on.
    pub(super) fn paint_reported(&self, p: &egui::Painter, rect: Rect, camera: Camera) {
        if !self.reports.shown {
            return;
        }
        let size = Vec2::from(<[f32; 2]>::from(rect.size()));
        let size = size / Vec2::from(camera.size.map(|n| n as f32));
        let on = |at: DVec2| {
            let y = self.live.cache.rest(at).unwrap_or(camera.target_y);
            let at = camera.project(Vec3::new(at.x as f32, y, at.y as f32)) * size;
            rect.min + egui::vec2(at.x, at.y)
        };
        shade(p, rect, &self.live.cache.territory(), on, 2.);
    }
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

/// Shade every square by how long ago it was told of, and draw the line
/// around what was told of at all.
fn shade(p: &egui::Painter, rect: Rect, land: &Territory, on: impl Fn(DVec2) -> Pos2, line: f32) {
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
    p.add(mesh);
    for i in 0..land.ages.len() {
        let a = i / land.across * row + i % land.across;
        let differs = |j: usize| land.ages[i].is_some() != land.ages[j].is_some();
        let west = !i.is_multiple_of(land.across) && differs(i - 1);
        let north = i >= land.across && differs(i - land.across);
        for (edge, b) in [(west, a + row), (north, a + 1)] {
            let ends = [spots[a], spots[b]];
            if edge && rect.intersects(Rect::from_two_pos(ends[0], ends[1])) {
                p.line_segment(ends, Stroke::new(line, EDGE));
            }
        }
    }
}

/// An eye, paler the longer ago it saw.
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

#[cfg(test)]
mod tests {
    #[test]
    fn an_age_reads_as_hours_and_minutes() {
        let read = [0, 35, 60, 105, 1500].map(super::ago);
        let said = [
            "just now",
            "35 min ago",
            "1 h ago",
            "1 h 45 min ago",
            "1 d 1 h ago",
        ];
        assert_eq!(read, said);
    }
}
