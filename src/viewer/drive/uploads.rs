use super::{Action, Driver, Mode, Probes, egui, open, render};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn driver(path: &Path) -> Driver {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let renderer =
        render::Renderer::with_device(device, queue, "noop".into(), render::Multisample::NOOP)
            .unwrap();
    Driver::with_renderer(
        open(Some(path)).unwrap(),
        60,
        renderer,
        Probes::Disabled,
        super::WINDOW_SIZE,
    )
    .unwrap()
}

fn read(d: &mut Driver) -> Value {
    json!(d.execute(Action::ProfileRead { after: 0 }).unwrap())
}

// Independent of UploadBytes: count elements supplied at the egui boundary.
thread_local! {
    static UI: std::cell::Cell<u64> = const {std::cell::Cell::new(0)};
}

pub(super) fn supplied(jobs: &[egui::ClippedPrimitive], pixels: usize) {
    let mut bytes = 4 * pixels;
    for job in jobs {
        if let egui::epaint::Primitive::Mesh(mesh) = &job.primitive {
            bytes += 20 * mesh.vertices.len() + 4 * mesh.indices.len();
        }
    }
    UI.set(UI.get() + bytes as u64);
}

fn start(d: &mut Driver) {
    d.execute(Action::ProfileStart {}).unwrap();
    render::SUBMITTED_BYTES.set(0);
    UI.set(0);
}

