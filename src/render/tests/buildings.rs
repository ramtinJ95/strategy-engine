//! The reference keeps the original index order, 16 m cells, gap decisions
//! and camera-only roof exclusion. Compare actual GPU results, not masks.
use super::*;

fn stops(size: [u32; 2]) -> [Camera; 5] {
    [
        ([25., -22.], 36., -19., 35.),
        ([17., -17.], 84., -21., 49.),
        ([0., 0.], 204., 0., 72.),
        ([-59., -51.], 42., 13., 35.),
        ([60., 48.], 42., -16., 37.),
    ]
    .map(|(target, span, yaw, tilt)| {
        Camera {
            target,
            target_y: 3.,
            span,
            yaw,
            tilt: Some(tilt),
            size,
        }
        .resolve()
        .unwrap()
    })
}

fn compare(
    r: &mut Renderer,
    pages: &[Geometry; 2],
    target: &Target,
    camera: Camera,
    cut: Option<&str>,
) -> [DrawStats; 2] {
    let mut frame = |g| {
        let stats = r.draw(g, camera, target, cut, &Poses::default());
        let color = r.readback(&target.output).unwrap();
        let depth = r.readback(r.shadow.texture()).unwrap();
        (stats, color, depth)
    };
    let (a, color, depth) = frame(&pages[0]);
    let (b, actual, shadow) = frame(&pages[1]);
    for (name, old, new) in [("RGBA", color, actual), ("Depth32Float", depth, shadow)] {
        if old != new {
            let count = old
                .as_chunks::<4>()
                .0
                .iter()
                .zip(new.as_chunks::<4>().0)
                .filter(|(x, y)| x != y)
                .count();
            panic!("{count} changed {name} samples: {camera:?}, {cut:?}");
        }
    }
    assert_eq!(a.scene_vertex_bytes, b.scene_vertex_bytes);
    assert_eq!(a.scene_index_bytes, b.scene_index_bytes);
    assert_eq!(a.dynamic_upload_bytes, b.dynamic_upload_bytes);
    assert_eq!(a.last_static.uploaded, b.last_static.uploaded);
    [a, b]
}

fn pair(r: &Renderer, w: &World) -> [Geometry; 2] {
    [r.upload_reference(w).unwrap(), r.upload(w, None).unwrap()]
}

// Exercise the actual range walk separately from wgpu and its allocations.
fn indexed<const RAW: bool>(g: &Geometry, matrix: glam::Mat4, view: &visibility::View) -> u32 {
    let mut count = 0;
    for p in g.pages() {
        if let buffers::Kind::Indexed { buildings, .. } = &p.kind {
            let add = |r: std::ops::Range<u32>| count += r.len() as u32;
            if RAW {
                buildings.candidates(&p.chunks, p.count, matrix, None, view, add);
            } else {
                buildings.ranges(&p.chunks, p.count, matrix, None, view, add);
            }
        }
    }
    count / 3
}

fn door_camera(s: &crate::Site) -> Camera {
    let (front, _) = s.jamb();
    Camera {
        target: s.entrance().unwrap().0.as_vec2().to_array(),
        target_y: 1.3,
        span: 5.,
        yaw: front.x.atan2(front.z).to_degrees(),
        tilt: Some(30.),
        ..Camera::default()
    }
    .resolve()
    .unwrap()
}

