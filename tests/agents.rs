mod common;

use serde_json::{Value, json};
use std::io::Write;
use std::process::{Child, Command, Stdio};

const ENGINE: &str = env!("CARGO_BIN_EXE_strategy-engine");
const SCENE: &str = include_str!("../scenes/terrace.jsonl");

#[path = "agents/candidate_impact.rs"]
mod candidate_impact;
#[path = "agents/candidate_route.rs"]
mod candidate_route;
#[path = "agents/closure.rs"]
mod closure;
#[path = "agents/fingerprint_plan.rs"]
mod fingerprint_plan;
#[cfg(feature = "viewer")]
#[path = "agents/off_camera.rs"]
mod off_camera;
#[path = "agents/open_hall.rs"]
mod open_hall;
#[path = "agents/rain.rs"]
mod rain;
#[path = "agents/readiness.rs"]
mod readiness;
#[path = "agents/stacked.rs"]
mod stacked;
#[path = "agents/weather.rs"]
mod weather;
#[path = "agents/working_street.rs"]
mod working_street;

fn engine() -> Child {
    Command::new(ENGINE)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

// Keep the wire bytes, including line endings, rather than reserializing JSON.
fn transcript(input: &str, exit: i32) -> String {
    transcript_from(engine(), input, exit)
}

fn transcript_from(mut child: Child, input: &str, exit: i32) -> String {
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(exit));
    let replies = String::from_utf8(output.stdout).unwrap();
    assert_eq!(replies.lines().count(), input.lines().count());
    replies
}

