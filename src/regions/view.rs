//! Non-blocking view of a package on the viewer's own graphics device.
use super::{Cache, Key, Renderer, SIDE, Scene, start};
use crate::Camera;
use glam::DVec2;
use serde::Serialize;

const PINS: &[[f64; 2]] = &[];
pub(crate) const MAX_MISSING: usize = {
    // `follow` clamps prefetch with `.min(limit)` before calling `focus`:
    // at most two rings around the camera cell, with no extra cells from pins.
    assert!(super::PREFETCH_LIMIT < (2 * SIDE) as f32);
    assert!(PINS.is_empty());
    5 * 5
};

#[derive(Serialize)]
pub(crate) struct Status {
    pub side: i32,
    pub cells: i32,
    pub revision: i64,
    pub requested: [f32; 2],
    pub resident: Vec<Key>,
    pub missing: Vec<Key>,
    pub pending: Option<Key>,
    pub published: u64,
    pub discarded: u64,
    pub evicted: u64,
    pub gpu_bytes: u64,
    pub peak_resident: usize,
    pub peak_gpu_bytes: u64,
    pub uncovered_frames: u64,
    pub covered: bool,
    pub ready: bool,
}

impl Cache {
    pub(crate) fn side(&self) -> i32 {
        self.side
    }

    pub(crate) fn take_overview(&mut self) -> Option<(usize, Vec<u8>)> {
        self.overview
            .take()
            .map(|pixels| (self.side as usize / super::large::STEP, pixels))
    }

    pub(crate) fn scene(&self) -> &impl Scene {
        &self.window
    }

    pub(crate) fn fixed_geometry_bytes(&self) -> u64 {
        self.window.fixed.iter().map(super::Page::bytes).sum()
    }

    pub(crate) fn stage(&mut self, deadline: std::time::Instant) -> Result<(), String> {
        self.worker.stage(Some(deadline))
    }

    /// The request includes a prefetch margin. Crossing a cell edge need
    /// not hold the image while the far strip loads, provided no missing
    /// parcel can contribute geometry or cast a shadow in this view.
    pub(crate) fn follow(
        &mut self,
        renderer: &Renderer,
        mut camera: Camera,
        previous: Option<&Status>,
        region_bytes: Option<&mut u64>,
    ) -> Result<(Status, Option<Camera>), String> {
        let at = DVec2::from(camera.target.map(f64::from));
        let radius = f64::from(camera.region_radius(self.window.bounds));
        // A below-datum receiver can extend the shadow footprint. Trim
        // speculative prefetch, never coverage or the two-ring limit.
        let limit = f64::from(super::PREFETCH_LIMIT);
        let prefetch = (radius + 8.).min(limit);
        if radius > limit {
            return Err("view exceeds the region prefetch margin".into());
        }
        self.focus(at, PINS.to_vec(), prefetch)?;
        self.pump(Some(renderer), region_bytes)?;
        let missing: Vec<_> = self.missing().collect();
        let covered = missing.iter().all(|&key| {
            let min = start(self.side, key);
            let max = min + DVec2::splat(f64::from(SIDE));
            (at - at.clamp(min, max)).abs().max_element() > radius
        });
        let shown = if covered {
            camera.target_y = self.grid(at)?.1.height(at) as f32;
            Some(camera)
        } else {
            None
        };
        let gpu_bytes: u64 = self.window.pages().map(super::Page::bytes).sum();
        Ok((
            Status {
                side: self.side,
                cells: self.side / SIDE,
                revision: self.revision,
                requested: camera.target,
                resident: self.window.residents.keys().copied().collect(),
                missing,
                pending: self.worker.pending.map(|(key, _)| key),
                published: self.published,
                discarded: self.discarded,
                evicted: self.evicted,
                gpu_bytes,
                peak_resident: self
                    .window
                    .residents
                    .len()
                    .max(previous.map_or(0, |p| p.peak_resident)),
                peak_gpu_bytes: gpu_bytes.max(previous.map_or(0, |p| p.peak_gpu_bytes)),
                uncovered_frames: previous.map_or(0, |p| p.uncovered_frames) + u64::from(!covered),
                covered,
                ready: self.settled(),
            },
            shown,
        ))
    }
}
