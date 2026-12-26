//! Lamplight: the lights that shared kit parts carry (assets/parts.json),
//! picked for one view and sorted into a grid over it.
//!
//! A light reaches a few metres, so each cell of the grid lists only those
//! that can light it and a pixel reads one cell. surface.wgsl adds them to
//! the sun and the sky in `lit_surface`, shadowed by the sky pass's heights.
//! The sizes here reach the shaders through render::shaders::prelude.
use super::{gpu, mesh::Lit};
use crate::environment::Lamps;
use glam::{Mat4, Vec2, Vec3, Vec3Swizzles, Vec4Swizzles};
use serde::Serialize;

/// Cells along a side of the grid, which covers the sky pass's square and a
/// cell more.
pub(super) const GRID: usize = 40;
/// Lights one cell can hold: the strongest there.
pub(super) const CELL: usize = 32;
/// Lights drawn at once: the nearest to the middle of the view. An index
/// fits a byte, and the last value marks an empty place.
pub(super) const MOST: usize = 255;
pub(super) const NONE: u8 = 255;
/// How far behind its wall a light with a side still shows, as a share of
/// the distance to it.
pub(super) const BEHIND: f32 = 0.15;
/// Walls round the rooms of the lights drawn, enough for a plain house for
/// each of them. A light whose walls find no place is left out.
pub(super) const WALLS: usize = 1024;

/// One light, relative to the frame's origin. Mirrors Lamp in common.wgsl.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Record {
    at: [f32; 3],
    reach: f32,
    /// Linear light a metre away.
    light: [f32; 3],
    /// How brightly its own flame or pane shows.
    own: f32,
    /// The side it shines to, or zero for all around.
    out: [f32; 3],
    /// The walls of the building it is in: the first, and how many.
    first: u32,
    walls: u32,
    /// Precomputed 1 / max(light) and FAINT / max(light).
    inv_strongest: f32,
    faint: f32,
    pad: u32,
}

/// Mirrors Wall in common.wgsl.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Wall {
    ends: [[f32; 2]; 2],
    top: f32,
    up: u32,
    pad: [u32; 2],
}

/// Mirrors Lamps in common.wgsl.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Buffer {
    count: u32,
    /// Whether the sky pass's heights are there to shadow them.
    mapped: u32,
    grid: Grid,
    pad: [u32; 3],
    lights: [Record; MOST],
    walls: [Wall; WALLS],
    cells: [[u8; CELL]; GRID * GRID],
}

/// Where the cells lie on the ground, relative to the frame's origin: the
/// low corner, and the side of a cell. Mirrored by `low` and `side` of Lamps
/// in common.wgsl.
///
/// They lie on whole cells of the world. The sky pass's square moves with
/// every small step of a panning view; the cells, and with them the list,
/// stay as they are until it has moved by a whole one.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct Grid {
    low: [f32; 2],
    side: f32,
}

impl Grid {
    pub fn new(sky: Mat4, origin: [f32; 2]) -> Self {
        let half = 1. / sky.x_axis.x;
        let side = 2. * half / (GRID - 1) as f32;
        let middle = -sky.w_axis.xy() * half;
        let low = std::array::from_fn(|i| {
            let world = f64::from(middle[i]) + f64::from(origin[i]) - f64::from(half);
            let snapped = (world / f64::from(side)).floor() * f64::from(side);
            (snapped - f64::from(origin[i])) as f32
        });
        Self { low, side }
    }

    /// How far a point is from the nearest cell.
    fn gap(self, at: Vec2) -> f32 {
        let low = Vec2::from(self.low);
        (at - at.clamp(low, low + self.side * GRID as f32)).length()
    }
}

/// Lights in one image.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct LampStats {
    /// Lights that burn within the view's square.
    pub burning: u32,
    /// Those drawn, at most the budget.
    pub drawn: u32,
    pub budget: u32,
    /// Lights that reach the busiest spot, of which at most 32 are drawn.
    pub crowd: u32,
}

