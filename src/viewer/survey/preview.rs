//! Project the worker's fitted plot, not a second placement solver.
use super::{Camera, GOLD, INK, Rect, egui};
use crate::regions::SitePreview;
use egui::{Color32, Painter, Pos2, Shape, Stroke};
use glam::{DVec2, Vec3Swizzles};

pub(super) const CLEAR: Color32 = Color32::from_rgb(116, 255, 215);
pub(super) const BLOCKED: Color32 = Color32::from_rgb(255, 102, 79);

// Use the very same painted pieces as the static model, including doors,
// joined wings and expanded kit parts. A single overlay mesh keeps the
// ghost visible through the building being moved, without publishing any
// geometry to the streamed world.
pub(super) fn shell(
    p: &Painter,
    rect: Rect,
    camera: Camera,
    model: &crate::geometry::Model,
    tint: Color32,
) {
    use crate::geometry::Shape;
    use glam::Vec3;
    let view = camera.view(model.bounds.map(|b| b.y as f32));
    let eye = camera.direction();
    let mut faces = Vec::new();
    let mut face = |points: [Vec3; 4], normal: Vec3, paint: [u8; 4]| {
        let centre = (points[0] + points[2]) * 0.5;
        let light = 0.78 + 0.22 * normal.dot(glam::vec3(-0.45, 0.8, 0.4));
        let color = |i: usize| ((paint[i] as f32 * 0.78 + tint[i] as f32 * 0.49) * light) as u8;
        let ink = Color32::from_rgba_unmultiplied(color(0), color(1), color(2), 201);
        faces.push((eye.dot(centre), points, ink));
    };
    for (part, pieces) in model.parts() {
        if part == crate::Part::Interior {
            continue;
        }
        for (shape, paint) in pieces {
            match shape {
                Shape::Triangle([a, b, c]) => {
                    let n = (b - a).cross(c - a).normalize_or_zero();
                    face([a, b, c, c], if n.dot(eye) < 0. { -n } else { n }, paint);
                }
                Shape::Block {
                    center,
                    axes: [x, y, z],
                } => {
                    let axes = [x, y, z, -x, -y, -z];
                    for corners in crate::render::BLOCK_FACES {
                        let n = axes[corners[0][0]];
                        if n.dot(eye) > 0. {
                            face(
                                corners.map(|[a, b, c]| center + axes[a] + axes[b] + axes[c]),
                                n.normalize(),
                                paint,
                            );
                        }
                    }
                }
            }
        }
    }
    faces.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut mesh = egui::Mesh::default();
    for (_, points, ink) in faces {
        let i = mesh.vertices.len() as u32;
        for v in points {
            let at = view.transform_point3(v);
            mesh.colored_vertex(
                rect.center() + egui::vec2(rect.width() * at.x, -rect.height() * at.y) * 0.5,
                ink,
            );
        }
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    }
    p.add(mesh);
}

/// The convex outline of some shapes of a model on screen.
fn silhouette(
    rect: Rect,
    camera: Camera,
    model: &crate::geometry::Model,
    shapes: impl Iterator<Item = crate::geometry::Shape>,
) -> Vec<Pos2> {
    use crate::geometry::Shape as Piece;
    let view = camera.view(model.bounds.map(|b| b.y as f32));
    let project = |v| {
        let at = view.transform_point3(v);
        rect.center() + egui::vec2(rect.width() * at.x, -rect.height() * at.y) * 0.5
    };
    let mut points = Vec::new();
    for piece in shapes {
        match piece {
            Piece::Triangle(t) => points.extend(t.map(project)),
            Piece::Block {
                center,
                axes: [x, y, z],
            } => {
                for a in [x, -x] {
                    for b in [y, -y] {
                        points.extend([center + a + b + z, center + a + b - z].map(project));
                    }
                }
            }
        }
    }
    // Monotone hull, lower and upper chains.
    points.sort_unstable_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let mut hull: Vec<Pos2> = Vec::new();
    for _ in 0..2 {
        let start = hull.len();
        for &c in &points {
            while hull.len() >= start + 2 {
                let b = hull[hull.len() - 1];
                let a = hull[hull.len() - 2];
                if (b - a).rot90().dot(c - b) > 0. {
                    break;
                }
                hull.pop();
            }
            hull.push(c);
        }
        hull.pop();
        points.reverse();
    }
    hull
}

