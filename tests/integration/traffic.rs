#[path = "../traffic/diversion.rs"]
mod diversion;
#[path = "../traffic/motion.rs"]
mod motion;
#[path = "../traffic/production.rs"]
mod production;
#[path = "../traffic/shuttle.rs"]
mod shuttle;
#[path = "../traffic/supply.rs"]
mod supply;
#[path = "../traffic/surface_distance.rs"]
mod surface_distance;
#[path = "../traffic/work.rs"]
mod work;

use crate::helpers::step;
use serde_json::{Value, json};
use strategy_engine::{
    Command, Part, Session,
    traffic::{Cargo, Control, Flow, State, TrafficStatus},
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
        trips: 1,
        cargo: None,
        orders: Vec::new(),
    }
}
fn snapshot(s: &Session) -> Value {
    serde_json::to_value(s.traffic().unwrap()).unwrap()
}

#[test]
fn lane_distance_uses_accepted_arcs_and_counts_the_final_fraction_once() {
    let mut map: Value = serde_json::from_str(include_str!("../../scenes/highroad.json")).unwrap();
    map["sites"]["mill"]["center"][0] = json!(14.015625);
    let mut s = setup(&map.to_string());
    s.execute(Command::Traffic {
        flows: vec![flow(2, 1)],
    })
    .unwrap();
    // At tick ten the second walker is past release but still in the doorway queue.
    assert_eq!(distances(&mut s, 10, 333_333), [333_333]);
    s.execute(Command::Traffic {
        flows: vec![flow(1, 1)],
    })
    .unwrap();
    // From x=-11.5: 22.5 east, 10 south, 22 west, 10 south, 22.515625 east.
    let a = distances(&mut s, 675, 22_500_000)[0];
    let b = distances(&mut s, 1935, 87_000_000)[0];
    let c = distances(&mut s, 1, 87_015_625)[0];
    assert_eq!((b - a, c - b, c - a), (64_500_000, 15_625, 64_515_625));
    assert_eq!(distances(&mut s, 100, 87_015_625), [c]);
}

fn distances(s: &mut Session, ticks: u32, total: u64) -> Vec<u64> {
    step(s, ticks);
    let strategy_engine::Reply::LaneDistance(d) = s.execute(Command::LaneDistance {}).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(d.total_um, total);
    d.lanes_um
}

