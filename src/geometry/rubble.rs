//! What comes down when a part breaks. The loss follows the kit's support
//! links; what fell lies on the ground as chunks of the lost pieces. Both
//! follow from the plan alone, so nothing about them is ever saved.
use super::{BODY_CLEARANCE, Model, Paint, Shape};
use crate::{
    Part, Site,
    barrier::{Kit, Piece, Rubble, seat::Seat},
    spatial::Bounds,
};
use glam::{DVec2, Vec2, Vec3, Vec3Swizzles};

/// Chunks this low stop nobody. Every moving body clears them, also on a
/// slope, where the ground ahead of a body is higher than under it.
const LOW: f32 = BODY_CLEARANCE as f32 - 0.1;
/// How far past the plot rubble may lie higher than that. A road beside the
/// plot keeps its centre line farther off than this and half a cart.
const VERGE: f32 = 0.4;
/// The middle of a way through, where bodies and carts pass, stays bare.
const TRACK: f32 = 1.3;
/// The steepest a heap of broken stone stands, as rise over run.
const REPOSE: f32 = 1.2;
/// Heights of a heap are kept on a grid this fine, in metres.
const CELL: f32 = 0.15;
/// What a sheet of a piece, such as its tiles, counts as thick.
const SHEET: f32 = 0.08;

/// The part names each piece of a kit draws, with every option fitted.
pub(crate) fn drawn_parts(kit: &Kit) -> [(Piece, Vec<&str>); 3] {
    let level = Seat::level(0.);
    let plot = |size: [f64; 2]| Site::new([0.; 2], size, None);
    let names = |draw: &dyn Fn(&mut Model)| {
        let mut model = Model::default();
        draw(&mut model);
        model.sections.iter().map(|s| s.name).collect::<Vec<_>>()
    };
    let gate = plot([kit.opening.width, kit.opening.depth]);
    let panel: Vec<&str> = kit.section.parts.iter().map(|(n, _)| n.as_str()).collect();
    let tower = match &kit.tower.form {
        crate::barrier::TowerForm::Masonry => vec!["wall", "crenels", "posts", "roof"],
        crate::barrier::TowerForm::Frame(_) => {
            let mut parts = panel.clone();
            parts.extend(["frame", "breastwork", "roof"]);
            parts
        }
    };
    [
        (Piece::Panel, panel),
        (Piece::Tower, tower),
        (
            Piece::Opening,
            names(&|m| m.gatehouse(&gate, kit, false, &level)),
        ),
    ]
}

/// A repeatable stream of fractions in 0..1.
struct Dice(u64);

impl Dice {
    fn new(name: &str, at: DVec2) -> Self {
        let seed = at.to_array().map(f64::to_bits);
        let bytes = name
            .bytes()
            .chain(seed.into_iter().flat_map(u64::to_le_bytes));
        Self(bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        }))
    }

    fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn within(&mut self, reach: f32) -> f32 {
        (self.roll() * 2. - 1.) * reach
    }
}

/// The heaped rubble of one piece: how high it lies over the ground, on a
/// grid about the middle of the plot.
struct Heap {
    /// Half the ground it covers.
    reach: Vec2,
    count: [usize; 2],
    top: Vec<f32>,
}

impl Heap {
    fn new(half: Vec2) -> Self {
        let reach = half + VERGE;
        let count = (reach * 2. / CELL).ceil().as_uvec2();
        Self {
            reach,
            count: count.to_array().map(|n| n as usize),
            top: vec![0.; (count.x * count.y) as usize],
        }
    }

    fn cells(&self) -> impl Iterator<Item = (usize, Vec2)> + use<> {
        let ([nx, nz], reach) = (self.count, self.reach);
        (0..nx * nz).map(move |i| {
            let at = Vec2::new((i % nx) as f32 + 0.5, (i / nx) as f32 + 0.5);
            (i, at * CELL - reach)
        })
    }

