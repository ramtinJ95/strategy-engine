//! Where a body can stand: the land cut into cells, read from the same
//! streamed samples and the same solids a walk is swept against. The storage
//! owner works a page out when a search first comes near it, wherever the
//! camera is, and keeps it. The land under a page never changes. What stands
//! on it is kept with the very plots it was read from, so an edit, its undo
//! or a tried layout renews that page alone and nothing has to be told.
//!
//! A step to the next cell keeps to the two bodies at its ends, so testing
//! each cell where a body stands in its middle also tests the way between.
use super::{Key, SIDE, Simulation, Store, owner};
use crate::{
    PlacedSite,
    dressing::{Clearance, Damage, Placed},
    geometry::{Cast, Shape},
    regions::storage::Plot,
    spatial::Rect,
    terrain::{Deck, Lattice},
};
use glam::{DVec2, DVec3, IVec2, Vec3Swizzles};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    sync::Arc,
};

/// The side of a cell, in metres. A body half a metre wide or more leaves no
/// ground untested between two of them.
pub(super) const CELL: f64 = 0.5;
/// Cells along a region.
pub(super) const ROW: usize = (SIDE as f64 / CELL) as usize;
/// Pages kept before the oldest work is dropped, at a few KiB each.
const PAGES: usize = 512;
/// The land ends this far inside its edge, where nothing beyond is known.
const RIM: f64 = 1.;

/// Who asks: how wide and high they are, and how far their middle is above
/// the ground they stand on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Body {
    pub size: DVec3,
    pub lift: f64,
}

/// Cells by the region they are in, stored as a compact 96×96 bitset.
const WORDS: usize = (ROW * ROW).div_ceil(64);
const _: () = assert!(ROW * ROW == WORDS * 64);
type Stamp = BTreeMap<Key, Box<[u64; WORDS]>>;

