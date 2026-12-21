use super::{engine, run};
use crate::common::TempDir;
use serde_json::{Value, json};
use std::fs;
use strategy_engine::{Command, Session, scenario::Scenario};

const HALL: &str = include_str!("../../scenes/open-hall.jsonl");

#[test]
fn open_hall_is_listed_in_the_schema_and_unknown_roof_error() {
    let schema = serde_json::to_value(Command::schema()).unwrap();
    assert_eq!(
        schema["$defs"]["Roof"]["enum"],
        json!(["gable", "hip", "open"])
    );
    let bad = HALL.replace("\"open\"", "\"broken\"");
    assert_eq!(
        run(engine(), &bad, false)[0]["error"],
        "unknown variant `broken`, expected one of `gable`, `hip`, `open`"
    );
}

#[test]
fn open_hall_scenario_restores_the_same_floor_wall_and_cover() {
    let dir = TempDir::new("open-hall");
    let revision = dir.0.join("hall");
    fs::create_dir(&revision).unwrap();
    fs::write(revision.join("plan.jsonl"), HALL).unwrap();
    let scenario = Scenario::new(&dir.0).unwrap();
    let manifest = scenario.describe("hall").unwrap();
    fs::write(
        revision.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let mut s = Session::default();
    scenario.open("hall", &mut s).unwrap();
    let plan = serde_json::to_value(&s.world).unwrap();
    let hall = &plan["sites"]["hall"];
    assert_eq!(hall["construction"]["roof"], "open");
    assert!(hall.get("roof_rise").is_none());
    let saved = json!({"op":"map","plan":plan});
    let probes = r#"{"op":"shelter","at":[-2,1,0]}
{"op":"shelter","at":[-2,1,0],"drift":[0.5,0]}
{"op":"shelter","at":[-2,1,0],"drift":[1,0]}
{"op":"sweep","from":[-2,8,0],"to":[-2,0,0],"size":[0.2,0.2,0.2]}
{"op":"sweep","from":[-2,1,0],"to":[-2,1,6],"size":[0.2,0.2,0.2]}
{"op":"pick","camera":{"target":[-2,0],"tilt":80,"yaw":0,"span":14,"size":[320,200]},"pixel":[160,100]}
{"op":"pick","camera":{"tilt":80,"yaw":0,"span":14,"size":[320,200]},"pixel":[160,100]}"#;
    let r = run(engine(), &format!("{saved}\n{probes}"), true);
    assert_eq!(r, run(engine(), &format!("{HALL}{probes}"), true));
    // The west wall is 1.5 m away. At half drift the ray clears the
    // 3 m wall; at full drift it meets the head above the open doors.
    for i in [1, 2] {
        assert_eq!(r[i], json!({"result":"shelter","cover":null}));
    }
    assert_eq!(r[3]["cover"]["part"], "wall");
    assert_eq!(r[4]["hit"]["part"], "floor");
    // 18 cm floor + 10 cm half box.
    assert!((r[4]["hit"]["position"][1].as_f64().unwrap() - 0.28).abs() < 1e-6);
    assert_eq!(r[5]["hit"]["part"], "wall");
    assert_eq!(r[6]["part"], "floor");
    assert_eq!(r[7]["part"], "interior");
}

#[test]
fn open_hall_refuses_attachments_and_cutaways_without_replacing_the_trial() {
    let mut s = Session::default();
    s.execute(serde_json::from_str(HALL).unwrap()).unwrap();
    let travel = r#"{"op":"travel","route":{"doorway":"hall"},"speed":2,"width":0.8,"height":1.8}"#;
    s.execute(serde_json::from_str(travel).unwrap()).unwrap();
    s.execute(Command::Step { ticks: 5 }).unwrap();
    let plan = serde_json::to_value(&s.world).unwrap();
    let motion = serde_json::to_value(s.motion().unwrap()).unwrap();
    let mut refuse = |cmd: Value, reason: &str| {
        let error = s
            .execute(serde_json::from_value(cmd.clone()).unwrap())
            .unwrap_err();
        assert!(error.contains(reason), "{cmd}: {error}");
        assert_eq!(serde_json::to_value(&s.world).unwrap(), plan);
        assert_eq!(serde_json::to_value(s.motion().unwrap()).unwrap(), motion);
    };
    for (field, value, reason) in [
        ("landmark", json!("lantern"), "landmark"),
        ("landmark", json!("twin_stacks"), "landmark"),
        ("landmark", json!("sails"), "landmark"),
        ("roof_rise", json!(1.5), "roof_rise"),
        ("wall_height", Value::Null, "wall_height"),
        ("size", json!([3, 6]), "4 m"),
        ("door", Value::Null, "require a door"),
        ("archetype", json!("mill"), "plain house"),
        ("archetype", json!("store"), "plain house"),
        ("eave_lip", json!(0.25), "eave_lip"),
    ] {
        let mut bad = plan.clone();
        let site = &mut bad["sites"]["hall"];
        if matches!(field, "archetype" | "eave_lip") {
            site["construction"][field] = value;
        } else {
            site[field] = value;
        }
        let mut edit = site.clone();
        edit["op"] = json!("site");
        edit["id"] = json!("hall");
        refuse(edit, reason);
        refuse(json!({"op":"map","plan":bad}), reason);
    }
    refuse(json!({"op":"vary","id":"hall","seed":1}), "open hall");
    refuse(
        json!({"op":"pick","pixel":[160,100],"cutaway":"hall"}),
        "no roof to lift",
    );
    refuse(json!({"op":"capture","cutaway":"hall"}), "no roof to lift");
}

#[cfg(feature = "viewer")]
#[test]
#[ignore = "offscreen open roof inspector; requires a wgpu adapter"]
fn captures_show_the_open_hall_cannot_be_lifted() {
    let viewer = super::drive::viewer_command(&["scenes/open-hall.jsonl"])
        .spawn()
        .unwrap();
    let frames = run(
        viewer,
        r#"{"op":"click","label":"hall"}
{"op":"key","key":"L"}
{"op":"click","label":"Frame room"}
{"op":"capture"}"#,
        true,
    );
    assert_eq!(frames[0]["selected"], "hall");
    let labels = frames[0]["labels"].as_array().unwrap();
    assert!(labels.iter().any(|label| label[0] == "Open roof"));
    for unavailable in ["Roof rise", "Lift roof   L", "ROOF LANDMARK", "Vary asset"] {
        assert!(
            !labels.iter().any(|label| label[0] == unavailable),
            "{unavailable}"
        );
    }
    assert_eq!(frames[1]["editor_error"], "no roof to lift: hall");
    assert!(frames.iter().all(|f| f["cutaway"].is_null()));
    assert_eq!(frames[3]["world"], frames[0]["world"]);
    assert!(
        frames[3]["camera"]["tilt"].as_f64().unwrap()
            > frames[0]["camera"]["tilt"].as_f64().unwrap()
    );
}
