//! The resident frame must use the same light before and after submission.
use super::*;
use crate::Session;
use glam::{DVec3, Vec3};
use std::collections::BTreeSet;

pub(super) fn low_suns() -> impl Iterator<Item = (i32, i32, Light)> {
    [30, 15, 8].into_iter().flat_map(|el| {
        [-57, 0].map(move |az| {
            let (y, horizontal) = (el as f32).to_radians().sin_cos();
            let (x, z) = (az as f32).to_radians().sin_cos();
            let direction = Vec3::new(x * horizontal, y, z * horizontal);
            (
                el,
                az,
                Light {
                    direction,
                    ..Light::NOON
                },
            )
        })
    })
}

#[test]
fn daylight_traffic_reaches_a_receiver_below_zero() {
    let c = Camera {
        span: 8.,
        yaw: 0.,
        tilt: Some(60.),
        target_y: -8.,
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let sun = Some(Vec3::new(-1., 15_f32.to_radians().tan(), 0.));
    let body = DVec3::new(-11., -7.88, 0.);
    // The head is 2.02 m above the floor. Its shadow moves 7.54 m
    // east into the image (x = -3.46), well beyond the noon guard.
    assert!(c.traffic_view(-9., sun)(body));
    assert!(!c.traffic_view(-9., Some(camera::SUN))(body));
    assert!(!c.traffic_view(-8., sun)(body));
    assert!(!c.traffic_view(-9., sun)(body - DVec3::X * 6.));

    // Also straddle the conservative submission bound at an authored
    // time: half-span + 2 m + 2.12 m times 1.495 (14:00) or 1.4 (noon).
    let near = DVec3::new(-9.06, -7.88, 0.);
    let afternoon = crate::Environment::new(840).unwrap().light();
    assert!(c.traffic_view(-9., Some(afternoon.direction))(near));
    assert!(!c.traffic_view(-9., Some(camera::SUN))(near));
    // At noon the raw ray reaches 4 + 2 + 2.12 × √(1 + .65² + .42²)
    // = 8.681 m. A 1.35 minimum would still keep 8.85 m (reach 8.862 m).
    // Bracket the 1.4 minimum: 4 + 2 + 2.12 × 1.4 = 8.968 m.
    let noon = c.traffic_view(-9., Some(camera::SUN));
    for (x, expected) in [(-8.85, true), (-8.9679, true), (-8.9681, false)] {
        assert_eq!(noon(DVec3::new(x, -7.88, 0.)), expected, "noon x={x}");
    }
}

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
    traffic.poses(&session.world, &mut noon, c, 0.);
    assert_eq!(noon.len(), 0);

    // Stress the predicate at the minimum solar elevation. The old
    // noon-only predicate rejected this caster even at 15 degrees.
    let mut low = Frame::default();
    low.light.direction = Vec3::new(-1., 15f32.to_radians().tan(), 0.);
    let mut empty = Frame {
        light: low.light,
        ..Frame::default()
    };
    traffic.poses(&session.world, &mut low, c, 0.);
    assert_eq!(low.len(), 1);
    let mut r = Renderer::new().unwrap();
    let g = r.upload(&World::default(), None).unwrap();
    let target = r.target(c.size);
    let mut draw = |frame: &Frame| {
        let stats = r.draw(&g, c, &target, None, frame);
        assert_eq!(
            stats.dynamic_upload_bytes,
            2 * 240 + 32 * frame.len() as u64
        );
        r.readback(&target.output).unwrap()
    };
    let a = draw(&empty);
    let b = draw(&low);
    let changed = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(p, q)| p != q)
        .count();
    assert!(changed > 1000, "missing shadow: {changed}");
    // With a wider collection lens the reference always includes the body.
    traffic.poses(&session.world, &mut empty, Camera { span: 32., ..c }, 0.);
    assert!(b == draw(&empty));
    // Include a load on the offscreen walker and compare both buffers
    // against unconditional submission, not just against the empty eye.
    let pose = empty.walkers[0];
    let mut full = Frame {
        light: low.light,
        ..Default::default()
    };
    full.push(pose, Load::UNKNOWN);
    low.counts = full.counts.clone();
    let loaded = draw(&low);
    assert!(loaded != b);
    let depth = r.readback(r.shadow.texture()).unwrap();
    r.draw(&g, c, &target, None, &full);
    assert!(loaded == r.readback(&target.output).unwrap());
    assert!(depth == r.readback(r.shadow.texture()).unwrap());

    // At y=1.12 the 4 m half-view plus 2 m pose pad reaches 8.968 m
    // at noon (1.4 × 2.12 extra), but over 9.16 m at 14:00.
    traffic.agents[0].position = Some(DVec3::new(-9.05, 1.12, 0.));
    session.trial = Some(crate::Trial::Traffic(traffic));
    let mut frame = Frame::default();
    for (minute, expected) in [(840, 1), (720, 0)] {
        session.execute(crate::Command::SetTime { minute }).unwrap();
        session.prepare_frame(&mut frame, c, 0.);
        assert_eq!(frame.len(), expected);
    }
}

// Azimuth from +Z towards +X, elevation above horizontal, in degrees.
// Scale to one metre of rise for the ground casts. Neither oracle reads
// a direction from the renderer or the sampled daylight keys.
fn wall_rays() -> [(u16, DVec3); 2] {
    [
        (600, -30.256437_f64, 41.979921_f64),
        (840, -81.724107, 41.975309),
    ]
    .map(|(minute, az, el)| {
        let (x, z) = az.to_radians().sin_cos();
        let run = el.to_radians().tan().recip();
        (minute, DVec3::new(x * run, 1., z * run))
    })
}

