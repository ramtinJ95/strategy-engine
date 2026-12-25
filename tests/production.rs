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
fn idle_plan_carries_what_is_still_asked_but_never_exports_an_active_machine() {
    let (mut s, recipe) = scene();
    send(&mut s, recipe);
    for _ in 0..3 {
        step(&mut s, 3600);
    }
    let save = serde_json::to_value(s.execute(Command::SupplyPlan {}).unwrap()).unwrap();
    // All the grain came. Half the bread is still to be baked and carried.
    assert_eq!(save["plan"]["requests"][0]["units"], 0);
    assert_eq!(save["plan"]["requests"][2]["units"], 2);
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
    p["needs"] = json!([
        {"site":"mill","good":"brick","schedule":{"units":2,"ticks":1000}},
        {"site":"mill","good":"iron","schedule":{"units":1,"ticks":1000}}
    ]);
    send(&mut s, recipe);
    step(&mut s, 2);
    let jobs = &s.traffic().unwrap().supply.as_ref().unwrap().production;
    assert_eq!(jobs[0].due(), Some(5));
    assert_eq!(jobs[2].due(), None);
    step(&mut s, 10);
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

/// The day after the first: whoever eats keeps the chain at work for as long
/// as there is grain, and it goes on by itself once there is grain again.
#[test]
fn a_need_keeps_the_chain_at_work_and_a_restock_starts_it_again() {
    let (mut s, mut recipe) = scene();
    recipe["plan"]["needs"] = json!([
        {"site":"store","good":"bread","schedule":{"units":1,"ticks":12000},"keeps":2}
    ]);
    send(&mut s, recipe);
    let hours = |s: &mut Session, n: u32| (0..n).for_each(|_| step(s, 3600));
    let state = |s: &Session| {
        let board = s.traffic().unwrap().supply.as_ref().unwrap();
        let made: Vec<_> = board.production.iter().map(|job| job.finished).collect();
        (made, board.needs[0].missed)
    };
    hours(&mut s, 17);
    let (first, _) = state(&s);
    hours(&mut s, 4);
    let (still, short) = state(&s);
    assert!(short > 0 && still == first, "made out of nothing");

    for (site, good) in [("store", "grain"), ("bakery", "fuel")] {
        let stock = json!({"site":site,"good":good,"units":16});
        send(&mut s, json!({"op":"restock","stock":stock}));
    }
    hours(&mut s, 7);
    let (then, short) = state(&s);
    assert!(then[0] > first[0] && then[1] > first[1]);
    // From then on it is never short, and no more is made than is asked for.
    for _ in 0..12 {
        hours(&mut s, 1);
        assert!(stock(&s, "store", "bread") <= 4);
    }
    assert!(state(&s).1 == short && stock(&s, "store", "grain") > 0);
}

/// Two places can bring the bread and only one has any: what is ordered from
/// the other goes over to it, once, and stays there when both have some.
#[test]
fn what_is_ordered_follows_the_goods_among_those_who_bring_them() {
    let (mut s, _) = scene();
    let bread = |site: &str, units: u32| json!({"site":site,"good":"bread","units":units});
    let order = |from: &str| json!({"from":from,"to":"bakery","good":"bread","units":1});
    send(
        &mut s,
        json!({"op":"supply","plan":{
            "crews":[{"home":"store","count":1},{"home":"mill","count":1}],
            "stock":[bread("mill", 8), bread("bakery", 1)],
            "requests":[order("store"), order("mill")],
            "needs":[{"site":"bakery","good":"bread","schedule":{"units":1,"ticks":6000},"keeps":3}]}}),
    );
    let orders = |s: &Session| {
        let board = s.traffic().unwrap().supply.as_ref().unwrap();
        let units: Vec<_> = board.requests.iter().map(|r| r.demand.units).collect();
        (units, board.needs[0].missed)
    };
    let all = |s: &Session| orders(s).0.iter().sum::<u32>();
    let ordered = all(&s);
    step(&mut s, 3600);
    step(&mut s, 2300);
    // Nothing waits where there is none, and it is as much as before.
    let board = s.traffic().unwrap().supply.as_ref().unwrap();
    assert!(stock(&s, "store", "bread") == 0 && board.requests[0].unclaimed == 0);
    assert!(all(&s) == ordered && stock(&s, "bakery", "bread") == 3);

    send(&mut s, json!({"op":"restock","stock":bread("store", 8)}));
    let mut before = orders(&s).0;
    for _ in 0..60 {
        step(&mut s, 600);
        let (now, missed) = orders(&s);
        assert!(missed == 0 && now.iter().zip(&before).all(|(now, then)| now >= then));
        before = now;
    }
    assert!(before[0] > 0 && before[1] > 2, "{before:?}");
}
