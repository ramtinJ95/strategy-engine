use serde_json::{Value, json};
use std::io::Write;
use std::process::{Child, Command, Stdio};

const ENGINE: &str = env!("CARGO_BIN_EXE_strategy-engine");
const SCENE: &str = include_str!("../scenes/terrace.jsonl");

fn engine() -> Child {
    Command::new(ENGINE)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn run(mut child: Child, input: &str, success: bool) -> Vec<Value> {
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.success(), success, "{output:?}");
    let replies: Vec<_> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), input.lines().count());
    replies
}

#[test]
fn parallel_sessions_have_no_shared_world_and_replay_exactly() {
    // All four sessions are alive and have the same object IDs at once.
    let mut sessions: Vec<_> = (0..4).map(|_| engine()).collect();
    for child in &mut sessions {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(SCENE.as_bytes())
            .unwrap();
    }
    let results: Vec<_> = sessions
        .into_iter()
        .enumerate()
        .map(|(index, mut child)| {
            if index % 2 == 0 {
                writeln!(
                    child.stdin.as_mut().unwrap(),
                    "{}",
                    json!({"op":"remove","id":"market"})
                )
                .unwrap();
            }
            writeln!(child.stdin.as_mut().unwrap(), "{}", json!({"op":"inspect"})).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap()
        })
        .collect();
    assert_eq!(results[0], results[2]);
    assert_eq!(results[1], results[3]);
    let last =
        |i: usize| serde_json::from_str::<Value>(results[i].lines().last().unwrap()).unwrap();
    assert_eq!(last(0)["paths"], json!({"mill":null, "bakery":null}));
    assert_eq!(last(1)["paths"]["bakery"].as_array().unwrap().len(), 5);
    assert_eq!(last(1)["paths"]["mill"].as_array().unwrap().len(), 3);
}

#[test]
fn invalid_command_fails_batch_but_next_command_still_observes_original_state() {
    let replies = run(
        engine(),
        r#"{"op":"site","id":"hall","center":[0,0],"size":[3,4],"door":"south"}
{"op":"inspect"}
{"op":"road","id":"main","points":[[-4,0],[4,0]]}
{"op":"site","id":"hall","center":[1,2],"size":[0,1]}
{"op":"reset","unexpected":true}
invalid json
{"op":"inspect"}
{"op":"reset"}
{"op":"inspect"}"#,
        false,
    );
    assert_eq!(replies[0]["result"], "applied");
    for reply in &replies[2..6] {
        assert_eq!(reply["result"], "error");
        assert!(!reply["error"].as_str().unwrap().is_empty());
    }
    assert_eq!(replies[1], replies[6]);
    assert_eq!(
        replies[8],
        json!({"result":"snapshot","roads":{},"sites":{},"paths":{}})
    );
}

#[test]
fn scene_preview_uses_inspected_paths_and_edits_reconnect() {
    let input = format!(
        "{}\n{}",
        SCENE.trim_end(),
        r#"{"op":"site","id":"fountain","center":[0,2],"size":[4,4]}
{"op":"inspect"}"#
    );
    let replies = run(engine(), &input, true);
    let preview = replies[5]["svg"].as_str().unwrap();
    assert_eq!(preview, include_str!("../scenes/terrace.svg").trim_end());
    assert_eq!(replies[7]["paths"]["bakery"].as_array().unwrap().len(), 3);
    assert_eq!(replies[4]["paths"]["mill"], replies[7]["paths"]["mill"]);
}
