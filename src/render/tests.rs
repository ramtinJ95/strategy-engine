use super::*;
use crate::{Landscape, Recipe};

#[test]
#[ignore = "read atlas coordinates from real wall and roof fragments; requires a wgpu adapter"]
fn painted_metres_stay_put_during_orbit() {
    use glam::Vec3;
    let mut renderer = Renderer::new().unwrap();
    // Same scene vertices, interpolation and mapping. Replace lighting with
    // the integer texel address and finish code, decoded for the sRGB target.
    let (source, _) = include_str!("settlement.wgsl")
        .split_once("@fragment")
        .unwrap();
    let probe = r#"
        @fragment fn shade(s: Surface) -> @location(0) vec4f {
            let n = normalize(cross(dpdy(s.relative), dpdx(s.relative)));
            let code = round(s.paint.a * 255.);
            let m = mapping(s.world - s.anchor, n, u32(code));
            let rgb = vec3f(floor(fract(m.texels / 64.) * 64.), code) * (4. / 255.);
            return vec4f(select(pow((rgb + 0.055) / 1.055, vec3f(2.4)),
                rgb / 12.92, rgb <= vec3f(0.04045)), 1.);
        }
    "#;
    let shader = renderer
        .device
        .create_shader_module(gpu::ShaderModuleDescriptor {
            label: Some("atlas address probe"),
            source: gpu::ShaderSource::Wgsl(format!("{source}{probe}").into()),
        });
    let pipeline = pipeline(&renderer.device, &shader, false, false);
    let group = renderer
        .device
        .create_bind_group(&gpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[gpu::BindGroupEntry {
                binding: 0,
                resource: renderer.uniform.as_entire_binding(),
            }],
        });
    renderer.color.scene = Batch { pipeline, group };
    let mut world = crate::World::default();
    // Include a kilometre of translation to amplify any orientation noise.
    let offset = Vec3::new(1024., 0., -1024.);
    let mut hut = crate::Site::new([1024., -1024.], [6., 6.], Some(crate::Side::North));
    // Including overhang and lip, pitch is 2.4375 / 3.25 = 3/4.
    hut.roof_rise = Some(2.2875);
    world.place("hut".into(), hut).unwrap();
    let geometry = renderer.upload(&world, None).unwrap();
    let size = [129; 2];
    let target = renderer.target(size);
    for (code, start, uphill) in [
        (0, Vec3::new(-0.46875, 0.78125, 3.), Vec3::Y),
        (3, Vec3::new(1.90625, 4.1625, 1.5), Vec3::new(0., 0.6, -0.8)),
    ] {
        let mut previous = None;
        for yaw in [-34., 0., 26., 43.] {
            let points = [start, start + Vec3::X, start + uphill].map(|p| {
                let p = p + offset;
                let camera = Camera {
                    size,
                    yaw,
                    span: 4.,
                    tilt: Some(33.),
                    target: [p.x, p.z],
                    target_y: p.y,
                }
                .resolve()
                .unwrap();
                renderer.draw(&geometry, camera, &target, None, &Poses::default());
                let rgba = renderer.readback(&target.output).unwrap();
                let pixel = &rgba[4 * (64 * 129 + 64)..];
                // Allow a one-byte sRGB conversion difference across drivers.
                let [x, y, actual] = [0, 1, 2].map(|i| (pixel[i] + 2) / 4);
                assert_eq!(actual, code, "{camera:?}");
                [x, y]
            });
            let delta =
                |[x, y]: [u8; 2]| [(x + 64 - points[0][0]) % 64, (y + 64 - points[0][1]) % 64];
            assert_eq!(
                delta(points[1]),
                [16, 0],
                "across {code} at {yaw}: {points:?}"
            );
            assert_eq!(delta(points[2]), [0, 16], "up {code} at {yaw}: {points:?}");
            if let Some(old) = previous {
                assert_eq!(points, old, "finish {code} at {yaw}");
            }
            previous = Some(points);
        }
    }
}

fn scene(landscape: Landscape, side: u16) -> crate::World {
    Recipe {
        seed: 73,
        landscape,
        side,
        homes: 4,
        trees: 240,
        rocks: 64,
        ..Recipe::default()
    }
    .build()
    .unwrap()
}

