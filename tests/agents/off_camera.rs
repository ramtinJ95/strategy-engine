//! Same ticks on the wire, with the camera watching or pointed away.
#[path = "off_camera/avenues.rs"]
mod avenues;

use super::{Value, common::TempDir, drive::viewer_command, engine, json, run};
use std::{fs, path::PathBuf};

fn scene_file(scene: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new("off-camera");
    let path = dir.0.join("scene.jsonl");
    fs::write(&path, scene).unwrap();
    (dir, path)
}

#[test]
fn off_camera_scenes_have_independent_lifetimes() {
    let (a, first) = scene_file("first");
    let (_b, second) = scene_file("second");
    assert_ne!(first, second);
    fs::remove_file(&first).unwrap();
    drop(a);
    assert!(!first.parent().unwrap().try_exists().unwrap());
    assert_eq!(fs::read_to_string(second).unwrap(), "second");
}

fn simulation(mut census: Value) -> Value {
    // Pool size and actual scheduling are observations, not replay state.
    let fields = census.as_object_mut().unwrap();
    for key in [
        "worker_limit",
        "workers_last_tick",
        "task_workers_last_tick",
    ] {
        fields.remove(key).unwrap();
    }
    census
}

fn headless(scene: &str) -> Vec<Value> {
    let second = "{\"op\":\"step\",\"ticks\":60}\n{\"op\":\"census\"}\n{\"op\":\"fingerprint\"}\n";
    let replies = run(engine(), &format!("{scene}{}", second.repeat(3)), true);
    let (stops, rest) = replies[scene.lines().count()..].as_chunks::<3>();
    assert!(rest.is_empty());
    stops
        .iter()
        .map(|[traffic, counts, hash]| {
            let mut census = counts.clone();
            let mut fingerprint = hash.clone();
            assert_eq!(
                census.as_object_mut().unwrap().remove("result"),
                Some(json!("census"))
            );
            assert_eq!(
                fingerprint.as_object_mut().unwrap().remove("result"),
                Some(json!("fingerprint"))
            );
            assert_eq!(fingerprint["version"], 2);
            assert_eq!(fingerprint["sections"].as_object().unwrap().len(), 9);
            assert!(fingerprint["sections"]["custody"].is_string());
            json!({
                "fingerprint": fingerprint,
                "stock": traffic["supply"]["stock"],
                "census": simulation(census),
            })
        })
        .collect()
}

fn trace(home: &str, hz: u32, away: bool) -> String {
    let play = r#"{"op":"key","key":"P"}"#;
    let read = r#"{"op":"replay_state"}"#;
    let second = json!({"op":"advance","frames":hz});
    let pan = if away {
        json!({"op":"key","key":"D","hold":2*hz})
    } else {
        json!({"op":"advance","frames":2*hz})
    };
    // Pan paused. Check the hidden image twice, then observe every paint
    // of the next playing second. Come home without pausing playback.
    let frames = "{\"op\":\"advance\",\"frames\":1}\n".repeat(hz as usize);
    format!(
        "{home}\n{second}\n{play}\n{second}\n{read}\n{play}\n{pan}\n\
        {{\"op\":\"advance\",\"frames\":3}}\n{read}\n{{\"op\":\"advance\",\"frames\":3}}\n{read}\n\
        {play}\n{frames}{read}\n{home}\n{second}\n{read}\n"
    )
}

