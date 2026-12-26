use super::{
    GOLD, INK, Rect, Survey, Ui,
    controls::{Control, Stage},
    egui,
    map::{Place, Sign, Thing, apart},
    preview::BLOCKED,
};
use crate::harm::Target;
use crate::viewer::hud::{ACCENT, BODY, MARGIN, PARCHMENT, PIN_INK, QUIET, RULE};
use egui::{Color32, Pos2, Stroke, Vec2};
use glam::Vec3Swizzles;

const NEAR: f32 = 40.;
const STEMS: [f32; 3] = [12., 30., 48.];
const PADDING: Vec2 = Vec2::new(7., 3.);
const GLYPH: f32 = 16.;
const DOT: f32 = 3.;

pub(super) type Pin = (Rect, String, Control);

pub(super) fn arrowhead(p: &egui::Painter, at: Pos2, way: Vec2, size: f32, color: Color32) {
    let v = |along: f32, across: f32| at + (way * along + way.rot90() * across) * size;
    // Two halves, as the notch makes it concave.
    for side in [-0.62, 0.62] {
        p.add(egui::Shape::convex_polygon(
            vec![v(1., 0.), v(-0.65, side), v(-0.3, 0.)],
            color,
            Stroke::NONE,
        ));
    }
}

pub(super) fn glyph(p: &egui::Painter, at: Pos2, sign: &Sign) {
    if let Sign::Seen { faded, .. } = sign {
        return super::sightings::eye(p, at, *faded);
    }
    let line = Stroke::new(2., INK);
    if matches!(sign, Sign::Goes(_)) {
        p.circle_filled(at, 6.5, Color32::WHITE);
        let tip = at + Vec2::new(2.2, 0.);
        for y in [-3.2, 3.2] {
            p.line_segment([at + Vec2::new(-1.4, y), tip], line);
        }
        return;
    }
    if matches!(sign, Sign::Breached) {
        p.circle_filled(at, 6.5, BLOCKED);
        let crack = [(1.5, -6.), (-2., -1.8), (2., 1.6), (-1.5, 6.)];
        p.line(crack.map(|(x, y)| at + Vec2::new(x, y)).to_vec(), line);
        return;
    }
    if matches!(sign, Sign::Closed) {
        let frame = Rect::from_center_size(at, Vec2::splat(12.));
        p.rect_stroke(frame, 1., Stroke::new(1.5, QUIET), egui::StrokeKind::Inside);
        for d in [Vec2::new(2.6, 2.6), Vec2::new(2.6, -2.6)] {
            p.line_segment([at - d, at + d], Stroke::new(1.5, QUIET));
        }
        return;
    }
    p.circle_filled(at, 6.5, GOLD);
    if matches!(sign, Sign::Waits(_)) {
        let line = Stroke::new(1.5, INK);
        p.circle_stroke(at - Vec2::new(0., 2.4), 1.8, line);
        let shoulders = [(-3.2, 4.2), (-2.2, 1.2), (2.2, 1.2), (3.2, 4.2)];
        p.line(shoulders.map(|(x, y)| at + Vec2::new(x, y)).to_vec(), line);
    } else if matches!(sign, Sign::Short(_)) {
        p.line_segment([at - Vec2::new(0., 3.5), at + Vec2::new(0., 0.8)], line);
        p.circle_filled(at + Vec2::new(0., 3.4), 1.2, INK);
    } else {
        for d in [Vec2::new(2.6, 2.6), Vec2::new(2.6, -2.6)] {
            p.line_segment([at - d, at + d], line);
        }
    }
}

fn edge(safe: Rect, to: Pos2, panels: &[Rect]) -> Pos2 {
    let from = safe.center();
    let way = to - from;
    let half = 0.5 * safe.size();
    let reach = (half.x / way.x.abs().max(1e-3)).min(half.y / way.y.abs().max(1e-3));
    let spot = |t: f32| Rect::from_center_size(from + way * reach * t, Vec2::splat(2. * MARGIN));
    let steps = (0..=20).map(|i| spot(1. - 0.04 * i as f32));
    let clear = steps
        .clone()
        .find(|r| !panels.iter().any(|p| p.intersects(*r)));
    clear.unwrap_or(spot(1.)).center()
}

