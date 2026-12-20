//! Classify visible samples with a second, test-only shader. Read luma
//! only from the unmodified renderer, never from the classification pass.
use super::*;

#[test]
#[ignore = "night queue and crossing contrast; requires a wgpu adapter"]
fn daylight_moon_contrast() {
    let mut r = Renderer::new().unwrap();
    // Mark bodies in a spare flag bit. Resolved red = walker, green =
    // grass, blue = moon visibility on grass (or solid blue for dirt).
    let shader = include_str!("../settlement.wgsl");
    let finish = "b.paint.a * 255.));";
    let output = "return vec4f(color * cavity * (sky + direct * key.direct), 1.);";
    assert_eq!(shader.matches(finish).count(), 1);
    assert_eq!(shader.matches(output).count(), 1);
    let source = shader
        .replace(finish, "b.paint.a * 255.)) | 512u;")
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
        gpu::ShaderModuleDescriptor {
            label: Some("walker and ground mask"),
            source: gpu::ShaderSource::Wgsl(source.into()),
        },
        SHADOW_SIDE,
    )
    .unwrap();
    let size = [1440, 900];
    let queue = Camera {
        target: [-58., -50.],
        target_y: 1.,
        span: 36.,
        yaw: -19.,
        tilt: Some(45.),
        size,
    };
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
