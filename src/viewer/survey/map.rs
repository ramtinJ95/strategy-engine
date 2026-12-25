//! The Map panel: the land with its river and roads, and the places a
//! player can go by name. Places are read off the live layout, so an edit
//! or another valley lists what stands there now.
use super::{INK, Rect, Survey, Ui, controls::Stage, egui, groups::Pressing};
use crate::{
    traffic::{State, TrafficStatus},
    viewer::{hud::SMALL, navigation::Over},
};
use egui::Color32;
use glam::{DVec2, Vec2};

pub(super) const WHOLE: &str = "Whole valley";
pub(super) const SETTLEMENT: &str = "Settlement";
/// A comparison's one view of its own.
const EVERY: &str = "Every kit";
/// The widest map and the list beside it, in points.
const SIDE: f32 = 320.;
const LIST: f32 = 128.;
const GAP: f32 = 12.;
pub(super) const ROAD: Color32 = Color32::from_rgb(232, 206, 158);
/// A name under the pointer.
pub(super) const UNDER: Color32 = Color32::from_rgb(32, 99, 90);

/// The panel's width in a scene this wide: the whole map, or as much of it
/// as leaves the selection card its place.
pub(super) fn width(scene: f32) -> f32 {
    let room = scene - super::hud::CARD_WIDTH - 8. - 2. * super::hud::PAD;
    room.clamp(200. + GAP + LIST, SIDE + GAP + LIST)
}

/// Where a place shows on the map, what clicking it does, and its name.
pub(super) type Mark = (Rect, String, String);

/// What stands at a place, for the controls that select it.
pub(super) enum Thing {
    Site(String),
    Road(String),
    Carrier(crate::PersonId),
    Ground,
}

/// Why nothing passes or gets done at a place, as the engine reports it.
pub(super) enum Sign {
    Closed,
    /// It broke, and lets through who could not pass before.
    Breached,
    /// Work waits here for this good.
    Short(String),
    /// Work waits here for this person.
    Waits(String),
    /// It goes on by itself. What happens now.
    Goes(String),
    /// It cannot go on, for this reason.
    Blocked(String),
    /// Someone was seen here, so long ago. `faded` is 1 once that is old.
    Seen {
        age: String,
        faded: f32,
    },
}

/// Somewhere to go: its player name and the view that shows it.
pub(super) struct Place {
    pub name: String,
    pub at: Vec2,
    /// Metres of ground the view of it spans.
    pub span: f32,
    pub thing: Thing,
    pub sign: Option<Sign>,
}

/// Half the side of a square around each point that meets no other's, at
/// most `most`.
pub(super) fn apart(points: &[egui::Pos2], most: f32) -> Vec<f32> {
    let gap = |i: usize, j: usize| {
        let d = (points[i] - points[j]).abs();
        0.5 * d.x.max(d.y)
    };
    (0..points.len())
        .map(|i| {
            let others = (0..points.len()).filter(|&j| j != i);
            others.map(|j| gap(i, j)).fold(most, f32::min)
        })
        .collect()
}

/// The point halfway along a line.
fn halfway(line: &[DVec2]) -> Option<DVec2> {
    let length = |e: &[DVec2]| e[0].distance(e[1]);
    let mut left = 0.5 * line.windows(2).map(length).sum::<f64>();
    for edge in line.windows(2) {
        let long = length(edge);
        if left <= long && long > 0. {
            return Some(edge[0].lerp(edge[1], left / long));
        }
        left -= long;
    }
    line.last().copied()
}

impl Place {
    /// One of several buildings of its kind, as House 3. These give way
    /// where there is no room for all. A crossing never does.
    pub fn minor(&self) -> bool {
        !self.breached()
            && matches!(self.thing, Thing::Site(_))
            && self.name.ends_with(|c: char| c.is_ascii_digit())
    }

    pub fn breached(&self) -> bool {
        matches!(self.sign, Some(Sign::Breached))
    }

    /// Who gets room for a name first, from 0: a breach, then what else is
    /// wrong now, then what was seen some time ago, then plain names.
    pub fn rank(&self) -> u8 {
        match &self.sign {
            Some(Sign::Breached) => 0,
            Some(Sign::Seen { .. }) => 2,
            Some(_) => 1,
            None => 3,
        }
    }