#[derive(Default)]
struct LampKey {
    valid: bool,
    pages: Vec<u64>,
    lamps: Option<Lamps>,
    grid: [u32; 3],
    origin: [u32; 2],
    mapped: bool,
    sky: [u32; 16],
    crowded: bool,
    stats: LampStats,
}

impl LampKey {
    fn matches(
        &self,
        scene: &impl super::Scene,
        lamps: Lamps,
        grid: [u32; 3],
        origin: [u32; 2],
        mapped: bool,
        sky: [u32; 16],
    ) -> bool {
        self.valid
            && self.lamps == Some(lamps)
            && self.grid == grid
            && self.origin == origin
            && self.mapped == mapped
            && (!self.crowded || self.sky == sky)
            && self
                .pages
                .iter()
                .copied()
                .eq(scene.pages().map(|p| p.serial))
    }

    #[allow(clippy::too_many_arguments)]
    fn set(
        &mut self,
        scene: &impl super::Scene,
        lamps: Lamps,
        grid: [u32; 3],
        origin: [u32; 2],
        mapped: bool,
        sky: [u32; 16],
        stats: LampStats,
    ) {
        self.valid = true;
        self.pages.clear();
        self.pages.extend(scene.pages().map(|p| p.serial));
        self.lamps = Some(lamps);
        self.grid = grid;
        self.origin = origin;
        self.mapped = mapped;
        self.sky = sky;
        self.crowded = stats.burning as usize > MOST;
        self.stats = stats;
    }
}

pub(super) struct Lamplight {
    pub buffer: gpu::Buffer,
    /// What the buffer holds, once it has been written.
    held: Box<Buffer>,
    held_valid: bool,
    /// Reusable staging buffer and cell scratch lists (zero per-update heap churn).
    scratch: Box<Buffer>,
    lists: Vec<Vec<(f32, u8)>>,
    key: LampKey,
}

/// The lights that burn over `grid`, around `origin`. Within the budget they
/// come in an order of their own, wherever the view looks.
pub(super) fn burning<'a>(
    lights: impl Iterator<Item = &'a Lit>,
    lamps: Lamps,
    grid: Grid,
    sky: Mat4,
    origin: [f32; 2],
) -> Vec<(&'a Lit, f32)> {
    let half = 1. / sky.x_axis.x;
    let origin = Vec2::from(origin);
    let mut found: Vec<_> = lights
        .filter_map(|lit| {
            let level = lamps.level(lit.light.hours, lit.lead);
            if level <= 0. {
                return None;
            }
            let at = lit.at.xz() - origin;
            if grid.gap(at) >= lit.light.reach {
                return None;
            }
            let at = sky.project_point3(Vec3::new(at.x, 0., at.y)).xy() * half;
            Some((at.length_squared(), lit, level))
        })
        .collect();
    let key = |lit: &Lit| lit.at.to_array().map(f32::to_bits);
    let crowded = found.len() > MOST;
    found.sort_by(|a, b| {
        let near = a.0.total_cmp(&b.0);
        let by_place = key(a.1).cmp(&key(b.1));
        if crowded {
            near.then(by_place)
        } else {
            by_place
        }
    });
    // Past the budget the outermost lights fade towards the first one left
    // out, so none goes out at once as the view moves.
    let edge = found.get(MOST).map_or(f32::INFINITY, |f| f.0.sqrt());
    let fade = |d2: f32| ((edge - d2.sqrt()) / (edge * 0.15)).clamp(0., 1.);
    found
        .into_iter()
        .map(|(d2, lit, level)| match edge.is_finite() {
            true => (lit, level * fade(d2)),
            false => (lit, level),
        })
        .collect()
}

