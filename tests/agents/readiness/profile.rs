//! Same supply replay, two different rendering workloads. No timing thresholds.
use super::{
    PLAN, STOPS, TRACE, TempDir, Value, census, fs, json, number, parse, process, revision,
    scenario, transcript_from,
};

const TOWN: &str = include_str!("../../traces/readiness-town.jsonl");
const ROAD: &str = include_str!("../../traces/readiness-road.jsonl");
// The worker count is visible in both labels and pixels. Use one worker
// for byte-identical viewer replies; compare the simulation against four.
const VIEWER_WORKERS: u32 = 1;

// Each cursor must still be in reach. A ring overrun isn't a gap if a
// previous read already exported the evicted paints. Refresh by serial.
fn merge(start: u64, stop: u64, pages: impl IntoIterator<Item = (u64, Value)>) -> Vec<Value> {
    let mut series: Vec<Value> = Vec::with_capacity((stop - start) as usize);
    for (after, mut page) in pages {
        let first = after.max(start);
        let Value::Array(samples) = page["samples"].take() else {
            panic!("missing profile samples")
        };
        let end = first + samples.len() as u64;
        assert_eq!(
            page["overrun"],
            (end - start).saturating_sub(240),
            "wrong ring overrun"
        );
        assert!(end >= start + series.len() as u64 && end <= stop);
        for (i, sample) in samples.into_iter().enumerate() {
            let index = (first - start) as usize + i;
            assert_eq!(
                sample["serial"],
                start + index as u64 + 1,
                "cursor or serial gap"
            );
            if let Some(old) = series.get_mut(index) {
                if *old != sample {
                    // Only a pending GPU result can change between reads.
                    assert_eq!(old["gpu"]["status"], "pending");
                    assert!(matches!(
                        sample["gpu"]["status"].as_str(),
                        Some("ready" | "invalid" | "map_error")
                    ));
                    old["gpu"] = sample["gpu"].clone();
                    assert_eq!(*old, sample, "paint changed under a late join");
                }
            } else {
                assert_eq!(index, series.len(), "unobserved paint");
                series.push(sample);
            }
        }
    }
    assert_eq!(series.len() as u64, stop - start, "incomplete recording");
    series
}

#[test]
fn overlapping_reads_refresh_a_late_result_without_duplicating_the_paint() {
    let first = json!({"overrun":0,"samples":[{"serial":8,"ticks":null},
        {"serial":9,"ticks":[1,10],"gpu":{"status":"pending"}}]});
    let last = json!({"overrun":0,"samples":[
        {"serial":9,"ticks":[1,10],"gpu":{"status":"ready","ui_ns":17.5}},
        {"serial":10,"ticks":[11,20]}]});
    let samples = merge(7, 10, [(0, first), (8, last)]);
    assert_eq!(samples[1]["gpu"], json!({"status":"ready","ui_ns":17.5}));
    assert_eq!(samples.len(), 3);
}

#[test]
#[should_panic(expected = "wrong ring overrun")]
fn exporting_the_first_paint_does_not_prevent_overrun() {
    let first = json!({"overrun":0,"samples":[{"serial":107}]});
    // The remaining 240 paints fill the ring. Even though our export
    // has no gap, serial 107 has been evicted and overrun must be one.
    let rest: Vec<_> = (108..=347).map(|serial| json!({"serial":serial})).collect();
    let last = json!({"overrun":0,"samples":rest});
    merge(106, 347, [(106, first), (107, last)]);
}

#[test]
#[should_panic(expected = "unobserved paint")]
fn missing_page_is_not_an_overrun_allowance() {
    let first = json!({"overrun":0,"samples":[{"serial":107}]});
    let last = json!({"overrun":1,"samples":[{"serial":347}]});
    merge(106, 347, [(106, first), (346, last)]);
}

#[test]
#[should_panic(expected = "paint changed under a late join")]
fn refreshing_a_probe_cannot_rewrite_ticks() {
    let first =
        json!({"overrun":0,"samples":[{"serial":1,"ticks":[1,10],"gpu":{"status":"pending"}}]});
    let last =
        json!({"overrun":0,"samples":[{"serial":1,"ticks":[2,10],"gpu":{"status":"invalid"}}]});
    merge(0, 1, [(0, first), (0, last)]);
}

