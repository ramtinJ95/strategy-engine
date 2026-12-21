use super::*;

const ROOF: &str = r#"{"op":"rain_sample","at":[-11,1,1]}"#;
const STREET: &str = r#"{"op":"rain_sample","at":[0,1,-3.45]}"#;
const OFF: &str = "rain_sample requires --rain-fixture 0 or 1";
const BAD_FINGERPRINT: &str = r#"{"op":"fingerprint","unexpected":true}"#;

fn courtyard() -> Value {
    let mut plan: Value =
        serde_json::from_str(include_str!("../../scenes/courtyard.json")).unwrap();
    plan["environment"] = json!({"minute":1320});
    json!({"op":"map","plan":plan})
}

fn fixture(value: &str, workers: &str) -> Child {
    host(&["--rain-fixture", value], workers)
}

fn host(args: &[&str], workers: &str) -> Child {
    Command::new(ENGINE)
        .args(args)
        .env("STRATEGY_WORKERS", workers)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn rain_arrays_never_sample_with_or_without_a_fixture() {
    let arrays = r#"["rain_sample"]
["rain_sample",[0,1,-3.45]]
["rain_sample",{"at":[0,1,-3.45]}]
["rain_sample",0,1,-3.45]
  ["rain\u005fsample",null]"#;
    let reply = "{\"result\":\"error\",\"error\":\"rain_sample requires a JSON object\"}\n";
    for args in [&[][..], &["--rain-fixture", "0"], &["--rain-fixture", "1"]] {
        assert_eq!(
            transcript_from(host(args, "1"), arrays, 1),
            reply.repeat(5),
            "{args:?}"
        );
    }
}

#[test]
fn other_fixture_hosts_refuse_unflagged_rain() {
    let map = include_str!("../../scenes/grade.jsonl")
        .lines()
        .next()
        .unwrap();
    for args in [
        ["--support-fixture", "scenes/support.json"],
        ["--wear-fixture", "scenes/wear.json"],
        ["--emission-fixture", "scenes/emission.json"],
    ] {
        let replies = run(host(&args, "1"), &format!("{map}\n{STREET}"), false);
        assert_eq!(replies[0]["result"], "applied", "{args:?}");
        assert_eq!(
            replies[1],
            json!({"result":"error","error":OFF}),
            "{args:?}"
        );
    }
}

#[test]
fn rain_requires_an_explicit_fixture_and_rejects_probe_drift() {
    assert_eq!(run(engine(), STREET, false)[0]["error"], OFF);
    for args in [
        &["--rain-fixture"][..],
        &["--rain-fixture", "01"],
        &["--drive", "--rain-fixture", "2", "missing.json"],
        &["--drive", "--rain-fixture", "1", "missing.sqlite"],
        &["--drive", "missing.json", "--rain-fixture", "1"],
        &["--regions", "missing.sqlite", "--rain-fixture", "1"],
        &["--viewer", "--rain-fixture", "1", "missing.json"],
        &[
            "--bake-regions",
            "missing.jsonl",
            "new.sqlite",
            "--rain-fixture",
            "1",
        ],
        &["--rain-fixture", "1", "--schema"],
        &["--rain-fixture", "1", "--rain-fixture", "0"],
        &["--rain-fixture", "0", "--journal"],
        &["--scenario", "missing", "--rain-fixture", "1"],
        &["--wear-fixture", "missing", "--rain-fixture", "1"],
        &["--emission-fixture", "missing", "--rain-fixture", "1"],
        &["--rain-fixture", "1", "--emission-fixture", "missing"],
        &["--rain-fixture", "1", "--support-fixture", "missing"],
    ] {
        let out = Command::new(ENGINE).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty());
        assert!(out.stderr.starts_with(b"--rain-fixture"), "{args:?}");
    }
    let bad = r#"{"op":"rain_sample","at":[0,1,0],"drift":[1,0]}
{"op":"rain_sample","at":[20001,1,0]}"#;
    let replies = run(fixture("0", "1"), bad, false);
    assert!(replies[0]["error"].as_str().unwrap().contains("drift"));
    assert!(replies[1]["error"].as_str().unwrap().contains("20000"));
    assert_eq!(
        run(fixture("1", "1"), BAD_FINGERPRINT, false)[0]["error"],
        "unknown field `unexpected`, there are no fields"
    );
}

