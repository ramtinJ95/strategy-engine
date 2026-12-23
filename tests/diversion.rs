use serde_json::{Value, json};
use strategy_engine::{
    Command, Session,
    traffic::{Control, State, TrafficStatus},
};

fn scene(trips: u16, other: bool) -> Session {
    let mut s = Session::default();
    for line in include_str!("../scenes/diversion.jsonl").lines() {
        let mut v: Value = serde_json::from_str(line).unwrap();
        if v["op"] == "map" && other {
            let sites = v["plan"]["sites"].as_object_mut().unwrap();
            sites.remove("fir");
            for (id, x) in [("west_gate", -4), ("east_gate", 4)] {
                sites.insert(
                    id.into(),
                    json!({"center":[x,-12],"size":[5,5],"door":"south","door_angle":90}),
                );
            }
        }
        if v["op"] == "traffic" {
            v["flows"][0]["trips"] = json!(trips);
            if other {
                v["flows"].as_array_mut().unwrap().push(json!({
                    "from":"west_gate","to":"east_gate","count":1,"interval_ticks":1,
                    "orders":[{"job":"pack","units":3,"unit_ticks":40}]
                }));
            }
        }
        s.execute(serde_json::from_value(v).unwrap()).unwrap();
    }
    s
}
fn step(s: &mut Session, ticks: u32) {
    s.execute(Command::Step { ticks }).unwrap();
}
fn issue(s: &mut Session, action: Control) {
    s.execute(Command::Convoy { lane: 0, action }).unwrap();
}
fn rejected(s: &mut Session, lane: usize, action: Control, reason: &str) {
    let before = serde_json::to_vec(s.traffic().unwrap()).unwrap();
    let err = s.execute(Command::Convoy { lane, action }).unwrap_err();
    assert!(err.contains(reason), "{err}");
    assert!(serde_json::to_vec(s.traffic().unwrap()).unwrap() == before);
}

#[test]
fn loaded_walkers_wait_without_losing_time_or_stock_and_keep_their_ids() {
    let mut s = scene(1, false);
    let world = serde_json::to_vec(&s.world).unwrap();
    let positions = |s: &Session| {
        s.traffic()
            .unwrap()
            .agents
            .iter()
            .map(|a| a.position.unwrap())
            .collect::<Vec<_>>()
    };
    let before = positions(&s);
    issue(&mut s, Control::Hold);
    step(&mut s, 120);
    issue(&mut s, Control::Avoid("bridge".into()));
    assert_eq!(before, positions(&s));
    let t = s.traffic().unwrap();
    assert_eq!(t.tick, 280);
    assert_eq!(t.census().held_lanes, 1);
    for id in 0..4 {
        let r = t.resident(id).unwrap();
        assert!(r.held && r.carrying);
        assert_eq!(r.agent.wait_ticks, 120);
        assert_eq!(r.agent.state, State::Waiting);
    }
    issue(&mut s, Control::Release);
    step(&mut s, 360);
    assert_eq!(positions(&s)[0].z, -6.);
    assert_eq!(s.traffic().unwrap().census().cargo.unwrap().carried, 4);
    step(&mut s, 1800);
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Complete);
    assert_eq!(t.census().cargo.unwrap().delivered, 4);
    assert_eq!(t.work.unwrap().units_done, 8);
    assert!(serde_json::to_vec(&s.world).unwrap() == world);
    let mut direct = scene(1, false);
    step(&mut direct, 1800);
    let there = |s: &Session| s.traffic().unwrap().agents[0].arrived_at.unwrap();
    assert!(there(&direct) + 120 < there(&s), "the way round is longer");
}

#[test]
fn can_still_take_the_turn_at_the_fork() {
    let mut s = scene(1, false);
    step(&mut s, 65);
    issue(&mut s, Control::Hold);
    let fork = s.traffic().unwrap().agents[0].position.unwrap();
    assert_eq!((fork.x, fork.z), (-4., 0.));
    issue(&mut s, Control::Avoid("bridge".into()));
    issue(&mut s, Control::Release);
    step(&mut s, 1);
    let turned = s.traffic().unwrap().agents[0].position.unwrap();
    assert_eq!(fork.x, turned.x);
    assert!(turned.z < fork.z);
}

