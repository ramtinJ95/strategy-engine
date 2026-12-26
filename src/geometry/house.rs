//! Emit the same parts for drawing, picking, collision and rain cover.
use super::{Model, Paint, Part, STONE, Site, TIMBER, Vec3, ground, painted, turned};
use crate::{
    Bay, Finish, Landmark, Roof, Side,
    kit::{BuildingKit, Fixture, PLATE},
};
use glam::DVec2;

pub(crate) use crate::basis::FLOOR;
const THICKNESS: f32 = 0.16;
const DOOR_FRAME: f32 = 0.25;
// A 2 cm lap tolerates accumulated world-space rounding at 10 km.
// The assembly sweep requires 1 cm to remain after rounding.
const LAP: f32 = 0.02;

const UP: Vec3 = Vec3::Y;

mod craft;
mod walls;
mod wing;
pub(crate) use crate::kit::bays;
use crate::kit::{ROOFS, Sides, TURRETS, WALLS, WHEELS, WING_ROOFS, WINGS};
use glam::{Vec2, Vec3Swizzles};
use wing::WingFrame;

// Assemble the kit locally, then translate the whole model once. Share
// the coarsest f32 spacing anywhere on the parcel, including its trim.
// A sum of grid coordinates is exact on both sides of an exponent change.
#[derive(Clone, Copy)]
struct Grid(f32);

impl Grid {
    fn for_site(site: &Site) -> Self {
        Self::for_rect(site.center, site.size)
    }

    fn for_rect(center: DVec2, size: DVec2) -> Self {
        let far = (center.abs() + size * 0.5).max_element() as f32 + 2.;
        Self(far.next_up() - far)
    }

    fn snap(self, v: Vec3) -> Vec3 {
        (v / self.0).round() * self.0
    }
}

#[derive(Clone, Copy)]
enum Panel {
    Entrance(f32),
    Bay(Bay),
}

struct Facade<'a> {
    kit: &'a BuildingKit,
    fitted: bool,
    plaster: Paint,
    center: Panel,
    flanks: Bay,
    /// Spans along the wall, from its centre, that joined wings cover.
    joins: &'a [[f32; 2]],
}

/// The name for the side `n` faces, for a door facing `front`.
pub(super) fn on_side(names: Sides, front: Vec3, n: Vec3) -> &'static str {
    let along = n.dot(front);
    names[match UP.cross(front).dot(n) {
        _ if along > 0.5 => 0,
        _ if along < -0.5 => 1,
        right if right < 0. => 2,
        _ => 3,
    }]
}

/// The wall of a building that faces `out`, a direction in its own frame.
pub(crate) fn wall_facing(site: &Site, out: DVec2) -> &'static str {
    on_side(WALLS, site.upright_jamb().0, ground(out, 0.))
}

/// One wall round the rooms of a building, on the ground, and whether it
/// still stands. Light inside passes only where none does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoomWall {
    pub ends: [Vec2; 2],
    /// Its height over the floor.
    pub top: f32,
    pub up: bool,
}

impl Site {
    /// The walls round the rooms of a building: each side of its body,
    /// which runs on behind a wing, and the outside of every wing.
    pub(crate) fn room_walls(&self) -> Vec<RoomWall> {
        let kit = crate::kit::kit().expect("building kit validated at placement");
        let Some(door) = self.door else {
            return Vec::new();
        };
        let body = self.body();
        let front = ground(door.normal(), 0.);
        let up = |name| kit.parts.stands(name, &self.broken);
        let world = |p: Vec3| (body.center + self.frame().turn(p.as_dvec3().xz())).as_vec2();
        let mut walls = Vec::new();
        let mut add = |[a, b]: [Vec3; 2], top, name| {
            walls.push(RoomWall {
                ends: [world(a), world(b)],
                top,
                up: up(name),
            });
        };
        let joined = self.construction.map(|c| c.wings).unwrap_or_default();
        let wings = WingFrame::all(&body, &joined, kit);
        let half = ground(body.size * 0.5, 0.);
        let wall = body.wall_height.unwrap_or(3.);
        for n in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
            let along = UP.cross(n);
            let (line, reach) = (n * half.dot(n.abs()), half.dot(along.abs()));
            let ends = [-reach, reach].map(|s| line + along * s);
            add(ends, wall, on_side(WALLS, front, n));
        }
        for wing in &wings {
            for ends in wing.outline() {
                add(ends, wing.wall, on_side(WINGS, front, wing.out));
            }
        }
        walls
    }
}

