use super::{engine, run};
use serde_json::json;

const HALL: &str = include_str!("../../scenes/open-hall.jsonl");

#[test]
fn open_hall_admits_vertical_rain_and_exposes_floor() {
    let probes = r#"{"op":"shelter","at":[-2,1,0]}
{"op":"shelter","at":[-2,1,0],"drift":[1,0]}
{"op":"sweep","from":[-2,8,0],"to":[-2,0,0],"size":[0.2,0.2,0.2]}
{"op":"pick","camera":{"target":[-2,0],"tilt":80,"yaw":0,"span":14,"size":[320,200]},"pixel":[160,100]}"#;
    let r = run(engine(), &format!("{HALL}{probes}"), true);
    assert_eq!(r[1], json!({"result":"shelter","cover":null}));
    assert_eq!(r[2]["cover"]["part"], "wall");
    assert_eq!(r[3]["hit"]["part"], "floor");
    assert_eq!(r[4]["part"], "floor");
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
{"op":"key","key":"L"}"#,
        true,
    );
    assert_eq!(frames[0]["selected"], "hall");
    assert_eq!(frames[1]["editor_error"], "no roof to lift: hall");
    assert!(frames[1]["cutaway"].is_null());
}
