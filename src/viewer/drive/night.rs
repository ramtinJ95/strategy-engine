//! Deliveries on the full readiness replay, not fixed-time presets.
use super::{Action, Driver, Mode, Probes, Source};
use crate::{
    Command, Hit, Part, Reply, Session,
    traffic::{State, Traffic},
    viewer::Editor,
};
use serde_json::{Value, json};

fn readiness(minute: u16, rate: u16, remainder: u16) -> (Session, String) {
    let mut map: Value =
        serde_json::from_str(include_str!("../../../scenes/readiness.jsonl")).unwrap();
    assert_eq!(map["plan"]["environment"]["minute"], 1020);
    map["plan"]["environment"] =
        json!({"minute":minute,"progression":{"rate":rate,"remainder":remainder}});
    let supply = include_str!("../../../tests/dispatch/readiness.jsonl")
        .lines()
        .nth(1)
        .unwrap();
    let mut s = Session::default();
    s.execute(serde_json::from_value(map.clone()).unwrap())
        .unwrap();
    s.execute(serde_json::from_str(supply).unwrap()).unwrap();
    (s, format!("{map}\n{supply}"))
}

fn step_prefix(s: &mut Session, ticks: u32) -> usize {
    let Reply::Census(census) = s.execute(Command::StepCensus { ticks }).unwrap() else {
        unreachable!()
    };
    if let Ok(limit) = std::env::var("STRATEGY_WORKERS") {
        assert_eq!(census.worker_limit, limit.parse::<usize>().unwrap());
    }
    census.worker_limit
}

fn key(k: &str) -> Action {
    Action::Key {
        key: k.into(),
        hold: 0,
    }
}

fn image(d: &Driver) -> Vec<u8> {
    let target = &d.viewer.surface.as_ref().unwrap().0.output;
    d.viewer.renderer.readback(target).unwrap()
}

#[test]
#[ignore = "16,384 residents and two offscreen display rates; requires a wgpu adapter"]
fn daylight_first_bread_at_night() {
    // The custody trace reports delivery of request 2, unit 0 at 5475.
    // Verify the actual credit on both sides of that boundary below.
    const T: u64 = 5475;
    let (mut s, scene) = readiness(1020, 91, 2200);
    let bread = |t: &Traffic| {
        let board = t.supply.as_ref().unwrap();
        let bin = board
            .stock
            .iter()
            .find(|b| b.site == "store" && b.good == "bread")
            .unwrap();
        (t.tick, board.requests[2].delivered, bin.units)
    };

    // Replay the prefix from zero. The last ten ticks take 5 or 24
    // display frames, ending on the very paint that credits the store.
    let replay_scene = format!(
        "{scene}\n{{\"op\":\"step_census\",\"ticks\":3360}}\n{{\"op\":\"step_census\",\"ticks\":2105}}"
    );
    let drive = |hz| {
        let editor = Editor::load(&replay_scene).unwrap();
        let mut d = Driver::from_source(
            Source::Editor(Box::new(editor)),
            hz,
            Probes::requested().unwrap(),
        )
        .unwrap();
        d.execute(key("F6")).unwrap();
        for label in ["1 · grain to mill · 4/4", "3 · bread to store · 0/4"] {
            d.execute(Action::Click {
                label: label.into(),
            })
            .unwrap();
        }
        let start = d.frame(key("P")).unwrap();
        assert_eq!(bread(start.traffic.unwrap()), (T - 10, 0, 0));
        d.execute(Action::Advance { frames: hz / 6 }).unwrap();
        let stop = d.frame(Action::ReplayState {}).unwrap();
        let traffic = stop.traffic.unwrap();
        assert_eq!(bread(traffic), (T, 1, 1));
        let worker_limit = traffic.census().worker_limit;
        let stop_env = stop.world.unwrap().environment;
        let stop_fingerprint = stop.view.replay_state.unwrap().fingerprint;
        for label in ["19:19", "3 · bread to store · 1/4"] {
            assert!(
                stop.view.labels.iter().any(|(s, _)| s == label),
                "{hz} Hz: {label}"
            );
        }
        let Mode::Edit(w) = &d.viewer.mode else {
            unreachable!()
        };
        let stop_light = w.last_frame.light;
        let image = image(&d);
        let ui_image = (worker_limit == 1).then(|| d.viewer.renderer.readback(&d.output).unwrap());
        (
            worker_limit,
            stop_env,
            stop_fingerprint,
            stop_light,
            image,
            ui_image,
        )
    };

    let ((workers, env, light, expected), run_30, run_144) = std::thread::scope(|scope| {
        let h30 = scope.spawn(|| drive(30));
        let h144 = scope.spawn(|| drive(144));
        // Independent of the viewer's prefix and per-frame batch sizes.
        let workers = step_prefix(&mut s, 3600);
        let Reply::Traffic(t) = s.execute(Command::Step { ticks: 1874 }).unwrap() else {
            unreachable!()
        };
        assert_eq!(bread(t), (5474, 0, 0));
        let before = s.world.environment;
        assert_eq!(before.minute(), 1158);
        assert!(s.execute(Command::Step { ticks: 3601 }).is_err());
        assert_eq!(s.world.environment, before);
        let Reply::Traffic(t) = s.execute(Command::Step { ticks: 1 }).unwrap() else {
            unreachable!()
        };
        assert_eq!(bread(t), (T, 1, 1));
        let Reply::Fingerprint(expected) = s.execute(Command::Fingerprint {}).unwrap() else {
            unreachable!()
        };
        assert_eq!(expected.tick, T);
        assert_eq!(expected.sections.len(), 9);

        // 2200 + 5475 × 91 = 500425 = 139 × 3600 + 25. From 17:00
        // that's 19:19. At T-1 it's 19:18 + 3534, with a different moon.
        let env = s.world.environment;
        assert_eq!(
            serde_json::to_value(env).unwrap(),
            json!({"minute":1159,"progression":{"rate":91,"remainder":25}})
        );
        let light = env.light();
        assert_ne!(before.light(), light);
        (
            (workers, env, light, expected),
            h30.join().unwrap(),
            h144.join().unwrap(),
        )
    });

    for (hz, (worker_limit, stop_env, stop_fingerprint, stop_light, _, _)) in
        [(30, &run_30), (144, &run_144)]
    {
        assert_eq!(*worker_limit, workers, "{hz} Hz");
        assert_eq!(*stop_env, env, "{hz} Hz");
        assert_eq!(*stop_fingerprint, expected, "{hz} Hz");
        assert_eq!(*stop_light, light, "{hz} Hz");
    }
    let (_, _, _, _, a, ui_a) = run_30;
    let (_, _, _, _, b, ui_b) = run_144;
    assert!(a == b, "resident image differs at tick {T}");
    // The sidebar reports actual scheduling, which can vary with a pool.
    if workers == 1 {
        assert!(ui_a == ui_b, "whole viewer differs at tick {T}");
    }
}

