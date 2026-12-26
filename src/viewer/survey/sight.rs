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

const OUTLINED: u32 = 60;

type SightMeshKey = (Camera, [u32; 4], u32);

struct SightMesh {
    mesh: egui::Mesh,
    edges: Vec<([Pos2; 2], Color32)>,
    blockers: Vec<[Pos2; 4]>,
    eye: Pos2,
}

struct Watch {
    viewer: Viewer,
    shown: Option<Answer>,
    asked: Option<Receiver<Result<Option<Answer>, String>>>,
    drawn: u32,
    cached: Option<(SightMeshKey, SightMesh)>,
}

#[derive(Default)]
pub(super) struct Sight(Option<Watch>);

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
    drawn: u32,
    took_ms: [f64; 2],
}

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
            Viewer::Person(id) => self.carrier_called(id),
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

    pub(super) fn sight_row(&self, ui: &mut Ui) -> Option<Control> {
        let tower = |id: &String| {
            let site = self.live.cache.loaded_site(id)?;
            site.tower().then(|| Viewer::Tower(id.clone()))
        };
        let person = || Some(Viewer::Person(self.person(self.carrier()?)?.clone()));
        let picked = self.selected_site().and_then(tower).or_else(person);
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
            cached: None,
        });
        Ok(())
    }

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
                    watch.cached = None;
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

    pub(super) fn paint_sight(&mut self, p: &egui::Painter, rect: Rect, camera: Camera) {
        let Some(watch) = self.sight.0.as_mut() else {
            return;
        };
        let Some((view, answer)) = watch
            .shown
            .as_ref()
            .and_then(|a| Some((a.view.as_ref()?, a)))
        else {
            return;
        };
        let key = (
            camera,
            [
                rect.min.x.to_bits(),
                rect.min.y.to_bits(),
                rect.max.x.to_bits(),
                rect.max.y.to_bits(),
            ],
            watch.drawn,
        );
        if watch.cached.as_ref().is_none_or(|(k, _)| *k != key) {
            // The camera is orthographic: one frame of axes places every corner.
            let projector = crate::viewer::geometry::ViewportProjector::new(camera, rect);
            let place = |at| {
                let p = projector.at(at);
                Vec2::new(p.x, p.y)
            };
            let start = place(Vec3::ZERO);
            let [x, y, z] = Vec3::AXES.map(|axis| place(axis) - start);
            let on = |at: Vec3| {
                let at: Vec2 = start + x * at.x + y * at.y + z * at.z;
                Pos2::from(at.to_array())
            };
            let mesh = ground(view, rect, on);
            let edges = edges(view, on)
                .into_iter()
                .filter(|(edge, _)| rect.intersects(Rect::from_two_pos(edge[0], edge[1])))
                .collect();
            let blockers = view
                .blockers
                .iter()
                .filter(|b| b.cells >= OUTLINED)
                .filter_map(|hides| {
                    let (a, b) = (hides.plan.min.as_vec2(), hides.plan.max.as_vec2());
                    let y = view.level((hides.plan.min + hides.plan.max) * 0.5);
                    let corners = [[a.x, a.y], [b.x, a.y], [b.x, b.y], [a.x, b.y]];
                    let corners = corners.map(|[x, z]| on(Vec3::new(x, y + 0.1, z)));
                    rect.intersects(Rect::from_points(&corners))
                        .then_some(corners)
                })
                .collect();
            let eye = on(answer.eye.as_vec3());
            watch.cached = Some((
                key,
                SightMesh {
                    mesh,
                    edges,
                    blockers,
                    eye,
                },
            ));
        }
        let (_, cached) = watch.cached.as_ref().expect("just cached");
        p.add(cached.mesh.clone());
        for &(edge, color) in &cached.edges {
            p.line_segment(edge, Stroke::new(2., color));
        }
        let stroke = Stroke::new(2., BLOCKER);
        for corners in &cached.blockers {
            p.add(Shape::closed_line(corners.to_vec(), stroke));
        }
        p.circle(cached.eye, 6., SEEN, Stroke::new(2., super::INK));
    }
}

const SEEN: Color32 = Color32::from_rgb(255, 232, 120);
const HIDDEN: Color32 = Color32::from_black_alpha(150);
const DARK: Color32 = Color32::from_rgba_premultiplied(18, 44, 110, 130);
const FAR: Color32 = Color32::from_black_alpha(105);
const REACH: Color32 = Color32::from_rgb(150, 156, 160);
const BLOCKER: Color32 = Color32::from_rgb(232, 122, 60);

const PAST: f32 = 1e4;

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
