//! Smoke from the flues that shared kit parts carry (assets/parts.json):
//! soft puffs drawn last in the water pass. A puff is only its age and its
//! flue, so the clock and the one wind place it and nothing is kept.

use super::{Batch, Input, pipeline};
use crate::environment::Lamps;
use glam::{Mat4, Vec3};
use wgpu as gpu;

/// Puffs in the air over each flue. Mirrored by PUFFS in smoke.wgsl.
const PUFFS: u32 = 20;
/// Flues that smoke at once: the nearest to the middle of the view.
const MOST: usize = 128;
/// How far from its flue a puff can be seen, in metres.
const REACH: f32 = 28.;

/// A smoking flue of a placed part, in the world.
#[derive(Clone)]
pub(super) struct Flue {
    /// The site it stands on, whose roof may be lifted off.
    pub site: std::sync::Arc<str>,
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
    held: Vec<Record>,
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
            size: (MOST * size_of::<Record>()) as u64,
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
            held: Vec::new(),
        }
    }

    /// Upload what smokes in view if it changed; returns the puffs to draw
    /// and the bytes.
    pub fn write<'a>(
        &mut self,
        queue: &gpu::Queue,
        flues: impl Iterator<Item = &'a Flue>,
        lamps: Lamps,
        view: Mat4,
        origin: [f32; 2],
    ) -> (u32, u64) {
        let mut found: Vec<_> = flues
            .filter_map(|f| {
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
        let puffs = records.len() as u32 * PUFFS;
        if records.is_empty() || records == self.held {
            return (puffs, 0);
        }
        let bytes = bytemuck::cast_slice(&records);
        queue.write_buffer(&self.flues, 0, bytes);
        #[cfg(test)]
        super::submitted_bytes(bytes.len());
        let written = bytes.len() as u64;
        self.held = records;
        (puffs, written)
    }

    pub fn bind(&self, pass: &mut gpu::RenderPass<'_>, stats: &mut super::DrawStats) {
        self.batch.bind(pass, stats);
    }
}
