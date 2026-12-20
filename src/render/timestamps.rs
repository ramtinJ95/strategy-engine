//! Sparse offscreen UI pass probes. The driver reports health, not timings.
//! No callbacks capture the renderer or reach back into simulation state.
use super::Renderer;
use serde::Serialize;
use std::sync::{
    Arc,
    atomic::{
        AtomicU8,
        Ordering::{Acquire, Release},
    },
};
use wgpu::{BufferUsages as Usage, Features};

const SLOTS: usize = 8;
const EVERY: u64 = 8; // Actual UI paints, independent of display frames and ticks.
const BYTES: u64 = 2 * wgpu::QUERY_SIZE as u64;
const FEATURE: Features = Features::TIMESTAMP_QUERY;

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum Probes {
    Disabled,
    Unsupported,
    Enabled(Box<Sampler>),
}

#[derive(Serialize)]
pub(crate) struct Sampler {
    #[serde(skip)]
    buffers: [Buffers; SLOTS],
    #[serde(flatten)]
    ring: Ring,
}

struct Buffers {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
}

impl Buffers {
    fn new(device: &wgpu::Device) -> Self {
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("GPU probe"),
                size: BYTES,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("UI probe"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolve: buffer(Usage::QUERY_RESOLVE | Usage::COPY_SRC),
            read: buffer(Usage::MAP_READ | Usage::COPY_DST),
        }
    }

    fn resolve(&self, encoder: &mut wgpu::CommandEncoder, signal: Signal) {
        encoder.resolve_query_set(&self.queries, 0..2, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, BYTES);
        encoder.map_buffer_on_submit(&self.read, wgpu::MapMode::Read, .., move |result| {
            signal.mapped(result.is_ok());
        });
    }

    fn valid(&self) -> Result<bool, ()> {
        let bytes = self.read.slice(..).get_mapped_range().map_err(|_| ())?;
        let valid = valid_pair(&bytes);
        drop(bytes);
        self.read.unmap();
        Ok(valid)
    }
}

fn valid_pair(bytes: &[u8]) -> bool {
    let [start, end] = bytemuck::pod_read_unaligned::<[u64; 2]>(bytes);
    start != 0 && end > start
}

fn parse_flag(flag: Result<String, std::env::VarError>) -> Result<bool, String> {
    match flag.as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("0") => Ok(false),
        Ok("1") => Ok(true),
        _ => Err("STRATEGY_GPU_PROBES must be 0 or 1".into()),
    }
}

impl Probes {
    pub(crate) fn requested() -> Result<bool, String> {
        parse_flag(std::env::var("STRATEGY_GPU_PROBES"))
    }

    pub(crate) fn open(enabled: bool) -> Result<(Renderer, Self), String> {
        let features = if enabled { FEATURE } else { Features::empty() };
        let renderer = Renderer::offscreen(features)?;
        let probes = Self::inactive(enabled, renderer.device.features()).unwrap_or_else(|| {
            Self::Enabled(Box::new(Sampler {
                buffers: std::array::from_fn(|_| Buffers::new(&renderer.device)),
                ring: Ring::default(),
            }))
        });
        Ok((renderer, probes))
    }

    fn inactive(enabled: bool, granted: Features) -> Option<Self> {
        if !enabled {
            Some(Self::Disabled)
        } else if !granted.contains(FEATURE) {
            Some(Self::Unsupported)
        } else {
            None
        }
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let Self::Enabled(s) = self else { return None };
        let (i, signal) = s.ring.paint(
            |mode| device.poll(mode).is_ok(),
            |i, done| s.buffers[i].resolve(encoder, done),
            |i| s.buffers[i].valid(),
        )?;
        encoder.on_submitted_work_done(move || signal.written());
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &s.buffers[i].queries,
            beginning_of_pass_write_index: Some(0),
            end_of_pass_write_index: Some(1),
        })
    }
}

const FREE: u8 = 0;
const PENDING: u8 = 1;
const WRITTEN: u8 = 2;
const MAPPED: u8 = 3;
const FAILED: u8 = 4;
const RETIRED: u8 = 5;

#[derive(Clone, Default)]
struct Signal(Arc<AtomicU8>);

impl Signal {
    fn written(self) {
        self.0.store(WRITTEN, Release);
    }

    fn mapped(self, success: bool) {
        self.0.store(if success { MAPPED } else { FAILED }, Release);
    }
}

#[derive(Default, Serialize)]
struct Ring {
    #[serde(skip)]
    slots: [Signal; SLOTS],
    paints: u64,
    submitted: u64,
    pending: usize,
    completed: u64,
    dropped: u64,
    invalid: u64,
    map_errors: u64,
    poll_errors: u64,
}

impl Ring {
    fn paint(
        &mut self,
        poll: impl FnOnce(wgpu::PollType) -> bool,
        mut resolve: impl FnMut(usize, Signal),
        mut valid: impl FnMut(usize) -> Result<bool, ()>,
    ) -> Option<(usize, Signal)> {
        self.paints += 1;
        if self.pending != 0 {
            if !poll(wgpu::PollType::Poll) {
                self.poll_errors += 1;
            }
            for (i, slot) in self.slots.iter().enumerate() {
                let state = slot.0.load(Acquire);
                match state {
                    // Metal can return stale end stamps if resolved in the writing submission.
                    WRITTEN => {
                        slot.0.store(PENDING, Release);
                        resolve(i, slot.clone());
                    }
                    MAPPED | FAILED => {
                        self.pending -= 1;
                        if state == MAPPED
                            && let Ok(ok) = valid(i)
                        {
                            self.completed += u64::from(ok);
                            self.invalid += u64::from(!ok);
                            slot.0.store(FREE, Release);
                        } else {
                            // A failed map is not safe to read, unmap or re-arm.
                            self.map_errors += 1;
                            slot.0.store(RETIRED, Release);
                        }
                    }
                    _ => {}
                }
            }
        }
        if !self.paints.is_multiple_of(EVERY) {
            return None;
        }
        let Some(i) = self.slots.iter().position(|s| s.0.load(Acquire) == FREE) else {
            self.dropped += 1;
            return None;
        };
        self.pending += 1;
        self.submitted += 1;
        self.slots[i].0.store(PENDING, Release);
        Some((i, self.slots[i].clone()))
    }
}

#[cfg(test)]
mod tests;
