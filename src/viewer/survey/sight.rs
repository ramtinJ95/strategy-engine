//! The ground someone sees, laid over the valley. It is worked out beside
//! the frames and shown as it comes: the last answer stays until the next.
use super::egui::{self, Color32, Pos2, Rect, Shape, Stroke};
use super::{
    Survey, Ui,
    controls::{Control, Stage},
};
use crate::{
    Camera,
    regions::sight::{Answer, Question, Viewer},
    sight::{Look, View},
};
use glam::{DVec2, Vec2, Vec3};
use serde::Serialize;
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

/// Things that hide less than this many square metres are not outlined.
const OUTLINED: u32 = 60;

struct Watch {
    viewer: Viewer,
    shown: Option<Answer>,
    asked: Option<Receiver<Result<Option<Answer>, String>>>,
    /// Views taken since the overlay came on.
    drawn: u32,
}

#[derive(Default)]
pub(super) struct Sight(Option<Watch>);

/// The overlay as a reply has it: square metres by look, who is in reach,
/// and what hides most.
#[derive(Serialize)]
pub(in crate::viewer) struct Shown<'a> {
    viewer: &'a Viewer,
    name: String,
    eye: glam::DVec3,
    seen_m2: usize,
    hidden_m2: usize,
    dark_m2: usize,
    unknown_m2: usize,
    people: &'a std::collections::BTreeMap<crate::PersonId, Look>,
    hiding: Vec<(&'a str, u32)>,
    /// Views taken since the overlay came on.
    drawn: u32,
    /// Milliseconds spent reading the ground, and looking.
    took_ms: [f64; 2],
}

/// The answer to one typed question.
#[derive(Serialize)]
pub(in crate::viewer) struct Told<'a> {
    #[serde(flatten)]
    all: Option<Shown<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    point: Option<&'a crate::sight::Sighting>,
}

impl Survey {
    fn sight_name(&self, viewer: &Viewer) -> String {
        match viewer {
            Viewer::Person(id) => {
                let trial = self.live.cache.delivery();
                match trial.and_then(|t| t.seat(id)) {
                    Some(_) => self.carrier_called(id),
                    None => (self.live.cache.name(id)).map_or("Someone".into(), Into::into),
                }
            }
            Viewer::Tower(id) => self.site_name(id),
        }
    }

