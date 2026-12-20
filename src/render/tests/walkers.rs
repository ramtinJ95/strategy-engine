use super::*;
use crate::{Command, Reply, Session};
use glam::{Mat4, Vec2, Vec3};
use serde_json::json;

// Omit occluders, not either pass. Leave one actual bottom quad in the
// walker template; collapse every other triangle to a point.
struct Empty;

impl Scene for Empty {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        std::iter::empty()
    }
    fn height_bounds(&self) -> [f32; 2] {
        [0., 9.]
    }
    fn last_upload(&self) -> StaticUpload {
        StaticUpload::default()
    }
}

fn send(s: &mut Session, input: serde_json::Value) {
    s.execute(serde_json::from_value(input).unwrap()).unwrap();
}

fn load_lines(lines: &str) -> Session {
    let mut s = Session::default();
    for line in lines.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

// Project the four literal sole corners from the public pose. Check all
// interior and exterior pixels except a subpixel strip at the raster edge.
fn mask(r: &Renderer, texture: &gpu::Texture, matrix: Mat4, center: Vec3, along: Vec3) {
    let shadow = texture.format() == DEPTH;
    let size = texture.width() as usize;
    let a = along * 0.045;
    let b = along.cross(Vec3::Y) * 0.069;
    let points = [a + b, b - a, -a - b, a - b].map(|d| {
        let p = matrix.transform_point3(center + d);
        Vec2::new(1. + p.x, 1. - p.y) * (size as f32 * 0.5)
    });
    let pixels = r.readback(texture).unwrap();
    let rows = points.into_iter().map(|p| p.y as usize);
    let rows = rows.clone().min().unwrap() - 1..=rows.max().unwrap() + 1;
    let mut checked = 0;
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let hit = if shadow {
            f32::from_ne_bytes(*pixel) < 1.
        } else {
            pixel[..3] != [0; 3]
        };
        if !hit && !rows.contains(&(i / size)) {
            continue;
        }
        let p = Vec2::new((i % size) as f32, (i / size) as f32) + 0.5;
        let distance = (0..4)
            .map(|j| {
                let edge = (points[(j + 1) % 4] - points[j]).normalize();
                edge.perp_dot(p - points[j])
            })
            .fold(f32::INFINITY, f32::min);
        // <=0.2 px for quantisation at 256 px/m, plus MSAA sample offsets.
        let tolerance = if shadow { 0.1 } else { 0.8 };
        checked += usize::from(distance > tolerance);
        if distance.abs() > tolerance {
            assert_eq!(hit, distance > 0., "shadow={shadow} {p} {points:?}");
        }
    }
    assert!(checked > 8, "shadow={shadow} {checked} {points:?}");
}

fn soles(r: &mut Renderer, s: &mut Session, along: Vec3, planted: bool) -> [Vec3; 2] {
    let Reply::Pose(pose) = s.execute(Command::Pose { id: 0 }).unwrap() else {
        unreachable!()
    };
    assert_eq!(pose.left.planted && pose.right.planted, planted);
    let p = pose.position.unwrap().as_vec3();
    let c = Camera {
        target: [p.x, p.z],
        target_y: p.y - 1.,
        span: 4.,
        size: [1024; 2],
        tilt: Some(40.),
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let target = r.target(c.size);
    let mut frame = Frame::default();
    s.prepare_frame(&mut frame, c, s.world.height_bounds()[0]);
    frame.walkers.truncate(1);
    frame.loaded = frame.loaded.min(1);
    let [view, light] = c.matrices(Empty.height_bounds(), frame.light.direction);
    let feet = [pose.left.position.as_vec3(), pose.right.position.as_vec3()];
    for (i, foot) in feet.into_iter().enumerate() {
        let mut template = Walker::template();
        let start = i * 72 + 30; // last face of the first and third blocks
        let v = template[start];
        template[..start].fill(v);
        template[start + 6..].fill(v);
        r.template = r
            .device
            .create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&template),
                usage: gpu::BufferUsages::VERTEX,
            });
        let stats = r.draw(&Empty, c, &target, None, &frame);
        assert_eq!((stats.dynamic_upload_bytes, stats.draw_calls), (176, 2));
        mask(r, &target.output, view, foot, along);
        mask(r, r.shadow.texture(), light, foot, along);
    }
    feet
}

