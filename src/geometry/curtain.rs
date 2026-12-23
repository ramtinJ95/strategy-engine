//! Barrier pieces are built in local metres before the site translation.
//! A panel follows its kit's section; towers and openings take the kit's
//! palette and are fitted to its plot sizes.
use super::{Model, Part, Site, Vec3, finish, painted};
use crate::barrier::{Courses, Kit, Layer, Role, Seating, TowerFrame as Frame, Width, seat::Seat};

use std::ops::Range;

const UP: Vec3 = Vec3::Y;
/// How far a piece reaches into ground that slopes under it.
const DIG: f32 = 0.1;

/// How a straight run meets the ground, in metres from its base line. The
/// default is level ground at the base line.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Lie {
    /// Where the courses start at the run's two ends.
    rake: [f32; 2],
    /// The ground at its two ends.
    ground: [f32; 2],
    /// How far below that ground its foot reaches.
    pub(super) dig: f32,
}

impl Lie {
    /// Level courses over ground that falls away below them.
    pub(super) fn level(seat: &Seat) -> Self {
        Self {
            dig: if seat.low < 0. { DIG - seat.low } else { 0. },
            ..Self::default()
        }
    }
}

impl Model {
    pub(super) fn courses(&mut self, site: &Site, kit: &'static Kit, seat: &Seat) {
        let axis = site.line_axis();
        let along = [Vec3::X, Vec3::Z][axis];
        let width = site.size.max_element() as f32;
        let Courses { layers, parts } = &kit.section;
        let follows = matches!(kit.seating, Some(Seating::Follows { .. })) && !seat.flat();
        let [start, end] = seat.ends(axis);
        for (name, of) in parts {
            self.named(Part::Wall, name, |m| {
                if !follows {
                    return m.run(along, width, layers, of.clone(), kit, Lie::level(seat));
                }
                for (side, ends) in [(-1., [start, seat.mid]), (1., [seat.mid, end])] {
                    let from = m.pieces.len();
                    let lie = Lie {
                        rake: ends,
                        ground: ends,
                        dig: DIG - seat.low,
                    };
                    m.run(along, width * 0.5, layers, of.clone(), kit, lie);
                    m.shift(from, along * (width * 0.25 * side));
                }
            });
        }
    }