#[test]
fn weather_presets_do_not_switch_rain_on_or_off() {
    let mut map = courtyard();
    map["plan"]["environment"]["weather"] =
        json!({"seed":7,"wind_cm_s":[800,-800],"rain_permille":1000});
    let dry = json!({"op":"set_weather","weather":{"seed":0,"wind_cm_s":[0,0],"rain_permille":0}});
    let input = format!("{map}\n{STREET}\n{ROOF}\n{dry}\n{STREET}\n{ROOF}");
    let off = run(engine(), &input, false);
    assert_eq!(off[2]["error"], OFF);
    for (flag, raining) in [("0", false), ("1", true)] {
        let r = run(fixture(flag, "1"), &input, true);
        assert_eq!(r[2]["raining"], raining);
        assert_eq!(r[2]["cover"]["site"], "bakery");
        // The south wall's inner face is at z = 2.5 - 0.16 = 2.34.
        // From [-11, 1, 1] the upwind ray (-1, 1, 1) reaches it at t = 1.34.
        assert_eq!(r[2]["cover"]["part"], "wall");
        let hit = &r[2]["cover"]["position"];
        for (i, expected) in [-12.34, 2.34, 2.34].into_iter().enumerate() {
            assert!((hit[i].as_f64().unwrap() - expected).abs() < 1e-6, "{hit}");
        }
        assert_eq!(r[2]["wet"], false);
        assert_eq!(r[5]["cover"]["site"], "bakery");
        assert_eq!(r[5]["cover"]["part"], "roof");
        assert_eq!(r[5]["wet"], false);
        for i in [1, 4] {
            assert_eq!(off[i]["error"], OFF);
            assert_eq!(r[i]["raining"], raining);
            assert_eq!(r[i]["wet"], raining);
            assert!(r[i]["cover"].is_null());
        }
    }
}

const EAST_WEST: &str = r#"{"op":"rain_sample","at":[-6,1,1]}
{"op":"rain_sample","at":[-18,1,1]}"#;

fn windy_courtyard(wind: [i16; 2]) -> Value {
    let mut map = courtyard();
    map["plan"]["environment"]["weather"] = json!({"seed":7,"wind_cm_s":wind,"rain_permille":0});
    map
}

#[test]
fn reversing_wind_moves_the_bakery_rain_shadow_but_not_explicit_shelter_rays() {
    let map = windy_courtyard([800, 0]);
    let input = format!(
        r#"{map}
{EAST_WEST}
{{"op":"shelter","at":[-6,1,1]}}
{{"op":"shelter","at":[-6,1,1],"drift":[1,0]}}
{{"op":"set_weather","weather":{{"seed":7,"wind_cm_s":[-800,0],"rain_permille":0}}}}
{EAST_WEST}
{{"op":"shelter","at":[-6,1,1],"drift":[1,0]}}"#
    );
    for (flag, raining) in [("1", true), ("0", false)] {
        let r = run(fixture(flag, "1"), &input, true);
        // Both probes are 3 m outside a gable. At 8 m/s across and down,
        // the lee ray rises from y=1 to y=4 at the gable; the other misses.
        for (lee, windward, x) in [(1, 2, -9.), (7, 6, -15.)] {
            assert_eq!(r[lee]["raining"], raining);
            assert_eq!(r[lee]["cover"]["site"], "bakery", "lee: {}", r[lee]);
            assert_eq!(r[lee]["cover"]["part"], "roof");
            let hit = &r[lee]["cover"];
            assert!((hit["position"][0].as_f64().unwrap() - x).abs() < 1e-7);
            assert!((hit["position"][1].as_f64().unwrap() - 4.).abs() < 1e-7);
            assert!((hit["distance"].as_f64().unwrap() - 3. * 2_f64.sqrt()).abs() < 1e-7);
            assert_eq!(r[lee]["wet"], false);
            assert_eq!(r[windward]["raining"], raining);
            assert_eq!(r[windward].get("cover"), Some(&Value::Null));
            assert_eq!(r[windward]["wet"], raining);
        }
        assert_eq!(r[3], json!({"result":"shelter","cover":null}));
        assert_eq!(r[4]["cover"], r[1]["cover"]);
        assert_eq!(r[8], r[4]);
    }
}

