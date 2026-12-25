use super::{Action, Driver, Mode, Reply};
use serde_json::{Value, json, to_vec};
use std::path::Path;

#[test]
fn profile_times_only_accepted_batches_across_ui_passes() {
    use super::{DisplayTime, Event, Key, Probes, egui};
    use crate::viewer::{Editor, Playback, Probe, Recorder};
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    let mut r = Recorder::default();
    r.start(|| {
        thread_local! { static NOW: Cell<Instant> = Cell::new(Instant::now()); }
        NOW.with(|t| t.replace(t.get() + Duration::from_nanos(7)))
    });
    let ctx = egui::Context::default();
    let mut playback = Playback::default();
    let mut editor = Editor::load(include_str!("../../../scenes/walk.jsonl")).unwrap();

    // 120 Hz display, 60 Hz simulation. Each update takes one 7 ns gap plus
    // two per batch (start and end); only the inner 7 ns counts as step.
    for (frame, key, rerun, playing, ticks, step, update) in [
        (0, None, false, false, None, 0, 7), // Paused.
        (0, Some(Key::P), false, true, None, 0, 7),
        (1, None, false, true, None, 0, 7), // Half a tick due.
        (2, None, false, true, Some([181, 181]), 7, 21),
        (8, None, true, true, Some([182, 184]), 7, 28), // Three ticks, then a 7 ns rerun.
        (10, Some(Key::N), false, false, Some([185, 186]), 14, 35), // Due batch plus N.
        (11, None, false, false, None, 0, 7),
        (12, Some(Key::P), false, true, None, 0, 7),
        (44, None, false, false, None, 0, 7), // 16 due: refuse and pause.
    ] {
        let clock = DisplayTime { frame, hz: 120 };
        playback.display_time = Some(clock);
        playback.advanced = None;
        let input = egui::RawInput {
            time: Some(clock.seconds()),
            focused: true,
            events: key
                .into_iter()
                .flat_map(|key| {
                    [true, false].map(|pressed| Event::Key {
                        key,
                        pressed,
                        physical_key: None,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    })
                })
                .collect(),
            ..Default::default()
        };
        r.begin();
        let mut out = ctx.run_ui(input, |ui| {
            r.lap(|p| &mut p.ui_ns);
            playback.begin_frame(ui, &mut editor, &mut r);
            playback.controls(ui, &mut editor, &Probe::default(), &mut r);
            r.lap(|p| &mut p.update_ns);
            if rerun && ui.ctx().current_pass_index() == 0 {
                ui.ctx().request_discard("exercise a second controls pass");
            }
        });
        out.textures_delta.clear(); // No painter in the controls harness.
        r.finish(playback.advanced, None);
        assert_eq!(
            out.platform_output.num_completed_passes,
            if rerun { 2 } else { 1 }
        );
        assert_eq!(playback.playing(), playing, "frame {frame}");
        let reply = json!(Reply::profile_read(&r, &Probes::Disabled, r.serial - 1));
        let sample = &reply["samples"][0];
        assert_eq!(sample["ticks"], json!(ticks), "frame {frame}");
        assert_eq!(sample["step_ns"], step, "frame {frame}");
        assert_eq!(sample["update_ns"], update, "frame {frame}");
        assert!(sample["step_ns"].as_u64().unwrap() <= sample["update_ns"].as_u64().unwrap());
    }
}

#[test]
#[ignore = "offscreen CPU recording; requires a wgpu adapter"]
fn profile_preserves_frames_captures_and_fingerprints() {
    for (scene, trace) in [
        (
            "scenes/supply.jsonl",
            include_str!("../../../tests/traces/compact.jsonl"),
        ),
        (
            "scenes/shift.jsonl",
            include_str!("../../../tests/traces/daylight.jsonl"),
        ),
    ] {
        let replay = |record| {
            let source = super::open(Some(Path::new(scene))).unwrap();
            let mut d = Driver::from_source(source, 30, false).unwrap();
            // A recorded frame is always drawn; the others are compared with it.
            d.every_frame = true;
            if record {
                assert_eq!(
                    json!(d.execute(Action::ProfileStart {}).unwrap()),
                    json!({"result":"profile_start","serial":2})
                );
            }
            let mut bytes = vec![];
            let reads = [r#"{"op":"replay_state"}"#, r#"{"op":"capture"}"#];
            for line in trace.lines().chain(reads) {
                let reply = d.execute(serde_json::from_str(line).unwrap()).unwrap();
                bytes.extend(to_vec(&reply).unwrap());
                let Reply::Frame(frame) = reply else {
                    unreachable!()
                };
                assert!(json!(frame.view).get("step_ns").is_none());
                bytes.extend(to_vec(&frame.compact()).unwrap());
            }
            let read =
                |d: &mut Driver, after| json!(d.execute(Action::ProfileRead { after }).unwrap());
            let first = read(&mut d, 0);
            assert!(first.get("gpu").is_none());
            assert_eq!(first, read(&mut d, 0));
            assert_eq!(d.clock.frame, 0);
            let samples = first["samples"].as_array().unwrap();
            assert!(samples.iter().all(|sample| sample.get("gpu").is_none()));
            if record {
                let serial = samples.last().unwrap()["serial"].as_u64().unwrap();
                assert_eq!(serial, 2 + samples.len() as u64);
                if scene == "scenes/supply.jsonl" {
                    assert_eq!(serial, 5); // N press, release, refresh. No paint on reads or capture.
                    assert_eq!(samples[0]["ticks"], json!([1, 1]));
                    assert_eq!(samples[1]["ticks"], Value::Null);
                } else {
                    // A key tap paints three times and a set value twice.
                    let taps = trace.matches(r#""op":"key""#).count();
                    let sets = trace.matches(r#""op":"set""#).count();
                    assert_eq!(serial, 2 + 3 * taps as u64 + 2 * sets as u64);
                    assert!(samples.iter().all(|s| s["ticks"] == Value::Null));
                }
                assert_eq!(
                    read(&mut d, serial - 1)["samples"],
                    json!([samples.last().unwrap()])
                );
            } else {
                assert!(samples.is_empty());
            }
            d.execute(Action::Key {
                key: "P".into(),
                hold: 1,
            })
            .unwrap();
            let stopped = json!(d.execute(Action::ProfileStop {}).unwrap());
            let page = read(&mut d, 0);
            if record {
                let end = stopped["serial"].as_u64().unwrap();
                // P press, one held frame, release and refresh.
                assert_eq!(end, 6 + samples.len() as u64);
                let start = if scene == "scenes/supply.jsonl" { 2 } else { 1 };
                assert_eq!(
                    page["samples"][samples.len() + 1]["ticks"],
                    json!([start, start + 1])
                );
            }
            bytes.extend(to_vec(&d.execute(Action::Advance { frames: 1 }).unwrap()).unwrap());
            assert_eq!(read(&mut d, 0), page);
            assert_eq!(d.clock.frame, 2);
            let Mode::Edit(w) = &d.viewer.mode else {
                unreachable!()
            };
            let s = &w.editor.session;
            (bytes, s.traffic().unwrap().fingerprint(&s.world))
        };
        let (clean, reference) = replay(false);
        let (sampled, actual) = replay(true);
        assert!(clean == sampled, "{scene}: full/compact or PNG changed");
        assert_eq!(reference, actual);
    }
}