#[test]
fn lane_distance_avenues_rounds_each_prefix_and_freezes_only_the_held_lane() {
    let mut s = Session::default();
    for line in include_str!("../../scenes/avenues.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    // At 2 m/s, 25/30 and 1/30 m round separately; 126 have not spawned.
    assert_eq!(distances(&mut s, 25, 55_466_624), [866_666; 64]);
    // All 128 per lane: elapsed = tick - 24*i, average tick - 1524.
    // The fractional µm round down by 1/3 at 3100, up by 1/3 at 3200.
    let a = distances(&mut s, 3075, 430_353_063_936);
    let b = distances(&mut s, 100, 457_659_736_064);
    s.execute(Command::Convoy {
        lane: 0,
        action: strategy_engine::traffic::Control::Hold,
    })
    .unwrap();
    let c = distances(&mut s, 264, 528_622_936_064);
    assert_eq!(a, [6_724_266_624; 64]);
    assert_eq!(b, [7_150_933_376; 64]);
    assert_eq!(c.len(), 64);
    for i in 0..64 {
        let held = if i == 0 { 0 } else { 1_126_400_000 }; // 128 × 264/30 m
        assert_eq!(c[i] - b[i], held);
        assert_eq!(c[i] - a[i], 426_666_752 + held);
    }
}

#[test]
fn lane_distance_keeps_the_prefix_after_refusal_and_diversion() {
    let mut s = Session::default();
    for line in include_str!("../../scenes/diversion.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let order = |action| Command::Convoy { lane: 0, action };
    s.execute(order(Control::Hold)).unwrap();
    // At tick 160 each of 160, 130, 100, 70 ticks / 30 rounds down.
    let held = distances(&mut s, 0, 15_333_332);
    assert_eq!(
        s.execute(order(Control::Avoid("ridge".into())))
            .unwrap_err(),
        "avoiding ridge does not change this route"
    );
    assert_eq!(distances(&mut s, 0, 15_333_332), held);
    s.execute(order(Control::Avoid("bridge".into()))).unwrap();
    assert_eq!(distances(&mut s, 0, 15_333_332), held);
    s.execute(order(Control::Release)).unwrap();
    // Four 23 m crossings, each with a 6 m trip out and back to the ridge.
    assert_eq!(distances(&mut s, 1200, 140_000_000), [140_000_000]);
}

#[test]
fn lane_distance_stops_at_the_closed_door() {
    let mut map: Value = serde_json::from_str(include_str!("../../scenes/highroad.json")).unwrap();
    map["sites"]["mill"]["door_angle"] = json!(0);
    let mut s = setup(&map.to_string());
    s.execute(Command::Traffic {
        flows: vec![flow(1, 1)],
    })
    .unwrap();
    // Of the 87 m switchback, the last 0.5 m inside, 0.155 m of door
    // projection and 0.3 m walker half-width remain unwalked.
    assert_eq!(distances(&mut s, 2581, 86_033_333), [86_033_333]);
    assert_eq!(distances(&mut s, 1, 86_045_000), [86_045_000]);
    assert_eq!(
        s.traffic().unwrap().first_blocker().unwrap().part,
        Part::Door
    );
    assert_eq!(distances(&mut s, 600, 86_045_000), [86_045_000]);
}

#[test]
fn lane_distance_requires_tracking_if_only_the_second_lane_returns() {
    let mut s = Session::default();
    let mut scene = include_str!("../../scenes/ridge.jsonl").lines();
    s.execute(serde_json::from_str(scene.next().unwrap()).unwrap())
        .unwrap();
    let Command::Traffic { mut flows } = serde_json::from_str(scene.next().unwrap()).unwrap()
    else {
        unreachable!()
    };
    flows[1].trips = 2;
    s.execute(Command::Traffic { flows }).unwrap();
    assert_eq!(
        s.execute(Command::LaneDistance {}).unwrap_err(),
        "lane_distance requires single-trip traffic or track_distance at tick zero"
    );
    s.execute(Command::TrackDistance {}).unwrap();
    // Two independent 24 m crossings; the shuttle goes out, back and out.
    assert_eq!(
        distances(&mut s, 2400, 96_000_000),
        [24_000_000, 72_000_000]
    );
}

#[test]
fn lane_distance_refuses_missing_or_resettable_legs() {
    for scene in [
        "",
        include_str!("../../scenes/walk.jsonl"),
        include_str!("../../scenes/shuttle.jsonl"),
        include_str!("../../scenes/production.jsonl"),
    ] {
        let mut s = Session::default();
        for line in scene.lines() {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        let error = s.execute(Command::LaneDistance {}).unwrap_err();
        assert!(error.contains(if s.traffic().is_some() {
            "single-trip"
        } else {
            "resident traffic"
        }));
    }
}

#[test]
fn switchback_queues_preserve_clearance_and_account_for_every_lost_tick() {
    let mut s = setup(include_str!("../../scenes/highroad.json"));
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
    let mut batch = setup(include_str!("../../scenes/highroad.json"));
    batch
        .execute(Command::Traffic {
            flows: vec![flow(50, 24)],
        })
        .unwrap();
    step(&mut batch, 3600);
    step(&mut batch, 1100);
    assert_eq!(snapshot(&s), snapshot(&batch));
}

#[test]
fn stairs_follow_the_solo_forecast_and_opposing_flows_do_not_pass_through_each_other() {
    let mut s = setup(include_str!("../../scenes/hillside.json"));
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
    // Time goes on, and nobody gets by.
    let at = |s: &Session| {
        let agents = &s.traffic().unwrap().agents;
        agents.iter().map(|a| a.position).collect::<Vec<_>>()
    };
    let stood = at(&s);
    step(&mut s, 20);
    assert_eq!(at(&s), stood);
}

#[test]
fn freight_is_conserved_in_queues_at_the_door_and_on_arrival() {
    for (depth, expected) in [(4., TrafficStatus::Stalled), (5., TrafficStatus::Complete)] {
        let mut s = Session::default();
        s.execute(serde_json::from_str(include_str!("../../scenes/village.jsonl")).unwrap())
            .unwrap();
        let mut map = serde_json::to_value(&s.world).unwrap();
        map["sites"]["mill"]["size"][1] = json!(depth);
        let mut s = setup(&map.to_string());
        let load = Flow {
            cargo: Some(Cargo::Crate),
            ..flow(12, 1)
        };
        s.execute(Command::Traffic {
            flows: vec![load.clone()],
        })
        .unwrap();
        for _ in 0..2000 {
            let t = s.traffic().unwrap();
            let (_, manifest) = t.shipments().next().unwrap();
            let count = |state| t.agents.iter().filter(|a| a.state == state).count() as u32;
            assert_eq!(manifest.at_source, count(State::Queued));
            assert_eq!(manifest.delivered, count(State::Arrived));
            assert_eq!(
                manifest.carried,
                t.agents.iter().filter(|a| a.position.is_some()).count() as u32
            );
            assert_eq!(
                manifest.at_source + manifest.carried + manifest.delivered,
                12
            );
            if t.status != TrafficStatus::Running {
                break;
            }
            step(&mut s, 1);
        }
        let t = s.traffic().unwrap();
        assert_eq!(t.status, expected);
        if expected == TrafficStatus::Stalled {
            assert_eq!(t.first_blocker().unwrap().part, Part::Door);
            assert_eq!(t.arrived, 0);
        } else {
            assert_eq!(t.arrived, 12);
        }
        let mut batch = setup(&map.to_string());
        batch
            .execute(Command::Traffic { flows: vec![load] })
            .unwrap();
        step(&mut batch, t.tick as u32);
        assert_eq!(snapshot(&batch), snapshot(&s));
    }
}

#[test]
fn loaded_and_empty_walkers_share_clearance_but_not_deliveries() {
    let mut s = setup(include_str!("../../scenes/highroad.json"));
    s.execute(Command::Traffic {
        flows: vec![
            flow(1, 1),
            Flow {
                from: "mill".into(),
                to: "bakery".into(),
                cargo: Some(Cargo::Crate),
                ..flow(1, 1)
            },
        ],
    })
    .unwrap();
    for _ in 0..3000 {
        let t = s.traffic().unwrap();
        let delta = (t.agents[0].position.unwrap() - t.agents[1].position.unwrap()).abs();
        assert!(delta.max_element() >= 0.7);
        if t.status != TrafficStatus::Running {
            break;
        }
        step(&mut s, 1);
    }
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Stalled);
    assert_eq!(t.shipments().count(), 1);
    let (lane, manifest) = t.shipments().next().unwrap();
    assert_eq!(lane.from, "mill");
    assert_eq!(manifest.carried, 1);
    assert_eq!(manifest.delivered, 0);
}

#[test]
fn blockages_are_physical_and_invalid_commands_preserve_all_agents() {
    let mut map: Value = serde_json::from_str(include_str!("../../scenes/courtyard.json")).unwrap();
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
        vec![flow(16_385, 1)],
        vec![flow(8193, 1); 2],
        vec![flow(1, 1); 257],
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
