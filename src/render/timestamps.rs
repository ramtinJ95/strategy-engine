//! GPU timestamps: sparse offscreen UI pass probes, and the scene pass
//! clock in `passes`. Neither covers presentation. No callbacks capture the
//! renderer or reach back into simulation state.
use super::Renderer;
use schemars::JsonSchema;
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

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum GpuSample {
    Unsupported,
    NotSampled,
    Pending,
    Dropped,
    MapError,
    Invalid,
    Ready { ui_ns: f64 },
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Probes {
    Disabled,
    Unsupported,
    Enabled(Box<Sampler>),
}

#[derive(Serialize, JsonSchema)]
pub struct Sampler {
    #[serde(skip)]
    period: f64,
    #[serde(skip)]
    buffers: [Buffers; SLOTS],
    #[serde(flatten)]
    ring: Ring,
}

struct Buffers {
    /// Shared by every slot of a ring; this slot's stamps start at `first`.
    queries: wgpu::QuerySet,
    first: u32,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
}

impl Buffers {
    /// Every slot of a ring, each with room for `pairs` start and end
    /// stamps. They share one query set: Metal backs each with a counter
    /// sample buffer, and a process may hold only a few at once.
    fn ring(device: &wgpu::Device, pairs: u32) -> [Self; SLOTS] {
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("GPU probe"),
            ty: wgpu::QueryType::Timestamp,
            count: 2 * pairs * SLOTS as u32,
        });
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("GPU probe"),
                size: BYTES * u64::from(pairs),
                usage,
                mapped_at_creation: false,
            })
        };
        std::array::from_fn(|i| Self {
            queries: queries.clone(),
            first: 2 * pairs * i as u32,
            resolve: buffer(Usage::QUERY_RESOLVE | Usage::COPY_SRC),
            read: buffer(Usage::MAP_READ | Usage::COPY_DST),
        })
    }

    /// Stamps around one pass, as the `pair`th of this slot.
    fn writes(&self, pair: u32) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(self.first + 2 * pair),
            end_of_pass_write_index: Some(self.first + 2 * pair + 1),
        }
    }

    fn resolve(&self, encoder: &mut wgpu::CommandEncoder, signal: Signal) {
        self.resolve_pairs(encoder, signal, 1);
    }

    /// Resolve only the pairs written, then map them for reading.
    fn resolve_pairs(&self, encoder: &mut wgpu::CommandEncoder, signal: Signal, pairs: u32) {
        if pairs != 0 {
            encoder.resolve_query_set(
                &self.queries,
                self.first..self.first + 2 * pairs,
                &self.resolve,
                0,
            );
            let bytes = BYTES * u64::from(pairs);
            encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, bytes);
        }
        encoder.map_buffer_on_submit(&self.read, wgpu::MapMode::Read, .., move |result| {
            signal.mapped(result.is_ok());
        });
    }

    fn read_ns(&self, period: f64) -> Result<Option<f64>, ()> {
        let mut first = None;
        self.read_pairs(period, 1, |_, ns| first = ns)?;
        Ok(first)
    }

    /// Each written pair's duration in order; None where it is invalid.
    fn read_pairs(
        &self,
        period: f64,
        pairs: usize,
        mut each: impl FnMut(usize, Option<f64>),
    ) -> Result<(), ()> {
        let bytes = self.read.slice(..).get_mapped_range().map_err(|_| ())?;
        for (i, pair) in bytes
            .as_chunks::<{ BYTES as usize }>()
            .0
            .iter()
            .take(pairs)
            .enumerate()
        {
            each(i, ui_ns(pair, period));
        }
        drop(bytes);
        self.read.unmap();
        Ok(())
    }
}