pub(super) struct RoofFrame {
    pub eaves: Vec3,
    pub axis: Vec3,
    pub width: f32,
    pub depth: f32,
    pub rise: f32,
    pub plaster: Paint,
    pub fitted: bool,
    pub lip: f32,
    pub form: Roof,
    /// How far the roof runs past its gable or hip ends at -axis and
    /// +axis. An end that meets another range's wall stops there.
    pub ends: [f32; 2],
}

impl RoofFrame {
    /// Half the ridge of a hipped roof, however much its landmark needs.
    fn hip_ridge(&self, kit: &BuildingKit, landmark: Option<Landmark>) -> f32 {
        let end = self.depth * 0.5 * (1. - kit.hip.ridge_fraction);
        (self.width * 0.5 - end).max(self.seat(landmark))
    }

    /// How high over the eaves the roof lies at an offset from its middle,
    /// and the way the face there looks out.
    pub(super) fn face_at(&self, kit: &BuildingKit, at: Vec3) -> (f32, Vec3) {
        let across = self.axis.cross(UP);
        let (u, v) = (at.dot(self.axis), at.dot(across));
        let half = self.width * 0.5;
        let slope = 1. - v.abs() / (self.depth * 0.5);
        let end = match self.form {
            Roof::Hip => (half - u.abs()) / (half - self.hip_ridge(kit, None)),
            _ => f32::INFINITY,
        };
        let out = if end < slope {
            self.axis * u.signum()
        } else {
            across * v.signum()
        };
        (self.rise * slope.min(end).max(0.), out)
    }
}

/// A body's roof frame, as `house` builds it at `c` facing `front`.
fn body_roof(site: &Site, kit: &BuildingKit, c: Vec3, front: Vec3, plaster: Paint) -> RoofFrame {
    let fitted = site.construction.is_some();
    let (w, d) = (site.size.x as f32, site.size.y as f32);
    let (width, depth) = if front.x == 0. { (w, d) } else { (d, w) };
    let form = site.construction.map_or(Roof::Gable, |c| c.roof);
    // The positive ridge end carries the wheel. Put it at the
    // back on deep hips; ties run across the entrance as on gables.
    let (axis, width, depth) = if form == Roof::Hip && depth > width {
        (-front, depth, width)
    } else if fitted || site.landmark.is_some() {
        (UP.cross(front), width, depth)
    } else {
        (Vec3::X, w, d)
    };
    let lip = site.construction.map_or(0., |c| kit.eaves(c));
    RoofFrame {
        eaves: c + UP * site.wall_height.unwrap_or(3.),
        axis,
        width,
        depth,
        rise: site.rise(),
        plaster,
        fitted,
        lip,
        form,
        ends: [lip; 2],
    }
}

/// Whether bay `i` of `count` along a wall of `length` keeps clear of
/// every span a joined wing covers. A wing that covers or cuts a bay
/// leaves it solid wall: no opening, frame or bracket shows at the join
/// outside or inside the wing.
pub(super) fn clear(joins: &[[f32; 2]], i: u32, count: u32, length: f32) -> bool {
    let bay = length / count as f32;
    let lo = i as f32 * bay - length * 0.5;
    let hi = lo + bay;
    joins.iter().all(|&[a, b]| b <= lo + 1e-3 || a >= hi - 1e-3)
}

impl Site {
    /// Whether it stands on courses of stone, for what it carries or takes in.
    pub(crate) fn workshop(&self) -> bool {
        self.loading_bay() || !self.carries().is_empty()
    }

    /// The parts its shape carries.
    pub(crate) fn carries(&self) -> &'static [Fixture] {
        let kit = crate::kit::kit().expect("building kit validated at placement");
        self.construction
            .map_or(&[], |c| &kit.building(c.archetype).carries)
    }

    pub(crate) fn loading_bay(&self) -> bool {
        self.construction
            .is_some_and(|c| c.front_bay == Bay::Loading)
    }

    // Outward normal and jamb centre of the paired opening in the upright
    // plot, relative to the parcel's centre, without cloning `Site`.
    pub(crate) fn upright_jamb(&self) -> (Vec3, Vec3) {
        let (body_center, body_size) = self.upright_body_rect();
        let (front, depth) = match self.door.unwrap() {
            Side::North => (-Vec3::Z, body_size.y),
            Side::South => (Vec3::Z, body_size.y),
            Side::East => (Vec3::X, body_size.x),
            Side::West => (-Vec3::X, body_size.x),
        };
        let shift = body_center - self.center;
        (
            front,
            ground(shift, 0.)
                + Grid::for_rect(body_center, body_size)
                    .snap(front * (depth as f32 * 0.5 - THICKNESS * 0.5)),
        )
    }

    // Outward normal and jamb centre of the paired opening, relative to
    // the parcel's centre. It stands in the body's front wall. Shared by
    // assembly and the renderer; the leaves do not move this plane.
    pub(crate) fn jamb(&self) -> (Vec3, Vec3) {
        let (front, at) = self.upright_jamb();
        if self.turn != 0. {
            let frame = self.frame();
            return (turned(frame, front), turned(frame, at));
        }
        (front, at)
    }
}

