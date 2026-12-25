//! An opening bay. The long axis follows the line; the short axis is the
//! road. Both leaf poses stay inside the reserved bay.
use super::curtain::Lie;
use super::{Model, Part, Site, TIMBER, Vec3, painted};
use crate::barrier::{Kit, Layer, OpeningForm, OpeningFrame, Role, seat::Seat};
use std::f32::consts::PI;

const UP: Vec3 = Vec3::Y;
const R: f32 = 1.32;
const SPRING: f32 = 3.08;
const IRON: [u8; 3] = [58, 51, 43];

impl Model {
    /// Every piece of its door leaves.
    pub(crate) fn leaves(&self) -> impl Iterator<Item = super::Shape> {
        let leaves = self.parts().filter(|(part, _)| *part == Part::Door);
        leaves.flat_map(|(_, pieces)| pieces.map(|(shape, _)| shape))
    }

    pub(super) fn gatehouse(&mut self, site: &Site, kit: &Kit, closed: bool, seat: &Seat) {
        let t = [Vec3::X, Vec3::Z][site.line_axis()];
        let n = t.cross(UP);
        let lie = Lie::level(seat);
        let leaves = match &kit.opening.form {
            OpeningForm::Arch => {
                self.arch(kit, t, n, lie);
                Leaves::ARCH
            }
            OpeningForm::Frame(frame) => {
                let width = kit.opening.width as f32;
                self.gate_frame(kit, t, frame, width, lie);
                Leaves::flat(width * 0.5 - frame.post, frame.walk - 0.2)
            }
        };
        if !kit.opening.lamps.is_empty() {
            for (side, name) in [(-1., "lamp_a"), (1., "lamp_b")] {
                self.named(Part::Wall, name, |m| m.gate_lamps(kit, t, n, side));
            }
        }
        // Iron pins in the gap between the leaf and what it hangs on.
        for (side, name) in [(-1., "hinge_a"), (1., "hinge_b")] {
            self.named(Part::Wall, name, |m| {
                let pin = t.abs() * 0.09 + UP * 0.16 + n.abs() * 0.14;
                for y in leaves.rails {
                    let at = t * side * (leaves.hinge + 0.045) + UP * (y - 0.02) - n * 0.07;
                    m.block(at, pin, painted("plain", IRON));
                }
            });
        }
        for (side, name) in [(-1., "leaf_a"), (1., "leaf_b")] {
            self.named(Part::Door, name, |m| {
                m.gate_leaf(kit, t, n, side, closed, &leaves)
            });
        }
    }

    fn arch(&mut self, kit: &Kit, t: Vec3, n: Vec3, lie: Lie) {
        let [rubble, field, dress, cap] =
            [Role::Footing, Role::Body, Role::Trim, Role::Cap].map(|r| kit.paint(r));
        let size = |w, h, d| t * w + UP * h + n.abs() * d;
        // Each jamb is a short run of the plinth, the wall and the cap, so
        // the wall stops where they wrap it rather than sharing their
        // faces on the passage.
        let course = |y, height, depth, paint| Layer::Course {
            y,
            height,
            depth,
            paint,
        };
        let jamb = [
            course(2.315, 4.63, 2.52, Role::Body),
            course(0.36, 0.72, 2.97, Role::Footing),
            course(SPRING, 0.18, 2.96, Role::Cap),
        ];
        for (side, name) in [(-1., "jamb_a"), (1., "jamb_b")] {
            self.named(Part::Wall, name, |m| {
                let at = t * (side * 1.66);
                let start = m.pieces.len();
                m.run(t, 0.68, &jamb, 0..jamb.len(), kit, lie);
                m.shift(start, at);
                for j in 0..5 {
                    m.block(
                        at + UP * (0.95 + j as f32 * 0.47),
                        size(0.66, 0.43, 2.76),
                        dress,
                    );
                }
            });
        }
        let base = UP * SPRING;
        let radial = |i: usize| {
            let a = PI * i as f32 / 13.;
            t * a.cos() + UP * a.sin()
        };
        self.named(Part::Wall, "vault", |m| {
            // Through vault, filled spandrels, and a raised ring of wedge stones.
            for i in 0..13 {
                let a = radial(i);
                let b = radial(i + 1);
                let p = base + a * R;
                let q = base + b * R;
                let top = |v: Vec3| v + UP * (4.68 - v.y);
                let depth = n * 1.26;
                m.quad([p - depth, p + depth, q + depth, q - depth], rubble);
                for s in [-1., 1.] {
                    let v = depth * s;
                    m.quad([p + v, q + v, top(q) + v, top(p) + v], field);
                    let key = i == 6;
                    let front = n * s * if key { 1.5 } else { 1.40 };
                    let radius = if key { 1.77 } else { 1.63 };
                    let u = base + a * radius;
                    let w = base + b * radius;
                    let stone = if key {
                        cap
                    } else if i % 2 == 0 {
                        dress
                    } else {
                        field
                    };
                    m.quad([p + front, q + front, w + front, u + front], stone);
                    m.quad([u + v, u + front, w + front, w + v], stone);
                    m.quad([p + v, p + front, q + front, q + v], rubble);
                }
            }
            // The lintel course meets the dressed course above it, with no overlap.
            m.block(UP * 4.7375, size(4., 0.215, 2.96), rubble);
            m.block(UP * 4.95, size(4., 0.21, 3.), dress);
        });
        self.named(Part::Wall, "crenels", |m| {
            for side in [-1., 1.] {
                for j in -1..=1 {
                    let at = n * side * 1.08 + t * (j as f32 * 1.52);
                    m.block(at + UP * 5.44, size(0.8, 0.8, 0.68), field);
                    m.block(at + UP * 5.86, size(0.92, 0.15, 0.8), cap);
                }
            }
        });
    }

