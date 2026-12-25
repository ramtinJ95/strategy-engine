#[path = "scenario/slots.rs"]
mod slots;

use super::{STREET, orders, scene};
use crate::common::TempDir;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const LIVE: &str = include_str!("../../../scenes/production.jsonl");
const OPEN: &str = r#"{"op":"open_scenario","revision":"street"}"#;
const OBSERVE: &str = r#"{"op":"inspect"}
{"op":"step","ticks":0}
{"op":"fingerprint"}
{"op":"step","ticks":1}
"#;

fn replies(root: Option<&Path>, input: &str, success: bool) -> Vec<String> {
    let mut engine = Command::new(crate::ENGINE);
    if let Some(dir) = root {
        engine.arg("--scenario").arg(dir);
    }
    let mut child = engine
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(i32::from(!success)));
    let lines: Vec<_> = String::from_utf8(out.stdout)
        .unwrap()
        .split_inclusive('\n')
        .map(String::from)
        .collect();
    assert_eq!(lines.len(), input.lines().count());
    lines
}

fn json(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

#[test]
fn scenario_requires_a_directory_at_startup() {
    for path in ["scenes/missing-scenario-root", "scenes/street-verge.jsonl"] {
        let out = Command::new(crate::ENGINE)
            .args(["--scenario", path])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains("usage:") && error.contains(path), "{error}");
    }
}

// Independent framing oracle. Rebind the exact bytes to reach the layout check.
fn source(text: &str) -> String {
    Sha256::new_with_prefix(b"strategy-engine/fingerprint\0")
        .chain_update(2u32.to_le_bytes())
        .chain_update(6u64.to_le_bytes())
        .chain_update(b"source")
        .chain_update((text.len() as u64).to_le_bytes())
        .chain_update(text)
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn scenario_opens_only_the_named_validated_street() {
    let temp = TempDir::new("scenario");
    let root = &temp.0;
    let dir = root.join("street");
    fs::create_dir(&dir).unwrap();
    let map = json!({"op":"map","plan":scene(STREET).world});
    let text = format!("{map}\n");
    fs::write(dir.join("plan.jsonl"), &text).unwrap();
    let describe = r#"{"op":"describe_scenario","revision":"street"}"#;
    let input = format!("{LIVE}{describe}\n{OBSERVE}");
    let author = replies(Some(root), &input, true);
    assert_eq!(
        author[3..],
        replies(None, &format!("{LIVE}{OBSERVE}"), true)[2..]
    );
    assert_eq!(json(&author[2])["result"], "described");
    let manifest = json(&author[2])["manifest"].take();
    assert_eq!(manifest["format"], 1);
    assert_eq!(manifest["source"], source(&text));
    assert_eq!(manifest["revision"], "street");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();

    let trial = format!("{}\n{{\"op\":\"step\",\"ticks\":360}}\n{OBSERVE}", orders());
    let direct = replies(None, &format!("{text}{trial}"), true);
    let step = r#"{"op":"step","ticks":0}"#;
    let opened = replies(Some(root), &format!("{LIVE}{OPEN}\n{step}\n{trial}"), false);
    assert_eq!(
        json(&opened[2]),
        json!({"result":"opened","manifest":manifest})
    );
    assert_eq!(json(&opened[3])["result"], "error");
    assert_eq!(opened[4..], direct[1..]);
    let fp = json(&direct[5]);
    assert_eq!(fp["tick"], 360);
    assert_eq!(manifest["layout"], fp["sections"]["plan"]);
    assert_eq!(manifest["fingerprint_version"], fp["version"]);

    // Basic refusal cases: path-traversal revision, manifest mismatch, and tampered plan.
    let mut bad_revision = manifest.clone();
    bad_revision["revision"] = json!("other");
    let mut bad_layout = manifest.clone();
    bad_layout["revision"] = json!("bad_layout");
    bad_layout["layout"] = json!("f".repeat(64));
    let mut bad_source = manifest.clone();
    bad_source["revision"] = json!("bad_source");

    for (name, plan, header) in [
        ("bad_revision", text.as_str(), bad_revision.to_string()),
        ("bad_layout", text.as_str(), bad_layout.to_string()),
        ("bad_source", text.trim_end(), bad_source.to_string()),
    ] {
        let d = root.join(name);
        fs::create_dir(&d).unwrap();
        fs::write(d.join("plan.jsonl"), plan).unwrap();
        fs::write(d.join("manifest.json"), header).unwrap();
    }

    let prefix = format!("{LIVE}{{\"op\":\"step\",\"ticks\":360}}\n");
    let bad_revisions = ["../street", "bad_revision", "bad_layout", "bad_source"];
    let mut attempts = prefix.clone();
    for rev in bad_revisions {
        attempts.push_str(&format!("{}\n", OPEN.replace("street", rev)));
    }
    attempts.push_str(OBSERVE);

    let actual = replies(Some(root), &attempts, false);
    for (i, rev) in bad_revisions.iter().enumerate() {
        assert_eq!(
            json(&actual[3 + i])["result"],
            "error",
            "{rev}: {}",
            actual[3 + i]
        );
    }
    let control = replies(None, &format!("{prefix}{OBSERVE}"), true);
    assert_eq!(actual[3 + bad_revisions.len()..], control[3..]);
}
