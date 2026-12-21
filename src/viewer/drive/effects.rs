use super::{Action, Driver, Source};
use crate::{
    render::EFFECTS,
    viewer::{Control, Editor},
};
use base64::{Engine, engine::general_purpose::STANDARD};

// Effects are presentation only. Switching every one of them mid-play
// leaves the street's tick and fingerprint where an untouched run is, while
// the picture changes. Captures of each effect off go to target/effects.
#[test]
#[ignore = "offscreen effects; requires a wgpu adapter"]
fn effects_change_the_picture_but_not_the_street() {
    let street = include_str!("../../../tests/dispatch/working-street.jsonl")
        .lines()
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");
    let dir = std::path::Path::new("target/effects");
    std::fs::create_dir_all(dir).unwrap();
    let key = |k: &str| Action::Key {
        key: k.into(),
        hold: 0,
    };
    let advance = || Action::Advance { frames: 60 };
    let effect = |effect, on| Action::Control(Control::Effect { effect, on });
    let run = |toggle: bool| {
        let editor = Editor::load(&street).unwrap();
        let mut d =
            Driver::from_source(Source::Editor(Box::new(editor)), crate::TICK_HZ, false).unwrap();
        let save = |d: &Driver, name: &str| {
            let v = &d.viewer;
            let png = v
                .renderer
                .png_base64(&v.surface.as_ref().unwrap().0.output)
                .unwrap();
            std::fs::write(
                dir.join(format!("{name}.png")),
                STANDARD.decode(&png).unwrap(),
            )
            .unwrap();
            png
        };
        d.execute(key("P")).unwrap();
        d.execute(advance()).unwrap();
        if toggle {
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
            assert_ne!(save(&d, "all-off"), on);
        }
        d.execute(advance()).unwrap();
        let f = d.frame(Action::Observe {}).unwrap();
        let t = f.traffic.unwrap();
        let state = (t.tick, t.fingerprint(f.world.unwrap()));
        if toggle {
            // The F8 panel reaches the same control: lamps at night.
            for row in &EFFECTS {
                d.execute(effect(row.effect, true)).unwrap();
            }
            d.execute(key("F8")).unwrap();
            d.execute(Action::Control(Control::SetTime { minute: 1320 }))
                .unwrap();
            save(&d, "night-on");
            let f = d
                .frame(Action::Click {
                    label: "Night lamps".into(),
                })
                .unwrap();
            assert_eq!(f.view.effects_off, [crate::render::Effect::Lamps]);
            save(&d, "night-lamps-off");
        }
        state
    };
    let plain = run(false);
    assert!(plain.0 > 60);
    assert_eq!(run(true), plain);
}
