//! Exercise the same private fork and sidebar without a window or GPU.
use super::{Comparison, Duration, Editor, Playback, Route, egui};
use crate::{
    Command, Motion,
    scenario::{Scenario, TempDir, fixture},
    viewer::{
        Recorder, Workbench, sidebar,
        tests::{button, key},
    },
};
use serde_json::{json, to_vec};
use std::{fs, sync::Arc};

fn delivery() -> (TempDir, Arc<Scenario>, Command) {
    let mut scene = include_str!("../../../scenes/production.jsonl").lines();
    let (root, scenario) = fixture(scene.next().unwrap());
    let mut writer = scenario.play("mill").unwrap();
    let start: Command = serde_json::from_str(scene.next().unwrap()).unwrap();
    writer.execute(start.clone()).unwrap();
    writer.execute(Command::Step { ticks: 240 }).unwrap();
    writer.save_slot("grain", 0).unwrap();
    (root, Arc::new(scenario), start)
}

#[test]
fn slot_open_and_reload_match_recorded_play_before_and_after_the_turn() {
    let (root, scenario, start) = delivery();
    let mut editor = Editor::slot(scenario.clone(), "mill", "grain").unwrap();
    // A replay, an explicit checkpoint with the prefix still available,
    // then a checkpoint after the full journal was retired.
    for (revision, epoch, tick) in [(1, 1, 240), (2, 1, 300), (3, 2, 540)] {
        let mut opened = Editor::slot(scenario.clone(), "mill", "grain").unwrap();
        editor = editor.saved.as_ref().unwrap().reload().unwrap();
        let mut play = scenario.play("mill").unwrap();
        let (actual, report) = play.open_slot("grain").unwrap();
        assert_eq!((actual, report.target.tick), (revision, tick));
        assert_eq!(report.target.epoch, epoch, "revision {revision}");
        assert_eq!(report.checkpoint.is_some(), revision != 1);
        for view in [&opened, &editor] {
            let saved = view.saved.as_ref().unwrap();
            assert_eq!(saved.revision, actual);
            assert_eq!(to_vec(&saved.report).unwrap(), to_vec(&report).unwrap());
        }
        for cmd in [
            Command::Step { ticks: 0 },
            Command::Inspect {},
            Command::Fingerprint {},
            Command::Step { ticks: 60 },
            Command::Inspect {},
            Command::Fingerprint {},
        ] {
            let expected = to_vec(&play.execute(cmd.clone()).unwrap()).unwrap();
            for view in [&mut opened, &mut editor] {
                let reply = view.session.execute(cmd.clone()).unwrap();
                assert!(
                    to_vec(&reply).unwrap() == expected,
                    "revision {revision}: {cmd:?}"
                );
            }
        }
        if revision == 2 {
            // Start with a real replay prefix, then exceed its clock-stop
            // budget rather than relying on retirement on checkpoint open.
            play.execute(start.clone()).unwrap();
            for _ in 0..257 {
                play.execute(Command::Step { ticks: 1 }).unwrap();
            }
            play.execute(Command::Step { ticks: 540 - 257 }).unwrap();
            assert!(
                play.save_slot("grain", revision)
                    .unwrap_err()
                    .contains("full journal unavailable")
            );
        }
        if revision < 3 {
            play.save_checkpoint("grain", revision).unwrap();
        }
    }

    // One byte short of 160, then exactly 160. Neither prefix may split a glyph.
    for prefix in ["", "a"] {
        let bad = format!("{prefix}{}", "界".repeat(200));
        fs::write(
            root.0.join("mill/manifest.json"),
            json!({bad:0}).to_string(),
        )
        .unwrap();
        let error = editor.saved.as_ref().unwrap().reload().err().unwrap();
        assert_eq!(
            error,
            format!(
                "invalid manifest: unknown field `{prefix}{}…",
                "界".repeat(42)
            )
        );
    }
}

#[test]
fn failed_reload_click_preserves_playback() {
    let (_root, scenario, _) = delivery();
    let mut bench = Workbench::new(Editor::slot(scenario.clone(), "mill", "grain").unwrap());
    let mut writer = scenario.play("mill").unwrap();
    writer.open_slot("grain").unwrap(); // Force Reload to fail on a busy slot.
    let ctx = egui::Context::default();
    let frame = |bench: &mut Workbench, events| {
        let input = egui::RawInput {
            events,
            focused: true,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| sidebar(ui, bench, &mut Recorder::default()));
        out.textures_delta.clear(); // No renderer in this test.
        out.shapes
    };
    let pos = frame(&mut bench, vec![])
        .into_iter()
        .find_map(|s| match s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Reload slot" => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            _ => None,
        })
        .unwrap();
    frame(
        &mut bench,
        vec![egui::Event::PointerMoved(pos), button(pos, true)],
    );

    // This sidebar test skips begin_frame, so step_time can't detect fall-through.
    let world = &bench.editor.session.world;
    let route = Route::Between {
        from: "store".into(),
        to: "mill".into(),
    };
    let trip = Motion::forecast(world, route, 2., 0.6, 1.8).unwrap();
    let pin = Comparison::pin(&bench.editor.session, &trip);
    let expected = to_vec(&pin).unwrap();
    bench.playback = Playback {
        lane: 1,
        request: 2,
        step_time: Duration::from_millis(7),
        comparison: Some(pin),
        ..Default::default()
    };
    // The Step key catches a failed reload falling through to the controls.
    frame(&mut bench, vec![button(pos, false), key(egui::Key::N)]);
    assert_eq!(bench.editor.session.traffic().unwrap().tick, 240);
    assert_eq!(
        bench.editor.error.as_deref(),
        Some("cannot open slot: slot busy: another writer")
    );
    let p = &bench.playback;
    assert_eq!(
        (p.lane, p.request, p.step_time),
        (1, 2, Duration::from_millis(7))
    );
    assert_eq!(to_vec(p.comparison.as_ref().unwrap()).unwrap(), expected);

    // Release the lock and retry the same button against a newer save.
    writer.execute(Command::Step { ticks: 60 }).unwrap();
    writer.save_checkpoint("grain", 1).unwrap();
    drop(writer);
    let home = bench.navigation.camera();
    bench.navigation.jump([13.25, -7.375]);
    frame(&mut bench, vec![button(pos, true)]);
    assert_ne!(bench.navigation.camera(), home);
    bench.playback.advanced = Some([241, 242]);
    frame(&mut bench, vec![button(pos, false)]);
    assert!(bench.editor.error.is_none());
    assert_eq!(bench.editor.saved.as_ref().unwrap().revision, 2);
    assert_eq!(bench.editor.session.traffic().unwrap().tick, 300);
    assert_eq!(bench.navigation.camera(), home);
    let p = &bench.playback;
    assert!(!p.playing());
    assert_eq!((p.lane, p.request), (0, 0));
    assert!(p.comparison.is_none() && p.advanced.is_none());
}
