//! GPU time of every scene pass the renderer encodes, from timestamps
//! written at each pass's start and end. Passes are named where they are
//! encoded, so a new pass is measured without code here. Readback reuses
//! the probe ring: a frame's stamps are resolved in a later submission and
//! read when mapped, so measuring never waits on the GPU.
use super::{Buffers, FEATURE, Ring, SLOTS};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::VecDeque;

/// Most passes one frame encodes.
const PASSES: u32 = 8;
/// Frames each pass's mean and spread cover.
const WINDOW: usize = 60;

pub(crate) enum Passes {
    /// The device has no timestamp queries.
    Unsupported,
    Measured(Box<Clock>),
}

pub(crate) struct Clock {
    period: f64,
    buffers: [Buffers; SLOTS],
    /// The passes each slot's frame wrote, in query order.
    names: [Vec<&'static str>; SLOTS],
    /// The slot this frame writes, if the ring had one free.
    current: Option<usize>,
    ring: Ring,
    recent: Vec<(&'static str, VecDeque<f64>)>,
}

/// GPU time per scene pass over the last frames drawn.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GpuPasses {
    /// The adapter offers no timestamp queries, so no pass is timed.
    NotMeasured,
    /// Only passes the last measured frame encoded; a skipped pass is absent.
    Measured { passes: Vec<PassTime> },
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct PassTime {
    pub pass: &'static str,
    pub mean_ms: f64,
    /// Standard deviation over the same frames.
    pub spread_ms: f64,
    pub frames: u32,
}

impl Passes {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        if !device.features().contains(FEATURE) {
            return Self::Unsupported;
        }
        Self::Measured(Box::new(Clock {
            period: f64::from(queue.get_timestamp_period()),
            buffers: std::array::from_fn(|_| Buffers::with_pairs(device, PASSES)),
            names: Default::default(),
            current: None,
            ring: Ring::default(),
            recent: Vec::new(),
        }))
    }

    /// Read finished frames and arm a slot for the frame `encoder` records.
    pub(crate) fn begin(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        let Self::Measured(clock) = self else {
            return;
        };
        let Clock {
            period,
            buffers,
            names,
            current,
            ring,
            recent,
        } = &mut **clock;
        let (_, slot) = ring.paint_every(
            1,
            None,
            |_, _| true,
            |mode| device.poll(mode).is_ok(),
            |i, done| buffers[i].resolve_pairs(encoder, done, names[i].len() as u32),
            |i| {
                // Drop passes this frame skipped, so F4 never shows a stale one.
                recent.retain(|(pass, _)| names[i].contains(pass));
                let mut total = None;
                buffers[i].read_pairs(*period, names[i].len(), |p, ns| {
                    let Some(ns) = ns else { return };
                    *total.get_or_insert(0.) += ns;
                    let at = match recent.iter().position(|(n, _)| *n == names[i][p]) {
                        Some(at) => at,
                        None => {
                            recent.push((names[i][p], VecDeque::with_capacity(WINDOW)));
                            recent.len() - 1
                        }
                    };
                    let times = &mut recent[at].1;
                    if times.len() == WINDOW {
                        times.pop_front();
                    }
                    times.push_back(ns);
                })?;
                Ok(total)
            },
        );
        *current = slot.map(|(i, signal)| {
            encoder.on_submitted_work_done(move || signal.written());
            names[i].clear();
            i
        });
    }

    /// Stamps for one pass of the armed frame, named as F4 shows it.
    pub(crate) fn writes(
        &mut self,
        pass: &'static str,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let Self::Measured(clock) = self else {
            return None;
        };
        let i = clock.current?;
        let index = clock.names[i].len() as u32;
        if index == PASSES {
            return None;
        }
        clock.names[i].push(pass);
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &clock.buffers[i].queries,
            beginning_of_pass_write_index: Some(2 * index),
            end_of_pass_write_index: Some(2 * index + 1),
        })
    }

    pub(crate) fn report(&self) -> GpuPasses {
        let Self::Measured(clock) = self else {
            return GpuPasses::NotMeasured;
        };
        let passes = clock
            .recent
            .iter()
            .map(|(pass, times)| {
                let n = times.len() as f64;
                let mean = times.iter().sum::<f64>() / n;
                let variance = times.iter().map(|t| (t - mean).powi(2)).sum::<f64>() / n;
                PassTime {
                    pass,
                    mean_ms: mean / 1e6,
                    spread_ms: variance.sqrt() / 1e6,
                    frames: times.len() as u32,
                }
            })
            .collect();
        GpuPasses::Measured { passes }
    }
}
