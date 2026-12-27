//! What someone sees through the world that stands. A [`Tile`] holds all
//! that stands on one region's ground, as the solids that collision reads.
//! It follows from the saved layout alone, never from what a camera drew.
//! Every ray is worked out in f64 with + - * / and a square root.
use crate::{
    Part, PlacedSite,
    environment::Seeing,
    geometry::{Cast, Shape, Veil, in_units, socket},
    kit::parts::{Light, parts},
    spatial::Bounds,
    terrain::{Deck, Lattice},
};
use glam::{DVec2, DVec3, IVec2, Vec3Swizzles};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

/// Numbers a game tunes. All are placeholders.
pub(crate) mod tune {
    /// Metres at which a person is too small to make out in clear daylight.
    /// The next slice gives each kind of actor its own.
    pub const REACH: f64 = 120.;
    /// The optical depth that alone hides a person in daylight.
    pub const DEPTH: f64 = 3.;
    /// Light at which an eye is at its best: a grey day.
    pub const DAYLIGHT: f64 = 0.5;
    /// Eye level over the feet, and the level of what is looked for.
    pub const EYE: f64 = 1.6;
    pub const BODY: f64 = 1.5;
    /// How far a lookout leans out over the edge of a tower's top, between
    /// its merlons.
    pub const LEAN: f64 = 0.1;
    /// A lantern's own frame and bracket cast no shadow this near its flame.
    pub const SOCKET: f64 = 0.4;
    /// A gap narrower than this, such as between two stakes, shows nothing.
    pub const SLIT: f64 = 0.1;
}

/// How wide a line of sight is.
const WIDTH: DVec3 = DVec3::new(tune::SLIT, 0., tune::SLIT);

/// Where a line of sight may touch what lies within these bounds.
fn near([lo, hi]: [DVec3; 2]) -> [DVec3; 2] {
    [lo - WIDTH * 0.5, hi + WIDTH * 0.5]
}

/// Cells to a side of a tile, each a metre square.
pub(crate) const SIDE: usize = crate::basis::REGION_SIDE as usize;

struct Solid {
    shape: Shape,
    y: [f64; 2],
    owner: u16,
    part: Part,
}

/// Something sight only thins in, as one closed body.
struct Clump {
    shapes: Box<[Shape]>,
    bounds: [DVec3; 2],
    owner: u16,
    /// Optical depth of a metre of it.
    per_metre: f64,
}

struct Lamp {
    at: DVec3,
    lead: f32,
    out: Option<DVec3>,
    light: &'static Light,
}

/// Whatever stands on a tile, by its id, and the plan it covers.
struct Owner {
    id: Arc<str>,
    plan: Bounds,
}

pub(crate) struct Tile {
    start: IVec2,
    /// The ground at the corners of the cells, row by row.
    land: Vec<f32>,
    /// What feet stand on in the middle of each cell: ground, a deck, or the
    /// surface of water.
    floor: Vec<f32>,
    /// Nothing in a cell reaches higher.
    top: Vec<f32>,
    /// Which `items` lie in each cell: solids first, then clumps.
    spans: Vec<u32>,
    items: Vec<u32>,
    solids: Vec<Solid>,
    clumps: Vec<Clump>,
    lamps: Vec<Lamp>,
    owners: Vec<Owner>,
}

fn extent(shape: &Shape) -> [DVec3; 2] {
    crate::geometry::Model::extent(std::iter::once(*shape))
}

pub(crate) struct Builder {
    tile: Tile,
}

