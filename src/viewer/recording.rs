//! Caller-side timings only. No reads of the recording clock on the disabled path.
use crate::render::timestamps::GpuSample;
use serde::{Serialize, Serializer};
use std::{collections::VecDeque, time::Instant};

const CAPACITY: usize = 240;

#[derive(Default, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ProfileSample")]
pub(super) struct Sample {
    serial: u64,
    ticks: Option<[u64; 2]>,
    pub throttle_ns: u64,
    pub update_ns: u64,
    /// Caller nanoseconds in accepted simulation step batches. Subset of update_ns; do not sum.
    step_ns: u64,
    pub prepare_ns: u64,
    scene_ns: u64,
    pub ui_ns: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu: Option<GpuSample>,
}

#[derive(Default)]
pub(crate) struct Recorder {
    pub serial: u64,
    pub overrun: u64,
    samples: VecDeque<Sample>,
    current: Sample,
    clock: Option<fn() -> Instant>,
    last: Option<Instant>,
}

impl Recorder {
    pub fn start(&mut self, clock: fn() -> Instant) {
        self.samples = VecDeque::with_capacity(CAPACITY);
        self.overrun = 0;
        self.clock = Some(clock);
    }

    pub fn stop(&mut self) {
        self.clock = None;
    }

    pub fn active_serial(&self) -> Option<u64> {
        self.clock.map(|_| self.serial)
    }

    pub fn join(&mut self, serial: u64, result: GpuSample) -> bool {
        if self.clock.is_none() {
            return false; // Stop freezes pending samples too.
        }
        let Ok(i) = self.samples.binary_search_by_key(&serial, |p| p.serial) else {
            return false; // Evicted or cleared by a new recording.
        };
        debug_assert_eq!(self.samples[i].gpu, Some(GpuSample::Pending));
        self.samples[i].gpu = Some(result);
        true
    }

    pub fn read(&self, after: u64) -> Samples<'_> {
        Samples {
            records: &self.samples,
            after,
        }
    }

    pub fn begin(&mut self) {
        self.serial += 1;
        self.last = self.clock.map(|now| now());
    }

    // Adjacent, non-overlapping scopes. Accumulate reruns in the same composite.
    pub(super) fn lap(&mut self, scope: fn(&mut Sample) -> &mut u64) {
        if let (Some(now), Some(last)) = (self.clock, &mut self.last) {
            let time = now();
            *scope(&mut self.current) += (time - *last).as_nanos() as u64;
            *last = time;
        }
    }

    // Nested in update: do not advance the adjacent scopes' lap clock.
    pub(super) fn step(&mut self, batch: impl FnOnce()) {
        let Some(now) = self.clock else {
            return batch();
        };
        let start = now();
        batch();
        self.current.step_ns += (now() - start).as_nanos() as u64;
    }

    pub fn scene<T>(&mut self, draw: impl FnOnce() -> T) -> T {
        self.lap(|p| &mut p.prepare_ns);
        let result = draw();
        self.lap(|p| &mut p.scene_ns);
        result
    }

    pub fn finish(&mut self, ticks: Option<[u64; 2]>, gpu: Option<GpuSample>) {
        if self.clock.is_none() {
            return;
        }
        self.lap(|p| &mut p.ui_ns);
        let mut sample = std::mem::take(&mut self.current);
        sample.serial = self.serial;
        sample.ticks = ticks;
        sample.gpu = gpu;
        if self.samples.len() == CAPACITY {
            self.samples.pop_front();
            self.overrun += 1;
        }
        self.samples.push_back(sample);
    }
}

pub struct Samples<'a> {
    records: &'a VecDeque<Sample>,
    after: u64,
}

impl Serialize for Samples<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.records.iter().filter(|s| s.serial > self.after))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traffic::allocations::ALLOCATIONS;
    use serde_json::json;
    use std::{cell::Cell, time::Duration};

    #[test]
    fn scripted_profile_wraps_without_allocating() {
        // Consecutive laps take 1, 2, 3, ... ns.
        thread_local! {
            static START: Instant = Instant::now();
            static CALLS: Cell<u64> = const { Cell::new(0) };
        }
        let mut r = Recorder::default();
        r.start(|| {
            let n = CALLS.replace(CALLS.get() + 1);
            START.with(|t| *t + Duration::from_nanos(n * (n + 1) / 2))
        });
        let capacity = r.samples.capacity();
        let before = ALLOCATIONS.get();
        for ticks in [Some([7, 9]), None] {
            r.begin();
            r.lap(|p| &mut p.throttle_ns);
            if ticks.is_some() {
                r.step(|| ());
            }
            r.lap(|p| &mut p.update_ns);
            r.scene(|| ());
            r.finish(ticks, None);
        }
        assert_eq!(ALLOCATIONS.get() - before, 0);
        // Update spans gaps 2 + 3 + 4; only gap 3 is the batch.
        assert_eq!(
            json!(r.read(0)),
            json!([
                {"serial":1,"ticks":[7,9],"throttle_ns":1,"update_ns":9,"step_ns":3,"prepare_ns":5,"scene_ns":6,"ui_ns":7},
                {"serial":2,"ticks":null,"throttle_ns":9,"update_ns":10,"step_ns":0,"prepare_ns":11,"scene_ns":12,"ui_ns":13}
            ])
        );
        let before = ALLOCATIONS.get();
        for _ in 3..=241 {
            r.begin();
            r.finish(None, None);
        }
        assert_eq!(ALLOCATIONS.get(), before);
        assert_eq!(r.samples.capacity(), capacity);
        assert_eq!((r.samples.len(), r.overrun), (240, 1));
        assert!(r.samples.iter().map(|s| s.serial).eq(2..=241));
        assert_eq!(json!(r.read(240)), json!([r.samples.back().unwrap()]));
        let calls = CALLS.get();
        r.stop();
        r.begin();
        r.step(|| ());
        r.finish(None, None);
        assert_eq!(CALLS.get(), calls);
        assert_eq!(r.samples.back().unwrap().serial, 241);
    }
}
