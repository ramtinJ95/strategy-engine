//! Wings against a building's body: lower joined ranges under their own
//! roofs, or round ends under a cone. They reuse the body's kit: its side
//! bays, plaster, frame timber, stone, tiles and shared window parts.
//! Nothing of a wing crosses the body's walls.
use super::{Facade, Panel, RoofFrame, THICKNESS, UP, body_roof};
use crate::geometry::{Model, Paint, Shape, TIMBER, Vec3};
use crate::kit::{BuildingKit, Plan, Wing};
use crate::spatial::Bounds;
use crate::{Bay, Construction, Part, Side, Site};
use glam::Vec3Swizzles;
use std::f32::consts::PI;

/// Half the facade's 13 cm corner post, which must stay behind the join.
const POST: f32 = 0.065;

/// How far the dressing of the body's walls laps out past them: plinths,
/// foundation, window trim and loft brackets, which a wing covers. What
/// reaches further, a wheel, a canopy or a landing, it may not.
const LAP: f64 = 0.2;

/// Faces of a round end's half circle, in its walls and its cone.
const FACES: u32 = 8;

/// The tile bed under a roof's tiles at the wall, as `roof` lays it.
const BED: f32 = 0.09;

/// A wing in the body's frame: its centre on the floor, the outward unit
/// normal of the body wall it joins and the unit vector along that wall,
/// its width along the wall and its depth away from it, then its wall
/// and rise.
pub(super) struct WingFrame {
    center: Vec3,
    pub(super) out: Vec3,
    along: Vec3,
    width: f32,
    depth: f32,
    pub(super) wall: f32,
    rise: f32,
    /// The body's side bays, which the wing repeats.
    bay: Bay,
    /// The wing's own roof form and its eave projection.
    form: crate::Roof,
    lip: f32,
    plan: Plan,
}

impl WingFrame {
    /// The `wings` against a fitted `body` in the model's frame.
    pub(super) fn all(body: &Site, wings: &[Wing], kit: &BuildingKit) -> Vec<Self> {
        let (Some(k), Some(door)) = (body.construction, body.door) else {
            return Vec::new();
        };
        (wings.iter())
            .map(|&wing| {
                let n = wing.side().normal(door);
                let out = Vec3::new(n.x as f32, 0., n.y as f32);
                let along = UP.cross(out);
                let reach = n.abs().dot(body.size) as f32 * 0.5;
                let (width, offset) = wing.span();
                let (wall, rise) = wing.walls(body);
                let form = wing.roof();
                Self {
                    center: out * (reach + wing.depth() * 0.5) + along * offset,
                    out,
                    along,
                    width,
                    depth: wing.depth(),
                    wall,
                    rise,
                    bay: k.side_bay,
                    form,
                    lip: kit.eaves(Construction { roof: form, ..k }),
                    plan: wing.plan(),
                }
            })
            .collect()
    }

    /// The span the wing covers along the body wall facing `n`, from
    /// that wall's centre, if it joins that wall.
    pub(super) fn join(&self, n: Vec3) -> Option<[f32; 2]> {
        let offset = self.center.dot(self.along);
        (self.out == n).then_some([offset - self.width * 0.5, offset + self.width * 0.5])
    }

    /// The ground the wing stands on, in plan, for a body centred at
    /// `at`.
    fn plan(&self, at: glam::DVec2) -> Bounds {
        let center = at + self.center.xz().as_dvec2();
        let half = (self.along.abs() * self.width + self.out.abs() * self.depth) * 0.5;
        let half = half.xz().as_dvec2();
        Bounds {
            min: center - half,
            max: center + half,
        }
    }

    /// The outside of its walls in plan, in the body's frame.
    pub(super) fn outline(&self) -> Vec<[Vec3; 2]> {
        let side = self.along * (self.width * 0.5);
        let [mut a, end] = [self.root() - side, self.root() + side];
        let turns: Vec<Vec3> = match self.plan {
            Plan::Round => {
                let (radius, _, center) = self.round();
                let corner = |k| center + self.toward(Self::corner(k)) * radius;
                (0..=FACES).map(corner).chain([end]).collect()
            }
            _ => {
                let out = self.out * self.depth;
                vec![a + out, end + out, end]
            }
        };
        let step = |b| [std::mem::replace(&mut a, b), b];
        turns.into_iter().map(step).collect()
    }

    /// Where the wing meets the body's wall, on the floor.
    fn root(&self) -> Vec3 {
        self.center - self.out * (self.depth * 0.5)
    }