    fn at(&self, p: Vec2) -> f32 {
        let cell = ((p + self.reach) / CELL).floor();
        let [nx, nz] = self.count;
        if cell.min_element() < 0. || cell.x >= nx as f32 || cell.y >= nz as f32 {
            return 0.;
        }
        self.top[cell.y as usize * nx + cell.x as usize]
    }

    /// Pour `volume` on, as steep as it takes and no steeper than loose
    /// pieces lie. `room` is how far a place is from the edge of the ground
    /// the heap may cover. Returns the ground it now covers and how much of
    /// the volume found no place on it.
    fn pour(&mut self, volume: f32, most: f32, room: impl Fn(Vec2) -> f32) -> [f32; 2] {
        let rooms: Vec<f32> = self.cells().map(|(_, p)| room(p).max(0.)).collect();
        let raised = |slope: f32| {
            let tops = rooms.iter().map(move |r| (r * slope).min(most));
            tops.zip(&self.top).map(|(new, old)| new.max(*old))
        };
        let added = |slope: f32| {
            let more = raised(slope).zip(&self.top).map(|(new, old)| new - old);
            more.sum::<f32>() * CELL * CELL
        };
        let left = (volume - added(REPOSE)).max(0.);
        let (mut low, mut high) = (0., REPOSE);
        if added(high) > volume {
            for _ in 0..12 {
                let mid = (low + high) * 0.5;
                if added(mid) > volume {
                    high = mid;
                } else {
                    low = mid;
                }
            }
        }
        self.top = raised(high).collect();
        let covered = rooms.iter().filter(|r| **r > 0.).count();
        [covered as f32 * CELL * CELL, left]
    }
}

/// What fell of one part: how much, and of which paints.
struct Fallen {
    volume: f32,
    paints: Vec<(f32, Paint)>,
}

impl Fallen {
    fn of(pieces: &[(Shape, Paint)]) -> Self {
        let paints: Vec<(f32, Paint)> = (pieces.iter())
            .map(|(shape, paint)| {
                let volume = match shape {
                    Shape::Block {
                        axes: [x, y, z], ..
                    } => 8. * x.length() * y.length() * z.length(),
                    Shape::Triangle([a, b, c]) => (*b - *a).cross(*c - *a).length() * 0.5 * SHEET,
                };
                (volume, *paint)
            })
            .collect();
        Self {
            volume: paints.iter().map(|p| p.0).sum(),
            paints,
        }
    }

    /// Big pieces leave most of the chunks.
    fn paint(&self, dice: &mut Dice) -> Paint {
        let mut pick = dice.roll() * self.volume;
        let found = self.paints.iter().find(|(volume, _)| {
            pick -= volume;
            pick <= 0.
        });
        found.unwrap_or(&self.paints[0]).1
    }
}

impl Model {
    /// Drop every part of this piece that `site` no longer holds up.
    pub(super) fn wreck(&mut self, site: &Site, kit: &Kit, piece: Piece, seat: &Seat) {
        let parts = kit.parts(piece);
        let whole = std::mem::take(self);
        let mut fallen = Vec::new();
        for section in &whole.sections {
            let pieces = &whole.pieces[section.range.clone()];
            if parts.stands(section.name, &site.broken) {
                self.named(section.part, section.name, |m| {
                    let moved = |i: usize| i - section.range.start + m.pieces.len();
                    let placed = (whole.placements.iter())
                        .filter(|p| section.range.contains(&p.pieces.start))
                        .map(|p| super::Placement {
                            pieces: moved(p.pieces.start)..moved(p.pieces.end),
                            ..p.clone()
                        });
                    m.placements.extend(placed.collect::<Vec<_>>());
                    m.pieces.extend_from_slice(pieces);
                });
            } else {
                fallen.push((section, pieces, &kit.rubble[parts.falls(section.name)]));
            }
        }
        // Chunks lie clear of whatever still stands on the ground, and
        // against the torn ends.
        let still = self.ground_blocks(|p| seat.ground(site, p));
        for (section, pieces, rubble) in &fallen {
            if rubble.ragged > 0. && parts.founded(section.name) {
                let mut dice = Dice::new(section.name, site.center);
                self.named(section.part, "", |m| {
                    m.stumps(site, piece, rubble, pieces, &mut dice);
                });
            }
        }
        let mut heap = Heap::new(site.size.as_vec2() * 0.5);
        for (section, pieces, rubble) in fallen {
            let mut dice = Dice::new(section.name, site.center);
            self.named(Part::Rubble, "", |m| {
                m.drop_part(
                    site, piece, seat, rubble, pieces, &still, &mut heap, &mut dice,
                );
            });
        }
    }