fn mill_cover(s: &mut Session) -> Option<Hit> {
    let Reply::Shelter { cover } = s
        .execute(Command::Shelter {
            at: [232.25, 2.5, 35.],
            drift: [0.; 2],
        })
        .unwrap()
    else {
        unreachable!()
    };
    cover
}

fn check_roof(d: &mut Driver, tick: u64, cover: &Hit) {
    // L repaints without advancing display time. Compare the scene, not the sidebar.
    let closed = image(d);
    let Mode::Edit(w) = &mut d.viewer.mode else {
        unreachable!()
    };
    assert!(w.editor.cutaway.is_none());
    assert_eq!(mill_cover(&mut w.editor.session).as_ref(), Some(cover));
    let camera = w.navigation.camera();
    for roof in [Some("mill"), None] {
        let frame = d.frame(key("L")).unwrap();
        assert_eq!(frame.traffic.unwrap().tick, tick);
        assert_eq!(frame.view.cutaway, roof);
        assert_eq!(frame.view.camera, Some(camera));
        let Mode::Edit(w) = &mut d.viewer.mode else {
            unreachable!()
        };
        assert_eq!(
            mill_cover(&mut w.editor.session).as_ref(),
            Some(cover),
            "tick {tick}, cutaway {roof:?}"
        );
        assert_eq!(
            image(d) == closed,
            roof.is_none(),
            "tick {tick}, cutaway {roof:?}"
        );
    }
}

fn check_grain(t: &Traffic, credit: u32) {
    let board = t.supply.as_ref().unwrap();
    let bin = board
        .stock
        .iter()
        .find(|b| b.site == "mill" && b.good == "grain")
        .unwrap();
    assert_eq!((board.requests[0].delivered, bin.units), (credit, credit));
}

