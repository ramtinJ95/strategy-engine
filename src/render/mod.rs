//! Shared drawing path for native viewports and offscreen captures.
mod atlas;
mod buffers;
mod camera;
mod capture;
mod context;
// The headless build draws captures with every effect on.
#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
mod effects;
mod frame;
mod lamps;
mod mesh;
mod multisample;
mod passes;
mod rain;
mod shaders;
mod smoke;
#[cfg(test)]
mod tests;
// The renderer times its passes in every build; only the viewer reads them.
#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
pub(crate) mod timestamps;
mod trees;
mod visibility;
mod water;

use crate::Part;
pub use atlas::{AtlasStats, finish_code};
#[cfg(any(feature = "viewer", test))]
pub(crate) use buffers::Geometry;
pub use buffers::StaticUpload;
pub(crate) use buffers::{Page, RegionMeshes, Scene};
pub use camera::{Camera, PickCamera};
pub use capture::Capture;
#[cfg(feature = "viewer")]
pub(crate) use context::texture;
pub(crate) use context::{Renderer, Target};
#[cfg(feature = "viewer")]
pub use effects::{EFFECTS, Effect, Effects, Skips};
pub(crate) use frame::Frame;
pub use lamps::LampStats;
#[cfg(feature = "viewer")]
pub(crate) use mesh::BLOCK_FACES;
use mesh::Mesh;
#[cfg(test)]
pub(crate) use mesh::measure_vehicle;
pub(crate) use mesh::{Load, Rigid, Walker};
pub use multisample::Multisample;
pub use passes::{DrawStats, SkyDraws, StaticTriangles};
pub use timestamps::ScenePass;
use wgpu as gpu;

const COLOR: gpu::TextureFormat = gpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH: gpu::TextureFormat = gpu::TextureFormat::Depth32Float;
/// Device features a renderer asks for where the adapter has them: the
/// adapter's own sample counts beyond WebGPU's guaranteed 4.
pub const MULTISAMPLE_FEATURES: gpu::Features =
    gpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
const SHADOW_SIDE: u32 = 2048;
/// Texels on a side of the sky pass's top-down map.
const SKY_SIDE: u32 = 1024;
/// Sky-map texel, in metres, at which `sky_visibility` has faded to
/// nothing: the pass is skipped from here out.
const SKY_FADED_TEXEL: f32 = 0.6;
const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Presentation seconds wrap here. Every surface motion cycle in the shaders
/// and every rotor's turn divides it, so the wrap is seamless.
pub(crate) const MOTION_PERIOD: f64 = 1024.;

#[cfg(test)]
thread_local! {
    pub(crate) static SUBMITTED_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn submitted_bytes(n: usize) {
    SUBMITTED_BYTES.set(SUBMITTED_BYTES.get() + n as u64);
}

#[cfg(feature = "viewer")]
pub(crate) fn pick_sites<'a>(
    sites: impl Iterator<Item = (&'a String, &'a crate::PlacedSite)>,
    ray: crate::geometry::Cast,
    cutaway: Option<&str>,
) -> Option<(String, Part)> {
    Mesh::pick_sites(sites, ray, cutaway)
}

pub(crate) fn pick(
    world: &crate::World,
    ray: crate::geometry::Cast,
    cutaway: Option<&str>,
) -> Option<(String, Part)> {
    Mesh::pick(world, ray, cutaway)
}