/// What stands on a page, with all it was read from.
struct Works {
    plots: Vec<(String, Plot)>,
    /// Only for a page that sets something out beside a building or street.
    yard: Option<Arc<(Clearance<'static>, Damage)>>,
    built: Stamp,
    /// What each building takes up, the room between its walls too.
    floors: Vec<Rect>,
}

struct Tract {
    /// Steepest rise under a body in each cell, in hundredths.
    steep: Box<[u8]>,
    wet: Stamp,
    works: Works,
}

/// Every page worked out so far, for one body and one save.
pub(super) struct Tracts {
    body: Body,
    revision: i64,
    pages: BTreeMap<Key, Tract>,
}

/// The cell a place is in, counted from the corner of the land.
pub(super) fn cell(side: i32, p: DVec2) -> IVec2 {
    ((p + f64::from(side / 2)) / CELL).floor().as_ivec2()
}

pub(super) fn middle(side: i32, c: IVec2) -> DVec2 {
    (c.as_dvec2() + 0.5) * CELL - f64::from(side / 2)
}

/// The four cells whose middles are round a place.
pub(super) fn between(side: i32, p: DVec2) -> [IVec2; 4] {
    let c = cell(side, p - CELL * 0.5);
    [[0, 0], [1, 0], [0, 1], [1, 1]].map(|d| c + IVec2::from(d))
}

/// A cell's region, and its place in it.
pub(super) fn place(c: IVec2) -> (Key, usize) {
    let row = ROW as i32;
    let (key, at) = (
        c.div_euclid(IVec2::splat(row)),
        c.rem_euclid(IVec2::splat(row)),
    );
    (key.to_array(), at.y as usize * ROW + at.x as usize)
}

/// Every cell in whose middle a body reaching `reach` to each side may meet
/// what lies between these corners.
fn cells(side: i32, lo: DVec2, hi: DVec2, reach: f64) -> impl Iterator<Item = IVec2> {
    let n = side / SIDE * ROW as i32;
    let first = cell(side, lo - reach).max(IVec2::ZERO);
    let last = cell(side, hi + reach).min(IVec2::splat(n - 1));
    (first.y..=last.y).flat_map(move |z| (first.x..=last.x).map(move |x| IVec2::new(x, z)))
}

fn corners(shape: Shape) -> [DVec3; 2] {
    match shape {
        Shape::Block { center, axes } => {
            let r = axes[0].abs() + axes[1].abs() + axes[2].abs();
            [(center - r).as_dvec3(), (center + r).as_dvec3()]
        }
        Shape::Triangle([a, b, c]) => [a.min(b).min(c).as_dvec3(), a.max(b).max(c).as_dvec3()],
    }
}

fn note(stamp: &mut Stamp, c: IVec2) {
    let (key, at) = place(c);
    let bits = stamp.entry(key).or_insert_with(|| Box::new([0u64; WORDS]));
    bits[at >> 6] |= 1u64 << (at & 63);
}

fn holds(stamp: &Stamp, c: IVec2) -> bool {
    let (key, at) = place(c);
    stamp
        .get(&key)
        .is_some_and(|bits| (bits[at >> 6] & (1u64 << (at & 63))) != 0)
}

/// The land of one page under a body.
fn land(side: i32, key: Key, grid: &Lattice, body: Body) -> (Box<[u8]>, Stamp) {
    let mut wet = Stamp::new();
    for face in grid.wet_faces() {
        let face = face.map(|p| p.with_y(0.));
        let [lo, hi] = corners(Shape::Triangle(face));
        for c in cells(side, lo.xz(), hi.xz(), body.size.x * 0.5) {
            if holds(&wet, c) {
                continue;
            }
            let at = middle(side, c);
            let at = DVec3::new(at.x, 0., at.y);
            let stands = Cast::segment(at, at, body.size);
            if stands.contact(Shape::Triangle(face)).is_some() {
                note(&mut wet, c);
            }
        }
    }
    // A body half way to the next cell leans on the ground beyond its own.
    let reach = body.size.x * 0.5 + CELL * 0.5;
    let first = IVec2::from(key) * ROW as i32;
    let steep = (0..ROW * ROW).map(|i| {
        let c = first + IVec2::new((i % ROW) as i32, (i / ROW) as i32);
        let at = middle(side, c);
        (grid.steepest(at - reach, at + reach) * 100.)
            .ceil()
            .min(255.) as u8
    });
    (steep.collect(), wet)
}

/// Mark every cell in whose middle a body would meet one of these.
fn build<'s>(
    side: i32,
    body: Body,
    sites: impl Iterator<Item = &'s PlacedSite>,
    mut height: impl FnMut(DVec2) -> Result<f64, String>,
) -> Result<Stamp, String> {
    let mut built = Stamp::new();
    let mut heights = BTreeMap::new();
    for site in sites {
        // A box meets a building square to its plot. Moving along the cells
        // it goes aslant to itself then, and needs that much more room.
        let turn = site.frame().turn(DVec2::X).abs();
        let slant = turn.min_element() * CELL * 0.5;
        let mut size = body.size;
        size.x += 2. * slant + 1e-3;
        size.z += 2. * slant + 1e-3;
        let reach = size.xz().length() * 0.5;
        for (_, pieces) in site.model.parts() {
            for (shape, _) in pieces {
                let [lo, hi] = corners(shape);
                for c in cells(side, lo.xz(), hi.xz(), reach) {
                    let at = middle(side, c);
                    let key = c.to_array();
                    let (low, high) = match heights.get(&key) {
                        Some(&known) => known,
                        None => {
                            let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
                            let r = CELL * 0.5;
                            for d in [[0., 0.], [r, r], [r, -r], [-r, r], [-r, -r]] {
                                let y = height(at + DVec2::from(d))?;
                                (low, high) = (low.min(y), high.max(y));
                            }
                            heights.insert(key, (low, high));
                            (low, high)
                        }
                    };
                    let mut size = size;
                    size.y += high - low;
                    let y = (low + high) * 0.5 + body.lift;
                    if lo.y > y + size.y * 0.5 || hi.y < y - size.y * 0.5 || holds(&built, c) {
                        continue;
                    }
                    let at = DVec3::new(at.x, y, at.y);
                    let stands = Cast::segment(at, at, size).square_to(site);
                    if stands.contact(shape).is_some() {
                        note(&mut built, c);
                    }
                }
            }
        }
    }
    Ok(built)
}

impl Tracts {
    pub fn new(body: Body, revision: i64) -> Self {
        Self {
            body,
            revision,
            pages: BTreeMap::new(),
        }
    }

    pub fn of(&self, body: Body) -> bool {
        self.body == body
    }

