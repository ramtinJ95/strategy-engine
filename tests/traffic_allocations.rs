//! Keep one test in this binary: its allocator counts the entire process.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use strategy_engine::{
    Command, Session,
    traffic::{MAX_FLOWS, TrafficStatus},
};

struct Counter;
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: Counter = Counter;

// SAFETY: forward each allocation and deallocation to System unchanged.
// GlobalAlloc's default realloc and alloc_zeroed also call alloc.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn send(s: &mut Session, text: &str) {
    for line in text.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
}

fn step(s: &mut Session) {
    let before = ALLOCATIONS.load(Relaxed);
    s.execute(Command::Step { ticks: 1 }).unwrap();
    let delta = ALLOCATIONS.load(Relaxed) - before;
    assert_eq!(
        delta,
        0,
        "allocations on tick {}",
        s.traffic().unwrap().tick
    );
}

fn run(s: &mut Session, expected: TrafficStatus) {
    assert!(s.traffic().unwrap().moving());
    for _ in 0..12000 {
        step(s);
        if !s.traffic().unwrap().moving() {
            break;
        }
    }
    assert_eq!(s.traffic().unwrap().status, expected);
}

#[test]
fn deliveries_do_not_allocate_on_tick_or_leg_changes() {
    // All fixtures run inline. Include the first step, every admission and
    // both sides of each restock, but not command parsing or serialization.
    let mut s = Session::default();
    send(&mut s, include_str!("../scenes/street-verge.jsonl"));
    send(
        &mut s,
        include_str!("../scenes/production.jsonl")
            .lines()
            .nth(1)
            .unwrap(),
    );
    run(&mut s, TrafficStatus::Shortage);
    send(
        &mut s,
        r#"{"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}"#,
    );
    run(&mut s, TrafficStatus::Complete);

    send(&mut s, include_str!("../scenes/supply.jsonl"));
    run(&mut s, TrafficStatus::Shortage);
    send(
        &mut s,
        r#"{"op":"restock","stock":{"site":"mill","good":"timber","units":1}}"#,
    );
    run(&mut s, TrafficStatus::Complete);

    // Changing the destination joins two districts and then splits them.
    // Use the longest legal span ID on both the loaded and empty stair leg.
    let ridge = "r".repeat(64);
    send(
        &mut s,
        &include_str!("../scenes/ridge.jsonl")
            .lines()
            .next()
            .unwrap()
            .replace("ridge", &ridge),
    );
    send(
        &mut s,
        &include_str!("terrain/layered-roads.jsonl").replace("ridge", &ridge),
    );
    let plan = serde_json::json!({"op":"supply","plan":{
        "crews":[{"home":"west","count":1},{"home":"north","count":2}],
        "stock":[{"site":"north","good":"ore","units":4}],
        "requests":[{"from":"west","to":"east","good":"ore","units":0},
                    {"from":"north","to":"south","good":"ore","units":2},
                    {"from":"north","to":"east","good":"ore","units":2}]
    }});
    s.execute(serde_json::from_value(plan).unwrap()).unwrap();
    assert_eq!(s.traffic().unwrap().census().districts, 2);
    run(&mut s, TrafficStatus::Complete);
    assert_eq!(s.traffic().unwrap().census().districts, 1);
    send(
        &mut s,
        r#"{"op":"reorder","request":1,"units":2}
{"op":"restock","stock":{"site":"north","good":"ore","units":2}}"#,
    );
    run(&mut s, TrafficStatus::Complete);
    let c = s.traffic().unwrap().census();
    assert_eq!((c.districts, c.supply.unwrap().delivered), (2, 6));

    // Fill the admission list: all crews want the same road. One more
    // must be refused before constructing or stepping any lane.
    let supply = |n| Command::Supply {
        plan: serde_json::from_value(serde_json::json!({
            "crews":vec![serde_json::json!({"home":"west","count":1});n],
            "stock":[{"site":"west","good":"ore","units":n}],
            "requests":[{"from":"west","to":"east","good":"ore","units":n}]
        }))
        .unwrap(),
    };
    s.execute(supply(MAX_FLOWS)).unwrap();
    // The first carrier arrives at 720 and requests the return at 721.
    for _ in 0..721 {
        step(&mut s);
    }
    let c = s.traffic().unwrap().census();
    assert_eq!(c.supply.unwrap().yielding_crews, MAX_FLOWS - 1);
    assert_eq!(s.traffic().unwrap().resident(0).unwrap().yield_to, Some(1));
    assert!(s.execute(supply(MAX_FLOWS + 1)).is_err());
    assert_eq!(s.traffic().unwrap().tick, 721);
}
