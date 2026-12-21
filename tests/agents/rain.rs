use super::*;

const ROOF: &str = r#"{"op":"rain_sample","at":[-11,1,1]}"#;
const STREET: &str = r#"{"op":"rain_sample","at":[0,1,-3.45]}"#;
const EAST_WEST: &str = r#"{"op":"rain_sample","at":[-6,1,1]}
{"op":"rain_sample","at":[-18,1,1]}"#;

fn courtyard() -> Value {
    let mut plan: Value =
        serde_json::from_str(include_str!("../../scenes/courtyard.json")).unwrap();
    plan["environment"] = json!({"minute":1320});
    json!({"op":"map","plan":plan})
}

fn windy_courtyard(wind: [i16; 2]) -> Value {
    let mut map = courtyard();
    map["plan"]["environment"]["weather"] = json!({"seed":7,"wind_cm_s":wind,"rain_permille":0});
    map
}

fn fixture(value: &str, workers: &str) -> Child {
    Command::new(ENGINE)
        .args(["--rain-fixture", value])
        .env("STRATEGY_WORKERS", workers)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn reversing_wind_moves_the_bakery_rain_shadow_but_not_explicit_shelter_rays() {
    let map = windy_courtyard([800, 0]);
    let input = format!(
        r#"{map}
{EAST_WEST}
{{"op":"shelter","at":[-6,1,1]}}
{{"op":"shelter","at":[-6,1,1],"drift":[1,0]}}
{{"op":"set_weather","weather":{{"seed":7,"wind_cm_s":[-800,0],"rain_permille":0}}}}
{EAST_WEST}
{{"op":"shelter","at":[-6,1,1],"drift":[1,0]}}"#
    );
    let r = run(fixture("1", "1"), &input, true);
    for (lee, windward) in [(1, 2), (7, 6)] {
        assert_eq!(r[lee]["cover"]["site"], "bakery");
        assert_eq!(r[lee]["cover"]["part"], "roof");
        assert_eq!(r[lee]["wet"], false);
        assert!(r[windward]["cover"].is_null());
        assert_eq!(r[windward]["wet"], true);
    }
    assert_eq!(r[3], json!({"result":"shelter","cover":null}));
    assert_eq!(r[4]["cover"], r[1]["cover"]);
    assert_eq!(r[8], r[4]);
}

#[test]
fn rain_follows_the_sloping_roof_until_physical_removal() {
    let input = format!(
        r#"{}
{ROOF}
{STREET}
{{"op":"rain_sample","at":[-11,4.8,1]}}
{{"op":"remove","id":"bakery"}}
{ROOF}"#,
        courtyard()
    );
    let r = run(fixture("1", "1"), &input, true);
    assert_eq!(r[1]["cover"]["site"], "bakery");
    assert_eq!(r[1]["cover"]["part"], "roof");
    assert_eq!(r[1]["wet"], false);
    assert_eq!(r[2]["wet"], true);
    assert_eq!(r[3]["wet"], true);
    assert_eq!(r[5]["wet"], true);
}

#[cfg(feature = "viewer")]
#[test]
#[ignore = "offscreen hall shelter before and after L; requires a wgpu adapter"]
fn rain_samples_ignore_a_lift_but_reach_an_open_hall() {
    let open: Value = serde_json::from_str(include_str!("../../scenes/open-hall.jsonl")).unwrap();
    let mut gable = open.clone();
    let hall = &mut gable["plan"]["sites"]["hall"];
    hall["construction"]["roof"] = json!("gable");
    hall["roof_rise"] = json!(2);

    let probe = r#"{"op":"rain_sample","at":[-2,1,0]}"#;
    let input = format!(
        r#"{{"op":"click","label":"hall"}}
{probe}
{{"op":"key","key":"L"}}
{probe}
"#
    );
    let dir = common::TempDir::new("hall-rain");
    for (roof, map) in [("gable", gable), ("open", open)] {
        let path = dir.0.join(format!("{roof}.jsonl"));
        std::fs::write(&path, format!("{map}\n")).unwrap();
        let viewer = drive::viewer_command(&["--rain-fixture", "1", path.to_str().unwrap()])
            .spawn()
            .unwrap();
        let bytes = transcript_from(viewer, &input, 0);
        let lines: Vec<_> = bytes.split_inclusive('\n').collect();
        let before: Value = serde_json::from_str(lines[1]).unwrap();
        let after: Value = serde_json::from_str(lines[3]).unwrap();
        assert_eq!(before["wet"], roof == "open");
        assert_eq!(after["wet"], roof == "open");
    }
}
