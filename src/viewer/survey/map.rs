//! The Map panel: the land with its river and roads, and the places a
//! player can go by name. Places are read off the live layout, so an edit
//! or another valley lists what stands there now.
use super::{INK, Rect, Survey, Ui, controls::Stage, egui};
use crate::viewer::hud::SMALL;
use egui::Color32;
use glam::Vec2;

pub(super) const WHOLE: &str = "Whole valley";
pub(super) const SETTLEMENT: &str = "Settlement";
/// The widest map and the list beside it, in points.
const SIDE: f32 = 320.;
const LIST: f32 = 128.;
const GAP: f32 = 12.;
const ROAD: Color32 = Color32::from_rgb(232, 206, 158);
/// A name under the pointer.
const UNDER: Color32 = Color32::from_rgb(32, 99, 90);

/// The panel's width in a scene this wide: the whole map, or as much of it
/// as leaves the selection card its place.
pub(super) fn width(scene: f32) -> f32 {
    let room = scene - super::hud::CARD_WIDTH - 8. - 2. * super::hud::PAD;
    room.clamp(200. + GAP + LIST, SIDE + GAP + LIST)
}

/// Where a place shows on the map, what clicking it does, and its name.
pub(super) type Mark = (Rect, String, String);

/// Somewhere to go: its player name and the view that shows it.
pub(super) struct Place {
    pub name: String,
    pub at: Vec2,
    /// Metres of ground the view of it spans.
    pub span: f32,
}

impl Place {
    /// One of several of its kind, as House 3.
    fn numbered(&self) -> bool {
        self.name.ends_with(|c: char| c.is_ascii_digit())
    }
}

impl Survey {
    /// Every named building, gate, bridge and stair, one-of-a-kind places first.
    pub(super) fn places(&self) -> Vec<Place> {
        let cache = &self.live.cache;
        let buildings = self.live.buildings().map(|(id, at)| (id, at, 32.));
        let gates = self.live.gates().map(|(id, at)| (id, at, 40.));
        let mut places: Vec<_> = (buildings.chain(gates))
            .map(|(id, at, span)| Place {
                name: self.site_name(id),
                at: at.as_vec2(),
                span,
            })
            .collect();
        for (kind, steps) in [("Bridge", false), ("Stairs", true)] {
            let decks = cache.decks().iter();
            let decks: Vec<_> = decks.filter(|d| d.is_steps() == steps).collect();
            places.extend(decks.iter().enumerate().map(|(i, d)| Place {
                name: match decks.len() {
                    1 => kind.into(),
                    _ => format!("{kind} {}", i + 1),
                },
                at: d.a.midpoint(d.b).as_vec2(),
                span: 24. + d.len() as f32,
            }));
        }
        places.sort_by_key(Place::numbered);
        places
    }

    /// The ground that makes this valley: its river, roads and places.
    /// Bare land has none and shows its whole side.
    pub(super) fn extent(&self) -> [Vec2; 2] {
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
            WHOLE => {
                let extent = self.extent();
                self.navigation.frame(extent);
            }
            _ => {
                let place = (self.places().into_iter())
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
                        let views = [WHOLE, SETTLEMENT].map(str::to_owned);
                        let places = self.places().into_iter().map(|p| p.name);
                        for (i, name) in views.into_iter().chain(places).enumerate() {
                            if i == 2 {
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
        chosen
    }

    /// Roads, a dot for every place, and the one-of-a-kind names, each led
    /// from its dot to the nearest free spot. Returns what can be clicked.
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
        let places = self.places();
        let dots: Vec<_> = (places.iter())
            .map(|place| Rect::from_center_size(point(place.at.into()), egui::Vec2::splat(6.)))
            .collect();
        for dot in &dots {
            p.circle(dot.center(), 2.5, ROAD, egui::Stroke::new(1., INK));
        }
        let mut marks: Vec<_> = (places.iter().zip(&dots))
            .map(|(place, dot)| {
                let action = format!("{} dot on the map", place.name);
                (dot.expand(1.), action, place.name.clone())
            })
            .collect();
        let pointer = p.ctx().input(|i| i.pointer.hover_pos());
        let mut taken = Vec::new();
        for (place, dot) in places.iter().zip(&dots).filter(|(p, _)| !p.numbered()) {
            let font = egui::FontId::proportional(SMALL);
            let text = p.layout_no_wrap(place.name.clone(), font, Color32::WHITE);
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
