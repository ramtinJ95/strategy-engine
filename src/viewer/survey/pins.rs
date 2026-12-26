use super::{
    GOLD, INK, PlacesKey, Rect, Survey, Ui,
    controls::{Control, Stage},
    egui,
    map::{Place, Sign, Thing, apart},
    needs::Roof,
    preview::BLOCKED,
};
use crate::harm::Target;
use crate::viewer::hud::{ACCENT, BODY, MARGIN, PARCHMENT, PIN_INK, QUIET, REPEAT, SMALL};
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
pub(super) type RoofPoints = (
    [u64; 4],
    std::collections::BTreeMap<String, Option<glam::Vec3>>,
);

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
    anchor: Pos2,
    ink: Ink,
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

#[derive(Clone, Copy)]
struct Ink {
    title: Vec2,
    status: Vec2,
}

impl Ink {
    fn size(self) -> Vec2 {
        Vec2::new(
            self.title.x.max(self.status.x),
            self.title.y + self.status.y,
        )
    }

    fn rects(self, center: Pos2) -> [Rect; 2] {
        [
            Rect::from_center_size(center - Vec2::Y * (0.5 * self.status.y), self.title),
            Rect::from_center_size(center + Vec2::Y * (0.5 * self.title.y), self.status),
        ]
    }
}

fn leader(at: Pos2, plate: Rect, ink: Ink) -> [Pos2; 2] {
    let end = ink
        .rects(plate.center())
        .into_iter()
        .filter(Rect::is_positive)
        .map(|r| r.clamp(at))
        .min_by(|a, b| a.distance_sq(at).total_cmp(&b.distance_sq(at)))
        .unwrap_or(plate.center());
    [at, end]
}

/// A point inside a real roof piece, not an empty corner of its projection.
fn roof_interior(model: &crate::geometry::Model) -> Option<glam::Vec3> {
    use crate::{Part, geometry::Shape};
    let mut best = None;
    let mut largest = 0.;
    for (part, pieces) in model.parts() {
        if part != Part::Roof {
            continue;
        }
        for (shape, _) in pieces {
            let (at, area) = match shape {
                Shape::Triangle([a, b, c]) => (
                    (a + b + c) / 3.,
                    0.25 * (b - a).cross(c - a).length_squared(),
                ),
                Shape::Block {
                    center,
                    axes: [a, b, c],
                } => (
                    center,
                    16. * a
                        .cross(b)
                        .length_squared()
                        .max(a.cross(c).length_squared())
                        .max(b.cross(c).length_squared()),
                ),
            };
            if area > largest {
                best = Some(at);
                largest = area;
            }
        }
    }
    best
}

fn crosses([a, b]: [Pos2; 2], [c, d]: [Pos2; 2]) -> bool {
    let side = |a: Pos2, b: Pos2, c: Pos2| (b - a).rot90().dot(c - a);
    side(a, b, c) * side(a, b, d) < 0. && side(c, d, a) * side(c, d, b) < 0.
}

struct Neighbourhood<'a> {
    hard: &'a [Rect],
    corridors: &'a [Walkway],
    scenery: &'a [Rect],
    own_body: Rect,
    roofs: &'a [Rect],
    anchors: &'a [Pos2],
    moving: std::ops::Range<usize>,
    placed: &'a [(Pos2, Rect, Ink)],
    urgent: bool,
}

pub(super) struct Walkway {
    ends: [Pos2; 2],
    half: Vec2,
    bounds: Rect,
}

impl Walkway {
    fn overlaps(&self, rect: Rect) -> bool {
        if !self.bounds.intersects(rect) {
            return false;
        }
        // A projected walking body swept along a road, not the large empty
        // corners of a diagonal road's bounding rectangle.
        let rect = rect.expand2(self.half);
        let [a, b] = self.ends;
        let mut enter = 0_f32;
        let mut leave = 1_f32;
        for (start, delta, low, high) in [
            (a.x, b.x - a.x, rect.left(), rect.right()),
            (a.y, b.y - a.y, rect.top(), rect.bottom()),
        ] {
            if delta.abs() < 1e-3 {
                if start < low || start > high {
                    return false;
                }
            } else {
                let [u, v] = [(low - start) / delta, (high - start) / delta];
                enter = enter.max(u.min(v));
                leave = leave.min(u.max(v));
            }
        }
        enter <= leave
    }
}

