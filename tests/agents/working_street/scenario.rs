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
fn scenario_preserves_resident_errors_and_names_its_own_fields() {
    let resident = r#"{"op":"unknown"}
{"op":"step","ticks":"ten"}
{"op":"step","ticks":1,"extra":false}
{"op":"step"}
{ "op" : "unknown" }
{"ticks":    "ten", "op":"step"}
{"op":"step","ticks":
"#;
    let extra = r#"{"op":"describe_scenario"}
{"op":"open_scenario"}
{"op":"describe_scenario","revision":"r","extra":true}
{"op":"open_scenario","revision":"r","extra":true}"#;
    let output = replies(
        Some(Path::new("scenes")),
        &format!("{resident}{extra}"),
        false,
    );
    let (errors, scenario) = output.split_at(resident.lines().count());
    assert_eq!(errors, replies(None, resident, false));
    assert!(errors[0].contains("expected one of"));
    assert_eq!(
        json(&scenario[3])["error"],
        "unknown field `extra`, expected `revision` or `record`"
    );
    for (line, field) in scenario
        .iter()
        .zip(["revision", "revision", "extra", "extra"])
    {
        assert!(
            json(line)["error"].as_str().unwrap().contains(field),
            "{line}"
        );
    }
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

#[test]
fn scenario_schema_lists_both_revision_commands() {
    let out = Command::new(crate::ENGINE)
        .args(["--scenario", "--schema"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let schema: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        schema["$defs"]["RecoveryMode"]["enum"],
        json!(["create", "resume"])
    );
    for op in ["flush_recovery", "recovery_status"] {
        assert!(schema["oneOf"].as_array().unwrap().iter().any(|v|
            v["properties"]["op"]["const"]==op && v["additionalProperties"]==false
        ));
    }
    for (op, field) in [
        ("describe_scenario", "revision"),
        ("open_scenario", "revision"),
        ("save_slot", "slot"),
        ("open_slot", "slot"),
    ] {
        let variant = schema["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["properties"]["op"]["const"] == op)
            .unwrap();
        assert_eq!(variant["properties"][field]["type"], "string");
        if op == "open_scenario" {
            assert_eq!(variant["properties"]["record"]["default"], false);
            assert_eq!(
                variant["properties"]["recovery"]["$ref"],
                "#/$defs/RecoveryMode"
            );
            let expected = &variant["properties"]["expected_revision"];
            assert_eq!(expected["type"], "integer");
            assert!(expected.get("default").is_none());
        }
        if op == "save_slot" {
            assert!(
                variant["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("expected_revision"))
            );
        }
        assert!(
            variant["required"]
                .as_array()
                .unwrap()
                .contains(&json!(field))
        );
        assert_eq!(variant["additionalProperties"], false);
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
fn scenario_directories_are_isolated_and_cleaned_on_panic() {
    let first = TempDir::new("scenario");
    let second = TempDir::new("scenario");
    assert_ne!(first.0, second.0);
    let path = second.0.clone();
    fs::write(path.join("plan.jsonl"), STREET).unwrap();
    let result = std::panic::catch_unwind(move || {
        let _dir = second;
        panic!("interrupted scenario");
    });
    assert!(result.is_err());
    // A concurrent test can create its directory before this check runs.
    let successor = TempDir::new("scenario");
    assert_ne!(successor.0, path);
    assert!(!path.try_exists().unwrap());
    assert!(first.0.is_dir());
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
    assert_eq!(
        json(&opened[3])["error"],
        "start a travel or traffic trial first"
    );
    assert_eq!(opened[4..], direct[1..]);
    let fp = json(&direct[5]);
    assert_eq!(fp["tick"], 360);
    assert_eq!(manifest["layout"], fp["sections"]["plan"]);
    assert_eq!(manifest["fingerprint_version"], fp["version"]);

    // Start another delivery on a different map. After each refusal, compare
    // complete replies (including LF) with a process that never saw the open.
    let prefix = format!("{LIVE}{{\"op\":\"step\",\"ticks\":360}}\n");
    let mut attempts = format!("{prefix}{}\n{OBSERVE}", OPEN.replace("street", "../street"));
    let mut reasons = vec!["1..64 ASCII"];
    #[cfg(unix)]
    for (revision, part, reason) in [
        ("linked_dir", None, "revision directory"),
        (
            "linked_manifest",
            Some("manifest.json"),
            "manifest.json: expected regular file",
        ),
        (
            "linked_plan",
            Some("plan.jsonl"),
            "plan.jsonl: expected regular file",
        ),
    ] {
        // Each revision would open if the reader followed the link.
        let d = root.join(revision);
        fs::create_dir(&d).unwrap();
        let mut header = manifest.clone();
        header["revision"] = json!(revision);
        fs::write(d.join("manifest.json"), header.to_string()).unwrap();
        fs::write(d.join("plan.jsonl"), &text).unwrap();
        let link = part.map_or_else(|| d.clone(), |name| d.join(name));
        let target = root.join(format!("{revision}_target"));
        fs::rename(&link, &target).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
        attempts.push_str(&format!("{}\n{OBSERVE}", OPEN.replace("street", revision)));
        reasons.push(reason);
    }
    let mut files = vec![(dir, text.clone(), manifest.to_string())];
    let mut reject = |plan: &str, header: &str, reason| {
        let revision = format!("bad{}", reasons.len());
        let dir = root.join(&revision);
        fs::create_dir(&dir).unwrap();
        let header = header.replace("\"street\"", &format!("\"{revision}\""));
        fs::write(dir.join("plan.jsonl"), plan).unwrap();
        fs::write(dir.join("manifest.json"), &header).unwrap();
        files.push((dir, plan.to_owned(), header));
        attempts.push_str(&format!("{}\n{OBSERVE}", OPEN.replace("street", &revision)));
        reasons.push(reason);
    };
    for (field, value, reason) in [
        ("revision", json!("other"), "revision mismatch"),
        ("format", json!(2), "unsupported scenario"),
        ("fingerprint_version", json!(1), "fingerprint version"),
        (
            "fingerprint_version",
            json!(manifest["fingerprint_version"].as_u64().unwrap() + 1),
            "fingerprint version",
        ),
        ("build", json!("0".repeat(64)), "build mismatch"),
        ("layout", json!("f".repeat(64)), "layout mismatch"),
        ("bake", json!("unrelated"), "bake"),
        ("scripts", json!({}), "scripts"),
    ] {
        let mut bad = manifest.clone();
        bad[field] = value;
        reject(&text, &bad.to_string(), reason);
    }
    let header = manifest.to_string();
    reject(&text, &header[..header.len() - 1], "invalid manifest");
    reject(&text, &" ".repeat(4097), "4096 bytes");
    reject(&" ".repeat(1048577), &header, "1048576 bytes");
    reject(text.trim_end(), &header, "source mismatch");

    let mut edited = map;
    edited["plan"]["sites"]["tree1"]["asset_seed"] = json!(99);
    let changed = edited.to_string();
    replies(None, &changed, true);
    reject(&changed, &header, "source mismatch");
    let mut rebound = |other: &str, reason| {
        let mut bad = manifest.clone();
        bad["source"] = json!(source(other));
        reject(other, &bad.to_string(), reason);
    };
    rebound(&changed, "layout mismatch");
    edited["plan"]["sites"]["tree1"]["size"] = json!([-1, 4]);
    rebound(&edited.to_string(), "site tree1");
    rebound(&format!("{text}{text}"), "invalid plan");
    rebound(STREET.lines().next().unwrap(), "one map command");
    for extra in ["{".repeat(1025), "[".repeat(4097), ",".repeat(32769)] {
        rebound(&extra, "collection limits");
    }

    let control = replies(None, &(prefix + &OBSERVE.repeat(reasons.len())), true);
    let actual = replies(Some(root), &attempts, false);
    for (i, reason) in reasons.iter().enumerate() {
        let a = 3 + 5 * i;
        let c = 3 + 4 * i;
        assert!(
            json(&actual[a])["error"]
                .as_str()
                .is_some_and(|s| s.contains(reason)),
            "{reason}: {}",
            actual[a]
        );
        assert_eq!(actual[a + 1..a + 5], control[c..c + 4], "{reason}");
    }
    for (dir, plan, header) in files {
        assert_eq!(fs::read_to_string(dir.join("plan.jsonl")).unwrap(), plan);
        assert_eq!(
            fs::read_to_string(dir.join("manifest.json")).unwrap(),
            header
        );
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    }
}
