use serde_json::{Value, json};
use strategy_engine::{
    Command, Part, Session,
    traffic::{Flow, State, TrafficStatus},
};

fn setup(map: &str) -> Session {
    let mut s = Session::default();
    s.execute(Command::Map {
        plan: serde_json::from_str(map).unwrap(),
    })
    .unwrap();
    s
}
fn flow(count: u16, interval_ticks: u32) -> Flow {
    Flow {
        from: "bakery".into(),
        to: "mill".into(),
        count,
        interval_ticks,
    }
}
fn step(s: &mut Session, ticks: u32) {
    s.execute(Command::Step { ticks }).unwrap();
}
fn snapshot(s: &Session) -> Value {
    serde_json::to_value(s.traffic().unwrap()).unwrap()
}

#[test]
fn switchback_queues_preserve_clearance_and_account_for_every_lost_tick() {
    let mut s = setup(include_str!("../scenes/highroad.json"));
    s.execute(Command::Traffic {
        flows: vec![flow(50, 24)],
    })
    .unwrap();
    for _ in 0..4700 {
        step(&mut s, 1);
        let agents = &s.traffic().unwrap().agents;
        for (i, a) in agents.iter().enumerate() {
            if let Some(p) = a.position {
                for q in agents[..i].iter().filter_map(|b| b.position) {
                    let d = (p - q).abs();
                    assert!(
                        d.x >= 0.6 || d.z >= 0.6 || d.y >= 1.8,
                        "overlap at {p} and {q}"
                    );
                }
            }
        }
    }
    let trial = s.traffic().unwrap();
    assert_eq!(trial.status, TrafficStatus::Complete);
    assert_eq!(trial.arrived, 50);
    assert_eq!(trial.agents[0].arrived_at, Some(2610));
    assert!(trial.agents[49].wait_ticks > 0);
    for a in &trial.agents {
        assert_eq!(a.arrived_at, Some(a.release + 2610 + a.wait_ticks));
        assert!(a.position.is_none());
    }
    let mut batch = setup(include_str!("../scenes/highroad.json"));
    batch
        .execute(Command::Traffic {
            flows: vec![flow(50, 24)],
        })
        .unwrap();
    step(&mut batch, 3600);
    step(&mut batch, 3600);
    assert_eq!(snapshot(&s), snapshot(&batch));
}

#[test]
fn stairs_follow_the_solo_forecast_and_opposing_flows_do_not_pass_through_each_other() {
    let mut s = setup(include_str!("../scenes/hillside.json"));
    s.execute(Command::Traffic {
        flows: vec![flow(4, 1)],
    })
    .unwrap();
    step(&mut s, 620);
    let agent = &s.traffic().unwrap().agents[0];
    let pos = agent.position.unwrap();
    assert_eq!(pos.x, 2.);
    assert!((pos.y - 2.49136).abs() < 0.001);
    step(&mut s, 1600);
    let trial = s.traffic().unwrap();
    assert_eq!(trial.arrived, 4);
    assert_eq!(trial.agents[0].arrived_at, Some(1078));
    s.execute(Command::Traffic {
        flows: vec![
            flow(1, 1),
            Flow {
                from: "mill".into(),
                to: "bakery".into(),
                ..flow(1, 1)
            },
        ],
    })
    .unwrap();
    step(&mut s, 3000);
    let stuck = s.traffic().unwrap();
    assert_eq!(stuck.status, TrafficStatus::Stalled);
    assert!(stuck.agents.iter().all(|a| a.state == State::Waiting));
    assert!(stuck.first_blocker().is_none());
    let frozen = snapshot(&s);
    step(&mut s, 20);
    assert_eq!(snapshot(&s), frozen);
}

#[test]
fn blockages_are_physical_and_invalid_commands_preserve_all_agents() {
    let mut map: Value = serde_json::from_str(include_str!("../scenes/courtyard.json")).unwrap();
    map["sites"]["mill"]["door_angle"] = json!(0);
    let mut s = setup(&map.to_string());
    s.execute(Command::Traffic {
        flows: vec![flow(3, 30)],
    })
    .unwrap();
    step(&mut s, 320);
    let before = snapshot(&s);
    for flows in [
        vec![],
        vec![flow(0, 2)],
        vec![flow(1, 0)],
        vec![flow(129, 1)],
        vec![flow(1, 1); 17],
        vec![
            flow(1, 1),
            Flow {
                to: "absent".into(),
                ..flow(3, 1)
            },
        ],
    ] {
        assert!(s.execute(Command::Traffic { flows }).is_err());
    }
    assert!(s.execute(Command::MoveStairs { x: 2. }).is_err());
    assert_eq!(snapshot(&s), before);
    step(&mut s, 1600);
    let stuck = s.traffic().unwrap();
    assert_eq!(stuck.status, TrafficStatus::Stalled);
    let hit = stuck.first_blocker().unwrap();
    assert_eq!(hit.part, Part::Door);
    assert_eq!(hit.site, "mill");
    assert_eq!(stuck.agents[0].position, Some(hit.position));
    assert_eq!(stuck.arrived, 0);
    s.execute(Command::Remove {
        id: "fountain".into(),
    })
    .unwrap();
    assert!(s.traffic().is_none());
}
