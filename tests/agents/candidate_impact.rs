use super::{candidate_route::journal, engine, run};
use serde_json::{Value, json};

const DIVERSION: &str = include_str!("../../scenes/diversion.jsonl");
const TRACE: &str = include_str!("../traces/candidate-impact.jsonl");
const CLOSE: &str = r#"{"op":"candidate_impact","edit":{"op":"remove","id":"bridge"}}"#;

fn parse(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

fn group(ids: &[usize]) -> Value {
    json!({"count":ids.len(),"ids":ids})
}

#[test]
fn at_the_fork_is_not_past_it_and_a_lane_can_straddle_it() {
    // -11.5 to -4 is 7.5 m × 30 ticks/m = 225 ticks. The two 6 m
    // sides add 12 m. Departures at 0/30/60/90 put two on each side at 270.
    let out = run(engine(), &format!("{DIVERSION}{TRACE}"), true);
    for (tick, past, index) in [(225, 0, 4), (226, 1, 6), (270, 2, 8)] {
        let ids = [0, 1, 2, 3];
        let row = json!({"lane":0,"affected":true,"route":"alternative","extra_m":12.,
            "fork_m":7.5,"carried":4,"queued_units":0,
            "before_or_at":group(&ids[past..]),"past":group(&ids[..past])});
        assert_eq!(
            out[index],
            json!({"result":"candidate_impact","status":"evaluated","tick":tick,"lanes":[row]})
        );
    }
    for (id, x) in [-2.5, -3.5, -4.5, -5.5].into_iter().enumerate() {
        assert_eq!(out[7]["agents"][id]["position"][0], x);
    }
}

fn shuttle() -> (&'static str, Value) {
    let mut scene = DIVERSION.lines();
    let map = scene.next().unwrap();
    let mut traffic = parse(scene.next().unwrap());
    traffic["flows"][0]["trips"] = json!(2);
    (map, traffic)
}

#[test]
fn only_this_legs_cargo_counts_and_held_time_is_not_distance() {
    let (map, traffic) = shuttle();
    let input = format!(
        r#"{map}
{traffic}
{{"op":"step","ticks":30}}
{{"op":"convoy","lane":0,"action":"hold"}}
{{"op":"step","ticks":360}}
{CLOSE}
"#
    );
    let out = run(engine(), &input, true);
    // Two out now, two waiting for this trip, four more for the next trip.
    assert_eq!(out[4]["lanes"][0]["manifest"]["at_source"], 6);
    let lane = &out[5]["lanes"][0];
    assert_eq!(lane["carried"], 2);
    assert_eq!(lane["queued_units"], 2);
    assert_eq!(lane["before_or_at"], group(&[0, 1]));
    assert_eq!(lane["past"], group(&[]));
}

#[test]
fn queued_returners_and_walkers_without_cargo_have_no_queued_units() {
    let (map, mut traffic) = shuttle();
    // The last carrier arrives at 690 + 90, works for 60 ticks and turns
    // on the next tick. Observe both legs 30 ticks after departure.
    for (cargo, ticks, phase) in [
        (json!("crate"), 841 + 30, "returning"),
        (Value::Null, 30, "travelling"),
    ] {
        traffic["flows"][0]["cargo"] = cargo;
        let step = json!({"op":"step","ticks":ticks});
        let out = run(
            engine(),
            &format!("{map}\n{traffic}\n{step}\n{CLOSE}\n"),
            true,
        );
        let agents = &out[2]["agents"];
        assert_eq!(agents[0]["task"]["phase"], phase);
        for id in [2, 3] {
            assert_eq!(agents[id]["state"], "queued", "{phase} resident {id}");
        }
        let row = &out[3]["lanes"][0];
        assert_eq!(row["queued_units"], 0, "{phase}");
        assert_eq!(row["carried"], 0, "{phase}");
        assert_eq!(row["before_or_at"], group(&[0, 1]), "{phase}");
        assert_eq!(row["past"], group(&[]), "{phase}");
    }
}

#[test]
fn moving_the_origin_door_has_no_shared_approach() {
    // Moving the bakery 2 m west changes the very first point. There is
    // no common path on which a walker could have passed a fork.
    let query = r#"{"op":"candidate_impact","edit":{"op":"site","id":"bakery","center":[-16,0],"size":[6,6],"door":"east","door_angle":90,"landmark":"twin_stacks"}}"#;
    let out = run(engine(), &format!("{DIVERSION}{query}\n"), true);
    assert_eq!(
        out[3]["lanes"],
        json!([{"lane":0,"affected":true,"route":"alternative","extra_m":2.,
            "carried":4,"queued_units":0,"on_road":group(&[0,1,2,3])}])
    );
}

#[test]
fn no_fork_lists_on_road_ids_but_unchanged_lists_none() {
    let mut input = DIVERSION.to_owned();
    for line in include_str!("../traces/candidate-route.jsonl")
        .lines()
        .skip(1)
        .take(3)
    {
        let query = json!({"op":"candidate_impact","edit":parse(line)["edit"]});
        input.push_str(&format!("{query}\n"));
    }
    input.push_str(r#"{"op":"candidate_impact","edit":{"op":"remove","id":"ridge"}}"#);
    let out = run(engine(), &input, true);
    // A straight extension, a closed door and an opted-out mill don't
    // create a choice of two paths anywhere on the common approach.
    for (i, route) in [(3, "alternative"), (4, "blocked"), (5, "no_connection")] {
        let row = &out[i]["lanes"][0];
        assert_eq!(row["route"], route);
        assert_eq!(row["on_road"], group(&[0, 1, 2, 3]));
        assert!(row.get("fork_m").is_none());
    }
    assert_eq!(out[3]["lanes"][0]["extra_m"], 2.);
    assert_eq!(out[4]["lanes"][0]["hit"]["part"], "door");
    assert_eq!(out[5]["lanes"][0]["error"], "mill disconnected from roads");
    assert_eq!(
        out[6]["lanes"],
        json!([{"lane":0,"affected":false,"route":"unchanged","carried":4,"queued_units":0}])
    );
}

fn two_lanes() -> (&'static str, Value) {
    let mut lines = DIVERSION.lines();
    let map = lines.next().unwrap();
    let mut traffic = parse(lines.next().unwrap());
    let flow = traffic["flows"][0].clone();
    traffic["flows"] = json!([flow, flow]);
    (map, traffic)
}

#[test]
fn an_existing_detour_and_a_direct_lane_keep_separate_routes() {
    let (map, traffic) = two_lanes();
    let input = format!(
        r#"{map}
{traffic}
{{"op":"step","ticks":160}}
{{"op":"convoy","lane":0,"action":"hold"}}
{{"op":"convoy","lane":0,"action":{{"avoid":"bridge"}}}}
{{"op":"candidate_impact","edit":{{"op":"site","id":"mill","center":[14,0],"size":[6,6],"door":"west","door_angle":90,"landmark":"sails"}}}}
{CLOSE}
"#
    );
    let out = run(engine(), &input, true);
    // Replacing an identical mill must neither cancel lane 0's avoidance
    // nor leak that filter into lane 1's graph.
    assert_eq!(out[5]["lanes"][0]["route"], "unchanged");
    assert_eq!(out[5]["lanes"][1]["route"], "unchanged");
    assert_eq!(out[6]["lanes"][0]["route"], "unchanged");
    assert_eq!(out[6]["lanes"][1]["before_or_at"], group(&[4, 5, 6, 7]));
}

#[test]
fn interleaved_diversions_keep_lane_and_split_cohort_order() {
    let (map, mut traffic) = two_lanes();
    let flows = traffic["flows"].as_array_mut().unwrap();
    flows[0]["count"] = json!(1);
    flows.extend_from_within(..);
    let mut input = format!("{map}\n{traffic}\n");
    for lane in [0, 2] {
        for action in [json!("hold"), json!({"avoid":"bridge"}), json!("release")] {
            let order = json!({"op":"convoy","lane":lane,"action":action});
            input.push_str(&format!("{order}\n"));
        }
    }
    let preview = r#"{"op":"candidate_impact","edit":{"op":"remove","id":"ridge"}}"#;
    let input = format!(
        r#"{input}{{"op":"step","ticks":300}}
{preview}
{{"op":"road_closure","id":"bridge","action":"close"}}
{preview}
"#
    );
    let replies = run(engine(), &input, true);
    let [before, close, after] = replies.last_chunk::<3>().unwrap();

    let cut = |lane: usize, ids: &[usize]| {
        json!({"lane":lane,"affected":true,"route":"no_connection",
            "error":"no road connection from bakery to mill","on_road":group(ids),
            "carried":ids.len(),"queued_units":0})
    };
    let direct = |lane: usize| {
        json!({"lane":lane,"affected":false,"route":"unchanged",
            "carried":4,"queued_units":0})
    };
    // Removing the ridge affects only the two diverted lanes until the bridge closes.
    assert_eq!(
        before["lanes"],
        json!([cut(0, &[0]), direct(1), cut(2, &[5]), direct(3)])
    );
    // Lane 1 reports its new route first, then the carrier already past the fork.
    assert_eq!(close["closed"], true);
    assert_eq!(
        after["lanes"],
        json!([
            cut(0, &[0]),
            cut(1, &[2, 3, 4]),
            cut(1, &[1]),
            cut(2, &[5]),
            cut(3, &[6, 7, 8, 9])
        ])
    );
}

#[test]
fn returning_crew_keeps_its_ids_after_a_finished_lane() {
    let (map, mut traffic) = two_lanes();
    traffic["flows"][1]["trips"] = json!(2);
    let input = format!(
        r#"{map}
{traffic}
{{"op":"step","ticks":1050}}
{CLOSE}
"#
    );
    let out = run(engine(), &input, true);
    assert_eq!(out[2]["agents"][4]["task"]["phase"], "returning");
    // On the return leg the shared 7.5 m starts at the mill, not the bakery.
    assert_eq!(
        out[3]["lanes"],
        json!([{"lane":1,"affected":true,"route":"alternative",
        "extra_m":12.,"fork_m":7.5,"carried":0,"queued_units":0,
        "before_or_at":group(&[4,5,6,7]),"past":group(&[])}])
    );
}

#[test]
fn listed_ids_stop_at_256_but_counts_do_not() {
    let mut map = parse(DIVERSION.lines().next().unwrap());
    // Give the last walker time to leave before the first reaches the fork.
    map["plan"]["sites"]["bakery"]["center"] = json!([-254, 0]);
    map["plan"]["roads"]["approach"][0] = json!([-249, 0]);
    let input = format!(
        r#"{map}
{{"op":"traffic","flows":[{{"from":"bakery","to":"mill","count":257,"interval_ticks":24}}]}}
{{"op":"step_census","ticks":3600}}
{{"op":"step_census","ticks":2544}}
{CLOSE}
"#
    );
    let out = run(engine(), &input, true);
    assert_eq!(out[3]["on_road"], 257);
    let row = &out[4]["lanes"][0];
    assert_eq!(row["before_or_at"]["count"], 257);
    assert_eq!(
        row["before_or_at"]["ids"],
        json!((0..256).collect::<Vec<_>>())
    );
    assert_eq!(row["carried"], 0);
}

#[test]
fn impact_preserves_the_delivery_and_journal_after_valid_and_invalid_edits() {
    let map = DIVERSION.lines().next().unwrap();
    let supply = include_str!("../traces/close-bridge.jsonl")
        .lines()
        .next()
        .unwrap();
    let start = format!(
        r#"{map}
{supply}
{{"op":"step","ticks":270}}
{{"op":"convoy","lane":0,"action":"hold"}}
"#
    );
    let observe = r#"{"op":"fingerprint"}
{"op":"custody_trace","limit":16}
{"op":"export_journal"}
{"op":"convoy","lane":0,"action":"release"}
{"op":"step","ticks":1}
"#;
    let control = journal(&format!("{start}{observe}"), 0);
    let invalid = r#"{"op":"candidate_impact","edit":{"op":"remove","id":"missing"}}"#;
    for (query, status) in [(CLOSE, "evaluated"), (invalid, "invalid_edit")] {
        let actual = journal(&format!("{start}{query}\n{observe}"), 0);
        let mut lines = actual.split_inclusive('\n').skip(start.lines().count());
        let reply = parse(lines.next().unwrap());
        assert_eq!(reply["status"], status);
        if query == CLOSE {
            assert_eq!(reply["lanes"][0]["past"], group(&[0, 1]));
        } else {
            assert_eq!(reply["error"], "unknown id");
        }
        let mut expected = control.split_inclusive('\n').skip(start.lines().count());
        for cmd in observe.lines() {
            assert!(
                lines.next().unwrap() == expected.next().unwrap(),
                "wire mismatch on {cmd} after {query}"
            );
        }
        assert!(lines.next().is_none() && expected.next().is_none());
    }
}