fn check_totals(reply: &Value) {
    let sum = |class: &str| {
        reply["samples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["upload_bytes"][class].as_u64().unwrap())
            .sum::<u64>()
    };
    assert_eq!(
        sum("static_scene") + sum("dynamic") + sum("region_pages"),
        render::SUBMITTED_BYTES.get()
    );
    assert_eq!(sum("ui"), UI.get());
}

#[test]
fn profile_uploads_separate_initial_geometry_and_cached_ui() {
    // Geometry belongs to the loaded map; keep the cached UI within its
    // own budget as text and layout change. check_totals independently
    // compares the exact tessellated bytes at the renderer boundary.
    for (scene, most) in [("town", 4_200_000), ("supply", 200_000)] {
        let mut d = driver(Path::new(&format!("scenes/{scene}.jsonl")));
        // Smoking chimneys are never idle.
        let still = json!({"op":"control","control":"effect","effect":"wind","on":false});
        d.execute(serde_json::from_value(still).unwrap()).unwrap();
        d.execute(Action::Advance { frames: 1 }).unwrap();
        assert_eq!(
            read(&mut d),
            json!({"result":"profile_read","overrun":0,"samples":[]})
        );
        start(&mut d);
        let frame = json!(d.execute(Action::Advance { frames: 1 }).unwrap());
        assert_eq!(frame["stats"]["draw_calls"], 0);
        let reply = read(&mut d);
        let initial = reply["initial_geometry_bytes"].as_u64().unwrap();
        assert!((1..=most).contains(&initial), "{scene}: {initial}");
        let ui = reply["samples"][0]["upload_bytes"]["ui"].as_u64().unwrap();
        assert!((1..=100 * 1024).contains(&ui));
        assert_eq!(
            reply["samples"][0]["upload_bytes"],
            json!({"static_scene":0,"dynamic":0,"region_pages":0,"ui":ui})
        );
        check_totals(&reply);

        d.execute(Action::ProfileStop {}).unwrap();
        let outside = json!(d.execute(Action::Advance { frames: 1 }).unwrap());
        assert!(outside.get("upload_bytes").is_none());
        assert_eq!(read(&mut d), reply);

        if scene == "town" {
            d.execute(Action::Click {
                label: "Next".into(),
            })
            .unwrap();
            start(&mut d);
            d.execute(Action::Click {
                label: "Replace map".into(),
            })
            .unwrap();
            let edited = read(&mut d);
            assert!(
                edited["samples"][1]["upload_bytes"]["static_scene"]
                    .as_u64()
                    .unwrap()
                    > 0
            );
            assert_eq!(edited["samples"][2]["upload_bytes"]["static_scene"], 0);
            check_totals(&edited);
            start(&mut d);
            assert_eq!(read(&mut d)["initial_geometry_bytes"], initial);
        } else {
            start(&mut d);
            d.execute(Action::Key {
                key: "N".into(),
                hold: 0,
            })
            .unwrap();
            let stepped = read(&mut d);
            // One newly visible carrier: camera and sky frames + 32 B pose.
            // The lamps are as they were.
            assert_eq!(
                stepped["samples"][0]["upload_bytes"]["dynamic"],
                2 * 240 + 32
            );
            assert_eq!(stepped["samples"][1]["upload_bytes"]["dynamic"], 0);
            check_totals(&stepped);
        }
    }
}

// One paint, two real Viewer::show calls. Skip the UI composite: this
// isolates the scene submissions, which end before egui accepts a layout.
fn relayout(d: &mut Driver) {
    let input = egui::RawInput {
        time: Some(d.clock.seconds()),
        focused: true,
        ..Default::default()
    };
    d.viewer.recording.begin();
    let mut submitted = 0;
    let mut out = d.ctx.run_ui(input, |ui| {
        d.viewer.show(ui).unwrap();
        if ui.ctx().current_pass_index() == 0 {
            submitted = render::SUBMITTED_BYTES.get();
            assert!(submitted > 0);
            ui.ctx().request_discard("repeat layout after the upload");
        } else {
            assert_eq!(render::SUBMITTED_BYTES.get(), submitted);
            assert_eq!(d.viewer.stats.draw_calls, 0);
        }
    });
    out.textures_delta.clear();
    assert_eq!(out.platform_output.num_completed_passes, 2);
    d.viewer.recording.finish(None, None);
}

#[test]
fn profile_uploads_survive_a_second_layout_pass() {
    let mut d = driver(Path::new("scenes/courtyard.json"));
    let Mode::Edit(w) = &mut d.viewer.mode else {
        unreachable!()
    };
    // A different terrain forces a fresh upload. Load just Supply's
    // map, without its trial: the two frames and the lamps, no walkers.
    let map = include_str!("../../../scenes/supply.jsonl")
        .lines()
        .next()
        .unwrap();
    w.editor.edit(serde_json::from_str(map).unwrap());
    assert!(w.editor.dirty);
    start(&mut d);
    relayout(&mut d);
    let reply = read(&mut d);
    assert_eq!(reply["samples"].as_array().unwrap().len(), 1);
    let bytes = &reply["samples"][0]["upload_bytes"];
    let scene = bytes["static_scene"].as_u64().unwrap();
    assert!((1..=200_000).contains(&scene), "{scene}");
    let dynamic = bytes["dynamic"].as_u64().unwrap();
    // The list of lamps and the walls round them is 100 KB, full or not.
    assert!((1..=110_000).contains(&dynamic), "{dynamic}");
    assert_eq!(bytes["region_pages"], 0);
    check_totals(&reply);

    // Streamed uploads happen only in survey mode. Repeat the held
    // page check there so region_pages has a nonzero first pass too.
    held_page(true);
}

#[test]
fn profile_uploads_count_a_page_while_the_previous_image_is_held() {
    held_page(false);
}

fn held_page(rerun: bool) {
    struct Bake(std::path::PathBuf);
    impl Drop for Bake {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let path = std::env::temp_dir().join(format!(
        "upload-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let recipe = crate::Recipe {
        landscape: crate::Landscape::Highlands,
        seed: 73,
        side: 384,
        homes: 0,
        trees: 0,
        rocks: 0,
        ..Default::default()
    };
    crate::regions::bake(recipe, &path).unwrap();
    let bake = Bake(path);
    let mut d = driver(&bake.0);
    d.execute(Action::Settle {}).unwrap();
    d.execute(Action::Click {
        label: "Map".into(),
    })
    .unwrap();
    d.execute(Action::ClickMap { at: [96., -96.] }).unwrap();
    // The click may already publish some of [6,2], [5,1]. Stage up to the
    // third result between paints, just like settle, never racing the worker.
    for _ in 0..3 {
        let Mode::Survey(s) = &mut d.viewer.mode else {
            unreachable!()
        };
        let r = s.status.as_ref().unwrap();
        let key = r.pending.unwrap();
        let published = r.published;
        s.stage(Instant::now() + Duration::from_secs(10)).unwrap();
        start(&mut d);
        let f = if rerun && key == [6, 1] {
            relayout(&mut d);
            d.frame(Action::Observe {}).unwrap()
        } else {
            d.frame(Action::Advance { frames: 1 }).unwrap()
        };
        let status = f.view.regions.unwrap();
        assert_eq!(status.published, published + 1);
        assert!(status.resident.contains(&key));
        if key == [6, 1] {
            assert!(!status.covered);
            assert_eq!(f.view.stats.draw_calls, 0);
            let reply = read(&mut d);
            let bytes = &reply["samples"][0]["upload_bytes"];
            // Full dry cell, no props: 49² vertices at 16 B and 48² quads
            // with six 4 B indices each. Zero writes from drawing.
            assert_eq!(bytes["region_pages"], 93_712);
            assert_eq!(bytes["dynamic"], 0);
            assert_eq!(bytes["static_scene"], 0);
            check_totals(&reply);
            return;
        }
    }
    panic!("expected terrain page [6,1]");
}
