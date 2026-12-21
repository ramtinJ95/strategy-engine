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
    assert_eq!(s.traffic().unwrap().census().worker_limit, 1);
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
    if expected == TrafficStatus::Complete {
        let tick = s.traffic().unwrap().tick;
        step(s);
        assert_eq!(s.traffic().unwrap().tick, tick);
    }
}

// Use a fresh process for each process-wide worker limit and allocator.
// Put a four-person split next to two independent, populous streets.
fn split_on_workers(workers: usize) {
    if workers > 1 {
        // macOS boxes Rayon's mutexes and condvars lazily. Warm the shared
        // pool on a disposable trial: fan out across 64 districts, then
        // leave the pool idle while the caller hashes all 8,192 residents.
        let mut warm = Session::default();
        send(&mut warm, include_str!("../scenes/avenues.jsonl"));
        assert_eq!(warm.traffic().unwrap().census().worker_limit, workers);
        for _ in 0..32 {
            warm.execute(Command::Step { ticks: 32 }).unwrap();
            warm.execute(Command::Fingerprint {}).unwrap();
        }
    }
    let mut s = Session::default();
    send(
        &mut s,
        include_str!("../scenes/diversion.jsonl")
            .lines()
            .next()
            .unwrap(),
    );
    for line in include_str!("../scenes/avenues.jsonl").lines().take(6) {
        send(&mut s, line);
    }
    send(
        &mut s,
        r#"{"op":"traffic","flows":[{"from":"bakery","to":"mill","count":4,"interval_ticks":30,"cargo":"crate"},{"from":"west1","to":"east1","count":1024,"interval_ticks":24},{"from":"west2","to":"east2","count":1024,"interval_ticks":24}]}
{"op":"step","ticks":270}
{"op":"road_closure","id":"bridge","action":"close"}"#,
    );
    let census = s.traffic().unwrap().census();
    assert_eq!(census.worker_limit, workers);
    assert_eq!(census.districts, 3);
    // Count every thread, including the first call after closure.
    for ticks in [0, 255, 194, 1, 1] {
        let start = ALLOCATIONS.load(Relaxed);
        s.execute(Command::Step { ticks }).unwrap();
        let delta = ALLOCATIONS.load(Relaxed) - start;
        let t = s.traffic().unwrap();
        assert_eq!(delta, 0, "{workers} workers: tick {}", t.tick);
        if t.tick == 525 {
            assert_eq!(t.agents[0].position.unwrap().z, 0.);
            assert_eq!(t.agents[2].position.unwrap().z, -6.);
        }
        let fp = s.execute(Command::Fingerprint {}).unwrap();
        println!("probe {}", serde_json::to_string(&fp).unwrap());
    }
}