#[test]
#[should_panic(expected = "cursor or serial gap")]
fn repeated_serial_within_one_page_is_not_a_refresh() {
    let page = json!({"overrun":0,"samples":[{"serial":8},{"serial":8}]});
    merge(7, 9, [(7, page)]);
}

#[test]
#[should_panic(expected = "paint 19")]
fn a_correct_final_tick_cannot_hide_a_missed_tick() {
    let samples = [
        json!({"serial":18,"ticks":[12591,12600],"upload_bytes":{"dynamic":160}}),
        json!({"serial":19,"ticks":[12602,12610],"upload_bytes":{"dynamic":160}}),
    ];
    check_paints(&samples, 12590, &[(2, true)], 2);
}

fn record(
    dir: &TempDir,
    trace: &str,
    prefix: usize,
    start: u64,
    stop: u64,
    captures: &[u64],
) -> (Vec<Value>, Vec<Value>) {
    // The road trace resumes at 9,210 by replaying the dispatch prefix,
    // not by restoring a play save or loading a different plan.
    let path = dir.0.join("resident.jsonl");
    let mut scene = String::from(PLAN);
    for command in TRACE.split_inclusive('\n').skip(1).take(prefix) {
        scene.push_str(command);
    }
    fs::write(&path, scene).unwrap();
    let drive = |input| {
        let child = process(VIEWER_WORKERS)
            .args(["--drive", "--compact"])
            .arg(&path)
            .env("STRATEGY_DRIVE_HZ", "6")
            .env("STRATEGY_GPU_PROBES", "0")
            // A recorded frame is always drawn; the others are compared with it.
            .env("STRATEGY_DRIVE_DRAW", "every")
            .spawn()
            .unwrap();
        transcript_from(child, input, 0)
    };
    let plain: String = trace
        .split_inclusive('\n')
        .filter(|line| !parse(line)["op"].as_str().unwrap().starts_with("profile_"))
        .collect();
    let control = drive(&plain);
    let mut frames = control.split_inclusive('\n');
    let recorded = drive(trace);
    let mut pages = Vec::new();
    let mut stops = Vec::new();
    let mut images = Vec::new();
    let mut bounds = Vec::new();
    for (action, line) in trace.lines().map(parse).zip(recorded.split_inclusive('\n')) {
        let reply = parse(line);
        match action["op"].as_str().unwrap() {
            "profile_start" | "profile_stop" => {
                assert_eq!(reply["result"], action["op"]);
                bounds.push(number(&reply["serial"]));
            }
            "profile_read" => {
                assert_eq!(reply["result"], "profile_read");
                pages.push((number(&action["after"]), reply));
            }
            op => {
                let control = frames.next().expect("missing control frame");
                // Equal bytes alone would not prove worker_limit = 1 took effect.
                assert_eq!(
                    census(parse(control)["census"].take(), VIEWER_WORKERS),
                    census(reply["census"].clone(), VIEWER_WORKERS)
                );
                // With a single worker we can also require the original wire
                // bytes, including the sidebar, PNG and all non-census fields.
                assert!(
                    control == line,
                    "recording changed {op} at frame {}",
                    reply["frame"]
                );
                assert_eq!(reply["result"], "frame");
                assert!(reply["editor_error"].is_null());
                if op == "capture" {
                    crate::decode_png(&reply, [1160, 740]);
                    images.push(number(&reply["census"]["tick"]));
                }
                if op == "replay_state" {
                    stops.push(reply);
                }
            }
        }
    }
    assert!(frames.next().is_none());
    assert_eq!(images, captures);
    assert_eq!(bounds, [start, stop]);
    (stops, merge(start, stop, pages))
}

// Ten accepted ticks per advancing paint. Non-advancing paints have
// explicit positions in the script, not just an expected total count.
fn check_paints(samples: &[Value], mut tick: u64, runs: &[(usize, bool)], expected_draws: usize) {
    let mut draws = 0;
    let mut paints = samples.iter();
    for &(n, advancing) in runs {
        for _ in 0..n {
            let sample = paints.next().unwrap();
            let ticks = if advancing {
                tick += 10;
                // Every scene redraw writes at least the uniform; egui
                // is submitted even when the scene is cached.
                if tick > 9210 && number(&sample["upload_bytes"]["dynamic"]) > 0 {
                    draws += 1;
                }
                json!([tick - 9, tick])
            } else {
                Value::Null
            };
            assert_eq!(
                sample.get("ticks"),
                Some(&ticks),
                "paint {}",
                sample["serial"]
            );
        }
    }
    assert!(paints.next().is_none());
    assert_eq!(tick, 12610);
    assert_eq!(
        draws, expected_draws,
        "scene redraws on the last 340 advancing paints"
    );
}

