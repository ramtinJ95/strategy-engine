use serde_json::{Value, json};
use strategy_engine::{
    Command, Session,
    traffic::{State, TrafficStatus},
};

fn send(s: &mut Session, v: Value) -> Value {
    serde_json::to_value(s.execute(serde_json::from_value(v).unwrap()).unwrap()).unwrap()
}
fn fixture() -> (Session, Value) {
    let mut scene = include_str!("../scenes/supply.jsonl").lines();
    let mut s = Session::default();
    s.execute(serde_json::from_str(scene.next().unwrap()).unwrap())
        .unwrap();
    (s, serde_json::from_str(scene.next().unwrap()).unwrap())
}
fn step(s: &mut Session, ticks: u32) {
    s.execute(Command::Step { ticks }).unwrap();
}
fn reject(s: &mut Session, v: Value, reason: &str) {
    let before = serde_json::to_vec(s.traffic().unwrap()).unwrap();
    let e = s.execute(serde_json::from_value(v).unwrap()).unwrap_err();
    assert!(e.contains(reason), "{e}");
    assert!(before == serde_json::to_vec(s.traffic().unwrap()).unwrap());
}

#[test]
fn one_crew_switches_goods_and_destinations_then_waits_for_stock() {
    let (mut s, start) = fixture();
    send(&mut s, start);
    let spare = s.traffic().unwrap().resident(1).unwrap();
    assert_eq!(spare.agent.state, State::Idle);
    assert_eq!(spare.request, None);
    assert_eq!((spare.from, spare.to), (Some("mill"), Some("mill")));
    for tick in 0..=5638 {
        let t = s.traffic().unwrap();
        assert_eq!(t.tick, tick);
        let c = t.census();
        let ledger = c.supply.unwrap();
        assert_eq!(ledger.available + ledger.reserved + ledger.carried, 6);
        assert_eq!(
            ledger.delivered + ledger.unclaimed + u64::from(ledger.reserved + ledger.carried),
            7
        );
        assert_eq!(ledger.idle + c.arrived + c.on_road + c.queued, 3);
        assert_eq!(
            (0..3).filter(|&i| t.resident(i).unwrap().carrying).count(),
            ledger.carried as usize
        );
        let board = t.supply.as_ref().unwrap();
        for r in &board.requests {
            let at_target = board
                .stock
                .iter()
                .find(|b| b.good == r.demand.good && b.site == r.demand.to)
                .unwrap();
            assert_eq!(at_target.units, r.delivered);
        }
        if tick == 1620 {
            assert_eq!(ledger.carried, 3);
            assert!((0..3).all(|id| t.resident(id).unwrap().request == Some(1)));
        }
        step(&mut s, 1);
    }
    assert_eq!(s.traffic().unwrap().status, TrafficStatus::Shortage);
    let save = send(&mut s, json!({"op":"supply_plan"}));
    let (mut restored, _) = fixture();
    send(&mut restored, json!({"op":"supply","plan":save["plan"]}));
    assert_eq!(send(&mut restored, json!({"op":"supply_plan"})), save);
    for sess in [&mut restored, &mut s] {
        send(
            sess,
            json!({"op":"restock","stock":{"site":"mill","good":"timber","units":1}}),
        );
        step(sess, 2000);
        let t = sess.traffic().unwrap();
        assert_eq!(t.status, TrafficStatus::Complete);
        assert_eq!(t.census().supply.unwrap().available, 7);
    }
    assert_eq!(s.traffic().unwrap().tick, 6691);
    assert_eq!(
        send(&mut restored, json!({"op":"supply_plan"})),
        send(&mut s, json!({"op":"supply_plan"}))
    );
}

