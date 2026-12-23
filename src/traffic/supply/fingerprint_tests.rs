mod fields;

use super::*;
use crate::{Command, Fingerprint, Session, Trial, traffic::Districts};
use std::sync::Arc;

fn session(input: &str) -> Session {
    let mut s = Session::default();
    for cmd in input.lines() {
        s.execute(serde_json::from_str(cmd).unwrap()).unwrap();
    }
    s
}

fn step(s: &mut Session, ticks: u32) -> Vec<u8> {
    serde_json::to_vec(&s.execute(Command::Step { ticks }).unwrap()).unwrap()
}

fn only_changed(a: &Fingerprint, b: &Fingerprint, name: &str) {
    assert_ne!(a.combined, b.combined, "{name}");
    let changed: Vec<_> = a
        .sections
        .keys()
        .copied()
        .filter(|key| a.sections[key] != b.sections[key])
        .collect();
    assert_eq!(changed, [name]);
}

// Compare private state independently of the fingerprint, then show that
// the hidden difference matters to the next movement, credit or batch.
fn hidden(s: &mut Session, name: &str, change: impl FnOnce(&mut Traffic), ticks: u32) {
    let original = s.traffic().unwrap();
    let mut altered = original.clone();
    original.assert_same_state(&altered);
    change(&mut altered);
    assert!(
        original.agents != altered.agents
            || original.lanes != altered.lanes
            || original.supply != altered.supply
    );
    only_changed(
        &original.fingerprint(&s.world),
        &altered.fingerprint(&s.world),
        name,
    );
    let mut other = Session {
        world: s.world.clone(),
        trial: Some(Trial::Traffic(altered)),
        ..Session::default()
    };
    assert!(step(s, 0) == step(&mut other, 0));
    assert!(step(s, ticks) != step(&mut other, ticks));
}

#[test]
fn fingerprint_detects_invisible_movement_credit_and_dispatch_changes() {
    let mut s = session(include_str!("../../../scenes/street-verge.jsonl"));
    let order = include_str!("../../../scenes/production.jsonl")
        .lines()
        .last()
        .unwrap();
    s.execute(serde_json::from_str(order).unwrap()).unwrap();
    step(&mut s, 360);
    hidden(&mut s, "residents", |t| t.agents[1].elapsed -= 1, 1);
    step(&mut s, 706);
    assert_eq!(s.traffic().unwrap().tick, 1067);
    hidden(
        &mut s,
        "lanes",
        |t| t.lanes[0].delivery.as_mut().unwrap().credited = 0,
        52,
    );
    for _ in 0..3 {
        step(&mut s, 3600);
    }
    assert_eq!(
        s.traffic().unwrap().status,
        super::super::TrafficStatus::Shortage
    );
    s.execute(Command::Restock {
        stock: Stock {
            site: "bakery".into(),
            good: "fuel".into(),
            units: 1,
        },
    })
    .unwrap();
    hidden(
        &mut s,
        "supply",
        |t| t.supply.as_mut().unwrap().wake = false,
        1,
    );
}

#[test]
fn fingerprint_excludes_scratch_and_spare_capacity() {
    let s = session(include_str!("../../../scenes/ridge.jsonl"));
    let mut split = s.traffic().unwrap().clone();
    assert_eq!(split.districts.len(), 2);
    let mut single = split.clone();
    single.districts = Districts::single(single.lanes.len(), single.agents.len());
    single.agents.reserve(128);
    single.lanes[0].flow.to.reserve(128);
    split.advance(360).unwrap();
    for _ in 0..36 {
        single.advance(10).unwrap();
    }
    single.workers_last_tick = 4;
    single.task_workers_last_tick = 2;
    split.assert_same_state(&single);
    assert_eq!(split.fingerprint(&s.world), single.fingerprint(&s.world));
}

