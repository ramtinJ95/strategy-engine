use super::{engine, run};
use serde_json::{Value, json};

#[path = "closure/live.rs"]
mod live;

const TRACE: &str = include_str!("../traces/close-bridge.jsonl");
const REMOVE: &str = r#"{"op":"remove","id":"bridge"}"#;
const HOLD: &str = r#"{"op":"convoy","lane":0,"action":"hold"}"#;
const AVOID: &str = r#"{"op":"convoy","lane":0,"action":{"avoid":"bridge"}}"#;
const RELEASE: &str = r#"{"op":"convoy","lane":0,"action":"release"}"#;
const CLOSE: &str = r#"{"op":"road_closure","id":"bridge","action":"close"}"#;
const OPEN: &str = r#"{"op":"road_closure","id":"bridge","action":"open"}"#;

fn map() -> Value {
    let scene = include_str!("../../scenes/diversion.jsonl");
    serde_json::from_str(scene.lines().next().unwrap()).unwrap()
}

fn delivery() -> String {
    let (start, _) = TRACE.split_once(REMOVE).unwrap();
    format!("{}\n{start}", map())
}

fn mill(x: i32) -> String {
    let mut site = map()["plan"]["sites"]["mill"].take();
    site["op"] = json!("site");
    site["id"] = json!("mill");
    site["center"] = json!([x, 0]);
    site.to_string()
}

fn forecast(f: &Value, distance: f64, ticks: u32) {
    assert_eq!(f["status"], "arrived");
    assert_eq!(f["distance"], distance);
    assert_eq!(f["tick"], ticks);
}

fn crosses(route: &Value, from: [f64; 2], to: [f64; 2]) {
    let via = route["via"].as_array().unwrap();
    assert!(
        via.windows(2)
            .any(|p| p[0]["at"] == json!(from) && p[1]["at"] == json!(to)),
        "missing {from:?} → {to:?} in {route}"
    );
}

#[test]
fn accepted_edits_end_delivery_and_queries_describe_a_new_trip() {
    let input = format!("{}\n{TRACE}", map());
    let out = run(engine(), &input, false);
    assert_eq!(out[4], json!({"result":"applied"}));
    crosses(&out[8], [-4., -6.], [4., -6.]);
    forecast(&out[9], 35., 1050);
}

#[test]
fn occupied_destination_move_waits_for_the_last_crew_member_at_home() {
    let input = |tick| delivery().replace("\"ticks\":160", &format!("\"ticks\":{tick}"));
    let edit = mill(16);
    let mid = run(engine(), &format!("{}{edit}\n", input(160)), false);
    assert!(mid.last().unwrap()["error"].is_string());

    let done = run(
        engine(),
        &format!(
            "{}{edit}\n{}\n",
            input(1561),
            include_str!("../traces/road-closure.jsonl")
                .lines()
                .next()
                .unwrap()
        ),
        true,
    );
    assert_eq!(done[2]["lanes"][0]["arrived"], 4);
    assert_eq!(done[4], json!({"result":"applied"}));
    forecast(&done[5], 25., 750);
}

#[test]
fn only_the_diverted_lane_takes_the_ridge() {
    let flow = json!({"from":"bakery","to":"mill","count":4,"interval_ticks":30,"cargo":"crate"});
    let traffic = json!({"op":"traffic","flows":[flow.clone(), flow]});
    let input = format!(
        r#"{}
{traffic}
{{"op":"step","ticks":160}}
{HOLD}
{AVOID}
{RELEASE}
{{"op":"step","ticks":360}}
"#,
        map()
    );
    let replies = run(engine(), &input, true);
    let walked = replies.last().unwrap();
    assert_eq!(walked["agents"][0]["position"][2], -6.);
    assert_eq!(walked["agents"][4]["position"][2], 0.);
}

#[test]
fn road_closure_delivery_uses_the_bypass_both_ways_then_reopens() {
    let trace = include_str!("../traces/road-closure.jsonl");
    let out = run(engine(), &format!("{}\n{trace}", map()), true);
    forecast(&out[1], 23., 690);
    assert_eq!(out[2]["closed"], true);
    crosses(&out[3], [-4., -6.], [4., -6.]);
    forecast(&out[4], 35., 1050);
    assert_eq!(out[6]["agents"][0]["position"][2], -6.);
    assert_eq!(out[9]["agents"][0]["position"][2], -6.);
    assert_eq!(out[11]["status"], "complete");
    assert_eq!(out[13]["closed"], false);
    assert_eq!(out[14], out[1]);
}