    fn gate_frame(&mut self, kit: &Kit, t: Vec3, frame: &OpeningFrame, width: f32, lie: Lie) {
        let timber = kit.paint(Role::Timber);
        let post = frame.post;
        let size = |w, h| t.abs() * w + UP * h + t.cross(UP).abs() * w;
        for (side, name) in [(-1., "post_a"), (1., "post_b")] {
            self.named(Part::Wall, name, |m| {
                let at = t * side * (width * 0.5 - post * 0.5);
                m.block(
                    at + UP * ((frame.height - lie.dig) * 0.5),
                    size(post, frame.height + lie.dig),
                    timber,
                );
                m.block(
                    at + UP * (frame.height + 0.06),
                    size(post + 0.08, 0.12),
                    kit.paint(Role::Cap),
                );
            });
        }
        self.named(Part::Wall, "walk", |m| {
            let start = m.pieces.len();
            let (top, all) = (&frame.top, 0..frame.top.len());
            m.run(t, width - post * 2., top, all, kit, Lie::default());
            m.shift(start, UP * frame.walk);
        });
    }

    fn gate_lamps(&mut self, kit: &Kit, t: Vec3, n: Vec3, side: f32) {
        let paints = crate::kit::kit().expect("building kit validated at placement");
        for lamp in &kit.opening.lamps {
            let part = crate::kit::parts::parts().id(&lamp.part);
            let half = Vec3::from(lamp.size) * 0.5;
            let [x, y, z] = lamp.at;
            for out in [-n, n] {
                let at = t * (side * x) + UP * y + out * (z + half.z);
                let frame = (at, [UP.cross(out), UP, out], half);
                self.place(paints, part, frame, [TIMBER; 2]);
            }
        }
    }

    fn gate_leaf(&mut self, kit: &Kit, t: Vec3, n: Vec3, side: f32, closed: bool, leaves: &Leaves) {
        let iron = painted("plain", IRON);
        let oak = kit.paint(Role::Leaf);
        let &Leaves {
            hinge,
            width,
            plank,
            height,
            arch,
            rail,
            rails,
            brace,
            handle,
        } = leaves;
        let hinge = t * side * hinge;
        let along = if closed { -t * side } else { n };
        let face = if closed { n } else { -t * side };
        let size = |w, h, d| along.abs() * w + UP * h + face.abs() * d;
        let mid = hinge + along * (width * 0.5);
        // The backing board stops just inside the planks' outer and
        // bottom edges.
        self.block(
            mid + UP * (height * 0.5 + 0.035),
            size(width - 0.004, height - 0.01, 0.14),
            oak,
        );
        for i in 0..6 {
            let offset = (i as f32 + 0.5) * plank;
            let rise = arch.map_or(0., |r| (r * r - (r - offset).powi(2)).sqrt());
            let h = height + 0.02 + rise;
            let paint = if i % 2 == 0 {
                oak
            } else {
                kit.paint(Role::LeafShade)
            };
            self.block(
                hinge + along * offset + UP * (h * 0.5 + 0.03),
                size(plank - 0.002, h, 0.16),
                paint,
            );
        }
        for s in [-1., 1.] {
            let rail_at = mid + face * s * 0.09;
            let [reach, low, high] = brace;
            self.brace(
                rail_at - along * reach + UP * low,
                rail_at + along * reach + UP * high,
                face,
                0.13,
                TIMBER,
            );
            for y in rails {
                self.block(rail_at + UP * y, size(rail, 0.14, 0.10), iron);
            }
            self.block(
                rail_at + along * handle[0] + UP * handle[1],
                size(0.16, 0.22, 0.16),
                painted("plain", [206, 153, 76]),
            );
        }
    }
}