    /// A round end's radius, its straight walls' length out from the body
    /// and the centre of its half circle, on the floor.
    fn round(&self) -> (f32, f32, Vec3) {
        let radius = self.width * 0.5;
        let neck = self.depth - radius;
        (radius, neck, self.root() + self.out * neck)
    }

    /// The direction `angle` from the wing's outward axis towards `along`.
    fn toward(&self, angle: f32) -> Vec3 {
        self.out * angle.cos() + self.along * angle.sin()
    }

    /// The angle of corner `k` of a round end's half circle.
    fn corner(k: u32) -> f32 {
        PI * (k as f32 / FACES as f32 - 0.5)
    }

    /// The wing's roof, its ridge running away from the body. It has no
    /// overhang at the join and keeps a centimetre off the body's wall.
    fn roof(&self, plaster: Paint) -> RoofFrame {
        RoofFrame {
            eaves: self.center + self.out * 0.005 + UP * self.wall,
            axis: self.out,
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
            f.along.abs() * across + UP * height + f.out.abs() * along
        };
        if f.plan == Plan::Round {
            // The plinth under the straight walls; the half circle's
            // plinth runs round with its walls. The boards fill the
            // straight part up to the half circle's centre line, then two
            // strips whose outer corners stand on the circle inside the
            // round walls, so no board shows past them.
            let (radius, neck, center) = f.round();
            self.block(
                f.root() + f.out * (neck * 0.5 + 0.0175) + UP * 0.07,
                size(f.width + 0.09, 0.14, neck - 0.035),
                kit.foundation.paint(),
            );
            self.block(
                f.root() + f.out * (neck * 0.5) + UP * 0.16,
                size(f.width - 0.02, 0.04, neck),
                kit.floor.paint(),
            );
            let inside = radius * (PI / (2 * FACES) as f32).cos() - THICKNESS;
            let (sin, cos) = (PI / 6.).sin_cos();
            for [from, to, half] in [[0., sin, cos], [sin, cos, sin]] {
                self.block(
                    center + f.out * (inside * (from + to) * 0.5) + UP * 0.16,
                    size(inside * half * 2., 0.04, inside * (to - from)),
                    kit.floor.paint(),
                );
            }
            return;
        }
        // The plinth laps out on the three open sides only. Its fourth
        // edge tucks a centimetre under the body's, clear of the body's
        // corner posts standing on the join.
        self.block(
            f.center + f.out * 0.0175 + UP * 0.07,
            size(f.width + 0.09, 0.14, f.depth + 0.055),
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
        if f.plan == Plan::Round {
            return self.round_walls(f, kit, plaster);
        }
        for n in [f.out, f.along, -f.along] {
            let (length, across, shift) = if n == f.out {
                (f.width, f.depth, 0.)
            } else {
                (f.depth - POST, f.width, POST * 0.5)
            };
            let line = f.center + n * (across * 0.5) - n * (THICKNESS * 0.5) + f.out * shift;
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
                    joins: &[],
                },
            );
        }
    }

    /// A round end's walls: two straight walls out from the body, as a
    /// joined wing's side walls, then a half circle of plastered faces
    /// between a stone plinth and a timber plate, with posts at every
    /// other corner and two slit windows looking out obliquely, one
    /// either side of its middle, unless the body's side bays are solid.
    fn round_walls(&mut self, f: &WingFrame, kit: &BuildingKit, plaster: Paint) {
        let (radius, neck, center) = f.round();
        let timber = kit.frame.paint();
        for n in [f.along, -f.along] {
            let line = f.root() + n * (radius - THICKNESS * 0.5) + f.out * ((neck + POST) * 0.5);
            self.facade(
                line,
                n,
                neck - POST,
                f.wall,
                Facade {
                    kit,
                    fitted: true,
                    plaster,
                    center: Panel::Bay(Bay::Solid),
                    flanks: Bay::Solid,
                    joins: &[],
                },
            );
        }
        let half = PI / (2 * FACES) as f32;
        let apothem = radius * half.cos();
        // Each face laps a centimetre into the next at the corners.
        let length = 2. * radius * half.sin() + 0.02;
        let plate = f.wall - 0.16;
        let slit = &kit.slit;
        let glazed = crate::kit::parts::parts().id(&slit.part);
        for k in 0..FACES {
            let n = f.toward(WingFrame::corner(k) + half);
            let t = UP.cross(n);
            let course = |m: &mut Self,
                          [bottom, top]: [f32; 2],
                          depth: f32,
                          width: f32,
                          shift: f32,
                          paint| {
                m.oriented_block(
                    center
                        + n * (apothem - THICKNESS * 0.5)
                        + t * shift
                        + UP * ((bottom + top) * 0.5),
                    t * (width * 0.5),
                    UP * ((top - bottom) * 0.5),
                    n * (depth * 0.5),
                    paint,
                );
            };
            course(
                self,
                [0., 0.14],
                THICKNESS + 0.09,
                length,
                0.,
                kit.foundation.paint(),
            );
            course(
                self,
                [plate, f.wall],
                THICKNESS + 0.04,
                length + 0.02,
                0.,
                timber,
            );
            let windowed = f.bay != Bay::Solid && (k + 2 == FACES / 2 || k == FACES / 2 + 1);
            if !windowed {
                course(self, [0.14, plate], THICKNESS, length, 0., plaster);
                continue;
            }
            let rough = slit.width + 0.04;
            let head = slit.head + 0.02;
            course(self, [0.14, slit.sill], THICKNESS, length, 0., plaster);
            course(self, [head, plate], THICKNESS, length, 0., plaster);
            let jamb = (length - rough) * 0.5;
            for sign in [-1., 1.] {
                let shift = sign * (rough + jamb) * 0.5;
                course(self, [slit.sill, head], THICKNESS, jamb, shift, plaster);
            }
            let frame = (
                center + n * (apothem - THICKNESS * 0.5) + UP * ((slit.sill + slit.head) * 0.5),
                [t, UP, n],
                Vec3::new(slit.width * 0.5, (slit.head - slit.sill) * 0.5, 1.),
            );
            self.place(kit, glazed, frame, [kit.glass.paint(), plaster]);
        }
        let height = f.wall - 0.14;
        for k in (2..FACES).step_by(2) {
            let n = f.toward(WingFrame::corner(k));
            self.oriented_block(
                center + n * (radius - THICKNESS * 0.5) + UP * (height * 0.5),
                UP.cross(n) * 0.065,
                UP * (height * 0.5),
                n * 0.135,
                timber,
            );
        }
    }

    /// A wing's roof: a joined wing's gable, or a round end's cone. The
    /// cone's tiles meet the body's wall as two slopes under a ridge that
    /// runs out to its apex over the half circle's centre, with a timber
    /// fascia round the eave and a finial on the apex.
    pub(super) fn wing_roof(
        &mut self,
        f: &WingFrame,
        kit: &BuildingKit,
        plaster: Paint,
        tile: Paint,
    ) {
        if f.plan != Plan::Round {
            return self.roof(&f.roof(plaster), kit, None, tile, None);
        }
        let (radius, _, center) = f.round();
        let timber = kit.frame.paint();
        let pitch = (f.rise - BED) / radius;
        let reach = radius + f.lip;
        let rim = UP * (f.wall + BED - pitch * f.lip);
        let apex = center + UP * (f.wall + f.rise);
        let ridge = f.root() + f.out * 0.005 + UP * (f.wall + f.rise);
        let edge = |at: Vec3, n: Vec3| at + rim + n * reach;
        let fascia = |m: &mut Self, a: Vec3, b: Vec3| {
            let down = UP * 0.12;
            m.quad([a, b, b - down, a - down], timber);
        };
        for sign in [-1., 1.] {
            let n = f.along * sign;
            let foot = edge(f.root() + f.out * 0.005, n);
            let end = edge(center, n);
            self.quad([ridge, apex, end, foot], tile);
            fascia(self, foot, end);
        }
        for k in 0..FACES {
            let a = edge(center, f.toward(WingFrame::corner(k)));
            let b = edge(center, f.toward(WingFrame::corner(k + 1)));
            self.triangle([a, b, apex], tile);
            fascia(self, a, b);
        }
        self.block(apex + UP * 0.12, Vec3::new(0.12, 0.3, 0.12), timber);
    }
}

