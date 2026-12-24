//! The reference keeps the original index order, 16 m cells, gap decisions
//! and camera-only roof exclusion. Compare actual GPU results, not masks.
use super::*;

pub(super) fn stops(size: [u32; 2]) -> [Camera; 5] {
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

fn compare<S: Scene>(
    r: &mut Renderer,
    pages: &[S; 2],
    target: &Target,
    camera: Camera,
    cut: Option<&str>,
) -> [DrawStats; 2] {
    compare_at(r, pages, target, camera, cut, Light::NOON)
}

fn compare_at<S: Scene>(
    r: &mut Renderer,
    pages: &[S; 2],
    target: &Target,
    camera: Camera,
    cut: Option<&str>,
    light: Light,
) -> [DrawStats; 2] {
    let mut input = Frame {
        light,
        ..Default::default()
    };
    // Smoke is no page's geometry.
    input.effects.set(effects::Effect::Wind, false);
    compare_frame(r, pages, target, camera, cut, &input)
}

fn compare_frame<S: Scene>(
    r: &mut Renderer,
    pages: &[S; 2],
    target: &Target,
    camera: Camera,
    cut: Option<&str>,
    input: &Frame,
) -> [DrawStats; 2] {
    let light = input.light;
    let mut frame = |g: &S| {
        let stats = r.draw(g, camera, target, cut, input);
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
            panic!("{count} changed {name} samples: {light:?}, {camera:?}, {cut:?}");
        }
    }
    assert_eq!(a.scene_vertex_bytes, b.scene_vertex_bytes);
    assert_eq!(a.scene_index_bytes, b.scene_index_bytes);
    // The second finds its lamps already there.
    assert!(b.dynamic_upload_bytes <= a.dynamic_upload_bytes);
    assert_eq!(a.last_static.uploaded, b.last_static.uploaded);
    [a, b]
}

fn pair(r: &Renderer, w: &World) -> [Geometry; 2] {
    [r.upload_reference(w).unwrap(), r.upload(w, None).unwrap()]
}

/// Break every side of the roof, and with it the ridge they carry.
fn unroof(s: &mut crate::Session) {
    for part in ["roof_front", "roof_back", "roof_left", "roof_right"] {
        s.execute(crate::Command::Break {
            id: "b".into(),
            part: part.into(),
        })
        .unwrap();
    }
}

#[test]
fn watermill_moves_with_its_door_and_keeps_the_wheel_when_the_roof_falls() {
    let mut site = load("river").sites["plot2"].plan.body().into_owned();
    assert!(site.rotor().is_some());
    assert_eq!(site.construction.unwrap().tile, crate::Finish::Tile);
    site.center = glam::DVec2::new(1., -2.);
    site.size = glam::DVec2::new(6., 5.);
    site.door = Some(crate::Side::South);
    let mut s = crate::Session::default();
    s.execute(crate::Command::Site {
        id: "b".into(),
        site,
    })
    .unwrap();
    assert!(s.world.doorway("b", 0.8, 1.8).unwrap().hit.is_none());
    let cover = |w: &World| w.shelter([1., 2., -2.], [0.; 2]).unwrap();
    assert_eq!(cover(&s.world).unwrap().part, Part::Roof);
    unroof(&mut s);
    assert!(cover(&s.world).is_none());
    // West of the moved wall at x=-2. Only the axle reaches this ray.
    let from = [-4., 1.7, -2.];
    let to = [-2.5, 1.7, -2.];
    let ray = crate::geometry::Cast::segment(from.into(), to.into(), glam::DVec3::ZERO);
    let hit = s.world.sweep(from, to, [0.02; 3]).unwrap().unwrap();
    assert_eq!(hit.part, Part::Wall);
    assert_eq!(Mesh::pick(&s.world, ray, None), Some((hit.site, hit.part)));
}

#[test]
fn bakery_stacks_turn_with_the_door_and_lift_with_the_roof() {
    let mut site = load("river").sites["plot3"].plan.clone();
    assert!(site.carries().iter().any(crate::kit::Fixture::vents));
    site.center = glam::DVec2::ZERO;
    site.door = Some(crate::Side::South);
    let ridge = f64::from(site.wall_height.unwrap() + site.rise());
    let mut s = crate::Session::default();
    s.execute(crate::Command::Site {
        id: "b".into(),
        site,
    })
    .unwrap();
    assert!(s.world.doorway("b", 0.8, 1.8).unwrap().hit.is_none());
    // Both rays stop above the tiles. The original west-facing pair
    // would lie on the other diagonal.
    let stacks = [-1., 1.].map(|d| {
        let at = |y| glam::DVec3::new(0.9 * d, ridge + y, -0.62 * d);
        crate::geometry::Cast::segment(at(3.), at(0.4), glam::DVec3::ZERO)
    });
    for ray in stacks {
        assert_eq!(
            Mesh::pick(&s.world, ray, None),
            Some(("b".into(), Part::Roof))
        );
        assert!(Mesh::pick(&s.world, ray, Some("b")).is_none());
    }
    s.execute(crate::Command::Break {
        id: "b".into(),
        part: "roof_front".into(),
    })
    .unwrap();
    // The stack on the broken slope falls, the one behind the ridge stands.
    let up = stacks.map(|ray| Mesh::pick(&s.world, ray, None).is_some());
    assert_eq!(up, [false, true]);
}

#[test]
#[ignore = "instanced mill and expanded assembly in both passes; requires a wgpu adapter"]
fn watermill_instances_keep_the_silhouette_and_cutaway_shadow() {
    workshop_instances("plot2");
}

