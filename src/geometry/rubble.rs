//! What comes down when a part breaks. The loss follows the kit's support
//! links; what fell lies on the ground as chunks of the lost pieces. Both
//! follow from the plan and its land, so nothing about them is ever saved.
use super::{BODY_CLEARANCE, FLOOR, Model, Paint, Placement, Rotor, Section, Shape, Span, ground};
use crate::{
    Part, Site,
    barrier::{Kit, Piece, Rubble, seat::Seat},
    spatial::{Bounds, Frame, Rect},
    support::Parts,
};
use glam::{DVec2, DVec3, Vec2, Vec3, Vec3Swizzles};
use std::{collections::BTreeMap, ops::Range};

/// Chunks this low stop nobody. Every moving body clears them, also on a
/// slope, where the ground ahead of a body is higher than under it.
const LOW: f32 = BODY_CLEARANCE as f32 - 0.1;
/// How far past the plot rubble may lie higher than that. A road beside the
/// plot keeps its centre line farther off than this and half a cart.
const VERGE: f32 = 0.4;
/// The same beside a building, where a lane may pass closer: its centre line
/// keeps this and half a loaded carrier off the plot.
const EAVES: f32 = 0.2;
/// The middle of a way through, where bodies and carts pass, stays bare.
const TRACK: f32 = 1.3;
/// The steepest a heap of broken stone stands, as rise over run.
const REPOSE: f32 = 1.2;
/// Heights of a heap are kept on a grid this fine, in metres.
const CELL: f32 = 0.15;
/// What a sheet of a piece, such as its tiles, counts as thick.
const SHEET: f32 = 0.08;

/// What falls this far or farther onto something broad stays lying on it.
const DROP: f32 = 0.3;
/// How narrow such a thing may be, and how far in from its edge a fragment's
/// middle lies on it: this far, or an eighth of what is narrow.
const LEDGE: f64 = 0.25;
const RIM: f64 = 0.08;

type Drawn = (Shape, Paint);
/// The plan of something that stands, and the heights it reaches between.
type Standing = (Bounds, [f32; 2]);