#[test]
fn simultaneous_claims_cannot_double_book_goods_or_demand() {
    let (mut s, mut start) = fixture();
    let plan = &mut start["plan"];
    plan["crews"] =
        json!([{"home":"mill","count":3},{"home":"mill","count":3},{"home":"mill","count":3}]);
    plan["requests"][0]["units"] = json!(0);
    for (stock, wanted) in [(4, 9), (9, 4)] {
        plan["stock"][1]["units"] = json!(stock);
        plan["requests"][1]["units"] = json!(wanted);
        let v = send(&mut s, json!({"op":"supply","plan":plan}));
        assert_eq!(v["lanes"][0]["active"], 3);
        assert_eq!(v["lanes"][1]["active"], 1);
        assert_eq!(v["lanes"][2]["active"], 0);
        let totals = s.traffic().unwrap().census().supply.unwrap();
        assert_eq!(totals.idle, 5);
        assert_eq!(totals.reserved + totals.carried, 4);
        assert_eq!(totals.unclaimed, wanted - 4);
        assert_eq!(totals.available, stock - 4 + 1);
    }
}

#[test]
fn a_new_request_does_not_preempt_held_cargo_or_take_it_twice() {
    let (mut s, start) = fixture();
    send(&mut s, start);
    step(&mut s, 100);
    send(&mut s, json!({"op":"convoy","lane":0,"action":"hold"}));
    let p = s.traffic().unwrap().agents[0].position;
    send(&mut s, json!({"op":"reorder","request":0,"units":2}));
    send(
        &mut s,
        json!({"op":"restock","stock":{"site":"mill","good":"timber","units":3}}),
    );
    step(&mut s, 350);
    let t = s.traffic().unwrap();
    assert_eq!(t.agents[0].position, p);
    let l = t.census().supply.unwrap();
    assert_eq!((l.carried, l.available, l.unclaimed), (1, 8, 8));
    send(&mut s, json!({"op":"convoy","lane":0,"action":"release"}));
    for _ in 0..3 {
        step(&mut s, 3600);
    }
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Complete);
    let l = t.census().supply.unwrap();
    assert_eq!((l.delivered, l.available, l.idle), (9, 9, 3));
}

#[test]
fn invalid_supply_changes_are_atomic_and_export_never_loses_a_claim() {
    let (mut s, mut start) = fixture();
    send(&mut s, start.clone());
    reject(&mut s, json!({"op":"supply_plan"}), "home");
    reject(
        &mut s,
        json!({"op":"restock","stock":{"site":"mill","good":"grain","units":u32::MAX}}),
        "too many",
    );
    reject(
        &mut s,
        json!({"op":"restock","stock":{"site":"store","good":"grain","units":1}}),
        "no request",
    );
    reject(
        &mut s,
        json!({"op":"reorder","request":1,"units":u32::MAX}),
        "too many",
    );
    reject(
        &mut s,
        json!({"op":"reorder","request":2,"units":1}),
        "unknown request",
    );
    start["plan"]["crews"][0]["count"] = json!(16385);
    reject(&mut s, start.clone(), "residents");
    start["plan"]["crews"][0] = json!({"home":"bakery","count":3});
    reject(&mut s, start, "no crew");
}

#[test]
fn delivered_inventory_can_fund_another_depot() {
    let (mut s, mut start) = fixture();
    start["plan"]["crews"] = json!([{"home":"mill","count":1},{"home":"store","count":1}]);
    start["plan"]["stock"] = json!([{"site":"mill","good":"timber","units":1}]);
    start["plan"]["requests"] = json!([
        {"from":"mill","to":"store","good":"timber","units":1},
        {"from":"store","to":"bakery","good":"timber","units":1}
    ]);
    send(&mut s, start);
    step(&mut s, 524);
    assert_eq!(s.traffic().unwrap().agents[1].state, State::Idle);
    step(&mut s, 1);
    assert_eq!(s.traffic().unwrap().census().supply.unwrap().available, 1);
    step(&mut s, 1);
    assert_eq!(s.traffic().unwrap().resident(1).unwrap().request, Some(1));
    assert_eq!(s.traffic().unwrap().census().supply.unwrap().available, 0);
}
