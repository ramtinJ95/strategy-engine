//! A resident reference for the readiness gate, not a streamed map or a play save.
use super::{ENGINE, common::TempDir, run, transcript_from};
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Stdio},
};
use strategy_engine::Session;

const PLAN: &str = include_str!("../../scenes/readiness.jsonl");
const TRACE: &str = include_str!("../dispatch/readiness.jsonl");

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

fn generated(workers: u32) -> [Value; 3] {
    let west = include_str!("../../scenes/forest.jsonl").trim();
    let east = json!({"op":"generate","recipe":{"landscape":"town","seed":18,
        "homes":4,"trees":0,"rocks":0}});
    let mut river = parse(include_str!("../../scenes/long-river.jsonl"));
    river["recipe"]["side"] = json!(384);
    river["recipe"]["forest"] = json!(true);
    let child = process(workers).spawn().unwrap();
    let replies = run(child, &format!("{west}\n{east}\n{river}\n"), true);
    replies.try_into().unwrap()
}

fn compose([west, east, river]: &[Value; 3]) -> Value {
    let mut map = json!({"op":"map","plan":{
        "environment":{"minute":1020},
        "relief":river["plan"]["relief"],"hydrology":river["plan"]["hydrology"],
        "sites":{"lodge":{"center":[364,-2150],"size":[5,5],"door":"east","door_angle":90}},
        "roads":{"approach":[[370,-2150],[370,40],[359,40]],
                 "cross":{"level":"ground","points":[[370,40],[401,40]]}},
        "spans":{"ridge":{"center":[380,40],"size":[16,12],"height":5,
                 "clear_height":3.25,"opening_width":5,"orientation":"north_south"}}
    }});
    let plan = &mut map["plan"];
    // Both first markets meet z=40. Keep the buildings outside the relief bands.
    for (town, prefix, dx, dz) in [(west, "", 280., 90.25), (east, "e-", 480., 91.25)] {
        let shift = |p: &Value| json!([p[0].as_f64().unwrap()+dx,p[1].as_f64().unwrap()+dz]);
        for (id, site) in town["plan"]["sites"].as_object().unwrap() {
            let verge = id.strip_prefix("tree").is_some_and(|n| n.parse::<u32>().unwrap() <= 60);
            if site.get("prop").is_none() || verge {
                let mut moved = site.clone();
                moved["center"] = shift(&site["center"]);
                plan["sites"][format!("{prefix}{id}")] = moved;
            }
        }
        for (id, road) in town["plan"]["roads"].as_object().unwrap() {
            plan["roads"][format!("{prefix}{id}")] =
                Value::Array(road.as_array().unwrap().iter().map(shift).collect());
        }
    }
    let trees = west["plan"]["sites"].as_object().unwrap();
    for i in 1..=80 {
        plan["sites"][format!("r-tree{i}")] = river["plan"]["sites"][format!("tree{i}")].clone();
    }
    // Cycle the entire west stand in ID order, not numeric tree order.
    let crowns = trees.values().filter(|s| s["high_crown"] == true);
    for (i, tree) in (0..388).zip(crowns.cycle()) {
        let mut tree = tree.clone();
        let side = if i % 2 == 0 { 1 } else { -1 };
        tree["center"] = json!([370+side*(5+i%3), -2140+i/2*11+i%2*4]);
        plan["sites"][format!("avenue{i}")] = tree;
    }
    map
}

fn check_plan(map: &Value) {
    let rebuilt = format!("{map}\n");
    let matched = rebuilt.bytes().zip(PLAN.bytes()).take_while(|(a,b)| a==b).count();
    assert!(rebuilt == PLAN, "readiness plan differs from the three seeds at byte {matched}");
}

#[test]
fn three_seeds_reproduce_the_saved_plan_and_pin_siting_limits() {
    let towns = generated(1);
    let mut map = compose(&towns);
    check_plan(&map);

    let mut s = Session::default();
    let mut refuse = |input| s.execute(serde_json::from_value(input).unwrap()).unwrap_err();
    // Phase 3: generate drainage before fitting settlement plots.
    let mut wet = parse(include_str!("../../scenes/forest.jsonl"));
    wet["recipe"]["hydrology"] = map["plan"]["hydrology"].clone();
    assert_eq!(refuse(wet), "hydrology requires highlands");

    // Phase 3: fit roads to relief instead of translating the whole town.
    let mut original = towns[0]["plan"].clone();
    original["relief"] = map["plan"]["relief"].clone();
    original["hydrology"] = map["plan"]["hydrology"].clone();
    assert_eq!(refuse(json!({"op":"map","plan":original})),
        "road link-1: road would enter an ungraded relief band");

    // Bridge slices 6 and 9: move the dry ridge to the flowing channel.
    map["plan"]["spans"]["ridge"]["center"] = json!([180,40]);
    map["plan"]["roads"].as_object_mut().unwrap().remove("cross");
    assert_eq!(refuse(map), "span ridge overlaps raised relief or its ungraded relief band");
}

#[test]
fn the_baker_does_not_yet_import_the_authored_riverside() {
    // Phase 6: bind the authored plan and rebuildable regions in one scenario.
    let dir = TempDir::new("readiness-bake");
    let output = Command::new(ENGINE)
        .args(["--bake-regions","scenes/readiness.jsonl"])
        .arg(dir.0.join("gate.sqlite"))
        .output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(err.contains("expected one highlands generate command"), "{err}");
}
