//! Viewer resets resume a clone, not a freshly constructed traffic trial.
use super::{Traffic, TrafficStatus};
use crate::Session;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counter;

#[global_allocator]
static COUNTER: Counter = Counter;

// Other library tests allocate concurrently. These trials step entirely
// on the calling thread, so only count that thread's allocations.
thread_local! {
    pub(crate) static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: the counter uses constant-initialized, non-dropping TLS and
// forwards each allocation and deallocation to System unchanged.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get().wrapping_add(1)));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn replay_clone(lines: &str, expected: TrafficStatus) -> Traffic {
    let mut session = Session::default();
    for line in lines.lines() {
        session
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    let mut copy = session.traffic().unwrap().clone();
    assert_eq!(copy.census().worker_limit, 1);
    assert!(copy.moving());
    while copy.moving() && copy.tick < 6000 {
        ALLOCATIONS.set(0);
        copy.advance(1).unwrap();
        assert_eq!(
            ALLOCATIONS.get(),
            0,
            "clone allocated on tick {}",
            copy.tick
        );
    }
    assert_eq!(copy.status, expected);
    copy
}

#[test]
fn cloned_stair_delivery_reuses_level_buffers() {
    // At cloning time one carrier is on ground and the other is queued.
    // Both must be able to take the longest legal span name on the stairs.
    let map = include_str!("../../scenes/ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    let roads = include_str!("../../tests/terrain/layered-roads.jsonl");
    let order = include_str!("../../tests/terrain/stair-delivery.jsonl");
    let scene = format!("{map}\n{roads}{order}").replace("ridge", &"r".repeat(crate::MAX_ID_LEN));
    let t = replay_clone(&scene, TrafficStatus::Complete);
    assert_eq!(t.census().supply.unwrap().delivered, 2);
}

#[test]
fn cloned_crew_can_switch_to_a_longer_destination() {
    // The first job goes to "store"; the next goes to the renamed bakery.
    let bakery = "b".repeat(crate::MAX_ID_LEN);
    let scene = include_str!("../../scenes/supply.jsonl").replace("bakery", &bakery);
    let t = replay_clone(&scene, TrafficStatus::Shortage);
    assert_eq!(t.lanes[0].flow.to, bakery);
}
