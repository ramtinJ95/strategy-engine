//! Lamplight: the lights that shared kit parts carry (assets/parts.json),
//! picked for one view and sorted into a grid over it.
//!
//! A light reaches a few metres, so each cell of the grid lists only those
//! that can light it and a pixel reads one cell. settlement.wgsl adds them
//! to the sun and the sky in `shade`, shadowed by the sky pass's heights.
use super::{gpu, mesh::Lit};
use crate::environment::Lamps;
use glam::{Mat4, Vec2, Vec3, Vec3Swizzles};
use serde::Serialize;

/// Cells along a side of the grid, which covers the sky pass's square.
/// Mirrored by LAMP_GRID in settlement.wgsl.
const GRID: usize = 40;
/// Lights one cell can hold: the strongest there.
const CELL: usize = 16;
/// Lights drawn at once: the nearest to the middle of the view. An index
/// fits a byte, and the last value marks an empty place.
const MOST: usize = 255;
const NONE: u8 = 255;
/// How far behind its wall a light with a side still shows, as a share of
/// the distance to it. Mirrored in settlement.wgsl.
const BEHIND: f32 = 0.15;

/// One light, relative to the frame's origin. Mirrors Lamp in
/// settlement.wgsl.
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
    pad: f32,
}

/// Mirrors Lamps in settlement.wgsl.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Buffer {
    count: u32,
    /// Whether the sky pass's heights are there to shadow them.
    mapped: u32,
    pad: [u32; 2],
    lights: [Record; MOST],
    cells: [[u8; CELL]; GRID * GRID],
}

/// Lights in one image.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct LampStats {
    /// Lights that burn within the view's square.
    pub burning: u32,
    /// Those drawn, at most the budget.
    pub drawn: u32,
    pub budget: u32,
}

pub(super) struct Lamplight {
    pub buffer: gpu::Buffer,
    /// Whether the buffer holds any light. A new buffer is all zero.
    lit: bool,
}

/// The lights that burn over the square `sky` maps, around `origin`.
pub(super) fn burning<'a>(
    lights: impl Iterator<Item = &'a Lit>,
    lamps: Lamps,
    sky: Mat4,
    origin: [f32; 2],
) -> Vec<(&'a Lit, f32)> {
    let half = 1. / sky.x_axis.x;
    let origin = Vec2::from(origin);
    let mut found: Vec<_> = lights
        .filter_map(|lit| {
            let level = lamps.level(lit.light.hours, lit.lead);
            let at = lit.at.xz() - origin;
            let at = sky.project_point3(Vec3::new(at.x, 0., at.y)).xy() * half;
            let near = at.abs().max_element() < half + lit.light.reach;
            (level > 0. && near).then(|| (at.length_squared(), lit, level))
        })
        .collect();
    found.sort_by(|a, b| {
        let key = |lit: &Lit| lit.at.to_array().map(f32::to_bits);
        a.0.total_cmp(&b.0).then_with(|| key(a.1).cmp(&key(b.1)))
    });
    found
        .into_iter()
        .map(|(_, lit, level)| (lit, level))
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
        Self { buffer, lit: false }
    }

    /// Upload one view's lights; returns the bytes written.
    pub fn write(
        &mut self,
        queue: &gpu::Queue,
        found: &[(&Lit, f32)],
        sky: Mat4,
        origin: [f32; 2],
        mapped: bool,
    ) -> (LampStats, u64) {
        let stats = LampStats {
            burning: found.len() as u32,
            drawn: found.len().min(MOST) as u32,
            budget: MOST as u32,
        };
        if found.is_empty() && !self.lit {
            return (stats, 0);
        }
        self.lit = !found.is_empty();
        let mut data: Buffer = bytemuck::Zeroable::zeroed();
        data.count = stats.drawn;
        data.mapped = u32::from(mapped);
        let origin = Vec3::new(origin[0], 0., origin[1]);
        for (record, (lit, level)) in data.lights.iter_mut().zip(found) {
            let light = lit.light;
            *record = Record {
                at: (lit.at - origin).to_array(),
                reach: light.reach,
                light: (light.color() * light.strength * *level).to_array(),
                own: *level,
                out: lit.out.to_array(),
                pad: 0.,
            };
        }
        let Buffer { lights, cells, .. } = &mut data;
        fill(&lights[..stats.drawn as usize], sky, cells);
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&data));
        (stats, size_of::<Buffer>() as u64)
    }
}

/// List in each cell the lights that reach it, the strongest there first.
fn fill(lights: &[Record], sky: Mat4, cells: &mut [[u8; CELL]; GRID * GRID]) {
    let half = 1. / sky.x_axis.x;
    let side = 2. * half / GRID as f32;
    let mut lists = vec![Vec::new(); GRID * GRID];
    for (i, light) in lights.iter().enumerate() {
        // Cells run the way the map's rows do, which is with +Z.
        let [x, y, z] = light.at;
        let at = sky * glam::Vec4::new(x, y, z, 1.);
        let at = (Vec2::new(at.x, -at.y) + 1.) * half;
        let span = |c: f32| {
            let cell = |v: f32| (v / side).floor().clamp(0., GRID as f32) as usize;
            cell(c - light.reach)..(cell(c + light.reach) + 1).min(GRID)
        };
        for row in span(at.y) {
            for column in span(at.x) {
                let low = Vec2::new(column as f32, row as f32) * side;
                let gap = (at - at.clamp(low, low + side)).length();
                // The furthest the cell gets to the side it shines to.
                let out = Vec3::from(light.out).xz();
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
    for (cell, list) in cells.iter_mut().zip(&mut lists) {
        list.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        *cell = [NONE; CELL];
        for (place, (_, i)) in cell.iter_mut().zip(list) {
            *place = *i;
        }
    }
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
    assert!(burning(street.iter(), at(720), sky, origin).is_empty());
    // They light one by one.
    let [some, all] = [1045, 0].map(|m| burning(street.iter(), at(m), sky, origin).len());
    assert!(0 < some && some < all, "{some} of {all}");
    let found = burning(street.iter(), at(0), sky, origin);
    assert!(
        (MOST + 1..street.len()).contains(&found.len()),
        "{}",
        found.len()
    );
    let far = |(lit, _): &(&Lit, f32)| (lit.at.xz() - Vec2::from(origin)).length();
    assert!(far(&found[0]) < far(&found[MOST]));
    // Each light is listed where it shines, unless stronger ones fill the cell.
    let records: Vec<_> = found[..MOST]
        .iter()
        .map(|(lit, level)| Record {
            at: (lit.at - Vec3::new(origin[0], 0., origin[1])).to_array(),
            reach: light.reach,
            light: [*level; 3],
            own: *level,
            out: [0.; 3],
            pad: 0.,
        })
        .collect();
    let mut cells = [[NONE; CELL]; GRID * GRID];
    fill(&records, sky, &mut cells);
    for (i, record) in records.iter().enumerate() {
        let clip = sky.project_point3(record.at.into());
        let [x, y] = [clip.x, -clip.y].map(|c| (c + 1.) * 0.5 * GRID as f32);
        if x.min(y) < 0. || x.max(y) >= GRID as f32 {
            continue;
        }
        let cell = &cells[y as usize * GRID + x as usize];
        assert!(cell.contains(&(i as u8)) || !cell.contains(&NONE), "{i}");
    }
}