/// Tint the named parts of a standing model: what a break would bring down.
pub(super) fn falling(
    p: &Painter,
    rect: Rect,
    camera: Camera,
    model: &crate::geometry::Model,
    parts: &[&str],
) {
    let shapes = |range: &std::ops::Range<usize>| {
        let pieces = model.pieces[range.clone()].iter();
        pieces.map(|(shape, _)| *shape).collect::<Vec<_>>()
    };
    let hulls: Vec<_> = (model.spans.iter())
        .filter(|s| parts.contains(&s.name))
        .map(|s| silhouette(rect, camera, model, shapes(&s.range).into_iter()))
        .collect();
    for hull in &hulls {
        p.add(Shape::convex_polygon(
            hull.clone(),
            BLOCKED.gamma_multiply(0.38),
            Stroke::NONE,
        ));
    }
    for hull in hulls {
        p.add(Shape::closed_line(hull, Stroke::new(2., BLOCKED)));
    }
}

/// What will stand, over the land and unlit so that it reads at night: its
/// outline, filled from the ground up to `done`.
pub(super) fn draft(
    p: &Painter,
    rect: Rect,
    camera: Camera,
    draft: &crate::regions::view::Draft,
    line: Color32,
    done: f32,
) {
    let hulls = hulls(rect, camera, &draft.model, draft.parts.as_deref());
    for hull in &hulls {
        let bounds = Rect::from_points(hull);
        let fill = |color: Color32| Shape::convex_polygon(hull.clone(), color, Stroke::NONE);
        p.add(fill(line.gamma_multiply(0.2)));
        let top = egui::lerp(bounds.bottom()..=bounds.top(), done);
        let built = Rect::from_min_max(egui::pos2(bounds.left(), top), bounds.max);
        (p.with_clip_rect(p.clip_rect().intersect(built))).add(fill(line.gamma_multiply(0.55)));
    }
    for hull in hulls {
        p.add(Shape::closed_line(
            hull.clone(),
            Stroke::new(4., INK.gamma_multiply(0.65)),
        ));
        p.add(Shape::closed_line(hull, Stroke::new(2., line)));
    }
}

/// Whether a point of the screen is inside the outline of what will stand.
pub(super) fn in_draft(
    rect: Rect,
    camera: Camera,
    draft: &crate::regions::view::Draft,
    at: Pos2,
) -> bool {
    let hulls = hulls(rect, camera, &draft.model, draft.parts.as_deref());
    hulls.iter().any(|hull| {
        let next = hull.iter().cycle().skip(1);
        let side = |(a, b): (&Pos2, &Pos2)| (*b - *a).rot90().dot(at - *a) > 0.;
        let mut sides = hull.iter().zip(next).map(side);
        let first = sides.next();
        first.is_some() && sides.all(|s| Some(s) == first)
    })
}

/// The outline on screen of each named part of a model, or of all of it.
fn hulls(
    rect: Rect,
    camera: Camera,
    model: &crate::geometry::Model,
    parts: Option<&[String]>,
) -> Vec<Vec<Pos2>> {
    let hull = |range: std::ops::Range<usize>| {
        let shapes = model.pieces[range].iter().map(|(shape, _)| *shape);
        silhouette(rect, camera, model, shapes)
    };
    let Some(parts) = parts else {
        return vec![hull(0..model.pieces.len())];
    };
    (model.spans.iter())
        .filter(|s| parts.iter().any(|part| part == s.name))
        .map(|s| hull(s.range.clone()))
        .collect()
}