impl Lamplight {
    pub fn new(device: &gpu::Device) -> Self {
        let buffer = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("lamplight"),
            size: size_of::<Buffer>() as u64,
            usage: gpu::BufferUsages::STORAGE | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            held: Box::new(bytemuck::Zeroable::zeroed()),
            held_valid: false,
            scratch: Box::new(bytemuck::Zeroable::zeroed()),
            lists: vec![Vec::new(); GRID * GRID],
            key: LampKey::default(),
        }
    }

    /// Upload the next lights whatever the last ones were.
    pub fn forget(&mut self) {
        self.held_valid = false;
        self.key.valid = false;
    }

    /// Update and upload one view's lights if they changed; returns stats and
    /// bytes written. With none burning or lamps disabled, the buffer keeps
    /// what it had.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        queue: &gpu::Queue,
        scene: &impl super::Scene,
        enabled: bool,
        lamps: Lamps,
        grid: Grid,
        sky: Mat4,
        origin: [f32; 2],
        mapped: bool,
    ) -> (LampStats, u64) {
        if !enabled {
            return (
                LampStats {
                    budget: MOST as u32,
                    ..Default::default()
                },
                0,
            );
        }
        let grid_bits = [
            grid.low[0].to_bits(),
            grid.low[1].to_bits(),
            grid.side.to_bits(),
        ];
        let origin_bits = origin.map(f32::to_bits);
        let sky_bits = sky.to_cols_array().map(f32::to_bits);
        if self
            .key
            .matches(scene, lamps, grid_bits, origin_bits, mapped, sky_bits)
        {
            return (self.key.stats, 0);
        }
        let lights = scene.pages().flat_map(|p| &p.lights);
        let found = burning(lights, lamps, grid, sky, origin);
        if found.is_empty() {
            let stats = LampStats {
                budget: MOST as u32,
                ..Default::default()
            };
            self.key.set(
                scene,
                lamps,
                grid_bits,
                origin_bits,
                mapped,
                sky_bits,
                stats,
            );
            return (stats, 0);
        }
        let stats = pack_into(
            &mut self.scratch,
            &mut self.lists,
            &found,
            grid,
            origin,
            mapped,
        );
        self.key.set(
            scene,
            lamps,
            grid_bits,
            origin_bits,
            mapped,
            sky_bits,
            stats,
        );
        if self.held_valid
            && bytemuck::bytes_of(self.held.as_ref()) == bytemuck::bytes_of(self.scratch.as_ref())
        {
            return (stats, 0);
        }
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(self.scratch.as_ref()));
        std::mem::swap(&mut self.held, &mut self.scratch);
        self.held_valid = true;
        #[cfg(test)]
        super::submitted_bytes(size_of::<Buffer>());
        (stats, size_of::<Buffer>() as u64)
    }
}

/// The lights within the budget whose walls fit, packed for the shaders.
#[cfg(test)]
fn pack(found: &[(&Lit, f32)], grid: Grid, origin: [f32; 2], mapped: bool) -> (Buffer, LampStats) {
    let mut data: Buffer = bytemuck::Zeroable::zeroed();
    let mut lists = vec![Vec::new(); GRID * GRID];
    let stats = pack_into(&mut data, &mut lists, found, grid, origin, mapped);
    (data, stats)
}

fn pack_into(
    data: &mut Buffer,
    lists: &mut [Vec<(f32, u8)>],
    found: &[(&Lit, f32)],
    grid: Grid,
    origin: [f32; 2],
    mapped: bool,
) -> LampStats {
    const FAINT: f32 = 0.02;
    *data = bytemuck::Zeroable::zeroed();
    data.mapped = u32::from(mapped);
    data.grid = grid;
    let origin = Vec3::new(origin[0], 0., origin[1]);
    let mut next = 0;
    let mut drawn = 0;
    for (lit, level) in found.iter().take(MOST) {
        let light = lit.light;
        let first = next;
        let Some(places) = data.walls.get_mut(first..first + lit.walls.len()) else {
            continue;
        };
        next += places.len();
        for (place, wall) in places.iter_mut().zip(&*lit.walls) {
            *place = Wall {
                ends: wall.ends.map(|p| (p - origin.xz()).to_array()),
                top: wall.top,
                up: wall.up.into(),
                pad: [0; 2],
            };
        }
        let rgb = light.color() * light.strength * *level;
        let strongest = rgb.max_element();
        let (inv_strongest, faint) = if strongest > 0. {
            (1. / strongest, FAINT / strongest)
        } else {
            (0., 1e30)
        };
        data.lights[drawn] = Record {
            at: (lit.at - origin).to_array(),
            reach: light.reach,
            light: rgb.to_array(),
            own: *level,
            out: lit.out.to_array(),
            first: first as u32,
            walls: lit.walls.len() as u32,
            inv_strongest,
            faint,
            pad: 0,
        };
        drawn += 1;
    }
    data.count = drawn as u32;
    let Buffer { lights, cells, .. } = data;
    let crowd = fill_with(&lights[..drawn], grid, cells, lists) as u32;
    LampStats {
        burning: found.len() as u32,
        drawn: drawn as u32,
        budget: MOST as u32,
        crowd,
    }
}

