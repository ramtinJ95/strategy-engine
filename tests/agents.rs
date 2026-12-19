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
fn travel_replays_in_isolation_and_follows_the_inspected_path() {
    let walk = include_str!("../scenes/walk.jsonl").trim_end();
    let input = format!("{walk}\n{{\"op\":\"inspect\"}}\n{{\"op\":\"step\",\"ticks\":600}}");
    let replies = run(engine(), &input, true);
    assert_eq!(replies, run(engine(), &input, true));
    let start = &replies[4];
    assert_eq!(start["result"], "motion");
    assert_eq!(start["tick"], 0);
    assert_eq!(replies[5]["distance"], 6.);
    let path = replies[6]["paths"]["bakery"].as_array().unwrap();
    let points = start["points"].as_array().unwrap();
    assert_eq!(points.len(), path.len() + 1);
    for (p, q) in points.iter().zip(path.iter().rev()) {
        assert_eq!(json!([p[0], p[2]]), *q);
    }
    assert_eq!(replies[7]["status"], "arrived");
    assert_eq!(replies[7]["position"], *points.last().unwrap());
    assert_eq!(replies[7]["tick"], 415);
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
fn pick_follows_the_hinge_through_the_actual_opening_on_all_four_sides() {
    let mut commands = Vec::new();
    for (door, yaw, target) in [
        ("south", 0, [0., 1.9]),
        ("east", 90, [1.9, 0.]),
        ("north", 180, [0., -1.9]),
        ("west", 270, [-1.9, 0.]),
    ] {
        for angle in [0, 90] {
            commands.push(json!({"op":"site","id":"hall","door":door,"center":[0,0],"size":[6,6],"door_angle":angle}).to_string());
            commands.push(json!({"op":"pick","camera":{"target":target,"yaw":yaw,"tilt":45,"span":9},"pixel":[480,300]}).to_string());
        }
    }
    for replies in run(engine(), &commands.join("\n"), true).as_chunks::<4>().0 {
        assert_eq!(replies[1]["part"], "door");
        assert_eq!(replies[3]["part"], "floor");
    }
}

#[test]
fn cutaways_are_validated_and_apply_to_one_view_only() {
    let replies = run(
        engine(),
        r#"{"op":"site","id":"hall","door":"west","size":[7,6],"center":[0,0]}
{"op":"site","id":"well","center":[7,0],"size":[2,2]}
{"op":"site","id":"shop","door":"east","size":[7,6],"center":[-9,0]}
{"op":"inspect"}
{"op":"pick","camera":{"tilt":76,"yaw":0},"pixel":[480,300],"cutaway":"hall"}
{"op":"pick","camera":{"tilt":76,"yaw":0},"pixel":[480,300]}
{"op":"pick","camera":{"tilt":76,"yaw":0},"pixel":[480,300],"cutaway":"shop"}
{"op":"capture","cutaway":"well"}
{"op":"pick","pixel":[480,300],"cutaway":"missing"}
{"op":"site","id":"hall","door":"west","size":[7,6],"center":[0,0],"door_angle":91}
{"op":"inspect"}"#,
        false,
    );
    assert_eq!(replies[4]["part"], "interior");
    assert_eq!(replies[5]["part"], "roof");
    assert_eq!(replies[6]["part"], "roof");
    for reply in &replies[7..9] {
        assert!(reply["error"].as_str().unwrap().contains("cutaway"));
    }
    assert_eq!(replies[9]["result"], "error");
    assert_eq!(replies[3], replies[10]);
}

#[test]
fn probes_are_read_only_and_invalid_queries_do_not_poison_the_stream() {
    let replies = run(
        engine(),
        r#"{"op":"site","id":"hall","center":[0,0],"size":[7,6],"door":"west","door_angle":90}
{"op":"inspect"}
{"op":"doorway","id":"hall","width":0.6,"height":1.8}
{"op":"sweep","from":[-5,1,0],"to":[-3,1,0],"size":[0.6,1.5,0.6]}
{"op":"shelter","at":[-3,0.55,0]}
{"op":"shelter","at":[-3,0.55,0],"drift":[1,0]}
{"op":"doorway","id":"missing","width":0.6,"height":1.8}
{"op":"sweep","from":[0,1,0],"to":[1,1,0],"size":[0,1,1]}
{"op":"shelter","at":[0,1,0],"drift":[11,0]}
{"op":"shelter","at":[0,1,0],"cutaway":"hall"}
{"op":"inspect"}"#,
        false,
    );
    assert_eq!(replies[2]["result"], "doorway");
    assert_eq!(replies[3], json!({"result":"sweep","hit":null}));
    assert_eq!(replies[4]["cover"]["part"], "roof");
    assert_eq!(replies[2]["vertical"], replies[4]["cover"]);
    assert_eq!(replies[5], json!({"result":"shelter","cover":null}));
    for rejected in &replies[6..10] {
        assert_eq!(rejected["result"], "error");
    }
    assert_eq!(replies[1], replies[10]);
}

fn decode_png(reply: &Value, size: [u32; 2]) -> Vec<u8> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Cursor;

    assert_eq!(reply["result"], "capture");
    assert!(!reply["backend"].as_str().unwrap().is_empty());
    let bytes = STANDARD
        .decode(reply["png_base64"].as_str().unwrap())
        .unwrap();
    let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgba).unwrap();
    assert_eq!([info.width, info.height], size);
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    rgba
}

