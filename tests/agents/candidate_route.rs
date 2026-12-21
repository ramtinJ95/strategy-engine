use super::{ENGINE, engine, run, transcript_from};
use serde_json::{Value, json};
use std::process::{Command, Stdio};

const QUERIES: &str = include_str!("../traces/candidate-route.jsonl");

fn map() -> &'static str {
    include_str!("../../scenes/diversion.jsonl")
        .lines()
        .next()
        .unwrap()
}

fn parse(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

// Compare to a real commit in another process, not another preview. Use the
// very same edit object, including non-default site settings.
fn committed(layout: &str, query: &str, status: &str) -> Value {
    let candidate = run(engine(), &format!("{layout}\n{query}\n"), true)
        .pop()
        .unwrap();
    assert_eq!(candidate["result"], "candidate_route");
    assert_eq!(candidate["status"], status, "{query}");
    let q = parse(query);
    let edit = &q["edit"];
    let route = json!({"op":"route","from":q["from"],"to":q["to"]});
    let trip = json!({"op":"forecast","route":{"between":{"from":q["from"],"to":q["to"]}},
        "speed":q["speed"],"width":q["width"],"height":q["height"]});
    let live = run(
        engine(),
        &format!("{layout}\n{edit}\n{route}\n{trip}\n"),
        status == "routed",
    );
    let [_, applied, route, forecast] = live.as_slice() else {
        unreachable!()
    };
    if status == "invalid_edit" {
        assert_eq!(applied["result"], "error");
        assert_eq!(
            candidate,
            json!({"result":"candidate_route","status":"invalid_edit","error":applied["error"]})
        );
    } else if status == "route_error" {
        assert_eq!(applied["result"], "applied");
        assert_eq!(route["result"], "error");
        assert_eq!(
            candidate,
            json!({"result":"candidate_route","status":"route_error","error":route["error"]})
        );
    } else {
        assert_eq!(applied["result"], "applied");
        assert_eq!(candidate["via"], route["via"]);
        let mut expected = forecast.clone();
        assert_eq!(
            expected.as_object_mut().unwrap().remove("result"),
            Some(json!("forecast"))
        );
        assert_eq!(candidate["forecast"], expected);
    }
    candidate
}

#[test]
fn open_hall_preview_matches_the_accepted_edit_and_landmark_refusal() {
    let mut query = parse(QUERIES.lines().nth(1).unwrap());
    let hall = parse(include_str!("../../scenes/open-hall.jsonl"));
    let mut edit = hall["plan"]["sites"]["hall"].clone();
    edit["op"] = json!("site");
    edit["id"] = json!("mill");
    edit["center"] = json!([16, 0]);
    query["edit"] = edit;
    committed(map(), &query.to_string(), "routed");
    query["edit"]["landmark"] = json!("sails");
    let refused = committed(map(), &query.to_string(), "invalid_edit");
    assert_eq!(
        refused["error"],
        "open roof requires a plain house without a landmark"
    );
}

#[test]
fn candidate_route_matches_committed_trips_and_refusals() {
    let [bridge, moved, shut, disconnected, invalid]: [&str; 5] =
        QUERIES.lines().collect::<Vec<_>>().try_into().unwrap();
    assert_eq!(
        committed(map(), invalid, "invalid_edit")["error"],
        "sites require 1.5 m of clearance"
    );
    let mut missing = parse(bridge);
    missing["edit"]["id"] = json!("missing");
    assert_eq!(
        committed(map(), &missing.to_string(), "invalid_edit")["error"],
        "unknown id"
    );
    assert_eq!(
        committed(map(), disconnected, "route_error")["error"],
        "mill disconnected from roads"
    );
    let mut cut = parse(map());
    cut["plan"]["roads"]
        .as_object_mut()
        .unwrap()
        .remove("ridge");
    assert_eq!(
        committed(&cut.to_string(), bridge, "route_error")["error"],
        "no road connection from bakery to mill"
    );

    // 23 m straight plus the two 6 m sides of the ridge or 2 m to the new door.
    for (query, distance, ticks) in [(bridge, 35., 1050), (moved, 25., 750)] {
        let reply = committed(map(), query, "routed");
        let trip = &reply["forecast"];
        assert_eq!(trip["status"], "arrived");
        assert_eq!(trip["distance"], distance);
        assert_eq!(trip["tick"], ticks);
    }
    let shut = committed(map(), shut, "routed");
    assert_eq!(shut["forecast"]["status"], "blocked");
    assert_eq!(shut["forecast"]["hit"]["site"], "mill");
    assert_eq!(shut["forecast"]["hit"]["part"], "door");

    let mut slow = parse(moved);
    slow["speed"] = json!(1);
    slow["width"] = json!(0.6);
    slow["height"] = json!(1.7);
    let trip = committed(map(), &slow.to_string(), "routed");
    assert_eq!(trip["forecast"]["tick"], 1500);
    assert_eq!(trip["forecast"]["size"], json!([0.6, 1.7, 0.6]));
}

pub(super) fn journal(input: &str, exit: i32) -> String {
    let child = Command::new(ENGINE)
        .arg("--journal")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    transcript_from(child, input, exit)
}

#[test]
fn candidate_route_preserves_delivery_and_journal_bytes_even_after_refusal() {
    let start = include_str!("../traces/close-bridge.jsonl")
        .lines()
        .take(3)
        .collect::<Vec<_>>()
        .join("\n");
    let prefix = format!("{}\n{start}\n", map());
    let observe = r#"{"op":"fingerprint"}
{"op":"custody_trace","limit":16}
{"op":"export_journal"}
{"op":"step","ticks":1}
"#;
    let end = r#"{"op":"convoy","lane":0,"action":"hold"}
{"op":"export_journal"}
{"op":"convoy","lane":0,"action":"release"}
{"op":"step","ticks":1}
"#;
    let invalid = r#"{"op":"candidate_route","edit":{"op":"reset"},"from":"bakery","to":"mill","speed":2,"width":0.8,"height":1.8}"#;
    let queries = QUERIES.lines().chain([invalid]);
    let mut clean = prefix.clone();
    let mut probed = prefix;
    for query in queries {
        clean.push_str(observe);
        probed.push_str(query);
        probed.push('\n');
        probed.push_str(observe);
    }
    let expected = journal(&(clean + end), 0);
    probed.push_str(end);
    let actual = journal(&probed, 1);
    let mut control = expected.split_inclusive('\n');
    for (command, reply) in probed.lines().zip(actual.split_inclusive('\n')) {
        if command == invalid {
            assert_eq!(parse(reply)["result"], "error");
        } else if parse(command)["op"] == "candidate_route" {
            assert_eq!(parse(reply)["result"], "candidate_route");
        } else {
            assert!(control.next() == Some(reply), "wire mismatch on {command}");
        }
    }
    assert!(control.next().is_none());
}

#[test]
fn candidate_commands_share_the_three_edit_errors() {
    let mut input = include_str!("../../scenes/diversion.jsonl").to_owned();
    let mut expected = Vec::new();
    for (edit, reason) in [
        (
            json!({"op":"reset"}),
            "candidate edit must be site or remove",
        ),
        (
            json!({"op":"remove","id":"mill"}),
            "candidate edit can only remove a road",
        ),
        (
            json!({"op":"site","id":"new","center":[90,90],"size":[3,3]}),
            "candidate edit requires an existing site to replace",
        ),
    ] {
        let mut route = parse(QUERIES.lines().next().unwrap());
        route["edit"] = edit.clone();
        let impact = json!({"op":"candidate_impact","edit":edit});
        for query in [route, impact] {
            input.push_str(&format!("{query}\n"));
            expected.push(json!({"result":"error","error":reason}));
        }
    }
    let out = run(engine(), &input, false);
    assert_eq!(&out[3..], expected);
}

#[test]
fn candidate_route_reports_bad_endpoints_as_route_errors() {
    for (field, id, reason) in [
        ("from", "missing", "no connected path for missing"),
        ("to", "missing", "no connected path for missing"),
        ("to", "bakery", "choose two different buildings"),
    ] {
        let mut query = parse(QUERIES.lines().next().unwrap());
        query[field] = json!(id);
        let reply = committed(map(), &query.to_string(), "route_error");
        assert_eq!(reply["error"], reason);
    }
}

// Each probe gets a fresh copy of the exact control prefix. Compare bytes
// through the next step, including the newline and any refusal diagnostics.
fn read_only(start: &str, query: &Value, resume: &str, exit: i32) -> Value {
    let follow = format!(
        r#"{{"op":"fingerprint"}}
{{"op":"export_journal"}}
{resume}{{"op":"step","ticks":1}}
"#
    );
    let control = journal(&format!("{start}{follow}"), exit);
    let actual = journal(&format!("{start}{query}\n{follow}"), exit);
    if exit == 1 {
        let mut tail = control.lines().skip(start.lines().count()).map(parse);
        assert_eq!(
            tail.next().unwrap()["error"],
            "fingerprint unsupported without resident traffic or supply"
        );
        assert_eq!(tail.next().unwrap()["stopped"], "recorded trial ended");
        assert_eq!(tail.next().unwrap()["tick"], 1);
    }
    let mut expected = control.split_inclusive('\n');
    let mut replies = actual.split_inclusive('\n');
    for cmd in start.lines() {
        assert!(
            expected.next().unwrap() == replies.next().unwrap(),
            "before {query}: {cmd}"
        );
    }
    let reply = parse(replies.next().unwrap());
    assert_eq!(reply["result"], query["op"]);
    for cmd in follow.lines() {
        assert!(
            expected.next().unwrap() == replies.next().unwrap(),
            "wire mismatch on {cmd} after {query}"
        );
    }
    assert!(expected.next().is_none() && replies.next().is_none());
    reply
}

#[test]
fn candidate_route_preserves_plain_traffic_and_a_held_diversion() {
    let traffic = include_str!("../../scenes/diversion.jsonl");
    let held = format!(
        r#"{traffic}{{"op":"convoy","lane":0,"action":"hold"}}
{{"op":"convoy","lane":0,"action":{{"avoid":"bridge"}}}}
"#
    );
    let release = r#"{"op":"convoy","lane":0,"action":"release"}
"#;
    let query = parse(QUERIES.lines().next().unwrap());
    let impact = json!({"op":"candidate_impact","edit":query["edit"]});
    for (start, resume, route) in [
        (traffic, "", "alternative"),
        (held.as_str(), release, "unchanged"),
    ] {
        let trip = read_only(start, &query, resume, 0);
        assert_eq!(trip["forecast"]["distance"], 35.);
        let row = read_only(start, &impact, resume, 0);
        assert_eq!(row["lanes"][0]["route"], route);
    }
}

#[test]
fn candidate_route_preserves_solo_travel_and_the_frozen_delivery_journal() {
    // Solo travel has no traffic fingerprint; its refusal and the frozen
    // journal of the preceding traffic trial must also be byte-identical.
    let start = format!(
        r#"{}{{"op":"travel","route":{{"between":{{"from":"bakery","to":"mill"}}}},"speed":2,"width":0.8,"height":1.8}}
"#,
        include_str!("../../scenes/diversion.jsonl")
    );
    let query = parse(QUERIES.lines().next().unwrap());
    let trip = read_only(&start, &query, "", 1);
    assert_eq!(trip["forecast"]["distance"], 35.);
}

#[test]
fn candidate_route_preserves_a_delivery_across_two_levels() {
    let map = include_str!("../../scenes/ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    let start = format!(
        "{map}\n{}{}{{\"op\":\"step\",\"ticks\":1600}}\n",
        include_str!("../terrain/layered-roads.jsonl"),
        include_str!("../terrain/stair-delivery.jsonl")
    );
    let query = json!({"op":"candidate_route","edit":{"op":"remove","id":"approach"},
        "from":"north","to":"east","speed":2,"width":0.8,"height":1.8});
    let trip = read_only(&start, &query, "", 0);
    // The span's stairs run from (-7,21) on ground to (-7,5) on ridge.
    assert!(
        trip["via"]
            .as_array()
            .unwrap()
            .windows(2)
            .any(|p| p[0] == json!({"at":[-7.,21.],"level":"ground"})
                && p[1] == json!({"at":[-7.,5.],"level":"ridge"}))
    );
    assert_eq!(trip["forecast"]["status"], "arrived");
    let impact = json!({"op":"candidate_impact","edit":query["edit"]});
    assert_eq!(
        read_only(&start, &impact, "", 0)["lanes"][0]["route"],
        "alternative"
    );
}

#[test]
fn candidate_route_keeps_the_native_road_profile() {
    let line = include_str!("../../scenes/hill-road.jsonl")
        .lines()
        .next()
        .unwrap();
    let mut edit = parse(line)["plan"]["sites"]["east"].take();
    edit["op"] = json!("site");
    edit["id"] = json!("east");
    let query = json!({"op":"candidate_route","edit":edit,
        "from":"west","to":"east","speed":2,"width":0.6,"height":1.8});
    let reply = committed(line, &query.to_string(), "routed");
    assert_eq!(reply["forecast"]["status"], "arrived");
}

#[test]
fn candidate_route_schema_inlines_the_two_live_edits() {
    let schema = json!(strategy_engine::Command::schema());
    let commands = schema["oneOf"].as_array().unwrap();
    let op = |name: &str| {
        commands
            .iter()
            .find(|c| c["properties"]["op"]["const"] == name)
            .unwrap()
    };
    let mut edits = [op("site").clone(), op("remove").clone()];
    for edit in &mut edits {
        edit.as_object_mut().unwrap().remove("description");
    }
    let query = op("candidate_route");
    assert_eq!(query["properties"]["edit"]["oneOf"], json!(edits));
    assert_eq!(
        query["required"],
        json!(["op", "edit", "from", "to", "speed", "width", "height"])
    );
}

#[test]
fn candidate_route_admits_only_site_replacement_and_road_removal() {
    let base = parse(QUERIES.lines().next().unwrap());
    for edit in [
        json!({"op":"reset"}),
        json!({"op":"road","id":"r","points":[[0,0],[1,1]]}),
        json!({"op":"site","id":"mill","center":[14,0]}),
        json!({"op":"remove","id":"bridge","extra":0}),
        base.clone(),
    ] {
        let mut query = base.clone();
        query["edit"] = edit;
        assert!(
            serde_json::from_value::<strategy_engine::Command>(query.clone()).is_err(),
            "{query}"
        );
    }
    let mut input = format!("{}\n", map());
    for (field, value) in [
        ("speed", json!(0)),
        ("width", json!(3)),
        ("height", json!(0)),
        ("edit", json!({"op":"remove","id":"mill"})),
        (
            "edit",
            json!({"op":"site","id":"new","center":[90,90],"size":[3,3]}),
        ),
    ] {
        let mut query = base.clone();
        query[field] = value;
        input.push_str(&format!("{query}\n"));
    }
    for reply in run(engine(), &input, false).iter().skip(1) {
        assert_eq!(reply["result"], "error", "{reply}");
    }
}
