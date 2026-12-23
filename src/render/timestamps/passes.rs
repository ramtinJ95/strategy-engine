//! GPU time of every scene pass the renderer encodes, from timestamps
//! written at each pass's start and end. Readback reuses the probe ring: a
//! frame's stamps are resolved in a later submission and read when mapped,
//! so measuring never waits on the GPU. Frames are timed only while someone
//! reads the figures (F4 open, or the offscreen probe opt-in).
use super::{Buffers, FEATURE, Ring, SLOTS};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::VecDeque;

/// A scene pass the renderer encodes, each at most once a frame, named as
/// F4 and `gpu_status` show it. A frame that redraws the still sky map
/// encodes both sky passes.
#[derive(Clone, Copy, Debug, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScenePass {
    Shadow,
    /// The sky map's still geometry, kept between redraws while it holds.
    SkyStill,
    /// The still geometry seen along the leaning rain, kept the same way.
    RainStill,
    /// A copy of the still map with this frame's movers over it.
    SkyMovers,
    Camera,
    Water,
}

impl ScenePass {
    /// In encoding order.
    pub const ALL: [Self; 6] = [
        Self::Shadow,
        Self::SkyStill,
        Self::RainStill,
        Self::SkyMovers,
        Self::Camera,
        Self::Water,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Shadow => "shadow",
            Self::SkyStill => "sky_still",
            Self::RainStill => "rain_still",
            Self::SkyMovers => "sky_movers",
            Self::Camera => "camera",
            Self::Water => "water",
        }
    }
}

impl std::fmt::Display for ScenePass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Frames each pass's mean and spread cover.
const WINDOW: usize = 60;

pub(crate) enum Passes {
    /// The device has no timestamp queries.
    Unsupported,
    Measured(Box<Clock>),
}

pub(crate) struct Clock {
    period: f64,
    /// Room for one pair per pass, so every pass a frame encodes is timed.
    /// Made when timing first starts, so an untimed renderer holds none.
    buffers: Option<[Buffers; SLOTS]>,
    /// Each slot's frame: its number, and the passes it wrote in query order.
    frames: [(u64, Vec<ScenePass>); SLOTS],
    /// The slot this frame writes, if timing is on and the ring had one free.
    current: Option<usize>,
    ring: Ring,
    /// Frames armed so far, numbered in submission order.
    armed: u64,
    /// The newest frame applied; an older one finishing later is dropped.
    applied: u64,
    /// The first frame of the current run. Earlier frames are discarded.
    since: u64,
    /// The offscreen probe opt-in keeps timing on.
    always: bool,
    /// F4 is open.
    shown: bool,
    /// Each pass's last runs since the restart.
    recent: Vec<(ScenePass, VecDeque<f64>)>,
    /// The passes the newest applied frame encoded.
    newest: Vec<ScenePass>,
}