#[test]
fn fingerprint_tracks_daylight_without_changing_later_deliveries() {
    let scene = include_str!("../../../scenes/production.jsonl");
    let (mut s, mut control) = (session(scene), session(scene));
    assert!(step(&mut s, 360) == step(&mut control, 360));
    let before = s.traffic().unwrap().fingerprint(&s.world);
    s.execute(Command::SetTime { minute: 600 }).unwrap();
    only_changed(&before, &s.traffic().unwrap().fingerprint(&s.world), "plan");
    for ticks in [1, 202, 1, 300, 3600] {
        assert!(step(&mut s, ticks) == step(&mut control, ticks));
    }
}

#[test]
fn fingerprint_ignores_leg_ownership_and_recycled_level_names() {
    let s = session(include_str!("../../../scenes/ridge.jsonl"));
    let original = s.traffic().unwrap();
    let expected = original.fingerprint(&s.world);
    let mut copy = original.clone();
    let leg = &original.lanes[0].leg;
    assert!(Arc::ptr_eq(leg, &copy.lanes[0].leg));
    assert_eq!(copy.fingerprint(&s.world), expected);

    Arc::make_mut(&mut copy.lanes[0].leg);
    assert!(!Arc::ptr_eq(leg, &copy.lanes[0].leg));
    original.assert_same_state(&copy);
    assert_eq!(copy.fingerprint(&s.world), expected);

    let name = &mut copy.lanes[0].level_names[0];
    name.reserve(128);
    assert_ne!(name.capacity(), original.lanes[0].level_names[0].capacity());
    name.push_str("stale");
    assert_eq!(copy.fingerprint(&s.world), expected);
}

#[test]
fn fingerprint_uses_exact_coordinate_bits() {
    let s = session(include_str!("../../../scenes/ridge.jsonl"));
    let mut t = s.traffic().unwrap().clone();
    t.agents[0].position.as_mut().unwrap().z = 0.;
    let positive = t.fingerprint(&s.world);
    t.agents[0].position.as_mut().unwrap().z = -0.;
    only_changed(&positive, &t.fingerprint(&s.world), "residents");
}

#[test]
fn fingerprint_keeps_the_initial_order_when_current_ledgers_converge() {
    let source = include_str!("../../../scenes/production.jsonl");
    let (map, order) = source.split_once('\n').unwrap();
    for add in [
        Command::Reorder {
            request: 0,
            units: 1,
        },
        Command::Restock {
            stock: Stock {
                site: "store".into(),
                good: "grain".into(),
                units: 1,
            },
        },
    ] {
        let Command::Supply { mut plan } = serde_json::from_str(order).unwrap() else {
            unreachable!()
        };
        match &add {
            Command::Reorder { .. } => plan.requests[0].units += 1,
            Command::Restock { .. } => plan.stock[0].units += 1,
            _ => unreachable!(),
        }
        let mut larger = session(map);
        larger.execute(Command::Supply { plan }).unwrap();
        let mut s = session(source);
        let before = s.traffic().unwrap().fingerprint(&s.world);
        s.execute(add).unwrap();
        // Advance once to consume the dispatch wake bit on both paths.
        assert!(step(&mut s, 1) == step(&mut larger, 1));
        let after = s.traffic().unwrap().fingerprint(&s.world);
        assert_eq!(
            before.sections["initializer"],
            after.sections["initializer"]
        );
        only_changed(
            &after,
            &larger.traffic().unwrap().fingerprint(&larger.world),
            "initializer",
        );
    }
}

#[test]
fn fingerprint_separates_work_and_production_clocks() {
    let s = session(include_str!("../../../scenes/shift.jsonl"));
    let mut t = s.traffic().unwrap().clone();
    let before = t.fingerprint(&s.world);
    t.agents[0].task.as_mut().unwrap().ticks_left += 1;
    only_changed(&before, &t.fingerprint(&s.world), "work");

    let s = session(include_str!("../../../scenes/production.jsonl"));
    let mut t = s.traffic().unwrap().clone();
    let before = t.fingerprint(&s.world);
    t.supply.as_mut().unwrap().production[0].batch = Some(Batch::Runs { due: 42 });
    only_changed(&before, &t.fingerprint(&s.world), "production");
}
