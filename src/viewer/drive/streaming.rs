use super::{Action, Driver, Mode, Probes, open};
use crate::{regions, render::Renderer};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn replay(path: &Path, capture: bool, record: bool) -> Vec<u8> {
    let source = open(Some(path)).unwrap();
    let mut d = if capture {
        Driver::from_source(source, 60, false).unwrap()
    } else {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let renderer = Renderer::with_device(
            device,
            queue,
            "noop".into(),
            crate::render::Multisample::NOOP,
        )
        .unwrap();
        Driver::with_renderer(source, 60, renderer, Probes::Disabled, super::WINDOW_SIZE).unwrap()
    };
    d.execute(Action::Settle {}).unwrap();
    // Land that comes late is the subject: no frame waits for it.
    let pace = Action::WindowPace {
        on: true,
        frames: 0,
    };
    d.execute(pace).unwrap();
    d.execute(Action::Click {
        label: "Map".into(),
    })
    .unwrap();
    if record {
        d.execute(Action::ProfileStart {}).unwrap();
    }
    let mut bytes = Vec::new();
    let mut frame = |d: &mut Driver, action| {
        let f = d.frame(action).unwrap();
        serde_json::to_writer(&mut bytes, &f).unwrap();
        serde_json::to_writer(&mut bytes, &f.compact()).unwrap();
    };
    let jump = |at| Action::ClickMap { at };
    // Warm seam at x = ±1.92 m, then opposite far corners. A click
    // paints press, release (request), and layout, with no display tick.
    frame(&mut d, jump([-1.92, 0.]));
    frame(&mut d, jump([1.92, 0.]));
    let right = [168.96, -168.96];
    let left = [-168.96, 168.96];
    frame(&mut d, jump(right));
    frame(&mut d, Action::Advance { frames: 1 });
    if capture {
        frame(&mut d, Action::Capture {});
    }
    let publish = |d: &mut Driver| {
        let Mode::Survey(s) = &mut d.viewer.mode else {
            unreachable!()
        };
        s.stage(Instant::now() + Duration::from_secs(10)).unwrap();
    };
    for _ in 0..4 {
        publish(&mut d);
        frame(&mut d, Action::Advance { frames: 1 });
    }
    if capture {
        frame(&mut d, Action::Capture {});
    }
    frame(&mut d, jump(left));
    frame(&mut d, jump(right));
    for _ in 0..5 {
        publish(&mut d);
        frame(&mut d, Action::Advance { frames: 1 });
    }
    // At x = 157, column 5 ends 61 m away: inside prefetch,
    // outside coverage. Hold back both pages but not the image.
    frame(&mut d, jump([157., -168.96]));
    let report = json!(d.execute(Action::ProfileRead { after: 0 }).unwrap());
    let samples = report["samples"].as_array().unwrap();
    if record {
        check_samples(samples);
    } else {
        assert!(samples.is_empty());
    }
    bytes
}

fn check_samples(samples: &[Value]) {
    // At centre [2..5]² is warm. Only [5,2] survives the first jump
    // (15 evictions). Lose that cell plus the four new ones on reversal.
    // The second reversal abandons [0,7] before we release its result.
    let [a, b, c, d, e] = [[7, 0], [6, 0], [6, 1], [7, 1], [0, 7]].map(Some);
    let warm = (0, 0, None, 0, 0, 0, 0, 0, 0);
    // missing, oldest, pending, age, held, published, discarded, evicted, reloaded
    let expected = [
        warm,
        warm,
        warm,
        warm,
        warm,
        warm,
        warm,
        (4, 1, a, 1, 1, 0, 0, 15, 0),
        (4, 2, a, 2, 2, 0, 0, 0, 0),
        (4, 3, a, 3, 3, 0, 0, 0, 0),
        (3, 4, b, 1, 4, 1, 0, 0, 0),
        (2, 5, c, 1, 5, 1, 0, 0, 0),
        (1, 6, d, 1, 6, 1, 0, 0, 0),
        (0, 0, None, 0, 0, 1, 0, 0, 0),
        warm,
        (4, 1, e, 1, 1, 0, 0, 5, 0),
        (4, 2, e, 2, 2, 0, 0, 0, 0),
        (4, 3, e, 3, 3, 0, 0, 0, 0),
        (4, 1, e, 4, 4, 0, 0, 0, 0),
        (4, 2, e, 5, 5, 0, 0, 0, 0),
        (4, 3, a, 1, 6, 0, 1, 0, 0),
        (3, 4, b, 1, 7, 1, 0, 0, 1),
        (2, 5, c, 1, 8, 1, 0, 0, 1),
        (1, 6, d, 1, 9, 1, 0, 0, 1),
        (0, 0, None, 0, 0, 1, 0, 0, 1),
        warm,
        (2, 1, Some([5, 0]), 1, 0, 0, 0, 0, 0),
        (2, 2, Some([5, 0]), 2, 0, 0, 0, 0, 0),
    ];
    assert_eq!(samples.len(), expected.len());
    for (sample, (missing, oldest, pending, age, held, published, discarded, evicted, reloaded)) in
        samples.iter().zip(expected)
    {
        assert_eq!(
            sample["streaming"],
            json!({
                "covered":held==0,"ready":missing==0,
                "held_paints":held,"missing":missing,"oldest_missing_paints":oldest,
                "pending":pending,"pending_paints":age,"published":published,
                "discarded":discarded,"evicted":evicted,"reloaded":reloaded,
            }),
            "paint {}",
            sample["serial"]
        );
    }
}

fn compare(capture: bool) {
    struct Bake(std::path::PathBuf);
    impl Drop for Bake {
        fn drop(&mut self) {
            regions::STAGED_ONLY.set(false);
            if let Err(error) = std::fs::remove_file(&self.0) {
                eprintln!("removing {}: {error}", self.0.display());
            }
        }
    }
    let path = std::env::temp_dir().join(format!(
        "profile-stream-{}-{capture}.sqlite",
        std::process::id()
    ));
    let crate::Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../../scenes/range.jsonl")).unwrap()
    else {
        unreachable!()
    };
    regions::bake(recipe, &path).unwrap();
    let bake = Bake(path);
    // Even the first layout paint must not race the worker. Deliver only
    // explicitly staged results, with the same schedule in both runs.
    regions::STAGED_ONLY.set(true);
    let plain = replay(&bake.0, capture, false);
    let recorded = replay(&bake.0, capture, true);
    assert!(plain == recorded, "full/compact frame or capture changed");
}

#[test]
fn profile_streaming_replays_staged_corner_jumps() {
    compare(false);
}

#[test]
#[ignore = "offscreen held and covered captures; requires a wgpu adapter"]
fn profile_streaming_preserves_survey_frames_and_captures() {
    compare(true);
}
