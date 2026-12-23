use serde_json::json;
use strategy_engine::{
    Command, Session,
    traffic::{Phase, State, TrafficStatus},
};

fn load(scene: &str) -> Session {
    let mut s = Session::default();
    for line in scene.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}
const RUN: &str = include_str!("../scenes/shuttle.jsonl");

#[test]
fn the_same_four_carriers_deliver_twelve_and_never_haul_on_the_way_home() {
    let mut s = load(RUN);
    let mut last_units = 0;
    for tick in 0..=6737 {
        let t = s.traffic().unwrap();
        assert_eq!(t.tick, tick);
        let c = t.census();
        let m = c.cargo.unwrap();
        assert_eq!(c.total, 4);
        assert_eq!(c.arrived + c.queued + c.on_road, 4);
        assert_eq!(m.at_source + m.carried + m.delivered, 12);
        let units = c.work.unwrap().units_done;
        assert!(units >= last_units);
        last_units = units;
        let mut carrying = 0;
        for id in 0..4 {
            let r = t.resident(id).unwrap();
            let task = r.agent.task.as_ref().unwrap();
            assert_eq!(
                r.order.unwrap().job,
                if id % 2 == 0 { "unload" } else { "sort" }
            );
            assert_eq!(task.order, id % 2);
            carrying += u32::from(r.carrying);
            if r.returning {
                assert!(!r.carrying);
                assert_eq!((r.from, r.to), (Some("mill"), Some("bakery")));
                assert_eq!(task.phase, Phase::Returning);
                assert_eq!(units, 12 * u64::from(r.trip));
            }
        }
        assert_eq!(carrying, m.carried);
        let first = t.resident(0).unwrap();
        match tick {
            1300 => assert_eq!(
                first.agent.task.as_ref().unwrap().phase,
                Phase::AwaitingReturn
            ),
            1481 => {
                assert_eq!(units, 12);
                assert_eq!(c.returning, 0);
            }
            1482 => {
                assert_eq!(c.returning, 4);
                assert_eq!(first.agent.state, State::Walking);
            }
            2628 => {
                assert_eq!(first.trip, 2);
                assert_eq!(first.agent.task.as_ref().unwrap().ticks_left, 60);
            }
            2688 => {
                assert!(first.carrying);
                assert_eq!(m.delivered, 4);
            }
            6737 => {
                assert_eq!(t.status, TrafficStatus::Complete);
                assert_eq!(units, 36);
                assert_eq!(m.delivered, 12);
            }
            _ => {}
        }
        s.execute(Command::Step { ticks: 1 }).unwrap();
    }
    let mut batch = load(RUN);
    for ticks in [3600, 6738 - 3600] {
        batch.execute(Command::StepCensus { ticks }).unwrap();
    }
    assert_eq!(
        serde_json::to_value(s.traffic()).unwrap(),
        serde_json::to_value(batch.traffic()).unwrap()
    );
}

#[test]
fn a_blocked_convoy_keeps_future_stock_and_invalid_replacements_are_atomic() {
    let mut s = load(&RUN.replace("\"seed\":5", "\"seed\":1"));
    s.execute(Command::Step { ticks: 3600 }).unwrap();
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Stalled);
    let c = t.census();
    let m = c.cargo.unwrap();
    assert_eq!((m.at_source, m.carried, m.delivered), (8, 4, 0));
    assert_eq!(c.work.unwrap().units_done, 0);
    for trips in [0, 257] {
        let bad = json!({"op":"traffic","flows":[{"from":"bakery","to":"mill","count":1,"interval_ticks":1,"trips":trips}]});
        assert!(s.execute(serde_json::from_value(bad).unwrap()).is_err());
    }
    assert_eq!(s.traffic().unwrap().tick, c.tick);
}

#[test]
fn a_run_without_work_can_turn_and_does_not_wait_for_other_lanes() {
    let mut s = Session::default();
    for line in include_str!("../scenes/avenues.jsonl").lines() {
        let mut cmd = serde_json::from_str(line).unwrap();
        if let Command::Traffic { flows } = &mut cmd {
            flows.truncate(2);
            flows[0].trips = 2;
            flows[0].count = 1;
            flows[1].count = 3;
            flows[1].interval_ticks = 3600;
        }
        s.execute(cmd).unwrap();
    }
    for _ in 0..2 {
        s.execute(Command::Step { ticks: 3000 }).unwrap();
    }
    let t = s.traffic().unwrap();
    assert!(t.resident(0).unwrap().returning);
    assert_eq!(t.agents[3].state, State::Queued);
    for _ in 0..3 {
        s.execute(Command::Step { ticks: 3600 }).unwrap();
    }
    assert_eq!(s.traffic().unwrap().status, TrafficStatus::Complete);
}

#[test]
fn maximum_stock_is_not_a_sixteen_bit_counter() {
    let mut s = load(RUN);
    let cmd = json!({"op":"traffic","flows":[{"from":"bakery","to":"mill","cargo":"crate","count":16384,"interval_ticks":1,"trips":256}]});
    s.execute(serde_json::from_value(cmd).unwrap()).unwrap();
    let load = s.traffic().unwrap().census().cargo.unwrap();
    assert_eq!(load.at_source + load.carried, 4194304);
}
