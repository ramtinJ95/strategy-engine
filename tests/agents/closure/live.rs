use super::*;

const LIVE: &str = include_str!("../../traces/live-closure.jsonl");

fn supply() -> Value {
    serde_json::from_str(LIVE.lines().next().unwrap()).unwrap()
}

fn step(ticks: u32) -> Value {
    json!({"op":"step","ticks":ticks})
}

fn group(returning: bool, ids: &[usize]) -> Value {
    if ids.is_empty() {
        json!([])
    } else {
        json!([{"lane":0,"returning":returning,"ids":ids}])
    }
}

fn split(reply: &Value, closed: bool, returning: bool, rerouted: &[usize], past: &[usize]) {
    assert_eq!(
        *reply,
        json!({"result":"road_closure","id":"bridge","closed":closed,
        "rerouted":group(returning,rerouted),"past_fork":group(returning,past),"stranded":[]})
    );
}

#[test]
fn split_preserves_tickets_and_measures_both_routes_through_return() {
    let out = run(engine(), &format!("{}\n{LIVE}", map()), true);
    split(&out[5], true, false, &[2, 3], &[0, 1]);
    for (i, z) in [0., 0., -6., -6.].iter().enumerate() {
        assert_eq!(out[7]["agents"][i]["position"][2], *z);
    }
    assert_eq!(out[11]["supply"]["requests"][0]["delivered"], 4);
    assert_eq!(out[13]["status"], "complete");
    assert_eq!(out[14]["lanes_um"], json!([[116_000_000, 140_000_000]]));
    assert_eq!(out[15]["active"], json!([]));
    split(&out[16], false, false, &[], &[]);
}

#[test]
fn reopen_during_a_split_keeps_the_two_committed_paths() {
    let out = run(
        engine(),
        &format!(
            "{}\n{}\n{{\"op\":\"track_distance\"}}\n{}\n{CLOSE}\n{}\n{OPEN}\n{}\n{{\"op\":\"surface_distance\"}}\n",
            map(),
            supply(),
            step(270),
            step(20),
            step(2000)
        ),
        true,
    );
    split(&out[6], false, false, &[3], &[2]);
    assert_eq!(out[7]["status"], "complete");
    assert_eq!(out[8]["lanes_um"], json!([[104_000_000, 92_000_000]]));
}

#[test]
fn missing_route_refuses_closure_without_stranding_cargo() {
    let mut cut = map();
    cut["plan"]["roads"]
        .as_object_mut()
        .unwrap()
        .remove("ridge");
    let out = run(
        engine(),
        &format!("{cut}\n{}\n{}\n{CLOSE}\n", supply(), step(160)),
        true,
    );
    let reply = out.last().unwrap();
    assert_eq!(reply["closed"], false);
    assert!(!reply["stranded"].as_array().unwrap().is_empty());
}
