use super::*;
use crate::{
    Command, Session, Side,
    geometry::{self, Shape},
};
use glam::{Vec2, Vec3};

const BOTH: &str = include_str!("../../../scenes/emission.json");
const CAPS: &str = r#"{"lantern_caps":true,"door_glass":false}"#;
const PANES: &str = r#"{"lantern_caps":false,"door_glass":true}"#;

fn grade_map() -> Command {
    let scene = include_str!("../../../scenes/grade.jsonl");
    serde_json::from_str(scene.lines().next().unwrap()).unwrap()
}

#[test]
fn both_lamps_without_warm_dusk_keep_the_normal_afternoon_light() {
    let mut s = Session::default();
    s.load_emission_fixture(BOTH).unwrap();
    s.execute(Command::SetTime { minute: 930 }).unwrap();
    let mut frame = Frame::default();
    s.prepare_frame(&mut frame, Camera::default(), 0.);
    assert_eq!(frame.light, crate::Environment::new(930).unwrap().light());
}

#[test]
fn daylight_warm_dusk_tracks_the_two_colour_segments_only() {
    // Linear RGB at 14:00, 17:00 and 18:00. Evaluate each minute from
    // integer weights in f64, independently of the f32 light interpolation.
    let afternoon = [0.88, 0.72, 0.48, 0.41, 0.46, 0.56];
    let amber = [0.225, 0.11, 0.04, 0.19, 0.16, 0.24];
    let dark = [0., 0., 0., 0.085, 0.108, 0.15];
    let mut s = Session::default();
    s.load_emission_fixture(include_str!("../../../scenes/dusk-unlit.json"))
        .unwrap();
    let mut frame = Frame::default();
    let mut previous = crate::Environment::new(1439).unwrap().light();
    for minute in 0..1440 {
        s.execute(Command::SetTime { minute }).unwrap();
        s.prepare_frame(&mut frame, Camera::default(), 0.);
        let light = frame.light;
        let reference = crate::Environment::new(minute).unwrap().light();
        assert_eq!(light.direction, reference.direction, "{minute}");
        if (841..1080).contains(&minute) {
            let (start, end, a, b) = if minute <= 1020 {
                (840, 1020, afternoon, amber)
            } else {
                (1020, 1080, amber, dark)
            };
            for i in 0..6 {
                let value = if i < 3 {
                    light.direct[i]
                } else {
                    light.ambient[i - 3]
                };
                let expected = (a[i] * f64::from(end - minute) + b[i] * f64::from(minute - start))
                    / f64::from(end - start);
                assert!(
                    (f64::from(value) - expected).abs() < 1e-7,
                    "{minute}, channel {i}"
                );
            }
        } else {
            assert_eq!(light, reference, "{minute}");
        }
        assert!(
            light.direct.abs_diff_eq(previous.direct, 0.00384),
            "{minute}"
        );
        assert!(
            light.ambient.abs_diff_eq(previous.ambient, 0.0018),
            "{minute}"
        );
        previous = light;
    }
}

#[test]
fn emission_and_wear_refuse_each_other_without_replacing_the_first_fixture() {
    let mut s = Session::default();
    s.execute(grade_map()).unwrap();
    let lamps = "scenes/emission.json".as_ref();
    let wear = "scenes/wear.json".as_ref();
    let conflict = "cannot combine --emission-fixture and --wear-fixture";
    s.load_wear_fixture_file(wear).unwrap();
    let mask = s.wear.clone().unwrap();
    assert_eq!(s.load_emission_fixture_file(lamps).unwrap_err(), conflict);
    assert!(s.emission.is_none() && s.wear.as_ref() == Some(&mask));

    s.execute(grade_map()).unwrap();
    s.load_emission_fixture_file(lamps).unwrap();
    let selection = s.emission.as_ref().unwrap().lamps;
    assert_eq!(s.load_wear_fixture_file(wear).unwrap_err(), conflict);
    assert!(s.wear.is_none());
    assert_eq!(s.emission.as_ref().unwrap().lamps, selection);
}

