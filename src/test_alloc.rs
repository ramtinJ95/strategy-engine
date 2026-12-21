use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counter;

#[global_allocator]
static COUNTER: Counter = Counter;

// Isolate single-threaded measurements from parallel tests. Reset LIVE and
// PEAK together immediately before measuring a self-contained operation.
thread_local! {
    pub(crate) static LIVE: Cell<usize> = const { Cell::new(0) };
    pub(crate) static PEAK: Cell<usize> = const { Cell::new(0) };
    pub(crate) static REQUESTED: Cell<usize> = const { Cell::new(0) };
    pub(crate) static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: the counter uses constant-initialized, non-dropping TLS and
// forwards each allocation and deallocation to System unchanged.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get().wrapping_add(1)));
        REQUESTED.set(REQUESTED.get().saturating_add(layout.size()));
        let live = LIVE.get().saturating_add(layout.size());
        LIVE.set(live);
        PEAK.set(PEAK.get().max(live));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.set(LIVE.get().saturating_sub(layout.size()));
        unsafe { System.dealloc(ptr, layout) }
    }
}
