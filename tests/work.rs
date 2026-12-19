use serde_json::{Value, json};
use strategy_engine::{
    Command, Session,
    traffic::{Phase, State, TrafficStatus},
};

fn shift() -> Session {
    let mut s = Session::default();
    for line in include_str!("../scenes/shift.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}
fn step(s: &mut Session, ticks: u32) {
    s.execute(Command::Step { ticks }).unwrap();
}
fn get(s: &mut Session, cmd: Command) -> Value {
    serde_json::to_value(s.execute(cmd).unwrap()).unwrap()
}

#[test]
fn preparation_gates_the_queue_and_arrival_starts_personal_work() {
    let mut s = shift();
    let c = get(&mut s, Command::StepCensus { ticks: 60 });
    assert_eq!(c["work"]["preparing"], 6);
    assert!(c.get("agents").is_none());
    assert_eq!(c, get(&mut s, Command::Census {}));
    let first = get(&mut s, Command::Resident { id: 0 });
    let second = get(&mut s, Command::Resident { id: 1 });
    assert_eq!(first["order"]["job"], "mill");
    assert_eq!(first["agent"]["task"]["ticks_left"], 60);
    assert_eq!(second["order"]["job"], "bag");
    assert_eq!(second["agent"]["task"]["phase"], "ready");
    assert_eq!(second["agent"]["wait_ticks"], 30);
    assert_eq!(get(&mut s, Command::Census {})["on_road"], 0);
    step(&mut s, 60);
    let t = s.traffic().unwrap();
    assert_eq!(t.agents[0].state, State::Walking);
    assert_eq!(t.agents[1].state, State::Queued);
    step(&mut s, 1097);
    for (delta, left, done) in [(0, 90, 0), (89, 1, 0), (1, 90, 1)] {
        step(&mut s, delta);
        let a = &s.traffic().unwrap().agents[0];
        assert_eq!(a.arrived_at, Some(1217));
        let task = a.task.as_ref().unwrap();
        assert_eq!(
            (task.phase, task.ticks_left, task.units_done),
            (Phase::Working, left, done)
        );
    }
    step(&mut s, 493);
    let census = get(&mut s, Command::Census {});
    assert_eq!(census["arrived"], 12);
    assert_eq!(census["status"], "running");
    assert_eq!(census["work"]["working"], 8);
    assert_eq!(census["work"]["units_done"], 53);
    step(&mut s, 3000);
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Complete);
    assert_eq!(t.tick, 2337);
    assert_eq!(t.work.unwrap().units_done, 84);
    let mut batch = shift();
    step(&mut batch, 3600);
    assert_eq!(
        serde_json::to_value(t).unwrap(),
        serde_json::to_value(batch.traffic()).unwrap()
    );
}

#[test]
fn a_blocked_crate_never_produces_and_other_lanes_finish() {
    let mut s = shift();
    let orders = json!([{"job":"pack","units":2,"unit_ticks":500}]);
    let mut command = json!({"op":"traffic","flows":[
        {"from":"bakery","to":"mill","cargo":"crate","count":1,"interval_ticks":1,"orders":orders},
        {"from":"bakery","to":"mill","count":1,"interval_ticks":1,"orders":orders}
    ]});
    s.execute(serde_json::from_value(command.clone()).unwrap())
        .unwrap();
    step(&mut s, 3600);
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Stalled);
    let (_, load) = t.shipments().next().unwrap();
    assert_eq!((load.carried, load.delivered), (1, 0));
    assert_eq!(t.agents[0].state, State::Blocked);
    assert_eq!(t.agents[0].task.as_ref().unwrap().units_done, 0);
    // At the front, the pack physically prevents the second worker from entering.
    assert_eq!(t.agents[1].state, State::Waiting);
    assert_eq!(t.work.unwrap().units_done, 0);
    command["flows"].as_array_mut().unwrap().reverse();
    s.execute(serde_json::from_value(command).unwrap()).unwrap();
    step(&mut s, 3600);
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Stalled);
    assert_eq!(t.agents[0].state, State::Arrived);
    assert_eq!(t.agents[1].state, State::Blocked);
    assert_eq!(t.work.unwrap().units_done, 2);
    assert_eq!(t.work.unwrap().finished, 1);
}

#[test]
fn invalid_orders_and_queries_do_not_replace_live_work() {
    let mut s = shift();
    step(&mut s, 1440);
    let before = serde_json::to_vec(s.traffic().unwrap()).unwrap();
    assert!(s.execute(Command::Resident { id: 12 }).is_err());
    assert!(s.execute(Command::StepCensus { ticks: 3601 }).is_err());
    let valid = json!({"job":"mill","units":1,"unit_ticks":1});
    for orders in [
        json!([valid, valid]),
        json!([{"job":"bad id","units":1,"unit_ticks":10}]),
        json!([{"job":"mill","units":0,"unit_ticks":10}]),
        json!([{"job":"mill","units":10,"unit_ticks":0}]),
    ] {
        let cmd = json!({"op":"traffic","flows":[{"from":"bakery","to":"mill","count":1,"interval_ticks":1,"orders":orders}]});
        assert!(s.execute(serde_json::from_value(cmd).unwrap()).is_err());
        assert!(serde_json::to_vec(s.traffic().unwrap()).unwrap() == before);
    }
}