#[test]
#[ignore = "requires a wgpu adapter; run explicitly on a graphics host"]
fn captures_show_the_walker_at_the_current_tick_and_clear_its_shadow() {
    let capture = json!({"op":"capture","camera":{"target":[0,0],"size":[320,224],"yaw":0,"span":10,"tilt":65}});
    let trial =
        json!({"op":"travel","route":{"points":[[-2,0],[2,0]]},"speed":2,"width":0.6,"height":1.8});
    let commands = [
        capture.clone(),
        trial,
        capture.clone(),
        json!({"op":"step","ticks":120}),
        capture.clone(),
        json!({"op":"step","ticks":0}),
        json!({"op":"clear_motion"}),
        capture,
    ]
    .map(|v| v.to_string())
    .join("\n");
    let replies = run(engine(), &commands, true);
    assert_eq!(replies[3], replies[5]);
    // Two ground triangles in each pass. The walker adds nine boxes,
    // uploaded once but drawn in both the light and camera passes.
    let bytes = 320 * 224 * 36 + 2048 * 2048 * 4 + 96 + 144 + 9 * 36 * 16;
    assert_eq!(
        replies[0]["stats"],
        json!({
            "draw_calls":2,"triangles":4,"scene_vertex_bytes":96,
            "dynamic_upload_bytes":144,"estimated_renderer_bytes":bytes
        })
    );
    assert_eq!(
        replies[2]["stats"],
        json!({
            "draw_calls":4,"triangles":220,"scene_vertex_bytes":96,
            "dynamic_upload_bytes":144+9*36*16,"estimated_renderer_bytes":bytes
        })
    );
    assert_eq!(replies[2]["stats"], replies[4]["stats"]);
    assert!(
        replies[0] == replies[7],
        "marker or shadow lingered after clear"
    );
    let [base, left, right] = [0, 2, 4].map(|i| decode_png(&replies[i], [320, 224]));
    for (pixels, x) in [(&left, 96), (&right, 224)] {
        let mut tunic = 0;
        let mut shadow = 0;
        for (i, p) in pixels.as_chunks::<4>().0.iter().enumerate() {
            let column = i % 320;
            if column.abs_diff(x) < 12 && p[2] > p[0].saturating_add(50) {
                tunic += 1;
            }
            if (x + 15..x + 48).contains(&column) && p[1].saturating_add(16) < base[i * 4 + 1] {
                shadow += 1;
            }
            if column.abs_diff(320 - x) < 12 {
                assert_eq!(p, &base[i * 4..i * 4 + 4]);
            }
        }
        assert!(
            tunic > 25 && shadow > 25,
            "missing body ({tunic}) or shadow ({shadow})"
        );
    }
}

#[test]
#[ignore = "requires a wgpu adapter; run explicitly on a graphics host"]
fn cutaway_keeps_the_roof_shadow_but_opening_the_door_admits_sun() {
    let plan: Value = serde_json::from_str(include_str!("../scenes/workshop.json")).unwrap();
    let camera = json!({"tilt":76,"yaw":0,"span":16,"size":[640,448]});
    let inside = json!({"op":"capture","camera":camera,"cutaway":"hall"});
    let input = [
        json!({"op":"map","plan":plan}),
        json!({"op":"capture","camera":camera}),
        inside.clone(),
        json!({"op":"capture","camera":camera}),
        json!({"op":"site","id":"hall","center":[0,0],"door":"west","size":[7,6],"roof_rise":2.3,"door_angle":0}),
        inside.clone(),
        json!({"op":"site","id":"hall","center":[0,0],"door":"west","size":[7,6],"roof_rise":0.5,"door_angle":0}),
        inside,
    ].map(|cmd|cmd.to_string()).join("\n");
    let replies = run(engine(), &input, true);
    assert_eq!(replies[2]["cutaway"], "hall");
    let counts = |i: usize| replies[i]["stats"]["triangles"].as_u64().unwrap();
    assert!(counts(1) > counts(2));
    assert_eq!(
        replies[1]["stats"]["estimated_renderer_bytes"],
        replies[2]["stats"]["estimated_renderer_bytes"]
    );
    assert!(
        replies[1]["png_base64"] == replies[3]["png_base64"],
        "cutaway leaked into the next capture"
    );
    let [roof, lifted, shut, low] = [1, 2, 5, 7].map(|i| decode_png(&replies[i], [640, 448]));
    assert!(roof != lifted, "cutaway did not change the colour pass");
    // At 40 px/m with yaw zero, x > 4 m is clear of every building part.
    // This strip must actually contain the roof's shadow: lowering the
    // physical ridge brightens the grass, lifting it for the camera does not.
    let mut brighter = 0;
    for y in 0..448 {
        for x in 481..640 {
            let i = (640 * y + x) * 4;
            assert_eq!(roof[i..i + 4], lifted[i..i + 4]);
            if low[i + 1] > shut[i + 1].saturating_add(20) {
                brighter += 1;
            }
        }
    }
    assert!(brighter > 100, "missing roof shadow: {brighter}");
    // A floorboard inside the west door, clear of the leaf and the rug.
    let board = (640 * 201 + 214) * 4;
    assert!(
        lifted[board] > shut[board].saturating_add(25),
        "no sun through the doorway"
    );
}

#[test]
#[ignore = "requires a wgpu adapter; run explicitly on a graphics host"]
fn capture_follows_rerouting_and_orbit_without_changing_the_world() {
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
    let [before, rotated, after] = [6, 7, 10].map(|i| decode_png(&replies[i], [321, 241]));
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
