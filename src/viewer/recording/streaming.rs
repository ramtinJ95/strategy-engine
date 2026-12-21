//! Observe the streamed view after each recorded paint, never per egui pass.
use crate::regions::view::Status;
use serde::Serialize;

type Key = [i32; 2];

/// End-of-paint survey state and event counts since the previous paint.
#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct Streaming {
    covered: bool,
    ready: bool,
    /// Consecutive recorded paints without coverage, including this paint.
    held_paints: u64,
    missing: usize,
    /// Longest uninterrupted missing run for a currently wanted cell, or zero.
    oldest_missing_paints: u64,
    pending: Option<Key>,
    /// Consecutive recorded paints with this pending key, or zero.
    pending_paints: u64,
    published: u64,
    discarded: u64,
    evicted: u64,
    /// Publications of cells already resident at start or seen since.
    reloaded: u64,
}

pub(super) struct Tracker {
    // At most 3072/48 cells per axis.
    seen: [u64; 64],
    // Index by region, not crew count. Reserve once at recording start
    // (at most 64 KiB); never allocate or scan old pins during a paint.
    missing: Vec<(u64, u64)>,
    paint: u64,
    pending: Option<Key>,
    pending_paints: u64,
    held_paints: u64,
    published: u64,
    discarded: u64,
    evicted: u64,
}

impl Tracker {
    pub(super) fn new(status: &Status) -> Self {
        let mut tracker = Self {
            seen: [0; 64],
            missing: vec![(0, 0); (status.cells * status.cells) as usize],
            paint: 0,
            pending: None,
            pending_paints: 0,
            held_paints: 0,
            published: status.published,
            discarded: status.discarded,
            evicted: status.evicted,
        };
        tracker.mark(&status.resident);
        tracker
    }

    fn mark(&mut self, resident: &[Key]) -> u64 {
        let mut first = 0;
        for &[x, z] in resident {
            let row = &mut self.seen[z as usize];
            let bit = 1 << x;
            first += u64::from(*row & bit == 0);
            *row |= bit;
        }
        first
    }

    pub(super) fn paint(&mut self, status: &Status) -> Streaming {
        // Follow may reorder wanted cells, or leave an obsolete request
        // pending until its result is discarded. Track these runs separately.
        self.paint += 1;
        let mut oldest = 0;
        for &[x, z] in &status.missing {
            let (last, age) = &mut self.missing[(z * status.cells + x) as usize];
            *age = if *last + 1 == self.paint { *age + 1 } else { 1 };
            *last = self.paint;
            oldest = oldest.max(*age);
        }
        self.pending_paints = match status.pending {
            None => 0,
            Some(_) if status.pending == self.pending => self.pending_paints + 1,
            Some(_) => 1,
        };
        self.pending = status.pending;
        self.held_paints = if status.covered {
            0
        } else {
            self.held_paints + 1
        };

        // Focus evicts before pump, so every publication is still resident
        // here. Count first appearances rather than net residency growth.
        let published = status.published - self.published;
        let discarded = status.discarded - self.discarded;
        let evicted = status.evicted - self.evicted;
        self.published = status.published;
        self.discarded = status.discarded;
        self.evicted = status.evicted;
        Streaming {
            covered: status.covered,
            ready: status.ready,
            held_paints: self.held_paints,
            missing: status.missing.len(),
            oldest_missing_paints: oldest,
            pending: self.pending,
            pending_paints: self.pending_paints,
            published,
            discarded,
            evicted,
            reloaded: published - self.mark(&status.resident),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{traffic::allocations::ALLOCATIONS, viewer::recording::Recorder};
    use std::time::Instant;

    fn last(r: &Recorder) -> &Streaming {
        r.samples.back().unwrap().streaming.as_ref().unwrap()
    }

    fn ages(s: &Streaming) -> (u64, u64, u64) {
        (s.oldest_missing_paints, s.held_paints, s.pending_paints)
    }

    #[test]
    fn streams_across_ring_wrap_without_allocating_and_restarts_cold() {
        let mut status = Status {
            side: 3072,
            cells: 64,
            revision: 1,
            requested: [0.; 2],
            pins: vec![],
            resident: vec![[63, 63]],
            missing: vec![[62, 63]],
            pending: Some([62, 63]),
            published: 10,
            discarded: 3,
            evicted: 9,
            gpu_bytes: 0,
            peak_resident: 1,
            peak_gpu_bytes: 0,
            uncovered_frames: 97,
            covered: false,
            ready: false,
        };
        let mut r = Recorder::default();
        let paint = |r: &mut Recorder, s: &Status| {
            r.begin();
            r.survey_paint(s);
            r.finish(None, None);
        };
        let before = ALLOCATIONS.get();
        paint(&mut r, &status);
        assert!(r.survey.is_none() && r.current.streaming.is_none());
        assert_eq!(ALLOCATIONS.get(), before);

        r.start(Instant::now);
        r.start_survey(&status);
        let before = ALLOCATIONS.get();
        for _ in 0..241 {
            paint(&mut r, &status);
        }
        assert_eq!(ALLOCATIONS.get(), before);
        let s = last(&r);
        assert_eq!(ages(s), (241, 241, 241));
        assert_eq!(
            (s.published, s.discarded, s.evicted, s.reloaded),
            (0, 0, 0, 0)
        );

        // Reorder the queue, then replace the initial resident (zero net growth).
        status.missing.insert(0, [61, 63]);
        paint(&mut r, &status);
        assert_eq!(ages(last(&r)), (242, 242, 242));
        status.missing.truncate(1);
        status.resident[0] = [62, 63];
        status.evicted += 1;
        status.published += 1;
        status.covered = true;
        status.pending = Some([61, 63]);
        paint(&mut r, &status);
        let s = last(&r);
        assert_eq!((s.published, s.evicted, s.reloaded), (1, 1, 0));
        assert!(s.covered && !s.ready);
        assert_eq!(ages(s), (2, 0, 1));

        status.missing[0] = [63, 63];
        status.resident.push([61, 63]);
        status.published += 1;
        status.pending = Some([63, 63]);
        paint(&mut r, &status);
        status.missing.clear();
        status.resident.push([63, 63]);
        status.published += 1;
        status.pending = None;
        status.ready = true;
        paint(&mut r, &status);
        assert_eq!(last(&r).reloaded, 1);

        status.resident.clear();
        status.evicted += 3;
        status.missing.push([63, 63]);
        status.pending = Some([63, 63]);
        status.covered = false;
        status.ready = false;
        paint(&mut r, &status);
        r.start(Instant::now);
        assert!(r.survey.is_none(), "start must forget the prior survey");
        r.start_survey(&status);
        paint(&mut r, &status);
        assert_eq!(ages(last(&r)), (1, 1, 1));
        status.resident.push([63, 63]);
        status.published += 1;
        status.missing.clear();
        status.pending = None;
        status.covered = true;
        status.ready = true;
        paint(&mut r, &status);
        assert_eq!(last(&r).reloaded, 0);
        r.stop();
        let before = ALLOCATIONS.get();
        paint(&mut r, &status);
        assert!(r.survey.is_none() && r.current.streaming.is_none());
        assert_eq!(ALLOCATIONS.get(), before);
    }
}
