//! Compare the actual page draws, not two estimates from the recipe.
mod coverage;
mod distant;
mod streamed;
mod vertices;
use super::*;

fn load(name: &str) -> World {
    let source = std::fs::read_to_string(format!("scenes/{name}.jsonl")).unwrap();
    let mut session = crate::Session::default();
    for line in source.lines() {
        session
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    session.world
}

#[test]
#[ignore = "small map page composition; requires a wgpu adapter"]
fn tree_edits_leave_the_village_background_intact() {
    let mut r = Renderer::new().unwrap();
    let mut world = load("village");
    let mut g = r.upload(&world, None).unwrap();
    let cam = camera([0., 0.], 52., -12., 46.);
    let target = r.target(cam.size);
    let frame = |r: &mut Renderer, g: &Geometry| {
        let s = r.draw(g, cam, &target, Some("mill"), &Poses::default());
        (s.draw_calls, r.readback(&target.output).unwrap())
    };
    let original = frame(&mut r, &g);
    // One background, one extra slice at the hidden roof and two
    // species. Nothing from the background belongs to a tree edit.
    assert_eq!(original.0, 7);
    for id in ["tree6", "mill", "outpost", "remove"] {
        match id {
            "remove" => {
                world.sites.remove("outpost");
            }
            "outpost" => world
                .place(
                    id.into(),
                    crate::Site::new([90., 18.], [5., 5.], Some(crate::Side::North)),
                )
                .unwrap(),
            _ => {
                let mut site = world.sites[id].plan.clone();
                if id == "mill" {
                    site.door_angle = Some(0.);
                } else {
                    site.asset_seed = Some(123);
                }
                world.place(id.into(), site).unwrap();
            }
        }
        let next = r.upload(&world, Some(&g)).unwrap();
        let delta = next.upload;
        if id == "tree6" {
            assert_eq!(delta.site_pages, 1);
            assert_eq!((delta.terrain_bytes, delta.ribbon_bytes), (0, 0));
            assert!(!delta.rerouted);
        } else if id == "mill" {
            assert!(!delta.rerouted && delta.terrain_bytes > 0 && delta.ribbon_bytes > 0);
        }
        let fresh = r.upload(&world, None).unwrap();
        assert!(frame(&mut r, &next) == frame(&mut r, &fresh), "{id}");
        g = next;
    }
}

fn camera(target: [f32; 2], span: f32, yaw: f32, tilt: f32) -> Camera {
    Camera {
        target,
        span,
        yaw,
        tilt: Some(tilt),
        ..Camera::default()
    }
    .resolve()
    .unwrap()
}

// Retain the old 28 px fir cutoff in regression views, not in the renderer.
const FORMER_SKIRT_PIXELS: f32 = 28.;

fn single(prop: crate::Prop, x: f32, width: f32, high: bool, seed: u32, rise: f32) -> World {
    let mut world = World::default();
    let mut site = crate::Site::new([x.into(), (-x).into()], [width.into(); 2], None);
    site.prop = Some(prop);
    site.asset_seed = Some(seed);
    site.high_crown = high;
    world.place("tree".into(), site).unwrap();
    if rise != 0. {
        // Supply the slope allowance directly even beyond the largest
        // generated height field.
        let tree = world.sites.get_mut("tree").unwrap();
        tree.model = crate::geometry::Model::build("tree", &tree.plan, 0., rise).into();
    }
    world
}

fn close_up_oaks() -> impl Iterator<Item = (World, Camera)> {
    [
        (0., 6., 2.),
        (1500., 6., 4.),
        (9900., 4., 4.),
        (-9900., 4., 4.),
    ]
    .into_iter()
    .map(|(x, span, y)| {
        let oak = single(crate::Prop::Oak, x, 4., false, 0, 0.);
        let cam = Camera {
            target_y: y,
            ..camera([x, -x], span, 15., 30.)
        };
        (oak, cam)
    })
}

#[test]
#[ignore = "tree bytes, submitted faces and near detail; requires a wgpu adapter"]
fn shared_tree_budget() {
    let mut renderer = Renderer::new().unwrap();
    let mut world = load("forest");
    world.sites.retain(|_, s| s.high_crown);
    world.roads.clear();
    let mut shared = renderer.upload(&world, None).unwrap();
    let mut copies = renderer.upload_copies(&world).unwrap();
    let overhead = renderer
        .trees
        .iter()
        .map(|t| t.vertices.size() + t.indices.size())
        .sum::<u64>()
        + size_of_val(&*crate::geometry::nature::DIRECTIONS) as u64;
    assert_eq!(overhead, 12_820);
    assert_eq!(shared.upload.site_bytes, 240 * 208);
    assert!((shared.upload.site_bytes + overhead) * 15 < copies.upload.site_bytes);
    shared.disable_culling = true;
    copies.disable_culling = true;
    let full = 2 + 147 * 200 + 93 * 68;
    let limbs = 147 * 48;
    let crown_savings = 147 * 68 + 93 * 14;
    for (span, size, camera_saved, shadow_saved, limit) in [
        (24., [960, 600], 0, 0, 0.00001),
        (112., [960, 600], 0, 0, 0.00001),
        (167.99, [960, 600], 0, 0, 0.00001),
        (168., [960, 600], 0, 0, 0.00001),
        (320., [960, 600], 0, 0, 0.00001),
        (320., [160, 100], limbs, limbs, 0.002),
    ] {
        let cam = Camera {
            size,
            ..camera([0., -73.], span, 0., 50.)
        };
        let target = renderer.target(size);
        let savings = if span == 320. { crown_savings } else { 0 };
        let adaptive = span > 112.;
        let expanded = adaptive.then(|| {
            let mut reference = world.clone();
            for site in reference.sites.values_mut() {
                let diameter = site.size.x as f32 * size[0] as f32 / span;
                *site = distant::expanded(
                    site,
                    trees::Detail {
                        coarse: savings != 0,
                        hidden_limbs: camera_saved != 0,
                    },
                    diameter,
                );
            }
            let mut g = renderer.upload_copies(&reference).unwrap();
            g.disable_culling = true;
            g
        });
        let mut frame = |g: &Geometry| {
            let stats = renderer.draw(g, cam, &target, None, &Poses::default());
            // No culling: both passes must use the exact same pages,
            // template slices and instance overrides.
            assert_eq!(renderer.tree_draws[0], renderer.tree_draws[1]);
            (stats, renderer.readback(&target.output).unwrap())
        };
        let (reference, a) = frame(expanded.as_ref().unwrap_or(&copies));
        let (actual, b) = frame(&shared);
        assert_eq!(reference.last_static.camera, full - savings - camera_saved);
        assert_eq!(reference.last_static.shadow, full - savings - shadow_saved);
        assert_eq!(actual.last_static.uploaded, full);
        assert_eq!(actual.last_static.camera, full - savings - camera_saved);
        assert_eq!(actual.last_static.shadow, full - savings - shadow_saved);
        assert_eq!(actual.dynamic_upload_bytes, 144);
        assert_eq!(actual.bind_group_sets, 4);
        assert_eq!(actual.scene_index_bytes, 24);
        // Permit rounding in vertex deformation, not a missing species,
        // scrambled tints or lost silhouettes. Include cast shadows.
        let error = mean_change(&a, &b);
        eprintln!("{size:?} span {span}: {error}");
        assert!(error < limit, "{span}: {error}");
        if adaptive {
            // Keep the original independent full-precision budget too.
            let (original, a) = frame(&copies);
            assert_eq!(original.last_static.camera, full);
            assert_eq!(original.last_static.shadow, full);
            let old = [false, true].map(|fir| trees::Template::original(&renderer.device, fir));
            let live = std::mem::replace(&mut renderer.trees, old);
            let stats = renderer.draw(&shared, cam, &target, None, &Poses::default());
            assert_eq!(stats.last_static.camera, full - camera_saved);
            assert_eq!(stats.last_static.shadow, full - shadow_saved);
            assert!(mean_change(&a, &renderer.readback(&target.output).unwrap()) < limit);
            renderer.trees = live;
        }
    }
    // At low tilt the underside and exposed limbs show. Large coordinates
    // amplify fused shoulder and timber arithmetic into visible edges.
    let target = renderer.target([960, 600]);
    for (oak, cam) in close_up_oaks() {
        let x = cam.target[0];
        let (a, b) = (
            renderer.upload_copies(&oak).unwrap(),
            renderer.upload(&oak, None).unwrap(),
        );
        let mut frame = |g: Geometry| {
            renderer.draw(&g, cam, &target, None, &Poses::default());
            renderer.readback(&target.output).unwrap()
        };
        let error = mean_change(&frame(a), &frame(b));
        eprintln!("oak {x}: {error}");
        // Budget one full-contrast 4× MSAA sample across the entire
        // frame (3 × ceil(255/4) channel levels, down from 345). Mesa
        // needs 36 at 1,500 m. Keep the tighter measured Metal guard
        // (20 at -9,900 m). Vertex positions above the blend stay exact.
        let levels = if renderer.backend == "Metal" {
            24.
        } else {
            3. * 64.
        };
        assert!(error <= levels / (960. * 600. * 3.), "oak at {x}: {error}");
    }

    // Same staging as a region worker: no page-local copies, including
    // ordinary (low crown) trees. Exclude rocks to isolate their cost.
    let mut hills = load("highlands");
    hills.sites.retain(|_, s| s.model.form.is_some());
    assert_eq!(hills.sites.len(), 164);
    let meshes = RegionMeshes::prepare(&hills.relief.as_ref().unwrap().grid, &hills.sites);
    let (_, bytes) = renderer.region_pages(meshes).unwrap();
    assert_eq!(bytes.site_bytes, 164 * 208);
    assert_eq!(bytes.site_pages, 2);
}

#[test]
#[ignore = "large visible limbs at regional spans; requires a wgpu adapter"]
fn large_oaks_retain_their_limbs_at_low_tilt() {
    let mut r = Renderer::new().unwrap();
    let size = [1440, 900];
    let target = r.target(size);
    for (width, span) in [(6., 140.), (6., 200.), (18., 168.)] {
        let world = single(crate::Prop::Oak, 0., width, false, 17, 0.);
        let cam = Camera {
            size,
            target_y: width * 0.75,
            ..camera([0.; 2], span, 0., 30.)
        };
        let shared = r.upload(&world, None).unwrap();
        let copies = r.upload_copies(&world).unwrap();
        let mut frame = |g| {
            let stats = r.draw(g, cam, &target, None, &Poses::default());
            assert_eq!(stats.last_static.camera, 202);
            assert_eq!(stats.last_static.shadow, 202);
            r.readback(&target.output).unwrap()
        };
        let error = mean_change(&frame(&copies), &frame(&shared));
        assert!(error < 0.00005, "{width} m oak at span {span}: {error}");
    }
}

fn mean_change(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let sum: u64 = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .flat_map(|(p, q)| (0..3).map(move |i| u64::from(p[i].abs_diff(q[i]))))
        .sum();
    sum as f64 / (a.len() / 4 * 3) as f64
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "release paired render timings, no PNG readbacks"]
fn benchmark_tree_reuse() {
    use std::time::Instant;
    let mut r = Renderer::new().unwrap();
    // Count the distinct template vertex addresses submitted per instance,
    // not hardware cache misses or three invocations per triangle.
    let topologies = [false, true].map(trees::Topology::new);
    let submitted = |r: &Renderer| {
        r.tree_draws.each_ref().map(|draws| {
            draws
                .iter()
                .map(|draw| {
                    let t = &topologies[usize::from(draw.fir)];
                    let range = draw.indices.start as usize..draw.indices.end as usize;
                    let ids = t.indices[range]
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>();
                    ids.len() * draw.instances.len()
                })
                .sum::<usize>()
        })
    };
    let target = r.target([960, 600]);
    let poses = Poses::default();
    for (name, stops) in [
        (
            "forest",
            [
                camera([0., -73.], 24., 0., 40.),
                camera([0., -41.], 174., 0., 63.),
                camera([0., -41.], 320., 0., 63.),
            ],
        ),
        (
            "highlands",
            [
                camera([25., -10.], 26., 0., 46.),
                camera([0., 0.], 106., 0., 46.),
                camera([0., 0.], 212., 0., 65.),
            ],
        ),
        (
            "town",
            [
                Camera {
                    target_y: 2.,
                    ..camera([25., -23.], 25., -19., 31.)
                },
                camera([17., -17.], 84., -21., 49.),
                camera([0., 0.], 186., -12., 57.),
            ],
        ),
    ] {
        let world = load(name);
        let scenes = [
            r.upload_copies(&world).unwrap(),
            r.upload(&world, None).unwrap(),
        ];
        // Measured page maxima, not the recipe's permitted range. Bracket
        // each projected switch using the same scale as both render passes.
        for page in scenes[1].pages() {
            if let buffers::Kind::Trees { fir, max_radius } = page.kind {
                let width = if fir {
                    2. * max_radius
                } else {
                    max_radius / crate::geometry::nature::BEAM_RADIUS
                };
                let spans = [960., 1440., 1832.].map(|pixels| {
                    let span = width * pixels / 16.;
                    for d in [-0.01, 0.01] {
                        let scale = trees::limb_scale((span + d) / pixels);
                        assert_eq!(
                            trees::Detail::for_page(fir, max_radius, scale).coarse,
                            d > 0.
                        );
                    }
                    span
                });
                eprintln!("{name} fir={fir} n={} switch {spans:?}", page.count);
            }
        }
        for cam in stops {
            // Hold batching and visibility fixed. Count what the shared
            // pages would submit with both full index lists, outside timing.
            let coarse = r.trees.each_ref().map(|tree| tree.coarse);
            for tree in &mut r.trees {
                tree.coarse = 0;
            }
            let full = r.draw(&scenes[1], cam, &target, None, &poses).last_static;
            let before = submitted(&r);
            for (tree, n) in r.trees.iter_mut().zip(coarse) {
                tree.coarse = n;
            }
            r.draw(&scenes[1], cam, &target, None, &poses);
            let after = submitted(&r);
            eprintln!(
                "{name} {} tree vertices (camera, shadow) {before:?} -> {after:?}",
                cam.span
            );
            let mut times = [Vec::new(), Vec::new()];
            let mut stats = [DrawStats::default(); 2];
            for step in 0..150 {
                for i in [step % 2, 1 - step % 2] {
                    let start = Instant::now();
                    let frame = r.draw(&scenes[i], cam, &target, None, &poses);
                    r.device
                        .poll(gpu::PollType::Wait {
                            submission_index: None,
                            timeout: Some(WAIT),
                        })
                        .unwrap();
                    if step >= 30 {
                        times[i].push(start.elapsed());
                    }
                    stats[i] = frame;
                }
            }
            eprintln!(
                "{name} {} uncut camera={} shadow={}",
                cam.span, full.camera, full.shadow
            );
            for (i, times) in times.iter_mut().enumerate() {
                times.sort_unstable();
                let s = stats[i];
                eprintln!(
                    "{} {name} {} {} V={} I={} camera={} shadow={} draws={} sets={} dynamic={} p50={:.3} p95={:.3}",
                    r.backend,
                    cam.span,
                    ["copies", "shared"][i],
                    s.scene_vertex_bytes,
                    s.scene_index_bytes,
                    s.last_static.camera,
                    s.last_static.shadow,
                    s.draw_calls,
                    s.bind_group_sets,
                    s.dynamic_upload_bytes,
                    times[59].as_secs_f64() * 1000.,
                    times[113].as_secs_f64() * 1000.
                );
            }
        }
    }
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "write slow zoom and pan PNG pairs for visual review"]
fn tree_transition_frames() {
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| std::path::PathBuf::from("target"), Into::into)
        .join("evidence/tree-reuse");
    let mut r = Renderer::new().unwrap();
    // Keep the original full-precision comparison and measure the
    // shipping path against the same adjacent-frame budget separately.
    let mut original = [false, true].map(|fir| trees::Template::original(&r.device, fir));
    let mut world = load("forest");
    // Preserve the original three replays. Add a 1 m oak on its own
    // ordinary page to cross both endpoints below the 512 m span limit
    // even at 1440 px. The forest's larger oaks stay visible for longer.
    let mut stops = vec![
        (
            "zoom-112".to_owned(),
            camera([0., -41.], 112., 0., 63.),
            false,
        ),
        (
            "zoom-168".to_owned(),
            camera([0., -41.], 168., 0., 63.),
            false,
        ),
        (
            "pan-168".to_owned(),
            camera([0., -41.], 168., 0., 63.),
            true,
        ),
    ];
    // The widest generated crowns are 4.25 m. Exercise their whole
    // transition, including the last page switching to short indices.
    for size in [[960, 600], [1440, 900]] {
        for (detail, diameter) in [
            ("open", 20.),
            ("morph", 18.),
            ("merged", 16.125),
            ("switch", 16.),
        ] {
            let span = size[0] as f32 * 4.25 / diameter;
            let cam = Camera {
                size,
                ..camera([0., -41.], span, 0., 63.)
            };
            stops.push((format!("{}-zoom-{detail}", size[0]), cam, false));
        }
    }
    for small_oak in [false, true] {
        if small_oak {
            let mut oak = crate::Site::new([42., -76.], [1.; 2], None);
            oak.prop = Some(crate::Prop::Oak);
            world.place("sapling".into(), oak).unwrap();
            let radius = |id: &str| world.sites[id].model.form.as_ref().unwrap().detail_radius();
            let limb = radius("sapling") * trees::limb_scale(1.);
            let skirt = world
                .sites
                .iter()
                .filter(|(_, s)| s.prop == Some(crate::Prop::Fir))
                .map(|(id, _)| 2. * radius(id))
                .fold(0., f32::max);
            for size in [[960, 600], [1440, 900]] {
                for (detail, scale) in [
                    ("start", limb / trees::FULL_PIXELS),
                    ("end", limb / trees::HIDDEN_PIXELS),
                    ("skirt", skirt / FORMER_SKIRT_PIXELS),
                ] {
                    let cam = Camera {
                        size,
                        target_y: 0.75,
                        ..camera([42., -76.], size[0] as f32 * scale, 0., 30.)
                    };
                    // The surrounding stand must not hide our test subject.
                    let centre = glam::Vec2::from(size.map(|v| v as f32 / 2.));
                    assert_eq!(pick(&world, cam, centre, None, 1.).unwrap().0, "sapling");
                    for motion in ["zoom", "pan"] {
                        stops.push((
                            format!("{}-{motion}-{detail}", size[0]),
                            cam,
                            motion == "pan",
                        ));
                    }
                }
            }
        }
        let scenes = [
            r.upload_copies(&world).unwrap(),
            r.upload(&world, None).unwrap(),
        ];
        for (name, stop, pan) in stops.drain(..) {
            let dir = root.join(&name);
            std::fs::create_dir_all(&dir).unwrap();
            let target = r.target(stop.size);
            let mut previous = [Vec::new(), Vec::new(), Vec::new()];
            let mut largest = [0f64; 3];
            let mut error = 0f64;
            for i in 0..17 {
                let step = i as f32 - 8.;
                let mut cam = stop;
                if pan {
                    cam.target[0] += step * 0.0625;
                } else {
                    cam.span += step * 0.125;
                }
                for (k, g) in [&scenes[0], &scenes[1], &scenes[1]].into_iter().enumerate() {
                    if k == 1 {
                        std::mem::swap(&mut r.trees, &mut original);
                    }
                    r.draw(g, cam, &target, None, &Poses::default());
                    if k == 1 {
                        std::mem::swap(&mut r.trees, &mut original);
                    }
                    let pixels = r.readback(&target.output).unwrap();
                    if i > 0 {
                        largest[k] = largest[k].max(mean_change(&previous[k], &pixels));
                    }
                    let path =
                        dir.join(format!("{}-{i:02}.png", ["full", "shared", "adaptive"][k]));
                    std::fs::write(path, Renderer::encode_png(cam.size, &pixels).unwrap()).unwrap();
                    previous[k] = pixels;
                }
                error = error.max(mean_change(&previous[0], &previous[1]));
            }
            eprintln!(
                "{name} {:.4} peak mean RGB step {largest:?} (full, shared, adaptive), worst full precision difference {error:.7}",
                stop.span
            );
            assert!(largest[1] <= largest[0] * 1.05);
            assert!(largest[2] <= largest[0] * 1.05);
            assert!(error < 0.0005);
        }
    }
}