#[test]
#[ignore = "instanced bakery and expanded assembly in both passes; requires a wgpu adapter"]
fn bakery_instances_keep_the_silhouette_and_cutaway_shadow() {
    workshop_instances("plot3");
}

#[test]
fn turned_store_keeps_its_loading_canopy_when_the_roof_is_lifted() {
    let mut store = load("river").sites["plot1"].plan.body().into_owned();
    assert!(store.loading_bay());
    store.center = glam::DVec2::ZERO;
    store.door = Some(crate::Side::South);
    store.vary_building(19).unwrap();
    let mut w = World::default();
    w.place("store".into(), store).unwrap();
    // Over the approach, a metre beyond the south wall and outside
    // both the eaves and the old west-facing canopy.
    let ray = crate::geometry::Cast::segment(
        [0., 6., 3.5].into(),
        [0., 2., 3.5].into(),
        glam::DVec3::ZERO,
    );
    assert_eq!(
        Mesh::pick(&w, ray, Some("store")),
        Some(("store".into(), Part::Wall))
    );
}

#[test]
#[ignore = "instanced store and expanded assembly in both passes; requires a wgpu adapter"]
fn store_instances_keep_the_silhouette_and_cutaway_shadow() {
    workshop_instances("plot1");
}

fn workshop_instances(id: &str) {
    let mut r = Renderer::new().unwrap();
    let site = load("river").sites[id].plan.clone();
    let center = site.center.as_vec2().to_array();
    let mut w = World::default();
    w.place(id.into(), site).unwrap();
    let [expanded, shared] = pair(&r, &w);
    assert!(shared.last_upload().site_bytes * 2 < expanded.last_upload().site_bytes);
    eprintln!(
        "{id}: {} static bytes expanded, {} instanced, {} retained model bytes",
        expanded.last_upload().site_bytes,
        shared.last_upload().site_bytes,
        w.sites[id].model.retained_bytes()
    );
    let cam = Camera {
        size: [640, 480],
        span: 14.,
        tilt: Some(36.),
        yaw: 36.,
        target: center,
        target_y: 2.5,
    }
    .resolve()
    .unwrap();
    let target = r.target(cam.size);
    let mut draw = |g: &Geometry, cut| {
        let stats = r.draw(g, cam, &target, cut, &Frame::default());
        (
            stats,
            r.readback(&target.output).unwrap(),
            r.readback(r.shadow.texture()).unwrap(),
        )
    };
    let (a, reference, _) = draw(&expanded, None);
    let (b, whole, depth) = draw(&shared, None);
    assert_eq!(a.last_static.uploaded, b.last_static.uploaded);
    // Reassociating rotated half-axes can shift a silhouette sample.
    let changed = |a: &[u8], b: &[u8]| {
        a.as_chunks::<4>()
            .0
            .iter()
            .zip(b.as_chunks::<4>().0)
            .filter(|(x, y)| x != y)
            .count()
    };
    let pixels = whole.len() / 4;
    let diff = changed(&whole, &reference);
    assert!(diff < pixels / 1000, "{diff} pixels differ");
    let (_, lifted, shadow) = draw(&shared, Some(id));
    assert!(changed(&whole, &lifted) > pixels / 20);
    assert!(depth == shadow, "cutaway removed a caster");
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
    // At 320 px both counts include the same coarse trees. Bound both
    // the unmerged triangle decisions and the draws after filling short gaps.
    for (name, budget) in [
        (
            "town",
            [
                ([62_202, 200_336], [7_852, 8_060], [63_042, 202_034, 93]),
                ([178_706, 346_482], [13_736, 8_232], [181_658, 349_944, 81]),
                ([346_190, 356_942], [0, 0], [346_190, 356_942, 72]),
            ],
        ),
        (
            "forest",
            [
                ([58_834, 195_412], [9_054, 9_262], [59_674, 198_096, 101]),
                ([179_638, 360_734], [14_910, 8_288], [183_576, 364_196, 113]),
                ([343_004, 361_286], [0, 0], [343_004, 361_286, 120]),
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
            let matrices = cam.matrices(pages[0].height_bounds(), camera::SUN);
            let unmerged = |n, m, view: &visibility::View| {
                n - indexed::<false>(&pages[1], m, view) + indexed::<true>(&pages[1], m, view)
            };
            let unmerged = [
                unmerged(
                    after.camera,
                    matrices[0],
                    &visibility::View::Eye(cam.direction()),
                ),
                unmerged(
                    after.shadow,
                    matrices[1],
                    &visibility::View::Sun(camera::SUN),
                ),
            ];
            let fits = |drawn: &[u32], measured: &[u32]| {
                let within = |(&n, &m): (&u32, &u32)| n <= super::budget(m);
                assert!(drawn.iter().zip(measured).all(within), "{name}: {drawn:?}");
            };
            fits(&unmerged, &raw);
            let clipped = matrices.map(|m| {
                indexed::<true>(&pages[0], m, &visibility::View::AllRooms)
                    - indexed::<true>(&pages[1], m, &visibility::View::AllRooms)
            });
            assert!(
                clipped.iter().zip(whole).all(|(&n, least)| n >= least),
                "whole buildings and adjacent gaps: {name} {cam:?} {clipped:?}"
            );
            fits(&[after.camera, after.shadow, b.draw_calls], &submitted);
            if i == 2 {
                assert_eq!(before.camera - after.camera, 22752);
                assert_eq!(before.shadow - after.shadow, 12000);
                assert_eq!(a.draw_calls, b.draw_calls);
            } else {
                let intact = r.readback(&target.output).unwrap();
                let depth = r.readback(r.shadow.texture()).unwrap();
                let cut = Some("mill-7");
                let lifted = compare(&mut r, &pages, &target, cam, cut);
                let calls = check_bound(&r, &pages, cam, cut, Light::NOON);
                assert_eq!(calls.map(|[c, s]| c + s), lifted.map(|f| f.draw_calls));
                assert!(
                    intact != r.readback(&target.output).unwrap(),
                    "{name} {cam:?}"
                );
                assert!(depth == r.readback(r.shadow.texture()).unwrap());
            }
        }
        let cam = stops(size)[2];
        let [a, b] = compare(&mut r, &pages, &target, cam, Some("mill-7"));
        let calls = check_bound(&r, &pages, cam, Some("mill-7"), Light::NOON);
        assert_eq!(calls.map(|[c, s]| c + s), [a.draw_calls, b.draw_calls]);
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
        r.draw(&missing, cam, &target, None, &Frame::default());
        assert!(full != r.readback(&target.output).unwrap(), "{id}");
    }

    // A ten-degree opening still admits a grazing view of furniture.
    let mut w = World::default();
    let mut site = town.sites["home2"].plan.clone();
    site.door_angle = Some(10.);
    let cam = Camera {
        size,
        span: 4.,
        yaw: 15.,
        ..door_camera(&site)
    };
    w.place("home2".into(), site).unwrap();
    let pages = pair(&r, &w);
    compare(&mut r, &pages, &target, cam, None);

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

    // The legacy single leaf doesn't seal the kit envelope. Removing its
    // interior only changed two color samples on Metal; the submitted
    // triangle count is the backstop even when sampling hides that error.
    let mut legacy = crate::Site::new([0.; 2], [6., 4.5], Some(crate::Side::South));
    legacy.door_angle = Some(90.);
    legacy.wall_height = Some(2.6);
    legacy.roof_rise = Some(0.5);
    let mut w = World::default();
    w.place("legacy".into(), legacy).unwrap();
    let cam = Camera {
        size,
        span: 5.,
        tilt: Some(30.),
        yaw: 150.,
        target_y: 1.3,
        ..Camera::default()
    };
    let pages = pair(&r, &w);
    let [a, b] = compare(&mut r, &pages, &target, cam, None);
    assert_eq!(a.triangles, b.triangles);
}

#[test]
#[ignore = "physical roof loss versus camera cutaway; requires a wgpu adapter"]
fn roof_loss_keeps_the_exposed_room_and_releases_the_shadow() {
    let mut s = crate::Session::default();
    s.execute(
        serde_json::from_str(
            r#"{"op":"site","id":"b","center":[0,0],"size":[7,6],"door":"south",
            "wall_height":3,"roof_rise":2.5,"construction":{"roof":"gable","front_bay":"window",
            "side_bay":"window","plaster":"lime","tile":"tile"}}"#,
        )
        .unwrap(),
    )
    .unwrap();
    let mut r = Renderer::new().unwrap();
    let cam = Camera {
        size: [640, 448],
        tilt: Some(76.),
        span: 16.,
        yaw: 0.,
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let target = r.target(cam.size);
    // The sky row off: the room's shading is the sun's alone.
    let sun = Frame::default().open_sky();
    let pages = pair(&r, &s.world);
    let [full, intact] = compare_frame(&mut r, &pages, &target, cam, None, &sun);
    let roof = r.readback(&target.output).unwrap();
    let depth = r.readback(r.shadow.texture()).unwrap();
    // Sealed: 8 hearth boxes + 10 furniture boxes hidden from the eye;
    // only the latter hidden from the sun.
    assert_eq!(full.last_static.camera - intact.last_static.camera, 18 * 12);
    assert_eq!(full.last_static.shadow - intact.last_static.shadow, 10 * 12);

    let [_, cut] = compare_frame(&mut r, &pages, &target, cam, Some("b"), &sun);
    let lifted = r.readback(&target.output).unwrap();
    assert!(
        depth == r.readback(r.shadow.texture()).unwrap(),
        "lift changed sun depth"
    );
    assert_eq!(cut.last_static.shadow, intact.last_static.shadow);
    // Each gable half: skin 2, skirt 6, aprons 4, plaster 1, post 12,
    // two rakes of 7. Plus two chimney boxes for the entire house.
    let open = full.last_static.uploaded - (2 * 39 + 2 * 12);
    assert_eq!(cut.last_static.camera, open);

    unroof(&mut s);
    let pages = pair(&r, &s.world);
    compare_frame(&mut r, &pages, &target, cam, None, &sun);
    let exposed = r.readback(&target.output).unwrap();
    let floor = (224 * 640 + 240) * 4;
    assert_ne!(roof[floor..floor + 4], lifted[floor..floor + 4]);

    // The lower ceiling changes the sun matrices. Prove shadow loss
    // on the grass, not by comparing depth bytes across those projections.
    // Noon sun (-.65, 1, .42): project (x,h,z) to (x+.65h,z-.42h).
    // Ridge (h=5.5, z=0, x up to 3.46) reaches (7.035,-2.31).
    // On the south slope h=5.5-2.41z/3; z=0.12..0.35 m
    // projects to Z=-2.15..-1.84, X beyond 6.8. No wall reaches X=6
    // (3.6+.65*3=5.55). Sample X=6..6.4: yaw zero, 40 px/m,
    // ground row 224+40*sin(76°)*Z. Only physical removal lights it.
    for y in 141..152 {
        for x in 560..576 {
            let i = (640 * y + x) * 4;
            assert_eq!(
                roof[i..i + 4],
                lifted[i..i + 4],
                "lift changed grass at {x},{y}"
            );
            assert!(
                exposed[i + 1] > lifted[i + 1].saturating_add(20),
                "roof shadow remains at {x},{y}"
            );
        }
    }
}

#[test]
#[ignore = "daylight budgets; requires a wgpu adapter"]
fn building_visibility_daylight() {
    let mut r = Renderer::new().unwrap();
    let size = [960, 600];
    let target = r.target(size);
    // Per stop: camera triangles / draws, then sun at 10:00 and 14:00.
    // Reuse the same uploaded pages for both times.
    for (name, budget) in [
        (
            "town",
            [
                [(63042, 50), (101878, 52), (138154, 48)],
                [(184734, 43), (234160, 52), (282346, 45)],
                [(354282, 36), (374874, 37), (365034, 36)],
                [(53738, 39), (134550, 42), (115950, 42)],
                [(53182, 39), (76978, 34), (75736, 41)],
            ],
        ),
        (
            "forest",
            [
                [(59674, 50), (95864, 54), (134754, 53)],
                [(184232, 51), (240760, 67), (283342, 64)],
                [(350728, 58), (382356, 63), (371980, 62)],
                [(48402, 40), (132460, 52), (116974, 49)],
                [(47082, 37), (68498, 33), (66436, 39)],
            ],
        ),
    ] {
        let mut pages = pair(&r, &load(name));
        for (cam, [eye, morning, afternoon]) in stops(size).into_iter().zip(budget) {
            for (minute, sun) in [(600, morning), (840, afternoon)] {
                let light = crate::Environment::new(minute).unwrap().light();
                // Verify every pinned endpoint against all casters too,
                // including the two off-centre views.
                pages[0].disable_culling = true;
                compare_at(&mut r, &pages, &target, cam, None, light);
                pages[0].disable_culling = false;
                let [a, b] = compare_at(&mut r, &pages, &target, cam, None, light);
                let calls = check_bound(&r, &pages, cam, None, light);
                assert_eq!(calls.map(|[c, s]| c + s), [a.draw_calls, b.draw_calls]);
                let [c, s] = calls[1];
                let drawn = [(b.last_static.camera, c), (b.last_static.shadow, s)];
                for (drawn, measured) in drawn.into_iter().zip([eye, sun]) {
                    assert!(
                        drawn.0 <= super::budget(measured.0)
                            && drawn.1 <= super::budget(measured.1),
                        "{name} {minute} {cam:?}: {drawn:?}"
                    );
                }
            }
        }
    }
}

// Unlike the original-order room reference, this disables ALL clipping:
// cells, building shells and rooms, and independently submitted trees.
#[test]
#[ignore = "non-noon unculled color and raw depth; requires a wgpu adapter"]
fn daylight_culling_matches_all_casters() {
    let mut r = Renderer::new().unwrap();
    let size = [320, 200];
    let target = r.target(size);
    for name in ["town", "forest"] {
        let mut pages = pair(&r, &load(name));
        pages[0].disable_culling = true;
        for minute in [600, 840] {
            let light = crate::Environment::new(minute).unwrap().light();
            for cam in stops(size).into_iter().take(3) {
                let [all, clipped] = compare_at(&mut r, &pages, &target, cam, None, light);
                if cam.span == 36. {
                    assert!(clipped.last_static.shadow < all.last_static.shadow);
                    let [eye, sun] = &r.tree_draws;
                    // At least one tree is a caster outside the eye walk.
                    assert!(sun.iter().any(|s| s.instances.clone().any(|i| {
                        !eye.iter()
                            .any(|e| e.page == s.page && e.instances.contains(&i))
                    })));
                }
            }
        }
    }
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn underpass_house_culling_matches_full_draw_with_and_without_the_cap() {
    let mut r = Renderer::new().unwrap();
    let mut pages = pair(&r, &load("underpass-house"));
    pages[0].disable_culling = true;
    let cam = Camera {
        size: [480, 320],
        target: [4., 3.],
        target_y: 1.5,
        span: 24.,
        yaw: -35.,
        tilt: Some(55.),
    }
    .resolve()
    .unwrap();
    let target = r.target(cam.size);
    for cut in [None, Some("pass")] {
        compare(&mut r, &pages, &target, cam, cut);
    }
}

#[test]
#[ignore = "fitted light vs all casters, including decks and cutaways; requires a wgpu adapter"]
fn daylight_fitted_culling_matches_all_casters() {
    let mut r = Renderer::new().unwrap();
    let size = [320, 200];
    let target = r.target(size);
    let town = load("town");
    let ridge = load("ridge");
    let mut far = World::default();
    for (x, angle, id) in [(-4., 0., "closed"), (4., 90., "open")] {
        let mut site = town.sites["home2"].plan.clone();
        site.center = glam::DVec2::new(9989. + x, -9990.);
        site.door_angle = Some(angle);
        far.place(id.into(), site).unwrap();
    }
    let forest = load("forest");
    // At night also limit the submitted shadow triangles and total draws:
    // a stale room guard can overdraw without changing the depth texture.
    // The forest's first view submits 149_944: 6_960 of them are the lamps'
    // own, 60 for each of 50 door lanterns, 36 for each hearth's fire and 72
    // for each of 30 posts and gate lanterns. Of the draws up to 5 are the
    // flue and oven pots' and the awnings' own meshes.
    for (world, center, cut, moon) in [
        (
            &town,
            None,
            None,
            Some([(146_000, 102), (278_000, 90), (388_000, 74)]),
        ),
        (
            &forest,
            None,
            None,
            Some([(151_000, 109), (293_000, 121), (393_000, 126)]),
        ),
        (&ridge, Some([0.; 2]), None, None),
        (&far, Some([9989., -9990.]), Some("open"), None),
    ] {
        let mut pages = pair(&r, world);
        pages[0].disable_culling = true;
        // With the lowest sun and moon of the day, at 18:00 and 18:30.
        let authored = [1320, 0, 330, 420, 600, 720, 840, 1020, 1080, 1110]
            .map(|m| crate::Environment::new(m).unwrap().light());
        for light in authored
            .into_iter()
            .chain(super::daylight::low_suns().map(|(_, _, l)| l))
        {
            for (i, mut cam) in stops(size).into_iter().take(3).enumerate() {
                if let Some(center) = center {
                    cam.target = center;
                }
                let [_, clipped] = compare_at(&mut r, &pages, &target, cam, cut, light);
                if light == authored[0]
                    && let Some(limits) = moon
                {
                    let used = (clipped.last_static.shadow, clipped.draw_calls);
                    println!("{i}: {used:?} of {:?}", limits[i]);
                    assert!(used.0 <= limits[i].0 && used.1 <= limits[i].1);
                }
            }
        }
    }
}

#[test]
#[ignore = "open hall versus the complete mesh and physical roof; requires a wgpu adapter"]
fn building_visibility_open_hall_keeps_the_room_in_both_passes() {
    let mut r = Renderer::new().unwrap();
    let mut w = load("open-hall");
    let cam = Camera {
        size: [320, 200],
        span: 14.,
        tilt: Some(80.),
        yaw: 0.,
        ..Default::default()
    }
    .resolve()
    .unwrap();
    let target = r.target(cam.size);
    let open = pair(&r, &w);
    let [full, live] = compare(&mut r, &open, &target, cam, None);
    assert_eq!(live.last_static.camera, full.last_static.camera);
    assert_eq!(live.last_static.shadow, full.last_static.shadow);
    let sun = r.readback(r.shadow.texture()).unwrap();
    let color = r.readback(&target.output).unwrap();

    let mut site = w.sites["hall"].plan.clone();
    site.construction.as_mut().unwrap().roof = crate::Roof::Gable;
    site.roof_rise = Some(2.);
    w.place("hall".into(), site).unwrap();
    let covered = pair(&r, &w);
    let [_, shut] = compare(&mut r, &covered, &target, cam, None);
    let shade = r.readback(r.shadow.texture()).unwrap();
    let [_, lifted] = compare(&mut r, &covered, &target, cam, Some("hall"));
    // Both expose the same parts to the eye. Only lifting retains the roof's shadow.
    assert_eq!(lifted.last_static.camera, live.last_static.camera);
    // Two gable sides (39 triangles each) and two chimney blocks (24)
    // replace eight hearth and ten furniture blocks for the eye. The
    // covered sun pass still draws the hearth. Each block has 12 triangles.
    assert_eq!(
        live.last_static.camera + 102,
        shut.last_static.camera + 18 * 12
    );
    assert_eq!(
        live.last_static.shadow + 102,
        shut.last_static.shadow + 10 * 12
    );
    assert_eq!(lifted.last_static.shadow, shut.last_static.shadow);
    assert!(shade == r.readback(r.shadow.texture()).unwrap());
    assert!(shade != sun);
    assert!(color != r.readback(&target.output).unwrap());
    eprintln!(
        "open hall: {:?}, roof on: {:?}, lifted: {:?}",
        live.last_static, shut.last_static, lifted.last_static
    );
}

#[test]
#[ignore = "sun through an east-facing doorway; requires a wgpu adapter"]
fn building_visibility_east_sun() {
    let mut r = Renderer::new().unwrap();
    let mut w = World::default();
    let mut site = load("town").sites["home2"].plan.clone();
    site.center = glam::DVec2::ZERO;
    site.size = [4.5, 5.].into();
    site.door = Some(crate::Side::East);
    site.door_angle = Some(90.);
    w.place("hall".into(), site).unwrap();
    let pages = pair(&r, &w);
    let cam = door_camera(&w.sites["hall"]);
    let target = r.target(cam.size);
    // At 15° from due east the light can enter the open leaves. From
    // due west the shell hides the 120-triangle table, not the hearth.
    for (x, saved) in [(1., 0), (-1., 120)] {
        let light = Light {
            direction: glam::Vec3::new(x, 15_f32.to_radians().tan(), 0.),
            ..Light::NOON
        };
        let [all, live] = compare_at(&mut r, &pages, &target, cam, None, light);
        assert_eq!(all.last_static.shadow - live.last_static.shadow, saved);
        if x > 0. {
            let depth = r.readback(r.shadow.texture()).unwrap();
            let stale = Frame {
                light,
                stale_room_sun: true,
                ..Default::default()
            };
            r.draw(&pages[1], cam, &target, None, &stale);
            assert!(depth != r.readback(r.shadow.texture()).unwrap());
        }
    }
}

// Exercise the room guard independently of the public clock range. The
// third draw keeps the true light matrix and shader but lies to the room
// guard, reproducing the old fixed-sun failure as a negative control.
#[test]
#[ignore = "all-room comparisons and stale-sun controls; requires a wgpu adapter"]
fn building_visibility_sun_sweep() {
    let mut r = Renderer::new().unwrap();
    let size = [320, 200];
    let target = r.target(size);
    for name in ["town", "forest"] {
        let pages = pair(&r, &load(name));
        let mut stale_depth = 0;
        let mut stale_color = 0;
        for cam in stops(size).into_iter().take(3) {
            for elevation in [60_f32, 30., 15., 8., 3.] {
                let (y, horizontal) = elevation.to_radians().sin_cos();
                for azimuth in [-57_f32, 0., 45., 90., 115., 180.] {
                    // Keep the grazing rays and the two views that expose
                    // stale color locally. Release sweeps the entire grid.
                    if cfg!(debug_assertions)
                        && !matches!(
                            (elevation, azimuth),
                            (30. | 15., 0.) | (8., 45.) | (3., 180.)
                        )
                    {
                        continue;
                    }
                    let (x, z) = azimuth.to_radians().sin_cos();
                    let mut frame = Frame::default();
                    frame.light.direction = glam::Vec3::new(x * horizontal, y, z * horizontal);
                    let mut render = |g: &Geometry, f: &Frame| {
                        r.draw(g, cam, &target, None, f);
                        (
                            r.readback(r.shadow.texture()).unwrap(),
                            r.readback(&target.output).unwrap(),
                        )
                    };
                    let reference = render(&pages[0], &frame);
                    let live = render(&pages[1], &frame);
                    assert!(reference == live, "{name} {cam:?} {elevation}°/{azimuth}°");
                    if cfg!(debug_assertions) && stale_depth > 0 && stale_color > 0 {
                        continue;
                    }
                    frame.stale_room_sun = true;
                    let stale = render(&pages[1], &frame);
                    stale_depth += usize::from(reference.0 != stale.0);
                    stale_color += usize::from(reference.1 != stale.1);
                }
            }
        }
        eprintln!("{name}: stale depth {stale_depth}, color {stale_color}");
        assert!(stale_depth > 0 && stale_color > 0, "{name}");
    }
}

// Count the two pass walks per page. Match draw's camera-relative origin
// and cross-check totals against the recorded GPU calls.
fn check_bound(
    r: &Renderer,
    scenes: &[impl Scene; 2],
    cam: Camera,
    cut: Option<&str>,
    light: Light,
) -> [[u32; 2]; 2] {
    let [x, z] = cam.target.map(|c| (c / 4.).round() * 4.);
    let local = Camera {
        target: [cam.target[0] - x, cam.target[1] - z],
        ..cam
    };
    let shift = glam::Mat4::from_translation(glam::Vec3::new(-x, 0., -z));
    let [eye, sun] = local
        .matrices(scenes[0].height_bounds(), light.direction)
        .map(|m| m * shift);
    let mut totals = [[0; 2]; 2];
    let mut reference = scenes[0].pages();
    for page in scenes[1].pages() {
        let original = reference.next().unwrap();
        let passes = [
            (eye, visibility::View::Eye(cam.direction())),
            (sun, visibility::View::Sun(light.direction)),
        ];
        for (i, (matrix, view)) in passes.into_iter().enumerate() {
            let [[a, a_kit], [b, b_kit]] = [original, page].map(|p| {
                let mut n = 0;
                match &p.kind {
                    buffers::Kind::Indexed {
                        buildings, roofs, ..
                    } => {
                        let hidden = cut.filter(|_| i == 0).and_then(|id| roofs.get(id));
                        buildings.ranges(&p.chunks, p.count, matrix, hidden, &view, |_| n += 1);
                    }
                    buffers::Kind::Trees { fir, .. } => visibility::ranges(
                        &p.chunks,
                        p.count,
                        matrix,
                        None,
                        r.trees[usize::from(*fir)].near,
                        |_| n += 1,
                    ),
                }
                // Kit blocks and shared parts follow every page's meshes.
                let mut kit = 0;
                if let Some(blocks) = p.blocks.as_deref() {
                    let cut = cut.filter(|_| i == 0);
                    let hidden = cut.and_then(|id| blocks.roofs.get(id));
                    visibility::ranges(&blocks.chunks, blocks.count, matrix, hidden, 36, |_| {
                        kit += 1;
                    });
                    if let Some(parts) = &blocks.parts {
                        let hidden = cut
                            .and_then(|id| parts.roofs.get(id))
                            .map_or(&[][..], Vec::as_slice);
                        let all = super::super::Content::All;
                        r.parts
                            .draws(parts, Some(matrix), hidden, all, |_, _, _| kit += 1);
                    }
                }
                [n, kit]
            });
            assert_eq!(a_kit, b_kit);
            if let buffers::Kind::Indexed {
                buildings, roofs, ..
            } = &page.kind
                && !buildings.shells.is_empty()
            {
                let lifted = u32::from(i == 0 && cut.is_some_and(|id| roofs.contains_key(id)));
                assert!(
                    b <= 7 + lifted && b <= a + 2 + lifted,
                    "{cam:?} pass {i}: {a} -> {b}"
                );
            } else {
                assert_eq!(a, b);
            }
            totals[0][i] += a + a_kit;
            totals[1][i] += b + b_kit;
        }
    }
    assert!(reference.next().is_none());
    totals
}

fn mixed(house: &crate::Site, origin: glam::DVec2, rows: usize) -> World {
    use crate::Side::*;
    let mut w = World::default();
    for row in 0..rows {
        // Every orientation occurs on both sides of the west-facing
        // furnishing exposure transition.
        let depth = [5.21, 5.23, 4.5, 6.][row % 4];
        for (col, side) in [North, East, South, West].into_iter().enumerate() {
            let mut s = house.clone();
            s.center = origin
                + glam::DVec2::new(
                    8. * col as f64 - 12.,
                    8. * row as f64 - 4. * (rows - 1) as f64,
                );
            s.door = Some(side);
            s.size = match side {
                East | West => [depth, 5.],
                North | South => [5., depth],
            }
            .into();
            w.place(format!("house-{row}-{col}"), s).unwrap();
        }
    }
    w
}

#[test]
#[ignore = "four-sided page, bounded draws and identical colour/depth; requires a wgpu adapter"]
fn building_visibility_mixed() {
    let mut r = Renderer::new().unwrap();
    let size = [192, 120];
    let target = r.target(size);
    let w = mixed(&load("town").sites["home2"], glam::DVec2::ZERO, 12);
    let pages = pair(&r, &w);
    assert!(pages[1].pages().any(
        |p| matches!(&p.kind, buffers::Kind::Indexed { buildings, .. } if buildings.shells.len() == 48)
    ));
    for minute in [600, 720, 840] {
        let light = crate::Environment::new(minute).unwrap().light();
        for (span, tilt) in [(24., 30.), (72., 35.), (180., 65.)] {
            // The local debug pass faces each side; release adds oblique views.
            let step = if cfg!(debug_assertions) { 90 } else { 30 };
            for yaw in (0..360).step_by(step) {
                let cam = Camera {
                    size,
                    span,
                    yaw: yaw as f32,
                    tilt: Some(tilt),
                    target_y: 3.,
                    ..Camera::default()
                };
                let counts = check_bound(&r, &pages, cam, None, light);
                let frames = compare_at(&mut r, &pages, &target, cam, None, light);
                assert_eq!(counts.map(|[c, s]| c + s), frames.map(|f| f.draw_calls));
                if minute == 720 && span == 180. {
                    let [a, b] = frames;
                    // 42 hidden tables; only the six shallower west rooms
                    // admit sun. Trimming a suffix costs no extra draw.
                    assert_eq!(a.last_static.shadow - b.last_static.shadow, 42 * 120);
                    assert_eq!(counts[0], counts[1]);
                }
            }
        }
    }
}

#[test]
#[ignore = "pin draw peaks across a full orbit; requires a wgpu adapter"]
fn building_visibility_peaks() {
    let mut r = Renderer::new().unwrap();
    let size = [320, 200];
    let target = r.target(size);
    // New peak, then per-pass budgets at the two former hot spots.
    for (name, limit, wide, narrow) in [
        ("town", 96, [[36, 36], [38, 36]], [[42, 36], [46, 36]]),
        ("forest", 137, [[60, 62], [62, 62]], [[63, 62], [67, 62]]),
    ] {
        let pages = pair(&r, &load(name));
        let mut peak = (0, Camera::default());
        for span in [36., 60., 84., 100., 120., 140., 160., 180., 204.] {
            for tilt in [30., 32., 35., 40., 45., 55., 65., 72., 80.] {
                for yaw in (0..360).step_by(15) {
                    let cam = Camera {
                        size,
                        span,
                        yaw: yaw as f32,
                        tilt: Some(tilt),
                        target_y: 3.,
                        ..Camera::default()
                    };
                    let [a, b] = check_bound(&r, &pages, cam, None, Light::NOON);
                    let fits = |measured: [[u32; 2]; 2]| {
                        let drawn = [a, b].into_iter().flatten();
                        let mut pairs = drawn.zip(measured.into_iter().flatten());
                        assert!(
                            pairs.all(|(n, m)| n <= super::budget(m)),
                            "{name} {span}: {a:?} {b:?}"
                        );
                    };
                    if span == 160. && tilt == 30. && yaw == 345 {
                        fits(wide);
                    }
                    if span == 120. && tilt == 32. && yaw == 180 {
                        fits(narrow);
                    }
                    if b[0] + b[1] > peak.0 {
                        peak = (b[0] + b[1], cam);
                    }
                }
            }
        }
        assert!(peak.0 <= super::budget(limit), "{name} {peak:?}");
        let [_, b] = compare(&mut r, &pages, &target, peak.1, None);
        assert_eq!(peak.0, b.draw_calls);
    }
}

#[derive(Default)]
struct Stream {
    pages: Vec<Page>,
    top: f32,
}

impl Scene for Stream {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        self.pages.iter()
    }
    fn height_bounds(&self) -> [f32; 2] {
        [0., self.top]
    }
    fn last_upload(&self) -> StaticUpload {
        StaticUpload::default()
    }
}

fn region(r: &Renderer, scenes: &mut [Stream; 2], origin: glam::DVec2, w: &World) {
    let grid = crate::terrain::Lattice::new(origin, 48, 0, vec![0.; 49 * 49]);
    let meshes = [
        RegionMeshes::prepare_with::<true>(&grid, &w.sites, None),
        RegionMeshes::prepare(&grid, &w.sites),
    ];
    for (scene, mesh) in scenes.iter_mut().zip(meshes) {
        scene.pages.extend(r.region_pages(mesh).unwrap().0);
        scene.top = scene.top.max(w.ceiling());
    }
}

#[test]
#[ignore = "kit house spanning two streamed grids; requires a wgpu adapter"]
fn building_visibility_streamed() {
    let mut r = Renderer::new().unwrap();
    let size = [320, 200];
    let target = r.target(size);
    let house = load("town").sites["home2"].plan.clone();
    let mut scenes = [Stream::default(), Stream::default()];
    for (origin, x) in [(-48., -1.), (0., 8.)] {
        let mut w = World::default();
        let mut s = house.clone();
        s.center = glam::DVec2::new(x, 0.);
        w.place("house".into(), s).unwrap();
        region(&r, &mut scenes, glam::DVec2::new(origin, -24.), &w);
    }
    for tilt in [30., 72.] {
        let cam = Camera {
            size,
            span: 24.,
            yaw: 0.,
            tilt: Some(tilt),
            target_y: 2.,
            ..Camera::default()
        };
        let [a, b] = compare(&mut r, &scenes, &target, cam, None);
        assert_eq!(
            a.last_static.camera - b.last_static.camera,
            if tilt == 30. { 0 } else { 432 }
        );
        assert_eq!(a.last_static.shadow - b.last_static.shadow, 240);
        assert_eq!(a.draw_calls, b.draw_calls);
    }
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "25 streamed regions, 200 four-sided kit houses; requires a wgpu adapter"]
fn building_visibility_regions() {
    let mut r = Renderer::new().unwrap();
    let house = load("town").sites["home2"].plan.clone();
    let mut scenes = [Stream::default(), Stream::default()];
    for z in -2..=2 {
        for x in -2..=2 {
            let center = glam::DVec2::new(x as f64, z as f64) * 48.;
            let w = mixed(&house, center, 2);
            region(&r, &mut scenes, center - glam::DVec2::splat(24.), &w);
        }
    }
    let size = [960, 600];
    let target = r.target(size);
    for tilt in [35., 65.] {
        let cam = Camera {
            size,
            span: 420.,
            yaw: 0.,
            tilt: Some(tilt),
            target_y: 3.,
            ..Camera::default()
        };
        let [a, b] = check_bound(&r, &scenes, cam, None, Light::NOON);
        let frames = compare(&mut r, &scenes, &target, cam, None);
        // One exposed furnishing per eight houses. The tail fits inside
        // one gap, so draws alone cannot detect an unsorted tail.
        assert_eq!(
            frames[0].last_static.shadow - frames[1].last_static.shadow,
            25 * 7 * 120
        );
        assert_eq!([a, b], [[25, 25]; 2]);
        assert_eq!(frames.map(|s| s.draw_calls), [50; 2]);
    }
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
                let calls = check_bound(&r, &pages, cam, None, Light::NOON);
                assert_eq!(calls.map(|[c, s]| c + s), [a.draw_calls, b.draw_calls]);
                n += 1;
                eprintln!(
                    "{name} {size:?} {:?} {} {} {} -> {} {} {} {calls:?}",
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
                        let frames = compare(&mut r, &pages, &target, cam, Some(id));
                        let calls = check_bound(&r, &pages, cam, Some(id), Light::NOON);
                        assert_eq!(calls.map(|[c, s]| c + s), frames.map(|f| f.draw_calls));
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
            for delta in [0., -2., 2., -5., 5., -15., 15.] {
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
                c.matrices(pages[1].height_bounds(), camera::SUN)[0],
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
            let [eye, light] = cam.matrices(pages[0].height_bounds(), camera::SUN);
            let mut times = [[0; 200]; 2];
            for step in 0..220 {
                for i in [step % 2, 1 - step % 2] {
                    let start = Instant::now();
                    for _ in 0..100 {
                        let g = black_box(&pages[i]);
                        black_box(indexed::<false>(
                            g,
                            light,
                            &visibility::View::Sun(camera::SUN),
                        ));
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

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "release paired completed frames; requires a wgpu adapter"]
fn benchmark_building_frames() {
    use std::time::Instant;

    let mut r = Renderer::new().unwrap();
    let size = [960, 600];
    let target = r.target(size);
    let poses = Frame::default();
    for scene in ["town", "forest"] {
        let pages = pair(&r, &load(scene));
        for cam in stops(size).into_iter().take(3) {
            let mut times = [[0; 120]; 2];
            for step in 0..150 {
                for i in [step % 2, 1 - step % 2] {
                    let start = Instant::now();
                    r.draw(&pages[i], cam, &target, None, &poses);
                    r.device
                        .poll(gpu::PollType::Wait {
                            submission_index: None,
                            timeout: Some(WAIT),
                        })
                        .unwrap();
                    if step >= 30 {
                        times[i][step - 30] = start.elapsed().as_micros();
                    }
                }
            }
            for t in &mut times {
                t.sort_unstable();
            }
            eprintln!(
                "{scene} {} m completed us/frame p50,p95: {},{} -> {},{}",
                cam.span, times[0][59], times[0][113], times[1][59], times[1][113]
            );
        }
    }
}

// The renderer draws each placement from its part's shared mesh; picking,
// probes, shelter and support read the pieces the placement expanded to.
// Both must be the same solid, in both built-in scenes.
#[test]
fn part_instances_draw_the_pieces_their_placements_expand_to() {
    let meshes = mesh::PartMeshes::build();
    let mut placements = 0;
    for scene in ["terrace", "river"] {
        let world = load(scene);
        for site in world.sites.values() {
            for p in &site.model.placements {
                placements += 1;
                let range = meshes.ranges[usize::from(p.part.0)].clone();
                let indices = &meshes.indices[range.start as usize..range.end as usize];
                // The shader: centre + axes × anchor + unit axes × offset.
                let drawn = |i: u32| {
                    let v = meshes.vertices[i as usize];
                    let [anchor, offset] = [v.anchor, v.offset].map(glam::Vec3::from);
                    let local = anchor * p.half + offset;
                    p.center + p.units[0] * local.x + p.units[1] * local.y + p.units[2] * local.z
                };
                // Boxes keep eight corners and 36 indices; triangles three.
                let mut next = indices.iter().copied();
                for &(shape, _) in &site.model.pieces[p.pieces.clone()] {
                    match shape {
                        crate::geometry::Shape::Block {
                            center,
                            axes: [x, y, z],
                        } => {
                            let base = next.next().unwrap() - mesh::CUBE[0][0];
                            next.nth(34);
                            for i in 0..8 {
                                let s = |bit: u32| if i & bit != 0 { 1. } else { -1. };
                                let expanded = center + x * s(1) + y * s(2) + z * s(4);
                                assert!(drawn(base + i).distance(expanded) < 1e-4, "{scene}");
                            }
                        }
                        crate::geometry::Shape::Triangle(points) => {
                            for point in points {
                                assert!(drawn(next.next().unwrap()).distance(point) < 1e-4);
                            }
                        }
                    }
                }
                assert!(
                    next.next().is_none(),
                    "{scene}: mesh and pieces differ in length"
                );
            }
        }
    }
    assert!(placements > 40, "{placements}");
}
