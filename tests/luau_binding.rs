//! Full draft path, including the separately built strict checker.
#![cfg(feature = "luau-dispatch")]
mod common;

use common::TempDir;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

const ENGINE: &str = env!("CARGO_BIN_EXE_strategy-engine");
const STREET: &str = include_str!("dispatch/working-street.jsonl");
const NATIVE: &[u8] = include_bytes!("dispatch/working-street.stdout.jsonl");
const REFERENCE: &str = include_str!("dispatch/working-street.luau");

#[cfg(feature = "viewer")]
#[test]
#[ignore = "offscreen draft controls require a wgpu adapter"]
fn applying_a_draft_uses_the_same_refusal_in_the_viewer() {
    use strategy_engine::viewer::drive::{Action, Driver};
    let dir = TempDir::new("viewer-dispatch");
    let script = dir.0.join("street.luau");
    fs::write(&script, REFERENCE).unwrap();
    let scene = STREET.lines().take(4).collect::<Vec<_>>().join("\n");
    fs::write(
        script.with_extension("jsonl"),
        format!("{scene}\n{}\n", json!({"op":"step","ticks":2226})),
    )
    .unwrap();
    let mut driver = Driver::at_rate(Some(&script), 60).unwrap();
    let mut send = |action| serde_json::to_value(driver.execute(action).unwrap()).unwrap();
    let apply = || Action::Click {
        label: "Apply dispatch".into(),
    };
    let before = send(Action::ReplayState {})["replay_state"].clone();
    fs::write(&script, "--!strict\nreturn false\n").unwrap();
    let refused = send(apply());
    assert!(
        refused["editor_error"]
            .as_str()
            .unwrap()
            .contains("strict type check failed")
    );
    send(Action::Click {
        label: "Rejected script (rule kept)".into(),
    });
    assert_eq!(send(Action::ReplayState {})["replay_state"], before);
    fs::write(&script, "--!strict\nreturn 99\n").unwrap();
    assert!(send(apply())["editor_error"].is_null());
    assert_eq!(
        send(Action::Key {
            key: "P".into(),
            hold: 0
        })["playing"],
        true
    );
    let stopped = send(Action::Advance { frames: 5 });
    assert_eq!(stopped["playing"], false);
    assert_eq!(stopped["traffic"]["tick"], 2227);
    assert_eq!(
        stopped["editor_error"],
        "crew 0: load exceeds stock, demand or crew capacity"
    );
    fs::write(&script, "--!strict\nreturn 1\n").unwrap();
    assert_eq!(send(apply())["playing"], false);
    let next = send(Action::Key {
        key: "N".into(),
        hold: 0,
    });
    assert_eq!(next["traffic"]["tick"], 2228);
    assert_eq!(next["traffic"]["lanes"][0]["active"], 1);
}

/// The roadmap's exit check, in the default valley.
#[cfg(feature = "viewer")]
#[test]
#[ignore = "needs the strict checker (docs/testing.md) and a wgpu adapter"]
fn scripts_take_over_during_live_play_and_a_broken_one_does_not() {
    use strategy_engine::viewer::drive::Driver;
    let play = |lines: &str| -> Vec<Value> {
        let mut driver = Driver::at_rate(None, 4).unwrap();
        let mut act = |line: &str| {
            let action = serde_json::from_str(line).unwrap();
            let reply = driver.execute(action);
            serde_json::to_value(reply.unwrap_or_else(|e| panic!("{line}: {e}"))).unwrap()
        };
        lines.lines().map(&mut act).collect()
    };
    let end = |f: &Value| {
        (
            f["traffic"]["tick"].clone(),
            f["traffic"]["supply"]["stock"].clone(),
        )
    };
    let shortage = r#"{"op":"wait_for","until":{"state":"shortage"},"max_frames":3600}"#;
    let built_in = play(shortage);
    let named = |name: &str| {
        let script = json!({"op":"control","control":"apply_script","script":{"named":name}});
        play(&format!("{script}\n{shortage}"))
    };
    let full = named("full_loads");
    assert_eq!(full[0]["script"]["running"]["name"], "full_loads");
    assert_eq!(end(&full[1]), end(&built_in[0]));

    let frames = play(include_str!("traces/live-script.jsonl"));
    let ran = |f: &Value| f["script"]["running"]["name"].clone();
    let refused = frames
        .iter()
        .position(|f| f["script"]["refused"].is_object())
        .expect("the broken edit is refused");
    let (before, after) = (&frames[refused - 1], &frames[refused + 1]);
    assert_eq!(
        (ran(before), ran(after)),
        ("one_carrier".into(), "one_carrier".into())
    );
    assert!(
        after["playing"] == true
            && after["traffic"]["tick"].as_u64() > before["traffic"]["tick"].as_u64()
    );
    let last = frames.last().unwrap();
    assert_eq!(end(last).1, end(&built_in[0]).1);
    assert!(end(last).0.as_u64() > end(&built_in[0]).0.as_u64());
}

