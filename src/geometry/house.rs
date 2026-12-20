//! Emit the same parts for drawing, picking, collision and rain cover.
use super::{Model, Paint, Part, STONE, Site, TIMBER, Vec3, ground, painted};
use crate::{
    Bay, Finish, Roof, Side,
    kit::{BuildingKit, PLATE},
};

pub(super) const FLOOR: f32 = 0.18;
const THICKNESS: f32 = 0.16;
const DOOR_FRAME: f32 = 0.25;
// A 2 cm lap tolerates accumulated world-space rounding at 10 km.
// The assembly sweep requires 1 cm to remain after rounding.
const LAP: f32 = 0.02;

const UP: Vec3 = Vec3::Y;

// Assemble the kit locally, then translate the whole model once. Share
// the coarsest f32 spacing anywhere on the parcel, including its trim.
// A sum of grid coordinates is exact on both sides of an exponent change.
#[derive(Clone, Copy)]
struct Grid(f32);

impl Grid {
    fn for_site(site: &Site) -> Self {
        let far = (site.center.abs() + site.size * 0.5).max_element() as f32 + 2.;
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
    gable_end: bool,
    plaster: Paint,
    center: Panel,
    flanks: Bay,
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
}

fn bays(length: f32) -> u32 {
    ((length / 2.).round() as u32).clamp(1, 11) | 1
}

impl Model {
    pub(super) fn house(&mut self, site: &Site, plaster: Paint, tile: Paint, kit: &BuildingKit) {
        let fitted = site.construction.is_some();
        let grid = Grid::for_site(site);
        let origin = ground(site.center, 0.);
        let c = if fitted { Vec3::ZERO } else { origin };
        let w = site.size.x as f32;
        let d = site.size.y as f32;
        let wall = site.wall_height.unwrap_or(3.);
        let legacy = || ground(site.entrance().unwrap().0, 0.);
        let front = if fitted {
            match site.door.unwrap() {
                Side::North => -Vec3::Z,
                Side::South => Vec3::Z,
                Side::East => Vec3::X,
                Side::West => -Vec3::X,
            }
        } else {
            (legacy() - c).normalize()
        };
        let (width, depth) = if front.x == 0. { (w, d) } else { (d, w) };
        let entry = grid.snap(front * (depth * 0.5 - THICKNESS * 0.5));
        let form = site.construction.map_or(Roof::Gable, |c| c.roof);
        let opening = if fitted {
            kit.door.width
        } else {
            (width / bays(width) as f32).min(1.6) * 0.68
        };
        let hearth = (w.min(d) >= 3.).then(|| c - front * (depth * 0.5 - 0.55));
        self.section(Part::Floor, |m| {
            m.block(
                c + UP * 0.07,
                Vec3::new(w + 0.09, 0.14, d + 0.09),
                kit.foundation.paint(),
            );
            // Don't expose the plank edge coplanar with the outside plaster.
            let inset = if fitted { 0.02 } else { 0. };
            m.block(
                c + UP * 0.16,
                Vec3::new(w - inset, 0.04, d - inset),
                kit.floor.paint(),
            );
        });
        self.section(Part::Wall, |m| {
            for n in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                let (length, across) = if n.x == 0. { (w, d) } else { (d, w) };
                let entrance = n.dot(front) > 0.;
                let line = if fitted && entrance {
                    entry
                } else {
                    c + n * (across * 0.5) - n * (THICKNESS * 0.5)
                };
                let flanks = site.construction.map_or(Bay::Window, |c| {
                    if entrance { c.front_bay } else { c.side_bay }
                });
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
                        gable_end: form == Roof::Gable && n.dot(front) == 0.,
                        plaster,
                        center,
                        flanks,
                    },
                );
            }
        });
        let t = UP.cross(front);
        if fitted {
            // The very same line and half depth as the jambs, head and stop.
            let back = entry - front * (DOOR_FRAME * 0.5);
            // Each section is one rigid leaf, including its hardware.
            for sign in [-1., 1.] {
                self.section(Part::Door, |m| {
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
            self.section(Part::Door, |m| {
                m.leaf(kit, legacy(), front, t, opening, site)
            });
        }

        if let Some(back) = hearth {
            self.section(Part::Interior, |m| {
                m.hearth(back, front, wall);
                if w.min(d) >= 4.5 {
                    m.table(c + UP * FLOOR, front, fitted);
                }
            });
        }
        // Gables and the upper chimney belong to the roof, not the room.
        self.section(Part::Roof, |m| {
            let eaves = c + UP * wall;
            let rise = site.rise();
            // The positive ridge end carries the wheel. Put it at the
            // back on deep hips; ties run across the entrance as on gables.
            let (axis, width, depth) = if form == Roof::Hip && depth > width {
                (-front, depth, width)
            } else if fitted || site.landmark.is_some() {
                (UP.cross(front), width, depth)
            } else {
                (Vec3::X, w, d)
            };
            let frame = RoofFrame {
                eaves,
                axis,
                width,
                depth,
                rise,
                plaster,
                fitted,
                lip: kit.lip(form),
            };
            m.roof(&frame, kit, site, tile);
            if let Some(landmark) = site.landmark {
                m.landmark(landmark, &frame);
            }
            if let Some(back) = hearth
                && site.landmark.is_none()
            {
                let height = rise + 0.85;
                let base = back + UP * wall;
                m.block(
                    base + UP * height * 0.5,
                    Vec3::new(0.62, height, 0.64),
                    STONE,
                );
                m.block(base + UP * height, Vec3::new(0.76, 0.16, 0.78), TIMBER);
            }
        });
        if fitted {
            self.translate(grid.snap(origin));
        }
    }

    fn roof(&mut self, frame: &RoofFrame, kit: &BuildingKit, site: &Site, tile: Paint) {
        let RoofFrame {
            eaves,
            axis,
            width: w,
            depth: d,
            rise,
            plaster,
            fitted,
            lip,
        } = *frame;
        let up = UP;
        let across = axis.cross(up);
        let ridge = eaves + up * rise;
        let timber = kit.frame.paint();
        let half = w * 0.5;
        let run = d * 0.5;
        let hip = site.construction.is_some_and(|c| c.roof == Roof::Hip);
        let (edge_half, reach, drop) = if fitted {
            (half + lip, run + lip, rise * lip / run)
        } else {
            (half + 0.23, run + 0.25, 0.15)
        };
        let ridge_half = if hip {
            // Run along the long axis. Only the square at each end needs
            // shortening; reserve a full seat for the selected attachment.
            (half - run * (1. - kit.hip.ridge_fraction)).max(frame.seat(site.landmark))
        } else {
            edge_half
        };
        let x = axis * ridge_half;
        let corner = axis * edge_half;
        let beam = |w: f32, h: f32, d: f32| axis.abs() * w + up * h + across.abs() * d;
        for sign in [-1., 1.] {
            let edge = eaves + across * sign * reach - up * drop;
            if !hip {
                self.quad([ridge - x, ridge + x, edge + corner, edge - corner], tile);
            }
            let span = if fitted {
                2. * edge_half + 0.06
            } else {
                w + 0.52
            };
            self.block(edge, beam(span, 0.16, 0.15), timber);
            let side = eaves + across * sign * run;
            let inner = axis * half;
            if hip {
                // End and side slopes differ. Join them at the wall corners
                // and use a separate, constant-width skirt all the way round.
                self.quad([ridge - x, ridge + x, side + inner, side - inner], tile);
                self.quad(
                    [side - inner, side + inner, edge + corner, edge - corner],
                    tile,
                );
                let base = eaves + inner * sign;
                let end = eaves + corner * sign - up * drop;
                self.triangle(
                    [base - across * run, base + across * run, ridge + x * sign],
                    tile,
                );
                self.quad(
                    [
                        base - across * run,
                        base + across * run,
                        end + across * reach,
                        end - across * reach,
                    ],
                    tile,
                );
                self.block(end, beam(0.15, 0.16, reach * 2.), timber);
                continue;
            }
            let end = eaves + axis * sign * w * 0.5;
            // Return the gable infill into the centre of the top beam.
            let (base, radius) = if fitted {
                (end - axis * sign * 0.04 - up * LAP, run)
            } else {
                (end - up * drop, reach)
            };
            self.triangle(
                [
                    base - across * radius,
                    base + across * radius,
                    if fitted {
                        base + up * (rise + LAP)
                    } else {
                        end + up * rise
                    },
                ],
                plaster,
            );
            // House the whole king post in the beam, not half on the
            // overhang. Its front edge still stands proud of the infill.
            let (foot, height) = if fitted {
                (end - axis * sign * (0.065 + LAP) - up * LAP, rise + LAP)
            } else {
                (end, rise)
            };
            self.block(foot + up * height * 0.5, beam(0.13, height, 0.14), timber);
            for z in [-1., 1.] {
                if fitted {
                    // A solid rake straddles the tile and the edge of
                    // the triangular infill, including on shallow roofs.
                    let tip = end + up * rise;
                    let down = across * z * reach - up * (rise + drop);
                    let normal = (up * reach + across * z * (rise + drop)).normalize();
                    self.oriented_block(
                        tip + down * 0.5 - normal * 0.065,
                        down * 0.5,
                        normal * 0.085,
                        axis * 0.075,
                        timber,
                    );
                    continue;
                }
                let tip = end + axis * sign * 0.025 + up * rise;
                let base = tip + across * z * reach - up * (rise + drop);
                self.quad([base, tip, tip - up * 0.17, base - up * 0.17], timber);
            }
        }
        let cap = if fitted {
            2. * ridge_half + 0.04
        } else {
            w + 0.5
        };
        self.block(ridge, beam(cap, 0.16, 0.21), timber);
    }

    // Work in the wall's local frame. Panels have thickness, with real
    // openings through both faces rather than paint on an unbroken block.
    fn facade(&mut self, line: Vec3, n: Vec3, length: f32, wall: f32, style: Facade) {
        let Facade {
            kit,
            fitted,
            gable_end,
            plaster,
            center,
            flanks,
        } = style;
        let timber = kit.frame.paint();
        let t = UP.cross(n);
        let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
        let count = bays(length);
        let bay = length / count as f32;
        // The upper beam doubles as a solid eave apron. Cross the
        // wall line into the skirt rather than meeting a tile edge.
        let post_height = if fitted { wall - 0.14 } else { wall };
        let plate = post_height - 0.08;
        let span = length + if fitted { 2. * PLATE } else { 0.1 };
        if fitted {
            let depth = if gable_end {
                THICKNESS
            } else {
                THICKNESS + 2. * LAP
            };
            self.block(line + UP * (wall - 0.08), size(span, 0.16, depth), timber);
        }
        let thickness = if fitted { THICKNESS + 2. * PLATE } else { 0.29 };
        self.block(line + UP * plate, size(span, 0.20, thickness), timber);
        // Stop the plaster inside the plate, including on cutaway tops.
        let wall = if fitted { plate + 0.04 } else { wall };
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
            let panel = if i == count / 2 {
                center
            } else {
                Panel::Bay(flanks)
            };
            let (width, bottom, top) = match panel {
                Panel::Entrance(width) => (width, FLOOR, kit.door.head),
                Panel::Bay(kind) if kind != Bay::Solid && bay > 1. => {
                    let window = if kind == Bay::Window {
                        &kit.window
                    } else {
                        &kit.slit
                    };
                    (window.width, window.sill, window.head)
                }
                _ => {
                    self.block(mid + UP * (wall * 0.5), size(bay, wall, THICKNESS), plaster);
                    continue;
                }
            };
            // Return the jambs into the opening. Coplanar plaster and
            // timber on the reveals flicker at an oblique street view.
            let rough = if fitted { width + 0.04 } else { width };
            let reveal = if fitted && matches!(panel, Panel::Entrance(_)) {
                DOOR_FRAME
            } else {
                0.24
            };
            let side = (bay - rough) * 0.5;
            for sign in [-1., 1.] {
                self.block(
                    mid + t * (sign * (rough + side) * 0.5) + UP * (wall * 0.5),
                    size(side, wall, THICKNESS),
                    plaster,
                );
                self.block(
                    mid + t * (sign * (width + 0.09) * 0.5) + UP * ((top + bottom) * 0.5),
                    size(0.09, top - bottom + 3. * lap, reveal),
                    timber,
                );
            }
            let above = if fitted { top + 0.02 } else { top };
            self.block(
                mid + UP * ((wall + above) * 0.5),
                size(rough + 2. * lap, wall - above, THICKNESS - lap * 0.5),
                plaster,
            );
            self.block(
                mid + UP * (top + 0.05),
                size(width + 0.18, 0.1, reveal),
                timber,
            );
            if matches!(panel, Panel::Entrance(_)) {
                if fitted {
                    // A low stop laps the foot of the boards and is
                    // still below the 4 cm travel clearance.
                    self.block(
                        mid + UP * FLOOR,
                        size(width + 0.12, 2. * LAP, reveal),
                        timber,
                    );
                }
                self.block(
                    mid + n * 0.32 + UP * (FLOOR * 0.5),
                    size(width + 0.25, FLOOR, 0.48),
                    kit.foundation.paint(),
                );
            } else {
                self.block(
                    mid + UP * (bottom * 0.5),
                    size(rough + 2. * lap, bottom, THICKNESS - lap * 0.5),
                    plaster,
                );
                let pane = mid + UP * ((top + bottom) * 0.5);
                self.block(
                    pane,
                    size(width + 2. * lap, top - bottom + 2. * lap, 0.04),
                    kit.glass.paint(),
                );
                let tenons = 3. * lap;
                self.block(pane, size(0.065, top - bottom + tenons, 0.12), timber);
                self.block(pane, size(width + tenons, 0.07, 0.12), timber);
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
        for y in [0.55, 1.87] {
            self.oriented_block(mid + UP * y, half, UP * 0.05, out * 0.07, kit.frame.paint());
        }
        self.oriented_block(
            mid + UP * 1.17 + along * (width * 0.32),
            along * 0.055,
            UP * 0.06,
            out * 0.11,
            kit.door.handle.paint(),
        );
    }

    fn hearth(&mut self, base: Vec3, front: Vec3, wall: f32) {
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
                size(0.07, 0.01, if fitted { 1.72 } else { 1.76 }),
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