impl Model {
    pub(super) fn house(&mut self, site: &Site, plaster: Paint, tile: Paint, kit: &BuildingKit) {
        let fittings = site.construction.map_or(&[][..], |c| {
            kit.building(c.archetype).wall_fittings.as_slice()
        });
        self.house_with_fittings(site, plaster, tile, kit, fittings);
    }

    pub(super) fn house_with_fittings(
        &mut self,
        site: &Site,
        plaster: Paint,
        tile: Paint,
        kit: &BuildingKit,
        fittings: &[crate::kit::WallFitting],
    ) {
        // The body stands on the parcel less its wings' strips.
        let joined = site.construction.map(|c| c.wings).unwrap_or_default();
        let body = site.body();
        let site = &*body;
        let fitted = site.construction.is_some();
        let grid = Grid::for_site(site);
        let origin = ground(site.center, 0.);
        let c = if fitted { Vec3::ZERO } else { origin };
        let w = site.size.x as f32;
        let d = site.size.y as f32;
        let wall = site.wall_height.unwrap_or(3.);
        let legacy = || ground(site.entrance().unwrap().0, 0.);
        let (front, entry) = if fitted {
            site.jamb()
        } else {
            ((legacy() - c).normalize(), Vec3::ZERO)
        };
        let (width, depth) = if front.x == 0. { (w, d) } else { (d, w) };
        let form = site.construction.map_or(Roof::Gable, |c| c.roof);
        let opening = if fitted {
            kit.door.width
        } else {
            (width / bays(width) as f32).min(1.6) * 0.68
        };
        let hearth = (w.min(d) >= 3.).then(|| c - front * (depth * 0.5 - 0.55));
        let wheel_end = site.wheel_end();
        let wings = WingFrame::all(site, &joined, kit);
        self.section(Part::Floor, |m| {
            m.block(
                c + UP * 0.07,
                Vec3::new(w + 0.09, 0.14, d + 0.09),
                kit.foundation.paint(),
            );
            // Don't expose the plank edge coplanar with the outside plaster.
            m.block(
                c + UP * 0.16,
                Vec3::new(w - 0.02, 0.04, d - 0.02),
                kit.floor.paint(),
            );
            if let Some(end) = wheel_end {
                m.mill_yard(end, width, depth);
            }
            for wing in &wings {
                m.wing_floor(wing, kit);
            }
        });
        self.section(Part::Wall, |m| {
            for n in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                let (length, across) = if n.x == 0. { (w, d) } else { (d, w) };
                let entrance = n.dot(front) > 0.;
                let start = m.pieces.len();
                let joins: Vec<_> = wings.iter().filter_map(|wing| wing.join(n)).collect();
                let line = if fitted && entrance {
                    entry
                } else {
                    c + n * (across * 0.5) - n * (THICKNESS * 0.5)
                };
                let flanks = if Some(n) == wheel_end {
                    Bay::Solid
                } else {
                    site.construction.map_or(Bay::Window, |c| {
                        if entrance { c.front_bay } else { c.side_bay }
                    })
                };
                let center = if entrance {
                    Panel::Entrance(opening)
                } else if hearth.is_some() && n.dot(front) < 0. {
                    Panel::Bay(Bay::Solid)
                } else {
                    Panel::Bay(flanks)
                };
                m.facade(
                    line,
                    n,
                    length,
                    wall,
                    Facade {
                        kit,
                        fitted,
                        plaster,
                        center,
                        flanks,
                        joins: &joins,
                    },
                );
                if site.workshop() {
                    m.stone_plinth(n, length, across, entrance.then_some(opening));
                }
                if wheel_end.is_some() || site.loading_bay() {
                    m.loft_bays(n, length, across, site, &joins);
                }
                m.wall_fittings(kit, site, n, [length, across], &joins, fittings);
                m.mark(on_side(WALLS, front, n), start);
            }
            if let Some((rotor, end)) = site.rotor() {
                m.span(on_side(WHEELS, front, end), |m| {
                    m.waterwheel(end, width, depth, wall, rotor);
                });
            } else if site.loading_bay() {
                m.loading_canopy(kit, site, front, width, depth);
            }
            for wing in &wings {
                m.span(on_side(WINGS, front, wing.out), |m| {
                    m.wing_walls(wing, kit, plaster);
                });
            }
        });
        let t = UP.cross(front);
        if fitted {
            // The very same line and half depth as the jambs, head and stop.
            let back = entry - front * (DOOR_FRAME * 0.5);
            // Each section is one rigid leaf, including its hardware.
            for (sign, leaf) in [(-1., "door_a"), (1., "door_b")] {
                self.named(Part::Door, leaf, |m| {
                    m.inward_leaf(
                        kit,
                        grid,
                        back,
                        -front,
                        t * sign,
                        site.door_angle.unwrap_or(0.),
                    );
                });
            }
        } else {
            self.named(Part::Door, "door_a", |m| {
                m.leaf(kit, legacy(), front, t, opening, site)
            });
        }

