use super::{Action, Driver, Source};
use crate::{
    render::{
        EFFECTS, Effect, ScenePass,
        timestamps::{GpuPasses, PassRun},
    },
    viewer::{Control, Editor},
};
use base64::{Engine, engine::general_purpose::STANDARD};

const DIR: &str = "target/effects";

// The scene texture, written to target/effects/{name}.png.
fn save(d: &Driver, name: &str) -> String {
    let v = &d.viewer;
    let png = v
        .renderer
        .png_base64(&v.surface.as_ref().unwrap().0.output)
        .unwrap();
    let path = std::path::Path::new(DIR).join(format!("{name}.png"));
    std::fs::write(path, STANDARD.decode(&png).unwrap()).unwrap();
    png
}

// The scene passes the newest timed frame ran, in encoding order, or None
// where the adapter has no timestamp queries. F4 must be open. The sky
// pass is skipped at wide zooms, so checks name only the passes they test.
fn timed(d: &mut Driver) -> Option<Vec<ScenePass>> {
    match d.frame(Action::GpuStatus {}).unwrap().view.passes.unwrap() {
        GpuPasses::NotMeasured => None,
        GpuPasses::Off => panic!("passes are not timed with F4 open"),
        GpuPasses::Measured { passes } => Some(
            passes
                .iter()
                .filter(|p| matches!(p.run, PassRun::Ran { .. }))
                .map(|p| p.pass)
                .collect(),
        ),
    }
}

fn key(key: &str) -> Action {
    Action::Key {
        key: key.into(),
        hold: 0,
    }
}

fn effect(effect: Effect, on: bool) -> Action {
    Action::Control(Control::Effect { effect, on })
}

// Effects are presentation only. Switching every one of them mid-play
// leaves the street's tick and fingerprint where an untouched run is, while
// the picture changes. The working street has no water, so the river
// scene shows that switch. Captures go to target/effects.
#[test]
#[ignore = "offscreen effects; requires a wgpu adapter"]
fn effects_change_the_picture_but_not_the_street() {
    let street = include_str!("../../../tests/dispatch/working-street.jsonl")
        .lines()
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::create_dir_all(DIR).unwrap();
    let advance = || Action::Advance { frames: 60 };
    let run = |toggle: bool| {
        let editor = Editor::load(&street).unwrap();
        let mut d =
            Driver::from_source(Source::Editor(Box::new(editor)), crate::TICK_HZ, false).unwrap();
        d.execute(key("P")).unwrap();
        if toggle {
            d.execute(key("F4")).unwrap();
        }
        d.execute(advance()).unwrap();
        if toggle {
            let passes = timed(&mut d);
            eprintln!("timed passes: {passes:?}");
            if let Some(passes) = passes {
                assert_eq!(passes.first(), Some(&ScenePass::Shadow));
                assert!(passes.contains(&ScenePass::Camera));
                // The smoke of its hearths comes last.
                assert_eq!(passes.last(), Some(&ScenePass::Water));
            }
            let on = save(&d, "all-on");
            for row in &EFFECTS {
                d.execute(effect(row.effect, false)).unwrap();
                save(&d, &format!("{:?}-off", row.effect).to_lowercase());
                d.execute(effect(row.effect, true)).unwrap();
            }
            for row in &EFFECTS {
                d.execute(effect(row.effect, false)).unwrap();
            }
            let f = d.frame(Action::Observe {}).unwrap();
            assert_eq!(f.view.effects_off.len(), EFFECTS.len());
            assert!(save(&d, "all-off") != on, "no effect changed the street");
        }
        d.execute(advance()).unwrap();
        // With sun shadows off the shadow pass is neither drawn nor timed.
        if toggle && let Some(passes) = timed(&mut d) {
            assert!(!passes.contains(&ScenePass::Shadow), "{passes:?}");
            assert!(passes.contains(&ScenePass::Camera), "{passes:?}");
        }
        let f = d.frame(Action::Observe {}).unwrap();
        let t = f.traffic.unwrap();
        let street = (t.tick, t.fingerprint(f.world.unwrap()));
        if toggle {
            // Paused, the street reuses its picture after the one frame
            // drawn with shadows back on; F4 still reads that frame.
            d.execute(key("P")).unwrap();
            d.execute(effect(Effect::Shadows, true)).unwrap();
            d.execute(Action::Advance { frames: 20 }).unwrap();
            if let Some(passes) = timed(&mut d) {
                assert_eq!(passes.first(), Some(&ScenePass::Shadow));
            }
        }
        street
    };
    let plain = run(false);
    assert!(plain.0 > 60);
    assert_eq!(run(true), plain);

    // The F8 panel reaches the same control at the river's spillway.
    let mut d = Driver::new(Some(std::path::Path::new("scenes/river.jsonl"))).unwrap();
    d.execute(Action::Settle {}).unwrap();
    let on = save(&d, "river-on");
    d.execute(key("F8")).unwrap();
    let f = d
        .frame(Action::Click {
            label: "Water surface".into(),
        })
        .unwrap();
    assert_eq!(f.view.effects_off, [Effect::Water]);
    assert!(
        save(&d, "river-water-off") != on,
        "water switch changed nothing"
    );

    // The surface clock also turns the mill wheel, so it keeps turning
    // with the water surface off.
    let mut d = Driver::new(Some(std::path::Path::new(
        "scenes/riverside-cart-road.jsonl",
    )))
    .unwrap();
    d.execute(Action::Control(Control::Focus { id: "plot2".into() }))
        .unwrap();
    // Let the camera finish its glide, so only the wheel can move.
    d.execute(Action::Advance { frames: 120 }).unwrap();
    let f = d.frame(effect(Effect::Water, false)).unwrap();
    assert!(f.view.turning_pieces > 0);
    let camera = f.view.camera;
    let before = save(&d, "wheel-water-off");
    let f = d.frame(Action::Advance { frames: 18 }).unwrap();
    assert!(f.view.camera == camera, "the camera still moves");
    assert!(save(&d, "wheel-later") != before, "the wheel stopped");
}
