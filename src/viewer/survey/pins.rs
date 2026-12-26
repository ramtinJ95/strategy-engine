use super::{
    GOLD, INK, PlacesKey, Rect, Survey, Ui,
    controls::{Control, Stage},
    egui,
    map::{Place, Sign, Thing, apart},
    needs::Roof,
    preview::BLOCKED,
};
use crate::harm::Target;
use crate::viewer::hud::{ACCENT, BODY, MARGIN, PARCHMENT, PIN_INK, QUIET, RULE, SMALL};
use crate::{Camera, PersonId};
use egui::{Color32, Pos2, Stroke, Vec2};
use glam::Vec3Swizzles;
use std::sync::Arc;

const NEAR: f32 = 40.;
const STEMS: [f32; 3] = [12., 30., 48.];
const PADDING: Vec2 = Vec2::new(4., 1.);
const GLYPH: f32 = 16.;
const DOT: f32 = 3.;

pub(super) type Pin = (Rect, String, Control);

#[derive(PartialEq)]
pub(super) struct PinLayoutKey {
    camera: Camera,
    rect: [u32; 4],
    pixels_per_point: u32,
    subject_seen: bool,
    places_key: PlacesKey,
    now_stamp: (u64, u64, u16),
    selected_road: Option<String>,
    selected_site: Option<String>,
    picked_id: Option<PersonId>,
    panels: Vec<[u32; 4]>,
    draft_count: usize,
}

struct EdgeArrow {
    center: Pos2,
    hit: Rect,
    way: Vec2,
    name: String,
}

struct LaidPin {
    at: Pos2,
    selected: bool,
    place: Place,
    text: Arc<egui::Galley>,
    lead: f32,
    hit: Vec2,
    roof: Option<Roof>,
    size: Vec2,
    plate: Option<Rect>,
    collapsed_roof: Option<Rect>,
    dot_room: Option<f32>,
}

pub(super) struct PinLayout {
    edge_arrow: Option<EdgeArrow>,
    items: Vec<LaidPin>,
    taken: Vec<Rect>,
}

fn rect_bits(r: Rect) -> [u32; 4] {
    [
        r.min.x.to_bits(),
        r.min.y.to_bits(),
        r.max.x.to_bits(),
        r.max.y.to_bits(),
    ]
}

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

