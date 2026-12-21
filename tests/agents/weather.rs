use super::{engine, run, transcript};
use serde_json::{Value, json};
use std::fmt::Write;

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
    let (mut before, mut after) = (replies[3].clone(), replies[5].clone());
    assert_eq!(before["version"], 2);
    assert_eq!(before["tick"], 43);
    assert_ne!(before["combined"].take(), after["combined"].take());
    assert_ne!(
        before["sections"]["plan"].take(),
        after["sections"]["plan"].take()
    );
    assert_eq!(before, after);
    assert_eq!(
        replies[9]["environment"],
        json!({
            "minute":599,"progression":{"rate":7,"remainder":301},"weather":storm
        })
    );
    assert_eq!(replies[10], replies[5]);
    assert_eq!(replies[12]["tick"], 44);
    let control = run(engine(), &format!("{start}\n{FOLLOW}"), true);
    assert_eq!(replies[11], control[5]);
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
    assert!(s.rain_sample(at, true).unwrap().wet);
    let set = format!(r#"{{"op":"set_weather","weather":{STORM}}}"#);
    s.execute(serde_json::from_str(&set).unwrap()).unwrap();
    let trace = serde_json::to_vec(s.export_journal().unwrap()).unwrap();
    let sample = s.rain_sample(at, true).unwrap();
    // [-16, 1, 11] is outside the bakery's southwest corner. Tracing
    // (+1, +1, -1) reaches its west window frame at x = -15.04,
    // y = 1.96, z = 10.04. A vertical ray stays outside.
    assert!(!sample.wet);
    let hit = sample.cover.as_ref().unwrap();
    assert_eq!(hit.site, "bakery");
    assert_eq!(hit.part, strategy_engine::Part::Wall);
    assert_eq!(
        serde_json::to_vec(s.export_journal().unwrap()).unwrap(),
        trace
    );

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
        serde_json::to_vec(&restored.rain_sample(at, true).unwrap()).unwrap(),
        serde_json::to_vec(&sample).unwrap()
    );
}

#[test]
fn invalid_presets_leave_the_live_delivery_and_next_tick_byte_identical() {
    let start = delivery();
    let mut input = format!("{start}\n");
    let mut expected = Vec::new();
    for (preset, reason) in [
        (
            STORM.replace("1000", "1001"),
            "rain_permille must be in 0..=1000",
        ),
        (
            STORM.replace("-800", "-801"),
            "wind_cm_s components must be in -800..=800",
        ),
        (
            STORM.replace(",800", ",801"),
            "wind_cm_s components must be in -800..=800",
        ),
        (STORM.replace("1000", "-1"), "expected u16"),
        (STORM.replace("1000", "2.5"), "expected u16"),
        (STORM.replace("-800,800", "0"), "length"),
        (STORM.replace("-800", "0.5"), "expected i16"),
        (STORM.replace("4294967295", "4294967296"), "expected u32"),
        (STORM.replace("4294967295", r#""7""#), "expected u32"),
        (CALM.replace(r#""seed":0,"#, ""), "missing field"),
        (CALM.replace(r#""wind_cm_s":[0,0],"#, ""), "missing field"),
        (CALM.replace(r#","rain_permille":0"#, ""), "missing field"),
        (CALM.replace('{', r#"{"seed":1,"#), "duplicate field"),
        (CALM.replace('{', r#"{"gust":1,"#), "unknown field"),
        ("null".into(), "weather object"),
        ("[0,[0,0],0]".into(), "weather object"),
    ] {
        writeln!(input, r#"{{"op":"set_weather","weather":{preset}}}"#).unwrap();
        let map = format!(
            r#"{{"op":"map","plan":{{"sites":{{}},"environment":{{"weather":{preset}}}}}}}"#
        );
        // Check the envelope, but send the original bytes to preserve duplicate keys.
        serde_json::from_str::<Value>(&map).unwrap();
        writeln!(input, "{map}").unwrap();
        expected.extend([reason; 2]);
    }
    input.push_str(FOLLOW);
    let edited = transcript(&input, 1);
    let control = transcript(&format!("{start}\n{FOLLOW}"), 0);
    let mut actual = edited.split_inclusive('\n');
    let mut clean = control.split_inclusive('\n');
    for _ in start.lines() {
        assert_eq!(actual.next(), clean.next());
    }
    for reason in expected {
        let reply: Value = serde_json::from_str(actual.next().unwrap()).unwrap();
        assert!(
            reply["error"].as_str().is_some_and(|e| e.contains(reason)),
            "expected {reason}, got {reply}"
        );
    }
    assert!(actual.eq(clean));
}

#[test]
fn setter_cannot_opt_in_and_explicit_calm_round_trips() {
    let set = format!(r#"{{"op":"set_weather","weather":{STORM}}}"#);
    let control = transcript(&format!("{PRODUCTION}{FOLLOW}"), 0);
    let refused = transcript(&format!("{PRODUCTION}{set}\n{FOLLOW}"), 1);
    let start = PRODUCTION.lines().count();
    assert!(
        refused
            .split_inclusive('\n')
            .skip(start + 1)
            .eq(control.split_inclusive('\n').skip(start))
    );
    let calm: Value = serde_json::from_str(CALM).unwrap();
    let map = json!({"op":"map","plan":{"sites":{},"environment":{"weather":calm}}});
    for replace in [
        r#"{"op":"map","plan":{"sites":{}}}"#,
        r#"{"op":"reset"}"#,
        r#"{"op":"generate","recipe":{"seed":17}}"#,
    ] {
        let r = run(
            engine(),
            &format!("{map}\n{{\"op\":\"inspect\"}}\n{replace}\n{set}\n{{\"op\":\"inspect\"}}"),
            false,
        );
        assert_eq!(r[1]["environment"], json!({"minute":720,"weather":calm}));
        assert_eq!(
            r[3]["error"],
            "set_weather requires a map with environment.weather"
        );
        assert!(r[4].get("environment").is_none());
    }
}

#[test]
fn schema_requires_the_complete_bounded_preset_on_both_paths() {
    let schema = json!(strategy_engine::Command::schema());
    let defs = &schema["$defs"];
    let command = schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["properties"]["op"]["const"] == "set_weather")
        .unwrap();
    for form in [&defs["Environment"], command] {
        assert_eq!(form["properties"]["weather"]["$ref"], "#/$defs/Weather");
    }
    assert_eq!(command["required"], json!(["op", "weather"]));
    let weather = &defs["Weather"];
    assert_eq!(
        weather["required"],
        json!(["seed", "wind_cm_s", "rain_permille"])
    );
    assert_eq!(weather["additionalProperties"], false);
    let p = &weather["properties"];
    assert_eq!(p["seed"]["maximum"], u32::MAX);
    assert_eq!(p["wind_cm_s"]["items"]["minimum"], -800);
    assert_eq!(p["wind_cm_s"]["items"]["maximum"], 800);
    assert_eq!(p["rain_permille"]["maximum"], 1000);
}