fn camera(frame: &Value, target: [f64; 2], walkers: u64) {
    let camera = &frame["camera"];
    assert_eq!(frame.get("cutaway"), Some(&Value::Null));
    assert_eq!(camera["size"], json!([916, 740]));
    for (field, expected) in [("span", 58.), ("yaw", 338.), ("tilt", 56.)] {
        assert_eq!(camera[field].as_f64(), Some(expected));
    }
    for (i, expected) in target.into_iter().enumerate() {
        assert!(
            (camera["target"][i].as_f64().unwrap() - expected).abs() < 0.1,
            "camera {camera}"
        );
    }
    assert_eq!(frame["replay_state"]["walkers"], walkers);
}

#[test]
#[ignore = "offscreen 16,384-resident delivery and convoy; run in release with a wgpu adapter"]
fn profile_delivery_from_town_and_the_lodge_road() {
    let dir = revision(PLAN);
    let (town, samples) = record(&dir, TOWN, 1, 108, 1392, &[360, 12610]);
    // P; advance; F6, Night, F6; advance; pause and 9 idle paints. Each
    // key paints once more after its input lands; captures are not counted.
    // All of the final 340 advancing paints redraw the scene: chimneys
    // smoke in view of the town, walkers move on the road.
    check_paints(
        &samples,
        0,
        &[
            (3, false),
            (36, true),
            (8, false),
            (1225, true),
            (12, false),
        ],
        340,
    );
    let (road, samples) = record(&dir, ROAD, 13, 1095, 1438, &[12610]);
    check_paints(&samples, 9210, &[(3, false), (340, true)], 340);

    // Independent four-worker scenario, including the night order at 360.
    // Skip parsing the large traffic replies: only compare census and fingerprints.
    let reference = transcript_from(scenario(&dir, 4), TRACE, 0);
    let mut stops = TRACE
        .lines()
        .map(parse)
        .zip(reference.lines())
        .filter(|(cmd, _)| matches!(cmd["op"].as_str(), Some("step_census" | "fingerprint")))
        .map(|(_, line)| parse(line));
    let mut read = |kind: &str| {
        let mut reply = stops.next().unwrap();
        assert_eq!(
            reply.as_object_mut().unwrap().remove("result"),
            Some(json!(kind))
        );
        reply
    };
    assert_eq!(town.len(), STOPS.len(), "missing town checkpoint");
    for (frame, (tick, on_road, queued, delivered)) in town.iter().zip(STOPS) {
        let counts = &frame["census"];
        assert_eq!(counts["tick"], tick);
        assert_eq!(counts["total"], 16384);
        assert_eq!(counts["on_road"], on_road);
        assert_eq!(counts["queued"], queued);
        assert_eq!(counts["supply"]["delivered"], delivered);
        assert_eq!(
            census(counts.clone(), VIEWER_WORKERS),
            census(read("census"), 4)
        );
        camera(frame, [214.34, 39.43], if tick == 12610 { 0 } else { 2 });
        if tick == 360 || tick == 12610 {
            assert_eq!(frame["replay_state"]["fingerprint"], read("fingerprint"));
        }
    }
    assert!(stops.next().is_none());
    let [convoy] = road.as_slice() else {
        panic!("expected one road checkpoint")
    };
    camera(convoy, [361.48, -2047.06], 47);
    let last = town.last().unwrap();
    assert_eq!(
        census(convoy["census"].clone(), VIEWER_WORKERS),
        census(last["census"].clone(), VIEWER_WORKERS)
    );
    let state = &last["replay_state"];
    for field in ["fingerprint", "stock"] {
        assert_eq!(convoy["replay_state"][field], state[field]);
    }
    assert!(
        state["stock"]
            .as_array()
            .unwrap()
            .contains(&json!({"site":"store","good":"bread","units":4}))
    );
}