    // Draw layers along a straight run of `width` metres centred on the
    // local origin. Stakes stay plumb and reach the ground under them, and
    // the footing of a staked run lies on that ground; without stakes the
    // courses that start at the base line run down to it. Only the layers
    // `of` one part are drawn, as they show beside all the others.
    pub(super) fn run(
        &mut self,
        along: Vec3,
        width: f32,
        layers: &[Layer],
        of: Range<usize>,
        kit: &Kit,
        lie: Lie,
    ) {
        let face = along.cross(UP);
        let size = |w, h, d| along.abs() * w + UP * h + face.abs() * d;
        let staked = layers.iter().any(|l| matches!(l, Layer::Stakes { .. }));
        let at = |[a, b]: [f32; 2], x: f32| a + (b - a) * (x / width + 0.5);
        let base = |paint| {
            if staked && paint == Role::Footing {
                lie.ground
            } else {
                lie.rake
            }
        };
        for (i, layer) in layers.iter().enumerate().filter(|(i, _)| of.contains(i)) {
            match layer {
                &Layer::Course { depth, paint, .. } => {
                    for [low, high] in exposed(layers, i) {
                        let low = if !staked && low <= 0. && lie.dig > 0. {
                            lie.ground[0].min(lie.ground[1]) - lie.dig
                        } else {
                            low
                        };
                        let mid = UP * ((low + high) * 0.5);
                        let size = size(width, high - low, depth);
                        self.raked(mid, size, along, base(paint), kit.paint(paint));
                    }
                }
                &Layer::Batter {
                    toe: [low, out],
                    shoulder: [high, inset],
                    paint,
                } => {
                    let [start, end] = base(paint);
                    let paint = kit.paint(paint);
                    let mid = UP * ((start + end) * 0.5);
                    let x = along * (width * 0.5) + UP * ((end - start) * 0.5);
                    for side in [-1., 1.] {
                        let toe = mid + UP * low + face * side * out;
                        let shoulder = mid + UP * high + face * side * inset;
                        self.quad([toe - x, toe + x, shoulder + x, shoulder - x], paint);
                        for end in [-x, x] {
                            self.triangle(
                                [
                                    toe + end,
                                    shoulder + end,
                                    mid + end + face * side * inset + UP * low,
                                ],
                                paint,
                            );
                        }
                    }
                }
                Layer::Bays { spacing, pieces } => {
                    let count = (width / spacing).round() as i32;
                    let step = width / count as f32;
                    for i in 0..count {
                        let x = (i as f32 + 0.5) * step - width * 0.5;
                        let mid = along * x + UP * at(lie.rake, x);
                        for piece in pieces {
                            let w = match piece.width {
                                Width::Metres(w) => w,
                                Width::Share(share) => step * share,
                            };
                            self.block(
                                mid + UP * piece.y,
                                size(w, piece.height, piece.depth),
                                kit.paint(piece.paint),
                            );
                        }
                    }
                }
                &Layer::Stakes {
                    spacing,
                    width: thick,
                    height,
                    vary,
                    point,
                    paint,
                    tip,
                } => {
                    let count = ((width / spacing).round() as i32).max(1);
                    let step = width / count as f32;
                    let half = thick * 0.5;
                    for i in 0..count {
                        let x = (i as f32 + 0.5) * step - width * 0.5;
                        // Stakes cut to slightly different lengths, the
                        // same for a given place along any run.
                        let cut = vary * jitter(x);
                        let top = height - cut;
                        let mid = along * x + UP * at(lie.rake, x);
                        let foot = at(lie.ground, x) - at(lie.rake, x) - lie.dig;
                        self.block(
                            mid + UP * ((foot + top) * 0.5),
                            size(thick, top - foot, thick),
                            kit.paint(paint),
                        );
                        let apex = mid + UP * (top + point);
                        for n in [along, face, -along, -face] {
                            let t = UP.cross(n);
                            let edge = mid + UP * top + n * half;
                            self.triangle([edge - t * half, edge + t * half, apex], kit.paint(tip));
                        }
                    }
                }
            }
        }
    }

    // A block of a run whose base line rakes from `start` to `end`.
    fn raked(
        &mut self,
        mid: Vec3,
        size: Vec3,
        along: Vec3,
        [start, end]: [f32; 2],
        paint: super::Paint,
    ) {
        let mid = mid + UP * ((start + end) * 0.5);
        if start == end {
            return self.block(mid, size, paint);
        }
        let reach = along * (along.abs().dot(size) * 0.5) + UP * ((end - start) * 0.5);
        let face = along.cross(UP);
        self.oriented_block(
            mid,
            reach,
            face.cross(reach).normalize() * (size.y * 0.5),
            face * (face.abs().dot(size) * 0.5),
            paint,
        );
    }

    // Draw layers along each face of a square of `size` metres, set in by
    // `inset` from its edge and lifted by `lift`. Each run's ends stop a
    // centimetre inside the square, behind the corner posts' faces.
    fn ring(
        &mut self,
        [size, inset, lift]: [f32; 3],
        layers: &[Layer],
        of: Range<usize>,
        kit: &Kit,
        lie: impl Fn(Vec3) -> Lie,
    ) {
        for n in [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z] {
            let start = self.pieces.len();
            self.run(UP.cross(n), size - 0.02, layers, of.clone(), kit, lie(n));
            self.shift(start, n * (size * 0.5 - inset) + UP * lift);
        }
    }