#[test]
#[ignore = "read back colour and depth; requires a wgpu adapter"]
fn walker_soles_follow_pose_in_both_passes() {
    let mut r = Renderer::new().unwrap();
    let ridge = include_str!("../../../scenes/ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    let hill = include_str!("../../../scenes/hill-road.jsonl")
        .lines()
        .next()
        .unwrap();
    for (from, to, tick, direction) in [
        ("north", "east", 1620, Vec3::NEG_Z),
        ("east", "north", 972, Vec3::Z),
        ("west", "east", 972, Vec3::X),
    ] {
        let mut s = if from == "west" {
            load_lines(hill)
        } else {
            load_lines(&format!(
                "{ridge}\n{}",
                include_str!("../../../tests/terrain/layered-roads.jsonl")
            ))
        };
        send(
            &mut s,
            json!({"op":"traffic","flows":[{"from":from,"to":to,"count":1,"interval_ticks":24}]}),
        );
        s.execute(Command::Step { ticks: tick }).unwrap();
        let start = soles(&mut r, &mut s, direction, true);
        s.execute(Command::Step { ticks: 3 }).unwrap();
        let swing = soles(&mut r, &mut s, direction, false);
        send(&mut s, json!({"op":"convoy","lane":0,"action":"hold"}));
        s.execute(Command::Step { ticks: 11 }).unwrap();
        let held = soles(&mut r, &mut s, direction, true);
        assert!((0..2).any(|i| start[i] == swing[i] && held[i] == swing[i]));
        // At three ticks the step fraction is 5/12: only the lift settles.
        assert!(
            (0..2).any(|i| (swing[i] - held[i]).distance(Vec3::Y * (0.28 * 5. * 7. / 144.)) < 1e-6)
        );
    }
    let mut turn = Session::default();
    send(
        &mut turn,
        json!({"op":"travel","route":{"points":[[0,0],[1,0],[1,1]]},"speed":2,"width":0.6,"height":1.8}),
    );
    turn.execute(Command::Step { ticks: 29 }).unwrap();
    let [left, _] = soles(&mut r, &mut turn, Vec3::X, false);
    assert_eq!(left, Vec3::new(1.096, 0., 0.08));
    let mut loaded = load_lines(include_str!("../../../scenes/shuttle.jsonl"));
    loaded.execute(Command::Step { ticks: 640 }).unwrap();
    let [left, right] = soles(&mut r, &mut loaded, Vec3::NEG_Z, false);
    assert_eq!([left.x, right.x], [-1.128, -0.872]);
}

#[test]
#[ignore = "draw both variants and avenues; requires a wgpu adapter"]
fn walker_budget_and_visible_order() {
    let mut r = Renderer::new().unwrap();
    let mut mixed = load_lines(
        include_str!("../../../scenes/ridge.jsonl")
            .lines()
            .next()
            .unwrap(),
    );
    send(
        &mut mixed,
        json!({"op":"traffic","flows":[
            {"from":"north","to":"south","count":1,"interval_ticks":24},
            {"from":"west","to":"east","count":2,"interval_ticks":36,"cargo":"crate"}
        ]}),
    );
    mixed.execute(Command::Step { ticks: 120 }).unwrap();
    let mut avenues = load_lines(include_str!("../../../scenes/avenues.jsonl"));
    avenues.execute(Command::Step { ticks: 3200 }).unwrap();
    for (s, span, yaw, n, loaded, draws) in [
        (&mixed, 44., 338., 3, 2, 4),
        (&avenues, 44., 338., 597, 0, 2),
        (&avenues, 426.5, 90., 8192, 0, 2),
    ] {
        let c = Camera {
            size: [916, 740],
            span,
            yaw,
            ..Camera::default()
        }
        .resolve()
        .unwrap();
        let mut frame = Frame::default();
        s.prepare_frame(&mut frame, c, 0.);
        assert_eq!((frame.len(), frame.loaded), (n, loaded));
        let agents = &s.traffic().unwrap().agents;
        let expected = agents
            .iter()
            .map(|a| a.position.unwrap().as_vec3())
            .filter(|&p| {
                // Independent noon test in pixels, including the shadow margin.
                let delta = (c.project(p) - Vec2::new(458., 370.)).abs();
                (delta - Vec2::new(458., 370.)).max_element()
                    <= (2. + 1.4 * (p.y + 1.)) * 916. / span
            });
        let mut centers: Vec<_> = expected.collect();
        if loaded > 0 {
            centers.rotate_left(1);
        }
        assert_eq!(centers.len(), n);
        for (walker, p) in frame.walkers.iter().zip(centers) {
            assert_eq!(
                &bytemuck::bytes_of(walker)[..12],
                bytemuck::bytes_of(&p.to_array())
            );
        }
        let target = r.target(c.size);
        let stats = r.draw(&Empty, c, &target, None, &frame);
        assert_eq!(stats.dynamic_upload_bytes, 144 + 32 * n as u64);
        assert_eq!(stats.draw_calls, draws);
        if loaded == 0 {
            let g = r.upload(&s.world, None).unwrap();
            let total = r.draw(&g, c, &target, None, &frame);
            assert_eq!(total.draw_calls, if n == 8192 { 26 } else { 8 });
        }
    }
}