    /// The name and what is wrong there.
    pub fn label(&self) -> String {
        match &self.sign {
            None => self.name.clone(),
            Some(Sign::Closed) => format!("{} · closed", self.name),
            Some(Sign::Breached) => format!("{} · broken open", self.name),
            Some(Sign::Blocked(why)) => format!("{} · {why}", self.name),
            Some(Sign::Waits(why)) => format!("{} · {why}", self.name),
            Some(Sign::Goes(now)) => format!("{} · {now}", self.name),
            Some(Sign::Seen { age, .. }) => format!("{} · {age}", self.name),
            Some(Sign::Short(good)) => format!("{} · needs {good}", self.name),
        }
    }
}

impl Survey {
    /// Every named building, gate, bridge and stair, minor buildings last.
    pub(super) fn places(&self) -> Vec<Place> {
        if !self.kits.is_empty() {
            let place = |kit: &crate::showcase::Exhibit| Place {
                name: kit.name.clone(),
                at: kit.at.as_vec2(),
                span: 14. + 1.4 * kit.size.max_element() as f32,
                thing: match self.live.roads.lines.contains_key(&kit.id) {
                    true => Thing::Road(kit.id.clone()),
                    false => Thing::Site(kit.id.clone()),
                },
                sign: None,
            };
            return self.kits.iter().map(place).collect();
        }
        let buildings = self.live.buildings().map(|(id, at)| (id, at, 32.));
        let gates = self.live.gates().map(|(id, at)| (id, at, 40.));
        let mut places: Vec<_> = (buildings.chain(gates))
            .map(|(id, at, span)| Place {
                name: self.site_name(id),
                at: at.as_vec2(),
                span,
                thing: Thing::Site(id.to_owned()),
                sign: self.sign(id),
            })
            .collect();
        places.extend(self.crossings());
        places.extend(self.breaches());
        places.sort_by_key(Place::minor);
        places
    }

    /// Every breach that is no place of its own, as a gate is. Several in one
    /// line are numbered.
    fn breaches(&self) -> Vec<Place> {
        let roads = &self.live.roads;
        let mut places: Vec<Place> = Vec::new();
        for (id, at) in &roads.breached {
            if roads.gates.contains_key(id) {
                continue;
            }
            let name = self.barrier_name(id);
            let named = |n: usize| match n {
                1 => name.clone(),
                n => format!("{name} ({n})"),
            };
            let free = |name: &String| places.iter().all(|p| p.name != *name);
            let name = (1..).map(named).find(free).expect("a free number");
            places.push(Place {
                name,
                at: at.as_vec2(),
                span: 40.,
                thing: Thing::Site(id.clone()),
                sign: self.sign(id),
            });
        }
        places
    }

    /// The breaches the player has not looked at yet, a line for each.
    pub(super) fn unseen_breaches(&self) -> Vec<Pressing> {
        let looked = &self.hud.looked;
        if self
            .live
            .roads
            .breached
            .keys()
            .all(|id| looked.contains(id))
        {
            return Vec::new();
        }
        let places = self.places().into_iter().filter(Place::breached);
        let line = |place: Place| {
            let Thing::Site(id) = &place.thing else {
                return None;
            };
            let unseen = !looked.contains(id);
            unseen.then(|| Pressing {
                marks: Vec::new(),
                text: "Broken open · Anyone can pass".into(),
                go: self.show_site(id),
                place: place.name,
            })
        };
        places.filter_map(line).collect()
    }

    /// Every bridge and stair. It stands for the road it carries.
    pub(super) fn crossings(&self) -> Vec<Place> {
        let roads = &self.live.roads;
        let carried = |at: DVec2| {
            let on = |line: &[DVec2]| crate::routes::closest(at, line).distance(at) < 0.5;
            roads.lines.iter().find(|(_, line)| on(line)).map(|r| r.0)
        };
        let mut crossings = Vec::new();
        for (kind, steps) in [("Bridge", false), ("Stairs", true)] {
            let decks = self.live.cache.decks().iter();
            let decks: Vec<_> = decks.filter(|d| d.is_steps() == steps).collect();
            crossings.extend(decks.iter().enumerate().map(|(i, d)| {
                Place {
                    name: match decks.len() {
                        1 => kind.into(),
                        _ => format!("{kind} {}", i + 1),
                    },
                    at: d.a.midpoint(d.b).as_vec2(),
                    span: 24. + d.len() as f32,
                    thing: carried(d.a.midpoint(d.b))
                        .map_or(Thing::Ground, |id| Thing::Road(id.clone())),
                    sign: carried(d.a.midpoint(d.b))
                        .filter(|id| roads.closed_road.as_ref() == Some(*id))
                        .map(|_| Sign::Closed),
                }
            }));
        }
        crossings
    }