    // Without a roof the posts stop at the breastwork.
    pub(super) fn frame_tower(
        &mut self,
        kit: &'static Kit,
        size: f32,
        frame: &Frame,
        roofed: bool,
        seat: &Seat,
    ) {
        let &Frame {
            post,
            deck,
            eave,
            ref breastwork,
            ..
        } = frame;
        let timber = kit.paint(Role::Timber);
        let half = size * 0.5;
        let level = Lie::level(seat);
        // The ground under the corner on side `v` of the middle.
        let corner = |v: Vec3| {
            let [a, b, c, d] = seat.corners;
            match (v.x > 0., v.z > 0.) {
                (false, false) => a,
                (true, false) => b,
                (true, true) => c,
                (false, true) => d,
            }
        };
        let skirt = |n| {
            let t = UP.cross(n);
            Lie {
                ground: [corner(n - t), corner(n + t)],
                ..level
            }
        };
        let inset = kit.panel.thickness as f32 * 0.5;
        for (name, of) in &kit.section.parts {
            self.named(Part::Wall, name, |m| {
                m.ring(
                    [size, inset, 0.],
                    &kit.section.layers,
                    of.clone(),
                    kit,
                    skirt,
                );
            });
        }
        let top = deck + if roofed { eave } else { 1. };
        self.named(Part::Wall, "frame", |m| {
            for n in [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z] {
                let out = n + UP.cross(n);
                let foot = if level.dig > 0. {
                    corner(out) - DIG
                } else {
                    0.
                };
                m.block(
                    out * (half - post * 0.5) + UP * ((foot + top) * 0.5),
                    Vec3::new(post, top - foot, post),
                    timber,
                );
            }
            m.block(UP * deck, Vec3::new(size, 0.22, size), timber);
        });
        self.named(Part::Wall, "breastwork", |m| {
            let edge = [size - post, post * 0.5, deck + 0.11];
            m.ring(edge, breastwork, 0..breastwork.len(), kit, |_| {
                Lie::default()
            });
        });
        if roofed {
            self.named(Part::Roof, "roof", |m| m.frame_roof(kit, size, frame));
        }
    }

    fn frame_roof(&mut self, kit: &Kit, size: f32, frame: &Frame) {
        let eaves = UP * (frame.deck + frame.eave);
        let half = size * 0.5 + 0.3;
        self.block(
            eaves - UP * 0.08,
            Vec3::new(size, 0.16, size),
            kit.paint(Role::Timber),
        );
        for n in [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z] {
            let t = UP.cross(n);
            self.triangle(
                [
                    eaves + (n - t) * half,
                    eaves + (n + t) * half,
                    eaves + UP * frame.roof,
                ],
                kit.paint(Role::Roof),
            );
        }
    }

