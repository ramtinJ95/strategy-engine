//! Ambient-only submissions and night contrast. The contrast mask uses
//! a second shader; read luma only from the unmodified renderer.
use super::*;

fn upload_bytes(frame: &Frame) -> usize {
    // The camera's and the sky pass's frames.
    2 * size_of::<SceneUniform>() + size_of_val(frame.walkers.as_slice())
}

#[test]
fn daylight_ambient_only_culls_offscreen_traffic_but_keeps_solo() {
    let mut solo = crate::Session::default();
    let travel =
        r#"{"op":"travel","route":{"points":[[0,0],[10,0]]},"speed":2,"width":2,"height":3}"#;
    solo.execute(serde_json::from_str(travel).unwrap()).unwrap();

    let mut traffic = crate::Session::default();
    let map = include_str!("../../../scenes/ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    let flow =
        r#"{"op":"traffic","flows":[{"from":"west","to":"east","count":1,"interval_ticks":24}]}"#;
    for line in [map, flow] {
        traffic
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    traffic.execute(crate::Command::Step { ticks: 1 }).unwrap();
    let p = traffic.traffic().unwrap().agents[0]
        .position
        .unwrap()
        .as_vec3();
    let mut frame = Frame::default();
    let mut solo_camera = Camera {
        span: 8.,
        yaw: 0.,
        target_y: 1.5,
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    // At the ridge walker's height each shift tests just one axis.
    // The 960 × 600 image spans 8 × 5 m. At 30° tilt, 2 m along Z
    // projects to 1 m vertically; positive camera Z puts the walker on top.
    let mut ridge = Camera {
        target_y: p.y,
        tilt: Some(30.),
        size: [960, 600],
        ..solo_camera
    }
    .resolve()
    .unwrap();
    for (minute, outside) in [
        (299, 1),
        (300, 0),
        (360, 0),
        (361, 1),
        (1079, 1),
        (1080, 0),
        (1140, 0),
        (1141, 1),
    ] {
        solo.execute(crate::Command::SetTime { minute }).unwrap();
        traffic.execute(crate::Command::SetTime { minute }).unwrap();
        for offset in [7., 4.25] {
            solo_camera.target = [offset, 0.];
            solo.prepare_frame(&mut frame, solo_camera, 0.);
            assert_eq!(
                upload_bytes(&frame),
                2 * 192 + 32,
                "solo at {minute}, {offset} m"
            );
        }
        // Straddle the image, bracket the 2 m guard, then check far outside.
        for (gap, expected) in [(0.25, 1), (1.99, 1), (2.01, outside), (3., outside)] {
            let x = 4. + gap;
            let z = 2. * (2.5 + gap);
            for (edge, dx, dz) in [
                ("left", x, 0.),
                ("right", -x, 0.),
                ("top", 0., z),
                ("bottom", 0., -z),
            ] {
                ridge.target = [p.x + dx, p.z + dz];
                traffic.prepare_frame(&mut frame, ridge, 0.);
                assert_eq!(frame.len(), expected, "{minute}: {gap} m past {edge}");
            }
        }
    }
}

fn stair_edge() -> (crate::Session, Camera) {
    let mut s = crate::Session::default();
    for line in [
        r#"{"op":"map","plan":{"sites":{},"terrace":{"edge_z":0,"stair_x":0,"steps":4}}}"#,
        r#"{"op":"travel","route":{"points":[[0,-1],[0,3]]},"speed":2.001,"width":2.0,"height":3.0}"#,
    ] {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s.execute(crate::Command::Step { ticks: 60 }).unwrap();
    s.execute(crate::Command::SetTime { minute: 1080 }).unwrap();
    let c = Camera {
        target: [3.8138, 1.001],
        target_y: 0.,
        yaw: 90.,
        tilt: Some(30.),
        span: 4.,
        size: [512, 512],
    }
    .resolve()
    .unwrap();
    (s, c)
}

#[test]
fn daylight_ambient_only_submits_the_large_solo_on_stairs() {
    let (s, c) = stair_edge();
    let mut frame = Frame::default();
    s.prepare_frame(&mut frame, c, s.world.height_bounds()[0]);
    assert!(frame.shadow_direction().is_none());
    assert_eq!(
        upload_bytes(&frame),
        2 * 192 + 32,
        "stair boot at the top edge"
    );
}

#[test]
#[ignore = "solo boot against a full shadow pass; requires a wgpu adapter"]
fn daylight_ambient_only_keeps_the_stair_boot_at_the_top_edge() {
    let (s, c) = stair_edge();
    let mut r = Renderer::new().unwrap();
    let g = r.upload(&s.world, None).unwrap();
    let target = r.target(c.size);
    let mut frame = Frame::default();
    s.prepare_frame(&mut frame, c, s.world.height_bounds()[0]);
    let stats = r.draw(&g, c, &target, None, &frame);
    assert_eq!(stats.dynamic_upload_bytes, 2 * 192 + 32);
    assert_eq!(stats.last_static.shadow, 0);
    let actual = r.readback(&target.output).unwrap();

    let mut control = Frame {
        light: frame.light,
        ..Frame::default()
    };
    r.draw(&g, c, &target, None, &control);
    let empty = r.readback(&target.output).unwrap();
    // The planted boot reaches the top eight rows even though its
    // centre is more than the traffic guard outside the image.
    assert!((0..8).any(|y| {
        let row = (y * 512 + 243) * 4..(y * 512 + 257) * 4;
        actual[row.clone()] != empty[row]
    }));
    control.light.direct = glam::Vec3::Y * 1e-20;
    control.push(s.motion().unwrap().pose(&s.world), Load::EMPTY);
    let full = r.draw(&g, c, &target, None, &control);
    assert!(full.last_static.shadow > 0);
    assert!(actual == r.readback(&target.output).unwrap());
}

// Each nonzero RGBA limit requires a response; a zero requires identical bytes.
fn check_faint_key(minute: u16, off: &[u8], on: &[u8], max_gain: [u8; 4]) {
    assert_eq!(off.len(), on.len());
    let mut brighter = [0usize; 4];
    for (i, (&a, &b)) in off.iter().zip(on).enumerate() {
        let limit = max_gain[i % 4];
        assert!(
            (a..=a.saturating_add(limit)).contains(&b),
            "{minute}: byte {i}, {a} → {b}, allowed gain 0..={limit}"
        );
        brighter[i % 4] += usize::from(b > a);
    }
    for (channel, count) in brighter.into_iter().enumerate() {
        assert!(
            max_gain[channel] == 0 || count >= 1000,
            "{minute}: RGBA limits {max_gain:?}, brighter RGBA {brighter:?}"
        );
    }
}

#[test]
#[ignore = "ambient queue versus a full shadow pass; requires a wgpu adapter"]
fn daylight_ambient_only_skips_casters_but_matches_the_full_pass() {
    let mut s = crate::Session::default();
    for line in include_str!("../../../scenes/town.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s.execute(crate::Command::Step { ticks: 900 }).unwrap();
    let mut r = Renderer::new().unwrap();
    let g = r.upload(&s.world, None).unwrap();
    let c = queue_camera([320, 200]).resolve().unwrap();
    let target = r.target(c.size);
    let floor = s.world.height_bounds()[0];
    let mut frame = Frame::default();
    // Total draws with the caster pass, including the 33 eye draws.
    for (minute, full_draws) in [
        (299, 68),
        (300, 68),
        (330, 66),
        (360, 72),
        (361, 72),
        (1079, 60),
        (1080, 60),
        (1110, 67),
        (1140, 68),
        (1141, 68),
    ] {
        s.execute(crate::Command::SetTime { minute }).unwrap();
        s.prepare_frame(&mut frame, c, floor);
        let stats = r.draw(&g, c, &target, None, &frame);
        let check_eye_only = |stats: &DrawStats| {
            assert_eq!(stats.draw_calls, 33, "{minute}");
            assert_eq!(stats.last_static.shadow, 0, "{minute}");
        };
        if matches!(minute, 299 | 361 | 1079 | 1141) {
            assert!(stats.last_static.shadow > 0, "{minute}");
            assert_eq!(stats.draw_calls, full_draws, "{minute}");
            // Keep the same sky, direction and walkers: advancing a minute
            // instead would also change the sky at dawn and dusk.
            let lit = r.readback(&target.output).unwrap();
            frame.light.direct = glam::Vec3::ZERO;
            let off = r.draw(&g, c, &target, None, &frame);
            check_eye_only(&off);
            check_faint_key(
                minute,
                &r.readback(&target.output).unwrap(),
                &lit,
                [3, 3, 3, 0],
            );
            continue;
        }
        check_eye_only(&stats);
        assert_eq!(stats.dynamic_upload_bytes, 2 * 192 + 25 * 32, "{minute}");
        let pixels = r.readback(&target.output).unwrap();
        // Force a real shadow pass and caster collection without changing
        // even one f32 bit when added to the sky (each channel > 0.05).
        let mut control = Frame {
            light: frame.light,
            ..Frame::default()
        };
        control.light.direct = glam::Vec3::Y * 1e-20;
        s.traffic().unwrap().poses(&s.world, &mut control, c, floor);
        let full = r.draw(&g, c, &target, None, &control);
        assert!(full.last_static.shadow > 0, "{minute}");
        assert_eq!(full.draw_calls, full_draws, "{minute}");
        if matches!(minute, 360 | 1080) {
            assert_eq!(full.dynamic_upload_bytes, 2 * 192 + 45 * 32, "{minute}");
        }
        assert!(pixels == r.readback(&target.output).unwrap(), "{minute}");
        // Still smaller than any authored lit minute, but visible in green.
        control.light.direct = glam::Vec3::Y / 1024.;
        let tiny = r.draw(&g, c, &target, None, &control);
        assert_eq!(tiny.draw_calls, full_draws, "{minute}");
        check_faint_key(
            minute,
            &pixels,
            &r.readback(&target.output).unwrap(),
            [0, 2, 0, 0],
        );
    }
}

fn queue_camera(size: [u32; 2]) -> Camera {
    Camera {
        target: [-58., -50.],
        target_y: 1.,
        span: 36.,
        yaw: -19.,
        tilt: Some(45.),
        size,
    }
}

#[test]
#[ignore = "night queue and crossing contrast; requires a wgpu adapter"]
fn daylight_moon_contrast() {
    let mut r = Renderer::new().unwrap();
    // Mark bodies in a spare flag bit. Resolved red = walker, green =
    // grass, blue = moon visibility on grass (or solid blue for dirt).
    let shader = include_str!("../settlement.wgsl");
    let finish = "round(paint.a * 255.));";
    let output = "return vec4f(tone_map(lit), 1.);";
    assert_eq!(shader.matches(finish).count(), 1);
    assert_eq!(shader.matches(output).count(), 1);
    let source = shader
        .replace(finish, "round(paint.a * 255.)) | 512u;")
        .replace(
            output,
            &format!(
                "if (s.finish_flags & 512u) != 0u {{ return vec4f(1.,0.,0.,1.); }}
         if material == GRASS {{ return vec4f(0.,1.,visibility,1.); }}
         return vec4f(0.,0.,select(0.,1.,material == {}u),1.);",
                crate::geometry::finish::DIRT
            ),
        );
    let mut probe = Renderer::with_shader(
        r.device.clone(),
        r.queue.clone(),
        r.backend.clone(),
        r.msaa,
        gpu::ShaderModuleDescriptor {
            label: Some("walker and ground mask"),
            source: gpu::ShaderSource::Wgsl(source.into()),
        },
        SHADOW_SIDE,
    )
    .unwrap();
    let size = [1440, 900];
    let queue = queue_camera(size);
    let crossing = Camera {
        size,
        ..Camera::default()
    };
    let target = r.target(size);
    for (name, ticks, cam) in [("town", 900, queue), ("ridge", 360, crossing)] {
        let c = cam.resolve().unwrap();
        let mut s = crate::Session::default();
        for line in std::fs::read_to_string(format!("scenes/{name}.jsonl"))
            .unwrap()
            .lines()
        {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        s.execute(crate::Command::Step { ticks }).unwrap();
        s.execute(crate::Command::SetTime { minute: 1320 }).unwrap();
        let g = r.upload(&s.world, None).unwrap();
        let mut frame = Frame::default();
        s.prepare_frame(&mut frame, c, s.world.height_bounds()[0]);
        let render = |renderer: &mut Renderer| {
            renderer.draw(&g, c, &target, None, &frame);
            renderer.readback(&target.output).unwrap()
        };
        let (rgba, mask) = (render(&mut r), render(&mut probe));
        let mask = mask.as_chunks::<4>().0;
        let width = size[0] as usize;
        let offset = (0.5 * width as f32 / c.span).round() as usize;
        let [mut body, mut nearby, mut lit, mut shadow]: [Vec<f32>; 4] = Default::default();
        let mut saw_dirt = false;
        for (i, &[red, green, blue, _]) in mask.iter().enumerate() {
            let [r, g, b, _] = rgba.as_chunks::<4>().0[i].map(f32::from);
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            if red == 255 {
                body.push(y);
            }
            if green == 255 {
                if blue == 255 {
                    lit.push(y);
                }
                if blue == 0 {
                    shadow.push(y);
                }
            }
            // Grass or path half a projected metre from a body pixel.
            let dirt = red == 0 && green == 0 && blue == 255;
            if (green == 255 || dirt)
                && (offset..width - offset).contains(&(i % width))
                && (offset * width..mask.len() - offset * width).contains(&i)
                && [
                    i - offset,
                    i + offset,
                    i - offset * width,
                    i + offset * width,
                ]
                .iter()
                .any(|&j| mask[j][0] == 255)
            {
                saw_dirt |= dirt;
                nearby.push(y);
            }
        }
        assert!(saw_dirt, "{name}: no path samples beside walkers");
        let groups = [body, nearby, lit, shadow];
        let counts = groups.each_ref().map(Vec::len);
        assert!(counts.into_iter().all(|n| n >= 400), "{name}: {counts:?}");
        let medians = groups.map(|mut values| {
            values.sort_unstable_by(f32::total_cmp);
            let n = values.len();
            (values[(n - 1) / 2] + values[n / 2]) * 0.5
        });
        eprintln!("{name} walker, nearby, lit grass, shadowed grass: {medians:?} of {counts:?}");
        let [walker, ground, light, shade] = medians;
        assert!(ground - walker >= 10., "{name}: {medians:?}");
        assert!(light - shade >= 25., "{name}: {medians:?}");
    }
}