/// List in each cell the lights that reach it, the strongest there first.
/// Returns how many reach the busiest one.
#[cfg(test)]
fn fill(lights: &[Record], grid: Grid, cells: &mut [[u8; CELL]; GRID * GRID]) -> usize {
    let mut lists = vec![Vec::new(); GRID * GRID];
    fill_with(lights, grid, cells, &mut lists)
}

fn fill_with(
    lights: &[Record],
    grid: Grid,
    cells: &mut [[u8; CELL]; GRID * GRID],
    lists: &mut [Vec<(f32, u8)>],
) -> usize {
    let Grid { low, side } = grid;
    for list in lists.iter_mut() {
        list.clear();
    }
    for (i, light) in lights.iter().enumerate() {
        let at = Vec3::from(light.at).xz() - Vec2::from(low);
        let out = Vec3::from(light.out).xz();
        let span = |c: f32| {
            let cell = |v: f32| (v / side).floor().clamp(0., GRID as f32) as usize;
            cell(c - light.reach)..(cell(c + light.reach) + 1).min(GRID)
        };
        for row in span(at.y) {
            for column in span(at.x) {
                let low = Vec2::new(column as f32, row as f32) * side;
                let gap = (at - at.clamp(low, low + side)).length();
                // The furthest the cell gets to the side it shines to.
                let ahead = ((low - at) * out)
                    .max((low + side - at) * out)
                    .element_sum();
                if gap < light.reach && ahead >= -BEHIND * light.reach {
                    let power = Vec3::from(light.light).max_element() / (gap * gap + 1.);
                    lists[row * GRID + column].push((power, i as u8));
                }
            }
        }
    }
    let crowd = lists.iter().map(Vec::len).max().unwrap_or(0);
    for (cell, list) in cells.iter_mut().zip(lists.iter_mut()) {
        list.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        *cell = [NONE; CELL];
        for (place, (_, i)) in cell.iter_mut().zip(list) {
            *place = *i;
        }
    }
    crowd
}