#[test]
#[ignore = "16,384 residents and two offscreen display rates; requires a wgpu adapter"]
fn daylight_grain_through_dusk() {
    const START: u32 = 894;
    let (mut s, scene) = readiness(631, 1800, 0);
    let workers = step_prefix(&mut s, START);
    let hit = mill_cover(&mut s).unwrap();
    assert_eq!((hit.site.as_str(), hit.part), ("mill", Part::Roof));

    // 10:31 + one minute per two ticks. The sun hands over to the
    // moon on the way and one of them always lights the land.
    let mut previous = START;
    let stops = [
        (896, 1079, "17:59"),
        (898, 1080, "18:00"),
        (900, 1081, "18:01"),
        (1016, 1139, "18:59"),
        (1018, 1140, "19:00"),
        (1020, 1141, "19:01"),
    ]
    .map(|(tick, minute, time)| {
        let Reply::Traffic(t) = s
            .execute(Command::Step {
                ticks: tick - previous,
            })
            .unwrap()
        else {
            unreachable!()
        };
        previous = tick;
        let r = t.resident(0).unwrap();
        assert_eq!(r.tick, u64::from(tick));
        assert_eq!(
            (r.request, r.from, r.to),
            (Some(0), Some("store"), Some("mill"))
        );
        let arrived = tick == 1020;
        assert_eq!(r.carrying, !arrived);
        if arrived {
            assert_eq!(r.agent.state, State::Arrived);
            assert_eq!(r.agent.arrived_at, Some(1020));
            assert!(r.agent.position.is_none());
        } else {
            assert_eq!(r.agent.state, State::Walking);
            // 2 m/s at 60 Hz. Turn south of the mill at tick 900, then
            // walk the last four metres towards the door at z = 36.
            let delta = (f64::from(tick) - 900.) / 30.;
            let p = r.agent.position.unwrap();
            assert!((p.x - (232.25 + delta.min(0.))).abs() < 1e-6);
            assert!((p.z - (40. - delta.max(0.))).abs() < 1e-6);
        }
        let credit = u32::from(arrived);
        check_grain(t, credit);
        let resident = serde_json::to_value(r).unwrap();
        let env = s.world.environment;
        assert_eq!(env.minute(), minute);
        let Reply::Fingerprint(expected) = s.execute(Command::Fingerprint {}).unwrap() else {
            unreachable!()
        };
        (tick, time, credit, resident, env, expected)
    });

    let scene = format!("{scene}\n{{\"op\":\"step_census\",\"ticks\":{START}}}");
    std::thread::scope(|scope| {
        let handles: Vec<_> = [30, 144]
            .into_iter()
            .map(|hz| {
                let scene = &scene;
                let stops = &stops;
                let hit = &hit;
                scope.spawn(move || {
                    let mut editor = Editor::load(scene).unwrap();
                    editor.selected = Some("mill".into());
                    let mut d =
                        Driver::from_source(Source::Editor(Box::new(editor)), hz, false).unwrap();
                    eprintln!(
                        "{}: {hz} Hz, worker limit {workers}",
                        d.viewer.renderer.backend
                    );
                    let Mode::Edit(w) = &mut d.viewer.mode else {
                        unreachable!()
                    };
                    w.navigation.jump([232.25, 38.]);
                    w.navigation.stop();
                    d.execute(key("F6")).unwrap();
                    // The supply board sits below the valley controls; bring the
                    // request into view as a player would, keeping it selected.
                    d.execute(Action::Click {
                        label: "1 · grain to mill · 0/4".into(),
                    })
                    .unwrap();
                    d.execute(key("P")).unwrap();
                    let mut painted = 0;
                    for (tick, time, credit, resident, env, expected) in stops {
                        // First paint reaching this tick, counted from P (no per-stop rounding).
                        let due = ((tick - START) * hz).div_ceil(60);
                        d.execute(Action::Advance {
                            frames: due - painted,
                        })
                        .unwrap();
                        painted = due;
                        let frame = d.frame(Action::ReplayState {}).unwrap();
                        let t = frame.traffic.unwrap();
                        assert_eq!(t.tick, u64::from(*tick));
                        assert_eq!(t.census().worker_limit, workers);
                        assert_eq!(
                            frame.world.unwrap().environment,
                            *env,
                            "{hz} Hz, tick {tick}"
                        );
                        check_grain(t, *credit);
                        assert_eq!(
                            serde_json::to_value(t.resident(0).unwrap()).unwrap(),
                            *resident
                        );
                        assert_eq!(frame.view.replay_state.unwrap().fingerprint, *expected);
                        for label in [time.to_string(), format!("1 · grain to mill · {credit}/4")]
                        {
                            assert!(
                                frame.view.labels.iter().any(|(s, _)| s == &label),
                                "{hz} Hz, tick {tick}: {label}"
                            );
                        }
                        let Mode::Edit(w) = &d.viewer.mode else {
                            unreachable!()
                        };
                        assert_eq!(w.last_frame.light, env.light(), "{hz} Hz, tick {tick}");
                        assert!(w.last_frame.shadow_direction().is_some());
                        if matches!(env.minute(), 1080 | 1140) {
                            check_roof(&mut d, u64::from(*tick), hit);
                        }
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    });
}
