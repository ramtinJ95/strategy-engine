use super::{STREET, check_balance, delivery, orders, scene};
use serde_json::{Value, json};
use std::io::Write;
use strategy_engine::{Command, Session};

fn execute(s: &mut Session, input: &Value) -> Result<Vec<u8>, String> {
    let cmd: Command = serde_json::from_value(input.clone()).unwrap();
    Ok(serde_json::to_vec(&s.execute(cmd)?).unwrap())
}

fn same(live: &mut Session, control: &mut Session, cmd: &Value) -> Value {
    let bytes = execute(live, cmd).unwrap();
    assert!(bytes == execute(control, cmd).unwrap(), "{cmd}");
    serde_json::from_slice(&bytes).unwrap()
}

fn recording() -> Session {
    let mut s = Session::recording().unwrap();
    for line in STREET.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

fn trace(s: &mut Session) -> Value {
    serde_json::to_value(s.export_journal().unwrap()).unwrap()
}

fn replay(live: &Session, value: &Value) -> Result<Value, String> {
    let journal = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    Ok(serde_json::to_value(live.replay_journal(journal)?).unwrap())
}

fn convoy(action: &str) -> Value {
    json!({"op":"convoy","lane":0,"action":action})
}

#[test]
fn journal_checks_the_uninterrupted_street_including_both_shortage_cursors() {
    let mut live = recording();
    let mut control = scene(STREET);
    let mut seq = 0;
    let mut restocked = 0;
    let mut checks = vec![];
    let mut inputs = vec![];
    for (tick, cmd) in delivery() {
        let mut batch = vec![cmd];
        if tick == 360 {
            batch.extend([convoy("hold"), convoy("release")]);
        }
        for cmd in batch {
            if cmd["op"] == "restock" {
                restocked += 1;
            }
            if matches!(cmd["op"].as_str(), Some("restock" | "convoy")) {
                seq += 1;
                inputs.push(json!({"tick":tick,"seq":seq,"command":cmd}));
            }
            let state = same(&mut live, &mut control, &cmd);
            assert_eq!(state["tick"], tick);
            check_balance(&mut live, &state, tick, restocked);
            let fp = same(&mut live, &mut control, &json!({"op":"fingerprint"}));
            assert_eq!(fp["sections"].as_object().unwrap().len(), 9);
            assert!(fp["sections"]["custody"].is_string());
            let cursor = json!({"epoch":1,"tick":tick,"last_applied_seq":seq});
            checks
                .push(json!({"cursor":cursor,"sections":fp["sections"],"combined":fp["combined"]}));
            let saved = trace(&mut live);
            assert_eq!(saved["target"], cursor);
            assert_eq!(saved["count"], seq);
            assert_eq!(saved["events"], json!(inputs));
            assert_eq!(saved["checks"], json!(checks));
            let report = replay(&live, &saved).unwrap();
            assert_eq!(report["target"], cursor);
            assert_eq!(report["checked"], checks.len());
            assert_eq!(report["fingerprint"]["sections"], fp["sections"]);
            assert_eq!(report["fingerprint"]["combined"], fp["combined"]);
        }
    }
    assert_eq!(checks.len(), 17);
    assert!(control.export_journal().is_err());
    // More demand wakes a completed trial without moving the clock.
    same(
        &mut live,
        &mut control,
        &json!({"op":"reorder","request":0,"units":1}),
    );
    let saved = trace(&mut live);
    assert_eq!(saved["target"]["last_applied_seq"], 4);
    assert_eq!(saved["target"]["tick"], 11889);
    replay(&live, &saved).unwrap();
}

fn compare_next_turn(live: &mut Session, control: &mut Session) {
    for cmd in [
        json!({"op":"inspect"}),
        json!({"op":"step","ticks":0}),
        json!({"op":"fingerprint"}),
        json!({"op":"reorder","request":0,"units":1}),
        json!({"op":"step","ticks":1}),
    ] {
        same(live, control, &cmd);
    }
}

#[test]
fn journal_rejects_bad_history_without_replacing_live_or_its_recording() {
    let mut live = recording();
    let mut control = scene(STREET);
    for cmd in [
        orders(),
        json!({"op":"step","ticks":360}),
        convoy("hold"),
        convoy("release"),
    ] {
        same(&mut live, &mut control, &cmd);
    }
    let valid = trace(&mut live);
    // After hold and release at 360, the unrecorded street is the oracle
    // for the actual digest. Corrupt just the section, not the combined head.
    let strategy_engine::Reply::Fingerprint(fp) = control.execute(Command::Fingerprint {}).unwrap()
    else {
        unreachable!()
    };
    for name in [
        "plan",
        "initializer",
        "clock",
        "residents",
        "lanes",
        "production",
        "work",
    ] {
        let mut bad = valid.clone();
        bad["checks"][3]["sections"][name] = json!("wrong");
        assert_eq!(
            replay(&live, &bad).unwrap_err(),
            format!(
                "tick 360 seq 2 {name}: expected wrong, actual {}",
                fp.sections[name]
            )
        );
    }
    let oversized = json!({"op":"traffic","flows":[{"from":"a".repeat(256<<10),"to":"mill","count":1,"interval_ticks":1}]});
    assert!(
        execute(&mut live, &oversized)
            .unwrap_err()
            .contains("initializer exceeds")
    );
    assert_eq!(trace(&mut live), valid);
    for bad in [
        convoy("release"),
        json!({"op":"reorder","request":0,"units":0}),
        json!({"op":"traffic","flows":[]}),
        json!({"op":"step","ticks":3601}),
    ] {
        assert!(execute(&mut live, &bad).is_err());
        assert_eq!(trace(&mut live), valid);
    }
    let mut reject = |edit: fn(&mut Value), reason: &str| {
        let mut bad = valid.clone();
        edit(&mut bad);
        let before = trace(&mut live);
        let error = replay(&live, &bad).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
        assert_eq!(trace(&mut live), before);
        compare_next_turn(&mut live, &mut control);
    };
    reject(
        |v| v["events"].as_array_mut().unwrap().reverse(),
        "sequence: expected 1, actual 2",
    );
    reject(
        |v| v["events"][1] = v["events"][0].clone(),
        "sequence: expected 2, actual 1",
    );
    reject(
        |v| {
            v["events"].as_array_mut().unwrap().remove(0);
        },
        "sequence: expected 1, actual 2",
    );
    reject(
        |v| {
            v["events"].as_array_mut().unwrap().pop();
        },
        "event count",
    );
    reject(
        |v| {
            v["checks"].as_array_mut().unwrap().pop();
        },
        "unconsumed",
    );
    reject(|v| v["target"]["tick"] = json!(361), "target mismatch");
    reject(
        |v| v["target"]["last_applied_seq"] = json!(1),
        "target mismatch",
    );
    reject(
        |v| v["checks"][2]["cursor"]["epoch"] = json!(99),
        "invalid journal check cursor",
    );
    reject(
        |v| v["checks"][2]["cursor"]["last_applied_seq"] = json!(2),
        "invalid journal check cursor",
    );
    reject(|v| v["events"][0]["tick"] = json!(359), "mistimed");
    reject(
        |v| v["events"][0]["command"] = json!({"op":"inspect"}),
        "unsupported journal order",
    );
    reject(
        |v| v["events"][0]["command"]["op"] = json!("lost"),
        "unknown variant",
    );
    reject(
        |v| v["events"][0]["command"]["lane"] = json!(1),
        "head mismatch",
    );
    reject(
        |v| v["checks"][1]["cursor"]["tick"] = json!(u64::MAX),
        "invalid journal clock",
    );
    reject(
        |v| v["checks"][3]["cursor"]["tick"] = json!(3961),
        "invalid journal clock",
    );
    reject(|v| v["count"] = json!(3), "event count");
    reject(
        |v| v["initializer"] = json!({"op":"inspect"}),
        "initializer",
    );
    reject(|v| v["command_bytes"] = json!(0), "command length");
    reject(|v| v["build"] = json!("other"), "build mismatch");
    reject(|v| v["plan"] = json!("other"), "plan mismatch");
    reject(
        |v| v["fingerprint_version"] = json!(0),
        "fingerprint version",
    );
    reject(|v| v["format"] = json!(0), "journal or fingerprint version");
    reject(
        |v| v["checks"][2]["combined"] = json!("wrong"),
        "head mismatch",
    );
    reject(
        |v| {
            let hash = v["checks"][2]["sections"]["supply"].as_str().unwrap();
            let last = if hash.ends_with('0') { '1' } else { '0' };
            v["checks"][2]["sections"]["supply"] = json!(format!("{}{last}", &hash[..63]));
        },
        "tick 360 seq 1 supply: expected ",
    );
    reject(
        |v| {
            v["checks"][2]["sections"]["custody"] = json!("wrong");
            v["checks"][3]["sections"]["lanes"] = json!("later");
        },
        "tick 360 seq 1 custody: expected wrong, actual ",
    );
    // Replaying the earlier, valid trace also must not rewind the newer trial.
    assert_eq!(replay(&live, &valid).unwrap()["target"]["tick"], 360);
    same(&mut live, &mut control, &json!({"op":"step","ticks":1}));
}

#[test]
fn journal_refuses_order_and_byte_overflow_without_losing_the_prefix() {
    let mut live = recording();
    let mut control = scene(STREET);
    same(&mut live, &mut control, &orders());
    for _ in 0..256 {
        same(&mut live, &mut control, &convoy("hold"));
    }
    let saved = trace(&mut live);
    assert_eq!(saved["count"], 256);
    assert_eq!(
        saved["command_bytes"],
        256 * convoy("hold").to_string().len()
    );
    assert!(
        execute(&mut live, &convoy("release"))
            .unwrap_err()
            .contains("256 orders")
    );
    assert_eq!(trace(&mut live), saved);
    assert_eq!(replay(&live, &saved).unwrap()["checked"], 257);
    // Drop a no-op hold and repair both counts and the cursor. Every
    // remaining check still matches; only the original head pins this tail.
    let mut clipped = saved.clone();
    clipped["events"].as_array_mut().unwrap().pop();
    clipped["checks"].as_array_mut().unwrap().pop();
    clipped["count"] = json!(255);
    clipped["command_bytes"] = json!(255 * convoy("hold").to_string().len());
    clipped["target"]["last_applied_seq"] = json!(255);
    assert!(
        replay(&live, &clipped)
            .unwrap_err()
            .contains("head mismatch")
    );
    same(&mut live, &mut control, &json!({"op":"fingerprint"}));
    same(&mut live, &mut control, &convoy("release"));
    same(&mut live, &mut control, &json!({"op":"step","ticks":1}));
    assert_eq!(trace(&mut live), saved);
    let mut huge = saved;
    huge["events"].as_array_mut().unwrap().push(Value::Null);
    assert!(replay(&live, &huge).unwrap_err().contains("at most 256"));

    // Normal IDs are at most 64 bytes: the count binds before the byte
    // budget. Exercise its exact independent boundary with a typed avoid.
    same(&mut live, &mut control, &orders());
    same(&mut live, &mut control, &convoy("hold"));
    let saved = trace(&mut live);
    assert_eq!(saved["target"]["epoch"], 2);
    let avoid = |n| json!({"op":"convoy","lane":0,"action":{"avoid":"a".repeat(n)}});
    let available = (256 << 10) - convoy("hold").to_string().len() - avoid(0).to_string().len();
    assert!(
        execute(&mut live, &avoid(available))
            .unwrap_err()
            .contains("unknown authored road")
    );
    assert!(
        execute(&mut live, &avoid(available + 1))
            .unwrap_err()
            .contains("256 KiB of orders")
    );
    assert_eq!(trace(&mut live), saved);
    same(&mut live, &mut control, &convoy("release"));
    same(&mut live, &mut control, &json!({"op":"step","ticks":1}));
    assert_eq!(trace(&mut live), saved);
    same(&mut live, &mut control, &json!({"op":"clear_motion"}));
    assert_eq!(live.journal_stop(), Some("256 KiB of orders"));
    assert_eq!(trace(&mut live), saved);
}

#[test]
fn journal_refuses_elapsed_and_clock_stop_overflow_before_advancing() {
    let mut live = recording();
    let mut control = scene(STREET);
    let long = json!({"op":"traffic","flows":[{"from":"store","to":"mill","count":8,"interval_ticks":3600}]});
    same(&mut live, &mut control, &long);
    for ticks in [3600, 3600, 3600, 1089] {
        same(
            &mut live,
            &mut control,
            &json!({"op":"step_census","ticks":ticks}),
        );
    }
    let saved = trace(&mut live);
    assert_eq!(saved["target"]["tick"], 11889);
    let mut past = saved.clone();
    past["checks"][4]["cursor"]["tick"] = json!(11890);
    past["target"]["tick"] = json!(11890);
    assert!(
        replay(&live, &past)
            .unwrap_err()
            .contains("invalid journal clock")
    );
    let step = json!({"op":"step","ticks":1});
    assert!(
        execute(&mut live, &step)
            .unwrap_err()
            .contains("11889 ticks")
    );
    assert_eq!(trace(&mut live), saved);
    replay(&live, &saved).unwrap();
    same(&mut live, &mut control, &json!({"op":"fingerprint"}));
    same(&mut live, &mut control, &step);

    same(&mut live, &mut control, &long);
    for _ in 0..256 {
        same(&mut live, &mut control, &step);
    }
    let saved = trace(&mut live);
    assert_eq!(replay(&live, &saved).unwrap()["checked"], 257);
    let mut imported = saved.clone();
    imported["target"]["tick"] = json!(257);
    let mut last = saved["checks"][256].clone();
    last["cursor"]["tick"] = json!(257);
    imported["checks"].as_array_mut().unwrap().push(last);
    assert!(
        replay(&live, &imported)
            .unwrap_err()
            .contains("invalid journal clock 256 -> 257")
    );
    assert!(
        execute(&mut live, &step)
            .unwrap_err()
            .contains("256 clock stops")
    );
    assert_eq!(trace(&mut live), saved);
    same(&mut live, &mut control, &json!({"op":"fingerprint"}));
    same(&mut live, &mut control, &step);
}

const OTHER: &str = include_str!("../../../scenes/production.jsonl");

fn other_trip() -> Session {
    let mut live = Session::recording().unwrap();
    for line in OTHER.lines() {
        live.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    live.execute(Command::Step { ticks: 17 }).unwrap();
    live
}

fn restore(live: &mut Session, plan: &Value, saved: &Value) -> Result<Value, String> {
    let ready = live.prepare_restore(
        serde_json::from_value(plan.clone()).unwrap(),
        serde_json::from_value(saved.clone()).unwrap(),
    )?;
    Ok(serde_json::to_value(ready.publish()).unwrap())
}

fn control_fingerprint(control: &mut Session) -> Value {
    let strategy_engine::Reply::Fingerprint(fp) = control.execute(Command::Fingerprint {}).unwrap()
    else {
        unreachable!()
    };
    json!(fp)
}

#[test]
fn journal_restore_checks_explicit_site_levels_before_assembly() {
    let mut live = Session::recording().unwrap();
    let mut control = Session::default();
    for line in include_str!("../../../scenes/underpass-house.jsonl").lines() {
        let cmd: Value = serde_json::from_str(line).unwrap();
        if cmd["op"] == "map" || cmd["op"] == "traffic" {
            same(&mut live, &mut control, &cmd);
        }
    }
    let mut plan = json!(control.world);
    same(&mut live, &mut control, &json!({"op":"track_distance"}));
    same(&mut live, &mut control, &json!({"op":"step","ticks":10}));
    let saved = trace(&mut live);
    execute(&mut live, &json!({"op":"reset"})).unwrap();
    let report = restore(&mut live, &plan, &saved).unwrap();
    assert_eq!(report["fingerprint"], control_fingerprint(&mut control));
    let distance = json!({"op":"surface_distance"});
    same(&mut live, &mut control, &distance);
    plan["sites"]["high"]["level"] = json!("missing");
    assert!(
        restore(&mut live, &plan, &saved)
            .unwrap_err()
            .contains("journal plan mismatch")
    );
    // Refusing the bad level must not disturb the published fork.
    for cmd in [
        json!({"op":"fingerprint"}),
        json!({"op":"step","ticks":801}),
        distance,
        json!({"op":"fingerprint"}),
    ] {
        same(&mut live, &mut control, &cmd);
    }
}

#[test]
fn journal_restore_keeps_daylight_and_continues_from_its_order() {
    let mut source = recording();
    let plan = json!(source.world);
    let mut control = scene(STREET);
    for cmd in [
        orders(),
        json!({"op":"step","ticks":10}),
        json!({"op":"set_time","minute":600}),
        json!({"op":"step","ticks":10}),
    ] {
        same(&mut source, &mut control, &cmd);
    }
    let mut live = other_trip();
    let saved = trace(&mut source);
    restore(&mut live, &plan, &saved).unwrap();
    assert_eq!(trace(&mut live), saved);
    assert_eq!(live.world.environment.minute(), 600);
    same(
        &mut live,
        &mut control,
        &json!({"op":"set_time","minute":840}),
    );
    compare_next_turn(&mut live, &mut control);
    let longer = trace(&mut live);
    assert_eq!(longer["plan"], saved["plan"]);
    assert_eq!(longer["target"]["last_applied_seq"], 3);
    restore(&mut live, &plan, &longer).unwrap();
    assert_eq!(live.world.environment.minute(), 840);
    same(&mut live, &mut control, &json!({"op":"fingerprint"}));
}

#[test]
fn restores_over_another_trip_and_continues_through_both_fuel_cursors() {
    let mut control = scene(STREET);
    let plan = json!(control.world);
    let mut live = recording();
    execute(&mut live, &orders()).unwrap(); // delivery starts epoch 2
    let mut fuel = 0;
    for (tick, cmd) in delivery() {
        fuel += u32::from(cmd["op"] == "restock");
        let state = same(&mut live, &mut control, &cmd);
        assert_eq!(state["tick"], tick);
        let fp = same(&mut live, &mut control, &json!({"op":"fingerprint"}));
        assert_eq!(fp["sections"].as_object().unwrap().len(), 9);
        if matches!(tick, 360 | 9840) {
            // Each successive restore takes the longer journal from the last.
            let saved = trace(&mut live);
            live = other_trip();
            assert_ne!(saved["plan"], trace(&mut live)["plan"]);
            let report = restore(&mut live, &plan, &saved).unwrap();
            assert_eq!(
                report["target"],
                json!({"epoch":2,"tick":tick,"last_applied_seq":fuel})
            );
            assert_eq!(report["fingerprint"]["sections"], fp["sections"]);
            assert_eq!(trace(&mut live), saved);
            same(&mut live, &mut control, &json!({"op":"inspect"}));
            same(&mut live, &mut control, &json!({"op":"fingerprint"}));
            assert_eq!(
                same(&mut live, &mut control, &json!({"op":"step","ticks":0})),
                state
            );
        }
        check_balance(&mut live, &state, tick, fuel);
        super::check_store_crew(&mut live, tick);
    }
    assert_eq!(trace(&mut live)["target"]["tick"], 11889);
}

#[test]
fn restore_refuses_damage_without_touching_live_play_or_recording() {
    let mut source = recording();
    let plan = json!(source.world);
    for cmd in [
        orders(),
        json!({"op":"step","ticks":360}),
        convoy("hold"),
        json!({"op":"step","ticks":1}),
    ] {
        execute(&mut source, &cmd).unwrap();
    }
    let valid = trace(&mut source);
    let mut live = other_trip();
    let mut control = other_trip();
    let mut reject = |edit: fn(&mut Value, &mut Value), reason: &str| {
        let (mut map, mut bad) = (plan.clone(), valid.clone());
        edit(&mut map, &mut bad);
        let error = restore(&mut live, &map, &bad).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
        assert_eq!(trace(&mut live), trace(&mut control));
        compare_next_turn(&mut live, &mut control);
        assert_eq!(trace(&mut live), trace(&mut control));
        assert_eq!(trace(&mut source), valid);
        for (path, expected) in [("street-verge", STREET), ("production", OTHER)] {
            assert_eq!(
                std::fs::read_to_string(format!("scenes/{path}.jsonl")).unwrap(),
                expected
            );
        }
    };
    reject(|_, v| v["format"] = json!(0), "version");
    reject(|_, v| v["build"] = json!("foreign"), "build mismatch");
    reject(|_, v| v["plan"] = json!("foreign"), "plan mismatch");
    // Identity must fail before even attempting to build the invalid road.
    reject(|p, _| p["roads"]["x"] = json!([]), "plan mismatch");
    reject(
        |p, _| p["sites"]["tree1"]["asset_seed"] = json!(8),
        "plan mismatch",
    );
    reject(
        |p, _| p["roads"]["x"] = json!(vec![[0, 0]; 4097]),
        "collection limits",
    );
    reject(
        |p, _| {
            let sites = p["sites"].as_object_mut().unwrap();
            let tree = sites["tree1"].clone();
            for i in sites.len()..1025 {
                sites.insert(i.to_string(), tree.clone());
            }
        },
        "collection limits",
    );
    reject(|_, v| v["count"] = json!(257), "event count");
    reject(
        |_, v| v["checks"][3]["cursor"]["tick"] = json!(11890),
        "invalid journal clock",
    );
    reject(
        |_, v| {
            v["checks"].as_array_mut().unwrap().pop();
        },
        "target mismatch",
    );
    reject(
        |_, v| {
            v["checks"].as_array_mut().unwrap().pop();
            v["target"]["tick"] = json!(360);
        },
        "head mismatch",
    );
    let actual = &valid["checks"][3]["sections"]["custody"];
    reject(
        |_, v| v["checks"][3]["sections"]["custody"] = json!("wrong"),
        &format!(
            "tick 361 seq 1 custody: expected wrong, actual {}",
            actual.as_str().unwrap()
        ),
    );
}

#[test]
fn journal_tracks_distance_in_tick_zero_order_and_refuses_a_late_start() {
    let mut live = recording();
    let mut control = scene(STREET);
    let track = json!({"op":"track_distance"});
    let step = json!({"op":"step","ticks":10});
    for cmd in [
        orders(),
        convoy("hold"),
        track.clone(),
        convoy("release"),
        step.clone(),
        json!({"op":"surface_distance"}),
    ] {
        same(&mut live, &mut control, &cmd);
    }
    let saved = trace(&mut live);
    assert_eq!(
        saved["events"],
        json!([
            {"tick":0,"seq":1,"command":convoy("hold")},
            {"tick":0,"seq":2,"command":track},
            {"tick":0,"seq":3,"command":convoy("release")}
        ])
    );
    let fp = same(&mut live, &mut control, &json!({"op":"fingerprint"}));
    assert_ne!(
        saved["checks"][1]["sections"]["lanes"],
        saved["checks"][2]["sections"]["lanes"]
    );
    assert_eq!(
        replay(&recording(), &saved).unwrap()["fingerprint"]["sections"],
        fp["sections"]
    );
    same(&mut live, &mut control, &orders());
    same(&mut live, &mut control, &step);
    let before = trace(&mut live);
    assert!(
        execute(&mut live, &track)
            .unwrap_err()
            .contains("tick zero")
    );
    assert_eq!(trace(&mut live), before);
    assert_eq!(live.journal_stop(), None);
}

#[test]
fn journal_records_daylight_and_replays_on_the_initial_plan() {
    let mut source = recording();
    let mut control = scene(STREET);
    let time = json!({"op":"set_time","minute":600});
    let step = json!({"op":"step","ticks":10});
    for cmd in [&orders(), &step, &time, &step] {
        same(&mut source, &mut control, cmd);
    }
    let fp = same(&mut source, &mut control, &json!({"op":"fingerprint"}));
    let saved = trace(&mut source);
    assert_eq!(saved["events"], json!([{"tick":10,"seq":1,"command":time}]));
    assert_eq!(saved["command_bytes"], time.to_string().len());
    assert_eq!(saved["plan"], saved["checks"][1]["sections"]["plan"]);
    assert_ne!(saved["plan"], fp["sections"]["plan"]);
    assert_eq!(
        saved["checks"][2]["sections"]["plan"],
        fp["sections"]["plan"]
    );
    let mut live = recording();
    let mut untouched = scene(STREET);
    same(&mut live, &mut untouched, &orders());
    assert_eq!(
        replay(&live, &saved).unwrap()["fingerprint"]["sections"],
        fp["sections"]
    );
    let mut missing = saved.clone();
    missing["events"] = json!([]);
    let mut moved = saved;
    moved["events"][0]["tick"] = json!(20);
    for (bad, reason) in [(missing, "event count"), (moved, "mistimed order")] {
        let before = trace(&mut live);
        assert!(replay(&live, &bad).unwrap_err().contains(reason));
        assert_eq!(trace(&mut live), before);
        same(&mut live, &mut untouched, &convoy("hold"));
        same(&mut live, &mut untouched, &step);
        same(&mut live, &mut untouched, &json!({"op":"fingerprint"}));
    }
}

#[test]
fn journal_replays_a_mid_trial_night_order_through_midnight() {
    let trial = include_str!("../../progression.jsonl");
    let mut control = scene(trial);
    let plan = json!(control.world);
    let mut source = Session::recording().unwrap();
    for line in trial.lines() {
        source.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let night = json!({"op":"set_time","minute":1439});
    same(&mut source, &mut control, &json!({"op":"step","ticks":10}));
    same(&mut source, &mut control, &night);
    // set_time clears the old phase. At rate 901 the fourth tick crosses
    // midnight with 4/3600 of the next minute already elapsed.
    same(&mut source, &mut control, &json!({"op":"step","ticks":4}));
    let saved = trace(&mut source);
    assert_eq!(
        saved["events"],
        json!([{"tick":10,"seq":1,"command":night}])
    );

    let mut live = Session::recording().unwrap();
    live.execute(serde_json::from_str(trial.lines().next().unwrap()).unwrap())
        .unwrap();
    let expected = control_fingerprint(&mut control);
    for report in [
        replay(&live, &saved).unwrap(),
        restore(&mut live, &plan, &saved).unwrap(),
    ] {
        assert_eq!(
            report["target"],
            json!({"epoch":1,"tick":14,"last_applied_seq":1})
        );
        assert_eq!(report["fingerprint"], expected);
    }
    assert_eq!(
        json!(live.world.environment),
        json!({"minute":0,"progression":{"rate":901,"remainder":4}})
    );
    same(&mut live, &mut control, &json!({"op":"step","ticks":1}));
    same(&mut live, &mut control, &json!({"op":"fingerprint"}));
}

#[test]
fn journal_replays_night_on_both_sides_of_midnight() {
    let mut source = recording();
    let mut control = scene(STREET);
    let initial = recording();
    same(&mut source, &mut control, &orders());
    for (seq, minute) in [(1usize, 1439), (2, 0)] {
        let cmd = json!({"op":"set_time","minute":minute});
        same(&mut source, &mut control, &cmd);
        same(&mut source, &mut control, &json!({"op":"pose","id":0}));
        let fp = same(&mut source, &mut control, &json!({"op":"fingerprint"}));
        let saved = trace(&mut source);
        assert_eq!(saved["count"], seq);
        assert_eq!(
            saved["events"][seq - 1],
            json!({"tick":0,"seq":seq,"command":cmd})
        );
        assert_eq!(
            replay(&initial, &saved).unwrap()["fingerprint"]["sections"],
            fp["sections"]
        );
    }
    let saved = trace(&mut source);
    assert!(source.execute(Command::SetTime { minute: 1440 }).is_err());
    assert_eq!(trace(&mut source), saved);
}

#[test]
fn journal_rejects_bad_section_names_before_replay() {
    let mut live = recording();
    for cmd in [orders(), json!({"op":"step","ticks":10})] {
        execute(&mut live, &cmd).unwrap();
    }
    let mut saved = trace(&mut live);
    // A replay reaching even the first check would fail there instead.
    saved["checks"][0]["sections"]["supply"] = json!("earlier");
    let last = &mut saved["checks"][1]["sections"];
    last.as_object_mut().unwrap().remove("clock");
    assert!(
        replay(&live, &saved)
            .unwrap_err()
            .contains("missing journal section")
    );
    saved["checks"][1]["sections"]["other"] = json!("bad");
    assert!(
        replay(&live, &saved)
            .unwrap_err()
            .contains("unknown or duplicate")
    );
    let wire = saved.to_string();
    for extra in [
        r#""plan":"x""#.to_string(),
        (0..100_000)
            .map(|i| format!(r#""x{i}":"x""#))
            .collect::<Vec<_>>()
            .join(","),
    ] {
        let bytes = wire.replace(r#""other":"bad""#, &extra);
        assert!(bytes.len() < 2 << 20);
        let Err(error) = serde_json::from_str::<strategy_engine::journal::Trace>(&bytes) else {
            panic!("accepted extra sections")
        };
        // Refuse the first offending key, not after collecting the entire map.
        assert!(
            error.to_string().contains("unknown or duplicate") && error.column() < 4096,
            "{error}"
        );
    }
}

#[test]
fn journal_keeps_running_after_refused_starts_and_observations() {
    let mut live = recording();
    let mut control = scene(STREET);
    let step = json!({"op":"step","ticks":1});
    same(&mut live, &mut control, &orders());
    same(&mut live, &mut control, &step);
    for (cmd, error) in [
        (
            json!({"op":"travel","route":{"between":{"from":"store","to":"missing"}},"speed":2,"width":0.6,"height":1.8}),
            Some("doorway requires a building: missing"),
        ),
        (
            json!({"op":"generate","recipe":{"seed":25,"landscape":"street","homes":5,"trees":0,"rocks":0}}),
            Some("recipe supports 0..4 homes per ward, 0..28 trees and 0..10 rocks"),
        ),
        (json!({"op":"fingerprint"}), None),
    ] {
        let before = serde_json::to_vec(live.export_journal().unwrap()).unwrap();
        if let Some(error) = error {
            assert_eq!(execute(&mut live, &cmd).unwrap_err(), error, "{cmd}");
        } else {
            let reply: Value = serde_json::from_slice(&execute(&mut live, &cmd).unwrap()).unwrap();
            assert_eq!(reply["result"], "fingerprint");
            assert_eq!(reply["tick"], 3);
        }
        assert_eq!(live.journal_stop(), None, "{cmd}");
        assert_eq!(
            serde_json::to_vec(live.export_journal().unwrap()).unwrap(),
            before,
            "{cmd}"
        );
        let next = same(&mut live, &mut control, &step);
        assert_eq!(next["tick"], trace(&mut live)["target"]["tick"]);
    }
}

#[test]
fn journal_support_read_preserves_the_delivery_but_replacing_the_rig_ends_it() {
    let rig = include_str!("../../../scenes/support.json");
    let mut live = Session::recording().unwrap();
    live.load_support_fixture(rig).unwrap();
    // Only the rig has support groups. Run a delivery beside its 16 m plot.
    for cmd in [
        json!({"op":"site","id":"store","center":[14,0],"size":[4,4],"door":"east","door_angle":90}),
        json!({"op":"site","id":"mill","center":[30,0],"size":[4,4],"door":"west","door_angle":90}),
        json!({"op":"road","id":"lane","points":[[18,0],[26,0]]}),
        json!({"op":"supply","plan":{
            "crews":[{"home":"store","count":1}],
            "stock":[{"site":"store","good":"grain","units":1}],
            "requests":[{"from":"store","to":"mill","good":"grain","units":1}]
        }}),
        json!({"op":"step","ticks":1}),
    ] {
        execute(&mut live, &cmd).unwrap();
    }
    let before = trace(&mut live);
    let probe = json!({"op":"support","site":"rig","without":"post"});
    let reply: Value = serde_json::from_slice(&execute(&mut live, &probe).unwrap()).unwrap();
    assert_eq!(reply["unsupported"], json!(["beam"]));
    assert_eq!(trace(&mut live), before);
    let hold = convoy("hold");
    execute(&mut live, &hold).unwrap();
    let saved = trace(&mut live);
    assert_eq!(saved["events"], json!([{"tick":1,"seq":1,"command":hold}]));

    live.load_support_fixture(rig).unwrap();
    assert!(live.traffic().is_none());
    assert_eq!(live.journal_stop(), Some("recorded trial ended"));
    assert_eq!(trace(&mut live), saved);
}

#[test]
fn journal_freezes_only_when_an_accepted_command_ends_the_trial() {
    let first = |scene: &str| serde_json::from_str::<Value>(scene.lines().next().unwrap()).unwrap();
    let map = first(include_str!("../../../scenes/production.jsonl"));
    let hill = first(include_str!("../../../scenes/hill-road.jsonl"));
    let supply = orders();
    let traffic =
        json!({"op":"traffic","flows":[{"from":"west","to":"east","count":1,"interval_ticks":10}]});
    let mut live = Session::recording().unwrap();
    let mut initial = Session::recording().unwrap();
    let mut missed = Vec::new();
    for (plan, start, end) in [
        (&map, &supply, hill.clone()),
        (&map, &supply, json!({"op":"reset"})),
        (
            &hill,
            &traffic,
            json!({"op":"relief","plan":{"seed":73,"peak":1.4,"half_pass":10}}),
        ),
        (
            &hill,
            &traffic,
            json!({"op":"hydrology","plan":{"spillway":{"id":1,"at":[-24,-16],"release_lps":1450},"runoff_mm_day":20}}),
        ),
        (&map, &supply, json!({"op":"move_stairs","x":3})),
        (
            &map,
            &supply,
            json!({"op":"road","id":"lane","points":[[30,30],[36,30]]}),
        ),
        (
            &hill,
            &traffic,
            json!({"op":"native_road","id":"climb","native_width":1.4,"points":[[7,10.25],[50,10.25]]}),
        ),
        (
            &map,
            &supply,
            json!({"op":"site","id":"plot","center":[22,10],"size":[3,3]}),
        ),
        (&map, &supply, json!({"op":"remove","id":"fountain"})),
        (&map, &supply, json!({"op":"vary","id":"bakery","seed":25})),
        (&map, &supply, first(STREET)),
        (
            &map,
            &supply,
            json!({"op":"travel","route":{"between":{"from":"store","to":"mill"}},"speed":2,"width":0.6,"height":1.8}),
        ),
        (&map, &supply, json!({"op":"clear_motion"})),
    ] {
        execute(&mut initial, plan).unwrap();
        execute(&mut live, plan).unwrap();
        execute(&mut live, start).unwrap();
        execute(&mut live, &json!({"op":"step","ticks":1})).unwrap();
        let before = serde_json::to_vec(live.export_journal().unwrap()).unwrap();
        let refused = json!({"op":"remove","id":"missing"});
        assert!(execute(&mut live, &refused).is_err());
        assert_eq!(live.journal_stop(), None);
        assert_eq!(
            serde_json::to_vec(live.export_journal().unwrap()).unwrap(),
            before
        );

        execute(&mut live, &end).unwrap();
        if live.journal_stop() != Some("recorded trial ended") {
            missed.push(end["op"].clone());
        }
        let frozen = serde_json::to_vec(live.export_journal().unwrap()).unwrap();
        assert_eq!(frozen, before, "{end}");
        let saved: Value = serde_json::from_slice(&frozen).unwrap();
        assert_eq!(replay(&initial, &saved).unwrap()["target"], saved["target"]);

        execute(&mut live, &map).unwrap();
        execute(&mut live, &supply).unwrap();
        assert_eq!(live.journal_stop(), None);
        let epoch = saved["target"]["epoch"].as_u64().unwrap();
        assert_eq!(
            trace(&mut live)["target"],
            json!({"epoch":epoch+1,"tick":0,"last_applied_seq":0})
        );
    }
    assert!(missed.is_empty(), "missing stop for {missed:?}");
}

#[test]
fn remove_support_cannot_change_a_recording_or_its_export() {
    let queries = "{\"op\":\"inspect\"}\n{\"op\":\"fingerprint\"}\n{\"op\":\"export_journal\"}\n";
    let edit = json!({"op":"remove_support","site":"rig","slot":"post"});
    let input = format!("{STREET}{}\n{queries}{edit}\n{queries}", orders());
    let out = run("1", &input, 1);
    let replies: Vec<_> = out.lines().rev().take(7).collect();
    assert_eq!(replies[..3], replies[4..]);
    assert!(replies[0].contains("\"trace\""));
    assert!(replies[1].contains("\"combined\""));
    assert!(replies[2].contains("\"sites\""));
    let error: Value = serde_json::from_str(replies[3]).unwrap();
    assert_eq!(
        error["error"],
        "remove_support requires an unrecorded support fixture"
    );
}

#[test]
fn journal_wire_marks_a_frozen_prefix_until_the_next_start() {
    let step = "{\"op\":\"step_census\",\"ticks\":1}\n";
    let export = "{\"op\":\"export_journal\"}\n";
    let input = format!(
        "{STREET}{}\n{}{export}{step}{step}{export}{}\n{export}{}\n{export}",
        orders(),
        step.repeat(256),
        orders(),
        json!({"op":"clear_motion"})
    );
    let out = run("1", &input, 1);
    let mut replies = out
        .lines()
        .rev()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let ended = replies.next().unwrap();
    assert_eq!(ended["stopped"], "recorded trial ended");
    replies.next().unwrap();
    let fresh = replies.next().unwrap();
    assert!(fresh.get("stopped").is_none());
    assert_eq!(ended["trace"], fresh["trace"]);
    replies.next().unwrap();
    let stopped = replies.next().unwrap();
    assert_eq!(stopped["stopped"], "256 clock stops");
    assert_eq!(replies.next().unwrap()["tick"], 257);
    assert_eq!(replies.next().unwrap()["result"], "error");
    let prior = replies.next().unwrap();
    assert_eq!(prior["trace"], stopped["trace"]);
    assert!(prior.get("stopped").is_none());
}

fn run(workers: &str, input: &str, code: i32) -> String {
    use std::process::{Command, Stdio};
    let mut child = Command::new(crate::ENGINE)
        .arg("--journal")
        .env("STRATEGY_WORKERS", workers)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let output = std::thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(input.as_bytes()).unwrap());
        child.wait_with_output().unwrap()
    });
    assert_eq!(output.status.code(), Some(code));
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), input.lines().count());
    text
}

#[test]
fn journal_counts_cr_against_the_limit_and_drains_oversized_lines() {
    let reset = r#"{"op":"reset"}"#;
    let exact = format!("{reset}{}", " ".repeat((2 << 20) - reset.len()));
    let input = format!(
        "{exact}\n{exact}\r\n{exact}{}\n{reset}",
        " ".repeat(2 << 20)
    );
    let applied = "{\"result\":\"applied\"}\n";
    let refused = "{\"result\":\"error\",\"error\":\"journal input exceeds 2 MiB\"}\n";
    assert_eq!(
        run("1", &input, 1),
        format!("{applied}{refused}{refused}{applied}")
    );
}

#[test]
fn journal_wire_replays_one_worker_recording_on_four() {
    let source = include_str!("../../../scenes/avenues.jsonl");
    let script = format!(
        "{source}{}\n{}\n{}\n",
        json!({"op":"step_census","ticks":128}),
        json!({"op":"fingerprint"}),
        json!({"op":"export_journal"})
    );
    let out = run("1", &script, 0);
    let mut replies = out
        .lines()
        .rev()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let saved = replies.next().unwrap()["trace"].take();
    let fp = replies.next().unwrap();
    assert_eq!(saved["events"], json!([]));
    let replay = json!({"op":"replay_journal","trace":saved});
    let input = format!(
        "{source}{}\n{replay}\n{}\n",
        "x".repeat(2 << 20) + "é",
        json!({"op":"census"})
    );
    let output = run("4", &input, 1);
    let mut lines = output
        .lines()
        .rev()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let current = lines.next().unwrap();
    assert_eq!(current["tick"], 0);
    assert_eq!(current["worker_limit"], 4);
    let result = lines.next().unwrap();
    assert_eq!(result["result"], "replayed", "{result}");
    assert_eq!(result["checked"], 2);
    assert_eq!(result["target"]["tick"], 128);
    assert_eq!(result["fingerprint"]["sections"], fp["sections"]);
    assert_eq!(
        lines.next().unwrap()["error"],
        "journal input exceeds 2 MiB"
    );

    let restore = json!({"op":"restore_journal","trace":saved,"plan":scene(source).world});
    let census = json!({"op":"census"});
    let input = format!(
        "{OTHER}{}\n{restore}\n{census}\n{}\n",
        json!({"op":"step","ticks":17}),
        json!({"op":"fingerprint"})
    );
    let out = run("4", &input, 0);
    let mut lines = out
        .lines()
        .rev()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    assert_eq!(lines.next().unwrap(), fp);
    let current = lines.next().unwrap();
    assert_eq!(current["worker_limit"], 4);
    assert_eq!(current["tick"], 128);
    let reply = lines.next().unwrap();
    assert_eq!(reply["result"], "restored");
    assert_eq!(reply["paused"], true);
    assert_eq!(reply["target"], saved["target"]);
}
