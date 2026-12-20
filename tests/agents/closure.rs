//! Current resident protocol boundary, not a policy for carrying stock across edits.
use super::{engine, run, transcript};
use serde_json::{Value, json};

const TRACE: &str = include_str!("../traces/close-bridge.jsonl");
const REMOVE: &str = r#"{"op":"remove","id":"bridge"}"#;
const HOLD: &str = r#"{"op":"convoy","lane":0,"action":"hold"}"#;
const AVOID: &str = r#"{"op":"convoy","lane":0,"action":{"avoid":"bridge"}}"#;
const RELEASE: &str = r#"{"op":"convoy","lane":0,"action":"release"}"#;
const NEXT: &str = r#"{"op":"step","ticks":1}
{"op":"fingerprint"}
{"op":"custody_trace","limit":16}
{"op":"route","from":"bakery","to":"mill"}
"#;

fn map() -> Value {
    let scene = include_str!("../../scenes/diversion.jsonl");
    serde_json::from_str(scene.lines().next().unwrap()).unwrap()
}

fn delivery() -> String {
    let (start, _) = TRACE.split_once(REMOVE).unwrap();
    format!("{}\n{start}", map())
}

// Only the refused command may add a reply. Include the newline and compare
// the actual wire bytes, not a reserialization or just the combined hash.
fn refused(start: &str, command: &str, error: &str, follow: &str) {
    let control = transcript(&format!("{start}{follow}"), 0);
    let edited = transcript(&format!("{start}{command}\n{follow}"), 1);
    let mut actual = edited.split_inclusive('\n');
    let mut expected = control.split_inclusive('\n');
    for cmd in start.lines() {
        assert_eq!(actual.next(), expected.next(), "before refusal: {cmd}");
    }
    let reply: Value = serde_json::from_str(actual.next().unwrap()).unwrap();
    assert_eq!(reply, json!({"result":"error","error":error}), "{command}");
    for cmd in follow.lines() {
        assert_eq!(actual.next(), expected.next(), "{cmd} after {command}");
    }
    assert!(actual.next().is_none(), "uncompared reply after {command}");
    assert!(expected.next().is_none(), "uncompared control reply");
}

