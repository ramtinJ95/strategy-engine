//! Current resident protocol boundary, not a policy for carrying stock across edits.
use super::{engine, run, transcript};
use serde_json::{Value, json};

#[path = "closure/live.rs"]
mod live;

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

    // Resubmitting the very same mill still ends the trial.
    let (_, trip) = after_edit(map(), &mill(14));
    forecast(&trip, 23., 690);
}

#[test]
fn occupied_destination_move_waits_for_the_last_crew_member_at_home() {
    // 23 m × 60 Hz / (2 m/s) = 690 ticks. Four releases 30 ticks apart:
    // outbound tail 780, turn on 781, home tail 781 + 90 + 690 = 1,561.
    // At 700 only the leader (690, then 720) has credited a unit.
    let input = |tick| delivery().replace("\"ticks\":160", &format!("\"ticks\":{tick}"));
    let edit = mill(16);
    for tick in [160, 700, 780, 781, 1000, 1560] {
        refused(
            &input(tick),
            &edit,
            "cannot move destination mill until crews are home",
            READ,
        );
    }
    let out = run(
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
    assert_eq!(out[2]["tick"], 1561);
    assert_eq!(out[2]["lanes"][0]["arrived"], 4);
    assert_eq!(out[4], json!({"result":"applied"}));
    // +2 m after the move.
    forecast(&out[5], 25., 750);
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

const CLOSE: &str = r#"{"op":"road_closure","id":"bridge","action":"close"}"#;
const OPEN: &str = r#"{"op":"road_closure","id":"bridge","action":"open"}"#;
const CLEAR: &str = r#"{"op":"clear_motion"}"#;
const READ: &str = r#"{"op":"inspect"}
{"op":"step","ticks":0}
{"op":"fingerprint"}
{"op":"custody_trace","limit":16}
{"op":"step","ticks":1}
{"op":"fingerprint"}
"#;

#[test]
fn road_closure_delivery_uses_the_bypass_both_ways_then_reopens() {
    let trace = include_str!("../traces/road-closure.jsonl");
    let out = run(engine(), &format!("{}\n{trace}", map()), true);
    // Door centres at ±11.5 m: 23 m direct, plus two 6 m sides on
    // the ridge. At 2 m/s and 60 Hz: 23×30 = 690, 35×30 = 1,050.
    forecast(&out[1], 23., 690);
    for (i, closed) in [(2, true), (13, false)] {
        assert_eq!(
            out[i],
            json!({"result":"road_closure","id":"bridge","closed":closed,
            "rerouted":[],"past_fork":[],"stranded":[]})
        );
    }
    crosses(&out[3], [-4., -6.], [4., -6.]);
    forecast(&out[4], 35., 1050);
    // One tick to turn after credit. Both halfway points must be on
    // the ridge, even though no second routing command was sent.
    for (i, tick, returning) in [(6, 525, false), (9, 1576, true)] {
        assert_eq!(out[i]["tick"], tick);
        let lane = &out[i]["lanes"][0];
        forecast(&lane["forecast"], 35., 1050);
        assert_eq!(lane["returning"], returning);
        let position = &out[i]["agents"][0]["position"];
        assert_eq!(position[0], 0.);
        assert_eq!(position[2], -6.);
    }
    assert_eq!(out[7]["supply"]["requests"][0]["delivered"], 1);
    assert_eq!(out[11]["tick"], 2102);
    assert_eq!(out[11]["status"], "complete");
    assert_eq!(out[11]["supply"]["stock"][1]["units"], 1);
    assert_eq!(out[14], out[1]);
}

#[test]
fn road_closure_covers_both_lanes_solo_travel_candidates_and_avoid() {
    let first = json!({"from":"bakery","to":"mill","count":1,"interval_ticks":30});
    let other = json!({"from":"mill","to":"bakery","count":1,"interval_ticks":30});
    let traffic = json!({"op":"traffic","flows":[first,other]});
    let trip = include_str!("../traces/road-closure.jsonl")
        .lines()
        .next()
        .unwrap();
    let travel = trip.replace("forecast", "travel");
    let remove = json!({"op":"remove","id":"ridge"});
    let candidate = json!({"op":"candidate_route","from":"bakery","to":"mill","edit":remove,"speed":2,"width":0.8,"height":1.8});
    let impact = json!({"op":"candidate_impact","edit":remove});
    let protected = json!({"op":"candidate_impact","edit":{"op":"remove","id":"bridge"}});
    let start = format!(
        "{}\n{CLOSE}\n{travel}\n{{\"op\":\"step\",\"ticks\":525}}\n",
        map()
    );
    let out = run(
        engine(),
        &format!("{start}{traffic}\n{candidate}\n{impact}\n{protected}\n"),
        true,
    );
    assert_eq!(out[3]["position"][2], -6.);
    assert_eq!(out[4]["lanes"].as_array().unwrap().len(), 2);
    for lane in out[4]["lanes"].as_array().unwrap() {
        forecast(&lane["forecast"], 35., 1050);
    }
    assert_eq!(out[5]["status"], "route_error");
    assert_eq!(out[5]["error"], "no road connection from bakery to mill");
    for i in [0, 1] {
        assert_eq!(out[6]["lanes"][i]["route"], "no_connection");
    }
    assert_eq!(out[7]["status"], "invalid_edit");
    assert_eq!(
        out[7]["error"],
        "reopen road bridge before replacing or removing it"
    );
    let avoid = AVOID.replace("bridge", "ridge");
    refused(
        &format!("{start}{traffic}\n{HOLD}\n"),
        &avoid,
        "no road connection from bakery to mill",
        &format!("{RELEASE}\n{{\"op\":\"step\",\"ticks\":525}}\n"),
    );
}

#[test]
fn road_closure_refuses_solo_changes_and_closed_id_edits_atomically() {
    let delivery = delivery();
    let closed = delivery.replacen('\n', &format!("\n{CLOSE}\n"), 1);
    refused(&closed, CLOSE, "road bridge is already closed", READ);
    refused(&delivery, OPEN, "road bridge is not closed", READ);
    for cmd in [
        REMOVE,
        r#"{"op":"road","id":"bridge","points":[[-4,2],[4,2]]}"#,
        r#"{"op":"native_road","id":"bridge","points":[[-4,2],[4,2]],"native_width":1}"#,
    ] {
        refused(
            &closed,
            cmd,
            "reopen road bridge before replacing or removing it",
            READ,
        );
    }
    let trip = include_str!("../traces/road-closure.jsonl")
        .lines()
        .next()
        .unwrap()
        .replace("forecast", "travel");
    // Even malformed and absent road IDs lose to the trial guard.
    for id in ["bridge", "bad id", "missing"] {
        refused(
            &format!("{}\n{trip}\n", map()),
            &CLOSE.replace("bridge", id),
            "cannot change road closure while a trial is present",
            "{\"op\":\"inspect\"}\n{\"op\":\"step\",\"ticks\":1}\n",
        );
    }
}

#[test]
fn road_closure_keeps_the_first_avenues_access_paths_and_points() {
    let roads = include_str!("../../scenes/avenues.jsonl")
        .lines()
        .take(6)
        .collect::<Vec<_>>()
        .join("\n");
    let route = r#"{"op":"route","from":"west1","to":"east1"}"#;
    let close = CLOSE.replace("bridge", "avenue1");
    let open = OPEN.replace("bridge", "avenue1");
    let input = format!(
        r#"{roads}
{{"op":"inspect"}}
{close}
{{"op":"inspect"}}
{route}
{{"op":"route","from":"west2","to":"east2"}}
{open}
{{"op":"inspect"}}
{route}
"#
    );
    let out = run(engine(), &input, false);
    let mut before = out[6].clone();
    assert_eq!(before, out[12]);
    before["closed_road"] = json!("avenue1");
    assert_eq!(out[8], before);
    assert_eq!(out[9]["error"], "no road connection from west1 to east1");
    crosses(&out[10], [-75., -198.25], [75., -198.25]);
    crosses(&out[13], [-75., -204.75], [75., -204.75]);
}

#[test]
fn road_closure_only_extends_lanes_and_reopening_restores_all_nine_sections() {
    // Close the UNUSED ridge, so the routes themselves cannot reveal
    // a missing fingerprint suffix. Recreate the same trial at tick 160.
    let scene = include_str!("../../scenes/diversion.jsonl");
    let (layout, trial) = scene.split_once('\n').unwrap();
    let close = CLOSE.replace("bridge", "ridge");
    let open = OPEN.replace("bridge", "ridge");
    let fp = r#"{"op":"fingerprint"}"#;
    let play = format!("{trial}{fp}\n{CLEAR}\n");
    let out = transcript(&format!("{layout}\n{play}{close}\n{play}{open}\n{play}"), 0);
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines[1..3], lines[6..8]);
    assert_eq!(lines[1..5], lines[11..15]);
    let parse = |i: usize| serde_json::from_str::<Value>(lines[i]).unwrap();
    let (a, b) = (parse(3), parse(8));
    let sections = a["sections"].as_object().unwrap();
    assert_eq!(sections.len(), 9);
    for (name, value) in sections {
        assert_eq!(value != &b["sections"][name], name == "lanes", "{name}");
    }
    assert_ne!(a["combined"], b["combined"]);
}

#[test]
fn road_closure_generate_starts_without_a_policy_or_fingerprint_suffix() {
    let shifts = include_str!("../../scenes/shift.jsonl").trim_end();
    let play = format!("{shifts}\n{{\"op\":\"inspect\"}}\n{{\"op\":\"fingerprint\"}}\n");
    let clean = run(engine(), &play, true);
    let out = run(engine(), &format!("{}\n{CLOSE}\n{play}", map()), true);
    assert_eq!(out[1]["closed"], true);
    assert!(out[4].get("closed_road").is_none());
    assert_eq!(out[5]["result"], "fingerprint");
    assert_eq!(out[5], clean[3]);
}

#[test]
fn road_closure_protocol_reset_opens_the_road() {
    let out = run(
        engine(),
        &format!(
            "{}\n{CLOSE}\n{{\"op\":\"reset\"}}\n{{\"op\":\"inspect\"}}\n",
            map()
        ),
        true,
    );
    assert_eq!(out[1]["closed"], true);
    assert_eq!(out[3]["result"], "snapshot");
    assert!(out[3].get("closed_road").is_none());
}

#[test]
fn road_closure_fingerprint_distinguishes_unused_road_ids() {
    // All walkers use avenue1. Only the closed ID distinguishes the two trials.
    let layout = include_str!("../../scenes/avenues.jsonl")
        .lines()
        .take(9)
        .collect::<Vec<_>>()
        .join("\n");
    let play = |road| {
        let close = CLOSE.replace("bridge", road);
        let flow = r#"{"op":"traffic","flows":[{"from":"west1","to":"east1","count":1,"interval_ticks":24}]}"#;
        run(
            engine(),
            &format!("{layout}\n{close}\n{flow}\n{{\"op\":\"fingerprint\"}}\n"),
            true,
        )
    };
    let a = play("avenue2");
    let b = play("avenue3");
    assert_eq!(a[10], b[10]);
    assert_ne!(a[11]["sections"]["lanes"], b[11]["sections"]["lanes"]);
}

#[test]
fn road_closure_is_not_a_recordable_order_or_initializer_setting() {
    let start = delivery();
    let follow = format!("{{\"op\":\"export_journal\"}}\n{READ}{{\"op\":\"export_journal\"}}\n");
    let control = super::candidate_route::journal(&format!("{start}{follow}"), 0);
    let closed = start.replacen('\n', &format!("\n{CLOSE}\n"), 1);
    let input = format!("{closed}{OPEN}\n{follow}");
    let out = super::candidate_route::journal(&input, 1);
    let mut lines: Vec<_> = out.split_inclusive('\n').collect();
    for i in [start.lines().count() + 1, 1] {
        let reply: Value = serde_json::from_str(lines.remove(i)).unwrap();
        assert_eq!(
            reply,
            json!({"result":"error","error":"road_closure unsupported in recorded sessions"})
        );
    }
    assert!(lines.concat() == control, "journal or continuation changed");
}

#[test]
fn road_closure_schema_and_session_lifetime() {
    use strategy_engine::{Command, Session};

    let schema = json!(Command::schema());
    let defs = &schema["$defs"];
    assert_eq!(defs["ClosureAction"]["enum"], json!(["close", "open"]));
    let reply = &defs["RoadClosure"];
    assert_eq!(
        reply["allOf"][0]["properties"]["result"]["const"],
        "road_closure"
    );
    for key in ["rerouted", "past_fork", "stranded"] {
        assert_eq!(reply["properties"][key]["type"], "array");
        assert!(
            reply["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k == key)
        );
    }

    let mut s = Session::default();
    let load = || serde_json::from_value(map()).unwrap();
    s.execute(load()).unwrap();
    let plan = serde_json::to_string(&s.world).unwrap();
    s.execute(serde_json::from_str(CLOSE).unwrap()).unwrap();
    assert_eq!(serde_json::to_string(&s.world).unwrap(), plan);
    let inspect =
        |s: &mut Session| serde_json::to_value(s.execute(Command::Inspect {}).unwrap()).unwrap();
    let closed = inspect(&mut s);
    for (cmd, reason) in [
        (CLOSE.to_string(), "road bridge is already closed"),
        (
            CLOSE.replace("bridge", "ridge"),
            "road bridge is already closed",
        ),
        (OPEN.replace("bridge", "ridge"), "road ridge is not closed"),
        (OPEN.replace("bridge", "mill"), "unknown authored road mill"),
        (
            CLOSE.replace("bridge", "missing"),
            "unknown authored road missing",
        ),
    ] {
        assert_eq!(
            s.execute(serde_json::from_str(&cmd).unwrap()).unwrap_err(),
            reason
        );
        assert_eq!(inspect(&mut s), closed);
    }
    let mut bad = map();
    bad["plan"]["roads"]["bridge"] = json!([[0, 0], [0, 0]]);
    assert!(s.execute(serde_json::from_value(bad).unwrap()).is_err());
    assert_eq!(inspect(&mut s), closed);
    s.execute(load()).unwrap();
    assert!(inspect(&mut s).get("closed_road").is_none());
    assert_eq!(
        s.execute(serde_json::from_str(OPEN).unwrap()).unwrap_err(),
        "road bridge is not closed"
    );
}

#[cfg(feature = "viewer")]
#[test]
#[ignore = "offscreen comparison and replay fingerprint"]
fn road_closure_viewer_pins_the_detour_and_reads_the_session_fingerprint() {
    let dir = crate::common::TempDir::new("road-closure");
    let file = dir.0.join("scene.jsonl");
    let drive = |scene: &str, action: &str| {
        std::fs::write(&file, scene).unwrap();
        let child = super::drive::viewer_command(&[file.to_str().unwrap()])
            .spawn()
            .unwrap();
        run(child, action, true).pop().unwrap()
    };
    let start = format!("{}\n{CLOSE}\n", map());
    let trace = include_str!("../traces/road-closure.jsonl");
    let trip = trace.lines().next().unwrap().replace("forecast", "travel");
    let pinned = drive(&format!("{start}{trip}"), r#"{"op":"key","key":"T"}"#);
    forecast(&pinned["comparison"]["baseline"], 35., 1050);
    let supply = trace.lines().nth(4).unwrap();
    let scene = format!("{start}{supply}\n");
    let replay = drive(&scene, r#"{"op":"replay_state"}"#);
    let expected = run(
        engine(),
        &format!("{scene}{{\"op\":\"fingerprint\"}}\n"),
        true,
    )
    .pop()
    .unwrap();
    assert_eq!(
        replay["replay_state"]["fingerprint"]["sections"],
        expected["sections"]
    );
}