#[test]
#[ignore = "building draw budgets, doorway colour and raw sun depth; requires a wgpu adapter"]
fn building_visibility() {
    let mut r = Renderer::new().unwrap();
    let size = [320, 200];
    let target = r.target(size);
    // Pin both the original unmerged triangle decisions and the final
    // submissions after filling small gaps to keep draws bounded.
    for (name, budget) in [
        (
            "town",
            [
                ([32_910, 110_236], [11_198, 12_836], (33_750, 112_858, 31)),
                ([97_434, 242_242], [15_278, 9_052], (99_652, 242_722, 32)),
                ([246_488, 257_240], [0, 0], (246_488, 257_240, 22)),
            ],
        ),
        (
            "forest",
            [
                ([29_542, 105_312], [13_324, 14_962], (30_382, 109_844, 39)),
                ([95_946, 248_374], [17_404, 9_052], (100_074, 248_854, 64)),
                ([241_868, 263_656], [0, 0], (241_868, 263_656, 70)),
            ],
        ),
    ] {
        let w = load(name);
        let pages = pair(&r, &w);
        for (i, (raw, whole, submitted)) in budget.into_iter().enumerate() {
            let cam = stops(size)[i];
            let [a, b] = compare(&mut r, &pages, &target, cam, None);
            let before = a.last_static;
            let after = b.last_static;
            let matrices = cam.matrices(pages[0].ceiling());
            let unmerged = |n, m, view: &visibility::View| {
                n - indexed::<false>(&pages[1], m, view) + indexed::<true>(&pages[1], m, view)
            };
            let unmerged = [
                unmerged(
                    after.camera,
                    matrices[0],
                    &visibility::View::Eye(cam.direction()),
                ),
                unmerged(after.shadow, matrices[1], &visibility::View::Sun),
            ];
            assert_eq!(unmerged, raw, "{name} {cam:?}");
            let clipped = matrices.map(|m| {
                indexed::<true>(&pages[0], m, &visibility::View::AllRooms)
                    - indexed::<true>(&pages[1], m, &visibility::View::AllRooms)
            });
            assert_eq!(
                clipped, whole,
                "whole buildings and adjacent gaps: {name} {cam:?}"
            );
            assert_eq!(
                (after.camera, after.shadow, b.draw_calls),
                submitted,
                "{name} {cam:?}"
            );
            if i == 2 {
                assert_eq!(before.camera - after.camera, 22752);
                assert_eq!(before.shadow - after.shadow, 12000);
                assert_eq!(a.draw_calls, b.draw_calls);
            }
        }
        let [a, b] = compare(&mut r, &pages, &target, stops(size)[2], Some("mill-7"));
        assert_eq!(a.last_static.camera - b.last_static.camera, 22752 - 216);
        assert_eq!(a.last_static.shadow - b.last_static.shadow, 12000);
    }

    // Negative controls: the hearth alone, and furniture through an open
    // pair of doors. Removing that section must actually change this view.
    let town = load("town");
    for id in ["home2-8", "home2"] {
        let mut w = World::default();
        let site = town.sites[id].plan.clone();
        let cam = door_camera(&site);
        let target = r.target(cam.size);
        w.place(id.into(), site).unwrap();
        let pages = pair(&r, &w);
        let [a, b] = compare(&mut r, &pages, &target, cam, None);
        assert_eq!(a.last_static.camera, b.last_static.camera);
        let full = r.readback(&target.output).unwrap();
        drop(pages);
        let site = w.sites.get_mut(id).unwrap();
        let model = std::sync::Arc::get_mut(&mut site.model).unwrap();
        let i = model
            .sections
            .iter()
            .rposition(|s| s.part == Part::Interior)
            .unwrap();
        model.sections.remove(i);
        let missing = r.upload_reference(&w).unwrap();
        r.draw(&missing, cam, &target, None, &Poses::default());
        assert!(full != r.readback(&target.output).unwrap(), "{id}");
    }

    // Removing the actual roof invalidates the envelope for BOTH passes,
    // unlike a camera cutaway. Keep the whole furnishing range.
    let mut w = World::default();
    w.place("home2".into(), town.sites["home2"].plan.clone())
        .unwrap();
    let house = w.sites.get_mut("home2").unwrap();
    std::sync::Arc::get_mut(&mut house.model)
        .unwrap()
        .sections
        .retain(|s| s.part != Part::Roof);
    let pair_for_room = pair(&r, &w);
    let [a, b] = compare(&mut r, &pair_for_room, &target, stops(size)[2], None);
    assert_eq!(a.last_static.camera, a.last_static.uploaded);
    assert_eq!(a.triangles, b.triangles);
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "all 112 cutaways at both capture sizes; requires a wgpu adapter"]
fn building_visibility_captures() {
    let mut r = Renderer::new().unwrap();
    let mut n = 0;
    for name in ["town", "forest"] {
        let w = load(name);
        let pages = pair(&r, &w);
        for size in [[960, 600], [1440, 900]] {
            let target = r.target(size);
            for cam in stops(size) {
                let [a, b] = compare(&mut r, &pages, &target, cam, None);
                n += 1;
                eprintln!(
                    "{name} {size:?} {:?} {} {} {} -> {} {} {}",
                    cam.target,
                    a.last_static.camera,
                    a.last_static.shadow,
                    a.draw_calls,
                    b.last_static.camera,
                    b.last_static.shadow,
                    b.draw_calls
                );
                for (id, site) in &w.sites {
                    if site.door.is_some() {
                        compare(&mut r, &pages, &target, cam, Some(id));
                        n += 1;
                    }
                }
            }
        }
    }
    assert_eq!(n, 2260);
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "moving paired leaves, orbits and guard crossings; requires a wgpu adapter"]
fn building_visibility_sweep() {
    let mut r = Renderer::new().unwrap();
    let town = load("town");
    let size = [320, 200];
    let target = r.target(size);
    let mut n = 0;
    for (id, door) in [
        ("home2-8", None),
        ("home2", None),
        ("bakery-7", None),
        ("mill-7", None),
        ("store-7", None),
        ("home2", Some(crate::Side::East)),
        ("home2", Some(crate::Side::West)),
    ] {
        let mut w = World::default();
        let mut site = town.sites[id].plan.clone();
        if let Some(side) = door {
            site.door = Some(side);
            site.center = glam::DVec2::new(9990., -9990.);
        }
        let cam = Camera {
            size,
            span: 4.,
            ..door_camera(&site)
        };
        let mut previous = None;
        for angle in (0..=90).step_by(5) {
            site.door_angle = Some(angle as f32);
            w.place(id.into(), site.clone()).unwrap();
            let pages = [
                r.upload_reference(&w).unwrap(),
                r.upload(&w, previous.as_ref()).unwrap(),
            ];
            for delta in [0., -2., 2.] {
                compare(
                    &mut r,
                    &pages,
                    &target,
                    Camera {
                        yaw: cam.yaw + delta,
                        ..cam
                    }
                    .resolve()
                    .unwrap(),
                    None,
                );
                n += 1;
            }
            let [_, current] = pages;
            previous = Some(current);
        }
        let pages = pair(&r, &w);
        for (i, tilt) in (30..=80).step_by(5).enumerate() {
            for j in 0..24 {
                let span = [4., 5., 12., 36., 84., 204., 512.][(i + j) % 7];
                let c = Camera {
                    yaw: cam.yaw + 15. * j as f32,
                    tilt: Some(tilt as f32),
                    span,
                    ..cam
                }
                .resolve()
                .unwrap();
                compare(&mut r, &pages, &target, c, None);
                n += 1;
            }
        }
        // Keep probing both sides of the original visibility transitions,
        // even where filling a short gap now hides one in the draw totals.
        let mut last: Option<(u32, u32)> = None;
        let mut crossed = false;
        for tilt in 30..=80 {
            let c = Camera {
                tilt: Some(tilt as f32),
                ..cam
            };
            let [_, b] = compare(&mut r, &pages, &target, c, None);
            n += 1;
            let raw = indexed::<true>(
                &pages[1],
                c.matrices(pages[1].ceiling())[0],
                &visibility::View::Eye(c.direction()),
            );
            let count = (b.last_static.camera, raw);
            if let Some(prev) = last
                && prev != count
            {
                for step in -22..=2 {
                    let c = Camera {
                        tilt: Some(tilt as f32 + step as f32 * 0.05),
                        ..cam
                    };
                    compare(&mut r, &pages, &target, c, None);
                    n += 1;
                }
                crossed |= prev.0 != count.0;
            }
            last = Some(count);
        }
        assert!(crossed, "{id}");
        eprintln!("{id} {n} cumulative colour + depth pairs");
    }
}

