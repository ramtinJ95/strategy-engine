//! Rain in the air: streaks drawn last in the water pass, over whatever
//! they fall in front of. Each falls as the wind leans it onto the first
//! still surface in its way, the one that also decides what the rain wets,
//! so none is ever under a roof, a deck or a crown.

use super::{Batch, Input, pipeline};
use wgpu as gpu;

/// Streaks per square of the view's own size in the hardest rain.
const DENSITY: f32 = 5000.;

pub(super) fn shader() -> String {
    [include_str!("settlement.wgsl"), include_str!("rain.wgsl")].concat()
}

/// The side in metres of the square of ground the streaks repeat over, for
/// a view this wide. Mirrored by `square` in rain.wgsl.
fn square(span: f32) -> f32 {
    (span * 2.).max(16.).log2().ceil().exp2()
}

/// How many streaks fall in the square, for the same number in any view.
pub(super) fn drops(rain: f32, span: f32) -> u32 {
    let views = square(span) / (span * 2.).max(16.);
    (DENSITY * rain * views * views) as u32
}

/// The streaks, with what they read of the camera's group 0.
pub(super) fn batch(
    device: &gpu::Device,
    scene: &gpu::Buffer,
    camera: &[gpu::BindGroupEntry<'_>],
    samples: u32,
) -> Batch {
    let module = device.create_shader_module(gpu::ShaderModuleDescriptor {
        label: Some("rain"),
        source: gpu::ShaderSource::Wgsl(shader().into()),
    });
    let pipeline = pipeline(device, &module, false, Input::Rain, samples);
    let mut entries = vec![gpu::BindGroupEntry {
        binding: 0,
        resource: scene.as_entire_binding(),
    }];
    // The sky pass's frame, the lamps and the rain map.
    let read = camera.iter().filter(|e| [8, 9, 11].contains(&e.binding));
    entries.extend(read.cloned());
    let group = device.create_bind_group(&gpu::BindGroupDescriptor {
        label: Some("rain view"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    });
    Batch { pipeline, group }
}