/// Fit against the four roof edges and actual gaps, not a window-wide grid.
/// The full hit margin participates, even where only a smaller chip is inked.
fn place_pin(
    roof: Rect,
    at: Pos2,
    size: Vec2,
    ink: Ink,
    safe: Rect,
    hood: &Neighbourhood<'_>,
) -> Option<Rect> {
    let centers = Rect::from_min_max(safe.min + 0.5 * size, safe.max - 0.5 * size);
    if !centers.is_positive() {
        return None;
    }
    let make = |center| Rect::from_center_size(centers.clamp(center), size);
    let clear = |r: Rect| {
        let r = r.expand(1.);
        !hood.hard.iter().any(|a| a.intersects(r)) && !hood.corridors.iter().any(|c| c.overlaps(r))
    };
    let fixed = || {
        hood.hard
            .iter()
            .enumerate()
            .filter(|(i, _)| !hood.moving.contains(i))
            .map(|(_, r)| r)
            .chain(
                hood.scenery
                    .iter()
                    .filter(|r| !hood.urgent && **r != hood.own_body),
            )
    };
    let cover = |r: Rect| {
        let r = Rect::from_center_size(r.center(), ink.size());
        hood.roofs
            .iter()
            .chain(hood.scenery.iter())
            .map(|other| {
                let overlap = r.intersect(*other);
                if overlap.is_positive() && *other != hood.own_body {
                    overlap.area()
                        * if *other == roof && !hood.urgent {
                            6.
                        } else {
                            12.
                        }
                } else {
                    0.
                }
            })
            .sum::<f32>()
    };
    let score = |r: Rect| {
        let line = leader(at, r, ink);
        let gap = line[0].distance_sq(line[1]);
        let association: f32 = hood
            .placed
            .iter()
            .map(|(other, plate, other_ink)| {
                let crossing = crosses(line, leader(*other, *plate, *other_ink));
                let reversed = (at.x - other.x) * (r.center().x - plate.center().x) < 0.
                    && (at.y - other.y).abs() < size.y
                    && (r.center().y - plate.center().y).abs() < size.y;
                if crossing || reversed { 100_000. } else { 0. }
            })
            .sum();
        // Do not let an early neighbour steal the caption space of a roof
        // still to be assigned. A small overlap of one's own roof is clearer
        // than a short line ending beside somebody else's house.
        let own = r.center().distance_sq(at);
        let foreign = hood
            .anchors
            .iter()
            .map(|other| (own - r.center().distance_sq(*other)).max(0.))
            .fold(0_f32, f32::max);
        cover(r) + gap * 4. + own * 2. + if hood.urgent { 0. } else { foreign * 8. } + association
    };
    let mut best: Option<Rect> = None;
    let mut best_score = f32::INFINITY;
    let offer = |r: Rect, best: &mut Option<Rect>, best_score: &mut f32| {
        let line = leader(at, r, ink);
        let lower = line[0].distance_sq(line[1]) * 4. + r.center().distance_sq(at) * 2.;
        if lower >= *best_score {
            return;
        }
        if clear(r) {
            let cost = score(r);
            if cost < *best_score {
                *best = Some(r);
                *best_score = cost;
            }
        }
    };
    let own = roof.expand2(0.5 * size + Vec2::splat(3.));
    // Start at the actual roof interior and its chip-sized neighbours. The
    // model's tall chimney bounds must not exclude the middle of its roof.
    for offset in [
        Vec2::ZERO,
        Vec2::new(0., -0.5 * size.y),
        Vec2::new(0., 0.5 * size.y),
        Vec2::new(-0.5 * size.x, 0.),
        Vec2::new(0.5 * size.x, 0.),
    ] {
        offer(make(at + offset), &mut best, &mut best_score);
    }
    // Fit to exclusion edges, and slide each roof-edge lane to a gap's ends.
    // Visit the own roof first, so distant candidates can be cheaply pruned.
    for obstacle in std::iter::once(&roof)
        .chain(fixed())
        .chain(hood.roofs)
        .chain(
            hood.corridors
                .iter()
                .filter(|c| c.bounds.intersects(own.expand2(size)))
                .map(|c| &c.bounds),
        )
    {
        let edge = obstacle.expand2(0.5 * size + Vec2::splat(3.));
        let nearest = edge.clamp(at);
        for at in [
            egui::pos2(nearest.x, edge.top()),
            egui::pos2(nearest.x, edge.bottom()),
            egui::pos2(edge.left(), nearest.y),
            egui::pos2(edge.right(), nearest.y),
            egui::pos2(edge.left(), own.top()),
            egui::pos2(edge.right(), own.top()),
            egui::pos2(edge.left(), own.bottom()),
            egui::pos2(edge.right(), own.bottom()),
            egui::pos2(own.left(), edge.top()),
            egui::pos2(own.right(), edge.top()),
            egui::pos2(own.left(), edge.bottom()),
            egui::pos2(own.right(), edge.bottom()),
        ] {
            offer(make(at), &mut best, &mut best_score);
        }
    }
    if best.is_none() {
        // A wide report or a crowded inspector can need a gap offset on both
        // axes. Only then visit exclusion corners; never scan empty pixels.
        for obstacle in fixed() {
            let edge = obstacle.expand2(0.5 * size + Vec2::splat(3.));
            for at in [
                edge.left_top(),
                edge.right_top(),
                edge.left_bottom(),
                edge.right_bottom(),
            ] {
                offer(make(at), &mut best, &mut best_score);
            }
        }
    }
    best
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
                // Shift-click on a pin is one on what it names.
                let adds = ui.input(|i| i.modifiers.contains(REPEAT.1));
                let control = match control {
                    Control::Select { id: Some(site) } if adds && self.holds_people(&site) => {
                        Some(Control::ChooseInside { site })
                    }
                    _ if adds && !self.chosen_so_far().is_empty() => None,
                    control => Some(control),
                };
                if let Some(control) = control {
                    self.control(control);
                }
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
    ) -> Arc<Vec<Walkway>> {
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
            let feet = [(a, ay), (b, by)].map(|(at, y)| projector.at_d(glam::dvec3(at.x, y, at.y)));
            let head = projector.at_d(glam::dvec3(a.x, ay + height, a.y));
            let rise = head - feet[0];
            let ends = feet.map(|at| at + 0.5 * rise);
            let half = Vec2::new(radius, radius + 0.5 * rise.y.abs());
            let bounds = Rect::from_two_pos(ends[0], ends[1]).expand2(half);
            if bounds.intersects(rect) {
                corridors.push(Walkway { ends, half, bounds });
            }
        }
        let corridors = Arc::new(corridors);
        self.derived.borrow_mut().corridors = Some((corridors_key, Arc::clone(&corridors)));
        corridors
    }

    fn build_pin_layout(
        &mut self,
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
        // A caption must never replace a site's central scene drag target.
        // Apply the same exclusion to every site, including off-screen names
        // when a focused camera brings their building into view.
        for place in spots_rc.iter() {
            let Thing::Site(id) = &place.thing else {
                continue;
            };
            let Some(site) = self.site(id) else { continue };
            let Some(y) = self.live.cache.rest(site.center) else {
                continue;
            };
            let center = pixel(site.center.as_vec2(), y + 2.);
            taken.push(Rect::from_center_size(center, Vec2::splat(18.)));
        }
        // Defensive pieces have scene gestures too, even without a name pin.
        for (_, site) in self.live.cache.barriers() {
            let Some(y) = self.live.cache.rest(site.plan.center) else {
                continue;
            };
            let center = pixel(site.plan.center.as_vec2(), y + 2.);
            taken.push(Rect::from_center_size(center, Vec2::splat(18.)));
        }
        // One pass keeps every real person and their group mark clickable.
        let people = self.kept_clear().map(|(at, marked)| {
            let [feet, head] = [-1., 1.].map(|y| pixel(at.xz().as_vec2(), at.y as f32 + y));
            let mut body = Rect::from_two_pos(feet, head);
            body = body.expand2(Vec2::new(0.25 * (feet.y - head.y), 2.));
            if marked {
                body |= super::groups::Mark::over(head);
            }
            body
        });
        let moving_start = taken.len();
        taken.extend(people);
        let moving = moving_start..taken.len();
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
        let bodies: Vec<_> = spots
            .iter()
            .map(|(_, _, place)| {
                let Thing::Site(id) = &place.thing else {
                    return Rect::NOTHING;
                };
                let Some(model) = self.live.cache.visible_model(id) else {
                    return Rect::NOTHING;
                };
                let body = projected(model.bounds, 0., 0.55);
                body.shrink2(body.size() * 0.25)
            })
            .collect();
        scenery.extend(bodies.iter().copied().filter(Rect::is_positive));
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
        let geometry = [
            self.live.cache.cache_id(),
            self.live.cache.revision() as u64,
            self.live.cache.layout_gen(),
            self.live.cache.published(),
        ];
        if self
            .hud
            .roof_points
            .as_ref()
            .is_none_or(|(key, _)| *key != geometry)
        {
            self.hud.roof_points = Some((geometry, Default::default()));
        }
        let roof_points = &mut self.hud.roof_points.as_mut().expect("roof geometry key").1;
        let (roofs, anchors): (Vec<_>, Vec<_>) = spots
            .iter()
            .map(|(at, _, place)| {
                let model = match &place.thing {
                    Thing::Site(id) => self.live.cache.visible_model(id),
                    _ => None,
                };
                model.map_or((Rect::from_center_size(*at, Vec2::ZERO), *at), |m| {
                    let interior = match &place.thing {
                        Thing::Site(id) => *roof_points
                            .entry(id.clone())
                            .or_insert_with(|| roof_interior(m)),
                        _ => None,
                    };
                    (
                        projected(m.bounds, 0.65, 1.),
                        interior.map_or(*at, |p| projector.at(p)),
                    )
                })
            })
            .unzip();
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
        let ink = |i: usize| Ink {
            title: names[i].1.size() + 2. * PADDING + Vec2::new(names[i].2, 0.),
            status: names[i]
                .4
                .map_or(Vec2::ZERO, |roof| roof.size() + 2. * PADDING),
        };
        let urgent = |i: usize| {
            matches!(
                spots[i].2.sign,
                Some(Sign::Breached | Sign::Short(_) | Sign::Waits(_) | Sign::Blocked(_))
            )
        };
        // Reserve urgent names first, then walk the neighbourhood in screen
        // order. Selection and hover never change who claims a gap first.
        let mut order: Vec<_> = (0..names.len()).collect();
        let obscured = |i: usize| self.hud.panels.iter().any(|r| r.contains_rect(roofs[i]));
        order.sort_by(|&a, &b| {
            obscured(a)
                .cmp(&obscured(b))
                .then_with(|| (!urgent(a)).cmp(&!urgent(b)))
                .then_with(|| names[a].0.x.total_cmp(&names[b].0.x))
        });
        let mut plates = vec![None; names.len()];
        let mut placed = Vec::new();
        for i in order {
            let name = &names[i];
            let spot = place_pin(
                roofs[i],
                anchors[i],
                name.3,
                ink(i),
                safe,
                &Neighbourhood {
                    hard: &taken,
                    corridors: &corridors,
                    scenery: &scenery,
                    own_body: bodies[i],
                    roofs: &roofs,
                    anchors: &anchors,
                    moving: moving.clone(),
                    placed: &placed,
                    urgent: urgent(i),
                },
            );
            if let Some(plate) = spot {
                taken.push(plate);
                placed.push((anchors[i], plate, ink(i)));
            }
            plates[i] = spot;
        }
        // At very distant zoom a name may collapse to a dot. Keep its roof
        // information visible, just as when the two markers were independent.
        let collapsed_roofs: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, (_, _, _, _, roof, _))| {
                if plates[i].is_none()
                    && let Some(roof) = roof
                    && let Some(plate) = place_pin(
                        roofs[i],
                        anchors[i],
                        roof.size() + 2. * PADDING,
                        Ink {
                            title: roof.size() + 2. * PADDING,
                            status: Vec2::ZERO,
                        },
                        safe,
                        &Neighbourhood {
                            hard: &taken,
                            corridors: &corridors,
                            scenery: &scenery,
                            own_body: bodies[i],
                            roofs: &roofs,
                            anchors: &anchors,
                            moving: moving.clone(),
                            placed: &placed,
                            urgent: urgent(i),
                        },
                    )
                {
                    taken.push(plate);
                    Some(plate)
                } else {
                    None
                }
            })
            .collect();
        let inks: Vec<_> = (0..names.len()).map(&ink).collect();
        let items = spots
            .into_iter()
            .zip(names)
            .zip(anchors)
            .zip(inks)
            .zip(plates)
            .zip(collapsed_roofs)
            .zip(room)
            .map(
                |(
                    (
                        (
                            (
                                (((_, selected, place), (at, text, lead, hit, roof, size)), anchor),
                                ink,
                            ),
                            plate,
                        ),
                        collapsed_roof,
                    ),
                    r,
                )| {
                    let shown = Rect::from_center_size(at, Vec2::splat(2. * DOT + 1.));
                    let dot_room = (plate.is_none() && free(&taken, &shown)).then_some(r);
                    LaidPin {
                        at,
                        anchor,
                        ink,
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
                let selected_road_owned = selected_road.map(str::to_owned);
                let selected_site_owned = selected_site.map(str::to_owned);
                let picked_id_owned = picked_id.cloned();
                let panels_owned: Vec<_> = self.hud.panels.iter().copied().map(rect_bits).collect();
                let built = Arc::new(self.build_pin_layout(&p, camera, rect, subject_seen));
                let key = PinLayoutKey {
                    camera,
                    rect: rect_b,
                    pixels_per_point: ppp,
                    subject_seen,
                    places_key,
                    now_stamp,
                    selected_road: selected_road_owned,
                    selected_site: selected_site_owned,
                    picked_id: picked_id_owned,
                    panels: panels_owned,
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
                let color = if item.selected { ACCENT } else { QUIET };
                let line = leader(item.anchor, plate, item.ink);
                p.line_segment(line, Stroke::new(1., color));
                p.circle_filled(line[0], 2., color);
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