/// Outline the outer silhouette of the same visible parts as the picker.
/// A roof or waterwheel can project well outside the foundation.
pub(super) fn outline(
    p: &Painter,
    rect: Rect,
    camera: Camera,
    model: &crate::geometry::Model,
    lifted: bool,
    selected: bool,
) -> Rect {
    let shown = (model.parts())
        .filter(|(part, _)| !(lifted && *part == crate::Part::Roof))
        .flat_map(|(_, pieces)| pieces.map(|(shape, _)| shape));
    let hull = silhouette(rect, camera, model, shown);
    let color = if selected { GOLD } else { Color32::WHITE };
    let bounds = Rect::from_points(&hull);
    p.add(Shape::closed_line(
        hull.clone(),
        Stroke::new(if selected { 5. } else { 3. }, INK.gamma_multiply(0.65)),
    ));
    p.add(Shape::closed_line(
        hull,
        Stroke::new(if selected { 3. } else { 1.5 }, color),
    ));
    bounds
}

pub(super) fn corners(lo: DVec2, hi: DVec2) -> [DVec2; 4] {
    [lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)]
}

/// Prefer the side of the cursor clear of the door and approach. Keep
/// the whole caption in the scene even at the edges of the viewport.
pub(super) fn caption(
    p: &Painter,
    rect: Rect,
    card: Rect,
    anchor: Rect,
    text: String,
    color: Color32,
) {
    let font = egui::FontId::proportional(crate::viewer::hud::BODY);
    let label = p.layout(text, font, color, (rect.width() - 32.).clamp(64., 245.));
    let size = label.size();
    let padding = egui::vec2(10., 6.);
    let bounds = rect.shrink(crate::viewer::hud::MARGIN).shrink2(padding);
    let anchor = anchor.expand(20.);
    let center = anchor.center() - size * 0.5;
    let choices = [
        egui::pos2(center.x, anchor.bottom()),
        egui::pos2(anchor.right(), center.y),
        egui::pos2(anchor.left() - size.x, center.y),
        egui::pos2(center.x, anchor.top() - size.y),
    ]
    .map(|at| at.min(bounds.max - size).max(bounds.min));
    // The card is in front of the scene; a caption behind it is unreadable.
    let clear = |at| !card.expand(12.).intersects(Rect::from_min_size(at, size));
    let at = choices
        .into_iter()
        .find(|&at| clear(at) && !anchor.shrink(1.).intersects(Rect::from_min_size(at, size)))
        .or_else(|| choices.into_iter().find(|&at| clear(at)))
        .unwrap_or(bounds.min);
    p.rect_filled(Rect::from_min_size(at, size).expand2(padding), 5., INK);
    p.galley(at, label, color);
}

/// Diagonals clipped to a projected plot, not to its box on screen.
pub(super) fn hatch(p: &Painter, [a, b, c, d]: [Pos2; 4], color: Color32) {
    let count = ((a.distance(b) + b.distance(c)) / 14.).ceil() as usize;
    for i in 1..count {
        let t = i as f32 / count as f32;
        for ends in [[a.lerp(b, t), a.lerp(d, t)], [c.lerp(d, t), c.lerp(b, t)]] {
            p.line_segment(ends, Stroke::new(2., color));
        }
    }
}

pub(super) fn cross(p: &Painter, center: Pos2) {
    p.circle_filled(center, 12., INK);
    for delta in [egui::vec2(6., 6.), egui::vec2(-6., 6.)] {
        p.line_segment([center - delta, center + delta], Stroke::new(3., BLOCKED));
    }
}

