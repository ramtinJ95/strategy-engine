//! A wing behind a building's body: a lower joined range under its own
//! roof. It reuses the body's kit: its side bays, plaster, frame timber
//! and shared window parts. Nothing of it crosses the body's back wall.
use super::{Facade, Panel, RoofFrame, THICKNESS, UP, body_roof};
use crate::geometry::{Model, Paint, Shape, TIMBER, Vec3};
use crate::kit::BuildingKit;
use crate::{Bay, Construction, Site};

/// Half the facade's 13 cm corner post, which must stay behind the join.
const POST: f32 = 0.065;

/// A back wing in the body's frame: its centre on the floor, the unit
/// normal of the body's back wall and the unit vector along it, its width
/// along that wall and its depth away from it, then its wall and rise.
pub(super) struct WingFrame {
    center: Vec3,
    back: Vec3,
    side: Vec3,
    width: f32,
    depth: f32,
    wall: f32,
    rise: f32,
    /// The body's side bays, which the wing repeats.
    bay: Bay,
    /// The wing's own roof form and its eave projection.
    form: crate::Roof,
    lip: f32,
}

impl WingFrame {
    /// The wing of a fitted `body` facing `front`, if its plan has one.
    pub(super) fn new(body: &Site, kit: &BuildingKit, front: Vec3) -> Option<Self> {
        let k = body.construction?;
        let wing = k.wing?;
        let (width, offset) = wing.span();
        let (wall, rise) = wing.walls(body);
        let side = front.cross(UP);
        let along = if front.x == 0. {
            body.size.y
        } else {
            body.size.x
        } as f32;
        let form = wing.roof();
        Some(Self {
            center: -front * ((along + wing.depth()) * 0.5) + side * offset,
            back: -front,
            side,
            width,
            depth: wing.depth(),
            wall,
            rise,
            bay: k.side_bay,
            form,
            lip: kit.eaves(Construction { roof: form, ..k }),
        })
    }

    /// The wing's roof, its ridge running away from the body. It has no
    /// overhang at the join and keeps a centimetre off the body's wall.
    pub(super) fn roof(&self, plaster: Paint) -> RoofFrame {
        RoofFrame {
            eaves: self.center + self.back * 0.005 + UP * self.wall,
            axis: self.back,
            width: self.depth - 0.01,
            depth: self.width,
            rise: self.rise,
            plaster,
            fitted: true,
            lip: self.lip,
            form: self.form,
            ends: [0., self.lip],
        }
    }
}

impl Model {
    pub(super) fn wing_floor(&mut self, f: &WingFrame, kit: &BuildingKit) {
        let size = |across: f32, height: f32, along: f32| {
            f.side.abs() * across + UP * height + f.back.abs() * along
        };
        // The plinth laps out on the three open sides only.
        self.block(
            f.center + f.back * 0.0225 + UP * 0.07,
            size(f.width + 0.09, 0.14, f.depth + 0.045),
            kit.foundation.paint(),
        );
        self.block(
            f.center + UP * 0.16,
            size(f.width - 0.02, 0.04, f.depth - 0.02),
            kit.floor.paint(),
        );
    }

    /// The end wall and both side walls; the body closes the fourth. The
    /// side walls' posts and plates stop at the body's wall face.
    pub(super) fn wing_walls(&mut self, f: &WingFrame, kit: &BuildingKit, plaster: Paint) {
        for n in [f.back, f.side, -f.side] {
            let (length, across, shift) = if n == f.back {
                (f.width, f.depth, 0.)
            } else {
                (f.depth - POST, f.width, POST * 0.5)
            };
            let line = f.center + n * (across * 0.5) - n * (THICKNESS * 0.5) + f.back * shift;
            self.facade(
                line,
                n,
                length,
                f.wall,
                Facade {
                    kit,
                    fitted: true,
                    plaster,
                    center: Panel::Bay(f.bay),
                    flanks: f.bay,
                },
            );
        }
    }
}

/// Whether a fitted site's wing roof stays under the body's: no point of
/// the wing's roof may reach the underside of the body's roof above it.
/// Both roofs come from the frames that `house` builds.
pub(crate) fn wing_clears(site: &Site, kit: &BuildingKit) -> bool {
    let body = site.body();
    let (front, _) = body.jamb();
    let Some(wing) = WingFrame::new(&body, kit, front) else {
        return true;
    };
    let mut over = Model::default();
    let frame = body_roof(&body, kit, Vec3::ZERO, front, TIMBER);
    over.roof(&frame, kit, body.landmark, TIMBER);
    let mut under = Model::default();
    under.roof(&wing.roof(TIMBER), kit, None, TIMBER);
    let faces = |m: &Model| -> Vec<[Vec3; 3]> {
        (m.pieces.iter())
            .filter_map(|&(shape, _)| match shape {
                Shape::Triangle(t) => Some(t),
                Shape::Block { .. } => None,
            })
            .collect()
    };
    // The body's roof seen from below: its sloping faces, not the upright
    // fascias and aprons.
    let roof: Vec<_> = faces(&over)
        .into_iter()
        .filter(|&t| height(t, t[0]).is_some())
        .collect();
    let underside = |p: Vec3| {
        (roof.iter())
            .filter_map(|&t| height(t, p))
            .fold(f32::INFINITY, f32::min)
    };
    // Over any overlap of a wing face and a body face both are planes, so
    // their gap is least at a corner of the overlap: a corner of one face
    // inside the other, or a crossing of their edges in plan.
    let mut points = Vec::new();
    for &(shape, _) in &under.pieces {
        if let Shape::Block { center, axes } = shape {
            for k in 0..8 {
                let sign = |bit: u32| if k & bit == 0 { -1. } else { 1. };
                points.push(center + axes[0] * sign(1) + axes[1] * sign(2) + axes[2] * sign(4));
            }
        }
    }
    for w in faces(&under) {
        points.extend(w);
        for t in &roof {
            points.extend(t.iter().filter_map(|&v| Some(v.with_y(height(w, v)?))));
            for i in 0..3 {
                let (a, b) = (w[i], w[(i + 1) % 3]);
                for j in 0..3 {
                    let (c, d) = (t[j], t[(j + 1) % 3]);
                    if let Some(s) = crossing(a, b, c, d) {
                        points.push(a.lerp(b, s));
                    }
                }
            }
        }
    }
    points.into_iter().all(|p| p.y < underside(p))
}

/// The height of triangle `t` straight above or below `p`, if `p` lies
/// within its plan; none for an upright triangle.
fn height([a, b, c]: [Vec3; 3], p: Vec3) -> Option<f32> {
    const EDGE: f32 = 1e-5;
    let (u, v, w) = (b - a, c - a, p - a);
    let det = u.x * v.z - u.z * v.x;
    if det.abs() < 1e-6 {
        return None;
    }
    let s = (w.x * v.z - w.z * v.x) / det;
    let t = (u.x * w.z - u.z * w.x) / det;
    (s >= -EDGE && t >= -EDGE && s + t <= 1. + EDGE).then_some(a.y + s * u.y + t * v.y)
}

/// Where segment `a`-`b` crosses segment `c`-`d` in plan, as a fraction
/// along `a`-`b`.
fn crossing(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> Option<f32> {
    let (r, q, e) = (b - a, d - c, c - a);
    let det = r.x * q.z - r.z * q.x;
    if det.abs() < 1e-9 {
        return None;
    }
    let s = (e.x * q.z - e.z * q.x) / det;
    let t = (e.x * r.z - e.z * r.x) / det;
    ((0. ..=1.).contains(&s) && (0. ..=1.).contains(&t)).then_some(s)
}