impl Builder {
    pub fn new(start: DVec2, grid: &Lattice) -> Self {
        let start = start.as_ivec2();
        let at = |x: usize, z: usize| {
            let (land, water) = grid.sample((start + IVec2::new(x as i32, z as i32)).as_dvec2());
            [land, land + water.map_or(0., |w| w.depth.max(0.))]
        };
        let mut land = Vec::with_capacity((SIDE + 1) * (SIDE + 1));
        for z in 0..=SIDE {
            land.extend((0..=SIDE).map(|x| at(x, z)[0]));
        }
        let cells = || (0..SIDE).flat_map(|z| (0..SIDE).map(move |x| (x, z)));
        // The facets of a cell meet on the line between these two corners.
        let floor = cells().map(|(x, z)| (at(x, z)[1] + at(x + 1, z + 1)[1]) * 0.5);
        Self {
            tile: Tile {
                start,
                land,
                floor: floor.collect(),
                top: Vec::new(),
                spans: Vec::new(),
                items: Vec::new(),
                solids: Vec::new(),
                clumps: Vec::new(),
                lamps: Vec::new(),
                owners: Vec::new(),
            },
        }
    }

    fn owner(&mut self, id: &str, [lo, hi]: [DVec3; 2]) -> u16 {
        self.tile.owners.push(Owner {
            id: id.into(),
            plan: Bounds {
                min: lo.xz(),
                max: hi.xz(),
            },
        });
        (self.tile.owners.len() - 1) as u16
    }

    fn on_tile(&self, [lo, hi]: [DVec3; 2]) -> bool {
        let start = self.tile.start.as_dvec2();
        let end = start + SIDE as f64;
        lo.xz().cmplt(end).all() && hi.xz().cmpge(start).all()
    }

    fn solid(&mut self, shape: Shape, owner: u16, part: Part) {
        let [lo, hi] = extent(&shape);
        if self.on_tile(near([lo, hi])) {
            self.tile.solids.push(Solid {
                shape,
                y: [lo.y, hi.y],
                owner,
                part,
            });
        }
    }

    fn clump(&mut self, shapes: Vec<Shape>, owner: u16, per_metre: f64) {
        let none = [DVec3::INFINITY, DVec3::NEG_INFINITY];
        let bounds = shapes.iter().map(extent);
        let bounds = bounds.fold(none, |[lo, hi], [a, b]| [lo.min(a), hi.max(b)]);
        if per_metre > 0. && self.on_tile(bounds) {
            self.tile.clumps.push(Clump {
                shapes: shapes.into(),
                bounds,
                owner,
                per_metre,
            });
        }
    }

    /// A site or a prop as it stands now, with what fell of it.
    pub fn site(&mut self, id: &str, site: &PlacedSite) {
        let model = &site.model;
        for p in &model.placements {
            let lit = |l: &&Light| l.of.as_deref().is_none_or(|of| site.holds(of));
            for light in parts().lights(p.part).iter().filter(lit) {
                let (at, lead) = socket((p.center, p.units, p.half), light.corner());
                let out = light.out.map(|o| in_units(p.units, o.into()).as_dvec3());
                let at = at.as_dvec3();
                if self.on_tile([at, at]) {
                    self.tile.lamps.push(Lamp {
                        at,
                        lead,
                        out,
                        light,
                    });
                }
            }
        }
        if !self.on_tile(model.bounds) {
            return;
        }
        let owner = self.owner(id, model.bounds);
        for (part, veil, shapes) in model.bodies() {
            match veil {
                Veil::Solid => {
                    for shape in shapes {
                        self.solid(shape, owner, part);
                    }
                }
                Veil::Thin(per_metre) => self.clump(shapes, owner, per_metre),
            }
        }
    }

    pub fn deck(&mut self, deck: &Deck, solids: Vec<Shape>) {
        let none = [DVec3::INFINITY, DVec3::NEG_INFINITY];
        let bounds = solids.iter().map(extent);
        let bounds = bounds.fold(none, |[lo, hi], [a, b]| [lo.min(a), hi.max(b)]);
        if !self.on_tile(bounds) {
            return;
        }
        let owner = self.owner("$deck", bounds);
        for shape in solids {
            self.solid(shape, owner, Part::Span);
        }
        let start = self.tile.start.as_dvec2();
        for (i, floor) in self.tile.floor.iter_mut().enumerate() {
            let p = start + DVec2::new((i % SIDE) as f64, (i / SIDE) as f64) + 0.5;
            if let Some(s) = deck.station(p) {
                *floor = deck.top(s) as f32;
            }
        }
    }

