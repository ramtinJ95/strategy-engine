use super::{engine, run};
use serde_json::{Value, json};

const PRODUCTION: &str = include_str!("../../scenes/production.jsonl");
const CALM: &str = r#"{"seed":0,"wind_cm_s":[0,0],"rain_permille":0}"#;
const STORM: &str = r#"{"seed":4294967295,"wind_cm_s":[-800,800],"rain_permille":1000}"#;
const FOLLOW: &str = r#"{"op":"inspect"}
{"op":"fingerprint"}
{"op":"step","ticks":1}
{"op":"fingerprint"}"#;

fn delivery() -> String {
    let (layout, trial) = PRODUCTION.trim().split_once('\n').unwrap();
    let mut map: Value = serde_json::from_str(layout).unwrap();
    let calm: Value = serde_json::from_str(CALM).unwrap();
    map["plan"]["environment"] = json!({"minute":599,"progression":{"rate":7},"weather":calm});
    format!("{map}\n{trial}\n{{\"op\":\"step\",\"ticks\":43}}")
}

#[test]
fn preset_changes_only_the_plan_and_keeps_delivery_and_clock() {
    let storm: Value = serde_json::from_str(STORM).unwrap();
    let set = json!({"op":"set_weather","weather":storm});
    let clear = format!(r#"{{"op":"set_weather","weather":{CALM}}}"#);
    let start = delivery();
    let fp = r#"{"op":"fingerprint"}"#;
    let replies = run(
        engine(),
        &format!("{start}\n{fp}\n{set}\n{fp}\n{clear}\n{fp}\n{set}\n{FOLLOW}"),
        true,
    );
    assert_eq!(replies[4], json!({"result":"applied"}));
    assert_eq!(replies[3], replies[7]);
    assert_eq!(
        replies[9]["environment"],
        json!({
            "minute":599,"progression":{"rate":7,"remainder":301},"weather":storm,
            // The storm has only begun, over dry ground.
            "soaked":0
        })
    );
    assert_eq!(replies[12]["tick"], 44);
}

#[test]
fn rain_drift_replays_at_the_delivery_tick() {
    let mut s = strategy_engine::Session::recording().unwrap();
    let start = delivery();
    let (map, trial) = start.split_once('\n').unwrap();
    s.execute(serde_json::from_str(map).unwrap()).unwrap();
    let plan = serde_json::to_value(&s.world).unwrap();
    for line in trial.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let at = [-16., 1., 11.];
    assert!(s.world.rain_sample(at).unwrap().cover.is_none());
    let set = format!(r#"{{"op":"set_weather","weather":{STORM}}}"#);
    s.execute(serde_json::from_str(&set).unwrap()).unwrap();
    let trace = serde_json::to_vec(s.export_journal().unwrap()).unwrap();
    let sample = s.world.rain_sample(at).unwrap();
    assert!(!sample.wet);
    assert_eq!(sample.cover.as_ref().unwrap().site, "bakery");

    let mut restored = strategy_engine::Session::recording().unwrap();
    let report = restored
        .prepare_restore(
            serde_json::from_value(plan).unwrap(),
            serde_json::from_slice(&trace).unwrap(),
        )
        .unwrap()
        .publish();
    assert_eq!(report.target.tick, 43);
    assert_eq!(
        serde_json::to_vec(&restored.world.rain_sample(at).unwrap()).unwrap(),
        serde_json::to_vec(&sample).unwrap()
    );
}
