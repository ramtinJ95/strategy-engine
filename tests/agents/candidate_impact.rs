use super::{engine, run};
use serde_json::{Value, json};

const DIVERSION: &str = include_str!("../../scenes/diversion.jsonl");
const TRACE: &str = include_str!("../traces/candidate-impact.jsonl");

fn parse(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

fn group(ids: &[usize]) -> Value {
    json!({"count":ids.len(),"ids":ids})
}

#[test]
fn at_the_fork_is_not_past_it_and_a_lane_can_straddle_it() {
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
}

#[test]
fn interleaved_diversions_keep_lane_and_split_cohort_order() {
    let mut lines = DIVERSION.lines();
    let map = lines.next().unwrap();
    let mut traffic = parse(lines.next().unwrap());
    let flow = traffic["flows"][0].clone();
    traffic["flows"] = json!([flow.clone(), flow]);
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

    assert_eq!(before["lanes"].as_array().unwrap().len(), 4);
    assert_eq!(close["closed"], true);
    assert_eq!(after["lanes"].as_array().unwrap().len(), 5);
    assert_eq!(after["lanes"][1]["on_road"], group(&[2, 3, 4]));
    assert_eq!(after["lanes"][2]["on_road"], group(&[1]));
}
