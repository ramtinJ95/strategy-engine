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
#[ignore = "building culling parity, cutaways and doorway controls; requires a wgpu adapter"]
fn building_visibility_culls_sealed_interiors_and_matches_reference() {
    let mut r = Renderer::new().unwrap();
    let size = [320, 200];
    let target = r.target(size);
    for name in ["town", "forest"] {
        let w = load(name);
        let pages = pair(&r, &w);
        for (i, cam) in stops(size).into_iter().take(3).enumerate() {
            let [a, b] = compare(&mut r, &pages, &target, cam, None);
            assert!(b.last_static.camera <= a.last_static.camera, "{name}");
            assert!(b.last_static.shadow <= a.last_static.shadow, "{name}");
            assert!(b.draw_calls <= 160, "{name} stop {i}: {}", b.draw_calls);
            if i == 2 {
                assert!(b.last_static.camera < a.last_static.camera);
                assert!(b.last_static.shadow < a.last_static.shadow);
            } else {
                let intact = r.readback(&target.output).unwrap();
                let depth = r.readback(r.shadow.texture()).unwrap();
                compare(&mut r, &pages, &target, cam, Some("mill-7"));
                assert!(intact != r.readback(&target.output).unwrap(), "{name}");
                assert!(depth == r.readback(r.shadow.texture()).unwrap());
            }
        }
    }

    // Open doorways keep interior sections visible; removing the section changes pixels.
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

    // Physical roof removal exposes the room in both passes; an open hall matches full draw.
    let mut w = load("open-hall");
    let cam = Camera {
        size,
        span: 14.,
        tilt: Some(80.),
        yaw: 0.,
        ..Default::default()
    }
    .resolve()
    .unwrap();
    let open = pair(&r, &w);
    let [full, live] = compare(&mut r, &open, &target, cam, None);
    assert_eq!(live.last_static.camera, full.last_static.camera);
    assert_eq!(live.last_static.shadow, full.last_static.shadow);

    let mut site = w.sites["hall"].plan.clone();
    site.construction.as_mut().unwrap().roof = crate::Roof::Gable;
    site.roof_rise = Some(2.);
    w.place("hall".into(), site).unwrap();
    let covered = pair(&r, &w);
    let [shut_ref, shut] = compare(&mut r, &covered, &target, cam, None);
    assert!(shut.last_static.camera < shut_ref.last_static.camera);
    assert!(shut.last_static.shadow < shut_ref.last_static.shadow);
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
    assert!(intact.last_static.camera < full.last_static.camera);
    assert!(intact.last_static.shadow < full.last_static.shadow);

    let [_, cut] = compare_frame(&mut r, &pages, &target, cam, Some("b"), &sun);
    let lifted = r.readback(&target.output).unwrap();
    assert!(
        depth == r.readback(r.shadow.texture()).unwrap(),
        "lift changed sun depth"
    );
    assert_eq!(cut.last_static.shadow, intact.last_static.shadow);
    assert!(cut.last_static.camera < full.last_static.uploaded);

    unroof(&mut s);
    let pages = pair(&r, &s.world);
    compare_frame(&mut r, &pages, &target, cam, None, &sun);
    let exposed = r.readback(&target.output).unwrap();
    let floor = (224 * 640 + 240) * 4;
    assert_ne!(roof[floor..floor + 4], lifted[floor..floor + 4]);

    // Physical roof removal removes the shadow on grass, whereas lifting keeps it.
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
#[ignore = "daylight culling, east/west sun rooms and underpass parity; requires a wgpu adapter"]
fn building_visibility_daylight_and_underpass_match_all_casters() {
    let mut r = Renderer::new().unwrap();
    let size = [320, 200];
    let target = r.target(size);
    for name in ["town", "forest"] {
        let mut pages = pair(&r, &load(name));
        pages[0].disable_culling = true;
        for minute in [600, 840, 1320] {
            let light = crate::Environment::new(minute).unwrap().light();
            for cam in stops(size).into_iter().take(3) {
                let [all, clipped] = compare_at(&mut r, &pages, &target, cam, None, light);
                assert!(
                    clipped.draw_calls <= 160,
                    "{name} {minute}: {}",
                    clipped.draw_calls
                );
                if cam.span == 36. {
                    assert!(clipped.last_static.shadow < all.last_static.shadow);
                }
            }
        }
    }

    // East-facing doorway admits east sun and culls interior from west sun.
    let mut w = World::default();
    let mut site = load("town").sites["home2"].plan.clone();
    site.center = glam::DVec2::ZERO;
    site.size = [4.5, 5.].into();
    site.door = Some(crate::Side::East);
    site.door_angle = Some(90.);
    w.place("hall".into(), site).unwrap();
    let pages = pair(&r, &w);
    let cam = door_camera(&w.sites["hall"]);
    let door_target = r.target(cam.size);
    let east = Light {
        direction: glam::Vec3::new(1., 15_f32.to_radians().tan(), 0.),
        ..Light::NOON
    };
    let west = Light {
        direction: glam::Vec3::new(-1., 15_f32.to_radians().tan(), 0.),
        ..Light::NOON
    };
    let [all_e, live_e] = compare_at(&mut r, &pages, &door_target, cam, None, east);
    let [all_w, live_w] = compare_at(&mut r, &pages, &door_target, cam, None, west);
    assert_eq!(all_e.last_static.shadow, live_e.last_static.shadow);
    assert!(live_w.last_static.shadow < all_w.last_static.shadow);

    // Underpass house matches unculled draw with and without cap cutaway.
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
    let underpass_target = r.target(cam.size);
    for cut in [None, Some("pass")] {
        compare(&mut r, &pages, &underpass_target, cam, cut);
    }
}

fn mixed(house: &crate::Site, origin: glam::DVec2, rows: usize) -> World {
    use crate::Side::*;
    let mut w = World::default();
    for row in 0..rows {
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
#[ignore = "mixed-orientation and streamed building visibility; requires a wgpu adapter"]
fn building_visibility_streamed_and_mixed_orientations() {
    let mut r = Renderer::new().unwrap();
    let size = [192, 120];
    let target = r.target(size);
    let house = load("town").sites["home2"].plan.clone();
    let w = mixed(&house, glam::DVec2::ZERO, 8);
    let pages = pair(&r, &w);
    for (span, tilt) in [(24., 30.), (180., 65.)] {
        for yaw in [0., 90., 180., 270.] {
            let cam = Camera {
                size,
                span,
                yaw,
                tilt: Some(tilt),
                target_y: 3.,
                ..Camera::default()
            };
            let [a, b] = compare(&mut r, &pages, &target, cam, None);
            assert!(b.draw_calls <= a.draw_calls + 16);
            if span == 180. {
                assert!(b.last_static.shadow < a.last_static.shadow);
            }
        }
    }

    // Kit house spanning two streamed grids keeps parity and culls interiors.
    let mut reference_pages = Vec::new();
    let mut live_pages = Vec::new();
    let mut top = 0_f32;
    for (origin, x) in [(-48., -1.), (0., 8.)] {
        let mut w = World::default();
        let mut s = house.clone();
        s.center = glam::DVec2::new(x, 0.);
        w.place("house".into(), s).unwrap();
        let grid =
            crate::terrain::Lattice::new(glam::DVec2::new(origin, -24.), 48, 0, vec![0.; 49 * 49]);
        let ref_mesh = RegionMeshes::prepare_with::<true>(&grid, &w.sites, None);
        let live_mesh = RegionMeshes::prepare(&grid, &w.sites);
        reference_pages.extend(r.region_pages(ref_mesh).unwrap().0);
        live_pages.extend(r.region_pages(live_mesh).unwrap().0);
        top = top.max(w.ceiling());
    }
    let scenes = [
        TestScene::owned(reference_pages, [0., top]),
        TestScene::owned(live_pages, [0., top]),
    ];
    let stream_target = r.target([320, 200]);
    for tilt in [30., 72.] {
        let cam = Camera {
            size: [320, 200],
            span: 24.,
            yaw: 0.,
            tilt: Some(tilt),
            target_y: 2.,
            ..Camera::default()
        };
        let [a, b] = compare(&mut r, &scenes, &stream_target, cam, None);
        assert!(b.last_static.shadow < a.last_static.shadow);
        if tilt == 72. {
            assert!(b.last_static.camera < a.last_static.camera);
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
