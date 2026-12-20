//! The resident frame must use the same light before and after submission.
use super::*;
use crate::Session;
use glam::{DVec3, Vec3};

#[test]
#[ignore = "offscreen traffic caster; requires a wgpu adapter"]
fn traffic_retains_an_invisible_walker_whose_shadow_enters_the_image() {
    let c = Camera {
        span: 8.,
        tilt: Some(60.),
        yaw: 0.,
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let mut session = Session::default();
    for line in include_str!("../../../scenes/town.jsonl").lines() {
        session
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    // Isolate one walker over level ground and keep its actual stride/heading.
    let mut traffic = session.traffic().unwrap().clone();
    traffic.agents.truncate(1);
    traffic.agents[0].position = Some(DVec3::new(-9.5, 1.12, 0.));
    let mut noon = Frame::default();
    traffic.poses(&mut noon, c);
    assert_eq!(noon.len(), 0);

    // Stress the predicate below the public daylight range. The old
    // noon-only predicate rejected this caster even at 15 degrees.
    let mut low = Frame::default();
    low.light.direction = Vec3::new(-1., 15f32.to_radians().tan(), 0.);
    let mut empty = Frame {
        light: low.light,
        ..Frame::default()
    };
    traffic.poses(&mut low, c);
    assert_eq!(low.len(), 1);
    let mut r = Renderer::new().unwrap();
    let g = r.upload(&World::default(), None).unwrap();
    let target = r.target(c.size);
    let mut draw = |frame: &Frame| {
        let stats = r.draw(&g, c, &target, None, frame);
        assert_eq!(stats.dynamic_upload_bytes, 144 + 32 * frame.len() as u64);
        r.readback(&target.output).unwrap()
    };
    let a = draw(&empty);
    let b = draw(&low);
    let changed = a
        .chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(p, q)| p != q)
        .count();
    assert!(changed > 1000, "missing shadow: {changed}");
    // With a wider collection lens the reference always includes the body.
    traffic.poses(&mut empty, Camera { span: 32., ..c });
    assert!(b == draw(&empty));
}
