use serde_json::{Value, json};
use strategy_engine::{Command, Session, traffic::TrafficStatus};

fn scene() -> (Session, Value) {
    let mut lines = include_str!("../scenes/production.jsonl").lines();
    let mut s = Session::default();
    s.execute(serde_json::from_str(lines.next().unwrap()).unwrap())
        .unwrap();
    (s, serde_json::from_str(lines.next().unwrap()).unwrap())
}
fn send(s: &mut Session, v: Value) {
    s.execute(serde_json::from_value(v).unwrap()).unwrap();
}
fn step(s: &mut Session, ticks: u32) {
    s.execute(Command::Step { ticks }).unwrap();
}
fn stock(s: &Session, site: &str, good: &str) -> u32 {
    s.traffic()
        .unwrap()
        .supply
        .as_ref()
        .unwrap()
        .stock
        .iter()
        .find(|b| b.site == site && b.good == good)
        .unwrap()
        .units
}
fn refill(s: &mut Session) {
    send(
        s,
        json!({"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}),
    )
}

#[test]
fn grain_is_consumed_only_on_site_and_bread_waits_for_both_inputs() {
    let (mut s, recipe) = scene();
    send(&mut s, recipe);
    for tick in 0..=11747 {
        let t = s.traffic().unwrap();
        assert_eq!(t.tick, tick);
        let b = t.supply.as_ref().unwrap();
        let l = t.census().supply.unwrap();
        let supplied = if tick <= 8911 { 5 } else { 6 };
        assert_eq!(
            u64::from(l.available + l.reserved + l.carried) + l.consumed,
            supplied + l.produced
        );
        let mill = &b.production[0];
        let oven = &b.production[1];
        match tick {
            563 => {
                assert_eq!(stock(&s, "mill", "grain"), 2);
                assert_eq!(mill.due(), None);
            }
            564..=863 => {
                assert_eq!(stock(&s, "mill", "grain"), 0);
                assert_eq!(mill.due(), Some(864));
                assert_eq!(l.produced, 0);
            }
            864 => {
                assert_eq!(mill.finished, 1);
                assert_eq!(l.produced, 1);
            }
            8911 => {
                assert_eq!(t.status, TrafficStatus::Shortage);
                assert_eq!(stock(&s, "store", "bread"), 2);
                assert_eq!(stock(&s, "bakery", "flour"), 1);
                assert_eq!(stock(&s, "bakery", "fuel"), 0);
                assert_eq!(oven.due(), None);
                refill(&mut s);
            }
            8912..=9391 => {
                assert_eq!(stock(&s, "bakery", "flour"), 0);
                assert_eq!(oven.due(), Some(9392));
                assert_eq!(l.processing, 1);
                assert_eq!(l.idle, 6);
                assert_eq!(l.produced, 4);
            }
            9392 => {
                assert_eq!(l.produced, 6);
                assert_eq!(oven.finished, 2);
            }
            11747 => {
                assert_eq!(t.status, TrafficStatus::Complete);
                assert_eq!((l.delivered, l.consumed, l.produced), (10, 8, 6));
                assert_eq!(stock(&s, "store", "bread"), 4);
            }
            _ => {}
        }
        step(&mut s, 1);
    }
}

#[test]
fn idle_plan_carries_remaining_batches_but_never_exports_an_active_machine() {
    let (mut s, recipe) = scene();
    send(&mut s, recipe);
    for _ in 0..3 {
        step(&mut s, 3600);
    }
    let save = serde_json::to_value(s.execute(Command::SupplyPlan {}).unwrap()).unwrap();
    assert_eq!(save["plan"]["production"][0]["batches"], 0);
    assert_eq!(save["plan"]["production"][1]["batches"], 1);
    let (mut copy, _) = scene();
    send(&mut copy, json!({"op":"supply","plan":save["plan"]}));
    for session in [&mut copy, &mut s] {
        refill(session);
        step(session, 1);
        assert!(
            session
                .execute(Command::SupplyPlan {})
                .unwrap_err()
                .contains("batch")
        );
        step(session, 3600);
        assert_eq!(session.traffic().unwrap().status, TrafficStatus::Complete);
        assert_eq!(stock(session, "store", "bread"), 4);
    }
}

#[test]
fn completions_publish_before_ordered_claims_and_cannot_double_spend() {
    let (mut s, mut recipe) = scene();
    let p = &mut recipe["plan"];
    p["stock"] = json!([{"site":"mill","good":"wood","units":1}]);
    for r in p["requests"].as_array_mut().unwrap() {
        r["units"] = json!(0);
    }
    p["production"] = json!([
        {"site":"mill","inputs":[{"good":"fuel","units":1}],"output":{"good":"brick","units":2},"ticks":3,"batches":1},
        {"site":"mill","inputs":[{"good":"wood","units":1}],"output":{"good":"fuel","units":1},"ticks":2,"batches":1},
        {"site":"mill","inputs":[{"good":"fuel","units":1}],"output":{"good":"iron","units":1},"ticks":3,"batches":1}
    ]);
    send(&mut s, recipe);
    step(&mut s, 2);
    let jobs = &s.traffic().unwrap().supply.as_ref().unwrap().production;
    assert_eq!(jobs[0].due(), Some(5));
    assert_eq!(jobs[2].due(), None);
    step(&mut s, 10);
    assert_eq!(s.traffic().unwrap().tick, 5);
    assert_eq!(stock(&s, "mill", "brick"), 2);
    assert_eq!(stock(&s, "mill", "iron"), 0);
}

#[test]
fn invalid_production_never_replaces_existing_traffic() {
    let (mut s, recipe) = scene();
    send(&mut s, recipe.clone());
    step(&mut s, 700);
    let before = serde_json::to_vec(s.traffic().unwrap()).unwrap();
    for (key, value) in [
        ("ticks", json!(0)),
        ("site", json!("fountain")),
        ("output", json!({"good":"bread","units":u32::MAX})),
        (
            "inputs",
            json!([{"good":"grain","units":1},{"good":"grain","units":1}]),
        ),
        ("inputs", json!([])),
        ("inputs", json!([{"good":"grain","units":0}])),
    ] {
        let mut bad = recipe.clone();
        bad["plan"]["production"][0][key] = value;
        assert!(s.execute(serde_json::from_value(bad).unwrap()).is_err());
        assert!(serde_json::to_vec(s.traffic().unwrap()).unwrap() == before);
    }
}
