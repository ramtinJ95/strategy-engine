use super::{engine, run};
use serde_json::{Value, json};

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
    if status == "routed" {
        assert_eq!(applied["result"], "applied");
        assert_eq!(candidate["via"], route["via"]);
        let mut expected = forecast.clone();
        expected.as_object_mut().unwrap().remove("result");
        assert_eq!(candidate["forecast"], expected);
    }
    candidate
}

#[test]
fn candidate_route_matches_committed_trips_and_refusals() {
    let [bridge, moved, shut, disconnected, invalid]: [&str; 5] =
        QUERIES.lines().collect::<Vec<_>>().try_into().unwrap();
    committed(map(), invalid, "invalid_edit");
    committed(map(), disconnected, "route_error");

    for (query, distance, ticks) in [(bridge, 35., 1050), (moved, 25., 750)] {
        let reply = committed(map(), query, "routed");
        assert_eq!(reply["forecast"]["status"], "arrived");
        assert_eq!(reply["forecast"]["distance"], distance);
        assert_eq!(reply["forecast"]["tick"], ticks);
    }
    let shut = committed(map(), shut, "routed");
    assert_eq!(shut["forecast"]["status"], "blocked");
    assert_eq!(shut["forecast"]["hit"]["part"], "door");
}

#[test]
fn candidate_route_works_across_two_levels() {
    let layout = include_str!("../../scenes/ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    let start = format!(
        "{layout}\n{}{}{{\"op\":\"step\",\"ticks\":1600}}\n",
        include_str!("../terrain/layered-roads.jsonl"),
        include_str!("../terrain/stair-delivery.jsonl")
    );
    let query = json!({"op":"candidate_route","edit":{"op":"remove","id":"approach"},
        "from":"north","to":"east","speed":2,"width":0.8,"height":1.8});
    let out = run(engine(), &format!("{start}{query}\n"), true);
    let trip = out.last().unwrap();
    assert_eq!(trip["status"], "routed");
    assert_eq!(trip["forecast"]["status"], "arrived");
}
