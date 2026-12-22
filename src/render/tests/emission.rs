use super::*;
use crate::{Command, Session};

const BOTH: &str = include_str!("../../../scenes/emission.json");

#[test]
fn daylight_warm_dusk_tracks_the_two_colour_segments_only() {
    let mut s = Session::default();
    s.load_emission_fixture(include_str!("../../../scenes/dusk-unlit.json"))
        .unwrap();
    let mut frame = Frame::default();
    for minute in [720, 930, 1020, 1080, 1320] {
        s.execute(Command::SetTime { minute }).unwrap();
        s.prepare_frame(&mut frame, Camera::default(), 0.);
        let reference = crate::Environment::new(minute).unwrap().light();
        assert_eq!(frame.light.direction, reference.direction);
        if (841..1080).contains(&minute) {
            assert_ne!(frame.light.direct, reference.direct);
        } else {
            assert_eq!(frame.light, reference);
        }
    }
}

#[test]
fn emission_only_replaces_existing_finish_bytes() {
    let world = load("town");
    let mut s = Session::default();
    s.load_emission_fixture(BOTH).unwrap();
    let lamps = s.emission.unwrap().lamps;
    let mut tagged = 0;
    for (id, site) in &world.sites {
        let plain = Mesh::sites(&mut [(id, site)]);
        let lit = Mesh::default().with_sites::<false>(&mut [(id, site)], Some(lamps));
        assert_eq!(plain.indices, lit.indices);
        // A lit pane in a part placement lights its instance's glazing
        // slot: the finish byte of the pose paint.
        let placed = |m: &Mesh| -> Vec<u8> {
            m.blocks
                .placed
                .iter()
                .map(|(_, p)| bytemuck::bytes_of(p)[15])
                .collect()
        };
        let lit_panes = placed(&plain)
            .iter()
            .zip(placed(&lit))
            .filter(|(a, b)| **a != *b)
            .count();
        let count = 8 * lit_panes
            + plain
                .vertices
                .iter()
                .zip(lit.vertices)
                .filter(|(a, b)| a.paint[3] != b.paint[3])
                .count();
        let panes = if site.door.is_some() { 2 } else { 0 };
        let cap = usize::from(site.landmark == Some(crate::Landmark::Lantern));
        assert_eq!(count, 8 * (panes + cap), "{id}");
        tagged += count;
    }
    assert_eq!(tagged, 8 * (224 + 16));
}

#[test]
#[ignore = "emission night render check; requires a wgpu adapter"]
fn daylight_emission_lights_night_frames_and_leaves_daylight_unchanged() {
    let mut s = Session::default();
    for line in include_str!("../../../scenes/town.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s.execute(Command::Step { ticks: 900 }).unwrap();
    let c = Camera {
        target: [-58., -50.],
        target_y: 1.,
        span: 36.,
        yaw: -19.,
        tilt: Some(45.),
        size: [720, 450],
    }
    .resolve()
    .unwrap();
    let mut renderer = Renderer::new().unwrap();
    let target = renderer.target(c.size);
    let plain = renderer.upload(&s.world, None).unwrap();
    let mut frame = Frame::default();
    s.load_emission_fixture(BOTH).unwrap();
    for (minute, expect_diff) in [(720, false), (1320, true)] {
        s.execute(Command::SetTime { minute }).unwrap();
        s.prepare_frame(&mut frame, c, s.world.height_bounds()[0]);
        renderer.draw(&plain, c, &target, None, &frame);
        let reference = renderer.readback(&target.output).unwrap();
        let g = s
            .emission
            .as_mut()
            .unwrap()
            .upload(&renderer, &s.world)
            .unwrap();
        renderer.draw(g, c, &target, None, &frame);
        let actual = renderer.readback(&target.output).unwrap();
        assert_eq!(reference != actual, expect_diff, "minute {minute}");
    }
}