#[test]
#[ignore = "close camera clipping regression; requires a wgpu adapter"]
fn high_focus_keeps_the_picked_door_visible() {
    let mut renderer = Renderer::new().unwrap();
    let size = [128, 128];
    let target = renderer.target(size);
    let camera = Camera {
        target: [0., 27.712812],
        target_y: 16.,
        yaw: 0.,
        tilt: Some(30.),
        span: 4.,
        size,
    }
    .resolve()
    .unwrap();
    let mut world = crate::World::default();
    let mut hut = crate::Site::new([0., 0.], [5., 5.], Some(crate::Side::South));
    hut.door_angle = Some(0.);
    let pixel = glam::Vec2::splat(64.);
    let mut render = |w: &crate::World| {
        let mesh = renderer.upload(w, None).unwrap();
        renderer.draw(&mesh, camera, &target, None, &Poses::default());
        let image = renderer.readback(&target.output).unwrap();
        assert!(image.as_chunks::<4>().0.iter().all(|p| p[..3] != [0, 0, 0]));
        image[4 * (64 * 128 + 64)..][..3].to_vec()
    };
    let grass = render(&world);
    world.place("hut".into(), hut).unwrap();
    let (_, depth, _) = camera.terrain(&world, pixel);
    assert!(depth < 1.);
    assert_eq!(
        Mesh::pick(&world, camera, pixel, None, depth),
        Some(("hut".into(), Part::Door))
    );
    assert_ne!(render(&world), grass);
}

#[test]
#[ignore = "offscreen colour and shadow comparison; requires a wgpu adapter"]
fn visibility_matches_the_full_mesh_during_orbit_and_cutaway() {
    let mut renderer = Renderer::new().unwrap();
    let size = [480, 320];
    let target = renderer.target(size);
    let poses = Poses::default();
    for (landscape, side) in [
        (Landscape::Town, 96),
        (Landscape::Highlands, 96),
        (Landscape::Highlands, 384),
    ] {
        let world = scene(landscape, side);
        let mut geometry = renderer.upload(&world, None).unwrap();
        let town = landscape == Landscape::Town;
        let mut reduced = false;
        for (i, (yaw, span, tilt)) in [
            (0., 14., 60.),
            (22., 44., 30.),
            (91., 26., 80.),
            (130., 17., 46.),
            (315., 212., 70.),
        ]
        .into_iter()
        .enumerate()
        {
            let cutaway = (i == 3).then_some(if town { "mill" } else { "plot1" });
            let center = if let Some(id) = cutaway {
                world.sites[id].center.as_vec2().to_array()
            } else if town {
                [-20., -17.]
            } else if side == 384 {
                [148., -124.]
            } else {
                [24., -16.]
            };
            let camera = Camera {
                size,
                target: center,
                span,
                yaw,
                tilt: Some(tilt),
                ..Camera::default()
            }
            .resolve()
            .unwrap();
            let stats = renderer.draw(&geometry, camera, &target, cutaway, &poses);
            let clipped = renderer.readback(&target.output).unwrap();
            geometry.disable_culling = true;
            let reference = renderer.draw(&geometry, camera, &target, cutaway, &poses);
            assert!(
                clipped == renderer.readback(&target.output).unwrap(),
                "{camera:?}"
            );
            geometry.disable_culling = false;
            let last = stats.last_static;
            assert_eq!(u64::from(last.camera + last.shadow), stats.triangles);
            assert!(stats.triangles <= reference.triangles);
            assert_eq!(stats.scene_vertex_bytes, reference.scene_vertex_bytes);
            assert_eq!(stats.scene_index_bytes, 12 * u64::from(last.uploaded));
            let expanded = u64::from(last.uploaded) * 3 * size_of::<Vertex>() as u64;
            assert!(stats.scene_vertex_bytes + stats.scene_index_bytes < expanded * 3 / 5);
            reduced |= stats.triangles * 2 < reference.triangles;
        }
        assert!(reduced, "no effective clipping on {landscape:?}");
    }
}