    pub fn build(self) -> Tile {
        let mut tile = self.tile;
        let start = tile.start.as_dvec2();
        let row = SIDE + 1;
        tile.top = (0..SIDE * SIDE)
            .map(|i| {
                let a = i / SIDE * row + i % SIDE;
                let around = [a, a + 1, a + row, a + row + 1].map(|i| tile.land[i]);
                around.into_iter().fold(f32::MIN, f32::max)
            })
            .collect();
        let cells = |[lo, hi]: [DVec3; 2]| {
            let last = (SIDE - 1) as f64;
            let [a, b] = [lo, hi].map(|p| (p.xz() - start).floor());
            let [a, b] = [a, b].map(|p| p.clamp(DVec2::ZERO, DVec2::splat(last)).as_uvec2());
            (a.y..=b.y).flat_map(move |z| (a.x..=b.x).map(move |x| z as usize * SIDE + x as usize))
        };
        let solids = tile.solids.iter().map(|s| near(extent(&s.shape)));
        let all: Vec<_> = solids.chain(tile.clumps.iter().map(|c| c.bounds)).collect();
        let mut spans = vec![0_u32; SIDE * SIDE + 1];
        for &bounds in &all {
            for cell in cells(bounds) {
                spans[cell + 1] += 1;
                // Rounded up, as the shape itself was f32 to begin with.
                tile.top[cell] = tile.top[cell].max(bounds[1].y as f32 + 1e-3);
            }
        }
        for i in 0..SIDE * SIDE {
            spans[i + 1] += spans[i];
        }
        let mut next = spans.clone();
        let mut items = vec![0; spans[SIDE * SIDE] as usize];
        for (i, &bounds) in all.iter().enumerate() {
            for cell in cells(bounds) {
                items[next[cell] as usize] = i as u32;
                next[cell] += 1;
            }
        }
        (tile.spans, tile.items) = (spans, items);
        tile
    }
}

impl Tile {
    fn items(&self, cell: usize) -> &[u32] {
        &self.items[self.spans[cell] as usize..self.spans[cell + 1] as usize]
    }

    /// The ground of a cell at `p`, on the renderer's facets.
    fn land(&self, cell: usize, p: DVec2) -> f64 {
        let a = cell / SIDE * (SIDE + 1) + cell % SIDE;
        let corner = self.start.as_dvec2() + DVec2::new((cell % SIDE) as f64, (cell / SIDE) as f64);
        let uv = p - corner;
        let (u, v, side) = if uv.x >= uv.y {
            (uv.x, uv.y, 1)
        } else {
            (uv.y, uv.x, SIDE + 1)
        };
        let [a, b, c] = [a, a + side, a + SIDE + 2].map(|i| f64::from(self.land[i]));
        a * (1. - u) + b * (u - v) + c * v
    }
}

/// What stood in the way, and how far along the ray.
#[derive(Clone, Copy)]
struct Met<'t> {
    time: f64,
    owner: &'t Owner,
    part: Part,
}

/// What lies along one ray.
struct Ray<'t> {
    met: Option<Met<'t>>,
    /// The ground stands in the way, unless something did before it.
    buried: Option<f64>,
    /// Optical depth of what sight thins in, and the thickest of it.
    veil: f64,
    behind: Option<(f64, &'t Owner)>,
    /// It ran over ground that no tile holds.
    unknown: bool,
}

/// How one point looks from an eye.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Look {
    Seen,
    /// Something stands in the way: the ground, a part or a crown.
    Hidden,
    /// It would be seen in daylight.
    Dark,
    /// Too far for an eye in this air at any hour.
    Far,
    /// No ground is held there, or on the way.
    Unknown,
}