#[test]
fn rain_drift_scales_each_wind_component_by_the_fall_speed() {
    // At z=1 the bakery gable at x=-9 spans y=4. In 3 m of fall the
    // horizontal travel is 1.2 m at 320 cm/s, or 3 m on EACH capped axis.
    // The eave beam's outer face is at |z| = 2.5 + 0.25 + 0.075.
    for (wind, drift, at, expected) in [
        ([320, 0], [0.4, 0.], [-7.8, 1., 1.], [-9., 4., 1.]),
        ([800, 800], [1., 1.], [-6., 1., 4.], [-9., 4., 1.]),
        ([0, 800], [0., 1.], [-11., 1., 5.075], [-11., 3.25, 2.825]),
        (
            [0, -800],
            [0., -1.],
            [-11., 1., -5.075],
            [-11., 3.25, -2.825],
        ),
    ] {
        let map = windy_courtyard(wind);
        let probe = json!({"op":"rain_sample","at":at});
        let ray = json!({"op":"shelter","at":at,"drift":drift});
        let r = run(fixture("1", "1"), &format!("{map}\n{probe}\n{ray}"), true);
        let hit = &r[1]["cover"];
        assert_eq!(hit["site"], "bakery", "wind {wind:?}: {}", r[1]);
        assert_eq!(hit["part"], "roof");
        // Allow for f32 vertices and the contact tolerance, not whole cm/s.
        for (i, coordinate) in expected.into_iter().enumerate() {
            let actual = hit["position"][i].as_f64().unwrap();
            assert!((actual - coordinate).abs() < 1e-7, "wind {wind:?}: {hit}");
        }
        assert_eq!(hit, &r[2]["cover"], "wind {wind:?}");
    }
}

#[test]
fn rain_fixture_preserves_shelter_replies() {
    let input = format!(
        r#"{}
{{"op":"shelter","at":[-11,1,1],"drift":[0,0]}}
{{"op":"shelter","at":[-11,1,1],"drift":[0.1,0]}}"#,
        courtyard()
    );
    assert_eq!(
        transcript_from(fixture("1", "1"), &input, 0),
        transcript(&input, 0)
    );
}

#[test]
fn rain_follows_the_sloping_roof_until_physical_removal() {
    let input = format!(
        r#"{}
{ROOF}
{STREET}
{{"op":"rain_sample","at":[-11,4.7,1]}}
{{"op":"rain_sample","at":[-11,4.8,1]}}
{{"op":"rain_sample","at":[-12,1,0]}}
{{"op":"rain_sample","at":[-12,2,0]}}
{{"op":"remove","id":"bakery"}}
{ROOF}"#,
        courtyard()
    );
    for (flag, raining) in [("1", true), ("0", false)] {
        let r = run(fixture(flag, "1"), &input, true);
        // Gable along X: ridge 3.4 + 2.2, eave 3.4 - 0.15 at
        // |z| = 5/2 + 0.25. At z=1: 5.6 - 2.35/2.75 = 261/55.
        // The 1e-12 pin depends on both f32 vertices and the probe's contact tolerance.
        // With f32 vertices R=5.600000381469727, E=3.25, m=(R-E)/2.75.
        // The 1e-9 normal tolerance lowers contact to R-m-1e-9*hypot(1,m).
        // Subtract the ray's starting height (1 or 4.7) for vertical distance.
        for (i, distance) in [(1, 3.7454547868926187), (3, 0.045454786892619)] {
            let hit = &r[i]["cover"];
            assert_eq!(hit["site"], "bakery");
            assert_eq!(hit["part"], "roof");
            assert_eq!(hit["position"][0], -11.);
            assert!((hit["position"][1].as_f64().unwrap() - 4.745454786892619).abs() < 1e-12);
            assert_eq!(hit["position"][2], 1.);
            assert!((hit["distance"].as_f64().unwrap() - distance).abs() < 1e-12);
            assert_eq!(r[i]["wet"], false);
            assert_eq!(r[i]["raining"], raining);
        }
        // Same XZ, different first contacts: inside the table and above it.
        assert_eq!(r[5]["cover"]["part"], "interior");
        assert_eq!(r[5]["cover"]["distance"], 0.);
        assert_eq!(r[6]["cover"]["part"], "roof");
        for (i, at) in [
            (2, [0., 1., -3.45]),
            (4, [-11., 4.8, 1.]),
            (8, [-11., 1., 1.]),
        ] {
            assert_eq!(
                r[i],
                json!({"result":"rain_sample","at":at,"raining":raining,"cover":null,"wet":raining})
            );
        }
    }
}