/// Keep targets disjoint, including their unpainted margins. Roofs influence
/// placement, but panels and people are hard exclusions, never alert fallbacks.
fn place_pin(
    at: Pos2,
    size: Vec2,
    ink: Vec2,
    safe: Rect,
    avoid: &[&[Rect]],
    roofs: &[&[Rect]],
) -> Option<Rect> {
    let centers = Rect::from_min_max(safe.min + 0.5 * size, safe.max - 0.5 * size);
    if !centers.is_positive() {
        return None;
    }
    let make = |center| Rect::from_center_size(centers.clamp(center), size);
    let clear = |r: &Rect| {
        let expanded = r.expand(1.);
        !avoid
            .iter()
            .flat_map(|slice| slice.iter())
            .any(|a| a.intersects(expanded))
    };
    let cover = |r: Rect| {
        let r = Rect::from_center_size(r.center(), ink);
        roofs
            .iter()
            .flat_map(|slice| slice.iter())
            .map(|roof| r.intersect(*roof))
            .filter(Rect::is_positive)
            .map(|r| r.area())
            .sum::<f32>()
    };
    let dist_score = |r: Rect| {
        let delta = r.center() - at;
        4. * delta.x * delta.x + delta.y * delta.y + (r.bottom() - at.y).max(0.) * 1000.
    };
    let mut best: Option<(Rect, f32)> = None;
    let offer = |r: Rect, best: &mut Option<(Rect, f32)>| {
        let dist = dist_score(r);
        if best.is_some_and(|(_, best_score)| dist >= best_score) {
            return;
        }
        if !clear(&r) {
            return;
        }
        let delta = r.center() - at;
        let s = cover(r) * 12.
            + 4. * delta.x * delta.x
            + delta.y * delta.y
            + (r.bottom() - at.y).max(0.) * 1000.;
        if best.is_none_or(|(_, best_score)| s < best_score) {
            *best = Some((r, s));
        }
    };
    for lift in [12., 30., 48., 72., 100., 132., 168.] {
        for across in [0., -0.5, 0.5, -1., 1.] {
            offer(
                make(at + Vec2::new(across * size.x, -lift - 0.5 * size.y)),
                &mut best,
            );
        }
    }
    // Keep an available local target local. Only a genuinely blocked set of
    // nearby slots justifies displacing a named marker across the settlement.
    if best.is_none() {
        // A coarse scan can miss a label-height gap beside an inspector or
        // above a walking corridor. Pack against real exclusion edges too.
        for obstacle in avoid.iter().flat_map(|slice| slice.iter()) {
            for y in [
                obstacle.top() - 0.5 * size.y - 2.,
                obstacle.bottom() + 0.5 * size.y + 2.,
            ] {
                for x in [at.x, centers.left(), centers.right()] {
                    offer(make(egui::pos2(x, y)), &mut best);
                }
            }
        }
        let mut y = centers.top();
        while y <= centers.bottom() {
            let mut x = centers.left();
            while x <= centers.right() {
                offer(make(egui::pos2(x, y)), &mut best);
                x += 16.;
            }
            y += 12.;
        }
    }
    best.map(|(r, _)| r)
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

    fn cached_corridors(
        &self,
        camera: Camera,
        rect: Rect,
        projector: &crate::viewer::geometry::ViewportProjector,
    ) -> Arc<Vec<Rect>> {
        let profile_key = (
            self.live.cache.cache_id(),
            self.live.cache.revision(),
            self.live.cache.layout_gen(),
            self.live.cache.published(),
            self.live.cache.evicted(),
        );
        let corridors_key = (camera, rect_bits(rect), profile_key);
        if let Some((cached_key, corridors)) = &self.derived.borrow().corridors
            && *cached_key == corridors_key
        {
            return Arc::clone(corridors);
        }
        let segments = {
            let cached = self
                .derived
                .borrow()
                .road_profiles
                .as_ref()
                .filter(|(k, _)| *k == profile_key)
                .map(|(_, s)| Arc::clone(s));
            match cached {
                Some(s) => s,
                None => {
                    let mut segs = Vec::new();
                    for line in self.live.roads.lines.values() {
                        let profile = self.live.cache.ground_line(line, 0.);
                        for pair in profile.windows(2) {
                            let [(a, Some(ay)), (b, Some(by))] = pair else {
                                continue;
                            };
                            segs.push([(*a, *ay), (*b, *by)]);
                        }
                    }
                    let segs = Arc::new(segs);
                    self.derived.borrow_mut().road_profiles =
                        Some((profile_key, Arc::clone(&segs)));
                    segs
                }
            }
        };
        // Reserve stable walk corridors, not a moving box that makes labels
        // chase each passing carrier. Include the body's height above the
        // painted road as well as its loaded width.
        let height = crate::traffic::BODY.y + crate::traffic::LOADED_WIDTH;
        let radius = rect.width() / camera.span * crate::traffic::LOADED_WIDTH as f32 * 0.5 + 2.;
        let mut corridors = Vec::new();
        for &[(a, ay), (b, by)] in segments.iter() {
            let mut corridor = Rect::NOTHING;
            for (at, y) in [(a, ay), (b, by)] {
                for lift in [0., height] {
                    corridor.extend_with(projector.at_d(glam::dvec3(at.x, y + lift, at.y)));
                }
            }
            let corridor = corridor.expand(radius);
            if corridor.intersects(rect) {
                corridors.push(corridor);
            }
        }
        let corridors = Arc::new(corridors);
        self.derived.borrow_mut().corridors = Some((corridors_key, Arc::clone(&corridors)));
        corridors
    }

    fn build_pin_layout(
        &self,
        p: &egui::Painter,
        camera: Camera,
        rect: Rect,
        subject_seen: bool,
    ) -> PinLayout {
        let roads = &self.live.roads;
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
        let seen = road_seen || subject_seen;
        let spots_rc = self.spots();
        let mut spots: Vec<_> = (spots_rc.iter())
            .map(|place| {
                let selected = match &place.thing {
                    Thing::Site(id) => self.selected_site() == Some(id),
                    Thing::Road(id) => roads.selected.as_ref() == Some(id),
                    Thing::Carrier(id) => self.picked_id() == Some(id),
                    Thing::Ground => false,
                };
                (point(place), selected, place)
            })
            .collect();
        spots.sort_by_key(|(_, selected, place)| (!selected, place.rank(), place.minor()));
        let safe = rect.shrink(MARGIN);
        let mut taken = self.hud.panels.clone();
        let people: Vec<_> = self
            .kept_clear()
            .map(|(at, marked)| {
                let [feet, head] = [-1., 1.].map(|y| pixel(at.xz().as_vec2(), at.y as f32 + y));
                let mut body = Rect::from_two_pos(feet, head);
                body = body.expand2(Vec2::new(0.25 * (feet.y - head.y), 2.));
                if marked {
                    body |= super::groups::Mark::over(head);
                }
                body
            })
            .collect();
        // Every person remains a real pick target, not only people with a
        // group mark or those currently near construction work.
        taken.extend(self.live.cache.delivery().into_iter().flat_map(|t| {
            t.agents.iter().filter_map(|a| a.at()).map(|at| {
                let feet = pixel(at.xz().as_vec2(), at.y as f32 - 1.);
                let head = pixel(at.xz().as_vec2(), at.y as f32 + 1.);
                Rect::from_two_pos(feet, head).expand2(Vec2::new(0.25 * (feet.y - head.y), 2.))
            })
        }));
        let indoors = self.indoors();

        let edge_arrow = spots
            .first()
            .filter(|(at, on, _)| *on && !seen && !rect.contains(*at))
            .map(|(at, _, place)| {
                let center = edge(safe.shrink(MARGIN), *at, &taken);
                let hit = Rect::from_center_size(center, Vec2::splat(2. * MARGIN));
                let way = (*at - center).normalized();
                taken.push(hit);
                EdgeArrow {
                    center,
                    hit,
                    way,
                    name: place.name.clone(),
                }
            });

        spots.retain(|(at, selected, place)| {
            let picked = *selected && matches!(place.thing, Thing::Carrier(_));
            (camera.span > NEAR || picked || place.breached()) && rect.contains(*at)
        });
        let projected = |bounds: [glam::DVec3; 2], low: f32, high: f32| {
            let bottom = bounds[0].y as f32;
            let height = bounds[1].y as f32 - bottom;
            let mut r = Rect::NOTHING;
            for x in [bounds[0].x as f32, bounds[1].x as f32] {
                for z in [bounds[0].z as f32, bounds[1].z as f32] {
                    for fraction in [low, high] {
                        r.extend_with(projector.at(glam::vec3(x, bottom + fraction * height, z)));
                    }
                }
            }
            r
        };
        // Scenery is a preference for urgent alerts, not a reason to hide
        // their names when an inspector consumes much of the safe world.
        let mut scenery: Vec<_> = self
            .live
            .cache
            .barriers()
            .map(|(_, site)| projected(site.model.bounds, 0., 1.))
            .collect();
        scenery.extend(spots.iter().filter_map(|(_, _, place)| {
            let Thing::Site(id) = &place.thing else {
                return None;
            };
            let body = projected(self.live.cache.visible_model(id)?.bounds, 0., 0.55);
            Some(body.shrink2(body.size() * 0.25))
        }));
        let corridors = self.cached_corridors(camera, rect, &projector);
        // Planned work is pickable before it has a visible standing model.
        // Use the very same drafts that paint and hit-test its outline.
        for work in self.live.works() {
            taken.extend(
                self.live
                    .drafts(&work.id)
                    .iter()
                    .map(|draft| projected(draft.model.bounds, 0., 1.).expand(2.)),
            );
        }
        let roofs: Vec<_> = spots
            .iter()
            .filter_map(|(_, _, place)| {
                let Thing::Site(id) = &place.thing else {
                    return None;
                };
                Some(projected(
                    self.live.cache.visible_model(id)?.bounds,
                    0.65,
                    1.,
                ))
            })
            .collect();
        let room = apart(&spots.iter().map(|s| s.0).collect::<Vec<_>>(), 9.);
        let names: Vec<_> = (spots.iter())
            .map(|(at, _, place)| {
                let urgent = matches!(
                    place.sign,
                    Some(Sign::Breached | Sign::Short(_) | Sign::Waits(_) | Sign::Blocked(_))
                );
                let label = place.label();
                let (text, target_size) = if urgent {
                    let text = p.layout_no_wrap(label, egui::FontId::proportional(BODY), PARCHMENT);
                    let target_size = text.size();
                    (text, target_size)
                } else {
                    let text = p.layout_no_wrap(
                        label.clone(),
                        egui::FontId::proportional(SMALL),
                        PARCHMENT,
                    );
                    let target_size = p
                        .layout_no_wrap(label, egui::FontId::proportional(BODY), PARCHMENT)
                        .size();
                    (text, target_size)
                };
                let lead = if place.sign.is_some() { GLYPH } else { 0. };
                let roof = match &place.thing {
                    Thing::Site(id) => self.roof(id, &indoors),
                    _ => None,
                };
                let mut size = text.size() + 2. * PADDING + Vec2::new(lead, 0.);
                let mut hit = target_size + Vec2::new(14. + lead, 6.);
                if let Some(roof) = roof {
                    size.x = size.x.max(roof.size().x + 2. * PADDING.x);
                    size.y += roof.size().y + 2. * PADDING.y;
                    hit.x = hit.x.max(roof.target_size().x + 14.);
                    hit.y += roof.target_size().y + 2.;
                }
                (*at, text, lead, hit, roof, size)
            })
            .collect();
        let free = |taken: &[Rect], r: &Rect| !taken.iter().any(|t| t.intersects(r.expand(1.)));
        taken.extend(people);
        let plates: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let urgent = matches!(
                    spots[i].2.sign,
                    Some(Sign::Breached | Sign::Short(_) | Sign::Waits(_) | Sign::Blocked(_))
                );
                let spot = if urgent {
                    let avoid = [taken.as_slice()];
                    let caution = [roofs.as_slice(), scenery.as_slice(), corridors.as_slice()];
                    place_pin(name.0, name.3, name.5, safe, &avoid, &caution)
                } else {
                    let avoid = [taken.as_slice(), scenery.as_slice(), corridors.as_slice()];
                    let caution = [roofs.as_slice()];
                    place_pin(name.0, name.3, name.5, safe, &avoid, &caution)
                };
                taken.extend(spot);
                spot
            })
            .collect();
        // At very distant zoom a name may collapse to a dot. Keep its roof
        // information visible, just as when the two markers were independent.
        let collapsed_roofs: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, (at, _, _, _, roof, _))| {
                if plates[i].is_none()
                    && let Some(roof) = roof
                    && let Some(plate) = place_pin(
                        *at,
                        roof.size() + 2. * PADDING,
                        roof.size() + 2. * PADDING,
                        safe,
                        &[taken.as_slice()],
                        &[roofs.as_slice()],
                    )
                {
                    taken.push(plate);
                    Some(plate)
                } else {
                    None
                }
            })
            .collect();
        let items = spots
            .into_iter()
            .zip(names)
            .zip(plates)
            .zip(collapsed_roofs)
            .zip(room)
            .map(
                |(
                    (
                        (((_, selected, place), (at, text, lead, hit, roof, size)), plate),
                        collapsed_roof,
                    ),
                    r,
                )| {
                    let shown = Rect::from_center_size(at, Vec2::splat(2. * DOT + 1.));
                    let dot_room = (plate.is_none() && free(&taken, &shown)).then_some(r);
                    LaidPin {
                        at,
                        selected,
                        place: place.clone(),
                        text,
                        lead,
                        hit,
                        roof,
                        size,
                        plate,
                        collapsed_roof,
                        dot_room,
                    }
                },
            )
            .collect();
        PinLayout {
            edge_arrow,
            items,
            taken,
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
        let p = ui.painter_at(rect);
        let safe = rect.shrink(MARGIN);
        let rect_b = rect_bits(rect);
        let ppp = ui.ctx().pixels_per_point().to_bits();
        let subject_seen = subject.intersects(rect);
        let places_key = self.places_key();
        let now_stamp = self.live.cache.now_stamp();
        let selected_road = self.live.roads.selected.as_deref();
        let selected_site = self.selected_site().map(String::as_str);
        let picked_id = self.picked_id();
        let draft_count: usize = self
            .live
            .works()
            .map(|work| self.live.drafts(&work.id).len())
            .sum();

        let cached = self
            .derived
            .borrow()
            .pin_layout
            .as_ref()
            .filter(|(k, _)| {
                k.camera == camera
                    && k.rect == rect_b
                    && k.pixels_per_point == ppp
                    && k.subject_seen == subject_seen
                    && k.places_key == places_key
                    && k.now_stamp == now_stamp
                    && k.selected_road.as_deref() == selected_road
                    && k.selected_site.as_deref() == selected_site
                    && k.picked_id.as_ref() == picked_id
                    && k.draft_count == draft_count
                    && k.panels.len() == self.hud.panels.len()
                    && k.panels
                        .iter()
                        .zip(&self.hud.panels)
                        .all(|(kb, r)| *kb == rect_bits(*r))
            })
            .map(|(_, layout)| Arc::clone(layout));

        let layout = match cached {
            Some(layout) => layout,
            None => {
                let built = Arc::new(self.build_pin_layout(&p, camera, rect, subject_seen));
                let key = PinLayoutKey {
                    camera,
                    rect: rect_b,
                    pixels_per_point: ppp,
                    subject_seen,
                    places_key,
                    now_stamp,
                    selected_road: selected_road.map(str::to_owned),
                    selected_site: selected_site.map(str::to_owned),
                    picked_id: picked_id.cloned(),
                    panels: self.hud.panels.iter().copied().map(rect_bits).collect(),
                    draft_count,
                };
                self.derived.borrow_mut().pin_layout = Some((key, Arc::clone(&built)));
                built
            }
        };

        let hover = ui.input(|i| i.pointer.hover_pos());
        let over = |r: Rect| hover.is_some_and(|at| r.contains(at));

        if let Some(arrow) = &layout.edge_arrow {
            p.circle_filled(arrow.center, MARGIN, INK);
            p.circle_stroke(arrow.center, MARGIN - 1., Stroke::new(1.5, ACCENT));
            arrowhead(&p, arrow.center, arrow.way, 11., ACCENT);
            let control = Control::GoTo {
                place: arrow.name.clone(),
            };
            pins.push((arrow.hit, format!("{} arrow", arrow.name), control));
        }

        for item in &layout.items {
            if let (Some(plate), Some(roof)) = (item.collapsed_roof, item.roof) {
                p.rect_filled(plate, 2., PIN_INK);
                roof.paint(&p, plate.shrink2(PADDING));
            }
        }

        let named = layout.items.iter().filter_map(|it| it.plate).any(&over);
        let mut asked = None;
        for item in &layout.items {
            if let Some(plate) = item.plate {
                let color = if item.selected { ACCENT } else { RULE };
                p.line_segment([item.at, plate.clamp(item.at)], Stroke::new(0.75, color));
                p.circle_filled(item.at, 1.5, color);
            }
        }
        let sent = self.sending().and_then(|seat| self.person(seat)).cloned();
        let takes = |place: &Place| match &place.thing {
            Thing::Carrier(id) => !self.sending_group() && sent.as_ref() != Some(id),
            _ => true,
        };
        for (i, item) in layout.items.iter().enumerate() {
            let Some(room) = item.dot_room else {
                continue;
            };
            let dot = Rect::from_center_size(item.at, Vec2::splat(2. * room));
            p.circle(item.at, DOT, super::map::ROAD, Stroke::new(1., INK));
            if over(dot) && !named {
                asked = Some(i);
            }
            if takes(&item.place) {
                pins.push((
                    dot,
                    format!("{} pin", item.place.name),
                    self.pick(&item.place),
                ));
            }
        }
        let paint = |item: &LaidPin, plate: Rect, lit: bool| {
            let lit =
                lit || matches!(&item.place.thing, Thing::Site(id) if self.hovered() == Some(id));
            let visible = Rect::from_center_size(plate.center(), item.size);
            let title_size = item.text.size() + 2. * PADDING + Vec2::new(item.lead, 0.);
            let title = Rect::from_center_size(
                egui::pos2(visible.center().x, visible.top() + 0.5 * title_size.y),
                title_size,
            );
            let fill = if lit || item.selected { INK } else { PIN_INK };
            p.rect_filled(title, 2., fill);
            if item.selected {
                let line = Stroke::new(2., ACCENT);
                p.rect_stroke(plate, 2., line, egui::StrokeKind::Inside);
            } else if lit {
                let line = Stroke::new(1., PARCHMENT);
                p.rect_stroke(plate, 2., line, egui::StrokeKind::Inside);
            }
            let alert = match item.place.sign {
                Some(Sign::Breached | Sign::Blocked(_)) => Some(BLOCKED),
                Some(Sign::Short(_) | Sign::Waits(_)) => Some(GOLD),
                Some(Sign::Closed) => Some(QUIET),
                _ => None,
            };
            if let Some(color) = alert {
                let edge = Rect::from_min_size(title.min, Vec2::new(2., title.height()));
                p.rect_filled(edge, 0., color);
            }
            if let Some(sign) = &item.place.sign {
                glyph(
                    &p,
                    title.min + PADDING + Vec2::new(5., 0.5 * item.text.size().y),
                    sign,
                );
            }
            let at = title.min + PADDING + Vec2::new(item.lead, 0.);
            p.galley(at, item.text.clone(), PARCHMENT);
            if let Some(roof) = item.roof {
                let at = egui::pos2(
                    visible.center().x,
                    visible.bottom() - PADDING.y - 0.5 * roof.size().y,
                );
                let status = Rect::from_center_size(at, roof.size());
                p.rect_filled(status.expand2(PADDING), 2., fill);
                roof.paint(&p, status);
            }
        };
        for item in &layout.items {
            if let Some(plate) = item.plate {
                paint(item, plate, over(plate));
                if takes(&item.place) {
                    pins.push((
                        plate,
                        format!("{} pin", item.place.name),
                        self.pick(&item.place),
                    ));
                }
            }
        }
        if let Some(i) = asked {
            let item = &layout.items[i];
            let half =
                |size: Vec2| Rect::from_min_max(safe.min + 0.5 * size, safe.max - 0.5 * size);
            let plate = |at: Pos2, way: Vec2, stem: f32, size: Vec2| {
                let off = way * (Vec2::splat(stem) + 0.5 * size);
                Rect::from_center_size(half(size).clamp(at + off), size)
            };
            let free = |taken: &[Rect], r: &Rect| !taken.iter().any(|t| t.intersects(r.expand(1.)));
            let ways = [-Vec2::Y, Vec2::Y, Vec2::X, -Vec2::X];
            let mut around = STEMS.iter().flat_map(|&stem| ways.map(|way| (way, stem)));
            let spot = around
                .find_map(|(way, stem)| {
                    let r = plate(item.at, way, stem, item.hit);
                    (free(&layout.taken, &r) && !r.contains(item.at)).then_some(r)
                })
                .unwrap_or_else(|| plate(item.at, -Vec2::Y, STEMS[0], item.hit));
            p.line_segment([item.at, spot.clamp(item.at)], Stroke::new(0.75, QUIET));
            paint(item, spot, true);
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