    /// Whether this is still about the same save, with room for more.
    pub fn serve(&self, revision: i64) -> bool {
        self.revision == revision && self.pages.len() < PAGES
    }
}

/// What one search reads: a layout's works over the land.
pub(super) struct Survey<'a> {
    store: &'a Store,
    side: i32,
    decks: &'a [Deck],
    slope: u8,
    /// Every page that sets props out, and what all of them follow from.
    yards: std::collections::BTreeSet<Key>,
    yard: Arc<(Clearance<'static>, Damage)>,
    /// Pages known to hold what stands there now.
    checked: std::collections::BTreeSet<Key>,
    /// Which cells of a region are free, worked out once a search. By its
    /// place in the land.
    free: Vec<Option<Box<[bool]>>>,
    /// Who stands on it, for the question now asked.
    others: Vec<(DVec2, f64)>,
    /// The ground of planned work, shut to all.
    pub works: Vec<Rect>,
    /// Reusable line-cut buffer for `sees`.
    cuts: Vec<f64>,
}

impl<'a> Survey<'a> {
    pub fn new(
        store: &'a Store,
        side: i32,
        decks: &'a [Deck],
        slope: f64,
        yards: std::collections::BTreeSet<Key>,
        yard: (Clearance<'static>, Damage),
    ) -> Self {
        Self {
            store,
            side,
            decks,
            slope: (slope * 100.).floor().clamp(0., 255.) as u8,
            yards,
            yard: Arc::new(yard),
            checked: Default::default(),
            free: Vec::new(),
            others: Vec::new(),
            works: Vec::new(),
            cuts: Vec::new(),
        }
    }

    /// Keep clear of those who stand in these places. Whoever is by someone
    /// already as they set out from here just comes no nearer.
    pub fn pass(&mut self, others: &[DVec2], from: DVec2) {
        let far = |p: DVec2| (p - from).abs().max_element();
        let room = |&p: &DVec2| (p, far(p).min(crate::traffic::walk::PAST));
        self.others = others.iter().map(room).collect();
    }

    fn clear(&self, c: IVec2) -> bool {
        let at = middle(self.side, c);
        (self.others.iter()).all(|&(p, room)| (p - at).abs().max_element() >= room)
            && !self.works.iter().any(|w| w.contains(at))
    }

    fn inside(&self, key: Key) -> bool {
        let n = self.side / SIDE;
        key.iter().all(|k| (0..n).contains(k))
    }

    /// Bring one page up to what stands there now.
    fn check(&mut self, sim: &mut Simulation, key: Key) -> Result<(), String> {
        if !self.inside(key) || !self.checked.insert(key) {
            return Ok(());
        }
        let plots = self.store.plots_of(key);
        let yard = self.yards.contains(&key).then(|| self.yard.clone());
        let tracts = sim.tracts.last_mut().expect("a survey's tracts");
        let (body, revision) = (tracts.body, tracts.revision);
        if let Some(tract) = tracts.pages.get(&key)
            && tract.works.plots == plots
            && match (&tract.works.yard, &yard) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                _ => false,
            }
        {
            return Ok(());
        }
        let known = tracts.pages.remove(&key);
        let (side, store) = (self.side, self.store);
        let page = sim.page(store, key, revision).map_err(|e| e.to_string())?;
        let (steep, wet) = match known {
            Some(tract) => (tract.steep, tract.wet),
            None => land(side, key, &page.grid, body),
        };
        let props: Vec<Placed> = match &yard {
            Some(yard) => {
                let sites = page.sites.iter().map(|(id, site)| (id, site));
                crate::dressing::region_props(sites, &page.grid, &yard.0, &yard.1)
            }
            None => Vec::new(),
        };
        // An eave or a crown may hang over land this page does not hold.
        let mut beyond: BTreeMap<Key, Lattice> = BTreeMap::new();
        let half = f64::from(side / 2);
        let height = |p: DVec2| -> Result<f64, String> {
            let p = p.clamp(DVec2::splat(-half + 1e-6), DVec2::splat(half - 1e-6));
            let at = owner(side, p);
            if at == key {
                return Ok(page.grid.map_height(side, p));
            }
            if let Entry::Vacant(empty) = beyond.entry(at) {
                empty.insert(store.grid(at).map_err(|e| e.to_string())?);
            }
            Ok(beyond[&at].map_height(side, p))
        };
        let sites = (page.sites.iter().map(|(_, site)| site)).chain(props.iter().map(|(_, p)| p));
        let built = build(side, body, sites, height)?;
        let homes = page.sites.iter().filter(|(_, site)| site.door.is_some());
        let works = Works {
            floors: homes.map(|(_, site)| site.padded(0.)).collect(),
            plots,
            yard,
            built,
        };
        let tracts = sim.tracts.last_mut().expect("a survey's tracts");
        tracts.pages.insert(key, Tract { steep, wet, works });
        Ok(())
    }