#[test]
fn rejected_layout_keeps_the_next_delivery_tick_byte_for_byte() {
    let mut bad_map = map();
    bad_map["plan"]["roads"]
        .as_object_mut()
        .unwrap()
        .remove("bridge");
    bad_map["plan"]["sites"]["mill"]["center"] = json!([0, -6]);
    let start = delivery();
    refused(
        &start,
        &bad_map.to_string(),
        "site mill: site would overlap a road or its setback",
        NEXT,
    );
    refused(&start, &mill(0), "sites require 1.5 m of clearance", NEXT);
    refused(
        &start,
        r#"{"op":"road","id":"bridge","points":[[-4,0],[14,0]]}"#,
        "road would intersect a site or its setback",
        NEXT,
    );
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

fn after_edit(map: Value, edit: &str) -> (Value, Value) {
    let input = format!("{map}\n{}", TRACE.replace(REMOVE, edit));
    let [
        layout,
        supply,
        walking,
        trace,
        applied,
        census,
        custody,
        fingerprint,
        route,
        trip,
    ]: [Value; 10] = run(engine(), &input, false).try_into().unwrap();
    assert_eq!(layout["result"], "applied");
    assert_eq!(supply["tick"], 0);
    assert_eq!(walking["tick"], 160);
    // Trip endpoints at x = ±11.5: 23 m at 30 ticks/m = 690 ticks.
    forecast(&walking["lanes"][0]["forecast"], 23., 690);
    // Four units left at 0, 30, 60 and 90. All four tickets are in hand.
    let active = trace["active"].as_array().unwrap();
    assert_eq!(active.len(), 4);
    for (unit, entry) in active.iter().enumerate() {
        assert_eq!(
            entry["ticket"],
            json!({"request":0,"unit":unit,"attempt":1})
        );
        assert_eq!(entry["stage"], "carried");
        assert_eq!(entry["resident"], unit);
    }
    assert_eq!(applied, json!({"result":"applied"}), "{edit}");
    assert_eq!(census["error"], "start a traffic trial first", "{edit}");
    assert_eq!(custody["error"], "start a supply trial first", "{edit}");
    assert_eq!(
        fingerprint["error"], "fingerprint unsupported without resident traffic or supply",
        "{edit}"
    );
    (route, trip)
}

#[test]
fn accepted_edits_end_delivery_and_queries_describe_a_new_trip() {
    // A valid layout may disconnect the two doors.
    let mut single = map();
    single["plan"]["roads"]
        .as_object_mut()
        .unwrap()
        .remove("ridge");
    let (route, trip) = after_edit(single, REMOVE);
    for reply in [route, trip] {
        assert_eq!(reply["error"], "no road connection from bakery to mill");
    }

    let (route, trip) = after_edit(map(), REMOVE);
    // The ridge adds two 6 m sides: 23 + 12 = 35 m, or 1,050 ticks.
    crosses(&route, [-4., -6.], [4., -6.]);
    forecast(&trip, 35., 1050);

    // Replacing the very same mill ends the trial too. Moving it east adds 2 m.
    for (x, door, metres, ticks) in [(14, 11., 23., 690), (16, 13., 25., 750)] {
        let (route, trip) = after_edit(map(), &mill(x));
        assert_eq!(
            route["via"].as_array().unwrap().last().unwrap()["at"],
            json!([door, 0.])
        );
        forecast(&trip, metres, ticks);
    }
}

#[test]
fn last_turn_is_at_225_and_refusal_at_226_preserves_the_hold_and_release() {
    // Leader starts at -11.5; the fork at -4 is 7.5 m × 30 ticks/m = tick 225.
    let start = delivery();
    let held = |ticks| format!("{start}{}\n{HOLD}\n", json!({"op":"step","ticks":ticks}));
    let turn = format!("{}{AVOID}\n", held(65));
    let out = run(engine(), &turn, true);
    let diverted = out.last().unwrap();
    assert_eq!(diverted["tick"], 225);
    assert_eq!(diverted["agents"][0]["position"][0], -4.);
    assert_eq!(diverted["lanes"][0]["held"], true);
    forecast(&diverted["lanes"][0]["forecast"], 35., 1050);

    let follow = format!("{}\n{RELEASE}\n{NEXT}", json!({"op":"step","ticks":0}));
    refused(
        &held(66),
        AVOID,
        "convoy has already passed the fork",
        &follow,
    );
}

#[test]
fn only_the_diverted_lane_takes_the_ridge() {
    let flow = json!({"from":"bakery","to":"mill","count":4,"interval_ticks":30,"cargo":"crate"});
    let traffic = json!({"op":"traffic","flows":[flow,flow]});
    let start = format!(
        r#"{}
{traffic}
{{"op":"step","ticks":160}}
{HOLD}
"#,
        map()
    );
    let turn = format!("{start}{AVOID}\n{RELEASE}\n");
    let walk = r#"{"op":"step","ticks":360}"#;
    let replies = run(engine(), &format!("{turn}{walk}\n"), true);
    let [_, _, _, held, diverted, _, walked] = replies.as_slice() else {
        unreachable!()
    };
    assert_eq!(diverted["agents"], held["agents"]);
    assert_eq!(diverted["lanes"][1], held["lanes"][1]);
    forecast(&diverted["lanes"][0]["forecast"], 35., 1050);
    forecast(&diverted["lanes"][1]["forecast"], 23., 690);
    assert_eq!(walked["agents"][0]["position"][2], -6.);
    assert_eq!(walked["agents"][4]["position"][2], 0.);

    // Running nose to tail, lane 1 legitimately waits behind the turn.
    // Give the leader time to clear the fork in both runs. The other
    // four should now walk straight for 240 ticks (8 m) either way.
    let spaced = r#"{"op":"convoy","lane":1,"action":"hold"}
{"op":"step","ticks":120}
{"op":"convoy","lane":1,"action":"release"}
{"op":"step","ticks":240}
"#;
    let control = run(engine(), &format!("{start}{RELEASE}\n{spaced}"), true);
    let diverted = run(engine(), &format!("{turn}{spaced}"), true);
    for id in 4..8 {
        let x = control.last().unwrap()["agents"][id]["position"][0]
            .as_f64()
            .unwrap();
        let before = held["agents"][id]["position"][0].as_f64().unwrap();
        assert!((x - before - 8.).abs() < 1e-12);
        assert_eq!(
            diverted.last().unwrap()["agents"][id]["position"][0],
            x,
            "resident {id}"
        );
    }
}

#[test]
fn only_removal_reconnects_the_first_avenue_to_the_second() {
    // Keep the full layout but start only the first flow, not 8,192 walkers.
    let (avenues, _) = include_str!("../../scenes/avenues.jsonl")
        .trim_end()
        .rsplit_once('\n')
        .unwrap();
    let input = format!(
        r#"{avenues}
{{"op":"traffic","flows":[{{"from":"west1","to":"east1","count":128,"interval_ticks":24}}]}}
{HOLD}
{{"op":"convoy","lane":0,"action":{{"avoid":"avenue1"}}}}
{{"op":"remove","id":"avenue1"}}
{{"op":"census"}}
{{"op":"route","from":"west1","to":"east1"}}
"#
    );
    let replies = run(engine(), &input, false);
    let [.., held, avoid, remove, census, route] = replies.as_slice() else {
        unreachable!()
    };
    assert_eq!(held["lanes"][0]["held"], true);
    assert_eq!(avoid["error"], "no road connection from west1 to east1");
    assert_eq!(remove["result"], "applied");
    assert_eq!(census["error"], "start a traffic trial first");
    // Avenue 1 was at z = -204.75. Its doors now use avenue 2 end to end.
    crosses(route, [-75., -198.25], [75., -198.25]);
}