impl BuildingKit {
    /// A building's plan by the kit's rules, and its wings by the roofs and
    /// parts the building builds.
    pub(crate) fn validate(&self, site: &Site, door: Side, c: Construction) -> Result<(), String> {
        self.validate_plan(site, door, c)?;
        if c.wings.is_empty() {
            return Ok(());
        }
        let mut parcel = site.clone();
        parcel.door = Some(door);
        parcel.construction = Some(c);
        if !wing_clears(&parcel, self) {
            return Err("a wing's roof must stay under the body's eaves".into());
        }
        if !wing_room(&parcel, self) {
            return Err("a wing may not stand on what the building builds outside its body".into());
        }
        Ok(())
    }
}

/// Whether a fitted site's wings stay under the body's roof and clear of
/// each other: no point of a wing's roof may reach the underside of the
/// body's roof above it, and no two wing roofs may overlap in plan. All
/// roofs come from the frames that `house` builds.
fn wing_clears(site: &Site, kit: &BuildingKit) -> bool {
    let site = site.upright();
    let body = site.body();
    let (front, _) = body.jamb();
    let roof = |frame: &RoofFrame, landmark| {
        let mut m = Model::default();
        m.roof(frame, kit, landmark, TIMBER, None);
        m
    };
    let over = roof(
        &body_roof(&body, kit, Vec3::ZERO, front, TIMBER),
        body.landmark,
    );
    let joined = site.construction.map(|c| c.wings).unwrap_or_default();
    let wings: Vec<_> = (WingFrame::all(&body, &joined, kit).iter())
        .map(|w| {
            let mut m = Model::default();
            m.wing_roof(w, kit, TIMBER, TIMBER);
            m
        })
        .collect();
    wings.iter().enumerate().all(|(i, wing)| {
        gap(&over, wing) > 0.
            && wings[..i]
                .iter()
                .all(|other| gap(other, wing).is_infinite())
    })
}