// No driver, GPU work, readback or allocation inside timed loops. Pair
// complete two-pass indexed-page walks and alternate who goes first.
#[cfg(not(debug_assertions))]
#[test]
#[ignore = "release CPU range timing; upload requires a wgpu adapter"]
fn benchmark_building_ranges() {
    use std::{hint::black_box, time::Instant};
    let r = Renderer::new().unwrap();
    for scene in ["town", "forest"] {
        let pages = pair(&r, &load(scene));
        for cam in stops([960, 600]).into_iter().take(3) {
            let [eye, light] = cam.matrices(pages[0].ceiling());
            let mut times = [[0; 200]; 2];
            for step in 0..220 {
                for i in [step % 2, 1 - step % 2] {
                    let start = Instant::now();
                    for _ in 0..100 {
                        let g = black_box(&pages[i]);
                        black_box(indexed::<false>(g, light, &visibility::View::Sun));
                        black_box(indexed::<false>(
                            g,
                            eye,
                            &visibility::View::Eye(black_box(cam).direction()),
                        ));
                    }
                    let ns = start.elapsed().as_nanos() / 100;
                    if step >= 20 {
                        times[i][step - 20] = ns;
                    }
                }
            }
            for t in &mut times {
                t.sort_unstable();
            }
            eprintln!(
                "{scene} {} m indexed ns/frame p50,p95: {},{} -> {},{}",
                cam.span, times[0][99], times[0][189], times[1][99], times[1][189]
            );
        }
    }
}