#[test]
fn a_view_draws_its_nearest_burning_lamps_within_the_budget() {
    use crate::Environment;
    let at = |minute| Environment::new(minute).unwrap().sample().lamps;
    let parts = crate::kit::parts::parts();
    let light = &parts.lights(parts.id("lamp post"))[0];
    // Far more posts than the budget, over more ground than the view.
    let street: Vec<_> = (0..8100)
        .map(|i| Lit {
            at: Vec3::new((i % 90 * 4) as f32 + 5000., 3., (i / 90 * 4) as f32),
            out: Vec3::ZERO,
            lead: (i % 7) as f32 / 7.,
            walls: Default::default(),
            light,
        })
        .collect();
    let camera = super::Camera {
        target: [5180., 180.],
        span: 72.,
        ..Default::default()
    };
    let origin = [5180., 180.];
    let sky = camera.sky([0., 10.], origin, super::SKY_SIDE);
    let grid = Grid::new(sky, origin);
    assert!(burning(street.iter(), at(720), grid, sky, origin).is_empty());
    // They light one by one.
    let [some, all] = [1045, 0].map(|m| burning(street.iter(), at(m), grid, sky, origin).len());
    assert!(0 < some && some < all, "{some} of {all}");
    let found = burning(street.iter(), at(0), grid, sky, origin);
    assert!(
        (MOST + 1..street.len()).contains(&found.len()),
        "{}",
        found.len()
    );
    let far = |(lit, _): &(&Lit, f32)| (lit.at.xz() - Vec2::from(origin)).length();
    assert!(far(&found[0]) < far(&found[MOST]));
    // The outermost are all but out, so none pops as the view moves.
    assert!(found[0].1 == 1. && found[MOST - 1].1 < 0.1);
    // Each light is listed where it shines, unless stronger ones fill the cell.
    let sides = [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z];
    let records: Vec<_> = found[..MOST]
        .iter()
        .zip(sides.iter().cycle())
        .map(|((lit, level), out)| Record {
            at: (lit.at - Vec3::new(origin[0], 0., origin[1])).to_array(),
            reach: 4.5,
            light: [*level; 3],
            own: *level,
            out: out.to_array(),
            first: 0,
            walls: 0,
            inv_strongest: if *level > 0. { 1. / *level } else { 0. },
            faint: if *level > 0. { 0.02 / *level } else { 1e30 },
            pad: 0,
        })
        .collect();
    let mut cells = [[NONE; CELL]; GRID * GRID];
    fill(&records, grid, &mut cells);
    for (i, record) in records.iter().enumerate() {
        let ahead = Vec3::from(record.at) + Vec3::from(record.out) * 3.;
        let [x, y] = ((ahead.xz() - Vec2::from(grid.low)) / grid.side).to_array();
        if x.min(y) < 0. || x.max(y) >= GRID as f32 {
            continue;
        }
        let cell = &cells[y as usize * GRID + x as usize];
        assert!(cell.contains(&(i as u8)) || !cell.contains(&NONE), "{i}");
    }
    // The list keeps while a view pans across less than a cell, and covers
    // all of the view's square.
    let few = &street[street.len() / 2..][..60];
    let mut lists = Vec::new();
    for i in 0..20 {
        let camera = super::Camera {
            target: [origin[0] + i as f32 * 0.05, origin[1]],
            ..camera
        };
        let sky = camera.sky([0., 10.], origin, super::SKY_SIDE);
        let grid = Grid::new(sky, origin);
        for corner in [Vec2::splat(-1.), Vec2::splat(1.)] {
            let ground = sky.inverse().project_point3(corner.extend(0.)).xz();
            assert_eq!(grid.gap(ground), 0.);
        }
        let lit = burning(few.iter(), at(0), grid, sky, origin);
        let order: Vec<_> = lit.iter().map(|(l, _)| l.at.to_array()).collect();
        assert!(!order.is_empty());
        lists.push((grid.low, order));
    }
    lists.dedup();
    assert!(lists.len() <= 2, "{} lists", lists.len());
}

#[test]
fn a_light_whose_walls_find_no_place_is_left_out_of_the_count() {
    let parts = crate::kit::parts::parts();
    let light = &parts.lights(parts.id("lamp post"))[0];
    let wall = crate::geometry::RoomWall {
        ends: [Vec2::ZERO, Vec2::X],
        top: 3.,
        up: true,
    };
    let lit = |x: f32, walls: usize| Lit {
        at: Vec3::new(x, 3., 0.),
        out: Vec3::ZERO,
        lead: 0.,
        walls: vec![wall; walls].into(),
        light,
    };
    // The second's walls no longer fit beside the first's; the third's do.
    let lights = [lit(0., WALLS - 1), lit(2., 2), lit(4., 1)];
    let found: Vec<_> = lights.iter().map(|l| (l, 1.)).collect();
    let sky = super::Camera::default().sky([0., 10.], [0.; 2], super::SKY_SIDE);
    let (data, stats) = pack(&found, Grid::new(sky, [0.; 2]), [0.; 2], true);
    assert_eq!((stats.burning, stats.drawn, data.count), (3, 2, 2));
    assert_eq!(data.lights[1].at, [4., 3., 0.]);
}