    fn region(&mut self, sim: &mut Simulation, key: Key) -> Result<Box<[bool]>, String> {
        let near = || (-1..=1).flat_map(|z| (-1..=1).map(move |x| [key[0] + x, key[1] + z]));
        for page in near() {
            self.check(sim, page)?;
        }
        let tracts = sim.tracts.last().expect("a survey's tracts");
        let own = &tracts.pages[&key];
        let mut free: Box<[bool]> = own.steep.iter().map(|&s| s <= self.slope).collect();
        for tract in near().filter_map(|page| tracts.pages.get(&page)) {
            for stamp in [&tract.wet, &tract.works.built] {
                if let Some(bits) = stamp.get(&key) {
                    for (w, &word) in bits.iter().enumerate() {
                        let mut mask = word;
                        while mask != 0 {
                            let bit = mask.trailing_zeros() as usize;
                            free[(w << 6) | bit] = false;
                            mask &= mask - 1;
                        }
                    }
                }
            }
        }
        let first = IVec2::from(key) * ROW as i32;
        let (half, reach) = (f64::from(self.side / 2), tracts.body.size.x * 0.5);
        let pad = reach + CELL;
        let reg_min = super::start(self.side, key);
        let reg_max = reg_min + DVec2::splat(f64::from(SIDE));
        let decks: Vec<&Deck> = self
            .decks
            .iter()
            .filter(|d| {
                let margin = d.half + 2. * pad;
                let dmin = d.a.min(d.b) - margin;
                let dmax = d.a.max(d.b) + margin;
                dmax.cmpge(reg_min).all() && dmin.cmple(reg_max).all()
            })
            .collect();
        let n = self.side / SIDE;
        let edge = key[0] == 0 || key[0] == n - 1 || key[1] == 0 || key[1] == n - 1;
        if edge || !decks.is_empty() {
            let rim = half - RIM;
            for (i, free) in free.iter_mut().enumerate() {
                if !*free {
                    continue;
                }
                let at = middle(
                    self.side,
                    first + IVec2::new((i % ROW) as i32, (i / ROW) as i32),
                );
                // A deck is come onto by its own road, not over its side.
                if (edge && at.abs().max_element() > rim) || decks.iter().any(|d| d.under(at, pad))
                {
                    *free = false;
                }
            }
        }
        Ok(free)
    }

    /// Whether a body can stand in the middle of this cell.
    pub fn free(&mut self, sim: &mut Simulation, c: IVec2) -> Result<bool, String> {
        let (key, at) = place(c);
        if !self.inside(key) {
            return Ok(false);
        }
        // A search asks this of nine cells for each it looks at.
        let page = (key[1] * (self.side / SIDE) + key[0]) as usize;
        if self.free.get(page).is_none_or(Option::is_none) {
            let free = self.region(sim, key)?;
            if self.free.len() <= page {
                self.free.resize_with(page + 1, || None);
            }
            self.free[page] = Some(free);
        }
        let free = self.free[page].as_ref().expect("worked out")[at];
        Ok(free && self.clear(c))
    }

