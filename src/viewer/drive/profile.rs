use super::{Action, Driver, Mode, Reply};
use serde_json::{Value, json, to_vec};
use std::path::Path;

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
            let source = crate::viewer::open(Some(Path::new(scene))).unwrap();
            let mut d = Driver::from_source(source, 30, false).unwrap();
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
                    assert_eq!(serial, 4); // N press, release. No paint on reads or capture.
                    assert_eq!(samples[0]["ticks"], json!([1, 1]));
                    assert_eq!(samples[1]["ticks"], Value::Null);
                } else {
                    assert_eq!(serial, 21); // Two key taps; each of five clicks paints three times.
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
                assert_eq!(end, 5 + samples.len() as u64);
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
