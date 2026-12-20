//! First bread credit on the full readiness replay, not a fixed-time preset.
use super::{Action, Driver, Mode, Probes, Source};
use crate::{Command, Environment, Reply, Session, viewer::Editor};
use serde_json::{Value, json};

#[test]
#[ignore = "16,384 residents and two offscreen display rates; requires a wgpu adapter"]
fn daylight_first_bread_at_night() {
    // The custody trace reports delivery of request 2, unit 0 at 5475.
    // Verify the actual credit on both sides of that boundary below.
    const T: u32 = 5475;
    let mut map: Value =
        serde_json::from_str(include_str!("../../../scenes/readiness.jsonl")).unwrap();
    assert_eq!(map["plan"]["environment"]["minute"], 1020);
    map["plan"]["environment"]["progression"] = json!({"rate":91,"remainder":2200});
    let supply = include_str!("../../../tests/dispatch/readiness.jsonl")
        .lines()
        .nth(1)
        .unwrap();
    let mut s = Session::default();
    s.execute(serde_json::from_value(map.clone()).unwrap())
        .unwrap();
    s.execute(serde_json::from_str(supply).unwrap()).unwrap();

    // Independent of the viewer's prefix and per-frame batch sizes.
    for ticks in [3600, T - 1 - 3600] {
        s.execute(Command::StepCensus { ticks }).unwrap();
    }
    let bread = |s: &Session| {
        let board = s.traffic().unwrap().supply.as_ref().unwrap();
        let bin = board
            .stock
            .iter()
            .find(|b| b.site == "store" && b.good == "bread")
            .unwrap();
        (board.requests[2].delivered, bin.units)
    };
    assert_eq!(bread(&s), (0, 0));
    let before = s.world.environment;
    assert_eq!(before.minute(), 1158);
    assert!(s.execute(Command::Step { ticks: 3601 }).is_err());
    assert_eq!(s.world.environment, before);
    s.execute(Command::Step { ticks: 1 }).unwrap();
    assert_eq!(bread(&s), (1, 1));
    let Reply::Fingerprint(expected) = s.execute(Command::Fingerprint {}).unwrap() else {
        unreachable!()
    };
    assert_eq!(expected.tick, u64::from(T));
    assert_eq!(expected.sections.len(), 9);

    // 2200 + 5475 × 91 = 500425 = 139 × 3600 + 25. At T-1 the
    // remainder is 3534. The moon is brightening, so stale light differs.
    let phase = 2200 + T * 91;
    let env = s.world.environment;
    assert_eq!(
        serde_json::to_value(env).unwrap(),
        json!({
            "minute":(1020 + phase / 3600) % 1440,
            "progression":{"rate":91,"remainder":phase % 3600}
        })
    );
    let light = Environment::new(1159).unwrap().light();
    assert_eq!(env.light(), light);
    assert_ne!(before.light(), light);

    // Replay the prefix from zero. The last ten ticks take 5 or 24
    // display frames, ending on the very paint that credits the store.
    let scene = format!(
        "{map}\n{supply}\n{{\"op\":\"step_census\",\"ticks\":3360}}\n{{\"op\":\"step_census\",\"ticks\":2105}}"
    );
    let drive = |hz| {
        let editor = Editor::load(&scene).unwrap();
        let mut d = Driver::from_source(
            Source::Editor(Box::new(editor)),
            hz,
            Probes::requested().unwrap(),
        )
        .unwrap();
        let key = |k: &str| Action::Key {
            key: k.into(),
            hold: 0,
        };
        d.execute(key("F6")).unwrap();
        for label in ["1 · grain to mill · 4/4", "3 · bread to store · 0/4"] {
            d.execute(Action::Click {
                label: label.into(),
            })
            .unwrap();
        }
        let start = d.execute(key("P")).unwrap();
        assert_eq!(start.traffic.unwrap().tick, u64::from(T - 10));
        d.execute(Action::Advance { frames: hz / 6 }).unwrap();
        let stop = d.execute(Action::ReplayState {}).unwrap();
        assert_eq!(stop.world.unwrap().environment, env);
        assert_eq!(stop.view.replay_state.unwrap().fingerprint, expected);
        for label in ["TIME   19:19", "3 · bread to store · 1/4"] {
            assert!(
                stop.view.labels.iter().any(|(s, _)| s == label),
                "{hz} Hz: {label}"
            );
        }
        let Mode::Edit(w) = &d.viewer.mode else {
            unreachable!()
        };
        assert_eq!(w.last_frame.light, light);
        let target = &d.viewer.surface.as_ref().unwrap().0.output;
        let image = d.viewer.renderer.png_base64(target).unwrap();
        let capture = d.execute(Action::Capture {}).unwrap();
        (image, capture.view.png_base64.unwrap())
    };
    let (a, ui_a) = drive(30);
    let (b, ui_b) = drive(144);
    assert!(a == b, "resident image differs at tick {T}");
    // The sidebar reports actual scheduling, which can vary with a pool.
    if s.traffic().unwrap().census().worker_limit == 1 {
        assert!(ui_a == ui_b, "whole viewer differs at tick {T}");
    }
}