#[test]
fn rain_does_not_change_the_plan_trial_or_fingerprints() {
    let scene = include_str!("../../scenes/ridge.jsonl");
    let step = r#"{"op":"step_census","ticks":90}"#;
    let fp = r#"{"op":"fingerprint"}"#;
    let input = format!("{scene}{fp}\n{step}\n{fp}\n{{\"op\":\"inspect\"}}\n");
    let sampled = input.replace(fp, &format!("{STREET}\n{fp}"));
    let expected = worker_replay("1", &input);
    for flag in ["0", "1"] {
        let actual = transcript_from(fixture(flag, "1"), &sampled, 0);
        let ordinary: String = actual
            .split_inclusive('\n')
            .filter(|s| !s.starts_with(r#"{"result":"rain_sample","#))
            .collect();
        assert!(
            ordinary == expected,
            "fixture {flag} changed resident replies"
        );
    }
}

#[test]
fn rain_is_neither_recorded_nor_restored() {
    let mut s = strategy_engine::Session::recording().unwrap();
    for line in include_str!("../../scenes/ridge.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let plan = serde_json::to_value(&s.world).unwrap();
    let trace = serde_json::to_vec(s.export_journal().unwrap()).unwrap();
    let exposed = [0., 6., 0.];
    assert!(s.rain_sample(exposed, true).unwrap().wet);
    assert!(!s.rain_sample(exposed, false).unwrap().wet);
    assert!(s.rain_sample(exposed, true).unwrap().wet);
    assert_eq!(
        serde_json::to_vec(s.export_journal().unwrap()).unwrap(),
        trace
    );
    s.execute(strategy_engine::Command::Reset {}).unwrap();
    s.prepare_restore(
        serde_json::from_value(plan.clone()).unwrap(),
        serde_json::from_slice(&trace).unwrap(),
    )
    .unwrap()
    .publish();
    assert_eq!(serde_json::to_value(&s.world).unwrap(), plan);
    assert!(!s.rain_sample(exposed, false).unwrap().wet);
    assert_eq!(
        serde_json::to_vec(s.export_journal().unwrap()).unwrap(),
        trace
    );
}

#[cfg(feature = "viewer")]
#[test]
#[ignore = "wind-driven rain before and after a lift; requires a wgpu adapter"]
fn rain_samples_ignore_the_lift_but_follow_the_saved_wind() {
    let map = windy_courtyard([800, 0]);
    let dir = common::TempDir::new("wind-drift");
    let path = dir.0.join("courtyard.jsonl");
    std::fs::write(&path, format!("{map}\n")).unwrap();
    let input = format!(
        r#"{{"op":"click","label":"bakery"}}
{EAST_WEST}
{{"op":"key","key":"L"}}
{EAST_WEST}
"#
    );
    for flag in ["1", "0"] {
        let reference = transcript_from(fixture(flag, "1"), &format!("{map}\n{EAST_WEST}\n"), 0);
        let (_, samples) = reference.split_once('\n').unwrap();
        let viewer = drive::viewer_command(&["--rain-fixture", flag, path.to_str().unwrap()])
            .spawn()
            .unwrap();
        let bytes = transcript_from(viewer, &input, 0);
        let lines: Vec<_> = bytes.split_inclusive('\n').collect();
        let frame = |i: usize| serde_json::from_str::<Value>(lines[i]).unwrap();
        assert_eq!(frame(0)["selected"], "bakery");
        assert!(frame(0)["cutaway"].is_null());
        assert_eq!(frame(3)["cutaway"], "bakery");
        assert_eq!(lines[1..3].concat(), samples, "rain {flag}, roof on");
        assert_eq!(lines[4..6].concat(), samples, "rain {flag}, lifted");
    }
}

#[cfg(feature = "viewer")]
#[test]
#[ignore = "offscreen hall shelter before and after L; requires a wgpu adapter"]
fn rain_samples_ignore_a_lift_but_reach_an_open_hall() {
    let open: Value = serde_json::from_str(include_str!("../../scenes/open-hall.jsonl")).unwrap();
    let mut gable = open.clone();
    let hall = &mut gable["plan"]["sites"]["hall"];
    hall["construction"]["roof"] = json!("gable");
    hall["roof_rise"] = json!(2);

    let probe = r#"{"op":"rain_sample","at":[-2,1,0]}"#;
    let input = format!(
        r#"{{"op":"click","label":"hall"}}
{probe}
{{"op":"key","key":"L"}}
{probe}
"#
    );
    let dir = common::TempDir::new("hall-rain");
    for (roof, map) in [("gable", gable), ("open", open)] {
        let path = dir.0.join(format!("{roof}.jsonl"));
        std::fs::write(&path, format!("{map}\n")).unwrap();
        for (flag, raining) in [("1", true), ("0", false)] {
            let reference = transcript_from(fixture(flag, "1"), &format!("{map}\n{probe}\n"), 0);
            let (_, sample) = reference.split_once('\n').unwrap();
            let hit: Value = serde_json::from_str(sample).unwrap();
            assert_eq!(hit["result"], "rain_sample");
            assert_eq!(hit["at"], json!([-2., 1., 0.]));
            assert_eq!(hit["raining"], raining);
            assert_eq!(hit["wet"], raining && roof == "open", "{roof}, rain {flag}");
            if roof == "gable" {
                assert_eq!(hit["cover"]["site"], "hall");
                assert_eq!(hit["cover"]["part"], "roof");
            } else {
                assert_eq!(hit.get("cover"), Some(&Value::Null));
            }

            let viewer = drive::viewer_command(&["--rain-fixture", flag, path.to_str().unwrap()])
                .spawn()
                .unwrap();
            let bytes = transcript_from(viewer, &input, 0);
            let lines: Vec<_> = bytes.split_inclusive('\n').collect();
            let before: Value = serde_json::from_str(lines[0]).unwrap();
            let after: Value = serde_json::from_str(lines[2]).unwrap();
            assert_eq!(before["selected"], "hall");
            assert_eq!(before.get("cutaway"), Some(&Value::Null));
            if roof == "gable" {
                assert_eq!(after["cutaway"], "hall");
            } else {
                assert_eq!(after.get("cutaway"), Some(&Value::Null));
                assert_eq!(after["editor_error"], "no roof to lift: hall");
            }
            assert_eq!(lines[1], sample, "{roof}, rain {flag}, before L");
            assert_eq!(lines[3], sample, "{roof}, rain {flag}, after L");
        }
    }
}

#[cfg(feature = "viewer")]
#[test]
#[ignore = "offscreen bakery cutaway and orbit; requires a wgpu adapter"]
fn rain_samples_ignore_cutaway_camera_and_display_rate() {
    let pair = format!("{ROOF}\n{STREET}\n");
    let input = format!(
        r#"{{"op":"key","key":"F6"}}
{{"op":"click","label":"Night"}}
{{"op":"key","key":"F6"}}
{pair}{{"op":"key","key":"L"}}
{pair}{{"op":"key","key":"E","hold":6}}
{pair}{{"op":"observe"}}
{{"op":"key","key":"L"}}
{pair}"#
    );
    let path = "scenes/courtyard.json";
    let off = drive::viewer_command(&[path]).spawn().unwrap();
    assert_eq!(run(off, STREET, false)[0]["error"], OFF);
    let dry = drive::viewer_command(&["--compact", "--rain-fixture", "0", path])
        .spawn()
        .unwrap();
    assert_eq!(run(dry, STREET, true)[0]["wet"], false);
    let viewer = drive::viewer_command(&["--rain-fixture", "1", path])
        .spawn()
        .unwrap();
    assert_eq!(
        run(viewer, BAD_FINGERPRINT, false)[0]["error"],
        "fingerprint unsupported outside a resident session"
    );
    let mut baseline = None;
    for workers in ["1", "4"] {
        let reference = transcript_from(
            fixture("1", workers),
            &format!("{}\n{pair}", courtyard()),
            0,
        );
        let (_, samples) = reference.split_once('\n').unwrap();
        assert_eq!(baseline.get_or_insert_with(|| samples.to_owned()), samples);
        for hz in ["30", "144"] {
            let viewer = drive::viewer_command(&["--rain-fixture", "1", path])
                .env("STRATEGY_DRIVE_HZ", hz)
                .env("STRATEGY_WORKERS", workers)
                .spawn()
                .unwrap();
            let bytes = transcript_from(viewer, &input, 0);
            let lines: Vec<_> = bytes.split_inclusive('\n').collect();
            let frame = |i: usize| serde_json::from_str::<Value>(lines[i]).unwrap();
            assert_eq!(frame(2)["world"]["environment"]["minute"], 1320);
            assert!(frame(2)["cutaway"].is_null());
            assert_eq!(frame(5)["cutaway"], "bakery");
            assert_eq!(frame(8)["cutaway"], "bakery");
            assert_ne!(frame(8)["camera"]["yaw"], frame(5)["camera"]["yaw"]);
            assert_eq!(frame(11)["frame"], frame(8)["frame"]);
            assert!(frame(12)["cutaway"].is_null());
            for i in [3, 6, 9, 13] {
                assert_eq!(
                    lines[i..i + 2].concat(),
                    samples,
                    "{workers} workers, {hz} Hz, reply {i}"
                );
            }
        }
    }
}
