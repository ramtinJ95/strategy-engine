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
    traffic.poses(&mut noon, c, 0.);
    assert_eq!(noon.len(), 0);

    // Stress the predicate below the public daylight range. The old
    // noon-only predicate rejected this caster even at 15 degrees.
    let mut low = Frame::default();
    low.light.direction = Vec3::new(-1., 15f32.to_radians().tan(), 0.);
    let mut empty = Frame {
        light: low.light,
        ..Frame::default()
    };
    traffic.poses(&mut low, c, 0.);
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
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(p, q)| p != q)
        .count();
    assert!(changed > 1000, "missing shadow: {changed}");
    // With a wider collection lens the reference always includes the body.
    traffic.poses(&mut empty, Camera { span: 32., ..c }, 0.);
    assert!(b == draw(&empty));
    // Include a load on the offscreen walker and compare both buffers
    // against unconditional submission, not just against the empty eye.
    let pose = empty.walkers[0];
    let mut full = Frame {
        light: low.light,
        ..Default::default()
    };
    full.push(pose, true);
    low.loaded = 1;
    let loaded = draw(&low);
    assert!(loaded != b);
    let depth = r.readback(r.shadow.texture()).unwrap();
    r.draw(&g, c, &target, None, &full);
    assert!(loaded == r.readback(&target.output).unwrap());
    assert!(depth == r.readback(r.shadow.texture()).unwrap());
}

// Independent of the uniform and the sun projection. Both checks use
// these same authored vectors, not the sampled frame direction.
const RAYS: [(u16, DVec3); 2] = [
    (600, DVec3::new(-0.56, 1., 0.96)),
    (840, DVec3::new(-1.10, 1., 0.16)),
];

#[test]
#[ignore = "read back direct light on two wall normals; requires a wgpu adapter"]
fn daylight_lit_walls_follow_the_authored_rays() {
    // White, untextured plaster makes the output just sRGB(illumination).
    // Stay below the windows, away from trim and the overhang shadow.
    let mut world = World::default();
    let hall = crate::Site::new([0.; 2], [6.; 2], Some(crate::Side::North));
    world.place("hall".into(), hall).unwrap();
    let model = std::sync::Arc::get_mut(&mut world.sites.get_mut("hall").unwrap().model).unwrap();
    for (_, paint) in &mut model.pieces {
        *paint = [255, 255, 255, crate::geometry::finish::PLAIN];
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
    for (minute, ray) in RAYS {
        world.environment = crate::Environment::new(minute).unwrap();
        let mut frame = Frame::default();
        frame.prepare(&world, None, cam, world.height_bounds()[0]);
        r.draw(&g, cam, &target, None, &frame);
        let pixels = r.readback(&target.output).unwrap();
        for n in [Vec3::Z, Vec3::NEG_X] {
            let p = cam.project(n * 3. + Vec3::Y * 0.65);
            let red = pixels[(p.y as usize * cam.size[0] as usize + p.x as usize) * 4];
            let cosine = n.dot(ray.as_vec3().normalize());
            let linear = frame.light.ambient.x * 0.84 + frame.light.direct.x * cosine;
            let expected = 255. * (1.055 * linear.powf(1. / 2.4) - 0.055);
            eprintln!("{minute} {n}: {red} vs {expected}");
            // Allow one output level for sRGB conversion and quantization.
            assert!(
                (f32::from(red) - expected).abs() <= 1.,
                "{minute} {n}: {red} vs {expected}"
            );
        }
    }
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
    for (minute, ray) in RAYS {
        world.environment = crate::Environment::new(minute).unwrap();
        let mut frame = Frame::default();
        frame.prepare(&world, None, cam, world.height_bounds()[0]);
        let [empty, actual] = [&bare, &buildings].map(|g| {
            r.draw(g, cam, &target, None, &frame);
            r.readback(&target.output).unwrap()
        });
        let mut counts = [0; 2];
        let mut errors = [0; 2];
        for y in (4..512).step_by(6) {
            for x in (4..512).step_by(6) {
                let (o, v) = cam.ray(
                    glam::Vec2::new(x as f32 + 0.5, y as f32 + 0.5),
                    world.height_bounds(),
                );
                let p = (o - v * (o.y / v.y)).as_dvec3();
                // Ignore eye silhouettes and the two-texel transition at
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
        // One absolute budget per zoom, including noon. CI also checks
        // interior peaks; the release probe checks every supported minute.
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
                frame.prepare(&world, None, camera, world.height_bounds()[0]);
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
    // Both ends of the clamped hour have the same direction. Sample
    // at maximum key on each plateau; azimuth labels rounded to degrees.
    let clamped = [(420, -30), (1020, -82)]
        .map(|(m, az)| (15, az, crate::Environment::new(m).unwrap().light()));
    for (el, az, light) in low_suns().chain(clamped) {
        let sun = light.direction;
        let mut blocked: [Vec<Vec3>; 3] = Default::default();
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
                    if let Some(hit) = cast(p + sun * 0.0002, p + sun * 300.)
                        && (k != 0 || hit.part == Part::Roof)
                    {
                        blocked[k].push(p);
                    }
                }
            }
        }
        let counts = blocked.each_ref().map(Vec::len);
        assert_eq!(counts[2], 2560);
        let frame = Frame {
            light,
            ..Default::default()
        };
        for (i, (mut c, limit)) in stops().into_iter().zip([10, 10, 20]).enumerate() {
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
            // Measured on Metal; allow two taps either side of an edge
            // to round differently. No such allowance behind the door.
            if let Some((blocked, roof, foot)) = match az {
                -30 => Some(([304, 2486, 2560], [20, 28, 34], [6, 0, 27])),
                -82 => Some(([1196, 2560, 2560], [3, 6, 12], [0, 0, 0])),
                _ => None,
            } {
                assert_eq!(counts, blocked);
                assert!(misses[0] <= roof[i] + 2);
                assert!(misses[1] <= foot[i] + 2);
            }
            if az == -57 {
                assert_eq!(counts[1], 2551);
                assert!(misses[1] <= 20);
                if el == 8 {
                    assert_eq!(counts[0], 214);
                    assert!(misses[0] <= limit);
                }
            }
        }
    }
}

#[test]
#[ignore = "physical eave contacts against shadow depth; requires a wgpu adapter"]
fn daylight_eave_contacts_agree_with_the_physical_roof() {
    let mut r = Renderer::new().unwrap();
    let south = crate::Site::new([0.; 2], [7., 6.], Some(crate::Side::West));
    // CI keeps noon, the endpoints and worst eave fractions.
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
            frame.prepare(&world, None, c, world.height_bounds()[0]);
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