/// How far the sloping faces of `upper` stand above `lower` at their
/// closest, wherever one lies over the other in plan; infinite where they
/// never do. Over any overlap of two faces both are planes, so their gap
/// is least at a corner of the overlap: a corner of one face inside the
/// other, or a crossing of their edges in plan.
fn gap(upper: &Model, lower: &Model) -> f32 {
    let faces = |m: &Model| -> Vec<[Vec3; 3]> {
        (m.pieces.iter())
            .filter_map(|&(shape, _)| match shape {
                Shape::Triangle(t) => Some(t),
                Shape::Block { .. } => None,
            })
            .collect()
    };
    // Seen from below: the sloping faces, not the upright fascias.
    let roof: Vec<_> = faces(upper)
        .into_iter()
        .filter(|&t| height(t, t[0]).is_some())
        .collect();
    let mut points = Vec::new();
    for &(shape, _) in &lower.pieces {
        if let Shape::Block { center, axes } = shape {
            for k in 0..8 {
                let sign = |bit: u32| if k & bit == 0 { -1. } else { 1. };
                points.push(center + axes[0] * sign(1) + axes[1] * sign(2) + axes[2] * sign(4));
            }
        }
    }
    for w in faces(lower) {
        points.extend(w);
        for t in &roof {
            points.extend(t.iter().filter_map(|&v| Some(v.with_y(height(w, v)?))));
            for i in 0..3 {
                let (a, b) = (w[i], w[(i + 1) % 3]);
                for j in 0..3 {
                    if let Some(s) = crossing(a, b, t[j], t[(j + 1) % 3]) {
                        points.push(a.lerp(b, s));
                    }
                }
            }
        }
    }
    (points.into_iter())
        .flat_map(|p| roof.iter().filter_map(move |&t| Some(height(t, p)? - p.y)))
        .fold(f32::INFINITY, f32::min)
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

/// Whether a fitted site's wings keep off everything its body builds or
/// reserves outside its own walls: a wheel and its reach, a canopy, a
/// landing. The body is built alone, as `house` builds it; its roof,
/// which the wings stand under, is left to [`wing_clears`].
fn wing_room(site: &Site, kit: &BuildingKit) -> bool {
    let site = site.upright();
    let body = site.body();
    let mut m = Model::default();
    m.house(&body, TIMBER, TIMBER, kit);
    let taken: Vec<_> = (m.outside(body.parcel(LAP), &[Part::Roof, Part::Door]))
        .map(|[lo, hi]| Bounds {
            min: lo.xz(),
            max: hi.xz(),
        })
        .chain([body.padded(0.).bounds()])
        .collect();
    let joined = site.construction.map(|c| c.wings).unwrap_or_default();
    // A wing touches the body along its join; only a true overlap counts.
    (WingFrame::all(&body, &joined, kit).iter())
        .map(|w| w.plan(body.center).expanded(-0.01))
        .all(|strip| taken.iter().all(|&t| !t.overlaps(strip)))
}