        if let Some(back) = hearth {
            // Same order and query part. The renderer can retain the
            // hearth as a shadow caster independently of the furniture.
            self.named(Part::Interior, "hearth", |m| {
                m.hearth(kit, back, front, wall)
            });
            if w.min(d) >= 4.5 {
                self.section(Part::Interior, |m| m.table(c + UP * FLOOR, front, fitted));
            }
        }
        // Gables and the upper chimney belong to the roof, not the room.
        let roof = |m: &mut Self| {
            let frame = body_roof(site, kit, c, front, plaster);
            let rise = frame.rise;
            m.roof(&frame, kit, site.landmark, tile, Some(front));
            // The wings' roofs lift with the body's.
            for wing in &wings {
                m.span(on_side(WING_ROOFS, front, wing.out), |m| {
                    m.wing_roof(wing, kit, plaster, tile);
                });
            }
            #[cfg(test)]
            {
                m.shell_end = m.pieces.len();
            }
            let craft = site
                .construction
                .and_then(|c| kit.building(c.archetype).roof_craft.as_ref());
            if let Some(craft) = craft {
                // These are dressed physical roof sections, not a second shell.
                // Resolved, seeded dimensions keep their rhythm after a save or refit.
                let rhythm = wall.to_bits().rotate_left(7) ^ rise.to_bits();
                m.roof_craft(&frame, kit, (front, site.landmark), craft, rhythm);
            }
            if let Some(landmark) = site.landmark {
                let deep = frame.axis.dot(front).abs() > 0.5;
                m.span(TURRETS[usize::from(deep)], |m| {
                    m.landmark(landmark, &frame, kit, site, tile)
                });
            }
            let carries = site.carries();
            for part in carries {
                match part {
                    Fixture::Gables => m.dressed_gables(&frame, front, tile, craft.is_none()),
                    Fixture::Flue => m.flue(&frame, kit),
                    &Fixture::Loft { size } => {
                        m.hoist_loft(&frame, tile, size.unwrap_or([1.74, 0.92]))
                    }
                    &Fixture::Stack {
                        at,
                        taller,
                        breadth,
                    } => m.stack(&frame, kit, front, at, [taller, breadth.unwrap_or(1.)]),
                    // Built with the walls.
                    Fixture::Wheel { .. } | Fixture::Wheat => {}
                }
            }
            if let Some(back) = hearth
                && site.landmark.is_none()
                && !carries.iter().any(Fixture::vents)
            {
                let height = rise + 0.85;
                let frame = (
                    back + UP * (wall + height * 0.5),
                    [Vec3::X, UP, Vec3::Z],
                    Vec3::new(1., height * 0.5, 1.),
                );
                let chimney = crate::kit::parts::parts().id(&kit.chimney);
                m.span("chimney", |m| {
                    m.place(kit, chimney, frame, [STONE, plaster])
                });
            }
        };
        if form != Roof::Open {
            self.section(Part::Roof, roof);
        }
        if fitted {
            self.translate(grid.snap(origin));
        }
    }

    // The tiles form a continuous skin, including the overhang. Turn the
    // four edges at the wall down into the beams. These sheets share actual
    // vertices: a lap between a solid and a zero-thickness roof alone would
    // require pushing that solid through the tiles.
    fn roof(
        &mut self,
        frame: &RoofFrame,
        kit: &BuildingKit,
        landmark: Option<Landmark>,
        tile: Paint,
        // Where the door faces, to name each face by the wall it rests on.
        front: Option<Vec3>,
    ) {
        let face = |m: &mut Self, n: Vec3, start: usize| {
            if let Some(front) = front {
                m.mark(on_side(ROOFS, front, n), start);
            }
        };
        let RoofFrame {
            axis,
            eaves,
            width,
            depth,
            rise,
            plaster,
            lip,
            form,
            ends,
            ..
        } = *frame;
        let across = axis.cross(UP);
        let timber = kit.frame.paint();
        let half = width * 0.5;
        let run = depth * 0.5;
        let ridge = eaves + UP * rise;
        if !frame.fitted {
            // Original single-sheet gables, with exposed ridge and fascia.
            let beam = |w: f32, h: f32, d: f32| axis.abs() * w + UP * h + across.abs() * d;
            let x = axis * (half + 0.23);
            let reach = run + 0.25;
            for sign in [-1., 1.] {
                let start = self.pieces.len();
                let edge = eaves + across * sign * reach - UP * 0.15;
                self.quad([ridge - x, ridge + x, edge + x, edge - x], tile);
                self.block(edge, beam(width + 0.52, 0.16, 0.15), timber);
                face(self, across * sign, start);
                let start = self.pieces.len();
                let end = eaves + axis * sign * width * 0.5;
                let base = end - UP * 0.15;
                self.triangle(
                    [
                        base - across * reach,
                        base + across * reach,
                        end + UP * rise,
                    ],
                    plaster,
                );
                self.block(end + UP * rise * 0.5, beam(0.13, rise, 0.14), timber);
                for z in [-1., 1.] {
                    let tip = end + axis * sign * 0.025 + UP * rise;
                    let foot = tip + across * z * reach - UP * (rise + 0.15);
                    self.quad([foot, tip, tip - UP * 0.17, foot - UP * 0.17], timber);
                }
                face(self, axis * sign, start);
            }
            let start = self.pieces.len();
            self.block(ridge, beam(width + 0.5, 0.16, 0.21), timber);
            if front.is_some() {
                self.mark("ridge", start);
            }
            return;
        }

        // At the steepest pitch (2:1), the projecting 3 cm corners
        // require 6 cm of headroom. Keep the ridge at its plan height.
        const BED: f32 = 0.09;
        let spring = eaves + UP * BED;
        let pitch = (rise - BED) / run;
        let rim = spring - UP * (pitch * lip);
        let hip = form == Roof::Hip;
        let inner = axis * if hip { half } else { half - 0.04 };
        let peak = if hip {
            axis * frame.hip_ridge(kit, landmark)
        } else {
            inner
        };
        let corner = |sign: f32| axis * sign * (half + ends[usize::from(sign > 0.)]);
        let reach = run + lip;
        let apron = |m: &mut Model, a: Vec3, b: Vec3| {
            let down = UP * (BED + 0.05);
            m.quad([a, b, b - down, a - down], timber)
        };
        // Fold the edge down and back to the apron. The soffit supports
        // the fascia without a block sticking out through the last course.
        let skirt = |m: &mut Model, [a, b, c, d]: [Vec3; 4]| {
            let down = UP * 0.08;
            m.quad([a, b, c, d], tile);
            m.quad([c, d, d - down, c - down], timber);
            m.quad([a - down, b - down, c - down, d - down], timber);
        };
        for sign in [-1., 1.] {
            let start = self.pieces.len();
            let side = spring + across * sign * run;
            let edge = rim + across * sign * reach;
            self.quad(
                [ridge - peak, ridge + peak, side + inner, side - inner],
                tile,
            );
            skirt(
                self,
                [
                    side - inner,
                    side + inner,
                    edge + corner(1.),
                    edge + corner(-1.),
                ],
            );
            apron(self, side - inner, side + inner);
            face(self, across * sign, start);

            let start = self.pieces.len();
            let base = spring + inner * sign;
            let end = rim + corner(sign);
            let tip = ridge + peak * sign;
            let a = base - across * run;
            let b = base + across * run;
            apron(self, a, b);
            if hip {
                self.triangle([a, b, tip], tile);
                skirt(self, [a, b, end + across * reach, end - across * reach]);
                face(self, axis * sign, start);
                continue;
            }

            // Mitre two timber cheeks into a pointed head on the king
            // post. Even at 2:1, the 20 cm head laps its flat shoulder.
            // Share the peak and both rakes with the tiles, not a second
            // slope computed from the pitch.
            let shoulder = tip - UP * 0.20;
            self.triangle([a, b, shoulder], plaster);
            let foot = eaves + axis * sign * (half - 0.065 - LAP) - UP * LAP;
            let height = rise - 0.07 * pitch;
            self.block(
                foot + UP * height * 0.5,
                axis.abs() * 0.13 + UP * height + across.abs() * 0.14,
                timber,
            );
            for z in [-1., 1.] {
                let out = across * z;
                let heel = base + out * run;
                self.triangle([heel, shoulder, tip], timber);
                // Return the fascia up both rakes as bargeboards. The
                // soffits share the long mitres with the eave strips.
                skirt(self, [tip, heel, end + out * reach, ridge + corner(sign)]);
            }
            face(self, axis * sign, start);
        }
    }

    // Work in the wall's local frame. Panels have thickness, with real
    // openings through both faces rather than paint on an unbroken block.
    fn facade(&mut self, line: Vec3, n: Vec3, length: f32, wall: f32, style: Facade) {
        let Facade {
            kit,
            fitted,
            plaster,
            center,
            flanks,
            joins,
        } = style;
        let timber = kit.frame.paint();
        let t = UP.cross(n);
        let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
        let count = bays(length);
        let bay = length / count as f32;
        // House the turned-down edges of the roof in the top beam.
        let post_height = if fitted { wall - 0.14 } else { wall };
        let plate = post_height - 0.08;
        let span = length + if fitted { 2. * PLATE } else { 0.1 };
        if fitted {
            let depth = THICKNESS + 2. * LAP;
            self.block(line + UP * (wall - 0.08), size(span, 0.16, depth), timber);
        }
        let thickness = if fitted { THICKNESS + 2. * PLATE } else { 0.29 };
        self.block(line + UP * plate, size(span, 0.20, thickness), timber);
        // Stop the plaster inside the plate, including on cutaway tops.
        let wall = plate + 0.04;
        let lap = if fitted { LAP } else { 0. };
        // Keep both flanking posts behind the hinge plane, even
        // with the widest legal leaves on the narrowest plot.
        let post_depth = if fitted && matches!(center, Panel::Entrance(_)) {
            0.22
        } else {
            0.27
        };
        for i in 0..=count {
            let post = line + t * (i as f32 * bay - length * 0.5);
            self.block(
                post + UP * (post_height * 0.5),
                size(0.13, post_height, post_depth),
                timber,
            );
            if i == count {
                break;
            }
            let mid = post + t * (bay * 0.5);
            let panel = match (i == count / 2, clear(joins, i, count, length)) {
                (true, true) => center,
                (false, true) => Panel::Bay(flanks),
                (middle, false) => {
                    debug_assert!(!middle || matches!(center, Panel::Bay(_)), "wing at a door");
                    Panel::Bay(Bay::Solid)
                }
            };
            let (width, bottom, top, part) = match panel {
                Panel::Entrance(width) => (width, FLOOR, kit.door.head, kit.door.part.as_str()),
                Panel::Bay(kind) if kind != Bay::Solid && bay > 1. => {
                    let window = if kind == Bay::Window {
                        &kit.window
                    } else {
                        &kit.slit
                    };
                    (window.width, window.sill, window.head, window.part.as_str())
                }
                _ => {
                    self.block(mid + UP * (wall * 0.5), size(bay, wall, THICKNESS), plaster);
                    continue;
                }
            };
            // Return the jambs into the opening. Coplanar plaster and
            // timber on the reveals flicker at an oblique street view.
            let rough = width + 0.04;
            let reveal = 0.24;
            let side = (bay - rough) * 0.5;
            for sign in [-1., 1.] {
                self.block(
                    mid + t * (sign * (rough + side) * 0.5) + UP * (wall * 0.5),
                    size(side, wall, THICKNESS),
                    plaster,
                );
                if !fitted {
                    self.block(
                        mid + t * (sign * (width + 0.09) * 0.5) + UP * ((top + bottom) * 0.5),
                        size(0.09, top - bottom, reveal),
                        timber,
                    );
                }
            }
            let above = top + 0.02;
            self.block(
                mid + UP * ((wall + above) * 0.5),
                size(rough + 2. * lap, wall - above, THICKNESS - lap * 0.5),
                plaster,
            );
            let entrance = matches!(panel, Panel::Entrance(_));
            let below = |m: &mut Self| {
                m.block(
                    mid + UP * (bottom * 0.5),
                    size(rough + 2. * lap, bottom, THICKNESS - lap * 0.5),
                    plaster,
                );
            };
            if fitted {
                // The frame, its glazing and the entrance stop and step
                // are one shared part fitted to the opening.
                if !entrance {
                    below(self);
                }
                let frame = (
                    mid + UP * ((top + bottom) * 0.5),
                    [t, UP, n],
                    Vec3::new(width * 0.5, (top - bottom) * 0.5, 1.),
                );
                let id = crate::kit::parts::parts().id(part);
                self.place(kit, id, frame, [kit.glass.paint(), plaster]);
                continue;
            }
            self.block(
                mid + UP * (top + 0.05),
                size(width + 0.18, 0.1, reveal),
                timber,
            );
            if entrance {
                self.block(
                    mid + n * 0.32 + UP * (FLOOR * 0.5),
                    size(width + 0.25, FLOOR, 0.48),
                    kit.foundation.paint(),
                );
            } else {
                below(self);
                let pane = mid + UP * ((top + bottom) * 0.5);
                self.block(
                    pane,
                    size(width, top - bottom, super::PANE_DEPTH),
                    kit.glass.paint(),
                );
                self.block(pane, size(0.065, top - bottom, 0.12), timber);
                self.block(pane, size(width, 0.07, 0.12), timber);
                self.block(mid + UP * bottom, size(width + 0.26, 0.11, 0.36), timber);
            }
        }
    }

    fn inward_leaf(
        &mut self,
        kit: &BuildingKit,
        grid: Grid,
        back: Vec3,
        inward: Vec3,
        t: Vec3,
        angle: f32,
    ) {
        // The entire board lies on the room side of its hinge edge.
        // Closed, its front face laps the backs of the jamb and lintel.
        // Opening, even the free edge can only retreat from the centre.
        const HINGE_LAP: f32 = 1. / 32.;
        let radius = ((kit.door.width * 0.25 + HINGE_LAP * 0.5) / grid.0).round() * grid.0;
        let head = kit.door.head + LAP;
        let hinge = back - t * (2. * radius);
        let (sin, cos) = if angle == 90. {
            (1., 0.)
        } else {
            angle.to_radians().sin_cos()
        };
        let along = t * cos + inward * sin;
        let normal = inward * cos - t * sin;
        // The centre is stored as one f32, the two half axes separately.
        // Resolve the nearest representable diagonal onto the same
        // orthogonal axes. Rounding just the centre moves the hinge
        // through the jamb. Near shut, round towards the hinge if the
        // free corner would otherwise cross the centre seam.
        let diagonal = along * radius + normal / 32.;
        let mut offset = grid.snap(diagonal);
        if offset.dot(along) * cos > radius {
            offset -= t * grid.0;
        }
        let radius = offset.dot(along);
        let half = along * radius;
        let mid = hinge + half;
        let depth = normal * offset.dot(normal);
        // Both leaves carry right-handed quads, so the grain starts
        // from the same side on the closed pair.
        let handed = t.cross(UP).dot(inward);
        let grain = along * handed;
        self.oriented_block(
            hinge + offset + UP * ((head + FLOOR) * 0.5),
            grain * radius,
            UP * ((head - FLOOR) * 0.5),
            depth,
            kit.door.leaf.paint(),
        );
        if handed > 0. {
            // An astragal laps the meeting edges on the room side.
            // It moves ahead of the other leaf as the doors swing in.
            let strip = grid.snap(normal / 64.);
            self.oriented_block(
                hinge + offset * 2. + strip + UP * ((head + FLOOR) * 0.5),
                grain * (1. / 32.),
                UP * ((head - FLOOR) * 0.5),
                normal * strip.dot(normal),
                kit.door.leaf.paint(),
            );
        }
        // Inset the hardware past the lap at both ends. Its outermost
        // corner sweeps a smaller radius than the tip of the board.
        // At 90 degrees only 7 cm per brace projects into the opening.
        let projection = HINGE_LAP + 0.07;
        for y in [0.55, 1.87] {
            self.oriented_block(
                mid + UP * y - normal * (projection - 0.06),
                grain * (radius - 0.05),
                UP * 0.05,
                normal * 0.06,
                kit.frame.paint(),
            );
        }
        self.oriented_block(
            mid + UP * 1.17 + along * 0.15 - normal * 0.035,
            grain * 0.055,
            UP * 0.06,
            normal * 0.05,
            kit.door.handle.paint(),
        );
    }

    // Legacy single leaves swing out.
    fn leaf(&mut self, kit: &BuildingKit, door: Vec3, n: Vec3, t: Vec3, width: f32, site: &Site) {
        let angle = site.door_angle.unwrap_or(0.);
        let head = kit.door.head;
        let (sin, cos) = angle.to_radians().sin_cos();
        let along = t * cos + n * sin;
        let out = n * cos - t * sin;
        let hinge = door - t * (width * 0.5) + n * 0.045;
        let mid = hinge + along * (width * 0.5);
        let half = along * (width * 0.5);
        self.oriented_block(
            mid + UP * ((head + FLOOR) * 0.5),
            half,
            UP * ((head - FLOOR) * 0.5),
            out * 0.045,
            kit.door.leaf.paint(),
        );
        // Braces stop short of the board's edges, as on the inward leaves.
        let brace = along * (width * 0.5 - 0.05);
        for y in [0.55, 1.87] {
            self.oriented_block(
                mid + UP * y,
                brace,
                UP * 0.05,
                out * 0.07,
                kit.frame.paint(),
            );
        }
        self.oriented_block(
            mid + UP * 1.17 + along * (width * 0.32),
            along * 0.055,
            UP * 0.06,
            out * 0.11,
            kit.door.handle.paint(),
        );
    }

    fn hearth(&mut self, kit: &BuildingKit, base: Vec3, front: Vec3, wall: f32) {
        let t = UP.cross(front);
        let size = |w, h, d| t.abs() * w + UP * h + front.abs() * d;
        self.block(base + UP * (wall * 0.5), Vec3::new(0.62, wall, 0.64), STONE);
        self.block(base + UP * 0.78, size(1.26, 1.44, 0.72), STONE);
        self.block(base + UP * 1.53, size(1.46, 0.13, 0.88), TIMBER);
        self.block(
            base + UP * 0.69 + front * 0.37,
            size(0.86, 0.86, 0.05),
            painted("plain", [42, 33, 30]),
        );
        self.block(
            base + UP * 0.22 + front * 0.56,
            size(1.38, 0.08, 0.52),
            STONE,
        );
        for i in [-1., 0., 1.] {
            self.block(
                base + UP * 0.33 + front * 0.45 + t * (0.19 * i),
                size(0.15, 0.15, 0.32),
                Finish::Oak.paint(),
            );
        }
        for mount in &kit.hearth {
            let part = crate::kit::parts::parts().id(&mount.part);
            let [x, y, z] = mount.at;
            let at = base + t * x + UP * y + front * z;
            let half = Vec3::from(mount.size) * 0.5;
            self.place(kit, part, (at, [t, UP, front], half), [STONE; 2]);
        }
    }

    fn table(&mut self, floor: Vec3, front: Vec3, fitted: bool) {
        let t = UP.cross(front);
        let size = |w, h, d| t.abs() * w + UP * h + front.abs() * d;
        let c = floor + front * 0.28;
        self.block(
            c + UP * 0.014,
            size(2.42, 0.028, 1.76),
            painted("plain", [151, 59, 39]),
        );
        let rug = if fitted { 0.028 } else { 0. };
        for sign in [-1., 1.] {
            self.block(
                c + UP * 0.032 + t * (sign * 1.08),
                size(0.07, 0.01, 1.72),
                Finish::Brass.paint(),
            );
            for end in [-1., 1.] {
                self.block(
                    c + UP * (0.43 + rug * 0.5) + t * (sign * 0.72) + front * (end * 0.28),
                    size(0.1, 0.86 - rug, 0.1),
                    TIMBER,
                );
            }
        }
        self.block(
            c + UP * 0.86,
            size(1.84, 0.12, 0.82),
            painted("floorboards", [192, 132, 72]),
        );
        self.block(
            c + UP * 0.94 - t * 0.28,
            size(0.56, 0.04, 0.38),
            painted("plain", [242, 211, 142]),
        );
        self.block(
            c + UP * 1.02 + t * 0.51,
            size(0.16, 0.2, 0.16),
            Finish::Brass.paint(),
        );
    }
}
