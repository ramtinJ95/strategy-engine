//! Samples per pixel of the camera and water passes. The renderer asks
//! for 8 where the adapter can store and resolve that many for its colour
//! and depth formats, and otherwise runs the 4 every WebGPU device offers.
//! The count is chosen once per device and reported, never assumed.

use super::{COLOR, DEPTH};
use serde::Serialize;
use wgpu as gpu;

/// The count asked for: at 4 a high-contrast edge steps in quarter
/// coverage; 8 halves each step, so edges crawl a third less in motion.
pub(crate) const PREFERRED: u32 = 8;
/// Every WebGPU device multisamples its renderable formats at 4.
const BASELINE: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Multisample {
    pub samples: u32,
    /// Why the device runs fewer than the preferred samples.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<&'static str>,
}

impl Multisample {
    /// A no-op test device has no adapter to ask.
    #[cfg(test)]
    pub(crate) const NOOP: Self = Self::baseline("no-op device");

    const fn baseline(why: &'static str) -> Self {
        Self {
            samples: BASELINE,
            fallback: Some(why),
        }
    }

    /// The most samples up to `PREFERRED` that both target formats store,
    /// and the colour resolves, on this adapter and device.
    pub(crate) fn choose(adapter: &gpu::Adapter, device: &gpu::Device) -> Self {
        let specific = super::MULTISAMPLE_FEATURES;
        let supports = |format| {
            adapter
                .get_texture_format_features(format)
                .flags
                .sample_count_supported(PREFERRED)
        };
        let resolves = adapter
            .get_texture_format_features(COLOR)
            .flags
            .contains(gpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE);
        let fallback = if !device.features().contains(specific) {
            Some("the device has no adapter-specific format features")
        } else if !supports(COLOR) || !resolves {
            Some("the adapter has no 8x colour target")
        } else if !supports(DEPTH) {
            Some("the adapter has no 8x depth target")
        } else {
            None
        };
        fallback.map_or(
            Self {
                samples: PREFERRED,
                fallback: None,
            },
            Self::baseline,
        )
    }

    /// One line for F4 and the console.
    #[cfg(feature = "viewer")]
    pub fn label(self) -> String {
        match self.fallback {
            None => format!("MSAA {}x", self.samples),
            Some(why) => format!("MSAA {}x ({PREFERRED}x off: {why})", self.samples),
        }
    }
}

/// The standard sample positions (Direct3D, Metal and Vulkan agree) in
/// sixteenths of a pixel from its centre, for passes that need each
/// sample's own depth.
pub(super) fn positions(samples: u32) -> &'static [[i8; 2]] {
    match samples {
        4 => &[[-2, -6], [6, -2], [-6, 2], [2, 6]],
        8 => &[
            [1, -3],
            [-1, 3],
            [5, 1],
            [-3, -5],
            [-5, 5],
            [-7, -1],
            [3, 7],
            [7, -7],
        ],
        n => panic!("no standard positions for {n} samples"),
    }
}
