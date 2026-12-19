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

#[test]
fn picking_uses_the_nearest_visible_site_not_the_ground_footprint() {
    let replies = run(
        engine(),
        r#"{"op":"site","id":"back","size":[4,4],"door":"south","center":[0,-6]}
{"op":"site","id":"front","size":[4,4],"door":"south","center":[0,0]}
{"op":"pick","camera":{"target":[0,-6],"tilt":30,"yaw":0},"pixel":[480,300]}
{"op":"pick","camera":{"target":[0,-6],"tilt":30,"yaw":180},"pixel":[480,300]}
{"op":"pick","pixel":[4,4]}
{"op":"pick","pixel":[960,300]}"#,
        false,
    );
    for reply in &replies[2..4] {
        assert_eq!(reply["result"], "pick");
        assert!((reply["ground"][1].as_f64().unwrap() + 6.).abs() < 1e-4);
    }
    assert_eq!(replies[2]["site"], "front");
    assert_eq!(replies[3]["site"], "back");
    assert_eq!(replies[4]["result"], "pick");
    assert_eq!(replies[4]["site"], Value::Null);
    assert_eq!(replies[5]["result"], "error");
}

#[test]
fn rejected_cameras_leave_the_layout_available_without_a_gpu() {
    let input = format!(
        "{}\n{}",
        SCENE.trim_end(),
        r#"{"op":"capture","camera":{"size":[128,0]}}
{"op":"capture","camera":{"size":[2049,128]}}
{"op":"capture","camera":{"span":0}}
{"op":"capture","camera":{"tilt":89}}
{"op":"capture","camera":{"target":[10001,0]}}
{"op":"capture","camera":{"fov":60}}
{"op":"inspect"}"#
    );
    let replies = run(engine(), &input, false);
    for reply in &replies[6..12] {
        assert_eq!(reply["result"], "error");
        assert!(
            reply["error"].as_str().unwrap().contains("camera")
                || reply["error"].as_str().unwrap().contains("fov")
        );
    }
    assert_eq!(replies[4], replies[12]);
}

#[test]
#[ignore = "requires a wgpu adapter; run explicitly on a graphics host"]
fn capture_follows_rerouting_and_orbit_without_changing_the_world() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Cursor;

    // The bakery detour is at x=-8.75, z=2. Aim there, not at a mock colour patch.
    // A non-aligned width exercises padding removal in the GPU readback.
    let capture = |yaw| {
        json!({"op":"capture","camera":{
            "target":[-8.75,2], "size":[321,241], "span":24, "tilt":73, "yaw":yaw
        }})
    };
    let mut input = SCENE.trim_end().to_owned();
    for command in [
        capture(0),
        capture(90),
        json!({"op":"inspect"}),
        json!({"op":"site","id":"fountain","center":[0,2],"size":[4,4]}),
        capture(0),
    ] {
        input.push('\n');
        input.push_str(&command.to_string());
    }
    let replies = run(engine(), &input, true);
    assert_eq!(replies[4], replies[8]);
    let decode = |index: usize| {
        let reply = &replies[index];
        assert_eq!(reply["result"], "capture");
        assert!(!reply["backend"].as_str().unwrap().is_empty());
        let bytes = STANDARD
            .decode(reply["png_base64"].as_str().unwrap())
            .unwrap();
        let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgba).unwrap();
        assert_eq!(
            (info.width, info.height, info.color_type),
            (321, 241, png::ColorType::Rgba)
        );
        assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        rgba
    };
    let before = decode(6);
    let rotated = decode(7);
    let after = decode(10);
    assert!(
        before
            .iter()
            .zip(&rotated)
            .filter(|(a, b)| a.abs_diff(**b) > 40)
            .count()
            > 1000
    );
    let middle = (120 * 321 + 160) * 4;
    for pixels in [&before, &rotated] {
        assert!(
            pixels[middle] > pixels[middle + 1],
            "expected warm dirt at the target"
        );
    }
    assert!(
        after[middle] < after[middle + 1],
        "expected grass where the detour used to be"
    );
}