    fn told<'a>(&self, answer: &'a Answer, drawn: u32) -> Option<Shown<'a>> {
        let view = answer.view.as_ref()?;
        let hiding = view.blockers.iter().filter(|b| b.cells >= OUTLINED);
        Some(Shown {
            viewer: answer.question.viewer(),
            name: self.sight_name(answer.question.viewer()),
            eye: answer.eye,
            seen_m2: view.area(Look::Seen),
            hidden_m2: view.area(Look::Hidden),
            dark_m2: view.area(Look::Dark),
            unknown_m2: view.area(Look::Unknown),
            people: &answer.people,
            hiding: hiding.take(8).map(|b| (&*b.id, b.cells)).collect(),
            drawn,
            took_ms: answer.took.map(|t| t.as_secs_f64() * 1e3),
        })
    }

    pub(super) fn sighted(&self) -> Option<&Viewer> {
        self.sight.0.as_ref().map(|w| &w.viewer)
    }

    /// Lay what this one sees on the ground, or take it off again.
    pub(super) fn sight_button(&self, ui: &mut Ui, viewer: Viewer) -> Option<Control> {
        let on = self.sighted() == Some(&viewer);
        let button = egui::Button::new("Show what they see").selected(on);
        let button = ui.add(button);
        let clicked = button
            .on_hover_text("Lit ground is seen · Shaded is hidden · Blue is too dark")
            .clicked();
        clicked.then(|| Control::Sight {
            viewer: (!on).then_some(viewer),
        })
    }

    /// The Overlays drawer's way to it: whoever is picked, or shown.
    pub(super) fn sight_row(&self, ui: &mut Ui) -> Option<Control> {
        let tower = |id: &String| {
            let site = self.live.cache.loaded_site(id)?;
            site.tower().then(|| Viewer::Tower(id.clone()))
        };
        let person = || Some(Viewer::Person(self.person(self.carrier()?)?.clone()));
        let picked = self.selected.as_ref().and_then(tower).or_else(person);
        let Some(viewer) = picked.or_else(|| self.sighted().cloned()) else {
            let row = egui::Button::selectable(false, "Sight");
            ui.add_enabled(false, row)
                .on_disabled_hover_text("Pick a person or a tower first");
            return None;
        };
        let on = self.sighted() == Some(&viewer);
        let label = format!("What {} sees", self.sight_name(&viewer));
        let clicked = ui.selectable_label(on, label).clicked();
        clicked.then(|| Control::Sight {
            viewer: (!on).then_some(viewer),
        })
    }

    pub fn sight_state(&self) -> Option<Shown<'_>> {
        let watch = self.sight.0.as_ref()?;
        self.told(watch.shown.as_ref()?, watch.drawn)
    }

    /// Lay what someone sees on the ground, or take it off with None.
    pub(super) fn watch(&mut self, viewer: Option<Viewer>) -> Result<(), String> {
        let Some(viewer) = viewer else {
            self.sight.0 = None;
            return Ok(());
        };
        let question = self.live.cache.sight_question(&viewer, None)?;
        let here = match &viewer {
            Viewer::Person(_) => true,
            Viewer::Tower(id) => self.live.cache.has_tower(id)?,
        };
        let question = question.filter(|_| here).ok_or_else(|| viewer.missing())?;
        self.sight.0 = Some(Watch {
            viewer,
            shown: None,
            asked: Some(self.live.cache.ask_sight(question)?),
            drawn: 0,
        });
        Ok(())
    }

    /// Ask one typed question and wait for its answer.
    pub fn ask_sight(
        &mut self,
        viewer: &Viewer,
        at: Option<[f64; 2]>,
        height: Option<f64>,
    ) -> Result<serde_json::Value, String> {
        let at = at.map(|at| (DVec2::from(at), height));
        let answer = self.live.cache.sight(viewer, at)?;
        let told = Told {
            all: self.told(&answer, 1),
            point: answer.point.as_ref(),
        };
        serde_json::to_value(told).map_err(|e| e.to_string())
    }

    /// Take the view that is done, waiting for it until `end` if given, and
    /// ask for the next if anything changed. Whether one is on its way. The
    /// view ends with whoever looked; the edit that took them has the notice.
    pub(super) fn poll_sight(&mut self, end: Option<Instant>) -> bool {
        let Some(watch) = &mut self.sight.0 else {
            return false;
        };
        if let Some(rx) = &watch.asked {
            let wait = end.map_or(Duration::ZERO, |end| {
                end.saturating_duration_since(Instant::now())
            });
            match rx.recv_timeout(wait) {
                Err(RecvTimeoutError::Timeout) => return true,
                Ok(Ok(None)) => {
                    self.sight.0 = None;
                    return false;
                }
                Ok(Ok(Some(answer))) => {
                    watch.asked = None;
                    watch.drawn += 1;
                    watch.shown = Some(answer);
                }
                Ok(Err(error)) => {
                    self.live.error = Some(error);
                    self.sight.0 = None;
                    return false;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.live.error = Some("The view of the land stopped".into());
                    self.sight.0 = None;
                    return false;
                }
            }
        }
        // The storage owner may already hold the edit on its way.
        if self.live.preparing() {
            return true;
        }
        let asked = self.live.cache.sight_question(&watch.viewer, None);
        let Some(asked) = asked.transpose() else {
            self.sight.0 = None;
            return false;
        };
        let asked = asked.and_then(|now| {
            let shown = watch.shown.as_ref();
            if shown.is_some_and(|a| a.question.covers(&now)) {
                return Ok(None);
            }
            self.live.cache.ask_sight(now).map(Some)
        });
        match asked {
            Ok(asked) => watch.asked = asked,
            Err(error) => {
                self.live.error = Some(error);
                self.sight.0 = None;
                return false;
            }
        }
        watch.asked.is_some()
    }

    /// Whether the view shown is of this layout. One that only lags a walker
    /// by a step counts.
    pub(super) fn sight_settled(&self) -> bool {
        let Some(watch) = &self.sight.0 else {
            return true;
        };
        let now = self.live.cache.sight_question(&watch.viewer, None);
        let shown = watch.shown.as_ref().map(|a| &a.question);
        shown
            .zip(now.ok().flatten())
            .is_some_and(|(a, now): (&Question, _)| {
                a.stands(&now) && (self.playback.playing() || a.covers(&now))
            })
    }

    pub(super) fn paint_sight(&self, p: &egui::Painter, rect: Rect, camera: Camera) {
        let Some((view, answer)) = (self.sight.0.as_ref())
            .and_then(|w| w.shown.as_ref())
            .and_then(|a| Some((a.view.as_ref()?, a)))
        else {
            return;
        };
        // The camera is orthographic: one frame of axes places every corner.
        let size = Vec2::from(<[f32; 2]>::from(rect.size()));
        let size = size / Vec2::from(camera.size.map(|n| n as f32));
        let place = |at| Vec2::from(<[f32; 2]>::from(rect.min)) + camera.project(at) * size;
        let start = place(Vec3::ZERO);
        let [x, y, z] = Vec3::AXES.map(|axis| place(axis) - start);
        let on = |at: Vec3| {
            let at: Vec2 = start + x * at.x + y * at.y + z * at.z;
            Pos2::from(at.to_array())
        };
        p.add(ground(view, rect, on));
        for (edge, color) in edges(view, on) {
            if rect.intersects(Rect::from_two_pos(edge[0], edge[1])) {
                p.line_segment(edge, Stroke::new(2., color));
            }
        }
        for hides in view.blockers.iter().filter(|b| b.cells >= OUTLINED) {
            let (a, b) = (hides.plan.min.as_vec2(), hides.plan.max.as_vec2());
            let y = view.level((hides.plan.min + hides.plan.max) * 0.5);
            let corners = [[a.x, a.y], [b.x, a.y], [b.x, b.y], [a.x, b.y]];
            let corners = corners.map(|[x, z]| on(Vec3::new(x, y + 0.1, z)));
            if rect.intersects(Rect::from_points(&corners)) {
                let stroke = Stroke::new(2., BLOCKER);
                p.add(Shape::closed_line(corners.to_vec(), stroke));
            }
        }
        let eye = on(answer.eye.as_vec3());
        p.circle(eye, 6., SEEN, Stroke::new(2., super::INK));
    }
}