    // A roofed top carries its roof on four corner posts above the merlons.
    pub(super) fn lookout(&mut self, kit: &Kit, roofed: bool, seat: &Seat) {
        let [rubble, field, dress, cap] =
            [Role::Footing, Role::Body, Role::Trim, Role::Cap].map(|r| kit.paint(r));
        let slit = painted("plain", [46, 40, 35]);
        let square = |w, h| Vec3::new(w, h, w);
        const SIDES: [Vec3; 4] = [Vec3::X, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Z];
        self.named(Part::Wall, "wall", |m| {
            m.block(UP * 3.42, square(3.62, 6.84), field);
            // The plinth runs down to the lowest ground.
            let foot = -Lie::level(seat).dig;
            m.block(UP * ((foot + 0.96) * 0.5), square(4., 0.96 - foot), rubble);
            m.block(UP * 1.22, square(3.9, 0.2), dress);
            m.block(UP * 4.09, square(3.82, 0.2), dress);
            m.block(UP * 6.30, square(3.77, 0.17), rubble);
            m.block(UP * 6.89, square(4., 0.29), dress);
            m.block(UP * 7.03, square(3.7, 0.12), rubble);
            for n in SIDES {
                let t = UP.cross(n);
                let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
                let edge = |d| n * d + t * d;
                m.quad(
                    [
                        edge(2.) + UP * 0.96,
                        edge(2.) - t * 4. + UP * 0.96,
                        edge(1.86) - t * 3.72 + UP * 1.20,
                        edge(1.86) + UP * 1.20,
                    ],
                    dress,
                );
                // Flush landing for a curtain arriving on any face.
                m.block(n * 1.88 + UP * 2.56, size(1.5, 3.2, 0.24), field);
                for j in 0..11 {
                    let w = if j % 2 == 0 { 0.55 } else { 0.4 };
                    m.block(
                        edge(1.94 - w * 0.5) + UP * (1.55 + 0.46 * j as f32),
                        square(w, 0.44),
                        dress,
                    );
                }
                for sign in [-1., 1.] {
                    let at = n * 1.81 + t * (sign * 0.72) + UP * 5.32;
                    m.block(at, size(0.39, 1.24, 0.09), dress);
                    m.block(at + n * 0.05, size(0.15, 0.92, 0.06), slit);
                    m.block(at - UP * 0.56, size(0.52, 0.15, 0.25), cap);
                }
                for j in -2..=2 {
                    let at = n * 1.82 + t * (j as f32 * 0.77);
                    m.block(at + UP * 6.58, size(0.31, 0.43, 0.29), dress);
                }
            }
        });
        self.named(Part::Wall, "crenels", |m| {
            for n in SIDES {
                let t = UP.cross(n);
                let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
                m.block(n * 1.68 + UP * 7.25, size(3.94, 0.5, 0.56), field);
                for j in 0..3 {
                    let at = n * 1.62 + t * (1.62 - j as f32 * 1.08);
                    m.block(at + UP * 7.91, square(0.62, 0.87), field);
                    m.block(at + UP * 8.38, square(0.75, 0.16), cap);
                }
            }
        });
        if roofed {
            self.named(Part::Wall, "posts", |m| {
                for n in SIDES {
                    m.block(
                        (n + UP.cross(n)) * 1.25 + UP * 7.98,
                        square(0.20, 1.88),
                        kit.paint(Role::Timber),
                    );
                }
            });
            self.named(Part::Roof, "roof", |m| m.lookout_roof(kit));
        }
    }

    fn lookout_roof(&mut self, kit: &Kit) {
        let square = |w, h| Vec3::new(w, h, w);
        let timber = kit.paint(Role::Timber);
        self.block(UP * 8.86, square(3.88, 0.19), timber);
        self.block(UP * 8.99, square(4., 0.14), timber);
        for n in [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z] {
            let t = UP.cross(n);
            self.triangle(
                [
                    UP * 9.04 + (n - t) * 2.,
                    UP * 9.04 + (n + t) * 2.,
                    UP * 11.6,
                ],
                kit.paint(Role::Roof),
            );
        }
        self.block(
            UP * 11.68,
            square(0.16, 0.55),
            [207, 156, 76, finish::PLAIN],
        );
    }
}

// The heights where course `i` of a run shows. Every course spans the
// whole run, so where a deeper course wraps a shallower one their end
// faces would share a plane and z-fight in two paints. The shallower
// course stops there instead; it would be hidden inside anyway. Of two
// equally deep courses the earlier one keeps the overlap.
fn exposed(layers: &[Layer], i: usize) -> Vec<[f32; 2]> {
    let course = |layer: &Layer| match *layer {
        Layer::Course {
            y, height, depth, ..
        } => Some(([y - height * 0.5, y + height * 0.5], depth)),
        _ => None,
    };
    let ([low, high], depth) = course(&layers[i]).expect("a course");
    let mut spans = vec![[low, high]];
    let wrapping = (layers.iter().enumerate())
        .filter_map(|(j, layer)| course(layer).map(|c| (j, c)))
        .filter(|&(j, (_, d))| d > depth || (d == depth && j < i));
    for (_, ([lo, hi], _)) in wrapping {
        spans = spans
            .into_iter()
            .flat_map(|[a, b]| [[a, b.min(lo)], [a.max(hi), b]])
            .filter(|[a, b]| b - a > 1e-4)
            .collect();
    }
    spans
}

// A fixed fraction in 0..1 for a place along a run.
fn jitter(x: f32) -> f32 {
    let mut h = (x * 100.).round() as i32 as u32;
    h = (h ^ 0x9e37_79b9).wrapping_mul(0x85eb_ca6b);
    h ^= h >> 15;
    (h >> 8) as f32 / (1 << 24) as f32
}