    /// The torn ends of a founded part, still bonded to whatever stands
    /// beside the plot: courses that reach less far in the higher they are.
    fn stumps(
        &mut self,
        site: &Site,
        piece: Piece,
        rubble: &Rubble,
        fallen: &[(Shape, Paint)],
        dice: &mut Dice,
    ) {
        const COURSE: f32 = 0.36;
        const STONE: f32 = 0.58;
        let half = site.size.as_vec2() * 0.5;
        let blocks: Vec<([Vec3; 2], Paint)> = (fallen.iter())
            .filter(|(shape, _)| matches!(shape, Shape::Block { .. }))
            .map(|&(shape, paint)| {
                let [lo, hi] = Self::extent(std::iter::once(shape));
                ([lo.as_vec3(), hi.as_vec3()], paint)
            })
            .collect();
        let top = blocks.iter().fold(0., |y: f32, ([_, hi], _)| y.max(hi.y));
        // Lines meet a tower on any side, and other pieces at their ends.
        let axes = match piece {
            Piece::Tower => vec![0, 1],
            _ => vec![site.line_axis()],
        };
        for axis in axes {
            let across = 1 - axis;
            let most = rubble.ragged.min(half[axis] - rubble.way * 0.5);
            for side in [-1., 1.] {
                // Each stack of stones across the end is torn at its own height.
                let stacks = (2. * half[across] / STONE).ceil() as usize;
                for i in 0..stacks {
                    let from = i as f32 * STONE - half[across];
                    let torn = top * (0.35 + 0.55 * dice.roll());
                    let mut kept: Vec<[Vec3; 2]> = Vec::new();
                    for course in 0..(torn / COURSE).ceil() as i32 {
                        let y = course as f32 * COURSE;
                        let in_by = most * (1. - y / torn).sqrt() * (0.55 + 0.45 * dice.roll());
                        if in_by < 0.06 {
                            continue;
                        }
                        // The lowest course keeps its footing in the ground.
                        let foot = if course == 0 { f32::MIN } else { y };
                        let (mut lo, mut hi) = (Vec2::ZERO, Vec2::ZERO);
                        lo[across] = from;
                        hi[across] = from + STONE;
                        lo[axis] = if side < 0. {
                            -half[axis]
                        } else {
                            half[axis] - in_by
                        };
                        hi[axis] = lo[axis] + in_by;
                        for ([a, b], paint) in &blocks {
                            let a = a.max(Vec3::new(lo.x, foot, lo.y));
                            let b = b.min(Vec3::new(hi.x, y + COURSE, hi.y));
                            // Trim whose wall was torn away behind it fell too.
                            let rests = |[c, d]: &[Vec3; 2]| {
                                a.xz().cmplt(d.xz()).all()
                                    && c.xz().cmplt(b.xz()).all()
                                    && d.y >= a.y - 0.02
                            };
                            if (b - a).min_element() > 0.02
                                && (course == 0 || kept.iter().any(rests))
                            {
                                self.block((a + b) * 0.5, b - a, *paint);
                                kept.push([a, b]);
                            }
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn drop_part(
        &mut self,
        site: &Site,
        piece: Piece,
        seat: &Seat,
        rubble: &Rubble,
        pieces: &[(Shape, Paint)],
        still: &[Bounds],
        heap: &mut Heap,
        dice: &mut Dice,
    ) {
        let fallen = Fallen::of(pieces);
        if fallen.volume == 0. {
            return;
        }
        let axis = site.line_axis();
        let half = site.size.as_vec2() * 0.5;
        let taken =
            |p: Vec2, by: f64| (still.iter()).any(|b| b.expanded(by).contains(p.as_dvec2()));
        let clear = |p: Vec2| match rubble.way {
            0. => f32::INFINITY,
            way => p[axis].abs() - way * 0.5,
        };
        let volume = fallen.volume * rubble.bulk;
        let [covered, left] = heap.pour(volume, rubble.height, |p| {
            if taken(p, 0.) {
                return 0.;
            }
            (half + VERGE - p.abs()).min_element().min(clear(p))
        });
        let ground = |p: Vec2| seat.ground(site, p.as_dvec2());
        // Under the loose pieces the heap is solid.
        let step = 3. * CELL;
        let core = (heap.reach * 2. / step).ceil().as_ivec2();
        for i in 0..core.x * core.y {
            let at =
                (Vec2::new((i % core.x) as f32, (i / core.x) as f32) + 0.5) * step - heap.reach;
            let corners = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)];
            let low = (corners.iter())
                .map(|&(x, z)| heap.at(at + Vec2::new(x, z) * step * 0.5))
                .fold(heap.at(at), f32::min)
                - 0.08;
            if low > 0.2 && !taken(at, 0.) {
                let foot = ground(at) - 0.1;
                let size = Vec3::new(step, low + 0.1, step);
                let mid = Vec3::new(at.x, foot + size.y * 0.5, at.y);
                self.block(mid, size, fallen.paint(dice));
            }
        }
        let [long, high, deep] = rubble.chunk;
        // Enough to hide the core, and a few that rolled off.
        let layers = covered * 2.2 / (long * deep);
        let count = |volume: f32| volume / (long * high * deep);
        let heaped = count(volume - left).min(layers).ceil() as u16;
        let rolled = count(left).min(44.).max(f32::from(heaped) * 0.2).ceil() as u16;
        for n in 0..(heaped + rolled).min(rubble.most) {
            let paint = fallen.paint(dice);
            let [long, high, deep] = [long, high, deep].map(|m| m * (1. + dice.within(0.35)));
            // What found no place on the heap rolled out past it, away from
            // the line, whose next pieces stand at the ends.
            let mut out = Vec2::splat(VERGE * 0.7);
            if n < rolled {
                out[1 - axis] = rubble.spread;
                if piece == Piece::Tower {
                    out[axis] = rubble.spread;
                }
            }
            for _ in 0..16 {
                let at = Vec2::new(dice.within(half.x + out.x), dice.within(half.y + out.y));
                let lies = heap.at(at);
                let (s, c) = (dice.roll() * std::f32::consts::TAU).sin_cos();
                // Loose pieces tip on a heap and lie flat on the ground.
                let tip = if lies > 0.15 { 0.45 } else { 0.08 };
                let up = Vec3::new(dice.within(tip), 1., dice.within(tip)).normalize();
                let along = up.cross(Vec3::new(-s, 0., c)).normalize();
                let axes = [
                    along * (long * 0.5),
                    up * (high * 0.5),
                    along.cross(up) * (deep * 0.5),
                ];
                let reach: Vec3 = axes.iter().map(|a| a.abs()).sum();
                let plan = reach.xz();
                if (still.iter()).any(|b| {
                    b.expanded(f64::from(plan.min_element()) * 0.6)
                        .contains(at.as_dvec2())
                }) {
                    continue;
                }
                let past = at[axis].abs() - plan[axis];
                if rubble.way > 0. && past < TRACK * 0.5 {
                    continue;
                }
                // Half sunk among the others, or most of it on the ground.
                let mut top = (lies + reach.y * 0.7).max(reach.y * 1.7);
                let beside = (at.abs() + plan).cmple(half + VERGE).all();
                if !beside || past < rubble.way * 0.5 {
                    top = top.min(LOW);
                }
                self.oriented_block(
                    Vec3::new(at.x, ground(at) + top - reach.y, at.y),
                    axes[0],
                    axes[1],
                    axes[2],
                    paint,
                );
                break;
            }
        }
    }

    /// The plan of every piece that a body walking on the `ground` meets.
    fn ground_blocks(&self, ground: impl Fn(DVec2) -> f32) -> Vec<Bounds> {
        let head = BODY_CLEARANCE + crate::traffic::BODY.y;
        (self.pieces.iter())
            .map(|&(shape, _)| Self::extent(std::iter::once(shape)))
            .filter(|[lo, hi]| {
                let y = f64::from(ground((lo.xz() + hi.xz()) * 0.5));
                hi.y > y + BODY_CLEARANCE && lo.y < y + head
            })
            .map(crate::routes::projection)
            .collect()
    }
}

impl Seat {
    /// The ground at a point of the plot or just off it, from its middle.
    fn ground(&self, site: &Site, at: DVec2) -> f32 {
        let t = (at / site.size + 0.5)
            .clamp(DVec2::ZERO, DVec2::ONE)
            .as_vec2();
        let [a, b, c, d] = self.corners;
        let near = a + (b - a) * t.x;
        near + (d + (c - d) * t.x - near) * t.y
    }
}

impl Site {
    fn model(&self) -> Option<Model> {
        let barrier = self.barrier.as_ref()?;
        Some(Model::barrier(self, barrier, &Seat::level(0.)))
    }

    /// This site as it stood before anything of it broke.
    fn mended(&self) -> Self {
        let mut whole = self.clone();
        whole.broken.clear();
        whole
    }

    /// Every part this site has when whole, and whether it still stands.
    fn parts(&self) -> Vec<(Part, &'static str, bool)> {
        let Some(barrier) = &self.barrier else {
            return Vec::new();
        };
        let kit = barrier.kit.kit().parts(barrier.piece);
        let sections = self.mended().model().map(|m| m.sections);
        (sections.into_iter().flatten())
            .filter(|s| !s.name.is_empty())
            .map(|s| (s.part, s.name, kit.stands(s.name, &self.broken)))
            .collect()
    }

    /// The parts of this site that stand, by the names its kit gives them.
    pub(crate) fn standing_parts(&self) -> Vec<&'static str> {
        let parts = self.parts().into_iter();
        parts
            .filter_map(|(_, name, up)| up.then_some(name))
            .collect()
    }

    /// Break one standing part. Returns what comes down with it. Leaves
    /// that lose one of their number hang open and close no more.
    pub(crate) fn break_part(&mut self, part: &str) -> Result<Vec<String>, String> {
        let before = self.standing_parts();
        if !before.contains(&part) {
            return Err(if self.barrier.is_none() {
                "its kit names no parts to break".into()
            } else if before.is_empty() {
                "nothing of it stands any more".into()
            } else {
                format!("no standing part {part}: choose from {}", before.join(", "))
            });
        }
        self.broken.push(part.into());
        self.broken.sort();
        if !self.can_close() {
            self.set_gate_closed(false);
        }
        let after = self.standing_parts();
        Ok(before
            .into_iter()
            .filter(|name| *name != part && !after.contains(name))
            .map(str::to_owned)
            .collect())
    }

    /// What a player calls one of this site's parts.
    #[cfg(feature = "viewer")]
    pub(crate) fn part_called(&self, part: &str) -> String {
        use crate::support::End;
        let kit = self.barrier.as_ref().map(|b| b.kit.kit().parts(b.piece));
        let Some((name, end)) = kit.and_then(|parts| parts.called(part)) else {
            return part.into();
        };
        let ends = [["west", "east"], ["north", "south"]][self.line_axis()];
        match end {
            Some(End::First) => format!("{} {name}", ends[0]),
            Some(End::Last) => format!("{} {name}", ends[1]),
            None => name.into(),
        }
    }

    /// Every standing part, with what would come down if it broke.
    #[cfg(feature = "viewer")]
    pub(crate) fn breakable(&self) -> Vec<(&'static str, Vec<String>)> {
        (self.standing_parts().into_iter())
            .filter_map(|part| Some((part, self.clone().break_part(part).ok()?)))
            .collect()
    }

    /// Whether every leaf of a gate still hangs.
    pub(crate) fn can_close(&self) -> bool {
        let mut parts = self.parts().into_iter();
        self.gate() && parts.all(|(part, _, up)| up || part != Part::Door)
    }

    /// Where a damaged piece still stops a body on the ground: what stands
    /// of it and the rubble too high to walk over. None while it is whole.
    pub(crate) fn wreckage(&self) -> Option<Vec<Bounds>> {
        if self.broken.is_empty() {
            return None;
        }
        Some(self.model()?.ground_blocks(|_| 0.))
    }

    /// Check the damage of a plan against the parts its kit names.
    pub(crate) fn validate_damage(&self) -> Result<(), String> {
        if self.broken.is_empty() {
            return Ok(());
        }
        let parts = self.mended().standing_parts();
        if let Some(name) = self.broken.iter().find(|n| !parts.contains(&n.as_str())) {
            return Err(format!("no part {name} to break"));
        }
        if !self.broken.is_sorted_by(|a, b| a < b) {
            return Err("broken parts must be sorted and named once".into());
        }
        if self.gate_closed() && !self.can_close() {
            return Err("a gate off its hinges cannot be closed".into());
        }
        Ok(())
    }
}

#[test]
fn every_kit_drops_what_it_carried_and_leaves_the_way_its_rubble_says() {
    let lanterns = |s: &Site| s.model().unwrap().placements.len();
    for kit in crate::barrier::kit_names() {
        let arms = [[-20, 0], [0, 0], [20, 0]];
        let pieces = crate::wall::lay(kit, None, "w", &arms, &[[10, 0]]).unwrap();
        for (id, site) in pieces {
            let across = [-9., 9.].map(|z| DVec2::new(site.center.x, z));
            let bars = |s: &Site| s.obstructs(&across, 1.);
            assert!(bars(&site), "{kit} {id}");
            for part in site.standing_parts() {
                let mut hit = site.clone();
                let dropped = hit.break_part(part).unwrap();
                hit.validate_damage().unwrap();
                match (site.piece().unwrap(), part) {
                    // The arch needs both of its sides; the far side stands.
                    (Piece::Opening, "jamb_a" | "post_a") => {
                        assert!(dropped.contains(&"leaf_a".into()) && !hit.can_close());
                        let up = hit.standing_parts();
                        assert!(up.contains(&"leaf_b") && !up.contains(&"vault"));
                        assert!(!bars(&hit), "{kit} {id} {part}");
                        // Its lanterns fell with it, and the far side's hang on.
                        assert_eq!(lanterns(&hit) * 2, lanterns(&site));
                    }
                    (Piece::Opening, "leaf_a") => {
                        assert!(!bars(&hit) && lanterns(&hit) == lanterns(&site));
                    }
                    (Piece::Opening, _) => assert!(!bars(&hit), "{kit} {id} {part}"),
                    // A breached panel is a way through, a fallen tower a heap.
                    // So is a timber tower without its stakes, between its posts.
                    (Piece::Panel, "wall") | (_, "stakes") => {
                        assert!(!dropped.is_empty() && !bars(&hit), "{kit} {id}");
                    }
                    _ => assert!(bars(&hit), "{kit} {id} {part}"),
                }
            }
        }
    }
}