fn run(mut child: Child, input: &str, success: bool) -> Vec<Value> {
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    if output.status.success() != success {
        let errors = output
            .stdout
            .split(|b| *b == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .filter_map(|reply| reply["error"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        panic!(
            "unexpected {}: {errors:?} {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let replies: Vec<_> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), input.lines().count());
    replies
}

#[test]
fn pose_reads_preserve_motion_traffic_and_fingerprint_bytes() {
    let step = "{\"op\":\"step\",\"ticks\":1}\n";
    let pose = "{\"op\":\"pose\",\"id\":0}\n";
    let ridge = include_str!("../scenes/ridge.jsonl").trim_end();
    let solo =
        r#"{"op":"travel","route":{"points":[[0,0],[2,0]]},"speed":2,"width":0.6,"height":1.8}"#;
    for (scene, end) in [(ridge, "{\"op\":\"fingerprint\"}\n"), (solo, "")] {
        let input = format!("{scene}\n{}{end}", step.repeat(16));
        let clean = transcript(&input, 0);
        let interleaved = input.replace(step, &format!("{step}{pose}{pose}"));
        let observed = transcript(&interleaved, 0);
        let mut lines = observed.split_inclusive('\n');
        for (cmd, expected) in input.split_inclusive('\n').zip(clean.split_inclusive('\n')) {
            assert_eq!(lines.next(), Some(expected), "{cmd}");
            if cmd == step {
                let first = lines.next().unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(first).unwrap()["result"],
                    "pose"
                );
                assert_eq!(lines.next(), Some(first));
            }
        }
        assert!(lines.next().is_none());
    }
}

#[test]
fn lane_distance_replay_is_pure_and_worker_independent() {
    let read = "{\"op\":\"lane_distance\"}\n";
    let once = distance_replay("1", read);
    assert!(once == distance_replay("4", read));
    let twice = distance_replay("1", &read.repeat(2));
    let (reads, others): (Vec<_>, Vec<_>) = twice
        .split_inclusive('\n')
        .partition(|r| r.starts_with(r#"{"result":"lane_distance","#));
    assert_eq!(reads.len(), 2);
    assert_eq!(reads[0], reads[1]);
    assert!(once.contains(reads[0]));
    let reply: Value = serde_json::from_str(reads[0]).unwrap();
    assert_eq!(reply["tick"], 128);
    assert_eq!(reply["lanes_um"][0], 13_600_002);
    assert!(others.concat() == distance_replay("1", ""));
}

#[test]
#[ignore = "offscreen traffic capture; requires a wgpu adapter"]
fn lane_distance_is_independent_of_drawing() {
    let read = "{\"op\":\"lane_distance\"}\n";
    let drawn = distance_replay("1", &format!("{{\"op\":\"capture\"}}\n{read}"));
    let other: String = drawn
        .split_inclusive('\n')
        .filter(|r| !r.starts_with(r#"{"result":"capture","#))
        .collect();
    assert!(other == distance_replay("1", read));
}

fn distance_replay(workers: &str, extra: &str) -> String {
    let scene = include_str!("../scenes/avenues.jsonl");
    let step = r#"{"op":"step","ticks":128}"#;
    let fp = r#"{"op":"fingerprint"}"#;
    let input = format!("{scene}{step}\n{fp}\n{extra}{fp}\n{step}\n{fp}\n");
    worker_replay(workers, &input)
}

#[test]
fn surface_distance_matches_across_workers() {
    let scene = include_str!("../scenes/avenues.jsonl");
    let input = format!(
        r#"{scene}{{"op":"track_distance"}}
{{"op":"step","ticks":128}}
{{"op":"fingerprint"}}
{{"op":"surface_distance"}}
{{"op":"fingerprint"}}
"#
    );
    let serial = worker_replay("1", &input);
    assert!(serial == worker_replay("4", &input));
    let mut lines = serial.lines().rev();
    let after = lines.next().unwrap();
    let d: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(d["total_um"], 870_400_128);
    assert_eq!(after, lines.next().unwrap());
}

fn worker_replay(workers: &str, input: &str) -> String {
    let mut child = Command::new(ENGINE)
        .env("STRATEGY_WORKERS", workers)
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
    assert!(out.status.success());
    let bytes = String::from_utf8(out.stdout).unwrap();
    assert_eq!(bytes.lines().count(), input.lines().count());
    bytes
}

fn parallel_avenues(prefix: &str, environment: Value) -> (Value, Value) {
    let mut input = format!("{prefix}{}", include_str!("../scenes/avenues.jsonl"));
    for _ in 0..8 {
        input.push_str("{\"op\":\"step_census\",\"ticks\":16}\n");
    }
    input.push_str("{\"op\":\"inspect\"}\n{\"op\":\"fingerprint\"}\n{\"op\":\"pose\",\"id\":0}\n");
    let sample = |limit: u64| {
        let child = Command::new(ENGINE)
            .env("STRATEGY_WORKERS", limit.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut replies = run(child, &input, true);
        let pose = replies.pop().unwrap();
        assert_eq!(pose["result"], "pose");
        let fp = replies.pop().unwrap();
        assert_eq!(fp["tick"], 128);
        assert_eq!(replies.pop().unwrap()["environment"], environment);
        // One thread can drain every district. Require the configured pool
        // and partition, not a particular distribution of work among threads.
        for (i, census) in replies.last_chunk::<8>().unwrap().iter().enumerate() {
            assert_eq!(census["tick"], 16 * (i + 1));
            assert_eq!(census["districts"], 64);
            assert_eq!(census["worker_limit"], limit);
            assert!((1..=limit).contains(&census["workers_last_tick"].as_u64().unwrap()));
        }
        (fp, pose)
    };
    let serial = sample(1);
    let parallel = sample(4);
    assert_eq!(serial, parallel);
    serial
}

#[test]
fn fingerprint_matches_across_worker_counts_on_parallel_avenues() {
    let serial = parallel_avenues("", Value::Null);
    // Non-supply trials encode the same absent custody table.
    assert_eq!(
        serial.0["sections"]["custody"],
        "a7420917070f82426acd20e583397dbd82bedbbd4e874b95234521f2162939ad"
    );
}

#[test]
fn overlong_input_is_one_error_then_the_session_continues() {
    const LIMIT: usize = 2 << 20;
    let reset = r#"{"op":"reset"}"#;
    let exact = format!("{reset}{}", " ".repeat(LIMIT - reset.len()));
    // All four lines would decode. Never execute a valid prefix of an
    // overlong command, or treat the discarded tail as a fresh command.
    let input = format!("{exact}\r\n{exact} \n{exact}{}\n{reset}", " ".repeat(LIMIT));
    let applied = "{\"result\":\"applied\"}\n";
    let refused = "{\"result\":\"error\",\"error\":\"input line exceeds 2 MiB\"}\n";
    assert_eq!(
        transcript(&input, 1),
        format!("{applied}{refused}{refused}{applied}")
    );
}

#[test]
fn progression_is_independent_of_the_avenue_worker_count() {
    parallel_avenues(
        "{\"op\":\"map\",\"plan\":{\"sites\":{},\"environment\":{\"progression\":{\"rate\":901}}}}\n",
        json!({"minute":752,"progression":{"rate":901,"remainder":128}}),
    );
}

#[test]
fn malformed_resident_queries_keep_their_argument_errors() {
    let input = include_str!("traces/resident-queries.jsonl");
    let replies = run(engine(), input, false);
    // Fingerprint has no arguments; custody accepts an unsigned cursor.
    assert_eq!(
        replies[3]["error"],
        "unknown field `unexpected`, there are no fields"
    );
    assert_eq!(
        replies[4]["error"],
        r#"invalid type: string "wrong", expected usize"#
    );
    assert_eq!(
        replies[5]["error"],
        "invalid value: integer `-1`, expected u64"
    );
    // The first array decodes and reaches the session, the second fails on since.
    assert_eq!(replies[6]["error"], "start a supply trial first");
    assert_eq!(
        replies[7]["error"],
        r#"invalid type: string "bad", expected u64"#
    );
    assert_eq!(replies[0], replies[9]);
}

#[test]
fn fingerprint_is_unsupported_without_resident_traffic() {
    let replies = run(
        engine(),
        r#"{"op":"fingerprint"}
{"op":"travel","route":{"points":[[0,0],[1,1]]},"speed":2,"width":0.6,"height":1.8}
{"op":"fingerprint"}
{"op":"step","ticks":0}"#,
        false,
    );
    for i in [0, 2] {
        assert!(
            replies[i]["error"]
                .as_str()
                .unwrap()
                .contains("unsupported")
        );
    }
    assert_eq!(replies[1]["result"], "motion");
    assert_eq!(replies[1], replies[3]);
}

#[test]
fn forest_generation_replays_identically_across_worker_counts() {
    let generate = |workers: &str| {
        let out = Command::new(ENGINE)
            .env("STRATEGY_WORKERS", workers)
            .stdin(std::fs::File::open("scenes/forest.jsonl").unwrap())
            .output()
            .unwrap();
        assert!(out.status.success());
        out.stdout
    };
    let serial = generate("1");
    assert!(!serial.is_empty());
    assert!(serial == generate("1"));
    assert!(serial == generate("4"));
}

#[test]
fn daylight_string_minutes_leave_a_running_trial_and_plan_intact() {
    // The wire decoder rejects the string before Session::execute. Keep the
    // same process alive and observe both the saved plan and the trial.
    let scene = include_str!("../scenes/ridge.jsonl");
    let read = r#"{"op":"inspect"}
{"op":"fingerprint"}"#;
    for edit in [
        r#"{"op":"set_time","minute":"600"}"#,
        r#"{"op":"map","plan":{"sites":{},"environment":{"minute":"600"}}}"#,
    ] {
        let input = format!(
            r#"{scene}{{"op":"step","ticks":120}}
{read}
{edit}
{read}
{{"op":"step","ticks":1}}"#
        );
        let replies = run(engine(), &input, false);
        let r = &replies[scene.lines().count()..];
        assert_eq!(r[0]["status"], "running");
        assert_eq!(r[2]["tick"], 120);
        assert!(r[3]["error"].is_string());
        assert_eq!(r[1..3], r[4..6]);
        assert_eq!(r[6]["tick"], 121);
    }
}

#[test]
fn daylight_edits_keep_the_trial_routes_and_rain_probes() {
    let obs = r#"{"op":"step","ticks":0}
{"op":"route","from":"bakery","to":"mill"}
{"op":"shelter","at":[-6,1,-4],"drift":[0.3,0.2]}
{"op":"doorway","id":"bakery","width":0.6,"height":1.8}
{"op":"inspect"}"#;
    let input = format!(
        r#"{SCENE}{{"op":"site","id":"bakery","center":[-6,-6],"size":[7,5],"door":"south","door_angle":90}}
{{"op":"traffic","flows":[{{"from":"bakery","to":"mill","count":5,"interval_ticks":24}}]}}
{{"op":"step","ticks":120}}
{obs}
{{"op":"set_time","minute":600}}
{obs}
{{"op":"set_time","minute":1440}}
{{"op":"map","plan":{{"sites":{{}},"environment":{{"minute":1440}}}}}}
{obs}
{{"op":"set_time","minute":1320}}
{obs}
{{"op":"set_time","minute":720}}
{obs}
{{"op":"step","ticks":1}}"#
    );
    let replies = run(engine(), &input, false);
    let r = &replies[SCENE.lines().count() + 3..];
    assert_eq!(r[0]["status"], "running");
    assert_eq!(r[2]["cover"]["part"], "roof");
    assert_eq!(r[3]["vertical"]["part"], "roof");
    assert_eq!(&r[..4], &r[6..10]);
    let mut changed = r[4].clone();
    assert!(changed.get("environment").is_none());
    changed["environment"] = json!({"minute":600});
    assert_eq!(r[10], changed);
    for failure in &r[11..13] {
        assert!(failure["error"].is_string());
    }
    assert_eq!(&r[6..11], &r[13..18]);
    assert_eq!(&r[..4], &r[19..23]);
    changed["environment"] = json!({"minute":1320});
    assert_eq!(r[23], changed);
    assert_eq!(&r[..5], &r[25..30]);
    assert_eq!(r[30]["tick"], 121);
}

#[test]
#[ignore = "resident daylight replay; requires a wgpu adapter"]
fn captures_show_replayable_daylight_without_advancing_a_trial() {
    let input = format!(
        "{}{}",
        include_str!("../scenes/walk.jsonl"),
        r#"{"op":"capture"}
{"op":"set_time","minute":600}
{"op":"capture"}
{"op":"set_time","minute":1020}
{"op":"capture"}
{"op":"set_time","minute":1320}
{"op":"capture"}
{"op":"step","ticks":0}
{"op":"set_time","minute":720}
{"op":"capture"}"#
    );
    let replies = run(engine(), &input, true);
    assert!(replies == run(engine(), &input, true));
    let r = &replies[replies.len() - 11..];
    assert_eq!(r[0], r[8]);
    assert!(r[1] == r[10]);
    assert_ne!(r[1]["png_base64"].as_str().unwrap(), "");
    for i in [3, 5, 7] {
        assert!(r[i - 2]["png_base64"] != r[i]["png_base64"]);
        for key in [
            "scene_vertex_bytes",
            "scene_index_bytes",
            "last_upload",
            "estimated_renderer_bytes",
        ] {
            assert_eq!(r[1]["stats"][key], r[i]["stats"][key]);
        }
        assert_eq!(r[i]["stats"]["dynamic_upload_bytes"], 2 * 240 + 32);
    }
}

#[test]
#[ignore = "resident traffic replay; requires a wgpu adapter"]
fn captures_show_daylight_without_changing_traffic_or_fingerprints() {
    let (generate, traffic) = include_str!("../scenes/town.jsonl")
        .trim()
        .split_once('\n')
        .unwrap();
    let step = r#"{"op":"step","ticks":60}"#;
    let fingerprint = r#"{"op":"fingerprint"}"#;
    let capture = r#"{"op":"capture","camera":{"span":84,"size":[480,300]}}"#;
    for minute in [600, 720, 840] {
        let time = json!({"op":"set_time","minute":minute});
        let start = format!("{generate}\n{time}\n{traffic}");
        let plain = format!("{step}\n{fingerprint}");
        let drawn = format!("{step}\n{capture}\n{fingerprint}");
        let a = transcript(&format!("{start}\n{plain}\n{plain}"), 0);
        let b = transcript(&format!("{start}\n{drawn}\n{drawn}"), 0);
        let (images, replies): (Vec<_>, Vec<_>) = b
            .split_inclusive('\n')
            .partition(|line| line.starts_with(r#"{"result":"capture","#));
        assert_eq!(images.len(), 2);
        assert!(a == replies.concat(), "traffic changed at minute {minute}");
        for (tick, image) in [60, 120].into_iter().zip(images) {
            let advance = json!({"op":"step","ticks":tick});
            let fresh = transcript(&format!("{start}\n{advance}\n{capture}"), 0);
            assert!(fresh.ends_with(image), "{minute} at tick {tick}");
        }
    }
}

#[test]
#[ignore = "resident progression replay; requires a wgpu adapter"]
fn captures_show_progression_without_consuming_ticks() {
    let start = include_str!("progression.jsonl");
    let step = r#"{"op":"step","ticks":4}"#;
    let read = "{\"op\":\"inspect\"}\n{\"op\":\"fingerprint\"}\n";
    let capture = r#"{"op":"capture","camera":{"span":36,"size":[480,300]}}"#;
    let before = format!("{start}{step}\n{read}");
    let after = format!("{step}\n{read}");
    let plain = transcript(&format!("{before}{after}"), 0);
    let drawn = transcript(&format!("{before}{capture}\n{after}"), 0);
    let (images, other): (Vec<_>, Vec<_>) = drawn
        .split_inclusive('\n')
        .partition(|line| line.starts_with(r#"{"result":"capture","#));
    assert_eq!(images.len(), 1);
    assert_eq!(plain, other.concat());
    let fresh = transcript(&format!("{start}{step}\n{capture}"), 0);
    assert!(fresh.ends_with(images[0]));
}

#[test]
fn daylight_schema_bounds_saved_and_command_minutes() {
    let schema = json!(strategy_engine::Command::schema());
    let set_time = schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cmd| cmd["properties"]["op"]["const"] == "set_time")
        .unwrap();
    for minute in [
        &schema["$defs"]["Environment"]["properties"]["minute"],
        &set_time["properties"]["minute"],
    ] {
        assert_eq!(minute["type"], "integer");
        assert_eq!(minute["minimum"], 0);
        assert_eq!(minute["maximum"], 1439);
    }
}

#[test]
fn saved_daylight_is_validated_and_reset_restores_noon() {
    use strategy_engine::{Command, Session};
    let mut session = Session::default();
    let apply = |s: &mut Session, value| {
        s.execute(serde_json::from_value(value).unwrap()).unwrap();
    };
    let plan = |s: &Session| serde_json::to_string(&s.world).unwrap();
    let original = plan(&session);
    apply(&mut session, json!({"op":"set_time","minute":840}));
    let saved = plan(&session);
    assert_ne!(saved, original);
    apply(&mut session, json!({"op":"reset"}));
    assert_eq!(original, plan(&session));
    let input: Value = serde_json::from_str(&saved).unwrap();
    apply(&mut session, json!({"op":"map","plan":input}));
    assert_eq!(saved, plan(&session));
    assert!(session.execute(Command::SetTime { minute: 1440 }).is_err());
    assert_eq!(saved, plan(&session));
    assert!(serde_json::from_value::<Command>(json!({"op":"set_time"})).is_err());
    apply(
        &mut session,
        json!({"op":"map","plan":{"sites":{},"environment":{}}}),
    );
    assert_eq!(original, plan(&session));
    apply(&mut session, json!({"op":"set_time","minute":600}));
    apply(&mut session, json!({"op":"map","plan":{"sites":{}}}));
    assert_eq!(original, plan(&session));

    for minute in [0, 599, 841, 1020, 1320, 1439] {
        apply(&mut session, json!({"op":"set_time","minute":minute}));
        let saved: Value = serde_json::from_str(&plan(&session)).unwrap();
        assert_eq!(saved["environment"]["minute"], minute);
        apply(&mut session, json!({"op":"reset"}));
        assert_eq!(plan(&session), original);
        apply(&mut session, json!({"op":"map","plan":saved}));
        assert_eq!(session.world.environment.minute(), minute);
    }
    for minute in [
        json!(-1),
        json!(600.5),
        json!("600"),
        json!(1440),
        json!(65536),
    ] {
        for cmd in [
            json!({"op":"set_time","minute":minute}),
            json!({"op":"map","plan":{"sites":{},"environment":{"minute":minute}}}),
        ] {
            assert!(serde_json::from_value::<Command>(cmd).is_err());
        }
    }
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
                for id in ["watch-gate1", "fountain"] {
                    writeln!(
                        child.stdin.as_mut().unwrap(),
                        "{}",
                        json!({"op":"remove","id":id})
                    )
                    .unwrap();
                }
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
    // A defended layout never strands a building, so remove the gate and
    // the fountain rather than the only road.
    assert!(last(0)["sites"].get("watch-gate1").is_none());
    assert!(last(1)["sites"].get("watch-gate1").is_some());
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
    let n = SCENE.lines().count();
    let preview = replies[n - 1]["svg"].as_str().unwrap();
    assert_eq!(preview, include_str!("../scenes/terrace.svg").trim_end());
    assert_eq!(
        replies[n + 1]["paths"]["bakery"].as_array().unwrap().len(),
        3
    );
    assert_eq!(
        replies[n - 2]["paths"]["mill"],
        replies[n + 1]["paths"]["mill"]
    );
}

#[test]
fn stacked_boulders_pick_walk_restore_and_reject_atomically() {
    use strategy_engine::Session;
    let commands: Vec<Value> = include_str!("../scenes/stacked-props.jsonl")
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let [map, inspect, pick, reveal, ground, deck, sweep] = commands.as_slice() else {
        unreachable!()
    };
    let mut s = Session::default();
    let mut send = |v: &Value| {
        s.execute(serde_json::from_value(v.clone()).unwrap())
            .map(|r| serde_json::to_value(r).unwrap())
    };
    send(map).unwrap();
    let original = send(inspect).unwrap();
    assert_eq!(
        original["site_supports"],
        json!({
            "low":{"level":"ground","elevation":0.0},"high":{"level":"pass","elevation":5.0},
            "beside":{"level":"ground","elevation":0.0}
        })
    );
    // This ray starts beyond the deck on the ground side, but at y=5.5.
    let hit = send(sweep).unwrap();
    assert_eq!(hit["hit"]["site"], "high");
    for (id, level, ray, walk) in [
        ("low", "ground", reveal, ground),
        ("high", "pass", pick, deck),
    ] {
        let picked = send(ray).unwrap();
        assert_eq!(picked["site"], id);
        assert_eq!(picked["level"], level);
        // Centre ray, yaw 0: at either the deck or the bare ground
        // behind the boulder, Z advances by (height - 2.5) cot(80°).
        let height = if level == "pass" { 5. } else { 0. };
        let z = 2.75 + (height - 2.5) / 80_f64.to_radians().tan();
        assert_eq!(picked["elevation"], height);
        assert!((picked["ground"][1].as_f64().unwrap() - z).abs() < 1e-12);
        let blocked = send(walk).unwrap();
        assert_eq!(blocked["status"], "blocked");
        assert_eq!(blocked["hit"]["site"], id);
        assert_eq!(blocked["hit"]["level"], level);
        send(&json!({"op":"remove","id":id})).unwrap();
        assert_eq!(send(walk).unwrap()["status"], "arrived");
        if id == "high" {
            // Low is back under the cap. The same ray must stop on the
            // now bare deck, not select the boulder through the rock.
            let bare = send(pick).unwrap();
            assert!(bare["site"].is_null());
            assert_eq!(bare["level"], "pass");
            assert_eq!(bare["terrain"], "span");
        }
        let mut replace = original["sites"][id].clone();
        replace["op"] = json!("site");
        replace["id"] = json!(id);
        send(&replace).unwrap();
        assert_eq!(send(inspect).unwrap(), original);
    }
    let plan =
        json!({"sites":original["sites"],"spans":original["spans"],"roads":original["roads"]});
    send(&json!({"op":"reset"})).unwrap();
    send(&json!({"op":"map","plan":plan})).unwrap();
    assert_eq!(send(inspect).unwrap(), original);
    let mut travel = ground.clone();
    travel["op"] = json!("travel");
    send(&travel).unwrap();
    for (edit, reason) in [
        (
            json!({"op":"map","plan":{"spans":original["spans"],"sites":{
                "low":{"center":[0,0],"size":[3,3],"door":"east","level":"ground","wall_height":2.6,"roof_rise":0.5}
            }}}),
            "ground crossing",
        ),
        (
            json!({"op":"site","id":"low","center":[2.75,2.75],"size":[3,3],"door":"east","level":"pass"}),
            "not supported yet",
        ),
        (
            json!({"op":"site","id":"low","center":[4,0],"size":[3,3],"prop":"boulder","level":"ground"}),
            "walls",
        ),
        (
            json!({"op":"site","id":"low","center":[0,0],"size":[3,3],"prop":"boulder","level":"ground"}),
            "ground crossing",
        ),
        (
            json!({"op":"site","id":"low","center":[2.75,2.75],"size":[3,3],"prop":"boulder","level":"pass"}),
            "clearance",
        ),
        (
            json!({"op":"site","id":"low","center":[17,0],"size":[3,3],"prop":"boulder","level":"pass"}),
            "entirely",
        ),
        (
            json!({"op":"relief","plan":{"seed":73,"side":96,"peak":14,"half_pass":10}}),
            "relief",
        ),
    ] {
        let err = send(&edit).unwrap_err();
        assert!(err.contains("site ") && err.contains(reason), "{err}");
    }
    let step = json!({"op":"step","ticks":1});
    let control = run(
        engine(),
        &format!("{map}\n{travel}\n{inspect}\n{step}"),
        true,
    );
    assert_eq!(control[2], original);
    assert_eq!(send(inspect).unwrap(), control[2]);
    assert_eq!(control[3]["tick"], 1);
    assert_eq!(send(&step).unwrap(), control[3]);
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
    let n = SCENE.lines().count();
    for reply in &replies[n..n + 6] {
        assert_eq!(reply["result"], "error");
        assert!(
            reply["error"].as_str().unwrap().contains("camera")
                || reply["error"].as_str().unwrap().contains("fov")
        );
    }
    assert_eq!(replies[n - 2], replies[n + 6]);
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
fn windmill_hub_has_one_location_for_picking_shelter_and_collision() {
    let replies = run(
        engine(),
        r#"{"op":"site","id":"a","center":[0,0],"size":[6,6],"door":"west","roof_rise":2,"landmark":"sails"}
{"op":"pick","camera":{"target":[0,3.61],"target_y":7.58,"yaw":0},"pixel":[480,300]}
{"op":"pick","camera":{"target":[0,3.61],"target_y":7.58,"yaw":0},"pixel":[480,300],"cutaway":"a"}
{"op":"sweep","from":[0,7.58,5],"to":[0,7.58,3.61],"size":[0.05,0.05,0.05]}
{"op":"shelter","at":[0,7,3.61]}
{"op":"site","id":"a","center":[0,0],"size":[6,6],"door":"north","roof_rise":2,"landmark":"sails"}
{"op":"shelter","at":[0,7,3.61]}
{"op":"shelter","at":[-3.61,7,0]}"#,
        true,
    );
    assert_eq!(replies[1]["part"], "roof");
    assert_eq!(replies[2]["part"], "floor");
    assert_eq!(replies[3]["hit"]["part"], "roof");
    assert_eq!(replies[4]["cover"]["part"], "roof");
    // The gap between the diagonal spars must stay clear all the
    // way up to the underside of the hub, in both orientations.
    for i in [4, 7] {
        let distance = replies[i]["cover"]["distance"].as_f64().unwrap();
        assert!((distance - 0.335).abs() < 0.0001, "{distance}");
    }
    assert!(replies[6]["cover"].is_null());
    assert_eq!(replies[7]["cover"]["part"], "roof");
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

#[cfg(feature = "viewer")]
mod drive {
    use super::*;

    /// Draw calls of the reply's last image; a reply must count them.
    fn draws(frame: &Value) -> u64 {
        frame["stats"]["draw_calls"].as_u64().unwrap()
    }

    fn drive(map: &str) -> Child {
        viewer(&[map])
    }

    pub(super) fn viewer_command(args: &[&str]) -> Command {
        let mut cmd = Command::new(ENGINE);
        cmd.arg("--drive")
            .env_remove("STRATEGY_DRIVE_SIZE")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        cmd
    }

    fn viewer(args: &[&str]) -> Child {
        viewer_command(args).spawn().unwrap()
    }

    #[cfg(not(feature = "luau-dispatch"))]
    #[test]
    fn selecting_luau_names_the_missing_feature_before_opening_a_scene() {
        for flag in ["--drive", "--viewer"] {
            let out = Command::new(ENGINE)
                .args([flag, "tests/dispatch/working-street.luau"])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1));
            assert!(out.stdout.is_empty());
            assert_eq!(
                out.stderr,
                b"selecting a .luau draft requires the luau-dispatch feature\n"
            );
        }
    }

    #[test]
    fn profile_streaming_schema_is_optional_and_counts_paints() {
        let out = viewer_command(&["--schema"]).output().unwrap();
        assert!(out.status.success());
        let schema: Value = serde_json::from_slice(&out.stdout).unwrap();
        let defs = &schema["$defs"];
        let sample = &defs["ProfileSample"];
        assert!(
            !sample["required"]
                .as_array()
                .unwrap()
                .contains(&json!("streaming"))
        );
        assert_eq!(
            sample["properties"]["streaming"]["$ref"],
            "#/$defs/Streaming"
        );
        let props = &defs["Streaming"]["properties"];
        for field in [
            "held_paints",
            "pending_paints",
            "oldest_missing_paints",
            "published",
            "evicted",
            "discarded",
            "reloaded",
        ] {
            assert_eq!(props[field]["format"], "uint64");
        }
        assert_eq!(props["pending"]["type"], json!(["array", "null"]));
        assert_eq!(props["pending"]["minItems"], 2);
        assert_eq!(props["pending"]["maxItems"], 2);
    }

    #[test]
    fn profile_read_schema_names_the_step_subset_and_gpu_fields() {
        let out = viewer_command(&["--schema"]).output().unwrap();
        assert!(out.status.success());
        let schema: Value = serde_json::from_slice(&out.stdout).unwrap();
        let defs = &schema["$defs"];
        let read = defs["ProfileReply"]["anyOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["properties"]["result"]["const"] == "profile_read")
            .unwrap();
        assert_eq!(
            read["properties"]["samples"]["items"]["$ref"],
            "#/$defs/ProfileSample"
        );
        let sample = &defs["ProfileSample"];
        assert_eq!(
            read["properties"]["initial_geometry_bytes"]["type"],
            "integer"
        );
        assert!(
            !read["required"]
                .as_array()
                .unwrap()
                .contains(&json!("initial_geometry_bytes"))
        );
        assert_eq!(
            read["properties"]["initial_geometry_bytes"]["format"],
            "uint64"
        );
        assert_eq!(
            sample["properties"]["upload_bytes"]["$ref"],
            "#/$defs/UploadBytes"
        );
        let uploads = &defs["UploadBytes"];
        assert!(
            sample["required"]
                .as_array()
                .unwrap()
                .contains(&json!("upload_bytes"))
        );
        assert_eq!(
            uploads["required"],
            json!(["static_scene", "dynamic", "region_pages", "ui"])
        );
        for field in ["static_scene", "dynamic", "region_pages", "ui"] {
            assert_eq!(uploads["properties"][field]["format"], "uint64");
        }
        let step = &sample["properties"]["step_ns"];
        assert_eq!(step["type"], "integer");
        assert!(
            sample["required"]
                .as_array()
                .unwrap()
                .contains(&json!("step_ns"))
        );
        assert!(
            step["description"]
                .as_str()
                .unwrap()
                .contains("Subset of update_ns")
        );
        assert_eq!(
            read["properties"]["gpu"]["anyOf"][0]["$ref"],
            "#/$defs/Probes"
        );
        assert_eq!(
            defs["ProfileSample"]["properties"]["gpu"]["anyOf"][0]["$ref"],
            "#/$defs/GpuSample"
        );
        assert!(
            defs["GpuSample"]["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["properties"]["status"]["const"] == "ready"
                    && s["properties"]["ui_ns"]["type"] == "number")
        );
        assert_eq!(
            defs["Sampler"]["properties"]["late_dropped"]["type"],
            "integer"
        );
    }

    #[test]
    #[ignore = "offscreen delayed UI probe; requires a wgpu adapter"]
    fn profile_read_joins_the_submitting_paint_and_matches_gpu_status() {
        let cmd = viewer_command(&["--compact", "scenes/shift.jsonl"])
            .env("STRATEGY_GPU_PROBES", "1")
            .spawn()
            .unwrap();
        let replies = run(
            cmd,
            r#"{"op":"profile_start"}
{"op":"advance","frames":6}
{"op":"profile_read","after":7}
{"op":"gpu_status"}
{"op":"advance","frames":6}
{"op":"profile_read","after":7}
{"op":"gpu_status"}"#,
            true,
        );
        assert_eq!(replies[0]["serial"], 2);
        for i in [2, 5] {
            assert_eq!(replies[i]["gpu"], replies[i + 1]["gpu"]);
            assert_eq!(replies[i]["samples"][0]["serial"], 8);
        }
        let first = &replies[2]["samples"][0]["gpu"];
        let later = replies[5]["samples"].as_array().unwrap();
        assert_eq!(later.len(), 7);
        let gpu = &replies[6]["gpu"];
        if gpu["status"] == "unsupported" {
            assert_eq!(first, &json!({"status":"unsupported"}));
            assert!(later.iter().all(|s| &s["gpu"] == first));
            return;
        }
        assert_eq!(gpu["status"], "enabled");
        assert_eq!(first, &json!({"status":"pending"}));
        assert_eq!(replies[3]["gpu"]["pending"], 1);
        assert_eq!(later[0]["gpu"]["status"], "ready");
        assert!(later[0]["gpu"]["ui_ns"].as_f64().unwrap() > 0.);
        assert!(
            later[1..]
                .iter()
                .all(|s| s["gpu"] == json!({"status":"not_sampled"}))
        );
        assert_eq!(gpu["completed"], 1);
        assert_eq!(gpu["pending"], 0);
        assert_eq!(gpu["late_dropped"], 0);
    }

    #[test]
    fn gpu_status_flag_is_checked_before_opening_a_scene() {
        let out = viewer_command(&["missing.jsonl"])
            .env("STRATEGY_GPU_PROBES", "true")
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("STRATEGY_GPU_PROBES must be 0 or 1")
        );
    }

    #[test]
    #[ignore = "offscreen GPU probes; requires a wgpu adapter"]
    fn gpu_status_is_opt_in_and_does_not_change_frames_or_pixels() {
        let replay = |flag: Option<&str>| {
            let mut cmd = viewer_command(&["--compact", "scenes/town.jsonl"]);
            if let Some(flag) = flag {
                cmd.env("STRATEGY_GPU_PROBES", flag);
            } else {
                cmd.env_remove("STRATEGY_GPU_PROBES");
            }
            run(
                cmd.spawn().unwrap(),
                r#"{"op":"observe"}
{"op":"advance","frames":62}
{"op":"gpu_status"}
{"op":"gpu_status"}
{"op":"observe"}
{"op":"capture"}"#,
                true,
            )
        };
        let off = replay(None);
        assert!(
            off == replay(Some("0")),
            "unset must match explicit opt-out"
        );
        let on = replay(Some("1"));
        assert_eq!(off[2]["gpu"], json!({"status":"disabled"}));
        for frames in [&off, &on] {
            assert_eq!(frames[2], frames[3]);
            let mut read = frames[2].clone();
            read.as_object_mut().unwrap().remove("gpu").unwrap();
            read.as_object_mut().unwrap().remove("passes").unwrap();
            read.as_object_mut().unwrap().remove("msaa").unwrap();
            read.as_object_mut().unwrap().remove("drawn").unwrap();
            assert_eq!(read, frames[1]);
            assert_eq!(read, frames[4]);
        }
        for i in [0, 1, 4, 5] {
            assert!(on[i].get("gpu").is_none());
            assert!(on[i] == off[i], "different frame {i}");
        }
        assert!(on[5]["png_base64"].is_string());
        let gpu = &on[2]["gpu"];
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        if !adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            assert_eq!(gpu, &json!({"status":"unsupported"}));
        } else {
            assert_eq!(gpu["status"], "enabled");
            assert_eq!(gpu["paints"], 64);
            assert_eq!(gpu["submitted"], 8);
            assert_eq!(gpu["completed"], 7);
            assert_eq!(gpu["pending"], 1);
            for key in ["dropped", "invalid", "map_errors", "poll_errors"] {
                assert_eq!(gpu[key], 0);
            }
        }
    }

    #[test]
    fn invalid_drive_rate_is_rejected_before_opening_a_scene() {
        for rate in ["", "-1", "0", "3", "1001", "60.5", "no"] {
            let out = viewer_command(&["missing.jsonl"])
                .env("STRATEGY_DRIVE_HZ", rate)
                .output()
                .unwrap();
            assert!(!out.status.success());
            assert!(out.stdout.is_empty());
            assert!(String::from_utf8_lossy(&out.stderr).contains("STRATEGY_DRIVE_HZ"));
        }
    }

    #[test]
    fn invalid_drive_size_is_rejected_before_opening_a_scene() {
        for size in [
            "",
            "1280",
            "x720",
            "1280x",
            "1280X720",
            "1280x720x2",
            " 1280x720",
            "+1280x720",
            "1280x+720",
            "0790x590",
            "790x0590",
            "1280x720.0",
            "4294967296x720",
            "789x720",
            "1280x589",
            "2561x1440",
            "2560x1441",
        ] {
            let out = viewer_command(&["missing.jsonl"])
                .env("STRATEGY_DRIVE_SIZE", size)
                .output()
                .unwrap();
            assert!(!out.status.success(), "{size}");
            assert!(out.stdout.is_empty());
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(
                    "STRATEGY_DRIVE_SIZE must be WxH with width 790..=2560 and height 590..=1440"
                ),
                "{size}"
            );
        }
    }

    #[test]
    #[ignore = "offscreen display size; requires a wgpu adapter"]
    fn drive_size_controls_layout_input_and_capture() {
        let child = viewer_command(&["--compact", "scenes/courtyard.json"])
            .env("STRATEGY_DRIVE_SIZE", "2560x1440")
            .spawn()
            .unwrap();
        let replies = run(
            child,
            r#"{"op":"click","label":"To mill"}
{"op":"capture"}
{"op":"drag","from":[1988,340],"to":[1988,340]}
{"op":"scroll","at":[2559,1439],"delta":10}
{"op":"drag","from":[2558,1439],"to":[2559,1439]}
{"op":"drag","from":[0,0],"to":[2560,1]}
{"op":"scroll","at":[0,1440],"delta":10}"#,
            false,
        );
        for r in &replies[..5] {
            assert_eq!(r["size"], json!([2560, 1440]));
            assert_eq!(r["viewport"], json!([[244.0, 0.0], [2560.0, 1440.0]]));
            assert_eq!(r["camera"]["size"], json!([2316, 1440]));
        }
        assert_eq!(replies[0]["motion"]["status"], "moving");
        let rgba = decode_png(&replies[1], [2560, 1440]);
        // A stale egui screen descriptor clips the right half to clear black.
        assert_ne!(&rgba[rgba.len() - 4..], &[0, 0, 0, 255]);
        assert_ne!(replies[1]["selected"], "mill");
        assert_eq!(replies[2]["editor_error"], Value::Null);
        assert_eq!(replies[2]["selected"], "mill");
        for r in &replies[5..] {
            assert_eq!(r["error"], "pixel outside the viewer");
        }

        let odd = viewer_command(&["--compact", "scenes/courtyard.json"])
            .env("STRATEGY_DRIVE_SIZE", "1287x905")
            .spawn()
            .unwrap();
        let frame = &run(odd, r#"{"op":"capture"}"#, true)[0];
        assert_eq!(frame["camera"]["size"], json!([1043, 905]));
        // 5,148 bytes per row, before padding to wgpu's 256-byte alignment.
        let rgba = decode_png(frame, [1287, 905]);
        assert_ne!(&rgba[rgba.len() - 4..], &[0, 0, 0, 255]);

        let small = viewer_command(&["scenes/courtyard.json"])
            .env("STRATEGY_DRIVE_SIZE", "790x590")
            .spawn()
            .unwrap();
        let replies = run(
            small,
            r#"{"op":"observe"}
{"op":"drag","from":[790,0],"to":[0,0]}
{"op":"scroll","at":[0,590],"delta":10}"#,
            false,
        );
        assert_eq!(replies[0]["size"], json!([790, 590]));
        assert_eq!(replies[0]["camera"]["size"], json!([546, 590]));
        for r in &replies[1..] {
            assert_eq!(r["error"], "pixel outside the viewer");
        }
    }

    #[test]
    #[ignore = "offscreen display rates; requires a wgpu adapter"]
    fn compact_viewer_frames_follow_display_rate_not_paint_count() {
        let session = concat!(
            include_str!("../scenes/shift.jsonl"),
            r#"{"op":"step","ticks":120}"#
        );
        let mut expected = run(engine(), session, true).pop().unwrap();
        assert_eq!(expected["tick"], 120);
        expected.as_object_mut().unwrap().remove("result");

        // 144 and 59 Hz also leave a remainder after a tick fires.
        let mut reference: Option<[Vec<u8>; 2]> = None;
        for hz in [30, 60, 120, 144, 59] {
            let child = viewer_command(&["--compact", "scenes/shift.jsonl"])
                .env("STRATEGY_DRIVE_HZ", hz.to_string())
                .spawn()
                .unwrap();
            let mut input = String::from("{\"op\":\"key\",\"key\":\"P\"}\n");
            input.push_str(&"{\"op\":\"advance\",\"frames\":1}\n".repeat(2 * hz));
            input.push_str(
                r#"{"op":"inspect"}
{"op":"key","key":"P"}
{"op":"advance","frames":3}
{"op":"capture"}
{"op":"key","key":"P"}
"#,
            );
            // At 120 the first walker is still under the bakery roof.
            // Resume for a second so the next capture shows the departure.
            input.push_str(&format!(
                "{{\"op\":\"advance\",\"frames\":{hz}}}\n{{\"op\":\"capture\"}}"
            ));
            let replies = run(child, &input, true);
            for (frame, f) in replies[..=2 * hz].iter().enumerate() {
                assert_eq!(f["frame"], frame);
                assert_eq!(
                    f["census"]["tick"],
                    frame * 60 / hz,
                    "{hz} Hz, frame {frame}"
                );
            }
            let [inspect, _, paused, first, _, _, last] = &replies[2 * hz + 1..] else {
                panic!("unexpected shift reply count");
            };
            assert_eq!(inspect["traffic"], expected);
            assert_eq!(paused["playing"], false);
            assert_eq!(paused["census"]["tick"], 120);
            let scenes = [(120, first), (180, last)].map(|(tick, capture)| {
                assert_eq!(capture["census"]["tick"], tick);
                // Compare the rendered viewport, not sidebar text or animations.
                decode_png(capture, [1160, 740])
                    .as_chunks::<{ 1160 * 4 }>()
                    .0
                    .iter()
                    .flat_map(|row| &row[244 * 4..])
                    .copied()
                    .collect::<Vec<_>>()
            });
            assert!(scenes[0] != scenes[1], "{hz} Hz: frozen viewport");
            if let Some(baseline) = &reference {
                for (i, tick) in [120, 180].into_iter().enumerate() {
                    assert!(scenes[i] == baseline[i], "{hz} Hz: viewport at tick {tick}");
                }
            } else {
                reference = Some(scenes);
            }
        }
    }

    #[test]
    #[ignore = "offscreen terminal playback; requires a wgpu adapter"]
    fn compact_viewer_frames_stop_on_the_first_of_two_due_ticks() {
        let child = viewer_command(&["--compact", "scenes/walk.jsonl"])
            .env("STRATEGY_DRIVE_HZ", "30")
            .spawn()
            .unwrap();
        let frames = run(
            child,
            r#"{"op":"key","key":"P","hold":117}
{"op":"advance","frames":1}
{"op":"advance","frames":2}"#,
            true,
        );
        assert_eq!(frames[0]["motion"]["tick"], 414);
        assert_eq!(frames[1]["motion"]["tick"], 415);
        assert_eq!(frames[1]["motion"]["status"], "arrived");
        assert_eq!(frames[1]["playing"], true);
        assert_eq!(frames[1]["motion"], frames[2]["motion"]);
    }

    #[test]
    #[ignore = "offscreen inspection; requires a wgpu adapter"]
    fn compact_viewer_frames_reject_fingerprint_and_custody_trace_without_changing_the_trial() {
        let replies = run(
            viewer(&["--compact", "scenes/production.jsonl"]),
            r#"{"op":"inspect"}
{"op":"fingerprint"}
{"op":"inspect"}
{"op":"custody_trace"}
{"op":"inspect"}"#,
            false,
        );
        assert_eq!(replies[0]["traffic"]["tick"], 0);
        for (i, query) in [(1, "fingerprint"), (3, "custody trace")] {
            assert_eq!(replies[i]["result"], "error");
            assert_eq!(
                replies[i]["error"],
                format!("{query} unsupported outside a resident session")
            );
            assert_eq!(replies[0], replies[i + 1]);
        }
    }

    #[test]
    #[ignore = "offscreen compact and full inspections; requires a wgpu adapter"]
    fn compact_viewer_frames_keep_controls_and_inspect_the_same_tick() {
        let frames = run(
            viewer(&["--compact", "scenes/town.jsonl"]),
            include_str!("traces/compact.jsonl"),
            true,
        );
        assert_eq!(frames[0]["census"]["tick"], 0);
        assert_eq!(frames[1]["census"]["tick"], 1);
        let compact = &frames[2];
        let full = &frames[3];
        assert_eq!(compact, &frames[4]);
        for frame in [compact, full] {
            assert!(!frame.as_object().unwrap().contains_key("saved"));
        }
        assert!(compact.get("world").is_none() && compact.get("traffic").is_none());
        assert!(full.get("census").is_none());
        assert_eq!(compact["census"]["total"], 8192);
        assert_eq!(full["traffic"]["agents"].as_array().unwrap().len(), 8192);
        assert_eq!(compact["census"]["tick"], full["traffic"]["tick"]);
        assert_eq!(compact["selected_site"], full["world"]["sites"]["bakery"]);
        assert_eq!(
            compact["site_count"],
            full["world"]["sites"].as_object().unwrap().len()
        );
        for key in [
            "stats",
            "selected",
            "camera",
            "frame",
            "playing",
            "labels",
            "editor_error",
        ] {
            assert_eq!(compact[key], full[key], "{key}");
        }
        assert!(serde_json::to_vec(compact).unwrap().len() < 8192);
    }

    #[test]
    fn viewer_actions_have_a_separate_schema_without_a_device() {
        let out = Command::new(ENGINE)
            .args(["--drive", "--schema"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let schema: Value = serde_json::from_slice(&out.stdout).unwrap();
        let actions = schema["oneOf"].as_array().unwrap();
        for op in ["click", "replay_state"] {
            assert!(
                actions.iter().any(|a| a["properties"]["op"]["const"] == op),
                "missing {op} in --drive --schema"
            );
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn replay_the_complete_viewer_and_check_composited_pixels() {
        let frames = run(
            drive("scenes/courtyard.json"),
            include_str!("traces/courtyard.jsonl"),
            true,
        );
        for f in &frames {
            assert_eq!(f["result"], "frame");
            assert!(f["editor_error"].is_null());
            assert_eq!(f["world"], frames[0]["world"]);
        }
        assert_eq!(frames[2]["motion"]["tick"], 0);
        assert_eq!(frames[4]["motion"]["tick"], 124);
        assert_eq!(frames[5]["playing"], false);
        assert_eq!(frames[6]["motion"]["tick"], 125);
        let mid = &frames[12];
        assert_eq!(mid["profiler"], true);
        assert_eq!(mid["cutaway"], "mill");
        assert_eq!(mid["motion"]["tick"], 324);
        // The fountain's water is drawn in the water pass, over its basin.
        assert!(draws(mid) <= 22);
        assert_eq!(mid["motion"], frames[11]["motion"], "capture advanced time");
        let end = frames.last().unwrap();
        assert_eq!(end["motion"]["status"], "arrived");
        assert_eq!(end["motion"]["tick"], 649);
        assert_eq!(end["playing"], true);
        assert_eq!(end["camera"]["target"], json!([12., 0.]));
        assert_eq!(end["camera"]["tilt"], 74.);
        assert!((end["camera"]["yaw"].as_f64().unwrap() - 89.).abs() < 3.);
        // Find the selected row where the sidebar laid it out this frame.
        let mill = mid["labels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l[0] == "mill")
            .expect("mill row on screen")[1][1]
            .as_f64()
            .unwrap() as usize;
        let mid = decode_png(mid, [1160, 740]);
        let end = decode_png(end, [1160, 740]);
        // The gold selected site, green F4 history and the blue figure at
        // the bend then inside the mill must actually be in the PNG.
        let count =
            |image: &[u8], x: usize, y: usize, w: usize, h: usize, test: fn(u8, u8, u8) -> bool| {
                (y..y + h)
                    .map(|row| {
                        (x..x + w)
                            .filter(|col| {
                                let i = (row * 1160 + col) * 4;
                                test(image[i], image[i + 1], image[i + 2])
                            })
                            .count()
                    })
                    .sum::<usize>()
            };
        assert!(
            count(&mid, 100, mill - 7, 100, 15, |r, g, b| r > 200
                && g > 160
                && b < 155)
                > 1000
        );
        assert!(
            count(&mid, 890, 555, 230, 18, |r, g, b| g > 150
                && b > 130
                && r < 140)
                > 1200
        );
        let blue = |r: u8, _g: u8, b: u8| b > r.saturating_add(50);
        assert!(count(&mid, 654, 278, 45, 58, blue) > 10);
        assert!(count(&end, 665, 163, 75, 90, blue) > 25);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn dragging_the_fountain_in_the_viewport_shortens_the_walk() {
        let replies = run(
            drive("scenes/courtyard.json"),
            include_str!("traces/settlement.jsonl"),
            true,
        );
        for reply in &replies {
            assert!(reply["cutaway"].is_null());
            assert!(reply["editor_error"].is_null());
            assert_eq!(reply["camera"], replies[0]["camera"]);
        }
        assert_eq!(replies[5]["motion"]["status"], "arrived");
        assert_eq!(replies[5]["motion"]["tick"], 649);
        assert_eq!(replies[6]["selected"], "fountain");
        assert!(replies[6]["motion"].is_null());
        // At settlement zoom the same point should change from the
        // fountain's teal water, blended over its stone floor, to the new
        // road through the centre of town.
        let [before, after] = [4, 11].map(|i| decode_png(&replies[i], [1160, 740]));
        let sample = (370 * 1160 + 730) * 4;
        assert!(before[sample + 1] > before[sample]);
        assert!(after[sample] > after[sample + 2]);
        let end = replies.last().unwrap();
        assert!(
            end["world"]["sites"]["fountain"]["center"][1]
                .as_f64()
                .unwrap()
                < -5.9
        );
        assert_eq!(end["motion"]["status"], "arrived");
        assert_eq!(end["motion"]["tick"], 570);
        assert_eq!(end["motion"]["distance"], 19.);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn the_bakery_needs_fuel_before_the_last_two_loaves() {
        let frames = run(
            drive("scenes/production.jsonl"),
            include_str!("traces/production.jsonl"),
            true,
        );
        assert!(frames.iter().all(|f| f["editor_error"].is_null()));
        let shots: Vec<_> = frames
            .iter()
            .filter(|f| f["png_base64"].is_string())
            .map(|f| &f["traffic"])
            .collect();
        assert_eq!(shots[0]["supply"]["production"][0]["due"], 864);
        assert_eq!(shots[1]["supply"]["production"][1]["due"], 2679);
        assert_eq!(shots[2]["status"], "shortage");
        assert!(shots[3]["supply"]["production"][1]["due"].is_u64());
        assert_eq!(shots[4]["status"], "complete");
        assert_eq!(shots[4]["supply"]["requests"][2]["delivered"], 4);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn the_viewer_shows_the_right_of_way_handoff() {
        let frames = run(
            drive("scenes/crossing.jsonl"),
            include_str!("traces/crossing.jsonl"),
            true,
        );
        assert!(frames.iter().all(|f| f["editor_error"].is_null()));
        assert_eq!(frames[2]["traffic"]["lanes"][1]["yield_to"], 0);
        assert_eq!(frames[4]["traffic"]["lanes"][0]["yield_to"], 1);
        assert!(
            frames[4]["labels"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v[0] == "Waiting for convoy 2")
        );
        assert_eq!(frames[8]["traffic"]["status"], "complete");
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn refill_the_mill_and_finish_the_missing_delivery() {
        let frames = run(
            drive("scenes/supply.jsonl"),
            include_str!("traces/supply.jsonl"),
            true,
        );
        assert!(frames.iter().all(|f| f["editor_error"].is_null()));
        let frames: Vec<_> = frames
            .iter()
            .filter(|f| f["png_base64"].is_string())
            .map(|f| &f["traffic"])
            .collect();
        assert_eq!(frames[0]["lanes"][0]["delivery"]["request"], 1);
        assert_eq!(frames[0]["lanes"][0]["manifest"]["carried"], 3);
        assert_eq!(frames[1]["status"], "shortage");
        assert_eq!(frames[1]["supply"]["requests"][0]["unclaimed"], 1);
        assert_eq!(frames[2]["status"], "complete");
        assert_eq!(frames[2]["supply"]["requests"][0]["delivered"], 2);
        assert_eq!(frames[2]["supply"]["requests"][1]["delivered"], 5);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn hold_then_choose_the_ridge_without_restarting_the_clock() {
        let f = run(
            drive("scenes/diversion.jsonl"),
            include_str!("traces/diversion.jsonl"),
            true,
        );
        assert!(f.iter().all(|r| r["editor_error"].is_null()));
        assert_eq!(f[0]["traffic"]["lanes"][0]["held"], true);
        assert_eq!(f[2]["traffic"]["lanes"][0]["forecast"]["distance"], 35.);
        assert_eq!(f[4]["traffic"]["tick"], 280);
        assert_eq!(
            f[4]["traffic"]["agents"][0]["position"],
            f[0]["traffic"]["agents"][0]["position"]
        );
        assert_eq!(f[9]["traffic"]["agents"][0]["position"][2], -6.);
        assert_eq!(f[9]["traffic"]["lanes"][0]["manifest"]["carried"], 4);
        assert_eq!(f[11]["traffic"]["status"], "complete");
        assert_eq!(f[11]["traffic"]["lanes"][0]["manifest"]["delivered"], 4);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn return_leg_removes_packs_from_the_render_batch() {
        let frames = run(
            drive("scenes/shuttle.jsonl"),
            include_str!("traces/shuttle.jsonl"),
            true,
        );
        assert!(frames.iter().all(|f| f["editor_error"].is_null()));
        let shots: Vec<_> = frames
            .iter()
            .filter(|f| f["png_base64"].is_string())
            .collect();
        let triangles = |i: usize| shots[i]["stats"]["triangles"].as_u64().unwrap();
        assert_eq!(shots[1]["traffic"]["lanes"][0]["returning"], true);
        // Four crates and their chest harnesses, in colour and shadow.
        assert_eq!(triangles(0), triangles(1) + 4 * 264);
        assert_eq!(triangles(0), triangles(2));
        assert_eq!(shots[3]["traffic"]["lanes"][0]["manifest"]["delivered"], 12);
        assert_eq!(shots[3]["traffic"]["status"], "complete");
        assert_eq!(shots[3]["playing"], true);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn playback_keeps_running_after_the_last_worker_arrives() {
        let f = run(
            drive("scenes/shift.jsonl"),
            include_str!("traces/shift.jsonl"),
            true,
        );
        assert!(f.iter().all(|r| r["editor_error"].is_null()));
        assert_eq!(f[1]["traffic"]["work"]["preparing"], 6);
        assert_eq!(f[3]["traffic"]["arrived"], 12);
        assert_eq!(f[3]["traffic"]["work"]["working"], 8);
        assert_eq!(f[3]["playing"], true);
        assert_eq!(f[5]["traffic"]["status"], "complete");
        assert_eq!(f[5]["traffic"]["work"]["units_done"], 84);
        assert_eq!(f[5]["playing"], true);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn fifty_walkers_share_two_draws_and_leave_no_stale_instances() {
        let f = run(
            drive("scenes/highroad.json"),
            include_str!("traces/highroad.jsonl"),
            true,
        );
        assert!(f.iter().all(|r| r["editor_error"].is_null()));
        let mid = &f[5];
        assert!(mid["motion"].is_null());
        assert_eq!(mid["traffic"]["tick"], 1560);
        let agents = mid["traffic"]["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 50);
        assert!(agents.iter().all(|a| a["position"].is_array()));
        // The well's water is drawn in the water pass, over its shaft.
        assert!(draws(mid) <= 18);
        // Everyone has arrived and is gone, and a nudge of the zoom draws the
        // view again: a colour and a shadow draw were all the walkers cost.
        let [end, empty] = [&f[9], f.last().unwrap()];
        assert!((1..=draws(mid)).contains(&draws(empty)));
        assert!(draws(mid) - draws(empty) <= 2);
        assert_eq!(mid["stats"]["dynamic_upload_bytes"], 2 * 240 + 50 * 32);
        assert_eq!(end["traffic"]["arrived"], 50);
        assert_eq!(end["traffic"]["status"], "complete");
        assert_eq!(end["playing"], true);
        // Boots and trousers stay dark across the different tunic dyes.
        let dark_cloth = |frame: &Value| {
            let rgba = decode_png(frame, [1160, 740]);
            (110..430)
                .flat_map(|y| (445..944).map(move |x| (y * 1160 + x) * 4))
                .filter(|&i| rgba[i] < 85 && rgba[i + 1] < 73 && rgba[i + 2] < 66)
                .count()
        };
        assert!(dark_cloth(mid) > dark_cloth(end) + 600);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn shifting_the_crossing_reroutes_the_pin_and_the_next_walker() {
        let f = run(
            drive("scenes/hillside.json"),
            include_str!("traces/stairs.jsonl"),
            true,
        );
        assert_eq!(f[2]["editor_error"], "stairs too close to fountain");
        for field in ["world", "motion", "comparison"] {
            assert_eq!(f[2][field], f[1][field]);
        }
        let moved = &f[4];
        let x = moved["world"]["terrace"]["stair_x"].as_f64().unwrap();
        assert!((x - 9.).abs() < 0.02);
        assert!(moved["motion"].is_null());
        assert!(moved["editor_error"].is_null());
        assert_eq!(moved["comparison"]["baseline"]["tick"], 1078);
        assert_eq!(moved["comparison"]["current"]["tick"], 1213);
        let climb = &f[9];
        assert_eq!(climb["motion"]["position"][0], x);
        assert!(climb["comparison"].is_null());
        let rgba = decode_png(climb, [1160, 740]);
        let blue = (308..343)
            .flat_map(|y| (884..908).map(move |x| (y * 1160 + x) * 4))
            .filter(|&i| rgba[i + 2] > rgba[i].saturating_add(50))
            .count();
        assert!(blue > 10, "walker not visible on moved staircase");
        let end = &f.last().unwrap()["motion"];
        assert_eq!(end["status"], "arrived");
        assert_eq!(end["tick"], moved["comparison"]["current"]["tick"]);
    }

    #[test]
    #[ignore = "offscreen stair ascent; requires a wgpu adapter"]
    fn captures_show_the_walker_switching_to_the_named_span() {
        let frames = run(
            drive("scenes/ridge.jsonl"),
            include_str!("traces/climb.jsonl"),
            true,
        );
        assert!(frames.iter().all(|f| f["editor_error"].is_null()));
        assert_eq!(frames[4]["motion"]["level"], "ground");
        let mid = &frames[7];
        assert!(mid["camera"]["span"].as_f64().unwrap() > 54.);
        assert_eq!(mid["motion"]["level"], "ridge");
        assert_eq!(mid["motion"]["tick"], 1400);
        assert_eq!(mid["motion"]["position"][0], -7.);
        let pixels = decode_png(mid, [1160, 740]);
        let blue = (560..594)
            .flat_map(|y| (680..702).map(move |x| (y * 1160 + x) * 4))
            .filter(|&i| pixels[i + 2] > pixels[i].saturating_add(35))
            .count();
        assert!(blue > 10, "missing walker on the lower treads");
        let end = &frames.last().unwrap()["motion"];
        assert_eq!(end["level"], "ridge");
        assert_eq!(end["status"], "arrived");
        assert_eq!(end["tick"], 2131);
    }

    #[test]
    #[ignore = "offscreen road controls; requires a wgpu adapter"]
    fn captures_show_road_levels_without_changing_the_id_sent_to_avoid() {
        let frames = run(
            drive("scenes/ridge.jsonl"),
            r#"{"op":"observe"}
{"op":"click","label":"Hold convoy"}
{"op":"click","label":"Avoid ascent · ridge"}
"#,
            true,
        );
        let roads = &frames[0]["world"]["roads"];
        for (id, level) in [("approach", "ground"), ("ascent", "ridge")] {
            assert_eq!(roads[id]["level"], level);
            let name = format!("{id} · {level}");
            assert!(
                frames[0]["labels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|l| l[0] == name)
            );
        }
        assert_eq!(
            frames[2]["editor_error"],
            "no road connection from west to east"
        );
        assert_eq!(frames[2]["world"]["roads"], *roads);
    }

    #[test]
    #[ignore = "offscreen selection brackets; requires a wgpu adapter"]
    fn captures_show_selection_brackets_on_the_selected_support() {
        let frames = run(
            drive("scenes/underpass-house.jsonl"),
            r#"{"op":"drag","from":[762,319],"to":[762,319]}
{"op":"capture"}
{"op":"click","label":"Reveal tunnel: pass"}
{"op":"drag","from":[865,350],"to":[865,350]}
{"op":"capture"}"#,
            true,
        );
        assert!(frames.iter().all(|f| f["editor_error"].is_null()));
        assert_eq!(frames[1]["selected"], "high");
        assert_eq!(frames[4]["selected"], "low");
        assert_eq!(frames[4]["cutaway"], "pass");

        // View centre (702,370), 916/44 px/m, yaw -22°, tilt 50.48°.
        // Project each plot corner plus 0.23 m: half extents 1.73 and
        // 2.73 m. Lifting a corner 7 m moves it up 92.73 pixels.
        let check = |frame: &Value, corners: [(usize, usize); 4], on_deck: bool| {
            let pixels = decode_png(frame, [1160, 740]);
            for (x, ground) in corners {
                for (y, expected) in [(ground, !on_deck), (ground - 93, on_deck)] {
                    let gold = (y - 5..=y + 5)
                        .flat_map(|j| (x - 5..=x + 5).map(move |i| (1160 * j + i) * 4))
                        .filter(|&i| {
                            pixels[i] > 232
                                && pixels[i + 1].abs_diff(204) < 14
                                && pixels[i + 2].abs_diff(120) < 14
                        })
                        .count();
                    assert_eq!(gold >= 5, expected, "gold at {x},{y}: {gold}");
                }
            }
        };
        check(
            &frames[1],
            [(715, 405), (742, 457), (782, 384), (809, 436)],
            true,
        );
        check(
            &frames[4],
            [(794, 363), (837, 445), (900, 330), (942, 412)],
            false,
        );
    }

    #[test]
    #[ignore = "offscreen ridge cutaway; requires a wgpu adapter"]
    fn captures_show_both_walkers_when_only_the_tunnel_cap_is_lifted() {
        check_crossing("scenes/ridge.jsonl", "ridge", "");
        check_crossing("scenes/grade.jsonl", "pass", "");
        // Orbit to look along the turned passage, clear of the near shoulder.
        let orbit = r#"{"op":"key","key":"Q","hold":43}
{"op":"advance","frames":60}
"#;
        check_crossing("scenes/turned-ridge.jsonl", "ridge", orbit);
        check_crossing("scenes/turned-grade.jsonl", "pass", orbit);
    }

    fn check_crossing(scene: &str, span: &str, orbit: &str) {
        let trace = include_str!("traces/ridge.jsonl").replace("ridge", span);
        let frames = run(drive(scene), &format!("{orbit}{trace}"), true);
        assert!(frames.iter().all(|f| f["editor_error"].is_null()));
        let frames = &frames[orbit.lines().count()..];
        let lifted = &frames[5];
        assert_eq!(lifted["traffic"]["tick"], 360);
        assert_eq!(lifted["cutaway"], span);
        assert_eq!(lifted["traffic"], frames[6]["traffic"]);
        assert!(frames[6]["cutaway"].is_null());
        assert_eq!(frames.last().unwrap()["traffic"]["arrived"], 2);
        let full = &frames[0]["stats"]["last_static"];
        let cut = &lifted["stats"]["last_static"];
        assert_eq!(cut["shadow"], full["shadow"]);
        assert!(cut["camera"].as_u64().unwrap() < full["camera"].as_u64().unwrap());
        let pixels = decode_png(lifted, [1160, 740]);
        // Same x, five metres apart in height. Look for the dark boots
        // and trousers, including the pair in the cap's shadow.
        for top in [276, 342] {
            let mut dark = 0;
            for y in top..top + 30 {
                for x in 690..714 {
                    let i = (1160 * y + x) * 4;
                    dark += usize::from(pixels[i] < 85 && pixels[i + 1] < 73 && pixels[i + 2] < 66);
                }
            }
            assert!(dark > 10, "missing walker at row {top}: {dark}");
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn hillside_walker_is_visible_on_the_flight_before_focus_moves_uphill() {
        let frames = run(
            drive("scenes/hillside.json"),
            include_str!("traces/hillside.jsonl"),
            true,
        );
        assert!(
            frames
                .iter()
                .all(|f| f["editor_error"].is_null() && f["cutaway"].is_null())
        );
        let climb = &frames[3];
        assert_eq!(climb["motion"]["tick"], 620);
        let p = &climb["motion"]["position"];
        assert_eq!(p[0], 2.);
        assert!((2.38..2.56).contains(&p[1].as_f64().unwrap()));
        assert_eq!(p[2], 1.5);
        let rgba = decode_png(climb, [1160, 740]);
        let mut blue = 0;
        let mut stone = 0;
        for y in 326..382 {
            for x in 738..766 {
                let i = (y * 1160 + x) * 4;
                let [r, g, b] = [rgba[i], rgba[i + 1], rgba[i + 2]];
                blue += usize::from(b > r.saturating_add(50));
                stone += usize::from(r > 160 && r > g && g > b);
            }
        }
        assert!(blue > 10 && stone > 500, "walker {blue}, stairs {stone}");
        let end = frames.last().unwrap();
        assert_eq!(end["motion"]["status"], "arrived");
        assert_eq!(end["motion"]["tick"], 1078);
        assert_eq!(end["camera"]["target"], json!([11., -8.]));
        assert_eq!(end["camera"]["target_y"], 2.88);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn roof_kits_change_the_silhouette_and_restore_the_exact_scene() {
        let f = run(
            drive("scenes/hillside.json"),
            include_str!("traces/landmarks.jsonl"),
            true,
        );
        assert!(
            f.iter()
                .all(|r| r["editor_error"].is_null() && r["cutaway"].is_null())
        );
        for (i, kit) in [
            (5, "sails"),
            (9, "sails"),
            (11, "sails"),
            (13, "lantern"),
            (15, "twin_stacks"),
        ] {
            assert_eq!(f[i]["world"]["sites"]["mill"]["landmark"], kit);
            assert_eq!(f[i]["camera"], f[5]["camera"]);
        }
        assert!(f[7]["world"]["sites"]["mill"]["landmark"].is_null());
        assert_eq!(f[11]["world"]["sites"]["mill"]["door"], "north");
        let [sails, plain, restored, rotated, lantern, stacks] =
            [5, 7, 9, 11, 13, 15].map(|i| decode_png(&f[i], [1160, 740]));
        for y in 0..740 {
            let row = (y * 1160 + 244) * 4..(y + 1) * 1160 * 4;
            assert!(
                sails[row.clone()] == restored[row],
                "viewport changed on row {y}"
            );
        }
        // Count changed pixels in the scene only, never inspector labels.
        for (a, b) in [
            (&sails, &plain),
            (&sails, &rotated),
            (&rotated, &lantern),
            (&lantern, &stacks),
        ] {
            let changes = (210..365)
                .flat_map(|y| (610..810).map(move |x| (y * 1160 + x) * 4))
                .filter(|&i| a[i..i + 3] != b[i..i + 3])
                .count();
            assert!(changes > 500, "only {changes} roof pixels changed");
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn a_wider_mill_admits_the_same_crates() {
        let f = run(
            drive("scenes/village.jsonl"),
            include_str!("traces/haul.jsonl"),
            true,
        );
        assert!(f.iter().all(|r| r["editor_error"].is_null()));
        let manifest = |i: usize| &f[i]["traffic"]["lanes"][0]["manifest"];
        assert_eq!(
            manifest(1),
            &json!({"at_source":11,"carried":1,"delivered":0})
        );
        assert!(draws(&f[4]) <= 19);
        assert_eq!(f[4]["stats"]["dynamic_upload_bytes"], 2 * 240 + 12 * 32);
        let crossing = decode_png(&f[4], [1160, 740]);
        let red = (321..431)
            .flat_map(|y| (630..704).map(move |x| (y * 1160 + x) * 4))
            .filter(|&i| {
                crossing[i] > 100
                    && crossing[i] > crossing[i + 1].saturating_add(65)
                    && crossing[i] > crossing[i + 2].saturating_add(65)
                    && crossing[i + 1] < 90
            })
            .count();
        assert!(red > 30, "only {red} red pack pixels on stairs");
        assert_eq!(f[6]["traffic"]["status"], "stalled");
        assert_eq!(
            f[6]["traffic"]["lanes"][0]["forecast"]["hit"]["part"],
            "door"
        );
        assert_eq!(
            manifest(6),
            &json!({"at_source":0,"carried":12,"delivered":0})
        );
        assert_eq!(f[9]["world"]["sites"]["mill"]["size"], json!([6., 5.]));
        assert_eq!(manifest(15)["delivered"], 2);
        assert_eq!(
            manifest(17),
            &json!({"at_source":0,"carried":0,"delivered":12})
        );
        assert_eq!(f[17]["traffic"]["status"], "complete");
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn reframe_rebake_and_restore_the_same_highland_plots() {
        let f = run(
            drive("scenes/highlands.jsonl"),
            include_str!("traces/highlands.jsonl"),
            true,
        );
        assert!(f.iter().all(|r| r["editor_error"].is_null()));
        assert_eq!(f[0]["world"]["relief"]["seed"], 73);
        assert!(f[3]["camera"]["span"].as_f64().unwrap() > 100.);
        assert_eq!(f[5]["world"]["relief"]["seed"], 74);
        assert_eq!(f[5]["world"]["roads"], f[0]["world"]["roads"]);
        // New ridges keep every authored site; generated cover replants.
        let slots = f[0]["world"]["cover"]["slots"].as_object().unwrap();
        let sites = |i: usize, cover: bool| {
            let all = f[i]["world"]["sites"].as_object().unwrap();
            all.iter()
                .filter(|(id, _)| slots.contains_key(*id) == cover)
                .map(|(id, site)| (id.clone(), site.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(sites(5, false), sites(0, false));
        assert_ne!(sites(5, true), sites(0, true));
        assert_eq!(f[8]["world"], f[0]["world"]);
        let [original, reroll, restored] = [3, 5, 8].map(|i| decode_png(&f[i], [1160, 740]));
        let canvas = |img: &[u8]| {
            img.as_chunks::<{ 1160 * 4 }>()
                .0
                .iter()
                .flat_map(|row| row[244 * 4..].iter().copied())
                .collect::<Vec<_>>()
        };
        let original = canvas(&original);
        assert!(original == canvas(&restored));
        assert!(
            original
                .iter()
                .zip(canvas(&reroll))
                .filter(|(a, b)| a.abs_diff(*b) > 25)
                .count()
                > 50000
        );
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn cutaway_keeps_the_varied_street_mill_in_the_shadow_pass() {
        let f = run(
            drive("scenes/street.jsonl"),
            include_str!("traces/street.jsonl"),
            true,
        );
        assert!(f.iter().all(|r| r["editor_error"].is_null()));
        let [original, varied, lifted, reset] = [0, 3, 5, 8].map(|i| &f[i]);
        assert_eq!(varied["selected"], "mill");
        let mill = &varied["world"]["sites"]["mill"];
        assert_ne!(
            original["world"]["sites"]["mill"]["roof_rise"],
            mill["roof_rise"]
        );
        let mut expected = original["world"].clone();
        expected["sites"]["mill"] = mill.clone();
        assert_eq!(varied["world"], expected);
        assert_eq!(lifted["cutaway"], "mill");
        assert_eq!(lifted["world"], expected);
        let a = &varied["stats"]["last_static"];
        let b = &lifted["stats"]["last_static"];
        assert!(a["camera"].as_u64().unwrap() > b["camera"].as_u64().unwrap());
        assert_eq!(a["shadow"], b["shadow"]);
        assert_eq!(reset["world"], original["world"]);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn capture_follows_kit_inspector_limits_and_map_replacement() {
        let f = run(
            drive("scenes/street.jsonl"),
            include_str!("traces/street-inspector.jsonl"),
            true,
        );
        assert!(f.iter().all(|r| r["editor_error"].is_null()));
        let original = &f[0]["world"];
        for (frame, mark) in [
            (1, Value::Null),
            (2, json!("lantern")),
            (3, json!("twin_stacks")),
            (4, json!("sails")),
        ] {
            let mill = &f[frame]["world"]["sites"]["mill"];
            assert_eq!(mill["landmark"], mark);
            assert_eq!(
                mill["construction"],
                original["sites"]["mill"]["construction"]
            );
        }
        let home = |i: usize| &f[i]["world"]["sites"]["home1"];
        assert_eq!(home(6)["wall_height"], 6.);
        assert_eq!(home(7)["size"], json!([4., 5.]));
        assert_eq!(home(8)["landmark"], "sails");
        assert_eq!(home(8)["construction"]["archetype"], "house");
        assert_eq!(home(9)["size"], json!([4., 4.]));
        assert_eq!(home(10)["roof_rise"], 4.);
        assert_eq!(home(11)["wall_height"], 3.1); // clear the door at full rise
        assert_eq!(home(12)["roof_rise"], 0.5);
        assert_eq!(home(13)["wall_height"], 2.6);
        assert_eq!(home(14)["roof_rise"], 1.5); // clear it at minimum wall
        assert_eq!(home(16)["size"], json!([10.5, 13.])); // road and neighbours
        assert!(home(20)["construction"].is_null());
        assert_eq!(f[23]["world"], *original);
        assert_eq!(f[23]["labels"][1][0], "Street");

        // Make the same wall edit by command, then reload both saved plans.
        let mut site = original["sites"]["home1"].clone();
        site["op"] = json!("site");
        site["id"] = json!("home1");
        site["wall_height"] = json!(6.);
        let saved = &f[6]["world"];
        let mut expected = original.clone();
        expected["sites"]["home1"]["wall_height"] = json!(6.);
        assert_eq!(*saved, expected);
        let scene = include_str!("../scenes/street.jsonl");
        let inspect = json!({"op":"inspect"});
        let replay = format!("{scene}{inspect}\n{site}\n{inspect}\n");
        let replies = run(engine(), &replay, true);
        let edited = &replies[3];
        for field in ["roads", "generated_roads", "paths"] {
            assert_eq!(edited[field], replies[1][field]);
        }
        let command_plan = json!({
            "auto_roads": edited["auto_roads"], "roads": edited["roads"], "sites": edited["sites"]
        });
        assert_eq!(&command_plan, saved);
        for plan in [saved, &command_plan] {
            let map = json!({"op":"map","plan":plan});
            let restored = run(engine(), &format!("{map}\n{inspect}\n"), true);
            assert_eq!(&restored[1], edited);
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn edit_a_generated_asset_replace_the_map_and_dispatch_walkers() {
        let f = run(
            drive("scenes/village.jsonl"),
            include_str!("traces/village.jsonl"),
            true,
        );
        assert!(f.iter().all(|r| r["editor_error"].is_null()));
        let initial = &f[0]["world"];
        let bakery = &initial["sites"]["bakery"];
        let changed = &f[1]["world"]["sites"]["bakery"];
        assert_ne!(changed["roof_rise"], bakery["roof_rise"]);
        assert_eq!(changed["center"], bakery["center"]);
        assert_eq!(f[2]["selected"], "tree6");
        assert_eq!(initial["sites"]["tree6"]["prop"], "oak");
        assert_eq!(f[4]["world"]["sites"]["tree6"]["prop"], "fir");
        let [oak, fir] = [0, 4].map(|i| decode_png(&f[i], [1160, 740]));
        let pixels = (445..495)
            .flat_map(|y| (364..402).map(move |x| (y * 1160 + x) * 4))
            .filter(|&i| oak[i..i + 3] != fir[i..i + 3])
            .count();
        assert!(pixels > 500);
        assert_eq!(f[8]["recipe"]["seed"], 18);
        assert_eq!(
            f[8]["world"], f[4]["world"],
            "staged changes don't regenerate"
        );
        assert_eq!(f[10]["recipe"]["landscape"], "meadow");
        assert!(f[10]["world"]["terrace"].is_null());
        assert_ne!(f[10]["world"]["sites"]["mill"], initial["sites"]["mill"]);
        assert_eq!(f[11]["world"], *initial);
        assert_eq!(f[11]["recipe"], f[0]["recipe"]);
        assert!(draws(&f[18]) <= 19);
        assert_eq!(f[18]["traffic"]["tick"], 865);
        assert_eq!(f[20]["traffic"]["arrived"], 50);
        assert_eq!(f[20]["traffic"]["status"], "complete");
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn pinned_trip_recomputes_after_edits_without_advancing_the_clock() {
        let f = run(
            drive("scenes/courtyard.json"),
            include_str!("traces/compare.jsonl"),
            true,
        );
        assert!(f.iter().all(|r| r["editor_error"].is_null()));
        for r in &f[1..11] {
            assert_eq!(r["frame"], 0);
            assert_eq!(r["comparison"]["baseline"]["tick"], 649);
            assert_eq!(r["comparison"]["baseline"]["status"], "arrived");
        }
        assert_eq!(f[0]["motion"], f[2]["motion"]);
        assert_eq!(f[0]["world"], f[2]["world"]);
        assert!(f[4]["motion"].is_null());
        assert_eq!(f[4]["comparison"]["current"]["tick"], 570);
        assert_eq!(f[4]["comparison"]["current"]["distance"], 19.);
        let stop = &f[7]["comparison"]["current"];
        assert_eq!(stop["status"], "blocked");
        assert_eq!(stop["hit"]["part"], "door");
        assert_eq!(
            f[9]["comparison"]["current"]["error"],
            "mill disconnected from roads"
        );
        assert_eq!(*stop, f[10]["comparison"]["current"]);
        assert!(f[11]["comparison"].is_null());
        let actual = &f.last().unwrap()["motion"];
        assert_eq!(actual["tick"], stop["tick"]);
        assert_eq!(actual["hit"]["site"], stop["hit"]["site"]);
        assert_eq!(actual["hit"]["part"], stop["hit"]["part"]);
        // The middle of the straight road changes from a clear cyan
        // route to a red stop, then has no current line at all.
        let [open, closed, missing] = [4, 7, 9].map(|i| decode_png(&f[i], [1160, 740]));
        let sample = (370 * 1160 + 702) * 4;
        assert!(open[sample + 2] > open[sample].saturating_add(100));
        assert!(closed[sample] > closed[sample + 2].saturating_add(100));
        assert_ne!(closed[sample..sample + 3], missing[sample..sample + 3]);
    }

    #[test]
    #[ignore = "requires a wgpu adapter; no window or desktop input"]
    fn rejected_inputs_do_not_mutate_the_viewer_and_a_slider_changes_the_walk() {
        let replies = run(
            drive("scenes/courtyard.json"),
            r#"{"op":"observe"}
{"op":"click","label":"missing"}
{"op":"drag","from":[20,125],"to":[1160,128]}
{"op":"advance","frames":1201}
{"op":"key","key":"P","hold":1201}
{"op":"key","key":"bogus"}
{"op":"observe"}
{"op":"click","label":"mill"}
{"op":"set","label":"Hinge","value":0}
{"op":"click","label":"bakery"}
{"op":"click","label":"To mill"}
{"op":"key","key":"P"}
{"op":"advance","frames":650}"#,
            false,
        );
        for rejected in &replies[1..6] {
            assert_eq!(rejected["result"], "error");
        }
        assert_eq!(replies[0], replies[6]);
        assert_eq!(replies[8]["world"]["sites"]["mill"]["door_angle"], 0.);
        let end = replies.last().unwrap();
        assert_eq!(end["playing"], true);
        assert_eq!(end["motion"]["status"], "blocked");
        assert_eq!(end["motion"]["hit"]["site"], "mill");
        assert_eq!(end["motion"]["hit"]["part"], "door");
        assert_eq!(end["motion"]["tick"], 621);
    }
}

fn decode_png(reply: &Value, size: [u32; 2]) -> Vec<u8> {
    use base64::{Engine, engine::general_purpose::STANDARD};

    assert!(matches!(
        reply["result"].as_str(),
        Some("capture" | "frame")
    ));
    assert!(!reply["backend"].as_str().unwrap().is_empty());
    let bytes = STANDARD
        .decode(reply["png_base64"].as_str().unwrap())
        .unwrap();
    decode_rgba(&bytes, size)
}

fn decode_rgba(bytes: &[u8], size: [u32; 2]) -> Vec<u8> {
    use std::io::Cursor;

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
fn captures_show_a_continuous_grade_ribbon_even_with_the_cap_lifted() {
    let map = include_str!("../scenes/grade.jsonl")
        .lines()
        .next()
        .unwrap();
    let camera = json!({"span":24,"size":[768,352],"yaw":0,"tilt":75,"target_y":5});
    let full = json!({"op":"capture","camera":camera});
    let cut = json!({"op":"capture","camera":camera,"cutaway":"pass"});
    let frames = run(engine(), &format!("{map}\n{full}\n{cut}"), true);
    let [deck, tunnel] = [1, 2].map(|i| decode_png(&frames[i], [768, 352]));
    // At 32 px/m each rim is 256 px from centre. Check dirt, not
    // grass or rock, continuously from bank road to deck road.
    // At 75 degrees the strip projects to 61.8 px around row 175.8.
    // A 20 cm lift shifts it up 1.66 px, exposing grass in row 205.
    for rim in [128, 640] {
        for y in 146..206 {
            for x in rim - 36..rim + 36 {
                let i = (768 * y + x) * 4;
                assert!(
                    deck[i] > deck[i + 1] && deck[i + 1] > deck[i + 2],
                    "gap at {x},{y}"
                );
                assert_eq!(deck[i..i + 4], tunnel[i..i + 4]);
            }
        }
    }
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
    // Two ground triangles per pass. The shared template and capacity
    // for 128 poses stay allocated; only the active 32-byte pose moves.
    let atlas_bytes = 26 * 4 * (4096 + 1024 + 256 + 64 + 16 + 4 + 1);
    let atlas = json!({"width":64,"height":64,"layers":26,"mip_count":7,"format":"Rgba8Unorm","estimated_resident_bytes":atlas_bytes});
    // Each load in the kit is worn by a carrier, packed in a cart and laid on
    // the ground, in quads: a box has 6, a turned part 8 a step and 6 of caps.
    let kit: Value = serde_json::from_str(include_str!("../assets/villagers.json")).unwrap();
    let loads = kit["loads"].as_object().unwrap().values();
    let loads = loads.chain([&kit["unknown"]]).map(|load| {
        let parts = load["parts"].as_array().unwrap().iter();
        let cargo = parts
            .map(|p| p["rings"].as_array().map_or(6, |r| 8 * r.len() as u64 - 2))
            .sum::<u64>();
        let grips = if load["arms"] == "grip" { 12 } else { 0 };
        let worn = 132 + 12 + 36 + grips + cargo; // body, skirt and scarf end, harness
        let cart = 360 + 3 * cargo;
        worn + cart + cargo
    });
    let rest = 2048 * 2048 * 4
        + 3 * 1024 * 1024 * 4 // top-down sky depth, its still copy and the leaning rain's
        + 4 * 16
        + 6 * 4
        + 3 * 240 // camera, sky and rain frames
        + 36 * 4 // shared building cube indices
        + loads.sum::<u64>() * 6 * 32
        + (132 + 12 + 12 + 360) * 6 * 32 // the hauler at the shafts and the empty cart (quads)
        + (144 + 132) * 6 * 32 // each kind of body lying where it fell (quads)
        + 4 * 6 * 6 * 32 // the four splinters of a hit (quads)
        + (200 + 81) * 16 // shared oak and fir vertices
        + (200 + 68 + 132 + 54) * 6 // shared 16-bit indices, both levels
        + 100 * 7 * 8 // shared rim rotations, not a per-frame upload
        + 128 * 32
        + 8 * 28 // initial cart pose capacity
        + 100_320 // the list of lamps, none of which burns here
        + (1 + 128) * 32 // one room and the list of flues, none of which smokes here
        + atlas_bytes;
    // Colour and depth per sample plus the resolved colour, at 8x or at
    // the 4x fallback, whichever the adapter runs. The bodies of the kinds
    // that carry nothing come on top, a few parts each.
    let bytes = replies[0]["stats"]["estimated_renderer_bytes"]
        .as_u64()
        .unwrap();
    let above = [8, 4].map(|samples| bytes.checked_sub(320 * 224 * 4 * (2 * samples + 1) + rest));
    assert!(
        above.into_iter().flatten().any(|more| more < 128 << 10),
        "{bytes} bytes is not the attachments at 8x or 4x and {rest}"
    );
    assert_eq!(
        replies[0]["stats"],
        json!({
            "draw_calls":2,"triangles":4,"scene_vertex_bytes":64,"scene_index_bytes":24,
            "bind_group_sets":2,"passes":4,"atlas":atlas,
            "last_upload":{"terrain_bytes":88,"ribbon_bytes":0,"site_bytes":0,"site_pages":0,"rerouted":true},
            "last_static":{"uploaded":2,"camera":2,"shadow":2},
            "dynamic_upload_bytes":2*240,"estimated_renderer_bytes":bytes,
            "lamp_upload_bytes":0,"smoke_upload_bytes":0,
            "lamps":{"burning":0,"drawn":0,"budget":255,"crowd":0},
            "sky":{"draw_calls":1,"bind_group_sets":1,"triangles":2}
        })
    );
    assert_eq!(
        replies[2]["stats"],
        json!({
            "draw_calls":4,"triangles":580,"scene_vertex_bytes":64,"scene_index_bytes":24,
            "bind_group_sets":4,"passes":4,"atlas":atlas,
            "last_upload":{"terrain_bytes":88,"ribbon_bytes":0,"site_bytes":0,"site_pages":0,"rerouted":true},
            "last_static":{"uploaded":2,"camera":2,"shadow":2},
            "dynamic_upload_bytes":2*240+32,"estimated_renderer_bytes":bytes,
            "lamp_upload_bytes":0,"smoke_upload_bytes":0,
            "lamps":{"burning":0,"drawn":0,"budget":255,"crowd":0},
            "sky":{"draw_calls":2,"bind_group_sets":2,"triangles":290}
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
    let n = SCENE.lines().count();
    assert_eq!(replies[n - 2], replies[n + 2]);
    let [before, rotated, after] = [0, 1, 4].map(|i| decode_png(&replies[n + i], [321, 241]));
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