    /// What the engine reports stopped at a building or gate.
    fn sign(&self, id: &str) -> Option<Sign> {
        if self.live.roads.breached.contains_key(id) {
            return Some(Sign::Breached);
        }
        if self.live.roads.gates.get(id) == Some(&true) {
            return Some(Sign::Closed);
        }
        if let Some(good) = self.short_of(id) {
            return Some(Sign::Short(good.to_owned()));
        }
        let t = self.live.cache.delivery()?;
        let board = t.supply.as_ref()?;
        let short = || match t.carriers_short(id) {
            0 => None,
            1 => Some(Sign::Waits("1 carrier short".into())),
            n => Some(Sign::Waits(format!("{n} carriers short"))),
        };
        let Some(job) = super::super::playback::station_at(id, t) else {
            return short();
        };
        if let Some(missing) =
            super::super::playback::missing_hands(job, t, |id| self.person_name(id))
        {
            return Some(Sign::Waits(missing));
        }
        let item = job.missing(&board.stock);
        item.filter(|_| t.status == TrafficStatus::Shortage)
            .map(|item| Sign::Short(item.good.clone()))
            .or_else(short)
    }

    /// Every place, and what else needs finding: a selection that is no
    /// place of its own, the closed road and carriers that cannot pass.
    pub(super) fn spots(&self) -> Vec<Place> {
        let roads = &self.live.roads;
        let mut spots = Vec::new();
        let road = |id: &String, sign| {
            let at = halfway(roads.lines.get(id)?)?;
            Some(Place {
                name: self.road_name(id),
                at: at.as_vec2(),
                span: 48.,
                thing: Thing::Road(id.clone()),
                sign,
            })
        };
        // A closed gate says so itself, and a crossing speaks for its road.
        let places = self.places();
        let told = |id: &String| {
            let is = |p: &Place| matches!(&p.thing, Thing::Road(road) if road == id);
            roads.gates.contains_key(id) || places.iter().any(is)
        };
        let closed = roads.closed_road.as_ref();
        let selected = roads.selected.as_ref().filter(|id| Some(*id) != closed);
        for (id, sign) in [(closed, Some(Sign::Closed)), (selected, None)] {
            let id = id.filter(|id| !told(id));
            spots.extend(id.and_then(|id| road(id, sign)));
        }
        if let Some(id) = &self.selected
            && !(places.iter()).any(|p| matches!(&p.thing, Thing::Site(s) if s == id))
            && let Some(site) = self.live.cache.loaded_site(id)
        {
            spots.push(Place {
                name: self.site_name(id),
                at: site.center.as_vec2(),
                span: 32.,
                thing: Thing::Site(id.clone()),
                sign: None,
            });
        }
        // Whom the player picked, unless they are stopped and named below.
        let blocked = |a: &crate::traffic::Agent| a.state == State::Blocked;
        let delivery = self.live.cache.delivery();
        if let Some(id) = self.carrier()
            && delivery.is_some_and(|t| t.agents.get(id).is_some_and(|a| !blocked(a)))
            && let Some(person) = self.person(id)
            && let Some(at) = self.carrier_at(id)
        {
            spots.push(Place {
                name: self.carrier_name(id),
                at,
                span: 32.,
                thing: Thing::Carrier(person.clone()),
                sign: None,
            });
        }
        let agents = self
            .live
            .cache
            .delivery()
            .into_iter()
            .flat_map(|t| &t.agents);
        spots.extend(agents.enumerate().filter_map(|(i, a)| {
            let at = a.position.filter(|_| blocked(a))?;
            Some(Place {
                name: self.carrier_name(i),
                at: glam::vec2(at.x as f32, at.z as f32),
                span: 32.,
                thing: Thing::Carrier(a.person.clone()?),
                sign: Some(Sign::Blocked("blocked".into())),
            })
        }));
        // A crew off the roads that lets another through, and one that is
        // stopped, say so where they are.
        for (id, by) in delivery.iter().flat_map(|t| t.let_through()) {
            let sign = Sign::Waits(format!("waits for {} to pass", self.carrier_name(by)));
            spots.extend(self.crew_spot(id, sign));
        }
        let stopped = |t: &crate::Traffic, id| t.crew_ahead(id).is_some_and(|a| a.stopped);
        if let Some(t) = delivery {
            for id in (0..t.agents.len()).filter(|&id| stopped(t, id)) {
                spots.extend(self.crew_spot(id, Sign::Blocked("no way on".into())));
            }
        }
        spots.extend(self.work_places());
        spots.extend(self.last_seen());
        spots.extend(places);
        spots
    }