/// The thing that hides a point.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Blocker {
    pub id: String,
    pub part: Part,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Sighting {
    pub look: Look,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind: Option<Blocker>,
    pub distance: f64,
}

/// Where someone looks from.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Post {
    /// On the ground, or on the deck over it.
    Afoot([f64; 2]),
    /// On top of a site: they step to the side they look out of.
    Atop {
        id: String,
        center: [f64; 2],
        half: [f64; 2],
    },
}

/// An eye at its height, and how far it may step to look out.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Eye {
    pub at: DVec3,
    pub step: DVec2,
}

impl Eye {
    fn toward(&self, p: DVec2) -> DVec3 {
        let c = self.at.xz();
        let q = p.clamp(c - self.step, c + self.step);
        DVec3::new(q.x, self.at.y, q.y)
    }
}

/// The tiles of a layout, as far as they are held.
#[derive(Clone)]
pub(crate) struct Stands {
    half: i32,
    across: usize,
    tiles: Vec<Option<Arc<Tile>>>,
}

impl Stands {
    pub fn new(side: i32) -> Self {
        let across = side as usize / SIDE;
        Self {
            half: side / 2,
            across,
            tiles: vec![None; across * across],
        }
    }

    pub fn hold(&mut self, [x, z]: [i32; 2], tile: Arc<Tile>) {
        self.tiles[z as usize * self.across + x as usize] = Some(tile);
    }

    /// The regions within an eye's reach of `at` that are not held yet.
    pub fn missing(&self, at: DVec2, step: DVec2) -> Vec<[i32; 2]> {
        let reach = DVec2::splat(tune::REACH) + step;
        let key = |p: DVec2| {
            let k = (p.floor().as_ivec2() + self.half) / SIDE as i32;
            k.clamp(IVec2::ZERO, IVec2::splat(self.across as i32 - 1))
        };
        let [a, b] = [key(at - reach), key(at + reach)];
        (a.y..=b.y)
            .flat_map(|z| (a.x..=b.x).map(move |x| [x, z]))
            .filter(|&[x, z]| self.tiles[z as usize * self.across + x as usize].is_none())
            .collect()
    }

    fn cell(&self, cell: IVec2) -> Option<(&Tile, usize)> {
        let p = cell + self.half;
        let side = (self.across * SIDE) as i32;
        if p.min_element() < 0 || p.max_element() >= side {
            return None;
        }
        let p = p.as_uvec2();
        let [x, z] = [p.x as usize, p.y as usize];
        let tile = self.tiles[z / SIDE * self.across + x / SIDE].as_deref()?;
        Some((tile, z % SIDE * SIDE + x % SIDE))
    }

    /// Where the feet of someone at `p` are.
    pub fn floor(&self, p: DVec2) -> Option<f64> {
        let (tile, cell) = self.cell(p.floor().as_ivec2())?;
        let floor = f64::from(tile.floor[cell]);
        let middle = tile.land(cell, p.floor() + 0.5);
        // On bare ground the slope inside the cell counts too.
        Some(if (floor - middle).abs() < 1e-3 {
            tile.land(cell, p)
        } else {
            floor
        })
    }

    pub fn eye(&self, post: &Post) -> Option<Eye> {
        let (at, floor, step) = match post {
            Post::Afoot(at) => {
                let at = DVec2::from(*at);
                (at, self.floor(at)?, DVec2::ZERO)
            }
            Post::Atop { id, center, half } => {
                let at = DVec2::from(*center);
                let (tile, cell) = self.cell(at.floor().as_ivec2())?;
                // They stand on the highest thing left of it under a roof.
                let sky = f64::from(tile.top[cell]) + 1.;
                let down = DVec3::new(at.x, sky, at.y);
                let ground = self.floor(at)?;
                let drop = Cast::segment(down, down.with_y(ground), DVec3::ZERO);
                let walk = (tile.items(cell).iter())
                    .filter_map(|&i| tile.solids.get(i as usize))
                    .filter(|s| s.part != Part::Roof)
                    .filter(|s| *tile.owners[usize::from(s.owner)].id == **id)
                    .filter_map(|s| drop.contact(s.shape))
                    .fold(1., f64::min);
                let step = DVec2::from(*half) + tune::LEAN;
                (at, sky + (ground - sky) * walk, step)
            }
        };
        Some(Eye {
            at: DVec3::new(at.x, floor + tune::EYE, at.y),
            step,
        })
    }