/// Only seen ground keeps its look, inside a line. The shades are plain black,
/// which can never lighten what they lie on: deep over hidden ground, thinner
/// over ground too far away. What is only too dark to make out is blue.
const SEEN: Color32 = Color32::from_rgb(255, 232, 120);
const HIDDEN: Color32 = Color32::from_black_alpha(150);
const DARK: Color32 = Color32::from_rgba_premultiplied(18, 44, 110, 130);
const FAR: Color32 = Color32::from_black_alpha(105);
const REACH: Color32 = Color32::from_rgb(150, 156, 160);
const BLOCKER: Color32 = Color32::from_rgb(232, 122, 60);

/// Further than any picture of the valley reaches, in metres.
const PAST: f32 = 1e4;

/// Everything on the picture that is not seen, coloured by why.
fn ground(view: &View, rect: Rect, on: impl Fn(Vec3) -> Pos2) -> egui::Mesh {
    let rows = view.looks.len() / view.across;
    let row = view.across + 1;
    let spots: Vec<Pos2> = (0..row * (rows + 1))
        .map(|i| on(view.corner([i % row, i / row])))
        .collect();
    let mut mesh = egui::Mesh::default();
    let mut shade = |corners: [Pos2; 4], color| {
        if rect.intersects(Rect::from_points(&corners)) {
            let first = mesh.vertices.len() as u32;
            for at in corners {
                mesh.colored_vertex(at, color);
            }
            mesh.add_triangle(first, first + 1, first + 3);
            mesh.add_triangle(first, first + 3, first + 2);
        }
    };
    for (i, look) in view.looks.iter().enumerate() {
        let color = match look {
            Look::Seen => continue,
            Look::Hidden => HIDDEN,
            Look::Dark => DARK,
            Look::Far | Look::Unknown => FAR,
        };
        let a = i / view.across * row + i % view.across;
        shade([a, a + 1, a + row, a + row + 1].map(|i| spots[i]), color);
    }
    // What lies past the cells is too far as well: draw their rim out over
    // the rest of the picture.
    let out = [Vec3::X, Vec3::Z].map(|axis| on(axis * PAST) - on(Vec3::ZERO));
    let (last, below) = (view.across, rows * row);
    let sides = [
        (0, 1, last, -out[1]),
        (below, 1, last, out[1]),
        (0, row, rows, -out[0]),
        (last, row, rows, out[0]),
    ];
    for (from, step, count, out) in sides {
        for i in 0..count {
            let [a, b] = [i, i + 1].map(|i| spots[from + i * step]);
            shade([a, b, a + out, b + out], FAR);
        }
    }
    for (corner, x, z) in [
        (0, -out[0], -out[1]),
        (last, out[0], -out[1]),
        (below, -out[0], out[1]),
        (below + last, out[0], out[1]),
    ] {
        let at = spots[corner];
        shade([at, at + x, at + z, at + x + z], FAR);
    }
    mesh
}

/// The line around what is seen, and the one where the eye's reach ends.
fn edges(view: &View, on: impl Fn(Vec3) -> Pos2) -> Vec<([Pos2; 2], Color32)> {
    let line = |a: usize, b: usize| {
        let [a, b] = [view.looks[a], view.looks[b]];
        match (a == b, a == Look::Seen || b == Look::Seen) {
            (true, _) => None,
            (_, true) => Some(SEEN),
            _ => (a == Look::Far || b == Look::Far).then_some(REACH),
        }
    };
    let mut edges = Vec::new();
    for i in 0..view.looks.len() {
        let (x, z) = (i % view.across, i / view.across);
        let mut add = |to: [usize; 2], color| {
            edges.push(([[x, z], to].map(|c| on(view.corner(c))), color));
        };
        if let Some(color) = (x > 0).then(|| line(i, i - 1)).flatten() {
            add([x, z + 1], color);
        }
        if let Some(color) = (z > 0).then(|| line(i, i - view.across)).flatten() {
            add([x + 1, z], color);
        }
    }
    edges
}