fn draft(path: &Path) -> Command {
    let checker = std::env::var_os("STRATEGY_DISPATCH_CHECK")
        .expect("build tools/dispatch-check and set STRATEGY_DISPATCH_CHECK (docs/testing.md)");
    let mut cmd = Command::new(ENGINE);
    cmd.env("STRATEGY_DISPATCH_CHECK", checker)
        .arg("--apply-dispatch")
        .arg(path);
    cmd
}

#[test]
#[ignore = "needs the strict checker (docs/testing.md)"]
fn scripted_working_street_matches_every_native_byte() {
    for workers in ["1", "4"] {
        let out = draft(Path::new("tests/dispatch/working-street.luau"))
            .env("STRATEGY_WORKERS", workers)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.stdout.len(), NATIVE.len());
        assert_eq!(
            out.stdout.iter().zip(NATIVE).position(|(a, b)| a != b),
            None,
            "workers {workers}"
        );
    }
}

#[test]
#[ignore = "needs the strict checker (docs/testing.md)"]
fn fingerprint_uses_the_canonical_module_not_file_bytes_or_path() {
    let dir = TempDir::new("dispatch-identity");
    let street = STREET.lines().take(5).collect::<Vec<_>>().join("\n");
    let fingerprint = |name: &str, body: &str| {
        let path = dir.0.join(name);
        fs::write(&path, body).unwrap();
        fs::write(
            path.with_extension("jsonl"),
            format!("{street}\n{}\n", json!({"op":"fingerprint"})),
        )
        .unwrap();
        let out = draft(&path).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let replies = String::from_utf8(out.stdout).unwrap();
        let reply: Value = serde_json::from_str(replies.lines().last().unwrap()).unwrap();
        assert_eq!(reply["tick"], 360);
        assert!(reply["sections"]["initializer"].is_string());
        reply
    };
    let spaced = REFERENCE.replace(' ', "\t  ").replace('\n', "\r\n\n");
    assert_ne!(REFERENCE, spaced);
    assert_eq!(
        fingerprint("original.luau", REFERENCE),
        fingerprint("spaced.luau", &spaced)
    );
}