    fn crew_spot(&self, id: usize, sign: Sign) -> Option<Place> {
        Some(Place {
            name: self.carrier_name(id),
            at: self.carrier_at(id)?,
            span: 32.,
            thing: Thing::Carrier(self.person(id)?.clone()),
            sign: Some(sign),
        })
    }

    /// The square of land the map shows: its middle and side in metres.
    /// It opens on the valley, and the player can move and zoom it.
    pub(super) fn window(&self) -> (Vec2, f32) {
        let land = self.live.cache.side() as f32;
        if self.hud.debug_map {
            return (Vec2::ZERO, land);
        }
        let (at, side) = self.hud.map.unwrap_or_else(|| {
            let [min, max] = self.extent();
            let size = max - min;
            ((min + max) * 0.5, 1.12 * size.x.max(size.y))
        });
        let side = side.clamp(48., land);
        let room = Vec2::splat(0.5 * (land - side));
        (at.clamp(-room, room), side)
    }

    /// Wheel over the map zooms it at the pointer, a drag moves it.
    pub(super) fn move_map(&mut self, response: &egui::Response) {
        let factor = self.navigation.wheel.zoom(Over::Map, response);
        let map = response.rect;
        let (at, side) = self.window();
        let drag = response.drag_delta() * (side / map.width());
        let mut next = (at - Vec2::new(drag.x, drag.y), side);
        if let Some(pointer) = response.hover_pos() {
            let land = self.live.cache.side() as f32;
            let wide = (side * factor).clamp(48., land);
            let off = (pointer - map.center()) / map.width() * (side - wide);
            next = (next.0 + Vec2::new(off.x, off.y), wide);
        }
        if next != (at, side) && !self.hud.debug_map {
            self.hud.map = Some(next);
            self.hud.map = Some(self.window());
        }
    }

    /// Where a point of the land lies on the map drawn in `map`.
    pub(super) fn on_map(&self, map: Rect, at: Vec2) -> egui::Pos2 {
        let (middle, side) = self.window();
        let off = (at - middle) * (map.width() / side);
        map.center() + egui::vec2(off.x, off.y)
    }

    /// The ground that makes this valley: its river, roads and places.
    /// Bare land has none and shows its whole side.
    pub(super) fn extent(&self) -> [Vec2; 2] {
        let kits = (self.kits.iter())
            .map(|kit| [-0.5, 0.5].map(|side| (kit.at + kit.size * side).as_vec2()));
        if let Some([min, max]) = kits.reduce(|[a, b], [c, d]| [a.min(c), b.max(d)]) {
            return [min - 2., max + 2.];
        }
        let half = 0.5 * self.live.cache.side() as f32;
        let river = self.live.cache.overview().river.into_iter().flatten();
        let roads = self.live.roads.lines.values().flat_map(|r| r.iter());
        let points = river
            .chain(roads.map(|p| p.as_vec2()))
            .chain(self.live.buildings().map(|(_, at)| at.as_vec2()))
            .chain(self.live.gates().map(|(_, at)| at.as_vec2()));
        points
            .fold(None, |bounds, p| {
                let [min, max] = bounds.unwrap_or([p, p]);
                Some([min.min(p), max.max(p)])
            })
            .map_or([Vec2::splat(-half), Vec2::splat(half)], |[min, max]| {
                [min - 8., max + 8.]
            })
    }

    /// Go to a place by name and put the panel away to show it.
    pub(super) fn visit(&mut self, name: &str) -> Result<(), String> {
        match name {
            SETTLEMENT => return self.home(),
            EVERY if !self.kits.is_empty() => return self.home(),
            WHOLE => {
                let extent = self.extent();
                self.navigation.frame(extent);
            }
            _ => {
                let place = (self.spots().into_iter())
                    .find(|p| p.name == name)
                    .ok_or_else(|| format!("no place called {name} in this valley"))?;
                self.navigation.visit(place.at.into(), place.span);
            }
        }
        self.set_drawer(None)
    }