    /// Whether a building stands over this place. Between its walls there may
    /// be room for a body, but no way leads out.
    pub fn within_walls(&mut self, sim: &mut Simulation, p: DVec2) -> Result<bool, String> {
        let [x, z] = owner(self.side, p);
        for key in (-1..=1).flat_map(|dz| (-1..=1).map(move |dx| [x + dx, z + dz])) {
            self.check(sim, key)?;
            let tract = sim.tracts.last().and_then(|t| t.pages.get(&key));
            if tract.is_some_and(|t| t.works.floors.iter().any(|floor| floor.contains(p))) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The cells someone who is here can set out to. Whoever walks close by
    /// a wall has room on the one side only.
    pub fn leaves(&mut self, sim: &mut Simulation, p: DVec2) -> Result<Vec<IVec2>, String> {
        let others = std::mem::take(&mut self.others);
        let four = between(self.side, p);
        let sees = four.map(|c| self.sees(sim, p, middle(self.side, c)));
        self.others = others;
        let mut cells = Vec::new();
        for (c, sees) in four.into_iter().zip(sees) {
            if sees? && self.clear(c) {
                cells.push(c);
            }
        }
        Ok(cells)
    }

    /// The four cells round a place, if a body fits anywhere between them.
    pub fn round(&mut self, sim: &mut Simulation, p: DVec2) -> Result<Option<[IVec2; 4]>, String> {
        let round = between(self.side, p);
        for c in round {
            if !self.free(sim, c)? {
                return Ok(None);
            }
        }
        Ok(Some(round))
    }

    /// Whether the way to a place can end there from this cell beside it. Those
    /// who stand by it are in the way only if they are too near to that walk,
    /// as they are told when they look for a place to stand.
    pub fn comes(&mut self, sim: &mut Simulation, c: IVec2, p: DVec2) -> Result<bool, String> {
        let leg = [middle(self.side, c), p];
        let others = std::mem::take(&mut self.others);
        let fits = self.round(sim, p);
        self.others = others;
        let meets = |&(q, room): &(DVec2, f64)| crate::traffic::walk::passes(leg, q, room);
        Ok(fits?.is_some() && !self.others.iter().any(meets))
    }

    /// Whether a body can go straight from one place to another.
    pub fn sees(&mut self, sim: &mut Simulation, a: DVec2, b: DVec2) -> Result<bool, String> {
        // Where the middles of the cells are whole numbers.
        let grid = |p: DVec2| (p + f64::from(self.side / 2)) / CELL - 0.5;
        let (a, b) = (grid(a), grid(b));
        let line = b - a;
        let mut cuts = std::mem::take(&mut self.cuts);
        cuts.clear();
        cuts.extend_from_slice(&[0., 1.]);
        for axis in 0..2 {
            if line[axis].abs() < 1e-9 {
                continue;
            }
            let (lo, hi) = (a[axis].min(b[axis]).ceil(), a[axis].max(b[axis]).floor());
            let mut at = lo;
            while at <= hi {
                cuts.push(((at - a[axis]) / line[axis]).clamp(0., 1.));
                at += 1.;
            }
        }
        cuts.sort_by(f64::total_cmp);
        let result = (|| -> Result<bool, String> {
            for t in cuts.windows(2) {
                if t[1] - t[0] < 1e-12 {
                    continue;
                }
                let p = a + line * ((t[0] + t[1]) * 0.5);
                // Along a row of middles only that row counts.
                let near = p.round();
                let on = (p - near).abs().cmplt(DVec2::splat(1e-7));
                let span = |axis: usize| {
                    let first = if on.test(axis) {
                        near[axis]
                    } else {
                        p[axis].floor()
                    } as i32;
                    first..=first + i32::from(!on.test(axis))
                };
                for z in span(1) {
                    for x in span(0) {
                        if !self.free(sim, IVec2::new(x, z))? {
                            return Ok(false);
                        }
                    }
                }
            }
            Ok(true)
        })();
        self.cuts = cuts;
        result
    }

    /// Why nobody can stand here, as far as the land itself tells.
    pub fn land_bars(&mut self, sim: &mut Simulation, p: DVec2) -> Result<Option<Bar>, String> {
        let mut bar = None;
        for c in between(self.side, p) {
            if self.free(sim, c)? {
                continue;
            }
            let (key, at) = place(c);
            let tracts = sim.tracts.last().expect("a survey's tracts");
            let off = middle(self.side, c).abs().max_element() > f64::from(self.side / 2) - RIM;
            if off || !self.inside(key) {
                return Ok(Some(Bar::Edge));
            }
            if tracts.pages.values().any(|t| holds(&t.wet, c)) {
                return Ok(Some(Bar::Water));
            }
            if tracts.pages[&key].steep[at] > self.slope {
                bar = Some(Bar::Steep);
            } else {
                bar = bar.or(Some(Bar::Built));
            }
        }
        Ok(bar)
    }
}

/// What keeps a body off a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bar {
    Edge,
    Water,
    Steep,
    Built,
}
