use strategy_engine::{Command, MotionStatus, Part, Route, Session, Side, Site};

fn travel(route: Route, speed: f64) -> Command {
    Command::Travel {
        route,
        speed,
        width: 0.6,
        height: 1.8,
    }
}

fn step(s: &mut Session, ticks: u32) -> serde_json::Value {
    serde_json::to_value(s.execute(Command::Step { ticks }).unwrap()).unwrap()
}

fn bakery() -> Session {
    let mut s = Session::default();
    for line in include_str!("../scenes/walk.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

#[test]
fn forecast_is_read_only_and_matches_stepping_on_static_layouts() {
    let mut s = bakery();
    for (route, speed) in [
        (Route::Path("bakery".into()), 2.),
        (Route::Doorway("mill".into()), 2.),
        (Route::Doorway("mill".into()), 120.),
        (Route::Points(vec![[100., 0.], [119., 0.]]), 2.),
        (Route::Points(vec![[100., 0.], [101., 0.], [101., 1.]]), 0.3),
    ] {
        let before = step(&mut s, 0);
        let forecast = serde_json::to_value(
            s.execute(Command::Forecast {
                route: route.clone(),
                speed,
                width: 0.6,
                height: 1.8,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(forecast["result"], "forecast");
        assert_eq!(before, step(&mut s, 0));
        s.execute(travel(route, speed)).unwrap();
        let actual = step(&mut s, 3600);
        for key in ["status", "tick", "points"] {
            assert_eq!(forecast[key], actual[key], "{key}");
        }
        assert_eq!(forecast["hit"]["part"], actual["hit"]["part"]);
        assert!(
            (forecast["distance"].as_f64().unwrap() - actual["distance"].as_f64().unwrap()).abs()
                < 1e-8
        );
    }
    let long = strategy_engine::Motion::forecast(
        &s.world,
        Route::Points(vec![[0., 100.], [10000., 100.]]),
        0.1,
        0.6,
        1.8,
    )
    .unwrap();
    assert_eq!(long.tick, 6_000_000);
}

#[test]
fn batching_does_not_change_cornering_or_finish_time() {
    let mut a = bakery();
    let mut b = bakery();
    let mut last = step(&mut a, 0);
    for ticks in [90, 110, 34, 1, 10] {
        for _ in 0..ticks {
            last = step(&mut a, 1);
        }
        assert_eq!(last, step(&mut b, ticks));
    }
    assert_eq!(last["tick"], 415);
    assert_eq!(last["status"], "arrived");
    assert_eq!(last, step(&mut a, 3600));
}

#[test]
fn one_fast_tick_cannot_tunnel_through_a_closed_door() {
    let mut s = Session::default();
    let site = Site::new([0., 0.], [6., 6.], Some(Side::South));
    s.execute(Command::Site {
        id: "hut".into(),
        site,
    })
    .unwrap();
    let probe = s.world.doorway("hut", 0.6, 1.8).unwrap().hit.unwrap();
    for speed in [120., 2.] {
        s.execute(travel(Route::Doorway("hut".into()), speed))
            .unwrap();
        let reply = step(&mut s, 120);
        let m = s.motion().unwrap();
        let MotionStatus::Blocked { hit } = &m.status else {
            panic!("missed door")
        };
        assert_eq!(hit.part, Part::Door);
        assert!(hit.position.distance(probe.position) < 1e-8);
        assert!((m.distance - probe.distance).abs() < 1e-8);
        assert_eq!(m.tick, (probe.distance * 60. / speed).ceil() as u64);
        assert_eq!(reply, step(&mut s, 1));
    }
}

#[test]
fn a_single_tick_tests_every_leg_and_includes_distance_before_the_turn() {
    let mut s = Session::default();
    s.execute(Command::Site {
        id: "stone".into(),
        site: Site::new([0., 0.], [2., 2.], None),
    })
    .unwrap();
    let points = vec![[-2., -1.6], [-2., -1.], [-1., -1.], [-1., -1.4]];
    s.execute(travel(Route::Points(points), 120.)).unwrap();
    let blocked = step(&mut s, 1);
    assert_eq!(blocked["hit"]["site"], "stone");
    assert!((blocked["distance"].as_f64().unwrap() - 1.3).abs() < 1e-6);
    let route = Route::Points(vec![[0., 0.], [8., 0.]]);
    let forecast =
        strategy_engine::Motion::forecast(&s.world, route.clone(), 2., 0.6, 1.8).unwrap();
    assert_eq!(forecast.tick, 0);
    assert!(matches!(forecast.status, MotionStatus::Blocked { .. }));
    s.execute(travel(route, 2.)).unwrap();
    let overlap = step(&mut s, 100);
    assert_eq!(overlap["status"], "blocked");
    assert_eq!(overlap["tick"], 0);
}

#[test]
fn only_successful_changes_replace_or_discard_motion() {
    let mut s = bakery();
    let before = step(&mut s, 0);
    let world = serde_json::to_value(&s.world).unwrap();
    for cmd in [
        Command::Step { ticks: 3601 },
        Command::Remove {
            id: "missing".into(),
        },
        travel(Route::Path("fountain".into()), 2.),
        travel(Route::Doorway("mill".into()), 0.),
        travel(Route::Points(vec![[1., 2.]; 2]), 1.),
        travel(Route::Points(vec![[1., 2.], [3., f64::NAN]]), 1.),
    ] {
        assert!(s.execute(cmd).is_err());
        assert_eq!(before, step(&mut s, 0));
    }
    s.execute(Command::ClearMotion {}).unwrap();
    assert!(s.execute(Command::Step { ticks: 0 }).is_err());
    assert_eq!(world, serde_json::to_value(&s.world).unwrap());
    s.execute(travel(Route::Path("bakery".into()), 2.)).unwrap();
    s.execute(Command::Remove {
        id: "market".into(),
    })
    .unwrap();
    assert!(s.motion().is_none());
    assert!(s.execute(travel(Route::Path("bakery".into()), 2.)).is_err());
}
