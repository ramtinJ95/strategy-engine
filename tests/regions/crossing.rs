use crate::helpers::step;
use serde_json::{Value, json};
use strategy_engine::{
    Session,
    traffic::{State, TrafficStatus},
};

fn crossing(modify: impl FnOnce(&mut Value)) -> Session {
    let mut scene = include_str!("../../scenes/crossing.jsonl").lines();
    let mut s = Session::default();
    s.execute(serde_json::from_str(scene.next().unwrap()).unwrap())
        .unwrap();
    let mut v: Value = serde_json::from_str(scene.next().unwrap()).unwrap();
    modify(&mut v["plan"]);
    s.execute(serde_json::from_value(v).unwrap()).unwrap();
    s
}

#[test]
fn raw_traffic_jams_but_a_reserved_stair_alternates_and_keeps_cargo() {
    let mut raw = crossing(|p| p["right_of_way"] = json!(false));
    step(&mut raw, 3600);
    let t = raw.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Stalled);
    assert_eq!(t.census().supply.unwrap().carried, 6);

    let mut s = crossing(|_| {});
    let mut order = Vec::new();
    for tick in 0..=4676 {
        let t = s.traffic().unwrap();
        assert_eq!(t.tick, tick);
        let c = t.census();
        let ledger = c.supply.unwrap();
        assert_eq!(ledger.available + ledger.reserved + ledger.carried, 6);
        assert_eq!(
            ledger.unclaimed + ledger.delivered + u64::from(ledger.reserved + ledger.carried),
            6
        );
        let mut active = None;
        for id in 0..6 {
            let r = t.resident(id).unwrap();
            if r.yield_to.is_some() {
                assert_eq!(r.agent.state, State::Queued);
                assert!(!r.carrying && r.agent.position.is_none());
            }
            if r.agent.position.is_some() {
                let leg = (r.agent.lane, r.returning);
                assert_eq!(*active.get_or_insert(leg), leg);
                if order.last() != Some(&leg) {
                    order.push(leg);
                }
            }
        }
        if tick == 610 {
            assert_eq!(t.resident(3).unwrap().yield_to, Some(0));
            assert_eq!((ledger.carried, ledger.reserved), (3, 3));
        }
        if tick == 1740 {
            assert_eq!(t.resident(0).unwrap().yield_to, Some(1));
            assert_eq!(t.agents[3].wait_ticks, 1179);
            assert_eq!((ledger.carried, ledger.delivered), (3, 3));
        }
        step(&mut s, 1);
    }
    assert_eq!(
        order,
        [
            (Some(0), false),
            (Some(1), false),
            (Some(0), true),
            (Some(1), true)
        ]
    );
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Complete);
    assert_eq!(t.census().supply.unwrap().delivered, 6);
    let mut batch = crossing(|_| {});
    step(&mut batch, 3600);
    step(&mut batch, 1077);
    assert!(
        serde_json::to_vec(t).unwrap() == serde_json::to_vec(batch.traffic().unwrap()).unwrap()
    );
}

#[test]
fn a_new_destination_still_uses_the_same_stair() {
    let mut s = crossing(|p| p["requests"][1]["to"] = json!("store"));
    let c = s.traffic().unwrap().census();
    assert_eq!(c.supply.unwrap().yielding_crews, 1);
    step(&mut s, 3600);
    step(&mut s, 1800);
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Complete);
}

#[test]
fn held_yielding_crew_can_be_released_even_after_the_leader_blocks() {
    let mut s = Session::default();
    for line in include_str!("../../scenes/crossing.jsonl").lines() {
        let mut v: Value = serde_json::from_str(line).unwrap();
        if v["op"] == "map" {
            v["plan"]["sites"]["bakery"]["door_angle"] = json!(0);
        }
        s.execute(serde_json::from_value(v).unwrap()).unwrap();
    }
    let order =
        |action| serde_json::from_value(json!({"op":"convoy","lane":1,"action":action})).unwrap();
    s.execute(order("hold")).unwrap();
    step(&mut s, 3600);
    let t = s.traffic().unwrap();
    assert_eq!((t.tick, t.status), (3600, TrafficStatus::Running));
    assert!(t.first_blocker().is_some());
    let held = t.resident(3).unwrap();
    assert!(held.held && held.yield_to == Some(0));
    assert!(held.agent.position.is_none() && !held.carrying);
    s.execute(order("release")).unwrap();
    step(&mut s, 1);
    // Releasing does not magically grant priority through a closed door.
    let c = s.traffic().unwrap().census();
    assert_eq!((c.status, c.held_lanes), (TrafficStatus::Stalled, 0));
}

#[test]
fn a_held_leader_keeps_its_grant_and_no_queued_load_leaves_early() {
    let mut s = crossing(|_| {});
    step(&mut s, 250);
    s.execute(serde_json::from_value(json!({"op":"convoy","lane":0,"action":"hold"})).unwrap())
        .unwrap();
    step(&mut s, 2000);
    let t = s.traffic().unwrap();
    assert_eq!(t.census().supply.unwrap().reserved, 3);
    assert_eq!(t.resident(3).unwrap().yield_to, Some(0));
    s.execute(serde_json::from_value(json!({"op":"convoy","lane":0,"action":"release"})).unwrap())
        .unwrap();
    step(&mut s, 3600);
    step(&mut s, 1200);
    assert_eq!(s.traffic().unwrap().status, TrafficStatus::Complete);
}

#[test]
fn repeated_requests_do_not_starve_the_other_direction() {
    let mut s = crossing(|p| {
        for i in 0..2 {
            p["stock"][i]["units"] = json!(9);
            p["requests"][i]["units"] = json!(9);
        }
    });
    for _ in 0..4 {
        step(&mut s, 3600);
    }
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Complete);
    assert_eq!(t.census().supply.unwrap().delivered, 18);
}
