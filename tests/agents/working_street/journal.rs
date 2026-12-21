use super::{STREET, check_balance, delivery, orders, scene};
use serde_json::{Value, json};
use strategy_engine::{Command, Session};

const OTHER: &str = include_str!("../../../scenes/production.jsonl");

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
            let cursor = json!({"epoch":1,"tick":tick,"last_applied_seq":seq});
            checks
                .push(json!({"cursor":cursor,"sections":fp["sections"],"combined":fp["combined"]}));
            let saved = trace(&mut live);
            assert_eq!(saved["target"], cursor);
            let report = replay(&live, &saved).unwrap();
            assert_eq!(report["target"], cursor);
            assert_eq!(report["fingerprint"]["combined"], fp["combined"]);
        }
    }
    assert!(control.export_journal().is_err());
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
    assert_eq!(live.world.environment.minute(), 600);
    same(
        &mut live,
        &mut control,
        &json!({"op":"set_time","minute":840}),
    );
    same(&mut live, &mut control, &json!({"op":"step","ticks":1}));
    same(&mut live, &mut control, &json!({"op":"fingerprint"}));
}

#[test]
fn restores_over_another_trip_and_continues_through_both_fuel_cursors() {
    let mut control = scene(STREET);
    let plan = json!(control.world);
    let mut live = recording();
    execute(&mut live, &orders()).unwrap();
    let mut fuel = 0;
    for (tick, cmd) in delivery() {
        fuel += u32::from(cmd["op"] == "restock");
        let state = same(&mut live, &mut control, &cmd);
        assert_eq!(state["tick"], tick);
        let fp = same(&mut live, &mut control, &json!({"op":"fingerprint"}));
        if matches!(tick, 360 | 9840) {
            let saved = trace(&mut live);
            live = other_trip();
            let report = restore(&mut live, &plan, &saved).unwrap();
            assert_eq!(report["fingerprint"]["sections"], fp["sections"]);
            same(&mut live, &mut control, &json!({"op":"fingerprint"}));
        }
        check_balance(&mut live, &state, tick, fuel);
        super::check_store_crew(&mut live, tick);
    }
    assert_eq!(trace(&mut live)["target"]["tick"], 11889);
}

#[test]
fn journal_records_daylight_and_rejects_tampered_history() {
    let mut source = recording();
    let mut control = scene(STREET);
    let time = json!({"op":"set_time","minute":600});
    let step = json!({"op":"step","ticks":10});
    for cmd in [&orders(), &step, &time, &step] {
        same(&mut source, &mut control, cmd);
    }
    let fp = same(&mut source, &mut control, &json!({"op":"fingerprint"}));
    let saved = trace(&mut source);
    let live = recording();
    assert_eq!(
        replay(&live, &saved).unwrap()["fingerprint"]["sections"],
        fp["sections"]
    );
    let mut bad = saved;
    bad["events"] = json!([]);
    assert!(replay(&live, &bad).is_err());
}

#[test]
fn a_fitted_opening_ends_the_trial_like_any_layout_edit_and_replays() {
    let wall = json!({"op":"wall","id":"w","points":[[-40,-40],[-28,-40],[-28,-28]]});
    let step = |ticks| json!({"op":"step","ticks":ticks});
    let mut live = recording();
    execute(&mut live, &wall).unwrap();
    for cmd in [orders(), step(29), step(1), step(330)] {
        execute(&mut live, &cmd).unwrap();
    }
    let fit = json!({"op":"fit_opening","wall":"w","at":[-34,-40]});
    execute(&mut live, &fit).unwrap();
    // The motion was forecast against the old line; no walker carries on.
    assert!(execute(&mut live, &step(60)).is_err());
    let saved = trace(&mut live);
    assert_eq!(saved["target"]["tick"], 360);
    let mut fresh = recording();
    execute(&mut fresh, &wall).unwrap();
    assert_eq!(replay(&fresh, &saved).unwrap()["target"], saved["target"]);
}
