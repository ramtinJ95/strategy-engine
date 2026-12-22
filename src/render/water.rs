//! Water drawn over the solid scene it covers. Light from the bed fades
//! with the metres of water along each view ray, read from the solid
//! pass's depth, so every bank, pool, pier or wading body follows the same
//! rule. The water pass blends this over the bed it already holds.

use super::{Batch, Input, pipeline};
use wgpu as gpu;

/// The settlement shader with its surface fragment kept as a helper, so
/// `shade` itself and every solid pixel stay untouched.
pub(super) fn shader() -> String {
    let (common, lighting) = include_str!("settlement.wgsl")
        .split_once("@fragment fn shade(s: Surface) -> @location(0) vec4f {")
        .expect("settlement fragment entry");
    [
        common,
        "fn lit_surface(s: Surface) -> vec4f {",
        lighting,
        &format!("const WATER_EXTINCTION = {EXTINCTION:?};\n"),
        include_str!("water.wgsl"),
    ]
    .concat()
}

/// Light lost per metre of water along the view ray: a silty river, where
/// a hand's depth shows its bed and an arm's length hides it.
pub(super) const EXTINCTION: f32 = 2.5;

/// The water's alpha is what it hides of the bed. The target's alpha stays opaque.
pub(super) const BLEND: gpu::BlendState = gpu::BlendState {
    color: gpu::BlendComponent {
        src_factor: gpu::BlendFactor::SrcAlpha,
        dst_factor: gpu::BlendFactor::OneMinusSrcAlpha,
        operation: gpu::BlendOperation::Add,
    },
    alpha: gpu::BlendComponent {
        src_factor: gpu::BlendFactor::Zero,
        dst_factor: gpu::BlendFactor::One,
        operation: gpu::BlendOperation::Add,
    },
};

/// Group 1 of the water pipeline: the target's multisampled depth.
pub(super) fn bed(
    device: &gpu::Device,
    pipeline: &gpu::RenderPipeline,
    depth: &gpu::TextureView,
) -> gpu::BindGroup {
    device.create_bind_group(&gpu::BindGroupDescriptor {
        label: Some("water bed"),
        layout: &pipeline.get_bind_group_layout(1),
        entries: &[gpu::BindGroupEntry {
            binding: 0,
            resource: gpu::BindingResource::TextureView(depth),
        }],
    })
}

/// The water pipeline with the camera's group 0: same uniform, sun and sky maps and atlas.
pub(super) fn batch(
    device: &gpu::Device,
    scene: &gpu::Buffer,
    camera: &[gpu::BindGroupEntry<'_>],
) -> Batch {
    let module = device.create_shader_module(gpu::ShaderModuleDescriptor {
        label: Some("water"),
        source: gpu::ShaderSource::Wgsl(shader().into()),
    });
    let pipeline = pipeline(device, &module, false, Input::Water);
    let group = device.create_bind_group(&gpu::BindGroupDescriptor {
        label: Some("camera view"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            &[gpu::BindGroupEntry {
                binding: 0,
                resource: scene.as_entire_binding(),
            }],
            camera,
        ]
        .concat(),
    });
    Batch { pipeline, group }
}
