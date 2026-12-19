//! Emit the same parts for drawing, picking, collision and rain cover.
use super::{LIME, Model, Paint, Part, STONE, Site, TIMBER, Vec3, finish, ground};

pub(super) const FLOOR: f32 = 0.18;
const THICKNESS: f32 = 0.16;
const HEAD: f32 = 2.24;
const OAK: Paint = [169, 99, 51, finish::OAK];
const BRASS: Paint = [224, 169, 66, finish::PLAIN];
const UP: Vec3 = Vec3::Y;

#[derive(Clone, Copy)]
enum Bay {
    Entrance(f32),
    Window,
    Solid,
}

fn bays(length: f32) -> u32 {
    ((length / 2.).round() as u32).clamp(1, 11) | 1
}

impl Model {
    pub(super) fn house(&mut self, site: &Site, door: Vec3, tile: Paint) {
        let c = ground(site.center, 0.);
        let w = site.size.x as f32;
        let d = site.size.y as f32;
        let wall = site.wall_height.unwrap_or(3.);
        let front = (door - c).normalize();
        let (width, depth) = if front.x == 0. { (w, d) } else { (d, w) };
        let opening = (width / bays(width) as f32).min(1.6) * 0.68;
        let hearth = (w.min(d) >= 3.).then(|| c - front * (depth * 0.5 - 0.55));
        self.section(Part::Floor, |m| {
            m.block(c + UP * 0.07, Vec3::new(w + 0.09, 0.14, d + 0.09), STONE);
            m.block(
                c + UP * 0.16,
                Vec3::new(w, 0.04, d),
                [187, 131, 79, finish::FLOORBOARDS],
            );
        });
        self.section(Part::Wall, |m| {
            for n in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                let (length, across) = if n.x == 0. { (w, d) } else { (d, w) };
                let face = c + n * (across * 0.5);
                let center = if n.dot(front) > 0. {
                    Bay::Entrance(opening)
                } else if hearth.is_some() && n.dot(front) < 0. {
                    Bay::Solid
                } else {
                    Bay::Window
                };
                m.facade(face, n, length, wall, center);
            }
        });
        self.section(Part::Door, |m| {
            m.leaf(door, front, opening, site.door_angle.unwrap_or(0.));
        });