impl Survey {
    fn pick(&self, place: &Place) -> Control {
        match &place.thing {
            Thing::Site(id) if self.site(id).is_some() || self.open_order(id) => Control::Select {
                id: Some(id.clone()),
            },
            Thing::Road(id) => Control::SelectRoad { id: id.clone() },
            Thing::Carrier(id) if self.striking() => Control::Strike {
                carrier: self.striker().expect("whoever is to strike").clone(),
                target: Some(Target::Person(id.clone())),
            },
            Thing::Carrier(id) => Control::SelectCarrier { id: id.clone() },
            _ => Control::GoTo {
                place: place.name.clone(),
            },
        }
    }

    pub(super) fn click_pins(&mut self, ui: &Ui) {
        let enabled = ui.ctx().current_pass_index() == 0 && !self.busy() && !self.live.committing();
        for (rect, action, control) in std::mem::take(&mut self.hud.pins) {
            let pin = ui.interact(rect, ui.scope_id().with(&action), egui::Sense::click());
            pin.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &action));
            if enabled && pin.clicked() {
                self.navigation.wheel.drop();
                self.control(control);
                ui.ctx().request_repaint();
            }
            pin.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
    }

    pub(super) fn pins(&mut self, ui: &Ui, rect: Rect, subject: Rect) {
        let mut pins: Vec<Pin> = Vec::new();
        self.hud.pins.clear();
        let Some(camera) = self.displayed else { return };
        let roads = &self.live.roads;
        let trying = roads.preview.is_some() || roads.width_preview.is_some();
        if roads.tool.is_some() || roads.draft.is_some() || trying {
            return;
        }
        let projector = crate::viewer::geometry::ViewportProjector::new(camera, rect);
        let pixel = |at: glam::Vec2, y: f32| projector.at(glam::vec3(at.x, y, at.y));
        let point = |place: &Place| {
            let model = match &place.thing {
                Thing::Site(id) => self.live.cache.visible_model(id),
                _ => None,
            };
            let ground = || self.live.cache.rest(place.at.as_dvec2());
            let top = model
                .map(|m| m.bounds[1].y as f32)
                .or_else(ground)
                .unwrap_or(camera.target_y);
            let head = matches!(place.thing, Thing::Carrier(_)).then_some(2.);
            pixel(place.at, top + head.unwrap_or(0.))
        };
        let road_seen = roads.selected.as_ref().is_some_and(|id| {
            let edges = roads
                .lines
                .get(id)
                .into_iter()
                .flat_map(|line| line.windows(2));
            edges.into_iter().any(|e| {
                (0..=16).any(|i| {
                    let at = e[0].lerp(e[1], f64::from(i) / 16.).as_vec2();
                    rect.contains(pixel(at, camera.target_y))
                })
            })
        });
        let seen = road_seen || subject.intersects(rect);
        let mut spots: Vec<_> = (self.spots().into_iter())
            .map(|place| {
                let selected = match &place.thing {
                    Thing::Site(id) => self.selected_site() == Some(id),
                    Thing::Road(id) => roads.selected.as_ref() == Some(id),
                    Thing::Carrier(id) => self.picked_id() == Some(id),
                    Thing::Ground => false,
                };
                (point(&place), selected, place)
            })
            .collect();
        spots.sort_by_key(|(_, selected, place)| (!selected, place.rank(), place.minor()));
        let p = ui.painter_at(rect);
        let safe = rect.shrink(MARGIN);
        let hover = ui.input(|i| i.pointer.hover_pos());
        let over = |r: Rect| hover.is_some_and(|at| r.contains(at));
        let mut taken = self.hud.panels.clone();
        let people = self.kept_clear().map(|(at, marked)| {
            let [feet, head] = [-1., 1.].map(|y| pixel(at.xz().as_vec2(), at.y as f32 + y));
            let mut body = Rect::from_two_pos(feet, head);
            body = body.expand2(Vec2::new(0.25 * (feet.y - head.y), 2.));
            if marked {
                body |= super::groups::Mark::over(head);
            }
            body
        });
        let people: Vec<_> = people.collect();
        let indoors = self.indoors();

        if let Some((at, _, place)) = spots
            .first()
            .filter(|(at, on, _)| *on && !seen && !rect.contains(*at))
        {
            let c = edge(safe.shrink(MARGIN), *at, &taken);
            let hit = Rect::from_center_size(c, Vec2::splat(2. * MARGIN));
            let way = (*at - c).normalized();
            p.circle_filled(c, MARGIN, INK);
            p.circle_stroke(c, MARGIN - 1., Stroke::new(1.5, ACCENT));
            arrowhead(&p, c, way, 11., ACCENT);
            taken.push(hit);
            let control = Control::GoTo {
                place: place.name.clone(),
            };
            pins.push((hit, format!("{} arrow", place.name), control));
        }

        spots.retain(|(at, selected, place)| {
            let picked = *selected && matches!(place.thing, Thing::Carrier(_));
            (camera.span > NEAR || picked || place.breached()) && rect.contains(*at)
        });
        let room = apart(&spots.iter().map(|s| s.0).collect::<Vec<_>>(), 9.);
        let names: Vec<_> = (spots.iter())
            .map(|(at, _, place)| {
                let font = egui::FontId::proportional(BODY);
                let text = p.layout_no_wrap(place.label(), font, PARCHMENT);
                let lead = if place.sign.is_some() { GLYPH } else { 0. };
                let roof = match &place.thing {
                    Thing::Site(id) => self.roof(id, &indoors),
                    _ => None,
                };
                let mut size = text.size() + 2. * PADDING + Vec2::new(lead, 0.);
                if let Some(roof) = roof {
                    size.x = size.x.max(roof.size().x + 2. * PADDING.x);
                    size.y += roof.size().y + 2.;
                }
                (*at, text, lead, size, roof)
            })
            .collect();
        let half = |size: Vec2| Rect::from_min_max(safe.min + 0.5 * size, safe.max - 0.5 * size);
        let plate = |at: Pos2, way: Vec2, stem: f32, size: Vec2| {
            let off = way * (Vec2::splat(stem) + 0.5 * size);
            Rect::from_center_size(half(size).clamp(at + off), size)
        };
        let free = |taken: &[Rect], r: &Rect| !taken.iter().any(|t| t.intersects(r.expand(1.)));
        let plates: Vec<_> = (spots.iter().zip(&names))
            .map(|((at, selected, place), name)| {
                let mut few = *selected || place.sign.is_some() || !place.minor();
                few |= matches!(&place.thing, Thing::Site(id) if self.roof(id, &indoors).is_some());
                let lengths = &STEMS[..if few { STEMS.len() } else { 1 }];
                let off = |way| lengths.iter().map(move |&stem| (way, stem));
                let sides = [Vec2::Y, Vec2::X, -Vec2::X].into_iter();
                let sides = sides
                    .filter(|_| place.sign.is_some() || name.4.is_some())
                    .flat_map(off);
                let ways = off(-Vec2::Y).chain(sides);
                let mut open = ways
                    .map(|(way, stem)| plate(*at, way, stem, name.3))
                    .filter(|r| free(&taken, r));
                let now = place.sign.is_some() && !matches!(place.sign, Some(Sign::Seen { .. }));
                let first = open.clone().next().filter(|_| now);
                let spot = open.find(|r| free(&people, r)).or(first);
                taken.extend(spot);
                spot
            })
            .collect();
        taken.extend(people);
        // At very distant zoom a name may collapse to a dot. Keep its roof
        // information visible, just as when the two markers were independent.
        for (i, (at, _, _, _, roof)) in names.iter().enumerate() {
            if plates[i].is_none()
                && let Some(roof) = roof
            {
                let at = *at - Vec2::new(0., 0.5 * roof.size().y + PADDING.y + 2. * DOT);
                let plate = Rect::from_center_size(at, roof.size() + 2. * PADDING);
                if !self.hud.panels.iter().any(|r| r.intersects(plate)) {
                    p.rect_filled(plate, 2., PIN_INK);
                    roof.paint(&p, plate.shrink2(PADDING));
                    taken.push(plate);
                }
            }
        }
        let named = plates.iter().flatten().any(|r| over(*r));
        let mut asked = None;
        for (i, (at, plate)) in names.iter().map(|n| n.0).zip(&plates).enumerate() {
            if let Some(plate) = plate {
                let color = if spots[i].1 { ACCENT } else { RULE };
                p.line_segment([at, plate.clamp(at)], Stroke::new(0.75, color));
                p.circle_filled(at, 1.5, color);
            }
        }
        let sent = self.sending().and_then(|seat| self.person(seat)).cloned();
        let takes = |place: &Place| match &place.thing {
            Thing::Carrier(id) => !self.sending_group() && sent.as_ref() != Some(id),
            _ => true,
        };
        for (i, (at, _, place)) in spots.iter().enumerate() {
            let shown = Rect::from_center_size(*at, Vec2::splat(2. * DOT + 1.));
            if plates[i].is_some() || !free(&taken, &shown) {
                continue;
            }
            let dot = Rect::from_center_size(*at, Vec2::splat(2. * room[i]));
            p.circle(*at, DOT, super::map::ROAD, Stroke::new(1., INK));
            if over(dot) && !named {
                asked = Some(i);
            }
            if takes(place) {
                pins.push((dot, format!("{} pin", place.name), self.pick(place)));
            }
        }
        let paint = |i: usize, plate: Rect, lit: bool| {
            let (_, selected, place) = &spots[i];
            let lit = lit || matches!(&place.thing, Thing::Site(id) if self.hovered() == Some(id));
            let (_, text, lead, _, roof) = &names[i];
            let fill = if lit || *selected { INK } else { PIN_INK };
            p.rect_filled(plate, 2., fill);
            if *selected {
                let line = Stroke::new(2., ACCENT);
                p.rect_stroke(plate, 2., line, egui::StrokeKind::Inside);
            } else if lit {
                let line = Stroke::new(1., PARCHMENT);
                p.rect_stroke(plate, 2., line, egui::StrokeKind::Inside);
            }
            let alert = match place.sign {
                Some(Sign::Breached | Sign::Blocked(_)) => Some(BLOCKED),
                Some(Sign::Short(_) | Sign::Waits(_)) => Some(GOLD),
                Some(Sign::Closed) => Some(QUIET),
                _ => None,
            };
            if let Some(color) = alert {
                let edge = Rect::from_min_size(plate.min, Vec2::new(2., plate.height()));
                p.rect_filled(edge, 0., color);
            }
            if let Some(sign) = &place.sign {
                glyph(
                    &p,
                    plate.min + PADDING + Vec2::new(5., 0.5 * text.size().y),
                    sign,
                );
            }
            let at = plate.min + PADDING + Vec2::new(*lead, 0.);
            p.galley(at, text.clone(), PARCHMENT);
            if let Some(roof) = roof {
                let at = egui::pos2(
                    plate.center().x,
                    plate.bottom() - PADDING.y - 0.5 * roof.size().y,
                );
                roof.paint(&p, Rect::from_center_size(at, roof.size()));
            }
        };
        for (i, plate) in plates.iter().enumerate() {
            if let Some(plate) = plate {
                paint(i, *plate, over(*plate));
                let place = &spots[i].2;
                if takes(place) {
                    pins.push((*plate, format!("{} pin", place.name), self.pick(place)));
                }
            }
        }
        if let Some(i) = asked {
            let (at, _, _, size, _) = names[i];
            let ways = [-Vec2::Y, Vec2::Y, Vec2::X, -Vec2::X];
            let mut around = STEMS.iter().flat_map(|&stem| ways.map(|way| (way, stem)));
            let spot = around
                .find_map(|(way, stem)| {
                    let r = plate(at, way, stem, size);
                    (free(&taken, &r) && !r.contains(at)).then_some(r)
                })
                .unwrap_or_else(|| plate(at, -Vec2::Y, STEMS[0], size));
            p.line_segment([at, spot.clamp(at)], Stroke::new(0.75, QUIET));
            paint(i, spot, true);
        }
        self.hud.pins = pins;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_arrow_points_from_the_edge_and_clears_the_panels() {
        let safe = Rect::from_min_size(egui::pos2(0., 0.), Vec2::new(1000., 600.));
        let at = edge(safe, egui::pos2(3000., 300.), &[]);
        assert!(at.distance(egui::pos2(1000., 300.)) < 0.1, "{at:?}");
        let card = Rect::from_min_max(egui::pos2(700., 200.), egui::pos2(1000., 400.));
        let at = edge(safe, egui::pos2(3000., 300.), &[card]);
        assert!(
            safe.contains(at) && !card.expand(MARGIN - 1.).contains(at),
            "{at:?}"
        );
    }
}
