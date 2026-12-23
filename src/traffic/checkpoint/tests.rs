use super::*;
use crate::{Session, traffic::allocations::ALLOCATIONS};

fn initialized(source: &str) -> Traffic {
    let mut s = Session::default();
    for line in source.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s.traffic().unwrap().clone()
}

fn restore(start: &Traffic, live: &Traffic) -> Traffic {
    restore_on(start, live, &World::default())
}

fn restore_on(start: &Traffic, live: &Traffic, world: &World) -> Traffic {
    let cursor = Cursor {
        epoch: 1,
        tick: live.tick,
        last_applied_seq: 0,
    };
    let bytes = serde_json::to_vec(&Checkpoint::capture(live, cursor)).unwrap();
    let decoded: Checkpoint = serde_json::from_slice(&bytes).unwrap();
    let mut restored = start.clone();
    decoded
        .apply(&mut restored, world, cursor, &Folds::new(start))
        .unwrap();
    live.assert_same_state(&restored);
    restored
}

fn stairs() -> String {
    let plan = include_str!("../../../scenes/ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    let walk =
        r#"{"op":"traffic","flows":[{"from":"north","to":"west","count":4,"interval_ticks":1}]}"#;
    format!("{plan}\n{walk}").replace("ridge", &"r".repeat(crate::MAX_ID_LEN))
}

#[test]
fn checkpoint_detour_allocates_nothing_after_release() {
    use crate::traffic::Control::*;
    let mut scene = Session::default();
    for line in include_str!("../../../scenes/diversion.jsonl").lines() {
        scene.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let start = scene.traffic().unwrap();
    let mut live = start.clone();
    for action in [Hold, Avoid("bridge".into()), Release] {
        live.control(Some((&scene.world, None)), 0, action).unwrap();
    }
    let mut resumed = restore_on(start, &live, &scene.world);
    ALLOCATIONS.set(0);
    resumed.advance(360).unwrap();
    assert_eq!(ALLOCATIONS.get(), 0);
    live.advance(360).unwrap();
    live.assert_same_state(&resumed);
}

#[test]
fn checkpoint_keeps_the_exact_position_before_a_detour_fork() {
    use crate::traffic::Control::{Avoid, Hold};

    // Overlap the approach: avoiding the bridge removes a collinear cut
    // at x = -8.7 before the fork at -4. At tick 161 this changes rounding.
    let source = include_str!("../../../scenes/diversion.jsonl")
        .replace(r#""bridge":[[-4,0]"#, r#""bridge":[[-8.7,0]"#);
    let mut scene = Session::default();
    for line in source.lines() {
        scene.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let start = scene.traffic().unwrap();
    let mut live = start.clone();
    live.advance(1).unwrap();
    live.control(Some((&scene.world, None)), 0, Hold).unwrap();
    live.control(Some((&scene.world, None)), 0, Avoid("bridge".into()))
        .unwrap();
    let leader = &live.agents[0];
    assert_ne!(
        leader.position,
        Some(live.lanes[0].leg.sample(leader.elapsed).0)
    );
    restore_on(start, &live, &scene.world);
}

#[test]
fn checkpoint_shuttle_turn_reuses_buffers_after_resume() {
    let start = initialized(include_str!("../../../scenes/shuttle.jsonl"));
    let mut live = start.clone();
    live.advance(1481).unwrap();
    assert_eq!(live.census().returning, 0);
    // Last personal job has just finished. Check both the empty
    // return and the restart of the second outbound load.
    let mut resumed = restore(&start, &live);
    for tick in 1482..=2628 {
        live.advance(1).unwrap();
        ALLOCATIONS.set(0);
        resumed.advance(1).unwrap();
        assert_eq!(ALLOCATIONS.get(), 0, "resumed tick {tick}");
        if tick == 1482 {
            assert_eq!(live.census().returning, 4);
            live.assert_same_state(&resumed);
        }
    }
    assert_eq!(live.lanes[0].trip, 2);
    assert!(!live.lanes[0].returning);
    live.assert_same_state(&resumed);
}

#[test]
fn supply_checkpoint_reuses_routes_and_buffers_through_reassignment() {
    let start = initialized(include_str!("../../../scenes/supply.jsonl"));
    let mut live = start.clone();
    let mut resumed = restore(&start, &live);
    while live.lanes[0].flow.to == start.lanes[0].flow.to {
        assert!(live.tick < 6000);
        if live.tick == 160 {
            live.assert_same_state(&resumed);
            resumed = restore(&start, &live);
        }
        live.advance(1).unwrap();
        ALLOCATIONS.set(0);
        resumed.advance(1).unwrap();
        assert_eq!(ALLOCATIONS.get(), 0);
    }
    live.assert_same_state(&resumed);
    assert!(live.tick > 160);
    resumed = restore(&start, &live);
    live.advance(2000).unwrap();
    ALLOCATIONS.set(0);
    resumed.advance(2000).unwrap();
    assert_eq!(ALLOCATIONS.get(), 0, "after reassignment");
    live.assert_same_state(&resumed);
}

#[test]
fn checkpoint_budget_covers_the_widest_json_fields() {
    // Maximize each field independently, even mutually exclusive ones.
    let row = Walker {
        lane: usize::MAX,
        release: u64::MAX,
        state: State::Waiting,
        position: Some(glam::DVec3::splat(f64::MIN)),
        next: usize::MAX,
        elapsed: u64::MAX,
        wait: u64::MAX,
        arrived: Some(u64::MAX),
        level: Some(CheckpointId("r".repeat(crate::MAX_ID_LEN))),
    };
    let header = Checkpoint {
        format: FORMAT,
        cursor: Cursor {
            epoch: u64::MAX,
            tick: u64::MAX,
            last_applied_seq: usize::MAX,
        },
        status: TrafficStatus::Complete,
        freight: None,
        legs: Vec::new(),
        walkers: Vec::new(),
    };
    assert!(serde_json::to_vec(&row).unwrap().len() < ROW_BYTES);
    assert!(serde_json::to_vec(&header).unwrap().len() <= HEADER_BYTES);
    const { assert!(HEADER_BYTES + MAX_AGENTS * ROW_BYTES <= MAX_CHECKPOINT) };

    let mut widest = header;
    widest.walkers.resize_with(MAX_AGENTS, || Walker {
        level: row.level.clone(),
        ..row
    });
    widest.freight = Some(Freight::widest());
    let id = CheckpointId("r".repeat(crate::MAX_ID_LEN));
    widest.legs.resize_with(MAX_FLOWS, || LegState {
        held: false,
        detour: Some((id.clone(), [id.clone(), id.clone()])),
        shuttle: Some((u16::MAX, false, u64::MAX)),
        ready_at: u64::MAX,
    });
    let len = serde_json::to_vec(&widest).unwrap().len();
    assert!(len <= MAX_CHECKPOINT, "{len} exceeds {MAX_CHECKPOINT}");
    // Only the two whole-MiB roundings may add slack. With 20-digit
    // indices the unrounded calculation must match every byte.
    assert!(MAX_CHECKPOINT - len < 2 << 20);
    #[cfg(target_pointer_width = "64")]
    assert_eq!(len, TRAFFIC_BYTES + FREIGHT_BYTES);

    // The 256-order journal can divert only 128 legs (hold then avoid).
    // Keep every work clock; replacing each remaining detour with null
    // removes three IDs and eight bytes of punctuation.
    for leg in &mut widest.legs[128..] {
        leg.detour = None;
    }
    let limited = serde_json::to_vec(&widest).unwrap().len();
    assert_eq!(
        len - limited,
        (MAX_FLOWS - 128) * (3 * crate::MAX_ID_LEN + 8)
    );
}

#[test]
fn checkpoint_decoder_rejects_an_extra_walker_before_decoding_it() {
    let row = r#"{"lane":0,"release":0,"state":"queued","position":null,"next":1,"elapsed":0,"wait":0,"arrived":null,"level":null},"#;
    let mut input = r#"{"format":3,"cursor":{"epoch":1,"tick":1,"last_applied_seq":0},"status":"running","walkers":["#.to_owned();
    input.push_str(&row.repeat(16_384));
    input.push_str("false]}");
    let Err(error) = serde_json::from_str::<Checkpoint>(&input) else {
        panic!("accepted extra walker");
    };
    assert!(
        error
            .to_string()
            .contains("invalid length 16385, expected at most 16384 walkers"),
        "{error}"
    );
}

#[test]
fn checkpoint_repartitions_without_relying_on_saved_districts() {
    let mut t = initialized(include_str!("../../../scenes/avenues.jsonl"));
    let cursor = Cursor {
        epoch: 1,
        tick: 1,
        last_applied_seq: 0,
    };
    t.advance(1).unwrap();
    let checkpoint = Checkpoint::capture(&t, cursor);
    t.districts = crate::traffic::Districts::single(t.lanes.len(), t.agents.len());
    checkpoint
        .apply(&mut t, &World::default(), cursor, &Folds::default())
        .unwrap();
    assert_eq!(t.census().districts, 64);
}

#[test]
fn restored_walk_keeps_the_queue_and_allocates_nothing_through_stairs() {
    let start = initialized(&stairs());
    let mut live = start.clone();
    live.advance(10).unwrap();
    assert!(live.agents.iter().any(|a| a.wait_ticks > 0));
    let mut restored = restore(&start, &live);
    let mut crossed = false;
    for _ in 0..3600 {
        if live.status != TrafficStatus::Running {
            break;
        }
        live.advance(1).unwrap();
        ALLOCATIONS.set(0);
        restored.advance(1).unwrap();
        assert_eq!(ALLOCATIONS.get(), 0, "resumed tick {}", restored.tick);
        if !crossed
            && live.agents[0]
                .level
                .as_ref()
                .is_some_and(|s| s.len() == crate::MAX_ID_LEN)
        {
            live.assert_same_state(&restored);
            restored = restore(&start, &live);
            crossed = true;
        }
    }
    assert!(crossed);
    assert_eq!(live.status, TrafficStatus::Complete);
    live.assert_same_state(&restored);
    restore(&start, &live);
}

#[cfg(debug_assertions)]
#[test]
fn direct_resume_does_only_the_initializers_movement_work() {
    use crate::{Command, traffic::space::CANDIDATES};
    let mut s = Session::recording().unwrap();
    CANDIDATES.set(0);
    for line in stairs().lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let initial = CANDIDATES.get();
    for _ in 0..3 {
        s.execute(Command::Step { ticks: 64 }).unwrap();
    }
    assert!(CANDIDATES.get() > initial);
    let plan = serde_json::from_value(serde_json::to_value(&s.world).unwrap()).unwrap();
    let trace: crate::journal::Trace =
        serde_json::from_value(serde_json::to_value(s.export_journal().unwrap()).unwrap()).unwrap();
    let cursor = s.export_journal().unwrap().target;
    let original = s.traffic().unwrap().clone();
    let checkpoint = Checkpoint::capture(&original, cursor);
    CANDIDATES.set(0);
    let report = s
        .prepare_delivery(plan, trace, Some(checkpoint))
        .unwrap()
        .publish();
    assert_eq!(CANDIDATES.get(), initial);
    assert_eq!(report.checkpoint, Some(cursor));
    assert_eq!(report.checked, 2);
    original.assert_same_state(s.traffic().unwrap());
}

#[test]
#[ignore = "8,192 walkers through 7,728 ticks; run with STRATEGY_WORKERS=1 and 4"]
fn walking_checkpoint_matches_private_avenues_state_and_suffix() {
    let start = initialized(include_str!("../../../scenes/avenues.jsonl"));
    assert_eq!(start.agents.len(), 8192);
    let mut live = start.clone();
    let mut resumed = Vec::<Traffic>::new();
    for (delta, tick, arrived) in [
        (3200, 3200, 0),
        (3560, 6760, 5568),
        (240, 7000, 6208),
        (728, 7728, 8192),
    ] {
        live.advance(delta).unwrap();
        assert_eq!((live.tick, live.arrived), (tick, arrived));
        for copy in &mut resumed {
            copy.advance(delta).unwrap();
            live.assert_same_state(copy);
            assert!(serde_json::to_vec(copy).unwrap() == serde_json::to_vec(&live).unwrap());
        }
        let restored = restore(&start, &live);
        if tick <= 6760 {
            resumed.push(restored);
        }
        eprintln!(
            "workers {}: tick {tick}, {arrived} arrived",
            live.census().worker_limit
        );
    }
}
