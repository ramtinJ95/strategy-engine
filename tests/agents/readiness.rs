//! Resident reference for readiness calm-reach and large-population checks.
#[cfg(feature = "viewer")]
#[path = "readiness/profile.rs"]
mod profile;

use super::{ENGINE, common::TempDir, run, transcript_from};
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Stdio},
};

const PLAN: &str = include_str!("../../scenes/readiness.jsonl");
#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
const TRACE: &str = include_str!("../dispatch/readiness.jsonl");

#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
const STOPS: [(u64, u64, u64, u64); 6] = [
    (360, 12, 16368, 0),
    (1360, 31, 16349, 2),
    (3360, 70, 16311, 3),
    (5860, 119, 16264, 7),
    (9210, 185, 16195, 8),
    (12610, 250, 16128, 10),
];

fn parse(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

fn process(workers: u32) -> Command {
    let mut cmd = Command::new(ENGINE);
    cmd.env("STRATEGY_WORKERS", workers.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    cmd
}

#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
fn scenario(dir: &TempDir, workers: u32) -> std::process::Child {
    process(workers)
        .arg("--scenario")
        .arg(&dir.0)
        .spawn()
        .unwrap()
}

#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
fn revision(plan: &str) -> TempDir {
    let dir = TempDir::new("readiness");
    let gate = dir.0.join("gate");
    fs::create_dir(&gate).unwrap();
    fs::write(gate.join("plan.jsonl"), plan).unwrap();
    let describe = r#"{"op":"describe_scenario","revision":"gate"}"#;
    let reply = run(scenario(&dir, 1), describe, true);
    fs::write(gate.join("manifest.json"), reply[0]["manifest"].to_string()).unwrap();
    dir
}

#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
fn number(v: &Value) -> u64 {
    v.as_u64().unwrap()
}

#[cfg_attr(not(feature = "viewer"), allow(dead_code))]
fn census(mut value: Value, workers: u32) -> Value {
    let fields = value.as_object_mut().unwrap();
    assert_eq!(fields.remove("worker_limit"), Some(json!(workers)));
    fields.remove("workers_last_tick").unwrap();
    fields.remove("task_workers_last_tick").unwrap();
    value
}

#[test]
fn calm_reach_distinguishes_the_bridge_footprint_from_the_spring() {
    let input = format!(
        r#"{PLAN}{{"op":"calm_reach","min":[174,32],"max":[186,48]}}
{{"op":"calm_reach","min":[88,39],"max":[89,40]}}
{{"op":"calm_reach","min":[-192,-192],"max":[-190,-190]}}
"#
    );
    let bytes = transcript_from(process(1).spawn().unwrap(), &input, 0);
    let replies: Vec<_> = bytes.lines().map(parse).collect();
    assert!(replies[1]["first_over_limit"].is_null());
    assert!(replies[1]["wet_samples"].as_u64().unwrap() > 0);
    assert_eq!(replies[2]["first_over_limit"]["rule"], "surface_grade");
    assert_eq!(replies[3]["wet_samples"], 0);
}

#[cfg(not(debug_assertions))]
#[test]
fn food_arrives_while_the_timber_convoy_is_still_on_the_road() {
    let dir = revision(PLAN);
    let output = transcript_from(scenario(&dir, 1), TRACE, 0);
    let replies: Vec<_> = output.lines().map(parse).collect();
    let final_traffic = replies
        .iter()
        .rev()
        .find(|r| r["result"] == "traffic")
        .unwrap();
    let board = &final_traffic["supply"];
    for (i, delivered) in [4, 2, 4, 0].into_iter().enumerate() {
        assert_eq!(board["requests"][i]["delivered"], delivered);
    }
    assert_eq!(final_traffic["status"], "running");
}
