//! Same ticks on the wire, with the camera watching or pointed away.
use super::{Value, drive::viewer_command, engine, json, run};
use std::{fs, io::Write, path::PathBuf};

struct Scene(PathBuf);

impl Drop for Scene {
    fn drop(&mut self) {
        fs::remove_file(&self.0).unwrap();
    }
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
    let path =
        std::env::temp_dir().join(format!("off-camera-{}-{start}.jsonl", std::process::id()));
    let mut file = fs::File::create_new(&path).unwrap();
    let fixture = Scene(path);
    file.write_all(scene.as_bytes()).unwrap();
    drop(file);

    let large = expected[0]["census"]["total"] == 8192;
    let mut parallel = false;
    for hz in [30, 60, 144] {
        for workers in [1, 4] {
            for away in [true, false] {
                let child = viewer_command(&["--compact", fixture.0.to_str().unwrap()])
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
                for (cmd, f) in input.lines().zip(&replies) {
                    if cmd != r#"{"op":"advance","frames":1}"# {
                        continue;
                    }
                    paints += 1;
                    let c = &f["census"];
                    assert_eq!(c["worker_limit"], if large { workers } else { 1 });
                    parallel |= c["workers_last_tick"].as_u64().unwrap() > 1;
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
                        144 + 32 * walkers
                    };
                    assert_eq!(
                        f["stats"]["dynamic_upload_bytes"], bytes,
                        "{case} paint {paints}"
                    );
                }
                assert_eq!(paints, hz);
            }
        }
    }
    assert_eq!(large, parallel);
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
    let mut scene = include_str!("../../scenes/avenues.jsonl").replace(
        r#""interval_ticks":24"#,
        r#""interval_ticks":24,"cargo":"crate","orders":[{"job":"pack","unit_ticks":30,"units":6}]"#,
    );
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