/// GPU time per scene pass over the last frames drawn.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GpuPasses {
    /// The adapter offers no timestamp queries, so no pass is timed.
    NotMeasured,
    /// Passes are timed only while F4 is open or `STRATEGY_GPU_PROBES=1`.
    Off,
    /// Every scene pass, in encoding order.
    Measured { passes: Vec<PassTime> },
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct PassTime {
    pub pass: ScenePass,
    #[serde(flatten)]
    pub run: PassRun,
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PassRun {
    /// The newest frame timed encoded it. Mean and spread cover its last
    /// `frames` runs.
    Ran {
        mean_ms: f64,
        spread_ms: f64,
        frames: u32,
    },
    /// The newest frame timed skipped it: its effect is off, or (the still
    /// sky map) its last image still holds.
    NotRun,
}

impl Passes {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        if !device.features().contains(FEATURE) {
            return Self::Unsupported;
        }
        Self::Measured(Box::new(Clock {
            period: f64::from(queue.get_timestamp_period()),
            buffers: None,
            frames: Default::default(),
            current: None,
            ring: Ring::default(),
            armed: 0,
            applied: 0,
            since: 1,
            always: false,
            shown: false,
            recent: Vec::new(),
            newest: Vec::new(),
        }))
    }

    /// Time every frame from now on, whatever F4 shows.
    pub(crate) fn always(&mut self) {
        if let Self::Measured(clock) = self {
            clock.always = true;
        }
    }

    /// Whether F4 is open. Closing it stops timing unless `always`.
    pub(crate) fn show(&mut self, shown: bool) {
        if let Self::Measured(clock) = self
            && clock.shown != shown
        {
            clock.shown = shown;
            clock.restart();
        }
    }

    /// Forget figures and in-flight frames, when the shown scene changes.
    pub(crate) fn restart(&mut self) {
        if let Self::Measured(clock) = self {
            clock.restart();
        }
    }

    /// Whether any timed frame is still in flight.
    pub(crate) fn pending(&self) -> bool {
        matches!(self, Self::Measured(clock) if clock.ring.pending != 0)
    }

    /// Resolve written frames into `encoder` and apply mapped ones, oldest
    /// first. Returns whether `encoder` has work to submit.
    pub(crate) fn collect(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> bool {
        let Self::Measured(clock) = self else {
            return false;
        };
        let Clock {
            period,
            buffers: Some(buffers),
            frames,
            ring,
            ..
        } = &mut **clock
        else {
            return false;
        };
        let mut resolved = false;
        let mut ready = Vec::new();
        ring.collect(
            |_, _| true,
            |mode| device.poll(mode).is_ok(),
            |i, done| {
                buffers[i].resolve_pairs(encoder, done, frames[i].1.len() as u32);
                resolved = true;
            },
            |i| {
                let mut times = Vec::with_capacity(frames[i].1.len());
                let mut total = None;
                buffers[i].read_pairs(*period, frames[i].1.len(), |_, ns| {
                    times.push(ns);
                    if let Some(ns) = ns {
                        *total.get_or_insert(0.) += ns;
                    }
                })?;
                ready.push((frames[i].0, frames[i].1.clone(), times));
                Ok(total)
            },
        );
        ready.sort_by_key(|(number, ..)| *number);
        for (number, passes, times) in ready {
            clock.apply(number, &passes, &times);
        }
        resolved
    }

    /// Arm a slot for the frame `encoder` records, if timing is on.
    pub(crate) fn arm(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        let Self::Measured(clock) = self else {
            return;
        };
        clock.current = None;
        if !(clock.always || clock.shown) {
            return;
        }
        clock
            .buffers
            .get_or_insert_with(|| Buffers::ring(device, ScenePass::ALL.len() as u32));
        if let (_, Some((i, signal))) = clock.ring.arm(None) {
            encoder.on_submitted_work_done(move || signal.written());
            clock.armed += 1;
            clock.frames[i] = (clock.armed, Vec::with_capacity(ScenePass::ALL.len()));
            clock.current = Some(i);
        }
    }

    /// Stamps for one pass of the armed frame. Each pass is encoded at
    /// most once a frame, so every one has a pair.
    pub(crate) fn writes(
        &mut self,
        pass: ScenePass,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let Self::Measured(clock) = self else {
            return None;
        };
        let i = clock.current?;
        let written = &mut clock.frames[i].1;
        assert!(
            !written.contains(&pass),
            "{pass:?} encoded twice in a frame"
        );
        let pair = written.len() as u32;
        written.push(pass);
        Some(clock.buffers.as_ref()?[i].writes(pair))
    }

    pub(crate) fn report(&self) -> GpuPasses {
        let Self::Measured(clock) = self else {
            return GpuPasses::NotMeasured;
        };
        if !(clock.always || clock.shown) {
            return GpuPasses::Off;
        }
        // Every pass in encoding order, so the rows never move.
        let passes = ScenePass::ALL
            .iter()
            .map(|pass| {
                let times = clock.recent.iter().find(|(p, _)| p == pass);
                let run = match times {
                    Some((_, times)) if clock.newest.contains(pass) => ran(times),
                    _ => PassRun::NotRun,
                };
                PassTime { pass: *pass, run }
            })
            .collect();
        GpuPasses::Measured { passes }
    }
}

/// Mean and spread of a pass's last runs.
fn ran(times: &VecDeque<f64>) -> PassRun {
    let n = times.len() as f64;
    let mean = times.iter().sum::<f64>() / n;
    let variance = times.iter().map(|t| (t - mean).powi(2)).sum::<f64>() / n;
    PassRun::Ran {
        mean_ms: mean / 1e6,
        spread_ms: variance.sqrt() / 1e6,
        frames: times.len() as u32,
    }
}

impl Clock {
    fn restart(&mut self) {
        self.since = self.armed + 1;
        self.recent.clear();
        self.newest.clear();
    }

    /// One finished frame's pass times, in the order it wrote them.
    fn apply(&mut self, number: u64, passes: &[ScenePass], times: &[Option<f64>]) {
        if number < self.since || number <= self.applied {
            return;
        }
        self.applied = number;
        // A pass this frame skipped reports as not run, never stale time.
        self.newest = passes.to_vec();
        for (&pass, ns) in passes.iter().zip(times) {
            let Some(ns) = *ns else { continue };
            let at = match self.recent.iter().position(|(p, _)| *p == pass) {
                Some(at) => at,
                None => {
                    self.recent.push((pass, VecDeque::with_capacity(WINDOW)));
                    self.recent.len() - 1
                }
            };
            let times = &mut self.recent[at].1;
            if times.len() == WINDOW {
                times.pop_front();
            }
            times.push_back(ns);
        }
    }
}