/// The part names each piece of a kit draws, with every option fitted.
pub(crate) fn drawn_parts(kit: &Kit) -> [(Piece, Vec<&str>); 3] {
    let level = Seat::level(0.);
    let plot = |size: [f64; 2]| Site::new([0.; 2], size, None);
    let names = |draw: &dyn Fn(&mut Model)| {
        let mut model = Model::default();
        draw(&mut model);
        model.spans.iter().map(|s| s.name).collect::<Vec<_>>()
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
    fn new(reach: Vec2) -> Self {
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
    fn of(pieces: &[Drawn]) -> Self {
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

fn standing(ends: [DVec3; 2]) -> Standing {
    let plan = crate::routes::projection(ends);
    (plan, ends.map(|end| end.y as f32))
}

/// Every place in `area` where a fragment turned one of these ways comes to
/// rest, with where its middle then is.
fn free_places(
    [from, to]: [Vec2; 2],
    turns: [[Vec3; 3]; 2],
    settle: impl Fn(Vec2, [Vec3; 3]) -> Option<Vec3>,
) -> Vec<(Vec3, [Vec3; 3])> {
    const EVERY: f32 = 0.1;
    let count = ((to - from) / EVERY).ceil().max(Vec2::ONE).as_uvec2();
    let first = (from + to - (count - 1).as_vec2() * EVERY) * 0.5;
    let places = (0..count.x * count.y)
        .map(|i| first + Vec2::new((i % count.x) as f32, (i / count.x) as f32) * EVERY);
    places
        .flat_map(|at| turns.map(|axes| settle(at, axes).map(|center| (center, axes))))
        .flatten()
        .collect()
}

/// The ground a wreck lies on, about the middle of its plot.
pub(super) struct Lot<'a> {
    parts: &'a Parts,
    rubble: &'a BTreeMap<String, Rubble>,
    /// Half the plot.
    half: Vec2,
    /// The height of the ground a chunk comes to rest on.
    ground: Box<dyn Fn(Vec2) -> f32 + 'a>,
    /// The axis a way through is as wide along, where its middle is, and
    /// the only side of the plot it is kept on, if not on both.
    axis: usize,
    at: f32,
    open: Option<f32>,
    /// Whether neighbours may stand on every side, not only at the ends.
    ringed: bool,
    /// Whether a part comes down where it stood, not all over the plot.
    local: bool,
    /// How far past the plot what fell may lie too high to walk over.
    verge: f32,
    /// The ground that everything that falls must lie on, about the middle
    /// of the plot, where other things may stand close by.
    room: Option<[Vec2; 2]>,
}

impl<'a> Lot<'a> {
    /// A piece of a defensive line.
    pub fn line(site: &'a Site, kit: &'a Kit, piece: Piece, seat: &'a Seat) -> Self {
        Self {
            parts: kit.parts(piece),
            rubble: &kit.rubble,
            half: site.size.as_vec2() * 0.5,
            ground: Box::new(|p| seat.ground(site, p.as_dvec2())),
            axis: site.line_axis(),
            at: 0.,
            open: None,
            ringed: piece == Piece::Tower,
            local: false,
            verge: VERGE,
            room: None,
        }
    }

    /// An upright building: what falls inside lies on its floor, and the
    /// way in through its door stays open.
    fn building(
        site: &Site,
        kit: &'a crate::kit::BuildingKit,
        land: impl Fn(DVec2) -> f32 + 'a,
    ) -> Self {
        let body = site.body();
        let (front, _) = site.jamb();
        let middle = (body.center - site.center).as_vec2();
        let inside = body.size.as_vec2() * 0.5;
        let axis = usize::from(front.x.abs() > 0.5);
        Self {
            parts: &kit.parts,
            rubble: &kit.rubble,
            half: site.size.as_vec2() * 0.5,
            ground: Box::new(move |p| {
                let within = (p - middle).abs().cmple(inside).all();
                if within { FLOOR } else { land(p.as_dvec2()) }
            }),
            axis,
            at: middle[axis],
            open: Some(front.xz()[1 - axis].signum()),
            ringed: true,
            local: true,
            verge: EAVES,
            room: None,
        }
    }

    /// A prop, whose fragments stay in the room it was set out with.
    pub fn prop(
        site: &Site,
        prop: crate::kit::dressing::KitProp,
        land: impl Fn(DVec2) -> f32 + 'a,
    ) -> Self {
        Self {
            parts: &prop.kit().parts,
            rubble: &crate::kit::dressing::DRESSING.rubble,
            half: site.size.as_vec2() * 0.5,
            ground: Box::new(move |p| land(p.as_dvec2())),
            axis: 0,
            at: 0.,
            open: None,
            ringed: true,
            local: true,
            verge: 0.,
            room: Some(prop.room()),
        }
    }

    /// Half the ground rubble may heap up on, about the middle of the plot.
    fn reach(&self) -> Vec2 {
        match self.room {
            Some([lo, hi]) => lo.abs().max(hi.abs()),
            None => self.half + self.verge,
        }
    }

    /// How far a place is from the middle of the way kept open.
    fn aside(&self, p: Vec2) -> f32 {
        match self.open {
            Some(side) if p[1 - self.axis] * side < 0. => f32::INFINITY,
            _ => (p[self.axis] - self.at).abs(),
        }
    }

    /// Where the pieces of a fallen part come to lie.
    fn fall(&self, pieces: &[Drawn]) -> [Vec2; 2] {
        if !self.local {
            return [-self.half, self.half];
        }
        let [lo, hi] = Model::extent(pieces.iter().map(|p| p.0)).map(|p| p.as_vec3());
        let out = (0.4 * hi.y).min(1.5);
        let [from, to] = self.room.unwrap_or([-self.half, self.half]);
        [
            (lo.xz() - out).clamp(from, to),
            (hi.xz() + out).clamp(from, to),
        ]
    }

    /// Where the middle of a fragment with this turned half size comes to
    /// rest at a place of its room, over whatever `still` stands there, when
    /// it falls from `base`. None where it would lie inside something or
    /// reach out of the room.
    fn rest(
        &self,
        [from, to]: [Vec2; 2],
        at: Vec2,
        half: Vec3,
        base: f32,
        lies: f32,
        still: &[Standing],
    ) -> Option<f32> {
        let plan = half.xz();
        if (at - plan).cmplt(from).any() || (at + plan).cmpgt(to).any() {
            return None;
        }
        let ground = (self.ground)(at);
        let under = (still.iter())
            .filter(|(b, [_, top])| {
                let wide = (b.max - b.min).min_element();
                let on = b.expanded(-RIM.min(wide / 8.)).contains(at.as_dvec2());
                wide >= LEDGE && top + DROP <= base && on
            })
            .fold(ground, |y, (_, [_, top])| y.max(*top));
        let top = if under > ground {
            under + half.y * 2.
        } else {
            ground + (lies + half.y * 0.7).max(half.y * 1.7)
        };
        let ends = [at - plan, at + plan].map(|p| p.as_dvec2());
        let fragment = Bounds {
            min: ends[0],
            max: ends[1],
        };
        let meets =
            |(b, [low, high]): &Standing| *low < top && *high > under + 0.02 && b.crowds(fragment);
        (!still.iter().any(meets)).then_some(top - half.y)
    }
}

impl Model {
    /// Drop what a building no longer holds up, on its floor and beside it.
    /// `land` is how high the ground lies about its middle, from its floor.
    pub(super) fn ruin(
        &mut self,
        site: &Site,
        kit: &crate::kit::BuildingKit,
        land: impl Fn(DVec2) -> f32,
    ) {
        let origin = ground(site.center, 0.);
        self.translate(-origin);
        self.wreck(site, &Lot::building(site, kit, land));
        self.translate(origin);
    }

    /// Take over a run of another model's pieces, with what it carries.
    fn keep(&mut self, whole: &Self, run: Range<usize>) {
        let to = self.pieces.len();
        let moved = |r: &Range<usize>| r.start - run.start + to..r.end - run.start + to;
        let within = |r: &Range<usize>| run.start <= r.start && r.end <= run.end;
        let rotors = whole.rotors.iter().filter(|r| within(&r.pieces));
        self.rotors.extend(rotors.map(|r| Rotor {
            frame: moved(&r.frame),
            pieces: moved(&r.pieces),
            ..r.clone()
        }));
        let placements = whole.placements.iter().filter(|p| within(&p.pieces));
        self.placements.extend(placements.map(|p| Placement {
            pieces: moved(&p.pieces),
            ..p.clone()
        }));
        self.pieces.extend_from_slice(&whole.pieces[run]);
    }

    /// Drop every part of this piece that `site` no longer holds up.
    pub(super) fn wreck(&mut self, site: &Site, lot: &Lot) {
        let whole = std::mem::take(self);
        let mut fallen: Vec<(Part, &str, Vec<Drawn>, &Rubble)> = Vec::new();
        for section in &whole.sections {
            let start = self.pieces.len();
            let mut next = section.range.start;
            let spans = (whole.spans.iter()).filter(|s| {
                section.range.start <= s.range.start && s.range.end <= section.range.end
            });
            for span in spans {
                self.keep(&whole, next..span.range.start);
                next = span.range.end;
                if lot.parts.stands(span.name, &site.broken) {
                    let start = self.pieces.len();
                    self.keep(&whole, span.range.clone());
                    self.mark(span.name, start);
                } else if let Some(falls) = lot.parts.falls(span.name) {
                    let rubble = &lot.rubble[falls];
                    let pieces = &whole.pieces[span.range.clone()];
                    // A part drawn in several runs falls as one.
                    match fallen.iter_mut().find(|f| f.1 == span.name) {
                        Some(part) => part.2.extend_from_slice(pieces),
                        None => fallen.push((section.part, span.name, pieces.to_vec(), rubble)),
                    }
                }
            }
            self.keep(&whole, next..section.range.end);
            if self.pieces.len() > start {
                self.sections.push(Section {
                    part: section.part,
                    range: start..self.pieces.len(),
                });
            }
        }
        // Chunks lie clear of whatever still stands on the ground, and
        // against the torn ends.
        let still = match lot.room {
            // The parts of a prop are small: each is one thing to fall on or
            // beside, however many pieces draw it.
            Some(_) => {
                let runs = self.spans.iter().map(|s| &self.pieces[s.range.clone()]);
                runs.map(|run| standing(Self::extent(run.iter().map(|p| p.0))))
                    .collect()
            }
            None => self.standing_blocks(|p| (lot.ground)(p.as_vec2())),
        };
        for (part, name, pieces, rubble) in &fallen {
            if rubble.ragged > 0. && lot.parts.founded(name) {
                let mut dice = Dice::new(name, site.center);
                self.section(*part, |m| m.stumps(lot, rubble, pieces, &mut dice));
            }
        }
        let mut heap = Heap::new(lot.reach());
        for (_, name, pieces, rubble) in fallen {
            let mut dice = Dice::new(name, site.center);
            self.section(Part::Rubble, |m| {
                m.drop_part(lot, rubble, &pieces, &still, &mut heap, &mut dice);
            });
        }
    }

    /// The torn ends of a founded part, still bonded to whatever stands
    /// beside the plot: courses that reach less far in the higher they are.
    fn stumps(&mut self, lot: &Lot, rubble: &Rubble, fallen: &[Drawn], dice: &mut Dice) {
        const COURSE: f32 = 0.36;
        const STONE: f32 = 0.58;
        let blocks: Vec<([Vec3; 2], Paint)> = (fallen.iter())
            .filter(|(shape, _)| matches!(shape, Shape::Block { .. }))
            .map(|&(shape, paint)| {
                let [lo, hi] = Self::extent(std::iter::once(shape));
                ([lo.as_vec3(), hi.as_vec3()], paint)
            })
            .collect();
        let top = blocks.iter().fold(0., |y: f32, ([_, hi], _)| y.max(hi.y));
        let [from, to] = if lot.local {
            let bound = |pick: fn(Vec2, Vec2) -> Vec2, from| {
                let ends = blocks.iter().flat_map(|(ends, _)| ends);
                ends.fold(Vec2::splat(from), |p, end| pick(p, end.xz()))
            };
            [
                bound(Vec2::min, f32::INFINITY),
                bound(Vec2::max, f32::NEG_INFINITY),
            ]
        } else {
            [-lot.half, lot.half]
        };
        // A wall of a building is bonded at its two ends, a tower in a line
        // on any side, and the other pieces of a line at their ends.
        let axes = match (lot.local, lot.ringed) {
            (true, _) => vec![usize::from(to.x - from.x < to.y - from.y)],
            (false, true) => vec![0, 1],
            (false, false) => vec![lot.axis],
        };
        for axis in axes {
            let across = 1 - axis;
            let most = (rubble.ragged).min((to[axis] - from[axis] - rubble.way) * 0.5);
            for side in [-1., 1.] {
                // Each stack of stones across the end is torn at its own height.
                let stacks = ((to[across] - from[across]) / STONE).ceil() as usize;
                for i in 0..stacks {
                    let near = i as f32 * STONE + from[across];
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
                        lo[across] = near;
                        hi[across] = near + STONE;
                        lo[axis] = if side < 0. {
                            from[axis]
                        } else {
                            to[axis] - in_by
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

    fn drop_part(
        &mut self,
        lot: &Lot,
        rubble: &Rubble,
        pieces: &[Drawn],
        still: &[Standing],
        heap: &mut Heap,
        dice: &mut Dice,
    ) {
        let fallen = Fallen::of(pieces);
        if fallen.volume == 0. {
            return;
        }
        let before = self.pieces.len();
        let (axis, half) = (lot.axis, lot.half);
        let [from, to] = lot.fall(pieces);
        // Nothing falls through a wall that stands higher than it did.
        let ([lo, hi], base) = {
            let [lo, hi] = Self::extent(pieces.iter().map(|p| p.0));
            ([lo.xz(), hi.xz()], lo.y as f32)
        };
        // What a prop holds overhead is no wall, nor in the way on the ground.
        let down = |low: f32| lot.room.is_none() || low <= DROP;
        let high = (still.iter()).filter(|(_, [low, top])| *top > base + 0.5 && down(*low));
        let walls: Vec<&Bounds> = high.map(|(b, _)| b).filter(|_| lot.local).collect();
        let taken = |p: Vec2| {
            let p = p.as_dvec2();
            let from = p.clamp(lo, hi);
            (still.iter()).any(|(b, [low, _])| down(*low) && b.contains(p))
                || walls.iter().any(|b| b.cuts(from, p))
        };
        let clear = |p: Vec2| match rubble.way {
            0. => f32::INFINITY,
            way => lot.aside(p) - way * 0.5,
        };
        let volume = fallen.volume * rubble.bulk;
        let [covered, left] = heap.pour(volume, rubble.height, |p| {
            if taken(p) {
                return 0.;
            }
            let edge = (p - from + lot.verge).min(to + lot.verge - p).min_element();
            edge.min(clear(p))
        });
        let ground = &lot.ground;
        // Under the loose pieces the heap is solid.
        let step = 3. * CELL;
        let core = (heap.reach * 2. / step).ceil().as_ivec2();
        let mut settle = Dice::new("core", from.as_dvec2());
        for i in 0..core.x * core.y {
            let at =
                (Vec2::new((i % core.x) as f32, (i / core.x) as f32) + 0.5) * step - heap.reach;
            let corners = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)];
            let low = (corners.iter())
                .map(|&(x, z)| heap.at(at + Vec2::new(x, z) * step * 0.5))
                .fold(heap.at(at), f32::min)
                - 0.08;
            if low > 0.2 && !taken(at) {
                let foot = ground(at) - 0.1;
                let size = Vec3::new(step, low + 0.1, step);
                let mid = Vec3::new(at.x, foot + size.y * 0.5, at.y);
                // No two lie level, so that they never read as one slab.
                let up = Vec3::new(settle.within(0.22), 1., settle.within(0.22)).normalize();
                let along = up.cross(Vec3::new(settle.within(0.5), 0., 1.)).normalize();
                self.oriented_block(
                    mid,
                    along * (size.x * 0.5),
                    up * (size.y * 0.5),
                    along.cross(up) * (size.z * 0.5),
                    fallen.paint(dice),
                );
            }
        }
        let mut chunk = Vec3::from(rubble.chunk);
        if let Some([from, to]) = lot.room {
            chunk.x = chunk.x.min((to - from).max_element() * 0.7);
        }
        let [long, high, deep] = chunk.to_array();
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
            let mut out = Vec2::splat(lot.verge * 0.7);
            if n < rolled {
                out[1 - axis] = rubble.spread;
                if lot.ringed {
                    out[axis] = rubble.spread;
                }
            }
            // Where the middle of the fragment comes to rest at a place, if
            // it may lie there.
            let settle = |at: Vec2, axes: [Vec3; 3]| {
                let lies = heap.at(at);
                let reach: Vec3 = axes.iter().map(|a| a.abs()).sum();
                let plan = reach.xz();
                if let Some(room) = lot.room {
                    if walls.iter().any(|b| {
                        let to = at.as_dvec2();
                        b.cuts(to.clamp(lo, hi), to)
                    }) {
                        return None;
                    }
                    let y = lot.rest(room, at, reach, base, lies, still)?;
                    return Some(Vec3::new(at.x, y, at.y));
                }
                let by = f64::from(plan.min_element()) * 0.6;
                let near = |b: &Bounds| b.expanded(by).contains(at.as_dvec2());
                if still.iter().any(|(b, _)| near(b)) || taken(at) {
                    return None;
                }
                let past = lot.aside(at) - plan[axis];
                if rubble.way > 0. && past < TRACK * 0.5 {
                    return None;
                }
                // Half sunk among the others, or most of it on the ground.
                let mut top = (lies + reach.y * 0.7).max(reach.y * 1.7);
                let beside = (at.abs() + plan).cmple(half + lot.verge).all();
                // Off the edge of a floor it would hang too high over the lane.
                let edge = at + at.signum() * plan;
                if lot.local && !beside && ground(at) > ground(edge) + 0.1 {
                    return None;
                }
                if !beside || past < rubble.way * 0.5 {
                    top = top.min(LOW);
                }
                Some(Vec3::new(at.x, ground(at) + top - reach.y, at.y))
            };
            let mut found = None;
            for _ in 0..16 {
                let reach = (to - from) * 0.5 + out;
                let at = (from + to) * 0.5 + Vec2::new(dice.within(reach.x), dice.within(reach.y));
                let (s, c) = (dice.roll() * std::f32::consts::TAU).sin_cos();
                // Loose pieces tip on a heap and lie flat on the ground.
                let tip = if heap.at(at) > 0.15 { 0.45 } else { 0.08 };
                let up = Vec3::new(dice.within(tip), 1., dice.within(tip)).normalize();
                let along = up.cross(Vec3::new(-s, 0., c)).normalize();
                let axes = [
                    along * (long * 0.5),
                    up * (high * 0.5),
                    along.cross(up) * (deep * 0.5),
                ];
                if let Some(center) = settle(at, axes) {
                    found = Some((center, axes));
                    break;
                }
            }
            // Nothing that fell may vanish. What found no place by chance
            // goes to one there is, whole or in smaller pieces.
            if found.is_none() && (lot.room.is_some() || self.pieces.len() == before) {
                let area = lot.room.unwrap_or([from - lot.verge, to + lot.verge]);
                found = [1., 0.6, 0.35].into_iter().find_map(|part| {
                    let x = Vec3::X * (long * part * 0.5);
                    let y = Vec3::Y * (high * 0.5);
                    let z = Vec3::Z * (deep * part * 0.5);
                    let free = free_places(area, [[x, y, z], [x.zyx(), y, z.zyx()]], settle);
                    // Spread over them all, not heaped on the nearest.
                    let turn = (f32::from(n) * 0.618).fract();
                    (free.get((turn * free.len() as f32) as usize)).copied()
                });
                // With no ground left at all it lies on whatever stands there.
                found = found.or_else(|| {
                    let at = (area[0] + area[1]) * 0.5;
                    let over = |(b, [low, _]): &&Standing| down(*low) && b.contains(at.as_dvec2());
                    let tops = still.iter().filter(over).map(|(_, y)| y[1]);
                    let center = at.extend(tops.fold(ground(at), f32::max) + high * 0.5);
                    let half = (area[1] - area[0]).min(Vec2::new(long, deep)) * 0.5;
                    let axes = [Vec3::X * half.x, Vec3::Y * high * 0.5, Vec3::Z * half.y];
                    Some((center.xzy(), axes))
                });
            }
            if let Some((center, axes)) = found {
                self.oriented_block(center, axes[0], axes[1], axes[2], paint);
            }
        }
    }

    /// The plan of every piece that a body walking on the `ground` meets.
    fn ground_blocks(&self, ground: impl Fn(DVec2) -> f32) -> Vec<Bounds> {
        let blocks = self.standing_blocks(ground).into_iter();
        blocks.map(|(plan, _)| plan).collect()
    }

    /// The same, each with the heights it reaches between.
    fn standing_blocks(&self, ground: impl Fn(DVec2) -> f32) -> Vec<Standing> {
        let head = BODY_CLEARANCE + crate::traffic::BODY.y;
        (self.pieces.iter())
            .map(|&(shape, _)| Self::extent(std::iter::once(shape)))
            .filter(|[lo, hi]| {
                let y = f64::from(ground((lo.xz() + hi.xz()) * 0.5));
                hi.y > y + BODY_CLEARANCE && lo.y < y + head
            })
            .map(standing)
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

/// What there is of a part, as a box round each of its pieces in the frame of
/// its plot.
#[derive(Clone)]
pub(crate) struct Bulk {
    frame: Frame,
    boxes: Vec<[DVec3; 2]>,
}

impl Bulk {
    /// Nothing but these points.
    pub(crate) fn points(at: impl IntoIterator<Item = DVec3>) -> Self {
        Self {
            frame: Frame::UPRIGHT,
            boxes: at.into_iter().map(|p| [p, p]).collect(),
        }
    }

    /// The nearest of it to a point.
    pub(crate) fn nearest(&self, p: DVec3) -> Option<DVec3> {
        let flat = |v: DVec2| DVec3::new(v.x, p.y, v.y);
        let local = flat(self.frame.local(p.xz()));
        let on = self.boxes.iter().map(|[lo, hi]| local.clamp(*lo, *hi));
        let near = on.min_by(|a, b| a.distance(local).total_cmp(&b.distance(local)))?;
        let at = self.frame.world(near.xz());
        Some(DVec3::new(at.x, near.y, at.y))
    }

    /// The ground all of it is over.
    pub(crate) fn over(&self) -> Option<Bounds> {
        let first = self.boxes.first()?;
        let whole = (self.boxes.iter()).fold(*first, |[lo, hi], b| [lo.min(b[0]), hi.max(b[1])]);
        let local = Bounds {
            min: whole[0].xz(),
            max: whole[1].xz(),
        };
        let frame = self.frame;
        Some(Rect { frame, local }.bounds())
    }

    /// So many places all over it, each on the faces to both sides, with the
    /// way that face looks.
    #[cfg(feature = "viewer")]
    pub(crate) fn faces(&self, count: usize) -> Vec<(DVec3, DVec3)> {
        // Spread evenly however many there are, and the same every time.
        let share = |i: usize, by: f64| ((i as f64 + 0.5) * by).fract();
        let place = |(i, side): (usize, f64)| {
            let [lo, hi] = self.boxes[(share(i, 0.618034) * self.boxes.len() as f64) as usize];
            let (mid, half) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
            let along = 2. * share(i, 0.7549) - 1.;
            let (off, normal) = if half.z <= half.x {
                (DVec2::new(half.x * along, half.z * side), DVec2::Y * side)
            } else {
                (DVec2::new(half.x * side, half.z * along), DVec2::X * side)
            };
            let at = self.frame.world(mid.xz() + off);
            let up = lo.y + (hi.y - lo.y) * (0.3 + 0.6 * share(i, 0.5698));
            let normal = self.frame.turn(normal);
            (
                DVec3::new(at.x, up, at.y),
                DVec3::new(normal.x, 0., normal.y),
            )
        };
        if self.boxes.is_empty() {
            return Vec::new();
        }
        (0..count)
            .flat_map(|i| [(i, -1.), (i, 1.)])
            .map(place)
            .collect()
    }
}

impl Site {
    /// What its kit says holds up each of its parts, if it has any.
    fn held(&self) -> Option<&'static Parts> {
        match &self.barrier {
            Some(barrier) => Some(barrier.kit.kit().parts(barrier.piece)),
            None if let Some(prop) = self.dressing() => Some(&prop.parts),
            None if self.door.is_some() => crate::kit::kit().ok().map(|kit| &kit.parts),
            None => None,
        }
    }

    /// This site as it stood before anything of it broke.
    pub(crate) fn mended(&self) -> Self {
        let mut whole = self.clone();
        whole.broken.clear();
        whole
    }

    /// Whether it is the same building or piece, however broken it is: a gate
    /// may be open or shut, and a building turned, moved or without a road.
    pub(crate) fn built_as(&self, other: &Self) -> bool {
        let bare = |site: &Self| {
            let mut site = site.mended();
            site.set_gate_closed(false);
            site.disconnected = false;
            if !site.defence() {
                (site.center, site.turn) = (glam::DVec2::ZERO, 0.);
            }
            site
        };
        bare(self) == bare(other)
    }

    /// Every part this site has when whole, and whether it still stands, but
    /// for those that would leave nothing: they are no part to a player.
    pub(crate) fn parts(&self) -> Vec<(Part, &'static str, bool)> {
        let Some(held) = self.held() else {
            return Vec::new();
        };
        let whole = Model::build("", &self.mended(), 0., 0.);
        let part = |span: &Span| {
            let mut sections = whole.sections.iter();
            let found = sections.find(|s| s.range.contains(&span.range.start));
            found.expect("a span lies in a section").part
        };
        let mut parts: Vec<(Part, &'static str, bool)> = Vec::new();
        for span in &whole.spans {
            let falls = held.falls(span.name).is_some();
            if falls && parts.iter().all(|(_, name, _)| *name != span.name) {
                parts.push((part(span), span.name, held.stands(span.name, &self.broken)));
            }
        }
        parts
    }

    /// The kit entry of a prop set out beside a building or a street.
    pub(crate) fn dressing(&self) -> Option<&'static crate::kit::dressing::Prop> {
        match self.prop {
            Some(crate::Prop::Kit(prop)) => Some(prop.kit()),
            _ => None,
        }
    }

    /// How much harm a part takes that stands.
    pub(crate) fn takes(&self, part: &str) -> Option<std::num::NonZeroU32> {
        if !self.standing_parts().contains(&part) {
            return None;
        }
        let rubble = match &self.barrier {
            Some(barrier) => &barrier.kit.kit().rubble,
            None if self.dressing().is_some() => &crate::kit::dressing::DRESSING.rubble,
            None => &crate::kit::kit().ok()?.rubble,
        };
        Some(rubble[self.held()?.falls(part)?].takes)
    }

    /// All that is drawn of a part, on ground this high.
    pub(crate) fn bulk(&self, part: &str, elevation: f32) -> Bulk {
        let model = Model::build("", &self.mended(), elevation, 0.);
        let frame = self.frame();
        let spans = model.spans.iter().filter(|span| span.name == part);
        let boxes = spans
            .flat_map(|span| &model.pieces[span.range.clone()])
            .map(|&(shape, _)| Model::extent_in(frame, std::iter::once(shape)))
            .collect();
        Bulk { frame, boxes }
    }

    /// Whether a part stands on the ground by itself.
    #[cfg(feature = "viewer")]
    pub(crate) fn founded(&self, part: &str) -> bool {
        self.held().is_some_and(|held| held.founded(part))
    }

    /// Whether a part its kit names is up, for whatever rests on it.
    pub(crate) fn holds(&self, part: &str) -> bool {
        self.held()
            .is_some_and(|held| held.stands(part, &self.broken))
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
            return Err(if self.held().is_none() {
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

    /// Put a broken part up again. Returns what comes up with it.
    pub(crate) fn mend_part(&mut self, part: &str) -> Result<Vec<String>, String> {
        let before = self.standing_parts();
        let Some(i) = self.broken.iter().position(|name| name == part) else {
            return Err(if before.contains(&part) {
                format!("{part} stands already")
            } else if self.broken.is_empty() {
                "nothing of it is broken".into()
            } else {
                format!("choose a broken part: {}", self.broken.join(", "))
            });
        };
        self.broken.remove(i);
        let mut up = self.standing_parts();
        if !up.contains(&part) {
            return Err(format!("what {part} rests on is broken too"));
        }
        up.retain(|name| *name != part && !before.contains(name));
        Ok(up.into_iter().map(str::to_owned).collect())
    }

    /// What it takes to put up these parts, by what they are made of.
    pub(crate) fn costs<'p>(
        &self,
        parts: impl IntoIterator<Item = &'p str>,
    ) -> Result<crate::barrier::Takes, String> {
        let held = self.held().ok_or("its kit names no parts to build")?;
        let rubble = match &self.barrier {
            Some(barrier) => &barrier.kit.kit().rubble,
            None => &crate::kit::kit().map_err(|e| e.to_string())?.rubble,
        };
        let mut all = crate::barrier::Takes::default();
        for part in parts {
            let costs = held.falls(part).and_then(|r| rubble[r].costs.as_ref());
            all.add(costs.ok_or_else(|| format!("its kit does not say what {part} costs"))?)?;
        }
        Ok(all)
    }

    /// What a player calls one of this site's parts.
    #[cfg(feature = "viewer")]
    pub(crate) fn part_called(&self, part: &str) -> String {
        use crate::support::End;
        let Some((name, end)) = self.held().and_then(|parts| parts.called(part)) else {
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
        let Some(held) = self.held() else {
            return Vec::new();
        };
        let up = self.standing_parts();
        let falls = |part: &str| {
            let gone = [&self.broken[..], &[part.to_owned()]].concat();
            let with = up.iter().filter(|n| **n != part && !held.stands(n, &gone));
            with.map(|n| (*n).to_owned()).collect()
        };
        up.iter().map(|part| (*part, falls(part))).collect()
    }

    /// Whether every leaf of a gate still hangs.
    pub(crate) fn can_close(&self) -> bool {
        let mut parts = self.parts().into_iter();
        self.gate() && parts.all(|(part, _, up)| up || part != Part::Door)
    }

    /// Where a damaged piece still stops a body on the ground: what stands
    /// of it and the rubble too high to walk over. None while it is whole, and
    /// for a building, whose rubble stays on its own plot.
    pub(crate) fn wreckage(&self) -> Option<Vec<Bounds>> {
        if self.broken.is_empty() || self.barrier.is_none() {
            return None;
        }
        Some(Model::build("", self, 0., 0.).ground_blocks(|_| 0.))
    }

    /// The first of these parts that its kit does not name.
    pub(crate) fn unknown_part<'a>(&self, parts: &'a [String]) -> Option<&'a String> {
        if parts.is_empty() {
            return None;
        }
        let known = self.mended().standing_parts();
        parts.iter().find(|n| !known.contains(&n.as_str()))
    }

    /// Check the damage of a plan against the parts its kit names.
    pub(crate) fn validate_damage(&self) -> Result<(), String> {
        if self.broken.is_empty() {
            return Ok(());
        }
        if let Some(name) = self.unknown_part(&self.broken) {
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
    let lanterns = |s: &Site| Model::build("", s, 0., 0.).placements.len();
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
                let lies = rubble(&Model::build("", &hit, 0., 0.));
                #[cfg(feature = "viewer")]
                assert_eq!(
                    hit.breached(),
                    !bars(&hit) && !hit.can_close(),
                    "{id} {part}"
                );
                assert!(!lies.is_empty(), "{kit} {id}: {part} vanishes");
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

#[cfg(feature = "viewer")]
#[test]
fn every_building_drops_only_what_a_part_carried_and_keeps_its_door_clear() {
    let kit = crate::kit::kit().unwrap();
    let known = super::building_parts();
    let bodies = (crate::Archetype::ALL.into_iter())
        .flat_map(|a| kit.variants(a, crate::Side::East).unwrap());
    for (variant, site) in bodies {
        let name = variant.name;
        let up = site.standing_parts();
        assert!(up.iter().all(|part| known.contains(part)), "{name} {up:?}");
        // How many places inside, before and behind the middle, the rain
        // falling straight down does not reach.
        let dry = |site: &Site| {
            let mut world = crate::World::default();
            world.place("b".into(), site.clone()).unwrap();
            let body = site.body();
            [0.3, -0.3].map(|x| {
                (-3..=3)
                    .filter(|z| {
                        let at = body.center + body.size * DVec2::new(x, f64::from(*z) * 0.1);
                        let cover = world.shelter([at.x, 2.3, at.y], [0.; 2]);
                        cover.unwrap().is_some()
                    })
                    .count()
            })
        };
        assert_eq!(dry(&site), [7, 7], "{name}");
        let lights = |site: &Site| {
            let placed = Model::build("", site, 0., 0.).placements;
            let parts = crate::kit::parts::parts();
            (placed.iter())
                .filter(|p| !parts.lights(p.part).is_empty())
                .count()
        };
        let smokes = |site: &Site| {
            let placed = Model::build("", site, 0., 0.).placements;
            let parts = crate::kit::parts::parts();
            (placed.iter()).any(|p| parts.smokes(p.part, &placed).next().is_some())
        };
        for &part in &up {
            let mut hit = site.clone();
            let dropped = hit.break_part(part).unwrap();
            hit.validate_damage().unwrap();
            let lies = rubble(&Model::build("", &hit, 0., 0.));
            assert!(!lies.is_empty(), "{name}: {part} vanishes");
            let fell = |part: &str| dropped.iter().any(|p| p == part);
            // The door's lantern falls with its wall, the fire with its hearth.
            if part == "wall_front" || part == "hearth" {
                assert!(lights(&hit) < lights(&site), "{name}: {part}");
            }
            assert!(
                part != "hearth" || !smokes(&hit),
                "{name}: smoke of no fire"
            );
            // Light inside meets a wall every way out, and gets past only
            // those that fell: a wing gone leaves the wall behind it.
            let (walls, middle) = (hit.room_walls(), hit.body().center.as_vec2());
            for k in 0..64 {
                let way = Vec2::from_angle(k as f32 * 0.098 + 0.01) * 20.;
                let mut met = walls.iter().filter(|w| {
                    let [a, e] = [w.ends[0] - middle, w.ends[1] - w.ends[0]];
                    let turn = way.perp_dot(e);
                    let [ray, along] = [a.perp_dot(e) / turn, a.perp_dot(way) / turn];
                    ray > 0. && (0. ..=1.).contains(&along)
                });
                let kept = met.any(|w| w.up || part.starts_with("wall_"));
                assert!(kept, "{name}: {part}, way {k}");
            }
            let down = walls.iter().any(|w| !w.up);
            let wall =
                part.starts_with("wall_") || part.starts_with("wing_") && !part.contains("roof");
            assert_eq!(down, wall, "{name}: {part}");
            if part == "wall_back" {
                assert!(
                    fell("roof_back") && !fell("roof_front"),
                    "{name} {dropped:?}"
                );
                let [front, back] = dry(&hit);
                assert!(front == 7 && back <= 2, "{name} {front} {back}");
            }
            // The narrowest lane beside the plot stays clear of what fell.
            let near = site.padded(f64::from(EAVES) + 0.01).bounds();
            let fallen = Model::build("", &hit, 0., 0.).ground_blocks(|_| 0.);
            assert!(
                (fallen.iter()).all(|b| near.contains(b.min) && near.contains(b.max)),
                "{name}: {part} falls into a lane"
            );
            let (door, outside) = hit.entrance().unwrap();
            let bars = |site: &Site| {
                let blocks = Model::build("", site, 0., 0.).ground_blocks(|_| 0.);
                let near = blocks
                    .iter()
                    .filter(|b| b.expanded(0.5).cuts(outside, door));
                near.count()
            };
            assert!(bars(&hit) <= bars(&site), "{name}: {part} bars the door");
        }
    }
}

/// The extents of what lies there as rubble.
#[cfg(test)]
fn rubble(model: &Model) -> Vec<[DVec3; 2]> {
    let heaps = model.sections.iter().filter(|s| s.part == Part::Rubble);
    let pieces = heaps.flat_map(|s| &model.pieces[s.range.clone()]);
    pieces
        .map(|p| Model::extent(std::iter::once(p.0)))
        .collect()
}

#[test]
fn every_part_of_a_prop_comes_to_lie_in_its_room_and_in_nothing_that_stands() {
    use crate::kit::dressing::{DRESSING, KitProp};
    for name in DRESSING.props.keys() {
        // Hardly any room, and all a prop may take.
        for room in [[0, 0, 0, 10], [50; 4]] {
            let prop = KitProp::find(name).with_room(room);
            let [w, _, d] = prop.kit().size.map(f64::from);
            let mut site = Site::new([0.; 2], [w, d], None);
            site.prop = Some(crate::Prop::Kit(prop));
            let up = site.standing_parts();
            assert!(!up.is_empty() && !up.contains(&"water"), "{name} {up:?}");
            for part in up {
                let mut hit = site.clone();
                hit.break_part(part).unwrap();
                let model = Model::build("", &hit, 0., 0.);
                let fell = rubble(&model);
                assert!(!fell.is_empty(), "{name}: {part} vanishes");
                let [from, to] = prop.room().map(|p| p.as_dvec2());
                let stands = (model.spans.iter())
                    .map(|s| Model::extent(model.pieces[s.range.clone()].iter().map(|p| p.0)))
                    .collect::<Vec<_>>();
                for [lo, hi] in fell {
                    let inside = lo.xz().cmpge(from - 0.02) & hi.xz().cmple(to + 0.02);
                    assert!(inside.all(), "{name}: {part} at {lo}..{hi} of {room:?}");
                    let middle = (lo + hi) * 0.5;
                    let within = |[a, b]: &[DVec3; 2]| (middle.cmpgt(*a) & middle.cmplt(*b)).all();
                    assert!(!stands.iter().any(within), "{name}: {part} in what stands");
                    let perched = |[a, b]: &[DVec3; 2]| {
                        let top = b.y;
                        let narrow = (b.xz() - a.xz()).min_element() < LEDGE;
                        let [m, a, b] = [middle, *a, *b].map(|p| p.xz());
                        narrow && (lo.y - top).abs() < 0.1 && (m.cmpgt(a) & m.cmplt(b)).all()
                    };
                    assert!(!stands.iter().any(perched), "{name}: {part} on a post");
                }
            }
        }
    }
}

/// Which of a piece's seven points along its length touch each other piece,
/// or have the other piece's points touch it.
#[cfg(test)]
fn touches(pieces: &[Drawn]) -> Vec<Vec<(usize, u32)>> {
    // Tiles lie on a bed this deep over the walls.
    const REACH: f32 = 0.1;
    const ALL: u32 = (1 << 7) - 1;
    let points = |shape: &Shape| match *shape {
        Shape::Block { center, axes } => {
            let long = axes
                .into_iter()
                .max_by(|a, b| a.length().total_cmp(&b.length()));
            [-3., -2., -1., 0., 1., 2., 3.].map(|t| center + long.unwrap() * (t / 3.))
        }
        Shape::Triangle([a, b, c]) => [
            a,
            b,
            c,
            (a + b) * 0.5,
            (b + c) * 0.5,
            (c + a) * 0.5,
            (a + b + c) / 3.,
        ],
    };
    // How far a point is from a piece, in each of the piece's own axes.
    let near = |shape: &Shape, slack: f32, p: Vec3| match *shape {
        Shape::Block { center, axes } => axes.iter().all(|axis| {
            let half = axis.length();
            half == 0. || (p - center).dot(*axis / half).abs() <= half + slack
        }),
        Shape::Triangle([a, b, c]) => {
            let n = (b - a).cross(c - a).normalize_or_zero();
            let inside = [(a, b), (b, c), (c, a)]
                .into_iter()
                .all(|(from, to)| n.cross((to - from).normalize_or_zero()).dot(p - from) >= -slack);
            inside && (p - a).dot(n).abs() <= slack
        }
    };
    // Half the thickness of a piece: its skin is that far from its points.
    let thick = |shape: &Shape| match shape {
        Shape::Block { axes, .. } => {
            let mut sides = axes.map(Vec3::length);
            sides.sort_by(f32::total_cmp);
            sides[1]
        }
        Shape::Triangle(_) => 0.,
    };
    let ends: Vec<_> = (pieces.iter())
        .map(|(s, _)| Model::extent(std::iter::once(*s)).map(|p| p.as_vec3()))
        .collect();
    (pieces.iter().enumerate())
        .map(|(i, (a, _))| {
            let mine = points(a);
            let others = pieces.iter().enumerate().filter(|(j, _)| {
                let ([lo, hi], [low, high]) = (ends[i], ends[*j]);
                i != *j && (lo - REACH).cmple(high).all() && (hi + REACH).cmpge(low).all()
            });
            let met = others.map(|(j, (b, _))| {
                let slack = REACH + thick(a);
                let at = (mine.iter().enumerate())
                    .filter(|(_, p)| near(b, slack, **p))
                    .fold(0, |mask, (k, _)| mask | 1 << k);
                // A small piece resting on a big one touches it all over.
                let theirs = points(b).iter().any(|p| near(a, REACH + thick(b), *p));
                (j, if at == 0 && theirs { ALL } else { at })
            });
            met.filter(|(_, at)| *at != 0).collect()
        })
        .collect()
}

#[cfg(feature = "viewer")]
#[test]
fn nothing_of_a_building_hangs_in_the_air_once_a_part_broke() {
    let kit = crate::kit::kit().unwrap();
    let bodies = (crate::Archetype::ALL.into_iter())
        .flat_map(|a| kit.variants(a, crate::Side::East).unwrap());
    let mut hanging = std::collections::BTreeSet::new();
    for (variant, site) in bodies {
        let whole = Model::build("", &site, 0., 0.);
        let met = touches(&whole.pieces);
        // The other way round: which pieces touch each one.
        let mut meets = vec![Vec::new(); met.len()];
        for (i, others) in met.iter().enumerate() {
            others.iter().for_each(|(j, _)| meets[*j].push(i));
        }
        let founded: Vec<bool> = (whole.pieces.iter())
            .map(|(s, _)| Model::extent(std::iter::once(*s))[0].y < 0.3)
            .collect();
        let named = |i: usize| (whole.spans.iter()).find(|s| s.range.contains(&i));
        // Each run of a part lies on something its kit says it rests on.
        for run in &whole.spans {
            let on = kit.parts.on(run.name);
            let on = |i: usize| named(i).is_some_and(|s| on.iter().any(|p| p == s.name));
            let below = (0..met.len()).any(on);
            let mut touched = run.range.clone().flat_map(|i| &met[i]);
            if below && !touched.any(|(j, _)| on(*j)) {
                let [lo, hi] = Model::extent(whole.pieces[run.range.clone()].iter().map(|p| p.0));
                let (role, variant) = (site.shape(), &variant.name);
                hanging.insert(format!("{role:?} {variant}: {} {lo:.1}..{hi:.1}", run.name));
            }
        }
        // What stands and is held up from the ground, through pieces that
        // each still touch at least half of what they did.
        let held = |broken: &[String]| {
            let stands = |i| named(i).is_none_or(|s| kit.parts.stands(s.name, broken));
            let up: Vec<bool> = (0..met.len()).map(stands).collect();
            let touch = |i: usize, of: &dyn Fn(usize) -> bool| {
                let by = met[i].iter().filter(|(j, _)| of(*j));
                by.fold(0, |mask, (_, at)| mask | at).count_ones()
            };
            let mut held: Vec<bool> = (0..met.len()).map(|i| up[i] && founded[i]).collect();
            let mut next: Vec<usize> = (0..met.len()).filter(|&i| held[i]).collect();
            while let Some(i) = next.pop() {
                for &j in &meets[i] {
                    if up[j] && !held[j] {
                        held[j] = true;
                        next.push(j);
                    }
                }
            }
            let ends = |i: usize| touch(i, &|j| held[j]) * 2 >= touch(i, &|_| true);
            let holds: Vec<bool> = (0..met.len())
                .map(|i| !up[i] || founded[i] || held[i] && ends(i))
                .collect();
            holds
        };
        let before = held(&[]);
        for part in site.standing_parts() {
            let after = held(&[part.to_owned()]);
            for i in 0..met.len() {
                if before[i] && !after[i] {
                    let of = named(i).map_or("unnamed", |s| s.name);
                    let [lo, hi] = Model::extent(std::iter::once(whole.pieces[i].0));
                    hanging.insert(format!(
                        "{:?} {} without {part}: {of} {lo:.1}..{hi:.1}",
                        site.shape(),
                        variant.name
                    ));
                }
            }
        }
    }
    assert!(hanging.is_empty(), "{hanging:#?}");
}
