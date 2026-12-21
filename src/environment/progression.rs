use crate::{
    Command, Session,
    fingerprint::{Canonical, Section},
};
use serde_json::{Value, json};

const SCENE: &str = include_str!("../../tests/progression.jsonl");

fn replay(scene: &str) -> Session {
    let mut s = Session::default();
    for line in scene.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

fn check(s: &Session, minute: u16, rate: u16, remainder: u16) {
    assert_eq!(
        serde_json::to_value(s.world.environment).unwrap(),
        json!({"minute":minute,"progression":{"rate":rate,"remainder":remainder}})
    );
}

#[test]
fn progression_leaves_fixed_plans_unchanged_after_a_full_minute() {
    let (map, traffic) = SCENE.trim().split_once('\n').unwrap();
    let solo =
        r#"{"op":"travel","route":{"points":[[0,8],[150,8]]},"speed":2,"width":0.6,"height":1.8}"#;
    for fixed in [None, Some(json!({"minute":599}))] {
        let mut map: Value = serde_json::from_str(map).unwrap();
        if let Some(env) = &fixed {
            map["plan"]["environment"] = env.clone();
        } else {
            map["plan"].as_object_mut().unwrap().remove("environment");
        }
        for trial in [solo, traffic] {
            let mut s = replay(&format!("{map}\n{trial}"));
            let environment = s.world.environment;
            let saved = serde_json::to_value(&s.world).unwrap();
            assert_eq!(saved.get("environment"), fixed.as_ref());
            // Solo has no fingerprint command. Use the same plan section for both.
            let plan = Section::plan(&s.world).finish();
            s.execute(Command::Step { ticks: 3600 }).unwrap();
            if trial == solo {
                assert_eq!(s.motion().unwrap().tick, 3600);
            } else {
                assert_eq!(s.traffic().unwrap().tick, 3600);
            }
            assert_eq!(s.world.environment, environment);
            assert_eq!(serde_json::to_value(&s.world).unwrap(), saved);
            assert_eq!(Section::plan(&s.world).finish(), plan);
        }
    }
}

#[test]
fn progression_fingerprint_tags_the_environment_before_rate_remainder_and_minute() {
    let mut actual = Section::new("plan");
    replay(SCENE).world.environment.feed(&mut actual);
    let mut expected = Section::new("plan");
    // Little-endian u16s: impossible minute, 901, 3550, 599.
    for byte in [0xff_u8, 0xff, 0x85, 0x03, 0xde, 0x0d, 0x57, 0x02] {
        byte.feed(&mut expected);
    }
    assert_eq!(actual.finish(), expected.finish());
}

#[test]
fn progression_counts_only_accepted_ticks_through_midnight_and_replacement() {
    let mut s = replay(&SCENE.replace("599", "1439").replace("901", "7"));
    // At 7x, seven ticks leave one sixtieth of a second before midnight.
    s.execute(Command::StepCensus { ticks: 7 }).unwrap();
    check(&s, 1439, 7, 3599);
    for refused in [
        Command::Step { ticks: 3601 },
        Command::SetTime { minute: 1440 },
    ] {
        assert!(s.execute(refused).is_err());
        check(&s, 1439, 7, 3599);
    }
    s.execute(Command::Step { ticks: 0 }).unwrap();
    s.execute(Command::ClearMotion {}).unwrap();
    assert!(s.execute(Command::Step { ticks: 1 }).is_err());
    // Re-open the saved plan, not the trial.
    let plan = serde_json::from_value(serde_json::to_value(&s.world).unwrap()).unwrap();
    s.execute(Command::Reset {}).unwrap();
    assert!(
        serde_json::to_value(&s.world)
            .unwrap()
            .get("environment")
            .is_none()
    );
    s.execute(Command::Map { plan }).unwrap();
    check(&s, 1439, 7, 3599);
    let walk =
        r#"{"op":"travel","route":{"points":[[0,8],[2,8]]},"speed":2,"width":0.6,"height":1.8}"#;
    s.execute(serde_json::from_str(walk).unwrap()).unwrap();
    assert!(s.execute(Command::StepCensus { ticks: 5 }).is_err());
    check(&s, 1439, 7, 3599);
    s.execute(Command::Step { ticks: 1 }).unwrap();
    check(&s, 0, 7, 6);
    s.execute(Command::Step { ticks: 3600 }).unwrap();
    assert_eq!(s.motion().unwrap().tick, 60);
    check(&s, 0, 7, 419); // Only the remaining 59 ticks.
    s.execute(serde_json::from_str(SCENE.lines().nth(1).unwrap()).unwrap())
        .unwrap();
    check(&s, 0, 7, 419);
    s.execute(Command::SetTime { minute: 720 }).unwrap();
    check(&s, 720, 7, 0);
    s.execute(Command::Step { ticks: 1 }).unwrap();
    check(&s, 720, 7, 7);
}

#[test]
fn progression_matches_whole_replies_across_batches_and_early_completion() {
    for (count, tick, minute, remainder) in [(4, 7200, 961, 3550), (1, 690, 772, 2440)] {
        let run = |parts: &[u32]| {
            let mut s = replay(&SCENE.replace(r#""count":4"#, &format!(r#""count":{count}"#)));
            if parts.is_empty() {
                // One batch at the same implementation boundary: public
                // step and step_census deliberately cap requests at 3600.
                assert!(s.execute(Command::Step { ticks: 7200 }).is_err());
                s.step(7200, false).unwrap();
            } else {
                assert_eq!(parts.iter().sum::<u32>(), 7200);
                for (i, &ticks) in parts.iter().enumerate() {
                    let cmd = if i % 2 == 0 {
                        Command::Step { ticks }
                    } else {
                        Command::StepCensus { ticks }
                    };
                    s.execute(cmd).unwrap();
                }
            }
            assert_eq!(s.traffic().unwrap().tick, tick);
            // 7200 * 901 = 1802 minutes; 690 * 901 + 3550 = 173 min + 2440.
            check(&s, minute, 901, remainder);
            [
                Command::Step { ticks: 0 },
                Command::Census {},
                Command::Inspect {},
                Command::Fingerprint {},
            ]
            .map(|cmd| serde_json::to_vec(&s.execute(cmd).unwrap()).unwrap())
        };
        let expected = run(&[]);
        for split in [&[3600, 3600][..], &[1; 7200], &[37, 1000, 3600, 2563]] {
            assert!(
                run(split) == expected,
                "{count} walkers, {} batches",
                split.len()
            );
        }
    }
}

#[test]
fn progression_schema_bounds_rate_and_remainder() {
    let schema = json!(Command::schema());
    let fields = &schema["$defs"]["Progression"]["properties"];
    for (name, min, max) in [("rate", 1, 65535), ("remainder", 0, 3599)] {
        assert_eq!(fields[name]["type"], "integer", "{name}");
        assert_eq!(fields[name]["minimum"], min, "{name}");
        assert_eq!(fields[name]["maximum"], max, "{name}");
    }
}

#[test]
fn progression_rejects_invalid_rates_and_subminute_phases() {
    for p in [
        json!({}),
        json!({"rate":0}),
        json!({"rate":65536}),
        json!({"rate":0.5}),
        json!({"rate":1,"remainder":-1}),
        json!({"rate":1,"remainder":3600}),
        json!({"rate":1,"remainder":1.5}),
        json!({"rate":1,"extra":1}),
    ] {
        let cmd = json!({"op":"map","plan":{"sites":{},"environment":{"progression":p}}});
        assert!(serde_json::from_value::<Command>(cmd).is_err(), "{p}");
    }
    let mut saved: Value = serde_json::from_str(SCENE.lines().next().unwrap()).unwrap();
    saved["plan"]["environment"] = json!({"progression":{"rate":65535}});
    let s = replay(&saved.to_string());
    check(&s, 720, 65535, 0);
}