    /// The map with its list of places. Returns the place a click chose.
    pub(super) fn map_panel(&mut self, ui: &mut Ui) -> Option<String> {
        ui.heading("Map");
        let side = ui.available_width() - GAP - LIST;
        let mut chosen = None;
        ui.horizontal_top(|ui| {
            chosen = self.overview(ui, side);
            ui.add_space(4.);
            egui::ScrollArea::vertical()
                .id_salt("places")
                .max_height(side)
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        let views: &[&str] = match self.kits.is_empty() {
                            true => &[WHOLE, SETTLEMENT],
                            false => &[EVERY],
                        };
                        let first = views.len();
                        let views = views.iter().map(|name| (*name).to_owned());
                        let places = self.places().into_iter().map(|p| p.name);
                        for (i, name) in views.chain(places).enumerate() {
                            if i == first {
                                ui.separator();
                            }
                            let size = egui::vec2(LIST - 10., 32.);
                            let row = ui.add(egui::Button::new(&name).min_size(size));
                            // The dock has buttons of the same names that build.
                            let action = format!("Go to {name}");
                            row.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Button, true, &action)
                            });
                            if row.clicked() {
                                chosen = Some(name);
                            }
                        }
                    });
                });
        });
        self.sightings_list(ui);
        chosen
    }

    /// Roads, a dot for every place or the sign of what is wrong there, and the
    /// one-of-a-kind names, each led from its dot to the nearest free spot.
    /// Returns what can be clicked.
    pub(super) fn paint_places(
        &self,
        p: &egui::Painter,
        map: Rect,
        point: impl Fn([f32; 2]) -> egui::Pos2,
    ) -> Vec<Mark> {
        for road in self.live.roads.lines.values() {
            let line: Vec<_> = road.iter().map(|v| point(v.as_vec2().into())).collect();
            for (width, color) in [(3.5, INK), (2., ROAD)] {
                p.add(egui::Shape::line(
                    line.clone(),
                    egui::Stroke::new(width, color),
                ));
            }
        }
        let mut places = self.last_seen();
        places.extend(self.places());
        let at: Vec<_> = places.iter().map(|place| point(place.at.into())).collect();
        // Each dot answers for the ground nearest to it and no other's.
        let dots: Vec<_> = (at.iter().zip(apart(&at, 6.)))
            .map(|(at, room)| Rect::from_center_size(*at, egui::Vec2::splat(2. * room)))
            .collect();
        let pointer = p.ctx().input(|i| i.pointer.hover_pos());
        let shown = (places.iter().zip(&dots)).filter(|(_, dot)| map.contains(dot.center()));
        for (place, dot) in shown {
            if let Some(sign) = &place.sign {
                super::pins::glyph(p, dot.center(), sign);
                continue;
            }
            let under = pointer.is_some_and(|at| dot.contains(at));
            let fill = if under { Color32::WHITE } else { ROAD };
            p.circle(dot.center(), 3.5, fill, egui::Stroke::new(1., INK));
        }
        let mut marks: Vec<_> = (places.iter().zip(&dots))
            .filter(|(_, dot)| map.contains(dot.center()))
            .map(|(place, dot)| {
                let action = format!("{} dot on the map", place.name);
                (dot.intersect(map), action, place.name.clone())
            })
            .collect();
        let mut taken = Vec::new();
        let named = places.iter().zip(&dots).filter(|(p, _)| !p.minor());
        for (place, dot) in named.filter(|(_, dot)| map.contains(dot.center())) {
            let font = egui::FontId::proportional(SMALL);
            // A sign says what is wrong. How old news is takes words.
            let name = match &place.sign {
                Some(Sign::Seen { .. }) => place.label(),
                _ => place.name.clone(),
            };
            let text = p.layout_no_wrap(name, font, Color32::WHITE);
            let size = text.size() + egui::vec2(8., 2.);
            let away = [
                [1., 0.],
                [-1., 0.],
                [0., -1.],
                [0., 1.],
                [1., -1.],
                [-1., -1.],
                [1., 1.],
                [-1., 1.],
            ];
            let plate = [5., 14., 24., 36., 48.]
                .into_iter()
                .flat_map(|gap| away.map(|way| (gap, egui::Vec2::from(way))))
                .map(|(gap, way)| way * (egui::Vec2::splat(gap) + 0.5 * size))
                .map(|offset| Rect::from_center_size(dot.center() + offset, size))
                .find(|plate| {
                    map.contains_rect(*plate)
                        && !taken.iter().chain(&dots).any(|t| plate.intersects(*t))
                });
            if let Some(plate) = plate {
                let end = plate.clamp(dot.center());
                p.line_segment([dot.center(), end], egui::Stroke::new(1., INK));
                let under = pointer.is_some_and(|at| plate.contains(at));
                p.rect_filled(plate, 3., if under { UNDER } else { INK });
                p.galley(plate.min + egui::vec2(4., 1.), text, Color32::WHITE);
                taken.push(plate);
                let action = format!("{} on the map", place.name);
                marks.push((plate, action, place.name.clone()));
            }
        }
        marks
    }
}