fn compare(scene: &str, home: &str, start: u64, expected: &[Value]) {
    let (_dir, path) = scene_file(scene);

    // traffic::scale checks the loaded avenues split at the actual join.
    // A worker census alone depends on whether Rayon stole any work.
    let large = expected[0]["census"]["total"] == 8192;
    let cases = if large {
        [
            (30, 1, true),
            (60, 4, false),
            (144, 4, true),
            (144, 1, false),
        ]
    } else {
        [
            (30, 1, true),
            (60, 1, false),
            (144, 1, true),
            (144, 1, false),
        ]
    };
    std::thread::scope(|s| {
        for (hz, workers, away) in cases {
            let path = &path;
            s.spawn(move || {
                let child = viewer_command(&["--compact", path.to_str().unwrap()])
                    .env("STRATEGY_DRIVE_HZ", hz.to_string())
                    .env("STRATEGY_WORKERS", workers.to_string())
                    .spawn()
                    .unwrap();
                let input = trace(home, hz, away);
                let replies = run(child, &input, true);
                let case = format!("{start} + {hz} Hz, {workers} workers, away={away}");
                let mut stops = replies.iter().filter(|f| f.get("replay_state").is_some());
                for (i, stop) in [0, 0, 0, 1, 2].into_iter().enumerate() {
                    let f = stops.next().unwrap();
                    let state = &f["replay_state"];
                    let c = &f["census"];
                    assert_eq!(f["playing"], !matches!(i, 1 | 2), "{case}");
                    assert_eq!(c["tick"], start + 60 * (stop as u64 + 1), "{case}");
                    let hidden = away && (1..=3).contains(&i);
                    let visible = if hidden {
                        json!(0)
                    } else {
                        c["on_road"].clone()
                    };
                    assert!(hidden || visible.as_u64().unwrap() > 0);
                    assert_eq!(state["walkers"], visible, "{case}");
                    assert_eq!(
                        state["fingerprint"], expected[stop]["fingerprint"],
                        "{case}"
                    );
                    assert_eq!(state["stock"], expected[stop]["stock"], "{case}");
                    assert_eq!(simulation(c.clone()), expected[stop]["census"], "{case}");
                }
                assert!(stops.next().is_none());
                let mut paints = 0;
                let mut redrew_motion = false;
                for (cmd, pair) in input.lines().skip(1).zip(replies.windows(2)) {
                    let (prev, f) = (&pair[0], &pair[1]);
                    if f.get("replay_state").is_some() {
                        // A second paint at the same time would cache the scene
                        // and zero the just-submitted draw and upload counts.
                        assert_eq!(f["stats"], prev["stats"], "{case} replay_state");
                    }
                    if cmd != r#"{"op":"advance","frames":1}"# {
                        continue;
                    }
                    paints += 1;
                    let c = &f["census"];
                    assert_eq!(c["worker_limit"], if large { workers } else { 1 });
                    // Cached paints upload nothing; redraws have a uniform
                    // plus one 32-byte instance per submitted walker.
                    let walkers = if away {
                        0
                    } else {
                        c["on_road"].as_u64().unwrap()
                    };
                    let bytes = if f["stats"]["draw_calls"] == 0 {
                        0
                    } else {
                        redrew_motion |= walkers > 0
                            && c["tick"] != prev["census"]["tick"]
                            && c["on_road"] == prev["census"]["on_road"];
                        2 * 240 + 32 * walkers
                    };
                    assert_eq!(
                        f["stats"]["dynamic_upload_bytes"], bytes,
                        "{case} paint {paints}"
                    );
                }
                assert_eq!(paints, hz);
                assert!(away || redrew_motion, "{case} no redraw at steady count");
            });
        }
    });
}

#[test]
#[ignore = "offscreen supply replay; requires a wgpu adapter"]
fn off_camera_street() {
    // Flour delivered at 3181, baking starts and grain is picked up at
    // 3182, second grain picked up at 3208.
    let mut scene = include_str!("../dispatch/working-street.jsonl")
        .lines()
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");
    scene.push_str("\n{\"op\":\"step_census\",\"ticks\":3100}\n");
    let expected = headless(&scene);
    let totals = |s: &Value| {
        let t = &s["census"]["supply"];
        json!([t["reserved"], t["carried"], t["delivered"], t["processing"]])
    };
    assert_eq!(totals(&expected[0]), json!([2, 1, 2, 0]));
    assert_eq!(totals(&expected[1]), json!([0, 2, 3, 1]));
    assert_ne!(
        expected[0]["fingerprint"]["sections"]["custody"],
        expected[1]["fingerprint"]["sections"]["custody"]
    );
    compare(&scene, r#"{"op":"key","key":"Home"}"#, 3100, &expected);
}

#[test]
#[ignore = "offscreen 8,192-resident replay; requires a wgpu adapter"]
fn off_camera_avenues() {
    // 64 lanes, first arrival at tick 4680, one pack unit 30 ticks later.
    let mut scene = avenues::loaded();
    scene.push_str(
        "{\"op\":\"step_census\",\"ticks\":3200}\n{\"op\":\"step_census\",\"ticks\":1400}\n",
    );
    let expected = headless(&scene);
    for (state, (delivered, units)) in expected.iter().zip([(0, 0), (128, 64), (256, 384)]) {
        assert_eq!(state["census"]["cargo"]["delivered"], delivered);
        assert_eq!(state["census"]["work"]["units_done"], units);
    }
    compare(
        &scene,
        r#"{"op":"click","label":"Frame sites"}"#,
        4600,
        &expected,
    );
}