/// Two leaves of six planks each, hung at `hinge` metres either side of
/// the road. Heights are in metres from the ground.
struct Leaves {
    hinge: f32,
    width: f32,
    plank: f32,
    height: f32,
    /// Plank tops follow a round arch of this radius.
    arch: Option<f32>,
    rail: f32,
    rails: [f32; 3],
    /// Half reach along the leaf, then the low and high ends.
    brace: [f32; 3],
    /// Along the leaf from its middle, and height.
    handle: [f32; 2],
}

impl Leaves {
    const ARCH: Self = Self {
        hinge: R - 0.09,
        width: 1.23,
        plank: 0.205,
        height: 2.96,
        arch: Some(R),
        rail: 1.22,
        rails: [0.46, 2.6, 3.33],
        brace: [0.52, 0.6, 2.42],
        handle: [0.43, 1.54],
    };

    // Square-topped leaves filling a clear half span.
    fn flat(half: f32, height: f32) -> Self {
        let width = half - 0.09;
        Self {
            hinge: half - 0.09,
            width,
            plank: width / 6.,
            height,
            arch: None,
            rail: width - 0.01,
            rails: [0.46, height * 0.5, height - 0.4],
            brace: [width * 0.42, 0.6, height - 0.6],
            handle: [width * 0.35, 1.54],
        }
    }
}

/// What a kit's pieces draw, held to the kit. Kits are bundled data, so a
/// test holds every one to it rather than the kit loader, which the
/// geometry is built on.
#[cfg(test)]
pub(crate) mod drawn {
    use super::super::Cast;
    use super::{Kit, Model, Part, Seat, Site};
    use crate::basis::{BODY, ROAD_RADIUS};
    use glam::DVec3;

    /// How far every part of an open opening keeps clear of the passage, so
    /// the check made at the origin holds once the gate stands at any height
    /// and its single-precision geometry is moved there.
    const PASSAGE_MARGIN: f64 = 0.02;

    // A kit's opening, open, on a plot whose line runs along x.
    fn open(kit: &Kit) -> Model {
        let size = [kit.opening.width, kit.opening.depth];
        let mut model = Model::default();
        let site = Site::new([0., 0.], size, None);
        model.gatehouse(&site, kit, false, &Seat::level(0.));
        model
    }

    /// Whether what a kit's pieces draw keeps to the kit: every drawn part says
    /// what holds it up, and the open leaves keep out of the passage and inside
    /// the depth the opening reserves. The bundled kits are held to it by test.
    pub(crate) fn check_drawn(kit: &Kit) -> Result<(), String> {
        for (piece, draws) in super::super::drawn_parts(kit) {
            kit.parts(piece)
                .check(&draws)
                .map_err(|e| format!("{piece:?}: {e}"))?;
        }
        if let Some(part) = blocked_passage(kit) {
            return Err(format!(
                "the open opening's {part:?} stands within {} m of the {} m wide, {:.2} m high passage a road needs",
                PASSAGE_MARGIN,
                2. * ROAD_RADIUS,
                super::super::BODY_CLEARANCE + BODY.y
            ));
        }
        // The reserved depth holds the leaves the geometry swings open.
        let sweep = f64::from(leaf_sweep(kit));
        if sweep > kit.opening.depth * 0.5 {
            return Err(format!(
                "open leaves reach {sweep:.2} m along the road but the opening reserves only {} m each side of the line",
                kit.opening.depth * 0.5
            ));
        }
        Ok(())
    }

    /// How far the open leaves of a kit's opening reach along the road from
    /// the line, measured on the geometry the opening draws.
    fn leaf_sweep(kit: &Kit) -> f32 {
        let model = open(kit);
        let [lo, hi] = Model::extent(model.leaves());
        lo.z.abs().max(hi.z.abs()) as f32
    }

    /// The first part of a kit's open opening standing in the passage the
    /// router assumes: a road's width, a resident's height above the ground
    /// clearance every moving body keeps, through the whole depth, grown by
    /// the margin on every side.
    fn blocked_passage(kit: &Kit) -> Option<Part> {
        let height = BODY.y;
        let y = super::super::BODY_CLEARANCE + height * 0.5;
        let reach = kit.opening.depth * 0.5;
        let passage = Cast::segment(
            DVec3::new(0., y, -reach),
            DVec3::new(0., y, reach),
            DVec3::new(2. * ROAD_RADIUS, height, 0.) + 2. * PASSAGE_MARGIN,
        );
        open(kit).parts().find_map(|(part, mut shapes)| {
            shapes
                .any(|(shape, _)| passage.contact(shape).is_some())
                .then_some(part)
        })
    }

    #[test]
    fn every_bundled_barrier_kit_draws_what_it_names() {
        let kits = crate::barrier::load(include_str!("../../assets/barriers.json")).unwrap();
        assert!(!kits.is_empty());
        for (name, kit) in &kits {
            check_drawn(kit).unwrap_or_else(|e| panic!("kit {name}: {e}"));
        }
    }
}