#[test]
#[ignore = "needs the strict checker (docs/testing.md)"]
fn apply_replaces_only_a_checked_rule_between_ticks() {
    let dir = TempDir::new("apply-dispatch");
    let path = dir.0.join("street.luau");
    fs::write(&path, REFERENCE).unwrap();
    fs::write(
        path.with_extension("jsonl"),
        STREET.lines().take(5).collect::<Vec<_>>().join("\n"),
    )
    .unwrap();
    let mut child = draft(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut receive = || serde_json::from_str::<Value>(&replies.next().unwrap().unwrap()).unwrap();
    for _ in 0..4 {
        receive();
    }
    let live = receive();
    assert_eq!(live["tick"], 360);
    assert_eq!(live["lanes"][0]["manifest"]["carried"], 2);
    let mut send = |cmd: Value| {
        writeln!(child.stdin.as_mut().unwrap(), "{cmd}").unwrap();
        receive()
    };
    let fingerprint = json!({"op":"fingerprint"});
    let apply = json!({"op":"apply_dispatch"});
    let before = send(fingerprint.clone());
    assert_eq!(before["tick"], 360);
    // 836 bytes: 461 native (right_of_way defaults to true), u64-LE 11,
    // "dispatch.v1", u64-LE 348, then the 348-byte canonical module.
    assert_eq!(
        before["sections"]["initializer"],
        "9baeef50c9d80c9a5db3a4dce463918568836214b893ee12c6d6700204ee98db"
    );
    let guards = (10..60)
        .map(|n| format!("if delivered == {n} then return 1 end\n"))
        .collect::<String>();
    let slow = format!("--!strict\n{guards}return 1\n");
    for (body, reason) in [
        (slow.as_str(), "step budget"),
        ("--!nocheck\nreturn 1", "expected --!strict"),
        ("--!strict\nreturn false", "strict type check failed"),
        ("--!strict\nreturn os.clock()", "scalar DispatchV1"),
        ("--!strict\nlocal x = 1\nreturn x", "scalar DispatchV1"),
    ] {
        fs::write(&path, body).unwrap();
        let reply = send(apply.clone());
        assert_eq!(reply["result"], "error");
        let text = reply["error"].as_str().unwrap();
        assert!(
            text.contains("street.luau rejected") && text.contains(reason),
            "{text}"
        );
        assert_eq!(send(fingerprint.clone()), before);
    }
    fs::write(
        &path,
        "--!strict\nif request == 0 and delivered ~= 2 then return 99 end\nreturn 1\n",
    )
    .unwrap();
    assert_eq!(send(fingerprint.clone()), before);
    assert_eq!(send(apply), json!({"result":"applied"}));
    assert_eq!(send(json!({"op":"step","ticks":0})), live);
    let after = send(fingerprint);
    assert_ne!(
        after["sections"]["initializer"],
        before["sections"]["initializer"]
    );
    // A valid edit without Apply must not affect the real decision at 2,228.
    // Re-reading this rule would refuse the tick instead of sending one load.
    fs::write(&path, "--!strict\nreturn 99\n").unwrap();
    let next = send(json!({"op":"step","ticks":1868}));
    assert_eq!(next["tick"], 2228, "{next}");
    assert_eq!(next["supply"]["requests"][0]["delivered"], 2);
    assert_eq!(next["lanes"][0]["active"], 1);
    assert_eq!(next["supply"]["requests"][0]["unclaimed"], 1);
    fs::remove_file(&path).unwrap();
    assert_eq!(send(json!({"op":"step","ticks":1}))["tick"], 2229);
    assert_eq!(child.wait().unwrap().code(), Some(1)); // rejected edits
}

#[test]
#[ignore = "needs the strict checker (docs/testing.md)"]
fn typed_row_names_the_candidate_not_the_original_plan() {
    // Crew 0 first reserves two of five. Crew 1 skips the first request,
    // then sees the remainder at the same bin, not its starting stock.
    let dir = TempDir::new("dispatch-row");
    let script = dir.0.join("street.luau");
    fs::write(&script, "--!strict
if crew == 0 then return 2 end
if not last_eligible and request == 0 then return 0 end
if crew == 1 and capacity == 4 and request == 1 and source == 0 and target == 2 and free == 3 and unclaimed == 6 and delivered == 0 and last_eligible then return 3 end
return 99
").unwrap();
    let map = STREET.lines().next().unwrap();
    let supply = json!({"op":"supply","plan":{
        "crews":[{"home":"store","count":2},{"home":"store","count":4}],
        "stock":[{"site":"store","good":"grain","units":5}],
        "requests":[{"from":"store","to":"mill","good":"grain","units":7},
                    {"from":"store","to":"bakery","good":"grain","units":6}]
    }});
    fs::write(script.with_extension("jsonl"), format!("{map}\n{supply}\n")).unwrap();
    let out = draft(&script).output().unwrap();
    let replies = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success(),
        "{replies} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let live: Value = serde_json::from_str(replies.lines().last().unwrap()).unwrap();
    assert_eq!(live["lanes"][1]["active"], 3);
    assert_eq!(live["supply"]["requests"][1]["unclaimed"], 3);
}

#[test]
#[ignore = "needs the strict checker (docs/testing.md)"]
fn selecting_a_draft_never_runs_the_compiled_rule_on_failure() {
    let path = Path::new("tests/dispatch/working-street.luau");
    // Named, as a real checker may stand beside the tested engine.
    let dir = TempDir::new("missing-checker");
    let missing = dir.0.join("dispatch-check");
    let result = draft(path)
        .env("STRATEGY_DISPATCH_CHECK", &missing)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert_eq!(
        result.stderr,
        format!("working-street.luau rejected: checker unavailable: {REFERENCE:?}\n").as_bytes()
    );
    #[cfg(feature = "viewer")]
    for flag in ["--viewer", "--drive"] {
        let out = Command::new(ENGINE)
            .arg(flag)
            .arg(path)
            .env("STRATEGY_DISPATCH_CHECK", &missing)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, result.stderr);
    }

    for relative in ["", "dispatch-check", "./dispatch-check"] {
        let result = draft(path)
            .env("STRATEGY_DISPATCH_CHECK", relative)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        assert_eq!(
            result.stderr,
            format!("working-street.luau rejected: STRATEGY_DISPATCH_CHECK must be an absolute path: {REFERENCE:?}\n").as_bytes()
        );
    }

    let dir = TempDir::new("refused-dispatch");
    let script = dir.0.join("bad.luau");
    fs::write(&script, "--!strict\nreturn 99\n").unwrap();
    fs::write(
        script.with_extension("jsonl"),
        STREET.lines().take(4).collect::<Vec<_>>().join("\n"),
    )
    .unwrap();
    let out = draft(&script).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let replies = String::from_utf8(out.stdout).unwrap();
    assert_eq!(replies.lines().count(), 4);
    assert_eq!(
        replies.lines().last().unwrap(),
        r#"{"result":"error","error":"crew 0: load exceeds stock, demand or crew capacity"}"#
    );
}