#[test]
fn deliveries_do_not_allocate_on_tick_or_leg_changes() {
    const CHILD: &str = "CHECK_SPLIT_WORKERS";
    if let Ok(limit) = std::env::var(CHILD) {
        split_on_workers(limit.parse().unwrap());
        return;
    }
    let probe = |limit: &str| {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--nocapture", "--test-threads=1"])
            .env(CHILD, limit)
            .env("STRATEGY_WORKERS", limit)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            output.status.success(),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let replies: Vec<_> = stdout
            .lines()
            .filter_map(|s| s.split_once("probe ").map(|(_, fp)| fp.to_owned()))
            .collect();
        assert_eq!(replies.len(), 5);
        replies
    };
    assert_eq!(probe("1"), probe("4"));

    // Include first step, collision with a settled beam, and a stopped step.
    let mut rig = Session::default();
    rig.load_support_fixture(include_str!("../scenes/support.json"))
        .unwrap();
    rig.remove_support("rig", "post").unwrap();
    send(
        &mut rig,
        r#"{"op":"travel","route":{"points":[[0,-4],[0,0]]},"width":0.6,"height":1.8,"speed":2}"#,
    );
    let before = ALLOCATIONS.load(Relaxed);
    for _ in 0..45 {
        rig.execute(Command::Step { ticks: 1 }).unwrap();
    }
    assert_eq!(ALLOCATIONS.load(Relaxed), before);
    let motion = rig.motion().unwrap();
    assert_eq!(motion.tick, 44);
    assert!(matches!(
        motion.status,
        strategy_engine::MotionStatus::Blocked { .. }
    ));

    // The walker stops at the closed door just as on the intact house.
    // This checks allocation after the swap, not roof-dependent movement.
    rig.load_support_fixture(include_str!("../scenes/support-roof.json"))
        .unwrap();
    rig.remove_support("rig", "roof").unwrap();
    send(
        &mut rig,
        r#"{"op":"travel","route":{"points":[[0,5],[0,0]]},"width":0.6,"height":1.8,"speed":2}"#,
    );
    let before = ALLOCATIONS.load(Relaxed);
    for _ in 0..60 {
        rig.execute(Command::Step { ticks: 1 }).unwrap();
    }
    assert_eq!(ALLOCATIONS.load(Relaxed), before);
    assert!(matches!(
        rig.motion().unwrap().status,
        strategy_engine::MotionStatus::Blocked { .. }
    ));

    // All fixtures run inline. Include the first step, every admission and
    // both sides of each restock, but not command parsing or serialization.
    let mut s = Session::default();
    send(&mut s, include_str!("progression.jsonl"));
    for _ in 0..60 {
        step(&mut s);
    }
    assert_eq!(s.world.environment.minute(), 615);
    send(
        &mut s,
        include_str!("../scenes/diversion.jsonl")
            .lines()
            .next()
            .unwrap(),
    );
    for line in include_str!("traces/road-closure.jsonl").lines().take(5) {
        send(&mut s, line);
    }
    run(&mut s, TrafficStatus::Complete);
    assert_eq!(s.traffic().unwrap().tick, 2102);
    // Include both cohorts, the old corridor's last arrival and the return.
    send(
        &mut s,
        include_str!("../scenes/diversion.jsonl")
            .lines()
            .next()
            .unwrap(),
    );
    for line in include_str!("traces/live-closure.jsonl").lines().take(5) {
        send(&mut s, line);
    }
    run(&mut s, TrafficStatus::Complete);
    assert_eq!(s.traffic().unwrap().tick, 2337);
    let configured = include_str!("progression.jsonl").replace(
        r#""minute":599"#,
        r#""minute":599,"weather":{"seed":7,"wind_cm_s":[800,-800],"rain_permille":1000}"#,
    );
    send(&mut s, &configured);
    send(
        &mut s,
        r#"{"op":"set_weather","weather":{"seed":0,"wind_cm_s":[0,0],"rain_permille":0}}"#,
    );
    for _ in 0..60 {
        step(&mut s);
    }
    assert_eq!(s.world.environment.minute(), 615);
    send(&mut s, include_str!("../scenes/hill-road.jsonl"));
    send(
        &mut s,
        r#"{"op":"traffic","flows":[{"from":"west","to":"east","count":1,"interval_ticks":24}]}"#,
    );
    run(&mut s, TrafficStatus::Complete);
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

    // Both carriers have picked up. Add another load and send the convoy
    // round the east side of the approach before it reaches the stairs.
    send(&mut s, include_str!("terrain/stair-delivery.jsonl"));
    for _ in 0..160 {
        step(&mut s);
    }
    assert_eq!(s.traffic().unwrap().census().supply.unwrap().carried, 2);
    send(
        &mut s,
        r#"{"op":"reorder","request":0,"units":1}
{"op":"restock","stock":{"site":"north","good":"ore","units":1}}
{"op":"convoy","lane":0,"action":"hold"}"#,
    );
    step(&mut s);
    send(
        &mut s,
        r#"{"op":"convoy","lane":0,"action":{"avoid":"approach"}}"#,
    );
    step(&mut s);
    send(&mut s, r#"{"op":"convoy","lane":0,"action":"release"}"#);
    for _ in 0..500 {
        step(&mut s);
    }
    assert!(s.traffic().unwrap().agents[0].position.unwrap().x > 0.);
    for _ in 0..1150 {
        step(&mut s);
    }
    let carrier = &s.traffic().unwrap().agents[0];
    assert_eq!(carrier.level.as_deref(), Some(ridge.as_str()));
    let on_stairs = carrier.position.unwrap();
    assert_eq!(on_stairs.x, -7.);
    assert!((5.0..21.0).contains(&on_stairs.z));
    send(&mut s, r#"{"op":"convoy","lane":0,"action":"hold"}"#);
    step(&mut s);
    assert_eq!(s.traffic().unwrap().agents[0].position, Some(on_stairs));
    send(&mut s, r#"{"op":"convoy","lane":0,"action":"release"}"#);
    run(&mut s, TrafficStatus::Complete);
    assert_eq!(s.traffic().unwrap().census().supply.unwrap().delivered, 3);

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