    /// Walk a ray cell by cell and stop at the first solid it meets.
    fn ray(&self, from: DVec3, to: DVec3) -> Ray<'_> {
        let cast = Cast::segment(from, to, WIDTH);
        let d = cast.delta;
        let mut out = Ray {
            met: None,
            buried: None,
            veil: 0.,
            behind: None,
            unknown: false,
        };
        let mut cell = from.xz().floor().as_ivec2();
        let last = to.xz().floor().as_ivec2();
        let step = IVec2::new(if d.x < 0. { -1 } else { 1 }, if d.z < 0. { -1 } else { 1 });
        let line = |cell: i32, step: i32, from: f64, d: f64| {
            if d == 0. {
                f64::INFINITY
            } else {
                (f64::from(cell + i32::from(step > 0)) - from) / d
            }
        };
        let mut enter = 0.;
        loop {
            let next = DVec2::new(
                line(cell.x, step.x, from.x, d.x),
                line(cell.y, step.y, from.z, d.z),
            );
            let leave = if cell == last {
                1.
            } else {
                next.min_element().clamp(enter, 1.)
            };
            let Some((tile, i)) = self.cell(cell) else {
                out.unknown = true;
                return out;
            };
            let [y0, y1] = [enter, leave].map(|t| from.y + d.y * t);
            if y0.min(y1) <= f64::from(tile.top[i]) {
                self.meet(tile, i, cast, [enter, leave], &mut out);
                // Something may reach into this cell and be met beyond it,
                // behind another thing.
                if out.buried.is_some() || out.met.is_some_and(|m| m.time <= leave) {
                    return out;
                }
            }
            if leave >= 1. {
                return out;
            }
            enter = leave;
            if next.x <= next.y {
                cell.x += step.x;
            } else {
                cell.y += step.y;
            }
        }
    }

    fn meet<'t>(
        &self,
        tile: &'t Tile,
        cell: usize,
        cast: Cast,
        [enter, leave]: [f64; 2],
        out: &mut Ray<'t>,
    ) {
        let at = |t: f64| cast.start + cast.delta * t;
        let [a, b] = [enter, leave].map(at);
        let [low, high] = [a.y.min(b.y), a.y.max(b.y)];
        for &i in tile.items(cell) {
            let i = i as usize;
            if let Some(solid) = tile.solids.get(i) {
                let [lo, hi] = solid.y;
                if low > hi + 1e-6 || high < lo - 1e-6 {
                    continue;
                }
                if let Some(time) = cast.contact(solid.shape)
                    && out.met.is_none_or(|m| time < m.time)
                {
                    out.met = Some(Met {
                        time,
                        owner: &tile.owners[usize::from(solid.owner)],
                        part: solid.part,
                    });
                }
                continue;
            }
            let clump = &tile.clumps[i - tile.solids.len()];
            let [lo, hi] = clump.bounds;
            if low > hi.y || high < lo.y || cast.entry(clump.bounds).is_none() {
                continue;
            }
            // Its share in this cell alone, so that a crown over many cells
            // counts once.
            if let Some([p, q]) = cast.through(&clump.shapes) {
                let share = (q.min(leave) - p.max(enter)).max(0.);
                let depth = share * cast.delta.length() * clump.per_metre;
                out.veil += depth;
                if depth > 0. && out.behind.is_none_or(|(most, _)| depth > most) {
                    out.behind = Some((depth, &tile.owners[usize::from(clump.owner)]));
                }
            }
        }
        // The ray and the ground run straight between the edges of a cell
        // and the line its two facets meet on.
        let corner = tile.start.as_dvec2() + DVec2::new((cell % SIDE) as f64, (cell / SIDE) as f64);
        let off = cast.start.xz() - corner;
        let fold = (off.y - off.x) / (cast.delta.x - cast.delta.z);
        let fold = if fold > enter && fold < leave {
            fold
        } else {
            leave
        };
        out.buried = [enter, fold, leave].into_iter().find(|&t| {
            let p = at(t);
            let q = p.xz().clamp(corner, corner + 1.);
            p.y < tile.land(cell, q) - 1e-6
        });
    }

    /// Light from one burning lamp at `p`.
    fn lamplight_one(&self, p: DVec3, lamp: &Lamp, level: f64) -> f64 {
        let away = p - lamp.at;
        let (d2, reach) = (away.length_squared(), f64::from(lamp.light.reach));
        if d2 >= reach * reach || lamp.out.is_some_and(|o| o.dot(away) <= 0.) {
            return 0.;
        }
        let near = tune::SOCKET / d2.sqrt().max(1e-9);
        if near < 1. {
            let ray = self.ray(lamp.at + away * near, p);
            if ray.met.is_some() || ray.buried.is_some() || ray.unknown {
                return 0.;
            }
        }
        // As the renderer lights a surface that faces the lamp.
        let share = d2 / (reach * reach);
        let rim = 1. - share * share;
        level * rim * rim / (d2 + 0.35)
    }

    /// The light of the lamps that reach a point, over the sky's.
    fn lamplight(&self, p: DVec3, lamps: &[(&Lamp, f64)]) -> f64 {
        let mut sum = 0.;
        for &(lamp, level) in lamps {
            sum += self.lamplight_one(p, lamp, level);
        }
        sum
    }

    /// The same without collecting a temporary `Vec` of lamps.
    fn lamplight_at(&self, p: DVec3, air: &Seeing) -> f64 {
        let mut sum = 0.;
        for lamp in self.tiles.iter().flatten().flat_map(|t| &t.lamps) {
            let level = air.lamps.level(lamp.light.hours, lamp.lead);
            if level > 0. {
                sum += self.lamplight_one(p, lamp, f64::from(level * lamp.light.strength));
            }
        }
        sum
    }

    /// The lamps that burn within `reach` of `at`.
    fn lamps(&self, at: DVec2, reach: f64, air: &Seeing) -> Vec<(&Lamp, f64)> {
        let mut lamps = Vec::new();
        for lamp in self.tiles.iter().flatten().flat_map(|t| &t.lamps) {
            let level = air.lamps.level(lamp.light.hours, lamp.lead);
            let near = reach + f64::from(lamp.light.reach);
            if level > 0. && lamp.at.xz().distance_squared(at) < near * near {
                lamps.push((lamp, f64::from(level * lamp.light.strength)));
            }
        }
        lamps
    }

    /// Pre-collected burning lamps in reach of a viewer, reused across many rays.
    pub(crate) fn lamps_around(&self, at: DVec2, reach: f64, air: &Seeing) -> Lamps<'_> {
        Lamps(self.lamps(at, reach, air))
    }

    /// The one answer to whether someone sees a point.
    fn look_with<'t>(
        &'t self,
        eye: &Eye,
        to: DVec3,
        air: &Seeing,
        lamplight: impl FnOnce() -> f64,
    ) -> (Look, Option<Met<'t>>, f64) {
        let from = eye.toward(to.xz());
        let distance = from.distance(to);
        // What an eye strains by: the size of what it looks for, and the air.
        let strain = distance / tune::REACH + air.depth(from, to) / tune::DEPTH;
        if strain > 1. {
            return (Look::Far, None, distance);
        }
        let ray = self.ray(from, to);
        if ray.unknown {
            return (Look::Unknown, None, distance);
        }
        if ray.met.is_some() || ray.buried.is_some() {
            let met = ray.met.filter(|m| ray.buried.is_none_or(|t| m.time <= t));
            return (Look::Hidden, met, distance);
        }
        let veiled = strain + ray.veil / tune::DEPTH;
        if veiled > 1. {
            let met = ray.behind.map(|(_, owner)| Met {
                time: 0.,
                owner,
                part: Part::Foliage,
            });
            return (Look::Hidden, met, distance);
        }
        let sees = |light: f64| veiled <= (light / tune::DAYLIGHT).min(1.);
        let look = if sees(air.light) || sees(air.light + lamplight()) {
            Look::Seen
        } else {
            Look::Dark
        };
        (look, None, distance)
    }

    /// Whether `eye` sees a body whose feet are at `at`, or a point if `at`
    /// has a height.
    pub fn sees(&self, eye: &Eye, at: DVec2, height: Option<f64>, air: &Seeing) -> Sighting {
        let distance = eye.toward(at).xz().distance(at);
        let blind = |look| Sighting {
            look,
            behind: None,
            distance,
        };
        // Only the ground within reach is held.
        if distance > tune::REACH {
            return blind(Look::Far);
        }
        let Some(y) = height.or_else(|| Some(self.floor(at)? + tune::BODY)) else {
            return blind(Look::Unknown);
        };
        let to = DVec3::new(at.x, y, at.y);
        let (look, met, distance) = self.look_with(eye, to, air, || self.lamplight_at(to, air));
        let behind = (look == Look::Hidden).then(|| match met {
            Some(m) => Blocker {
                id: m.owner.id.to_string(),
                part: m.part,
            },
            None => Blocker {
                id: crate::basis::TERRAIN.into(),
                part: Part::Relief,
            },
        });
        Sighting {
            look,
            behind,
            distance,
        }
    }

    /// Whether `eye` sees `at`, skipping blocker string allocation and lazily
    /// collecting burning lamps once for `(center, reach)` only when daylight
    /// is not enough.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sees_only<'s>(
        &'s self,
        eye: &Eye,
        at: DVec2,
        height: Option<f64>,
        air: &Seeing,
        lamps: &mut Option<Lamps<'s>>,
        center: DVec2,
        reach: f64,
    ) -> Look {
        let distance = eye.toward(at).xz().distance(at);
        if distance > tune::REACH {
            return Look::Far;
        }
        let Some(y) = height.or_else(|| Some(self.floor(at)? + tune::BODY)) else {
            return Look::Unknown;
        };
        let to = DVec3::new(at.x, y, at.y);
        let (look, _, _) = self.look_with(eye, to, air, || {
            let list = lamps.get_or_insert_with(|| self.lamps_around(center, reach, air));
            self.lamplight(to, &list.0)
        });
        look
    }

    /// All the ground an eye may see within `reach`, cell by cell.
    pub fn view(&self, eye: &Eye, air: &Seeing, reach: f64) -> View {
        use rayon::prelude::*;
        let c = eye.at.xz();
        let reach = reach.min(tune::REACH) + eye.step.max_element();
        let lamps = if air.light < tune::DAYLIGHT {
            self.lamps(c, reach, air)
        } else {
            Vec::new()
        };
        let (min, half) = ((c - reach).floor().as_ivec2(), self.half);
        let max = (c + reach).floor().as_ivec2();
        let [min, max] = [
            min.max(IVec2::splat(-half)),
            max.min(IVec2::splat(half - 1)),
        ];
        let across = (max.x - min.x + 1) as usize;
        let reach2 = reach * reach;
        let rows: Vec<_> = (min.y..=max.y)
            .into_par_iter()
            .map(|z| {
                let mut row_looks = Vec::with_capacity(across);
                let mut row_floors = Vec::with_capacity(across);
                let mut local_hiding: BTreeMap<&Arc<str>, (Bounds, u32)> = BTreeMap::new();
                for x in min.x..=max.x {
                    let cell = IVec2::new(x, z);
                    let at = cell.as_dvec2() + 0.5;
                    let found = self.cell(cell);
                    let floor = found.map_or(0., |(t, i)| t.floor[i]);
                    row_floors.push(floor);
                    let look = if at.distance_squared(c) > reach2 {
                        Look::Far
                    } else if let Some((tile, i)) = found {
                        let y = f64::from(tile.floor[i]) + tune::BODY;
                        let to = DVec3::new(at.x, y, at.y);
                        let (look, met, _) =
                            self.look_with(eye, to, air, || self.lamplight(to, &lamps));
                        if let Some(m) = met {
                            local_hiding
                                .entry(&m.owner.id)
                                .or_insert((m.owner.plan, 0))
                                .1 += 1;
                        }
                        look
                    } else {
                        Look::Unknown
                    };
                    row_looks.push(look);
                }
                (row_looks, row_floors, local_hiding)
            })
            .collect();
        let total = across * (max.y - min.y + 1) as usize;
        let mut view = View {
            min,
            across,
            looks: Vec::with_capacity(total),
            floors: Vec::with_capacity(total),
            blockers: Vec::new(),
        };
        let mut hiding: BTreeMap<&Arc<str>, (Bounds, u32)> = BTreeMap::new();
        for (row_looks, row_floors, local_hiding) in rows {
            view.looks.extend(row_looks);
            view.floors.extend(row_floors);
            for (id, (plan, count)) in local_hiding {
                hiding.entry(id).or_insert((plan, 0)).1 += count;
            }
        }
        view.blockers = hiding
            .into_iter()
            .map(|(id, (plan, cells))| Hides {
                id: id.clone(),
                plan,
                cells,
            })
            .collect();
        // Those that hide most first, and among equals by id.
        view.blockers.sort_by_key(|b| std::cmp::Reverse(b.cells));
        view
    }
}