#[test]
fn rejecting_an_order_is_atomic_even_one_tick_past_the_fork() {
    let mut s = scene(1, false);
    rejected(&mut s, 1, Control::Hold, "unknown lane");
    rejected(&mut s, 0, Control::Avoid("bridge".into()), "hold");
    issue(&mut s, Control::Hold);
    for (name, reason) in [
        ("absent", "unknown"),
        ("approach", "no road connection"),
        ("ridge", "does not change"),
    ] {
        rejected(&mut s, 0, Control::Avoid(name.into()), reason);
    }
    issue(&mut s, Control::Release);
    step(&mut s, 66);
    issue(&mut s, Control::Hold);
    rejected(
        &mut s,
        0,
        Control::Avoid("bridge".into()),
        "passed the fork",
    );
    issue(&mut s, Control::Release);
    step(&mut s, 1800);
    assert_eq!(s.traffic().unwrap().status, TrafficStatus::Complete);
    rejected(&mut s, 0, Control::Hold, "running");
}

#[test]
fn detour_merges_new_conflicts_but_does_not_hold_unrelated_workers() {
    let mut s = scene(1, true);
    assert_eq!(s.traffic().unwrap().census().districts, 2);
    issue(&mut s, Control::Hold);
    issue(&mut s, Control::Avoid("bridge".into()));
    assert_eq!(s.traffic().unwrap().census().districts, 1);
    step(&mut s, 800);
    let t = s.traffic().unwrap();
    assert_eq!(t.agents[4].state, State::Arrived);
    assert_eq!(t.work.unwrap().units_done, 3);
    assert_eq!(t.census().cargo.unwrap().carried, 4);
    issue(&mut s, Control::Release);
    step(&mut s, 2000);
    assert_eq!(s.traffic().unwrap().status, TrafficStatus::Complete);
}

#[test]
fn disjoint_crews_run_together_and_a_detour_cannot_take_a_reserved_road() {
    let mut s = scene(1, true);
    s.execute(serde_json::from_value(json!({"op":"supply","plan":{
        "crews":[{"home":"bakery","count":1},{"home":"west_gate","count":1}],
        "stock":[{"site":"bakery","good":"bread","units":1},{"site":"west_gate","good":"timber","units":1}],
        "requests":[{"from":"bakery","to":"mill","good":"bread","units":1},
            {"from":"west_gate","to":"east_gate","good":"timber","units":1}]
    }})).unwrap()).unwrap();
    step(&mut s, 100);
    assert_eq!(s.traffic().unwrap().census().on_road, 2);
    issue(&mut s, Control::Hold);
    rejected(&mut s, 0, Control::Avoid("bridge".into()), "right of way");
    step(&mut s, 1600);
    assert_eq!(s.traffic().unwrap().agents[1].state, State::Idle);
    issue(&mut s, Control::Avoid("bridge".into()));
    issue(&mut s, Control::Release);
    step(&mut s, 3000);
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Complete);
    assert_eq!(t.census().supply.unwrap().delivered, 2);
}

#[test]
fn one_detour_expires_before_the_empty_return() {
    let mut s = scene(2, false);
    issue(&mut s, Control::Hold);
    issue(&mut s, Control::Avoid("bridge".into()));
    rejected(&mut s, 0, Control::Avoid("approach".into()), "already");
    issue(&mut s, Control::Release);
    step(&mut s, 1500);
    let t = s.traffic().unwrap();
    assert!(t.resident(0).unwrap().returning);
    assert_eq!(
        serde_json::to_value(t).unwrap()["lanes"][0]["forecast"]["distance"],
        23.
    );
    step(&mut s, 950);
    let t = s.traffic().unwrap();
    assert_eq!(t.resident(0).unwrap().trip, 2);
    assert_eq!(
        serde_json::to_value(t).unwrap()["lanes"][0]["forecast"]["distance"],
        23.
    );
    step(&mut s, 1500);
    let t = s.traffic().unwrap();
    assert_eq!(t.census().cargo.unwrap().delivered, 8);
    assert_eq!(t.work.unwrap().units_done, 16);
}
