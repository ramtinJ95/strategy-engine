//! Smoke from the flues that shared kit parts carry (assets/parts.json):
//! soft puffs drawn last in the water pass. A puff is only its age and its
//! flue, so the clock and the one wind place it and nothing is kept.

use super::{Batch, Input, pipeline};
use crate::environment::Lamps;
use glam::{DVec2, Mat4, Vec2, Vec3};
use wgpu as gpu;

/// Puffs in the air over each flue. Mirrored by PUFFS in smoke.wgsl.
pub(super) const PUFFS: u32 = 20;
/// Flues that smoke at once: the nearest to the middle of the view.
const MOST: usize = 128;
/// How far from its flue a puff can be seen, in metres.
const REACH: f32 = 28.;

/// A smoking flue of a placed part, in the world.
#[derive(Clone)]
pub(super) struct Flue {
    /// The site it stands on, and its rooms.
    pub site: std::sync::Arc<str>,
    pub room: Room,
    pub at: Vec3,
    /// When its fire is lit among fires of the same hours, in 0..1.
    pub lit: f32,
    /// What sets its puffs apart from other flues', in 0..1.
    pub lead: f32,
    pub smoke: &'static crate::kit::parts::Smoke,
}

impl Flue {
    /// How thickly it smokes while its fire burns, if any of it can be seen.
    pub fn level(&self, lamps: Lamps, view: Mat4) -> f32 {
        let at = view.project_point3(self.at);
        let reach = REACH * view.row(0).truncate().length();
        let tall = REACH * view.row(1).truncate().length();
        if at.x.abs() > 1. + reach || at.y.abs() > 1. + tall {
            return 0.;
        }
        lamps.burns(self.smoke.hours, self.lit)
    }
}

/// The upright box round the rooms of a building. Smoke is not drawn where
/// the eye looks through it into the one whose roof is off. Mirrored by Room
/// in smoke.wgsl; without any width there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct Room {
    middle: [f32; 3],
    width: f32,
    along: [f32; 2],
    height: f32,
    depth: f32,
}

impl Room {
    pub fn of(site: &crate::PlacedSite) -> Self {
        let walls = site.room_walls();
        let along = site.frame().turn(DVec2::X).as_vec2();
        let ends = || walls.iter().flat_map(|w| w.ends);
        let Some(first) = ends().next() else {
            return Self::default();
        };
        let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
        for p in ends() {
            let p = p - first;
            let p = Vec2::new(p.dot(along), p.dot(along.perp()));
            (lo, hi) = (lo.min(p), hi.max(p));
        }
        let [middle, half] = [(lo + hi) * 0.5, (hi - lo) * 0.5];
        let middle = first + along * middle.x + along.perp() * middle.y;
        let floor = site.support.as_ref().map_or(0., |s| s.elevation) as f32;
        let height = 0.5 * walls.iter().fold(0f32, |top, w| top.max(w.top));
        Self {
            middle: [middle.x, floor + height, middle.y],
            width: half.x,
            along: along.to_array(),
            height,
            depth: half.y,
        }
    }
}

/// Mirrors Flue in smoke.wgsl.
#[derive(Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Record {
    at: [f32; 3],
    level: f32,
    lead: f32,
    width: f32,
    pad: [f32; 2],
}

pub(super) struct Smoke {
    batch: Batch,
    pub flues: gpu::Buffer,
    /// What that holds.
    held: (Room, Vec<Record>),
}

pub(super) fn shader() -> String {
    [include_str!("settlement.wgsl"), include_str!("smoke.wgsl")].concat()
}

impl Smoke {
    pub fn new(device: &gpu::Device, scene: &gpu::Buffer, samples: u32) -> Self {
        let module = device.create_shader_module(gpu::ShaderModuleDescriptor {
            label: Some("smoke"),
            source: gpu::ShaderSource::Wgsl(shader().into()),
        });
        let pipeline = pipeline(device, &module, false, Input::Smoke, samples);
        let flues = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("flues"),
            size: (size_of::<Room>() + MOST * size_of::<Record>()) as u64,
            usage: gpu::BufferUsages::STORAGE | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("smoke view"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[(0, scene), (12, &flues)].map(|(binding, buffer)| gpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }),
        });
        Self {
            batch: Batch { pipeline, group },
            flues,
            held: Default::default(),
        }
    }

    /// Upload the next flues whatever the last ones were.
    pub fn forget(&mut self) {
        self.held = Default::default();
    }

    /// Upload what smokes in view, and the rooms of the site with its roof
    /// off, if they changed; returns the puffs to draw and the bytes.
    pub fn write<'a>(
        &mut self,
        queue: &gpu::Queue,
        flues: impl Iterator<Item = &'a Flue>,
        cutaway: Option<&str>,
        lamps: Lamps,
        view: Mat4,
        origin: [f32; 2],
    ) -> (u32, u64) {
        let mut room = Room::default();
        let mut found: Vec<_> = flues
            .filter_map(|f| {
                if cutaway == Some(&*f.site) {
                    room = f.room;
                }
                let level = f.level(lamps, view);
                (level > 0.).then_some((f, level))
            })
            .collect();
        let far = |f: &Flue| view.project_point3(f.at).truncate().length_squared();
        found.sort_by(|a, b| far(a.0).total_cmp(&far(b.0)));
        found.truncate(MOST);
        // Drawn from the back, as puffs lie over each other.
        let deep = |f: &Flue| view.project_point3(f.at).z;
        found.sort_by(|a, b| deep(b.0).total_cmp(&deep(a.0)));
        let records: Vec<_> = found
            .iter()
            .map(|(f, level)| Record {
                at: (f.at - Vec3::new(origin[0], 0., origin[1])).to_array(),
                level: *level,
                lead: f.lead,
                width: f.smoke.width,
                pad: [0.; 2],
            })
            .collect();
        room.middle[0] -= origin[0];
        room.middle[2] -= origin[1];
        let puffs = records.len() as u32 * PUFFS;
        let next = (room, records);
        if puffs == 0 || next == self.held {
            return (puffs, 0);
        }
        self.held = next;
        let bytes = [
            bytemuck::bytes_of(&self.held.0),
            bytemuck::cast_slice(&self.held.1),
        ]
        .concat();
        queue.write_buffer(&self.flues, 0, &bytes);
        #[cfg(test)]
        super::submitted_bytes(bytes.len());
        (puffs, bytes.len() as u64)
    }

    pub fn bind(&self, pass: &mut gpu::RenderPass<'_>, stats: &mut super::DrawStats) {
        self.batch.bind(pass, stats);
    }
}
