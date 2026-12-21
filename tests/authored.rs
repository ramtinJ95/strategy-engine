mod common;

use common::TempDir;
use std::{fs, path::Path};
use strategy_engine::scenario::Scenario;

const READY: &str = include_str!("../scenes/readiness.jsonl");
const MAP: &str = r#"{"op":"map","plan":{"sites":{}}}"#;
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
    // Literal vectors from Python hashlib + struct.pack, not Section.
    // LAYOUT is the resident map's layout on b01ed11.
    let (dir, scenario) = fixture(READY);
    let extent = dir.0.join("v1/extent.json");
    for text in [
        EXTENT.to_owned(),
        format!(
            "{:4096}",
            r#" { "exterior":"flat\u002ddry-v1","regions":[64,64],"origin_m":[-1536,-2304],"version":1 }"#
        ),
    ] {
        fs::write(&extent, text).unwrap();
        let input = scenario.read_authored("v1").unwrap();
        assert_eq!(input.origin_m(), [-1536, -2304]);
        assert_eq!(input.regions(), [64, 64]);
        let plan = input.plan();
        assert_eq!(plan.sites.len(), 753);
        assert_eq!(plan.relief.unwrap().seed, 26);
        assert_eq!(plan.relief.unwrap().side, 384);
        assert_eq!(plan.hydrology.unwrap().spillway.at, [88, 40]);
        assert_eq!(
            input.source(),
            "dd373eb378439da509e80d5c638dee2287786781068f041e773853f96d1407fe"
        );
        assert_eq!(
            input.digest_for_layout(LAYOUT).as_deref(),
            Some("3cade7cc7ff43363f29aadee8206fe22a3d00854f416c5a107babe14ae504599")
        );
    }
    assert_eq!(
        fs::read_to_string(dir.0.join("v1/plan.jsonl")).unwrap(),
        READY
    );
}

#[test]
fn descriptor_encoding_distinguishes_axis_order_sign_and_width() {
    // Encoding only, not a valid placement. Exercise the full wire ranges.
    let (dir, scenario) = fixture(MAP);
    fs::write(dir.0.join("v1/extent.json"),
        r#"{"version":1,"origin_m":[-2147483648,2147483647],"regions":[0,4294967295],"exterior":"flat-dry-v1"}"#).unwrap();
    let input = scenario.read_authored("v1").unwrap();
    assert_eq!(input.origin_m(), [i32::MIN, i32::MAX]);
    assert_eq!(input.regions(), [0, u32::MAX]);
    assert_eq!(
        input.source(),
        "918e16da2ec15547a0a007ebc747cad6a746c48d886b1d819e1d7ef64fa006a9"
    );
    let layout = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    assert_eq!(
        input.digest_for_layout(layout).as_deref(),
        Some("37144a3a1a0325e2365fc3b9c844da75152d503396252e919bbf7d6be0cc19a8")
    );
    for bad in [
        layout[..63].to_owned(),
        format!("{layout}0"),
        layout.to_uppercase(),
        "g".repeat(64),
    ] {
        assert_eq!(input.digest_for_layout(&bad), None);
    }
}

fn snapshot(path: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

#[test]
fn descriptor_refusals_are_strict_ordered_and_read_only() {
    let (dir, scenario) = fixture(MAP);
    let revision = dir.0.join("v1");
    let path = revision.join("extent.json");
    let reject = |text: &str, expected: &str| {
        fs::write(&path, text).unwrap();
        let before = snapshot(&revision);
        assert_eq!(
            scenario.read_authored("v1").unwrap_err(),
            expected,
            "{text}"
        );
        assert_eq!(snapshot(&revision), before);
    };
    for bad in [
        "".to_owned(),
        "null".into(),
        r#"[1,[-1536,-2304],[64,64],"flat-dry-v1"]"#.into(),
        format!("{EXTENT}{EXTENT}"),
        format!("{}{}", "[".repeat(2048), "]".repeat(2048)),
        EXTENT.replace(r#""version":1,"#, ""),
        EXTENT.replace(r#""version":1"#, r#""version":1,"ver\u0073ion":1"#),
        EXTENT.replace(r#""version":1"#, r#""version":2,"path":"other""#),
        EXTENT.replace("-1536", "-2147483649"),
        EXTENT.replace("-2304", "2147483648"),
        EXTENT.replace("64,64", "1"),
        EXTENT.replace("64,64", "64,64,64"),
        EXTENT.replace("64,64", "-1,1"),
        EXTENT.replace("64,64", "1,4294967296"),
        EXTENT.replace("64,64", "1.0,1"),
        EXTENT.replace("64,64", r#""64",64"#),
        EXTENT.replace(r#""flat-dry-v1""#, "null"),
        EXTENT.replace(":1,", ":-1,"),
        EXTENT.replace(":1,", ":4294967296,"),
    ] {
        reject(&bad, "invalid extent descriptor");
    }
    let unknown = EXTENT.replace("flat-dry-v1", "flat-dry-v2");
    reject(&unknown.replace(":1,", ":2,"), "unsupported extent version");
    reject(&unknown, "unsupported exterior generator");
    reject(
        &format!("{EXTENT:4097}"),
        "extent.json: expected regular file up to 4096 bytes",
    );
    fs::write(&path, [0xff]).unwrap();
    assert!(
        scenario
            .read_authored("v1")
            .unwrap_err()
            .starts_with("extent.json:")
    );
    fs::remove_file(&path).unwrap();
    assert!(
        scenario
            .read_authored("v1")
            .unwrap_err()
            .starts_with("extent.json:")
    );
    #[cfg(unix)]
    {
        fs::write(revision.join("other"), EXTENT).unwrap();
        std::os::unix::fs::symlink("other", &path).unwrap();
        assert_eq!(
            scenario.read_authored("v1").unwrap_err(),
            "extent.json: expected regular file up to 4096 bytes"
        );
        fs::remove_file(&path).unwrap();
    }
    fs::create_dir(&path).unwrap();
    assert_eq!(
        scenario.read_authored("v1").unwrap_err(),
        "extent.json: expected regular file up to 4096 bytes"
    );
}

#[test]
fn plan_limits_and_command_precede_the_descriptor() {
    let (dir, scenario) = fixture(MAP);
    let revision = dir.0.join("v1");
    let resident = || serde_json::to_vec(&scenario.describe("v1").unwrap()).unwrap();
    let original = resident();
    fs::write(revision.join("extent.json"), "not json").unwrap();
    assert_eq!(resident(), original);
    fs::remove_file(revision.join("extent.json")).unwrap();
    assert_eq!(resident(), original);
    let refuse = |text: &str| {
        fs::write(revision.join("plan.jsonl"), text).unwrap();
        scenario.read_authored("v1").unwrap_err()
    };
    assert_eq!(
        refuse(include_str!("../scenes/long-river.jsonl")),
        "authored source requires one map"
    );
    assert_eq!(
        refuse(r#"{"op":"inspect"}"#),
        "authored source requires one map"
    );
    assert!(refuse(&format!("{MAP}\n{MAP}")).starts_with("invalid plan: trailing characters"));
    assert_eq!(refuse(&"[".repeat(4097)), "plan exceeds collection limits");
    assert_eq!(
        refuse(&format!("{MAP}{}", " ".repeat((1 << 20) + 1 - MAP.len()))),
        "plan.jsonl: expected regular file up to 1048576 bytes"
    );
    assert!(scenario.read_authored("../v1").is_err());
}