#[test]
#[ignore = "read back direct light on two wall normals; requires a wgpu adapter"]
fn daylight_lit_walls_follow_the_authored_rays() {
    // Neutral untextured plaster leaves headroom on the west wall.
    // Stay below the windows, away from trim and the overhang shadow.
    let mut world = World::default();
    let hall = crate::Site::new([0.; 2], [6.; 2], Some(crate::Side::North));
    world.place("hall".into(), hall).unwrap();
    let model = std::sync::Arc::get_mut(&mut world.sites.get_mut("hall").unwrap().model).unwrap();
    for (_, paint) in &mut model.pieces {
        *paint = [216, 216, 216, crate::geometry::finish::PLAIN];
    }
    let cam = Camera {
        size: [320, 200],
        span: 11.,
        tilt: Some(30.),
        yaw: -45.,
        target_y: 1.5,
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let mut r = Renderer::new().unwrap();
    let target = r.target(cam.size);
    let g = r.upload(&world, None).unwrap();
    let mut west = [0; 2];
    for (i, (minute, ray)) in wall_rays().into_iter().enumerate() {
        world.environment = crate::Environment::new(minute).unwrap();
        // The eave hides some sky; this follows the direct rays alone.
        let mut frame = Frame::default().open_sky();
        frame.prepare(world.environment.sample());
        r.draw(&g, cam, &target, None, &frame);
        let pixels = r.readback(&target.output).unwrap();
        for n in [Vec3::NEG_X, Vec3::Z] {
            let p = cam.project(n * 3. + Vec3::Y * 0.65);
            let red = pixels[(p.y as usize * cam.size[0] as usize + p.x as usize) * 4];
            let cosine = n.dot(ray.as_vec3().normalize());
            let (fill, key) = [(0.40, 0.86), (0.41, 0.88)][i];
            let pigment = ((216_f32 / 255. + 0.055) / 1.055).powf(2.4);
            // Half of the warm ground (red albedo 0.21) lies below a wall's
            // horizon. Daylight exposure is one.
            let bounce = 0.21 * (fill + key * ray.as_vec3().normalize().y) * 0.5;
            let linear = pigment * (fill * 0.84 + key * cosine + bounce);
            let expected = 255. * (1.055 * linear.powf(1. / 2.4) - 0.055);
            if n == Vec3::NEG_X {
                west[i] = red;
            }
            eprintln!("{minute} {n}: {red} vs {expected}");
            // Allow one output level for sRGB conversion and quantization.
            assert!(
                (f32::from(red) - expected).abs() <= 1.,
                "{minute} {n}: {red} vs {expected}"
            );
        }
    }
    // 191.20 vs 225.02 from the two west cosines, less one level at each end.
    assert!(
        west[1].saturating_sub(west[0]) >= 31 && west[1] <= 226,
        "{west:?}"
    );
}

#[test]
#[ignore = "read back sky light at a wall foot and in the open; requires a wgpu adapter"]
fn sky_pass_dims_the_foot_of_a_wall_and_leaves_the_open_alone() {
    let mut world = World::default();
    let hall = crate::Site::new([0.; 2], [6.; 2], Some(crate::Side::North));
    world.place("hall".into(), hall).unwrap();
    let cam = Camera {
        size: [320, 200],
        span: 20.,
        tilt: Some(45.),
        // Look at the east face: the noon sun stands west.
        yaw: 90.,
        target_y: 0.,
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let mut r = Renderer::new().unwrap();
    let target = r.target(cam.size);
    let g = r.upload(&world, None).unwrap();
    // The shaded side, where the sky is most of the light.
    let out = [Vec3::NEG_X, Vec3::X, Vec3::Z, Vec3::NEG_Z]
        .into_iter()
        .min_by(|a, b| a.dot(camera::SUN).total_cmp(&b.dot(camera::SUN)))
        .unwrap();
    let points = [out * 3.4, out * 6.5];
    let mut red = [[0; 2]; 2];
    for (open, row) in [false, true].into_iter().zip(&mut red) {
        let frame = if open {
            Frame::default().open_sky()
        } else {
            Frame::default()
        };
        let stats = r.draw(&g, cam, &target, None, &frame);
        // Off, the pass is not encoded at all.
        assert_eq!(stats.sky.draw_calls == 0, open, "{:?}", stats.sky);
        let pixels = r.readback(&target.output).unwrap();
        for (p, red) in points.iter().zip(row.iter_mut()) {
            let p = cam.project(*p);
            *red = pixels[(p.y as usize * cam.size[0] as usize + p.x as usize) * 4];
        }
    }
    let [[foot, field], [open_foot, open_field]] = red;
    eprintln!("foot {foot} of {open_foot}, field {field} of {open_field}");
    assert!(foot + 4 <= open_foot, "{red:?}");
    assert!(field.abs_diff(open_field) <= 1, "{red:?}");
    // Zoomed out until a texel cannot resolve a pace, the term has faded
    // to nothing and the pass costs nothing.
    let wide = Camera { span: 400., ..cam };
    let stats = r.draw(&g, wide, &target, None, &Frame::default());
    assert_eq!(stats.sky.draw_calls, 0, "{:?}", stats.sky);
}

#[test]
#[ignore = "contact hardening and highlight roll-off; requires a wgpu adapter"]
fn daylight_basin_rim_casts_a_sharper_shadow_than_the_high_spout() {
    let mut world = World::default();
    world
        .place("pool".into(), crate::Site::new([0.; 2], [8.; 2], None))
        .unwrap();
    // A white pool isolates lighting from atlas grain and water colour.
    let pool = std::sync::Arc::get_mut(&mut world.sites.get_mut("pool").unwrap().model).unwrap();
    for (_, paint) in &mut pool.pieces {
        *paint = [255, 255, 255, crate::geometry::finish::PLAIN];
    }
    let camera = Camera {
        size: [1280, 800],
        target: [0.; 2],
        target_y: 0.73,
        span: 8.,
        yaw: 0.,
        tilt: Some(80.),
    }
    .resolve()
    .unwrap();
    let mut frame = Frame::default();
    frame.light.direction = Vec3::new(-3., 1., 0.);
    // Push the lit white surface above 1.0 in red before tone mapping.
    frame.light.direct *= 2.;
    let mut r = Renderer::new().unwrap();
    let target = r.target(camera.size);
    let g = r.upload(&world, None).unwrap();
    r.draw(&g, camera, &target, None, &frame);
    let image = r.readback(&target.output).unwrap();
    let width = camera.size[0] as usize;
    let start = camera.size[1] as usize / 2 * width;
    let row = &image.as_chunks::<4>().0[start..start + width];
    let at = |x: f32| ((x / camera.span + 0.5) * width as f32) as usize;
    let shade = row[at(2.)][0];
    let lit = row[at(3.5)][0];
    assert!(lit.saturating_sub(shade) > 50 && lit < 255);
    // Three metres east per metre of rise. Count partial shade across each
    // shadow edge on the same flat surface, excluding the geometry itself.
    let transition = |from, to| {
        row[at(from)..at(to)]
            .iter()
            .filter(|p| p[0] > shade + 8 && p[0] < lit - 8)
            .count()
    };
    let rim = transition(-3.78, -3.2);
    let spout = transition(2.4, 3.2);
    assert!(spout > rim * 2 && spout >= 4, "rim {rim}, spout {spout}");
}

// The oracle knows the two authored source directions, not the renderer's
// light or projection. Look at actual ground pixels, not the shader's own
// shadow UVs. A second, offset building breaks the hall's symmetry.
#[test]
#[ignore = "physical ground shadow directions; requires a wgpu adapter"]
fn daylight_ground_shadows_follow_the_authored_rays() {
    use crate::geometry::Cast;
    let cam = Camera {
        size: [512, 512],
        span: 26.,
        tilt: Some(80.),
        yaw: 0.,
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let mut world = World::default();
    for (id, center, size) in [
        ("hall", [-3., 1.], [7., 6.]),
        ("store", [4., -3.], [4., 5.]),
    ] {
        let mut s = crate::Site::new(center, size, Some(crate::Side::West));
        s.door_angle = Some(0.);
        world.place(id.into(), s).unwrap();
    }
    let mut r = Renderer::new().unwrap();
    let target = r.target(cam.size);
    let bare = r.upload(&World::default(), None).unwrap();
    let buildings = r.upload(&world, None).unwrap();
    for (minute, ray) in wall_rays() {
        world.environment = crate::Environment::new(minute).unwrap();
        // Sun shadows only: the sky dims the ground at every wall foot.
        let mut frame = Frame::default().open_sky();
        frame.effects.set(effects::Effect::Wind, false);
        frame.prepare(world.environment.sample());
        let [empty, actual] = [&bare, &buildings].map(|g| {
            r.draw(g, cam, &target, None, &frame);
            r.readback(&target.output).unwrap()
        });
        let mut counts = [0; 2];
        let mut errors = [0; 2];
        for y in (4..512).step_by(6) {
            for x in (4..512).step_by(6) {
                let cast = cam.ray(
                    glam::DVec2::new(x as f64 + 0.5, y as f64 + 0.5),
                    world.height_bounds(),
                );
                let p = cast.start - cast.delta * (cast.start.y / cast.delta.y);
                // Ignore eye silhouettes and the filtered transition at
                // the shadow boundary. Classify both lit and shaded ground.
                let hit = |p: DVec3, dir: DVec3| {
                    world
                        .sweep_cast(Cast::segment(p, p + dir * 12., DVec3::ZERO))
                        .is_some()
                };
                let blocked = hit(p, ray);
                if [DVec3::X, -DVec3::X, DVec3::Z, -DVec3::Z].iter().any(|d| {
                    let q = p + *d * 0.10;
                    hit(q, cam.direction().as_dvec3()) || hit(q, ray) != blocked
                }) {
                    continue;
                }
                let i = (y * 512 + x) * 4;
                let dark = (0..3).any(|k| empty[i + k].saturating_sub(actual[i + k]) > 10);
                counts[blocked as usize] += 1;
                errors[blocked as usize] += usize::from(dark != blocked);
            }
        }
        eprintln!("{minute}: false dark/lit {errors:?} of {counts:?}");
        assert!(counts[0] > 3000 && counts[1] > 300);
        for (miss, n) in errors.into_iter().zip(counts) {
            assert!(miss * 100 <= n, "{minute}: {errors:?} of {counts:?}");
        }
    }
}

// Compare the projected roof shadow and the ground at the wall. The
// sunlit roof skin itself reads identically at both map resolutions.
fn contacts(world: &World, camera: Camera) -> [BTreeSet<usize>; 3] {
    use crate::geometry::Cast;
    let [mut roof, mut eave, mut foot]: [BTreeSet<usize>; 3] = Default::default();
    let [w, h] = camera.size;
    let dir = world.environment.light().direction.as_dvec3();
    for id in ["home2-7", "home4-7", "mill-7"] {
        let site = &world.sites[id];
        let south = site.center.y + site.size.y * 0.5;
        let east = site.center.x + site.size.x * 0.5;
        for i in 0..64 {
            let t = (i as f64 + 0.5) / 64. - 0.5;
            let x = site.center.x + t * (site.size.x - 0.4);
            let z = site.center.y + t * (site.size.y - 0.4);
            let top = DVec3::new(east + 0.15, 14., z);
            let (_, hit) = world
                .sweep_cast(Cast::segment(top, top - DVec3::Y * 14., DVec3::ZERO))
                .unwrap();
            assert_eq!(hit.part, Part::Roof);
            let edge = hit.position - dir * (hit.position.y / dir.y);
            // Sweep across the edge, not four isolated rows that the
            // terminator can coincide with. The cast strip extends one
            // regional shadow texel (25 cm) to either side of the ray.
            for j in 0..24 {
                let v = (j as f64 + 0.5) / 24.;
                let dz = 0.32 * v;
                let ground = DVec3::new(x, 0., south + dz);
                let wall = DVec3::new(
                    x,
                    f64::from(site.wall_height.unwrap()) - 0.4 - 0.8 * v,
                    south,
                );
                for (points, point) in [
                    (&mut roof, edge + DVec3::X * (0.50 * v - 0.25)),
                    (&mut eave, wall),
                    (&mut foot, ground),
                ] {
                    let p = camera.project(point.as_vec3());
                    if (0.0..w as f32).contains(&p.x) && (0.0..h as f32).contains(&p.y) {
                        points.insert((p.y as u32 * w + p.x as u32) as usize);
                    }
                }
            }
        }
    }
    [roof, eave, foot]
}

fn stops() -> [Camera; 3] {
    let [street, settlement, regional, ..] = super::buildings::stops([1440, 900]);
    [street, settlement, regional]
}

#[test]
#[ignore = "2048 vs 4096 daylight contacts; requires a wgpu adapter"]
fn daylight_contacts_match_the_finer_map_at_the_fixed_stops() {
    let mut r = Renderer::new().unwrap();
    let mut reference = Renderer::with_shader(
        r.device.clone(),
        r.queue.clone(),
        r.backend.clone(),
        r.msaa,
        gpu::include_wgsl!("../settlement.wgsl"),
        4096,
    )
    .unwrap();
    let depth = r.shadow.texture();
    assert_eq!(depth.width(), 2048);
    assert_eq!(depth.height(), 2048);
    assert_eq!(depth.format(), gpu::TextureFormat::Depth32Float);
    assert_eq!(depth.sample_count(), 1);
    let target = r.target(stops()[0].size);
    for name in ["town", "forest"] {
        let mut world = load(name);
        let geometry = r.upload(&world, None).unwrap();
        // One budget per zoom. Check interior peaks locally in debug;
        // the release probe covers every minute of the original arc.
        for (camera, (limit, peak, fitted_peak)) in stops().into_iter().zip([
            ((2.5, 0.125), 665, 703),
            ((4., 0.20), 741, 729),
            ((5., 0.25), 829, 726),
        ]) {
            for minute in 600..=840 {
                if cfg!(debug_assertions) && ![600, 720, 840, peak, fitted_peak].contains(&minute) {
                    continue;
                }
                world.environment = crate::Environment::new(minute).unwrap();
                let bands = contacts(&world, camera);
                let mut frame = Frame::default();
                frame.prepare(world.environment.sample());
                let image = |renderer: &mut Renderer| {
                    renderer.draw(&geometry, camera, &target, None, &frame);
                    renderer.readback(&target.output).unwrap()
                };
                let (a, b) = (image(&mut r), image(&mut reference));
                assert!(a != b);
                for (band, points) in ["roof", "eave", "base"].into_iter().zip(&bands) {
                    // The projected upper wall is hidden behind the roof
                    // at the regional tilt. It is not a contact signal.
                    if camera.span == 204. && band == "eave" {
                        continue;
                    }
                    let mut total = 0usize;
                    let mut large = 0;
                    for i in points {
                        let delta = (0..3)
                            .map(|k| a[i * 4 + k].abs_diff(b[i * 4 + k]))
                            .max()
                            .unwrap();
                        total += usize::from(delta);
                        large += usize::from(delta > 8);
                    }
                    let n = points.len();
                    assert!(n > 100);
                    let mean = total as f64 / n as f64;
                    let fraction = large as f64 / n as f64;
                    eprintln!(
                        "{name} {minute} {} {band} n={n} mean={mean:.3} >8={large}",
                        camera.span
                    );
                    assert!(
                        mean <= limit.0 && fraction <= limit.1,
                        "{name} {minute} {} {band}: {mean}, {fraction} exceed {limit:?}",
                        camera.span
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "image edge against an unfitted all-caster shadow map; requires a wgpu adapter"]
fn daylight_edge_receivers_keep_the_unfitted_shadows() {
    let r = Renderer::new().unwrap();
    let town = load("town");
    // The afternoon perimeter includes solid shadows of offscreen casters.
    for (minute, direction, minimum) in
        [(600, "-0.56, 1., 0.96", 100), (840, "-1.10, 1., 0.16", 200)]
    {
        let shadows = edge_shadows(&r, &town, minute, direction);
        eprintln!("{minute}: {shadows} edge shadows");
        assert!(shadows >= minimum, "{minute}: {shadows}");
    }
}

fn edge_shadows(r: &Renderer, town: &World, minute: u16, direction: &str) -> usize {
    let c = super::buildings::stops([960, 600])[1];
    let target = r.target(c.size);
    let mut frame = Frame {
        light: crate::Environment::new(minute).unwrap().light(),
        ..Default::default()
    };
    // The probe writes measurements as colours: no smoke may blend over them.
    frame.effects.set(effects::Effect::Wind, false);
    // Keep the actual eye projection, shadow comparison and MSAA resolve.
    // Red reports visibility and green reports receiver coverage.
    let shader = include_str!("../settlement.wgsl");
    let output = "return vec4f(tone_map(lit), 1.);";
    assert_eq!(shader.matches(output).count(), 1);
    let probe = shader.replace(
        output,
        "return vec4f(visibility, select(0., 1., inside), color.x, 1.);",
    );
    // Independent legacy square for this 84 m stop: half-span 42,
    // twice the half-height 52.5, 8 m guard, depth twice the half-side.
    // Replace both rasterization and sampling, including tree, walker, cart
    // and kit part casters.
    assert_eq!(probe.matches("clip(scene.light, ").count(), 7);
    // Keep the square's original hard comparison. Its projection does not
    // use the fitted matrix from which the production filter derives scale.
    let caster = probe.replace("clip(scene.light, ", "square(").replace(
        "shadow_visibility(uv, light.z, n, sun_dir)",
        "textureSampleCompareLevel(shadow_map, shadow_sampler, uv, light.z)",
    );
    let square = format!(
        r#"{caster}
fn square(p: vec3f) -> vec4f {{
    let l = normalize(vec3f({direction}));
    let x = normalize(cross(vec3f(0., 1., 0.), l));
    let d = p + vec3f(scene.origin.x, 0., scene.origin.y) - vec3f(17., 3., -17.);
    let half_side = length(vec2f(42., 52.5)) + 8.;
    return vec4f(dot(x, d) / half_side, dot(cross(l, x), d) / half_side,
                 (2. * half_side - dot(l, d) - 0.1) / (4. * half_side - 0.1), 1.);
}}
"#,
    );
    let mut g = r.upload(town, None).unwrap();
    let mut draw = |source: String, all| {
        let mut renderer = Renderer::with_shader(
            r.device.clone(),
            r.queue.clone(),
            r.backend.clone(),
            r.msaa,
            gpu::ShaderModuleDescriptor {
                label: Some("edge visibility"),
                source: gpu::ShaderSource::Wgsl(source.into()),
            },
            SHADOW_SIDE,
        )
        .unwrap();
        g.disable_culling = all;
        renderer.draw(&g, c, &target, None, &frame);
        renderer.readback(&target.output).unwrap()
    };
    let reference = draw(square, true);
    let fitted = draw(probe, false);
    let [w, h] = c.size.map(|n| n as usize);
    let mut shadows = 0;
    for (x, y) in (0..w)
        .flat_map(|x| [(x, 0), (x, h - 1)])
        .chain((1..h - 1).flat_map(|y| [(0, y), (w - 1, y)]))
    {
        let i = (y * w + x) * 4;
        assert_eq!([reference[i + 1], fitted[i + 1]], [255; 2], "{x},{y}");
        // Avoid comparing different texel grids at the shadow terminator.
        // Require a solid reference shadow across the surrounding patch.
        let patch = |p: usize, n: usize| p.saturating_sub(3)..=(p + 3).min(n - 1);
        if patch(y, h).all(|v| patch(x, w).all(|u| reference[(v * w + u) * 4] == 0)) {
            shadows += 1;
            // Half visibility encodes to sRGB level 188.
            assert!(
                fitted[i] < 188,
                "{minute}: lost shadow at {x},{y}: {}",
                fitted[i]
            );
        }
    }
    shadows
}

fn visibility(depth: &[u8], q: Vec3) -> f32 {
    // Reconstruct the 2x2 LessEqual footprint in the actual depth buffer.
    let side = SHADOW_SIDE as usize;
    let x = (0.5 + 0.5 * q.x) * side as f32 - 0.5;
    let y = (0.5 - 0.5 * q.y) * side as f32 - 0.5;
    assert!((0.0..(side - 1) as f32).contains(&x) && (0.0..(side - 1) as f32).contains(&y));
    let compare = |i: usize| {
        let d = f32::from_ne_bytes(depth[i * 4..i * 4 + 4].try_into().unwrap());
        if q.z <= d { 1. } else { 0. }
    };
    let row = |i| compare(i) * (1. - x.fract()) + compare(i + 1) * x.fract();
    let i = x as usize + y as usize * side;
    row(i) * (1. - y.fract()) + row(i + side) * y.fract()
}

#[test]
#[ignore = "physical low-sun roof, foot and closed door; requires a wgpu adapter"]
fn daylight_low_sun_contacts() {
    use crate::geometry::Cast;
    let mut world = World::default();
    let mut site = crate::Site::new([0.; 2], [7., 6.], Some(crate::Side::West));
    site.roof_rise = Some(2.3);
    site.door_angle = Some(0.);
    world.place("hall".into(), site).unwrap();
    let mut r = Renderer::new().unwrap();
    let g = r.upload(&world, None).unwrap();
    let target = r.target(stops()[0].size);
    let cast = |a: Vec3, b: Vec3| {
        world
            .sweep_cast(Cast::segment(a.as_dvec3(), b.as_dvec3(), DVec3::ZERO))
            .map(|(_, hit)| hit)
    };
    // Yard props cast shadows but are not picked. Expand each into the
    // pieces the renderer draws: a foot sample they shade is blocked, and
    // must read dark like any other.
    let mut props = crate::geometry::Model::default();
    let kit = crate::kit::kit().unwrap();
    for p in crate::dressing::resident(&world.snapshot()) {
        props.place(kit, p.part, (p.center, p.units, p.half), [[0; 4]; 2]);
    }
    let shaded = |p: Vec3, sun: Vec3| {
        let ray = Cast::segment(p.as_dvec3(), (p + sun * 300.).as_dvec3(), DVec3::ZERO);
        props
            .pieces
            .iter()
            .any(|(shape, _)| ray.contact(*shape).is_some())
    };
    // Two more headings at 15 degrees, about those of mid-morning and
    // mid-afternoon; labels rounded to degrees.
    let sides = [
        (-30, Vec3::new(-1.880472, 1., 3.223666)),
        (-82, Vec3::new(-3.693186, 1., 0.537191)),
    ]
    .map(|(az, direction)| {
        let light = Light {
            direction,
            ..Light::NOON
        };
        (15, az, light)
    });
    for (el, az, light) in low_suns().chain(sides) {
        let sun = light.direction;
        let mut blocked: [Vec<Vec3>; 3] = Default::default();
        let mut lit_foot = Vec::new();
        for i in 0..80 {
            for j in 0..32 {
                let u = (i as f32 + 0.5) / 80. - 0.5;
                let v = (j as f32 + 0.5) / 32.;
                let p = Vec3::new(u * 6.8, 2.1 + v * 0.64, 3.);
                let wall = cast(p + Vec3::Z, p - Vec3::Z * 0.2).unwrap();
                assert_eq!(wall.part, Part::Wall);
                let foot = Vec3::new(3.57 + v * 0.3, 0., u * 5.9);
                let floor = Vec3::new(-3.23 + v * 0.6, 0.18, u * 1.5);
                for (k, p) in [wall.position.as_vec3(), foot, floor]
                    .into_iter()
                    .enumerate()
                {
                    let hit = cast(p + sun * 0.0002, p + sun * 300.);
                    if hit.is_some_and(|hit| k != 0 || hit.part == Part::Roof)
                        || (k == 1 && shaded(p, sun))
                    {
                        blocked[k].push(p);
                    } else if k == 1 {
                        lit_foot.push(p);
                    }
                }
            }
        }
        let counts = blocked.each_ref().map(Vec::len);
        // Two identical Metal runs. Allow two samples per new row for
        // sub-texel raster rounding at the 0.5 comparison boundary.
        let limits = |measured: [usize; 3]| measured.map(|n| n + 2);
        let (roof_count, roof_limit, foot_count, foot, dark) = match (el, az) {
            (30, -57) => (1158, limits([15, 27, 45]), 2560, [2, 0, 17], [0, 2, 0]),
            (15, -57) => (436, limits([0, 0, 7]), 2560, [2, 0, 17], [0, 2, 0]),
            (8, -57) => (214, [10, 10, 20], 2560, [2, 0, 17], [0, 2, 0]),
            (30, 0) => (624, limits([0, 0, 68]), 403, [15, 27, 42], [22, 104, 223]),
            (15, 0) => (232, limits([0, 0, 0]), 57, [19, 19, 0], [0, 122, 263]),
            (8, 0) => (72, limits([0, 0, 0]), 0, [0, 0, 0], [0, 160, 320]),
            // At 204 m the six lit samples lie within 5 cm of the yard
            // barrel's shadow edge, inside one shadow texel.
            (15, -30) => (304, limits([20, 28, 34]), 2554, [6, 0, 27], [0, 11, 6]),
            (15, -82) => (1196, limits([3, 6, 12]), 2560, [0, 0, 0], [0, 0, 0]),
            _ => unreachable!(),
        };
        assert_eq!(counts, [roof_count, foot_count, 2560]);
        let frame = Frame {
            light,
            ..Default::default()
        };
        for (i, mut c) in stops().into_iter().enumerate() {
            c.target = [0.; 2];
            r.draw(&g, c, &target, None, &frame);
            let depth = r.readback(r.shadow.texture()).unwrap();
            let matrix = c.matrices(world.height_bounds(), sun)[1];
            let misses = blocked.each_ref().map(|points| {
                points
                    .iter()
                    .filter(|p| visibility(&depth, matrix.transform_point3(**p)) >= 0.5)
                    .count()
            });
            eprintln!(
                "{el}°/{az}° {} m: roof, foot, door {misses:?} of {counts:?}",
                c.span
            );
            assert_eq!(misses[2], 0);
            if az == -57 {
                assert!(misses[1] <= 20);
            }
            assert!(misses[0] <= roof_limit[i]);
            let false_dark = lit_foot
                .iter()
                .filter(|p| visibility(&depth, matrix.transform_point3(**p)) < 0.5)
                .count();
            eprintln!("foot false dark {false_dark}/{}", lit_foot.len());
            assert!(misses[1] <= foot[i] + 2);
            assert!(false_dark <= dark[i] + 2);
        }
    }
}

#[test]
#[ignore = "physical eave contacts against shadow depth; requires a wgpu adapter"]
fn daylight_eave_contacts_agree_with_the_physical_roof() {
    let mut r = Renderer::new().unwrap();
    let south = crate::Site::new([0.; 2], [7., 6.], Some(crate::Side::West));
    // Local debug verification keeps noon, the endpoints and worst eave fractions.
    let minutes = (600..=840)
        .filter(|m| !cfg!(debug_assertions) || [600, 601, 631, 676, 720, 840].contains(m));
    check_eave(&mut r, south, Vec3::Z, minutes);

    // The afternoon sun grazes the south wall. A landmark aligns the
    // ridge with the entrance wall, putting an eave over the west strip.
    let mut west = crate::Site::new([0.; 2], [6., 7.], Some(crate::Side::East));
    west.landmark = Some(crate::Landmark::Lantern);
    check_eave(&mut r, west, Vec3::NEG_X, [720, 840]);
}

fn check_eave(
    r: &mut Renderer,
    mut site: crate::Site,
    normal: Vec3,
    minutes: impl IntoIterator<Item = u16>,
) {
    use crate::geometry::Cast;
    let mut world = World::default();
    site.roof_rise = Some(2.3);
    site.door_angle = Some(0.);
    world.place("hall".into(), site).unwrap();
    let geometry = r.upload(&world, None).unwrap();
    let target = r.target(stops()[0].size);
    for minute in minutes {
        world.environment = crate::Environment::new(minute).unwrap();
        let sun = world.environment.light().direction;
        let cast = |a: Vec3, b: Vec3| {
            world
                .sweep_cast(Cast::segment(a.as_dvec3(), b.as_dvec3(), DVec3::ZERO))
                .map(|(_, hit)| hit)
        };
        let mut blocked = Vec::new();
        for i in 0..80 {
            for j in 0..32 {
                let along = ((i as f32 + 0.5) / 80. - 0.5) * 6.8;
                let y = 2.1 + (j as f32 + 0.5) / 32. * 0.64;
                let p = normal * 3. + Vec3::Y.cross(normal) * along + Vec3::Y * y;
                let hit = cast(p + normal, p - normal * 0.2).unwrap();
                assert_eq!(hit.part, Part::Wall);
                let wall = hit.position.as_vec3();
                if cast(wall + sun * 0.0002, wall + sun * 300.)
                    .is_some_and(|h| h.part == Part::Roof)
                {
                    blocked.push(wall);
                }
            }
        }
        assert!(blocked.len() > 900);
        for (mut c, limit) in stops().into_iter().zip([4, 6, 12]) {
            c.target = [0.; 2];
            let mut frame = Frame::default();
            frame.prepare(world.environment.sample());
            r.draw(&geometry, c, &target, None, &frame);
            let depth = r.readback(r.shadow.texture()).unwrap();
            let matrix = c.matrices(world.height_bounds(), sun)[1];
            let lit = blocked
                .iter()
                .filter(|p| visibility(&depth, matrix.transform_point3(**p)) >= 0.5)
                .count();
            eprintln!(
                "{normal} {minute} {} m: {lit}/{} missing eave shadows",
                c.span,
                blocked.len()
            );
            assert!(
                lit * 100 <= blocked.len() * limit,
                "{normal} {minute} {} m",
                c.span
            );
        }
    }
}

// OKLab lightness, chroma and hue in degrees of an sRGB colour, 0..255.
fn oklab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|c| {
        let c = c / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.41222147 * r + 0.53633254 * g + 0.05144599 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171884 * g + 0.6299787 * b).cbrt();
    let a = 1.9779985 * l - 2.4285922 * m + 0.4505937 * s;
    let b = 0.02590404 * l + 0.78277177 * m - 0.80867577 * s;
    [
        0.21045426 * l + 0.7936178 * m - 0.00407205 * s,
        a.hypot(b),
        b.atan2(a).to_degrees(),
    ]
}

fn hue_gap(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.);
    d.min(360. - d)
}

// Mean sRGB of a square of pixels, averaging over the brush strokes.
fn patch(pixels: &[u8], width: u32, at: glam::Vec2, half: i32) -> [f32; 3] {
    let mut sum = [0.; 3];
    for y in -half..=half {
        for x in -half..=half {
            let i = ((at.y as i32 + y) as usize * width as usize + (at.x as i32 + x) as usize) * 4;
            for (c, s) in sum.iter_mut().enumerate() {
                *s += f32::from(pixels[i + c]);
            }
        }
    }
    sum.map(|s| s / ((2 * half + 1) * (2 * half + 1)) as f32)
}

#[test]
#[ignore = "read back clay, slate and pale plaster in sun, shade and mist; requires a wgpu adapter"]
fn materials_keep_their_identity_through_sun_shade_and_mist() {
    use crate::Finish;
    // Pale masonry is limewashed: the palest plaster in the kit.
    let materials = [Finish::Clay, Finish::Slate, Finish::Chalk];
    let mut r = Renderer::new().unwrap();
    let mut failures = Vec::new();
    // Noon, and the low warm sun of 17:00 with the dusk mist standing.
    for minute in [720, 1020] {
        let environment = crate::Environment::new(minute).unwrap();
        let sun = environment.light().direction;
        // The door is on the north face; the other three are plain wall.
        let faces = [Vec3::NEG_X, Vec3::X, Vec3::Z];
        let by_sun = |a: &Vec3, b: &Vec3| a.dot(sun).total_cmp(&b.dot(sun));
        let lit = faces.into_iter().max_by(by_sun).unwrap();
        let shade = faces.into_iter().min_by(by_sun).unwrap();
        assert!(shade.dot(sun) < 0., "{minute}");
        for (face, n) in [("sun", lit), ("shade", shade)] {
            let cam = Camera {
                size: [320, 200],
                span: 11.,
                tilt: Some(30.),
                yaw: n.x.atan2(n.z).to_degrees(),
                target_y: 1.5,
                ..Camera::default()
            }
            .resolve()
            .unwrap();
            let target = r.target(cam.size);
            let mut seen = [[0.; 3]; 3];
            for (material, seen) in materials.iter().zip(&mut seen) {
                let mut world = World::default();
                let hall = crate::Site::new([0.; 2], [6.; 2], Some(crate::Side::North));
                world.place("hall".into(), hall).unwrap();
                world.environment = environment;
                let model =
                    std::sync::Arc::get_mut(&mut world.sites.get_mut("hall").unwrap().model)
                        .unwrap();
                for (_, paint) in &mut model.pieces {
                    *paint = material.paint();
                }
                let g = r.upload(&world, None).unwrap();
                let mut frame = Frame::default();
                frame.prepare(world.environment.sample());
                r.draw(&g, cam, &target, None, &frame);
                let pixels = r.readback(&target.output).unwrap();
                // Below the windows, clear of trim and the eave shadow.
                let at = cam.project(n * 3. + Vec3::Y * 0.65);
                *seen = oklab(patch(&pixels, cam.size[0], at, 4));
            }
            for (material, [l, c, h]) in materials.iter().zip(seen) {
                let [pr, pg, pb, _] = material.paint();
                let [pl, pc, ph] = oklab([pr, pg, pb].map(f32::from));
                eprintln!(
                    "{minute} {face} {material:?}: L {l:.3} C {c:.3} h {h:.0} \
                     (paint L {pl:.3} C {pc:.3} h {ph:.0})"
                );
                let keeps = match material {
                    // Near-white limewash is known by staying the palest
                    // surface (below). Its faint warmth may fade to grey in
                    // the 17:00 shade, but never past grey toward blue.
                    Finish::Chalk => hue_gap(h, ph) <= 90.,
                    // Clay stays red earth and slate blue-grey: the
                    // pigment's hue, and at least half its colourfulness
                    // for its lightness.
                    _ => hue_gap(h, ph) <= 35. && c / l >= 0.5 * pc / pl,
                };
                if !keeps {
                    failures.push(format!("{minute} {face} {material:?}"));
                }
            }
            let [clay, slate, chalk] = seen;
            // Limewash stays the pale surface, and the two roofs stay apart.
            if chalk[0] < clay[0].max(slate[0]) + 0.1 || hue_gap(clay[2], slate[2]) < 90. {
                failures.push(format!("{minute} {face} separation"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

// Mean absolute change per channel between two images of one size.
fn drift(a: &[u8], b: &[u8]) -> f64 {
    let total: u64 = a
        .iter()
        .zip(b)
        .enumerate()
        .filter(|(i, _)| i % 4 != 3)
        .map(|(_, (x, y))| u64::from(x.abs_diff(*y)))
        .sum();
    total as f64 / (a.len() / 4 * 3) as f64
}

#[test]
#[ignore = "painted ground and walls under quarter-pixel pan and zoom; requires a wgpu adapter"]
fn painted_surfaces_hold_still_under_sub_pixel_pan_and_zoom() {
    // A picture that moves by a quarter pixel should change by about a
    // quarter as much as one moved by a whole pixel. Detail finer than a
    // pixel instead flickers by nearly as much at either step. Unfaded
    // eighth-metre grass grain measured 0.43 at 88 m; smooth detail is
    // about 0.3.
    const LIMIT: f64 = 0.36;
    let mut world = World::default();
    let hall = crate::Site::new([0.; 2], [6.; 2], Some(crate::Side::North));
    world.place("hall".into(), hall).unwrap();
    let mut r = Renderer::new().unwrap();
    let g = r.upload(&world, None).unwrap();
    let mut frame = Frame::default();
    frame.prepare(world.environment.sample());
    let mut failures = Vec::new();
    // From settlement zoom out past the grass grain fade, in metres per
    // pixel 0.034 to 0.55.
    for span in [11., 22., 44., 88., 176.] {
        let base = Camera {
            size: [320, 200],
            span,
            tilt: Some(40.),
            yaw: -45.,
            ..Camera::default()
        };
        let cam = base.resolve().unwrap();
        // Metres of target per pixel of image along the screen's x.
        let o = cam.project(Vec3::ZERO);
        let ex = cam.project(Vec3::X) - o;
        let ez = cam.project(Vec3::Z) - o;
        let det = ex.x * ez.y - ex.y * ez.x;
        let right = glam::Vec2::new(ez.y, -ex.y) / det;
        let target = r.target(cam.size);
        let mut image = |c: Camera| {
            r.draw(&g, c.resolve().unwrap(), &target, None, &frame);
            r.readback(&target.output).unwrap()
        };
        let still = image(base);
        let pan = |px: f32| Camera {
            target: (right * px).to_array(),
            ..base
        };
        // Zoom about the centre so the image edges move by `px`.
        let zoom = |px: f32| Camera {
            span: span * (1. + 2. * px / 320.),
            ..base
        };
        for (motion, step) in [("pan", &pan as &dyn Fn(f32) -> Camera), ("zoom", &zoom)] {
            let quarter = drift(&still, &image(step(0.25)));
            let whole = drift(&still, &image(step(1.)));
            let ratio = quarter / whole;
            eprintln!("{span} m {motion}: {quarter:.3} / {whole:.3} = {ratio:.2}");
            if ratio > LIMIT {
                failures.push(format!("{span} m {motion} {ratio:.2}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

/// Geometry edges hold still in motion: along film-speed pan, orbit and
/// zoom paths, the frame's error against a 4x4 supersampled reference
/// may change only a bounded share of what the reference itself changes.
/// Shadows, sky and painted materials are off, so what remains is the
/// coverage of edges. At 4 samples the worst path measured .26; at 8, .18.
#[test]
#[ignore = "edge coverage under film-speed motion; requires a wgpu adapter with 8x MSAA"]
fn edges_crawl_within_budget_under_film_speed_motion() {
    use effects::Effect;
    const LIMIT: f64 = 0.25;
    let world = load("terrace");
    let mut r = Renderer::new().unwrap();
    assert_eq!(r.msaa.samples, 8, "{:?}", r.msaa);
    let g = r.upload(&world, None).unwrap();
    // The centre of an 840-pixel view of 25.8 m, at the same metres per
    // pixel, so the 4x4 reference fits the 2048-pixel camera.
    let size = [512, 328];
    let fine = size.map(|n| 4 * n);
    let mut frame = Frame::default();
    frame.prepare(world.environment.sample());
    for effect in [Effect::Shadows, Effect::Sky, Effect::Materials] {
        frame.effects.set(effect, false);
    }
    let base = Camera {
        size,
        span: 25.8 * 512. / 840.,
        yaw: 338.,
        ..Camera::default()
    };
    let cam = base.resolve().unwrap();
    let o = cam.project(Vec3::ZERO);
    let [ex, ez] = [Vec3::X, Vec3::Z].map(|v| cam.project(v) - o);
    let right = glam::Vec2::new(ez.y, -ex.y) / (ex.x * ez.y - ex.y * ez.x);
    let (native, reference) = (r.target(size), r.target(fine));
    // Average in linear light, as the hardware resolve does.
    let linear: Vec<f32> = (0..=255)
        .map(|b| {
            let c = b as f32 / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
        .collect();
    let encode = |l: f32| {
        let c = if l <= 0.0031308 {
            l * 12.92
        } else {
            1.055 * l.powf(1. / 2.4) - 0.055
        };
        c * 255.
    };
    // 1.3 px a frame: a brisk pan or turn at 60 Hz.
    let step = 1.3 / size[0] as f32;
    let at = |path, k: f32| match path {
        "pan" => Camera {
            target: (right * 1.3 * k).to_array(),
            ..base
        },
        "orbit" => Camera {
            yaw: base.yaw + (2. * step * k).to_degrees(),
            ..base
        },
        _ => Camera {
            span: base.span * (1. + 2. * step).powf(k),
            ..base
        },
    };
    let (w, h) = (size[0] as usize, size[1] as usize);
    let mut failures = Vec::new();
    for path in ["pan", "orbit", "zoom"] {
        let mut last: Option<(Vec<f32>, Vec<f32>)> = None;
        let [mut flicker, mut moved] = [0_f64; 2];
        for k in 0..24 {
            let c = at(path, k as f32);
            r.draw(&g, c.resolve().unwrap(), &native, None, &frame);
            let shown = r.readback(&native.output).unwrap();
            let sizing = Camera { size: fine, ..c };
            r.draw(&g, sizing.resolve().unwrap(), &reference, None, &frame);
            let hi = r.readback(&reference.output).unwrap();
            let mut truth = vec![0_f32; w * h * 3];
            for (i, t) in truth.iter_mut().enumerate() {
                let (p, ch) = (i / 3, i % 3);
                let (x, y) = (p % w, p / w);
                let mut sum = 0.;
                for dy in 0..4 {
                    let row = (4 * y + dy) * 4 * w;
                    for dx in 0..4 {
                        sum += linear[usize::from(hi[(row + 4 * x + dx) * 4 + ch])];
                    }
                }
                *t = encode(sum / 16.);
            }
            let error: Vec<f32> = (0..w * h * 3)
                .map(|i| f32::from(shown[i / 3 * 4 + i % 3]) - truth[i])
                .collect();
            if let Some((old_truth, old_error)) = &last {
                let change = |a: &[f32], b: &[f32]| {
                    a.iter()
                        .zip(b)
                        .map(|(a, b)| f64::from((a - b).abs()))
                        .sum::<f64>()
                };
                flicker += change(&error, old_error);
                moved += change(&truth, old_truth);
            }
            last = Some((truth, error));
        }
        let share = flicker / moved;
        eprintln!("{path}: flicker share {share:.3}");
        if share > LIMIT {
            failures.push(format!("{path} {share:.3}"));
        }
    }
    assert!(failures.is_empty(), "over {LIMIT}: {failures:?}");
}