#[test]
#[ignore = "fixture pages belong to one device; requires a wgpu adapter"]
fn emission_capture_survives_refused_wear_and_renderer_reset() {
    let mut s = Session::default();
    s.execute(grade_map()).unwrap();
    s.execute(Command::SetTime { minute: 1320 }).unwrap();
    s.load_emission_fixture_file("scenes/emission.json".as_ref())
        .unwrap();
    let capture = |s: &mut Session| {
        let crate::Reply::Capture(c) = s
            .execute(Command::Capture {
                camera: Camera {
                    span: 36.,
                    size: [512, 320],
                    ..Camera::default()
                },
                cutaway: None,
            })
            .unwrap()
        else {
            unreachable!()
        };
        c
    };
    let first = capture(&mut s);
    assert!(first.stats.last_upload.site_bytes > 0);
    assert!(
        s.load_wear_fixture_file("scenes/wear.json".as_ref())
            .is_err()
    );
    let retained = capture(&mut s);
    assert_eq!(retained.stats.last_upload.site_bytes, 0);
    assert!(retained.png_base64 == first.png_base64);

    // Reset separately: the rejected load must not invalidate a good cache.
    assert!(s.emission.as_ref().unwrap().geometry.is_some());
    s.reset_renderer();
    assert!(s.renderer.is_none());
    assert!(s.emission.as_ref().unwrap().geometry.is_none());
    let rebuilt = capture(&mut s);
    assert_eq!(
        rebuilt.stats.last_upload.site_bytes,
        first.stats.last_upload.site_bytes
    );
    assert!(rebuilt.png_base64 == first.png_base64);

    // Changing only the colour proposal reuses the same tagged pages.
    s.execute(Command::SetTime { minute: 1020 }).unwrap();
    let original = capture(&mut s);
    s.load_emission_fixture(include_str!("../../../scenes/dusk-lit.json"))
        .unwrap();
    let warm = capture(&mut s);
    assert_eq!(warm.stats.last_upload.site_bytes, 0);
    assert!(warm.png_base64 != original.png_base64);
    assert!(s.load_emission_fixture(r#"{"warm_dusk":false}"#).is_err());
    assert!(capture(&mut s).png_base64 == warm.png_base64);
    s.load_emission_fixture(BOTH).unwrap();
    let restored = capture(&mut s);
    assert_eq!(restored.stats.last_upload.site_bytes, 0);
    assert!(restored.png_base64 == original.png_base64);
}

#[test]
fn emission_fixture_rejects_partial_updates() {
    let settings = |s: &Session| {
        let e = s.emission.as_ref().unwrap();
        (e.lamps, e.warm_dusk)
    };
    let warm = include_str!("../../../scenes/dusk-lit.json");
    for (initial, expected_warmth) in [(PANES, false), (warm, true)] {
        let mut s = Session::default();
        s.load_emission_fixture(initial).unwrap();
        let original = settings(&s);
        assert_eq!(original.1, expected_warmth);
        let mut reject = |bad: &str| {
            let error = s.load_emission_fixture(bad).expect_err(bad);
            assert_eq!(settings(&s), original, "{bad}");
            error
        };
        for bad in [
            r#"{"lantern_caps":true}"#,
            r#"{"lantern_caps":true,"door_glass":0}"#,
            r#"{"lantern_caps":true,"door_glass":false,"radius":1}"#,
            r#"{"lantern_caps":true,"door_glass":true,"warm_dusk":1}"#,
            r#"{"lantern_caps":true,"door_glass":true,"door_glass":false}"#,
            "[true,false]",
        ] {
            reject(bad);
        }
        let duplicate =
            r#"{"lantern_caps":true,"door_glass":true,"warm_dusk":true,"warm_dusk":false}"#;
        assert!(reject(duplicate).starts_with("duplicate field `warm_dusk`"));
        for empty in [
            r#"{"lantern_caps":false,"door_glass":false}"#,
            r#"{"lantern_caps":false,"door_glass":false,"warm_dusk":false}"#,
        ] {
            assert_eq!(
                reject(empty),
                "emission fixture needs a cap or pane selection"
            );
        }
    }
}

#[test]
fn emission_only_replaces_existing_finish_bytes() {
    let mut world = load("town");
    let mut s = Session::default();
    s.load_emission_fixture(BOTH).unwrap();
    let lamps = s.emission.unwrap().lamps;
    let mut tagged = 0;
    let check = |id: &str, site: &crate::PlacedSite| {
        let plain = Mesh::sites(&mut [(id, site)]);
        let lit = Mesh::default().with_sites::<false>(&mut [(id, site)], Some(lamps));
        assert_eq!(plain.indices, lit.indices);
        assert_eq!(plain.vertices.len(), lit.vertices.len());
        let mut count = 0;
        for (a, b) in plain.vertices.iter().zip(lit.vertices) {
            assert_eq!(a.position, b.position);
            assert_eq!(a.paint[..3], b.paint[..3]);
            if a.paint[3] != b.paint[3] {
                assert_eq!((a.paint[3], b.paint[3]), (0, 131));
                count += 1;
            }
        }
        count
    };
    for (id, site) in &world.sites {
        let panes = if site.door.is_some() { 2 } else { 0 };
        let cap = usize::from(site.landmark == Some(crate::Landmark::Lantern));
        let count = check(id, site);
        assert_eq!(count, 8 * (panes + cap), "{id}");
        tagged += count;
    }
    assert_eq!(tagged, 8 * (224 + 16));

    // Authored pigment is not a role: even a glass-coloured facade
    // must not light the wall, jambs or gable.
    let mut store = world.sites["store"].plan.clone();
    store.construction.as_mut().unwrap().plaster = crate::Finish::Glass;
    world.place("store".into(), store).unwrap();
    assert_eq!(check("store", &world.sites["store"]), 8 * 3);
}

fn assert_unlit_block(part: Part, center: Vec3, axes: [Vec3; 3], paint: geometry::Paint) {
    let mut s = Session::default();
    s.load_emission_fixture(BOTH).unwrap();
    let hall = crate::Site::new([0.; 2], [6., 5.], Some(Side::South));
    s.world.place("hall".into(), hall).unwrap();
    let site = s.world.sites.get_mut("hall").unwrap();
    let model = std::sync::Arc::get_mut(&mut site.model).unwrap();
    model.pieces = vec![(Shape::Block { center, axes }, paint)];
    model.sections = vec![geometry::Section { part, range: 0..1 }];
    let mesh =
        Mesh::default().with_sites::<false>(&mut [("hall", site)], Some(s.emission.unwrap().lamps));
    assert_eq!(mesh.vertices.len(), 8);
    for vertex in mesh.vertices {
        assert_eq!(vertex.paint[3], paint[3]);
    }
}

#[test]
fn emission_requires_a_lantern_not_just_cap_paint() {
    assert_unlit_block(
        Part::Roof,
        Vec3::Y * 7.,
        [Vec3::X, Vec3::Y, Vec3::Z].map(|a| a * 0.125),
        geometry::LANTERN_CAP,
    );
}

#[test]
fn emission_requires_glass_not_just_a_pane_sized_wall() {
    // South entrance plane: half the 5 m depth less half the 16 cm wall.
    // The cap shares the plain finish with glass, not its pigment.
    for paint in [geometry::TIMBER, geometry::LANTERN_CAP] {
        assert_unlit_block(
            Part::Wall,
            Vec3::new(1., 1.5, 2.42),
            [
                Vec3::X * 0.3,
                Vec3::Y * 0.5,
                Vec3::Z * (geometry::PANE_DEPTH * 0.5),
            ],
            paint,
        );
    }
}

#[test]
fn emission_follows_east_and_west_entrances_near_the_map_limit() {
    let mut s = Session::default();
    s.load_emission_fixture(PANES).unwrap();
    let lamps = s.emission.unwrap().lamps;
    // This plot crosses |x| = 8192 m, so the kit uses a 1/1024 m grid.
    // The centre below is exactly halfway between grid points:
    // snapping the origin shifts the panes 1/2048 m from the local jamb.
    let off_grid = 8191. + 1. / 2048.;
    for x in [-9990., -off_grid, -5000., 5000., off_grid, 9990.] {
        for (door, sign) in [(Side::East, 1.), (Side::West, -1.)] {
            let mut world = World::default();
            let mut hall = crate::Site::new([x, -x], [5., 6.], Some(door));
            crate::kit::kit()
                .unwrap()
                .roll(&mut hall, crate::Archetype::House, 25);
            hall.construction.as_mut().unwrap().front_bay = crate::Bay::Window;
            world.place("hall".into(), hall).unwrap();
            let mesh = Mesh::default()
                .with_sites::<false>(&mut [("hall", &world.sites["hall"])], Some(lamps));
            // Two 4 cm panes centred 2.42 m out, one on each side of the door.
            // Origin, jamb and vertex each round by at most half a grid
            // step (under 1.5 mm total). Allow 2 mm at the pane faces.
            let mut panes = [0; 2];
            for v in mesh.vertices.iter().filter(|v| v.paint[3] == 131) {
                let [vx, _, vz] = v.position;
                let depth = sign * (vx - x as f32);
                assert!(
                    ((depth - 2.42).abs() - 0.02).abs() < 0.002,
                    "{x} {door:?}: {depth}"
                );
                panes[usize::from(vz > -x as f32)] += 1;
            }
            assert_eq!(panes, [8, 8], "{x} {door:?}");
        }
    }
}

// A box projects to the sum of three line segments. Test the pixel square
// against the screen axes and the normals of those segments (separating axes).
// No colour, finish byte, shader output or fixture predicate selects a box.
struct Mask {
    center: Vec2,
    edges: [(Vec2, f32); 5],
    cap: bool,
}

impl Mask {
    fn covers(&self, pixel: Vec2) -> bool {
        self.edges
            .iter()
            .all(|&(n, limit)| (pixel - self.center).dot(n).abs() <= limit)
    }
}

fn masks(world: &World, c: Camera) -> Vec<Mask> {
    let mut masks = Vec::new();
    for site in world.sites.values() {
        let front = match site.door {
            Some(Side::North) => -Vec3::Z,
            Some(Side::South) => Vec3::Z,
            Some(Side::East) => Vec3::X,
            Some(Side::West) => -Vec3::X,
            None => continue,
        };
        let origin = Vec3::new(site.center.x as f32, 0., site.center.y as f32);
        for (part, pieces) in site.model.parts() {
            for (shape, _) in pieces {
                let Shape::Block { center, axes } = shape else {
                    continue;
                };
                // A lantern sits over the centre. The equally sized cap of
                // an unfitted sails hub projects beyond the gable instead.
                let cap = part == Part::Roof
                    && center.x == origin.x
                    && center.z == origin.z
                    && axes.iter().all(|a| a.length() == 0.125);
                // Only glazing is 4 cm thick on a wall facing the door side.
                let pane = part == Part::Wall
                    && (center - origin).dot(front) > 0.
                    && axes.iter().any(|a| a.dot(front).abs() == 0.02);
                if !cap && !pane {
                    continue;
                }
                let p = c.project(center);
                let a = axes.map(|axis| c.project(center + axis) - p);
                let edges = [Vec2::X, Vec2::Y, a[0].perp(), a[1].perp(), a[2].perp()].map(|n| {
                    let radius: f32 = a.iter().map(|v| v.dot(n).abs()).sum();
                    // Half a pixel plus 0.01 px for f32 projection rounding.
                    (n, radius + 0.51 * n.abs().element_sum())
                });
                masks.push(Mask {
                    center: p,
                    edges,
                    cap,
                });
            }
        }
    }
    masks
}

// This checks the GPU test's projected masks, not the renderer's lamp selection.
#[test]
fn emission_mask_excludes_the_unfitted_sails_hub() {
    let world = load("grade");
    let c = Camera::default().resolve().unwrap();
    let mask = masks(&world, c);
    for (id, lantern) in [("east", false), ("south", true)] {
        let mut cubes = 0;
        for (shape, _) in &world.sites[id].model.pieces {
            if let Shape::Block { center, axes } = shape
                && axes.iter().all(|a| a.length() == 0.125)
            {
                cubes += 1;
                let p = c.project(*center);
                assert_eq!(mask.iter().any(|m| m.cap && m.covers(p)), lantern, "{id}");
            }
        }
        assert_eq!(cubes, 1, "{id}");
    }
}

#[test]
#[ignore = "CPU-projected fixture masks and resolved pixels; requires a wgpu adapter"]
fn daylight_emission_is_confined_to_caps_and_entrance_panes() {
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
        size: [1440, 900],
    }
    .resolve()
    .unwrap();
    let mask = masks(&s.world, c);
    assert_eq!(mask.iter().filter(|m| m.cap).count(), 16);
    assert_eq!(mask.iter().filter(|m| !m.cap).count(), 224);
    let mut renderer = Renderer::new().unwrap();
    let target = renderer.target(c.size);
    let plain = renderer.upload(&s.world, None).unwrap();
    let mut frame = Frame::default();
    for minute in [1320, 720, 360, 361, 1079, 1080] {
        s.execute(Command::SetTime { minute }).unwrap();
        s.prepare_frame(&mut frame, c, s.world.height_bounds()[0]);
        renderer.draw(&plain, c, &target, None, &frame);
        let reference = renderer.readback(&target.output).unwrap();
        for fixture in [CAPS, PANES, BOTH] {
            if minute != 1320 && fixture != BOTH {
                continue;
            }
            s.load_emission_fixture(fixture).unwrap();
            let g = s
                .emission
                .as_mut()
                .unwrap()
                .upload(&renderer, &s.world)
                .unwrap();
            let stats = renderer.draw(g, c, &target, None, &frame);
            assert_eq!(stats.dynamic_upload_bytes, 144 + 32 * frame.len() as u64);
            if minute != 1320 {
                // Every load after the first night repeats BOTH.
                assert_eq!(stats.last_upload.site_bytes, 0, "identical fixture reload");
            }
            let actual = renderer.readback(&target.output).unwrap();
            if (361..1080).contains(&minute) {
                assert!(reference == actual, "emission in daylight at {minute}");
                continue;
            }
            let mut bright = [0; 2];
            for (i, (a, b)) in reference
                .as_chunks::<4>()
                .0
                .iter()
                .zip(actual.as_chunks::<4>().0)
                .enumerate()
            {
                if a == b {
                    continue;
                }
                let p = Vec2::new((i % 1440) as f32, (i / 1440) as f32) + 0.5;
                let piece = mask
                    .iter()
                    .find(|m| {
                        (if m.cap {
                            fixture != PANES
                        } else {
                            fixture != CAPS
                        }) && m.covers(p)
                    })
                    .unwrap_or_else(|| panic!("{fixture}: spill at {p}"));
                let rgb = |p: &[u8; 4]| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
                let gain = (rgb(b) - rgb(a)).dot(Vec3::new(0.2126, 0.7152, 0.0722));
                assert!(gain > 0.);
                // Count pixels gaining at least 50 display luma levels over
                // the unlit frame, so tiny changes cannot meet the area budget.
                bright[usize::from(piece.cap)] += usize::from(gain >= 50.);
            }
            eprintln!("{fixture}: {bright:?} pane/cap pixels gained at least 50 luma");
            assert!(fixture == CAPS || bright[0] >= 1000);
            assert!(fixture == PANES || bright[1] >= 50);
        }
    }
}