#[test]
#[ignore = "offscreen shadow caster; requires a wgpu adapter"]
fn an_invisible_house_can_still_shadow_the_view() {
    let mut renderer = Renderer::new().unwrap();
    let camera = Camera {
        size: [256, 256],
        span: 6.,
        yaw: 0.,
        tilt: Some(70.),
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let target = renderer.target(camera.size);
    let mut world = crate::World::default();
    let mut render = |world: &crate::World| {
        let geometry = renderer.upload(world, None).unwrap();
        let stats = renderer.draw(&geometry, camera, &target, None, &Poses::default());
        (
            stats.last_static,
            renderer.readback(&target.output).unwrap(),
        )
    };
    let (_, sunlit) = render(&world);
    for (id, x) in [("near", -7.), ("far", -14.)] {
        let mut site = crate::Site::new([x, 3.], [5., 5.], Some(crate::Side::North));
        site.wall_height = Some(6.);
        world.place(id.into(), site).unwrap();
    }
    let (counts, shade) = render(&world);
    assert_eq!(counts.camera, 2, "only ground is visible");
    assert_eq!(counts.shadow, counts.uploaded);
    let darkened = sunlit
        .as_chunks::<4>()
        .0
        .iter()
        .zip(shade.as_chunks::<4>().0)
        .filter(|(a, b)| a[1] > b[1].saturating_add(20))
        .count();
    assert!(darkened > 500, "only {darkened} shadow pixels");
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "offscreen release rebuild costs; requires a wgpu adapter"]
fn benchmark_scene_upload() {
    use std::time::Instant;
    let renderer = Renderer::new().unwrap();
    for (landscape, side) in [(Landscape::Town, 96), (Landscape::Highlands, 384)] {
        let world = scene(landscape, side);
        let mut varied = world.clone();
        let mut tree = world.sites["tree1"].plan.clone();
        tree.asset_seed = Some(42);
        varied.place("tree1".into(), tree).unwrap();
        let previous = renderer.upload(&world, None).unwrap();
        for old in [None, Some(&previous)] {
            let mut times = Vec::new();
            for i in 0..55 {
                let start = Instant::now();
                let geometry = renderer.upload(&varied, old).unwrap();
                renderer
                    .device
                    .poll(gpu::PollType::Wait {
                        submission_index: None,
                        timeout: Some(WAIT),
                    })
                    .unwrap();
                if i >= 5 {
                    times.push(start.elapsed());
                }
                std::hint::black_box(geometry);
            }
            times.sort_unstable();
            let delta = renderer.upload(&varied, old).unwrap().upload;
            eprintln!(
                "{landscape:?} incremental={} {delta:?} p50 {:?} p95 {:?}",
                old.is_some(),
                times[24],
                times[47]
            );
        }
    }
}

#[test]
#[ignore = "incremental versus fresh scene; requires a wgpu adapter"]
fn edited_pages_match_fresh_pixels_after_moves_deletion_and_reset() {
    let mut renderer = Renderer::new().unwrap();
    let camera = Camera {
        size: [512, 320],
        span: 172.,
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let target = renderer.target(camera.size);
    let mut world = crate::World::default();
    let hut = |x| crate::Site::new([x, 0.], [6., 6.], Some(crate::Side::South));
    world.place("left".into(), hut(-42.)).unwrap();
    world.place("right".into(), hut(42.)).unwrap();
    world.place("other".into(), hut(50.)).unwrap();
    world.roads.insert(
        "main".into(),
        vec![glam::DVec2::new(-65., 8.), glam::DVec2::new(65., 8.)],
    );
    let initial = world.clone();
    let mut geometry = renderer.upload(&world, None).unwrap();
    let mut verify = |world: &crate::World, pages, rerouted| {
        let next = renderer.upload(world, Some(&geometry)).unwrap();
        assert_eq!(next.upload.site_pages, pages);
        assert_eq!(next.upload.rerouted, rerouted);
        assert_eq!(next.upload.terrain_bytes, 0);
        assert_eq!(
            next.upload.ribbon_bytes > 0,
            rerouted && !world.roads.is_empty()
        );
        let reference = renderer.upload(world, None).unwrap();
        for cutaway in [None, Some("right")] {
            let draw = |renderer: &mut Renderer, g: &Geometry| {
                let stats = renderer.draw(g, camera, &target, cutaway, &Poses::default());
                (
                    stats.triangles,
                    stats.draw_calls,
                    g.sizes(),
                    renderer.readback(&target.output).unwrap(),
                )
            };
            assert!(draw(&mut renderer, &next) == draw(&mut renderer, &reference));
        }
        geometry = next;
    };
    verify(&world, 0, false);
    let mut tall = hut(42.);
    tall.wall_height = Some(6.);
    world.place("right".into(), tall).unwrap();
    verify(&world, 1, false);
    world.place("other".into(), hut(-52.)).unwrap();
    verify(&world, 2, true);
    world.sites.remove("left");
    verify(&world, 1, true);
    world.sites.remove("other");
    verify(&world, 0, true);
    world.roads.clear();
    verify(&world, 0, true);
    verify(&initial, 2, true);
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "offscreen release render latency; requires a wgpu adapter"]
fn benchmark_visibility() {
    use std::time::Instant;
    let mut renderer = Renderer::new().unwrap();
    let target = renderer.target([960, 600]);
    let poses = Poses::default();
    for (landscape, side, center, spans) in [
        (Landscape::Town, 96, [-20., -17.], &[14., 44., 232.][..]),
        (Landscape::Highlands, 96, [25., -10.], &[26., 120.][..]),
        (Landscape::Highlands, 384, [148., -124.], &[36., 424.][..]),
    ] {
        let world = scene(landscape, side);
        let mut geometry = renderer.upload(&world, None).unwrap();
        for &span in spans {
            let mut times = [Vec::new(), Vec::new()];
            let mut triangles = [0, 0];
            let mut draws = [0, 0];
            for step in -30..120 {
                let camera = Camera {
                    target: if span < 100. { center } else { [0.; 2] },
                    span,
                    yaw: step as f32 * 3.,
                    ..Camera::default()
                }
                .resolve()
                .unwrap();
                // Both paths share the upload. Alternate order within pairs.
                for i in [step & 1, 1 - (step & 1)] {
                    let i = i as usize;
                    geometry.disable_culling = i == 0;
                    let start = Instant::now();
                    let stats = renderer.draw(&geometry, camera, &target, None, &poses);
                    renderer
                        .device
                        .poll(gpu::PollType::Wait {
                            submission_index: None,
                            timeout: Some(WAIT),
                        })
                        .unwrap();
                    if step >= 0 {
                        times[i].push(start.elapsed());
                        triangles[i] += stats.triangles;
                        draws[i] += stats.draw_calls;
                    }
                }
            }
            for (i, times) in times.iter_mut().enumerate() {
                times.sort_unstable();
                eprintln!(
                    "{} {landscape:?} side={side} span={span}m {} avg {} triangles, {:.1} draws, p50 {:?} p95 {:?}",
                    renderer.backend,
                    ["all", "culled"][i],
                    triangles[i] / 120,
                    draws[i] as f64 / 120.,
                    times[59],
                    times[113]
                );
            }
        }
    }
}

#[test]
fn forest_mesh_cost_per_tree() {
    let mut s = crate::Session::default();
    s.execute(serde_json::from_str(include_str!("../../scenes/forest.jsonl")).unwrap())
        .unwrap();
    for species in [crate::Prop::Oak, crate::Prop::Fir] {
        let mut trees: Vec<_> = s
            .world
            .sites
            .iter()
            .filter(|(_, s)| s.prop == Some(species))
            .map(|(id, s)| (id.as_str(), s))
            .collect();
        let count = trees.len();
        let mesh = Mesh::sites(&mut trees);
        let bytes =
            mesh.vertices.len() * size_of::<Vertex>() + mesh.indices.len() * size_of::<u32>();
        eprintln!(
            "{count} {species:?}: {bytes} static bytes, {} bytes/tree, {} triangles/tree",
            bytes / count,
            mesh.indices.len() / 3 / count
        );
    }
}

#[test]
#[ignore = "dense stand edit; requires a wgpu adapter"]
fn vary_one_tree_in_a_dense_stand() {
    let renderer = Renderer::new().unwrap();
    let mut s = crate::Session::default();
    s.execute(serde_json::from_str(include_str!("../../scenes/forest.jsonl")).unwrap())
        .unwrap();
    let original = s.world.clone();
    let first = renderer.upload(&original, None).unwrap();
    let id = "tree95";
    let seed = original.sites[id].asset_seed.unwrap().wrapping_add(1);
    s.execute(crate::Command::Vary {
        id: id.into(),
        seed,
    })
    .unwrap();
    let edited = renderer.upload(&s.world, Some(&first)).unwrap();
    let restored = renderer.upload(&original, Some(&edited)).unwrap();
    for upload in [edited.upload, restored.upload] {
        eprintln!("{upload:?}");
        assert_eq!(upload.site_pages, 1);
        assert!((1..=64 * 1024).contains(&upload.site_bytes));
        assert!(!upload.rerouted);
        assert_eq!((upload.terrain_bytes, upload.ribbon_bytes), (0, 0));
    }

    // Both cells contain multiple pages. Leave the first, fill a
    // vacancy in the second, remove the tree and then plant it again.
    let mut moved = original.clone();
    let mut tree = original.sites[id].plan.clone();
    tree.center = [0., -94.].into();
    moved.place(id.into(), tree.clone()).unwrap();
    let changed = renderer.upload(&moved, Some(&restored)).unwrap();
    moved.sites.remove(id);
    let removed = renderer.upload(&moved, Some(&changed)).unwrap();
    moved.place(id.into(), tree).unwrap();
    let added = renderer.upload(&moved, Some(&removed)).unwrap();
    for (upload, pages) in [(changed.upload, 2), (removed.upload, 1), (added.upload, 1)] {
        eprintln!("{upload:?}");
        assert_eq!(upload.site_pages, pages);
        assert!((1..=pages as u64 * 64 * 1024).contains(&upload.site_bytes));
    }

    // Fill two adjacent overflow pages entirely with full-size oaks.
    let mut grove = crate::World::default();
    for i in 0..24 {
        let mut oak = original.sites[id].plan.clone();
        oak.center = [f64::from(i % 6) * 2.5, f64::from(i / 6) * 2.5].into();
        oak.asset_seed = Some(i);
        grove.place(format!("oak{i}"), oak).unwrap();
    }
    let packed = renderer.upload(&grove, None).unwrap();
    assert_eq!(packed.upload.site_pages, 2);
    assert_eq!(packed.upload.site_bytes, 24 * 5_344);
}