pub(super) fn ghost(
    p: &Painter,
    rect: Rect,
    camera: Camera,
    preview: &SitePreview,
    checking: bool,
    y: f32,
) -> Rect {
    let (Some(site), Some(reserved)) = (&preview.plan, preview.reserved) else {
        return Rect::NOTHING;
    };
    let tint = if preview.refusal.is_some() {
        BLOCKED
    } else if checking {
        GOLD
    } else {
        CLEAR
    };
    let project = |at: DVec2, y: f32| {
        let v = camera.project(glam::vec3(at.x as f32, y, at.y as f32));
        rect.min
            + egui::vec2(
                v.x * rect.width() / camera.size[0] as f32,
                v.y * rect.height() / camera.size[1] as f32,
            )
    };
    let y = preview
        .foundation
        .as_ref()
        .map_or(y, |f| f.elevation as f32);
    let ground = |at| project(at, y);
    let polygon = |points: Vec<Pos2>, color: Color32, alpha: u8| {
        p.add(Shape::convex_polygon(
            points,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha),
            Stroke::new(1.6, color),
        ));
    };
    // Outer clearance ring, then the actual canopy or wheel reservation.
    let base = reserved.map(ground);
    let mut bounds = Rect::from_points(&base);
    polygon(base.to_vec(), tint, 30);
    let frame = site.frame();
    let walls = site.parcel(0.).local;
    let fitted = site.padded(0.).local;
    if fitted != walls {
        let mut a = fitted.min;
        let mut b = fitted.max;
        for i in 0..2 {
            if fitted.min[i] < walls.min[i] {
                b[i] = walls.min[i];
            }
            if fitted.max[i] > walls.max[i] {
                a[i] = walls.max[i];
            }
        }
        let strip = corners(a, b).map(|c| ground(frame.world(c)));
        polygon(strip.to_vec(), GOLD, 122);
    }
    let id = preview.edit.id();
    let mut model = crate::geometry::Model::build(id, site, y, 0.);
    if let Some(base) = &preview.foundation {
        base.extend(&mut model, site);
    }
    shell(p, rect, camera, &model, tint);
    if preview.refusal.is_some() {
        hatch(p, base, INK.gamma_multiply(0.6));
        cross(p, bounds.center());
    }
    let Some((door, outside)) = site.entrance() else {
        return bounds;
    };
    bounds.extend_with(ground(outside));
    // The loaded sweep runs from the road to half a metre inside.
    // Trace its actual profile, including the individual risers.
    let path: Vec<_> = if let Some(loaded) = &preview.loaded {
        let width = loaded.size.x as f32 * rect.width() / camera.span;
        let lift = loaded.size.y * 0.5 + crate::geometry::BODY_CLEARANCE;
        let foot = |v: glam::DVec3| project(v.xz(), (v.y - lift) as f32);
        for pair in loaded.points.windows(2) {
            p.line_segment(
                [foot(pair[0]), foot(pair[1])],
                Stroke::new(width, INK.gamma_multiply(0.65)),
            );
        }
        if let crate::MotionStatus::Blocked { hit } = &loaded.status {
            p.circle_stroke(foot(hit.position), 8., Stroke::new(3., BLOCKED));
        }
        loaded
            .points
            .iter()
            .rev()
            .skip(1)
            .copied()
            .map(foot)
            .collect()
    } else {
        preview.path.iter().copied().map(ground).collect()
    };
    let path_ink = if site.disconnected { BLOCKED } else { GOLD };
    for &[a, b] in path.array_windows() {
        bounds.extend_with(b);
        p.line_segment([a, b], Stroke::new(3., path_ink));
    }
    if site.disconnected && path.len() > 1 {
        let mid = path[path.len() / 2 - 1].lerp(path[path.len() / 2], 0.5);
        cross(p, mid);
        return bounds;
    }
    if let Some(&landing) = path.last() {
        p.circle_filled(landing, 5., GOLD);
        p.circle_stroke(landing, 5., Stroke::new(1.5, INK));
    }
    let arrow = ground(door) - ground(outside);
    p.arrow(ground(outside), arrow, Stroke::new(5., INK));
    p.arrow(ground(outside), arrow, Stroke::new(3., tint));
    p.circle_filled(ground(door), 6., INK);
    p.circle_filled(ground(door), 4., tint);
    bounds
}