fn ui_ns(bytes: &[u8], period: f64) -> Option<f64> {
    let [start, end] = bytemuck::pod_read_unaligned::<[u64; 2]>(bytes);
    if start == 0 || end <= start {
        return None;
    }
    let ns = (end - start) as f64 * period;
    (ns.is_finite() && ns > 0.).then_some(ns)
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
        // The opt-in also times every scene pass, without F4 open.
        let mut renderer = Renderer::offscreen(FEATURE)?;
        if enabled {
            renderer.passes.always();
        }
        let probes = Self::inactive(enabled, renderer.device.features()).unwrap_or_else(|| {
            Self::Enabled(Box::new(Sampler {
                period: f64::from(renderer.queue.get_timestamp_period()),
                buffers: Buffers::ring(&renderer.device, 1),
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
        serial: Option<u64>,
        join: impl FnMut(u64, GpuSample) -> bool,
    ) -> (
        Option<wgpu::RenderPassTimestampWrites<'_>>,
        Option<GpuSample>,
    ) {
        let s = match self {
            Self::Disabled => return (None, None),
            Self::Unsupported => return (None, Some(GpuSample::Unsupported)),
            Self::Enabled(s) => s,
        };
        let (status, slot) = s.ring.paint(
            serial,
            join,
            |mode| device.poll(mode).is_ok(),
            |i, done| s.buffers[i].resolve(encoder, done),
            |i| s.buffers[i].read_ns(s.period),
        );
        let writes = slot.map(|(i, signal)| {
            encoder.on_submitted_work_done(move || signal.written());
            s.buffers[i].writes(0)
        });
        (writes, Some(status))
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

#[derive(Default, Serialize, JsonSchema)]
struct Ring {
    #[serde(skip)]
    slots: [Signal; SLOTS],
    // Only paints submitted during a CPU recording have a join target.
    #[serde(skip)]
    serials: [Option<u64>; SLOTS],
    paints: u64,
    submitted: u64,
    pending: usize,
    completed: u64,
    dropped: u64,
    late_dropped: u64,
    invalid: u64,
    map_errors: u64,
    poll_errors: u64,
}

impl Ring {
    fn paint(
        &mut self,
        serial: Option<u64>,
        join: impl FnMut(u64, GpuSample) -> bool,
        poll: impl FnOnce(wgpu::PollType) -> bool,
        resolve: impl FnMut(usize, Signal),
        read: impl FnMut(usize) -> Result<Option<f64>, ()>,
    ) -> (GpuSample, Option<(usize, Signal)>) {
        self.paints += 1;
        self.collect(join, poll, resolve, read);
        if !self.paints.is_multiple_of(EVERY) {
            return (GpuSample::NotSampled, None);
        }
        self.arm(serial)
    }

    /// Resolve written slots into `resolve`'s encoder and read mapped ones.
    /// Ready slots are read in index order, not submission order.
    fn collect(
        &mut self,
        mut join: impl FnMut(u64, GpuSample) -> bool,
        poll: impl FnOnce(wgpu::PollType) -> bool,
        mut resolve: impl FnMut(usize, Signal),
        mut read: impl FnMut(usize) -> Result<Option<f64>, ()>,
    ) {
        if self.pending == 0 {
            return;
        }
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
                    let result = if state == MAPPED
                        && let Ok(ns) = read(i)
                    {
                        slot.0.store(FREE, Release);
                        if let Some(ui_ns) = ns {
                            self.completed += 1;
                            GpuSample::Ready { ui_ns }
                        } else {
                            self.invalid += 1;
                            GpuSample::Invalid
                        }
                    } else {
                        // A failed map is not safe to read, unmap or re-arm.
                        self.map_errors += 1;
                        slot.0.store(RETIRED, Release);
                        GpuSample::MapError
                    };
                    if let Some(id) = self.serials[i].take()
                        && !join(id, result)
                    {
                        self.late_dropped += 1;
                    }
                }
                _ => {}
            }
        }
    }

    /// A free slot for the next submission, if any.
    fn arm(&mut self, serial: Option<u64>) -> (GpuSample, Option<(usize, Signal)>) {
        let Some(i) = self.slots.iter().position(|s| s.0.load(Acquire) == FREE) else {
            self.dropped += 1;
            return (GpuSample::Dropped, None);
        };
        self.pending += 1;
        self.submitted += 1;
        self.serials[i] = serial;
        self.slots[i].0.store(PENDING, Release);
        (GpuSample::Pending, Some((i, self.slots[i].clone())))
    }
}

mod passes;
#[cfg(test)]
mod tests;

pub(crate) use passes::Passes;
pub use passes::ScenePass;
#[cfg(feature = "viewer")]
pub use passes::{GpuPasses, PassRun};