/// Burning lamps pre-collected for a viewer's reach.
pub(crate) struct Lamps<'a>(Vec<(&'a Lamp, f64)>);

/// Something that stands in the way of a view, and how many cells it hides.
#[derive(Clone, Debug)]
pub(crate) struct Hides {
    pub id: Arc<str>,
    pub plan: Bounds,
    pub cells: u32,
}

/// The ground around an eye, one look to a metre square.
#[derive(Clone, Debug)]
pub(crate) struct View {
    pub min: IVec2,
    pub across: usize,
    pub looks: Vec<Look>,
    /// What feet stand on in each cell.
    floors: Vec<f32>,
    pub blockers: Vec<Hides>,
}

impl View {
    /// The ground where four cells meet, by those it has.
    pub fn corner(&self, [x, z]: [usize; 2]) -> glam::Vec3 {
        let rows = self.floors.len() / self.across;
        let cells = [[x, z], [x.wrapping_sub(1), z], [x, z.wrapping_sub(1)]];
        let last = [x.wrapping_sub(1), z.wrapping_sub(1)];
        let (mut sum, mut n) = (0., 0.);
        for [x, z] in cells.into_iter().chain([last]) {
            if x < self.across && z < rows {
                sum += self.floors[z * self.across + x];
                n += 1.;
            }
        }
        let at = (self.min + IVec2::new(x as i32, z as i32)).as_vec2();
        glam::Vec3::new(at.x, sum / n + 0.05, at.y)
    }

    /// The ground at a point, or the nearest of the view.
    pub fn level(&self, at: DVec2) -> f32 {
        let rows = (self.floors.len() / self.across) as i32;
        let cell = at.floor().as_ivec2() - self.min;
        let cell = cell.clamp(IVec2::ZERO, IVec2::new(self.across as i32 - 1, rows - 1));
        self.floors[cell.y as usize * self.across + cell.x as usize]
    }

    pub fn area(&self, look: Look) -> usize {
        self.looks.iter().filter(|l| **l == look).count()
    }
}
