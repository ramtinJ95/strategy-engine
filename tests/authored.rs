mod common;

use common::TempDir;
use std::fs;
use strategy_engine::scenario::Scenario;

const READY: &str = include_str!("../scenes/readiness.jsonl");
const EXTENT: &str =
    r#"{"version":1,"origin_m":[-1536,-2304],"regions":[64,64],"exterior":"flat-dry-v1"}"#;
const LAYOUT: &str = "c2b86fb55eb13bf276ca8276d404057f5a3af36793435a125fb856e356089131";

fn fixture(plan: &str) -> (TempDir, Scenario) {
    let dir = TempDir::new("authored");
    let revision = dir.0.join("v1");
    fs::create_dir(&revision).unwrap();
    fs::write(revision.join("plan.jsonl"), plan).unwrap();
    fs::write(revision.join("extent.json"), EXTENT).unwrap();
    let scenario = Scenario::new(&dir.0).unwrap();
    (dir, scenario)
}

#[test]
fn readiness_descriptor_and_authored_digest() {
    let (dir, scenario) = fixture(READY);
    let input = scenario.read_authored("v1").unwrap();
    assert_eq!(input.origin_m(), [-1536, -2304]);
    assert_eq!(input.regions(), [64, 64]);
    let plan = input.plan();
    assert_eq!(plan.sites.len(), 753);
    assert_eq!(plan.relief.unwrap().seed, 26);
    assert_eq!(
        input.digest_for_layout(LAYOUT).as_deref(),
        Some("3cade7cc7ff43363f29aadee8206fe22a3d00854f416c5a107babe14ae504599")
    );
    assert_eq!(
        fs::read_to_string(dir.0.join("v1/plan.jsonl")).unwrap(),
        READY
    );
}

#[test]
fn preflight_keeps_the_lodge_only_in_the_offset_square() {
    let (dir, scenario) = fixture(READY);
    let bounds = scenario.read_authored("v1").unwrap().preflight().unwrap();
    assert_eq!(bounds.origin_m(), [-1536, -2304]);
    assert_eq!(bounds.upper_m(), [1536, 768]);
    assert_eq!(bounds.owner([364., -2150.]), Some([39, 3]));

    fs::write(
        dir.0.join("v1/extent.json"),
        r#"{"version":1,"origin_m":[-1536,-1536],"regions":[64,64],"exterior":"flat-dry-v1"}"#,
    )
    .unwrap();
    assert!(scenario.read_authored("v1").unwrap().preflight().is_err());
}