        if let Some(back) = hearth {
            self.section(Part::Interior, |m| {
                m.hearth(back, front, wall);
                if w.min(d) >= 4.5 {
                    m.table(c + UP * FLOOR, front);
                }
            });
        }
        // Gables and the upper chimney belong to the roof, not the room.
        self.section(Part::Roof, |m| {
            let eaves = c + UP * wall;
            let rise = site.rise();
            if let Some(kit) = site.landmark {
                let axis = UP.cross(front);
                m.roof(eaves, axis, width, depth, rise, tile);
                m.landmark(kit, eaves, axis, width, depth, rise);
            } else {
                m.roof(eaves, Vec3::X, w, d, rise, tile);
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
    }

    fn roof(&mut self, eaves: Vec3, axis: Vec3, w: f32, d: f32, rise: f32, tile: Paint) {
        let up = UP;
        let across = axis.cross(up);
        let ridge = eaves + up * rise;
        let x = axis * (w * 0.5 + 0.23);
        let beam = |w: f32, h: f32, d: f32| axis.abs() * w + up * h + across.abs() * d;
        for sign in [-1., 1.] {
            let edge = eaves + across * sign * (d * 0.5 + 0.25) - up * 0.15;
            self.quad([ridge - x, ridge + x, edge + x, edge - x], tile);
            self.block(edge, beam(w + 0.52, 0.16, 0.15), TIMBER);
            let end = eaves + axis * sign * w * 0.5;
            self.triangle(
                [
                    end - up * 0.15 - across * (d * 0.5 + 0.25),
                    end - up * 0.15 + across * (d * 0.5 + 0.25),
                    end + up * rise,
                ],
                LIME,
            );
            self.block(end + up * rise * 0.5, beam(0.13, rise, 0.14), TIMBER);
            for z in [-1., 1.] {
                let tip = end + axis * sign * 0.025 + up * rise;
                let base = tip + across * z * (d * 0.5 + 0.25) - up * (rise + 0.15);
                self.quad([base, tip, tip - up * 0.17, base - up * 0.17], TIMBER);
            }
        }
        self.block(ridge, beam(w + 0.5, 0.16, 0.21), TIMBER);
    }

    // Work in the wall's local frame. Panels have thickness, with real
    // openings through both faces rather than paint on an unbroken block.
    fn facade(&mut self, face: Vec3, n: Vec3, length: f32, wall: f32, center: Bay) {
        let t = UP.cross(n);
        let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
        let count = bays(length);
        let bay = length / count as f32;
        let line = face - n * (THICKNESS * 0.5);
        self.block(
            line + UP * (wall - 0.08),
            size(length + 0.1, 0.20, 0.29),
            TIMBER,
        );
        for i in 0..=count {
            let post = line + t * (i as f32 * bay - length * 0.5);
            self.block(post + UP * (wall * 0.5), size(0.13, wall, 0.27), TIMBER);
            if i == count {
                break;
            }
            let mid = post + t * (bay * 0.5);
            let panel = if i == count / 2 { center } else { Bay::Window };
            let (width, bottom, top) = match panel {
                Bay::Entrance(width) => (width, FLOOR, HEAD),
                Bay::Window if bay > 1. => (0.68, 1.06, 2.14),
                _ => {
                    self.block(mid + UP * (wall * 0.5), size(bay, wall, THICKNESS), LIME);
                    continue;
                }
            };
            let side = (bay - width) * 0.5;
            for sign in [-1., 1.] {
                self.block(
                    mid + t * (sign * (width + side) * 0.5) + UP * (wall * 0.5),
                    size(side, wall, THICKNESS),
                    LIME,
                );
                self.block(
                    mid + t * (sign * (width + 0.09) * 0.5) + UP * ((top + bottom) * 0.5),
                    size(0.09, top - bottom, 0.24),
                    TIMBER,
                );
            }
            self.block(
                mid + UP * ((wall + top) * 0.5),
                size(width, wall - top, THICKNESS),
                LIME,
            );
            self.block(
                mid + UP * (top + 0.05),
                size(width + 0.18, 0.1, 0.24),
                TIMBER,
            );
            if matches!(panel, Bay::Entrance(_)) {
                self.block(
                    mid + n * 0.32 + UP * (FLOOR * 0.5),
                    size(width + 0.25, FLOOR, 0.48),
                    STONE,
                );
            } else {
                self.block(
                    mid + UP * (bottom * 0.5),
                    size(width, bottom, THICKNESS),
                    LIME,
                );
                let pane = mid + UP * ((top + bottom) * 0.5);
                self.block(
                    pane,
                    size(width, top - bottom, 0.04),
                    [75, 105, 117, finish::PLAIN],
                );
                self.block(pane, size(0.065, top - bottom, 0.12), TIMBER);
                self.block(pane, size(width, 0.07, 0.12), TIMBER);
                self.block(mid + UP * bottom, size(0.94, 0.11, 0.36), TIMBER);
            }
        }
    }

    fn leaf(&mut self, door: Vec3, n: Vec3, width: f32, angle: f32) {
        let t = UP.cross(n);
        let (sin, cos) = angle.to_radians().sin_cos();
        let along = t * cos + n * sin;
        let out = n * cos - t * sin;
        let hinge = door - t * (width * 0.5) + n * 0.045;
        let mid = hinge + along * (width * 0.5);
        let half = along * (width * 0.5);
        self.oriented_block(
            mid + UP * ((HEAD + FLOOR) * 0.5),
            half,
            UP * ((HEAD - FLOOR) * 0.5),
            out * 0.045,
            OAK,
        );
        for y in [0.55, 1.87] {
            self.oriented_block(mid + UP * y, half, UP * 0.05, out * 0.07, TIMBER);
        }
        self.oriented_block(
            mid + UP * 1.17 + along * (width * 0.32),
            along * 0.055,
            UP * 0.06,
            out * 0.11,
            BRASS,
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
            [42, 33, 30, finish::PLAIN],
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
                OAK,
            );
        }
    }

    fn table(&mut self, floor: Vec3, front: Vec3) {
        let t = UP.cross(front);
        let size = |w, h, d| t.abs() * w + UP * h + front.abs() * d;
        let c = floor + front * 0.28;
        self.block(
            c + UP * 0.014,
            size(2.42, 0.028, 1.76),
            [151, 59, 39, finish::PLAIN],
        );
        for sign in [-1., 1.] {
            self.block(
                c + UP * 0.032 + t * (sign * 1.08),
                size(0.07, 0.01, 1.76),
                BRASS,
            );
            for end in [-1., 1.] {
                self.block(
                    c + UP * 0.43 + t * (sign * 0.72) + front * (end * 0.28),
                    size(0.1, 0.86, 0.1),
                    TIMBER,
                );
            }
        }
        self.block(
            c + UP * 0.86,
            size(1.84, 0.12, 0.82),
            [192, 132, 72, finish::FLOORBOARDS],
        );
        self.block(
            c + UP * 0.94 - t * 0.28,
            size(0.56, 0.04, 0.38),
            [242, 211, 142, finish::PLAIN],
        );
        self.block(c + UP * 1.02 + t * 0.51, size(0.16, 0.2, 0.16), BRASS);
    }
}
