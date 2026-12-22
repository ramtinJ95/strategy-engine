use super::{Action, Driver, Source};
use crate::{
    render::{EFFECTS, Effect, timestamps::GpuPasses},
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

// The scene passes timed on the last frames, or None where the adapter
// has no timestamp queries.
fn timed(d: &mut Driver) -> Option<Vec<&'static str>> {
    match d.frame(Action::GpuStatus {}).unwrap().view.passes.unwrap() {
        GpuPasses::NotMeasured => None,
        GpuPasses::Measured { passes } => Some(passes.iter().map(|p| p.pass).collect()),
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
        d.execute(Action::Key {
            key: "P".into(),
            hold: 0,
        })
        .unwrap();
        d.execute(advance()).unwrap();
        if toggle {
            let passes = timed(&mut d);
            eprintln!("timed passes: {passes:?}");
            if let Some(passes) = passes {
                assert_eq!(passes, ["shadow", "camera"]);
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
            assert_eq!(passes, ["camera"]);
        }
        let f = d.frame(Action::Observe {}).unwrap();
        let t = f.traffic.unwrap();
        (t.tick, t.fingerprint(f.world.unwrap()))
    };
    let plain = run(false);
    assert!(plain.0 > 60);
    assert_eq!(run(true), plain);

    // The F8 panel reaches the same control at the river's spillway.
    let mut d = Driver::new(Some(std::path::Path::new("scenes/river.jsonl"))).unwrap();
    d.execute(Action::Settle {}).unwrap();
    let on = save(&d, "river-on");
    d.execute(Action::Key {
        key: "F8".into(),
        hold: 0,
    })
    .unwrap();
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
}
