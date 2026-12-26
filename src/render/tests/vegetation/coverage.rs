//! Coverage uses the real MSAA colour and sun passes, not a second
//! projection of the CPU mesh. Remove the ground draw so a black pixel
//! unambiguously means that no tree sample survived.
use super::*;
use crate::{Prop, render::pick};
use glam::Vec2;
use rayon::prelude::*;
use std::sync::Arc;

fn silhouette(base: &Geometry) -> TestScene<'_> {
    TestScene::filtered(base, |p| matches!(p.kind, buffers::Kind::Trees { .. }))
}

#[test]
#[ignore = "same pixels across tree page boundaries; requires a wgpu adapter"]
fn tree_pixels_do_not_depend_on_page_neighbours() {
    let mut r = Renderer::new().unwrap();
    let size = [128, 128];
    let target = r.target(size);
    for (prop, width) in [(Prop::Fir, 2.25), (Prop::Oak, 1.)] {
        let mut world = single(prop, 0., width, false, 17, 0.);
        let alone_geo = r.upload(&world, None).unwrap();
        let mut alone = silhouette(&alone_geo);
        let mut large = crate::Site::new([96., 0.], [4.25; 2], None);
        large.prop = Some(prop);
        world.place("large".into(), large).unwrap();
        let grouped_geo = r.upload(&world, None).unwrap();
        let grouped = silhouette(&grouped_geo);
        // Hold the matrices fixed. The neighbour shares the page, but
        // its separate culling chunk is well outside the frame.
        alone.heights = grouped.height_bounds();
        assert_eq!(grouped.pages().map(|p| p.count).collect::<Vec<_>>(), [2]);
        let radius = world.sites["tree"]
            .model
            .form
            .as_ref()
            .unwrap()
            .detail_radius();
        let cutoff = if prop == Prop::Fir {
            2. * radius / FORMER_SKIRT_PIXELS
        } else {
            radius * trees::limb_scale(1.) / trees::HIDDEN_PIXELS
        };
        for (crown, factor) in [false, true]
            .into_iter()
            .flat_map(|c| [0.8, 0.99, 1.01, 1.2].map(|f| (c, f)))
        {
            let cutoff = if crown {
                width / trees::COARSE_PIXELS
            } else {
                cutoff
            };
            let cam = Camera {
                size,
                target_y: width,
                ..camera([0.; 2], cutoff * size[0] as f32 * factor, 15., 30.)
            };
            let mut draw = |g| {
                let stats = r.draw(g, cam, &target, None, &Frame::default());
                (
                    stats.last_static.camera,
                    r.readback(&target.output).unwrap(),
                )
            };
            let (n, a) = draw(&alone);
            let (m, b) = draw(&grouped);
            let (full, coarse) = if prop == Prop::Fir {
                (68, 54)
            } else {
                (200, 132)
            };
            let (small, big) = if crown {
                (if factor > 1. { coarse } else { full }, full)
            } else if prop == Prop::Oak {
                // Both crowns are small here. Only the isolated tree can
                // skip the four collapsed limbs when crossing 0.3 pixels.
                (
                    if factor > 1. { coarse - 48 } else { coarse },
                    if 4.25 / (cutoff * factor) <= trees::COARSE_PIXELS {
                        coarse
                    } else {
                        full
                    },
                )
            } else {
                (full, full)
            };
            assert_eq!((n, m), (small, big), "{prop:?} {cam:?}");
            assert!(a.as_chunks::<4>().0.iter().any(|p| p[..3] != [0; 3]));
            assert!(a == b, "{prop:?} {cam:?}");
        }
    }
}

fn render_drawn(
    r: &mut Renderer,
    target: &Target,
    g: &TestScene<'_>,
    cam: Camera,
) -> (Vec<bool>, [u32; 2]) {
    let stats = r.draw(g, cam, target, None, &Frame::default());
    let rgba = r.readback(&target.output).unwrap();
    let drawn = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[..3] != [0; 3])
        .collect();
    (drawn, [stats.last_static.camera, stats.last_static.shadow])
}

fn verify_drawn(
    world: &World,
    cam: Camera,
    samples: &[[i8; 2]],
    drawn: &[bool],
    parallel_pixels: bool,
) {
    let [w, h] = cam.size.map(|v| v as usize);
    let bounds = world.height_bounds();
    let at = |x: usize, y: usize| Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
    let hit = |p: Vec2| pick(world, cam.ray(p.as_dvec2(), bounds), None).is_some();
    let picked: Vec<_> = if parallel_pixels {
        (0..w * h)
            .into_par_iter()
            .map(|i| hit(at(i % w, i / w)))
            .collect()
    } else {
        (0..w * h).map(|i| hit(at(i % w, i / w))).collect()
    };
    let site = &world.sites["tree"].plan;
    assert!(
        picked.contains(&true) && drawn.contains(&true),
        "{site:?} {cam:?}"
    );
    // A pick at a pixel centre must have a drawn sample in this pixel
    // or an immediate neighbour. Check the reverse too. A thin tip can
    // hit an MSAA subsample but miss every centre: query the samples the
    // device runs inside its pixel.
    for i in 0..w * h {
        if drawn[i] == picked[i] {
            continue;
        }
        let (x, y) = (i % w, i / w);
        let other: &[bool] = if drawn[i] { &picked } else { drawn };
        if (y.saturating_sub(1)..=(y + 1).min(h - 1))
            .any(|v| (x.saturating_sub(1)..=(x + 1).min(w - 1)).any(|u| other[v * w + u]))
        {
            continue;
        }
        if drawn[i]
            && samples
                .iter()
                .any(|&[u, v]| hit(at(x, y) + Vec2::new(f32::from(u), f32::from(v)) / 16.))
        {
            continue;
        }
        panic!(
            "({x},{y}) drawn={} picked={} {site:?} {cam:?}",
            drawn[i], picked[i]
        );
    }
}

fn check(
    r: &mut Renderer,
    target: &Target,
    world: &World,
    g: &TestScene<'_>,
    cam: Camera,
) -> [u32; 2] {
    let (drawn, counts) = render_drawn(r, target, g, cam);
    let samples = crate::render::multisample::positions(r.msaa.samples);
    verify_drawn(world, cam, samples, &drawn, true);
    counts
}

#[test]
#[ignore = "coarse tree picks on raised surfaces; requires a wgpu adapter"]
fn coarse_trees_on_decks_and_terraces_match_picks() {
    use crate::Part;
    let mut r = Renderer::new().unwrap();
    let target = r.target(Camera::default().size);
    let terrace = World {
        terrace: Some(crate::Terrace {
            edge_z: -3.,
            stair_x: 2.,
            steps: 16,
        }),
        ..World::default()
    };
    for (ground, at, height, part) in [
        (load("spans"), [-15.75, 0.], 4., Part::Span),
        (terrace, [-8., -9.], 2.88, Part::Terrace),
    ] {
        let bare = r.upload(&ground, None).unwrap();
        for (prop, full, coarse) in [(Prop::Oak, 200, 132), (Prop::Fir, 68, 54)] {
            let mut world = ground.clone();
            let mut tree = crate::Site::new(at, [2.25; 2], None);
            tree.prop = Some(prop);
            tree.asset_seed = Some(3);
            assert_eq!(world.surface(tree.center), (height, Some(part)));
            world.place("tree".into(), tree).unwrap();
            assert_eq!(world.sites["tree"].model.bounds[0].y as f32, height as f32);

            let geo = r.upload(&world, None).unwrap();
            let g = silhouette(&geo);
            // At 960 px these crowns span 18 px mid-blend and 12 px
            // on the short list. Check the actual raised ground too.
            for (span, triangles) in [(120., full), (180., coarse)] {
                let cam = Camera {
                    target_y: height as f32 + 2.,
                    ..camera(at.map(|v| v as f32), span, 15., 30.)
                };
                assert_eq!(
                    check(&mut r, &target, &world, &g, cam),
                    [triangles; 2],
                    "{part:?} {prop:?} at {span}"
                );
                let ray = cam.ray(glam::DVec2::new(480.5, 300.5), world.height_bounds());
                assert_eq!(
                    pick(&world, ray, None),
                    Some(("tree".into(), Part::Foliage))
                );
                let mut pixel = |geometry: &Geometry| {
                    r.draw(geometry, cam, &target, None, &Frame::default());
                    r.readback(&target.output).unwrap().as_chunks::<4>().0[300 * 960 + 480]
                };
                assert_ne!(pixel(&geo), pixel(&bare), "{part:?} {prop:?} at {span}");
            }
        }
    }
}

#[test]
#[ignore = "shipped tree passes against pixel picks; requires a wgpu adapter"]
fn drawn_tree_coverage_matches_pick() {
    let mut r = Renderer::new().unwrap();
    let tall = r.target([80, 128]);
    let square = r.target([64, 64]);
    let samples = crate::render::multisample::positions(r.msaa.samples);
    let mut cases: Vec<(Arc<World>, Camera, Vec<bool>)> = Vec::with_capacity(900);
    for (x, width, seed, rise) in [
        (0., 4., 17, 0.),
        (1500., 3.25, 4, 1.25),
        (-1500., 6., 0, 0.),
        (9900., 1.75, 43, 0.75),
        (-9900., 18., u32::MAX, 0.),
    ] {
        for prop in [Prop::Oak, Prop::Fir] {
            for high in [false, true] {
                let world = Arc::new(single(
                    prop,
                    x,
                    width,
                    high,
                    seed,
                    if high { rise } else { 0. },
                ));
                let geo = r.upload(&world, None).unwrap();
                let g = silhouette(&geo);
                let y = (world.sites["tree"].model.bounds[1].y as f32 * 0.5).min(16.);
                for (yaw, tilt) in [(15., 30.), (124., 50.), (272., 80.)] {
                    let cam = Camera {
                        size: [80, 128],
                        target_y: y,
                        ..camera([x, -x], (1.35 * width).max(4.), yaw, tilt)
                    };
                    let (drawn, _) = render_drawn(&mut r, &tall, &g, cam);
                    cases.push((Arc::clone(&world), cam, drawn));
                }
            }
        }
    }
    // Sweep through both oak endpoints and the former fir cap cutoff.
    for (x, width, high) in [
        (0., 4., true),
        (1500., 3.25, false),
        (-1500., 4., true),
        (9900., 3.75, false),
        (-9900., 6., true),
    ] {
        for prop in [Prop::Oak, Prop::Fir] {
            let world = Arc::new(single(prop, x, width, high, 17, 0.5));
            let geo = r.upload(&world, None).unwrap();
            let g = silhouette(&geo);
            let radius = world.sites["tree"]
                .model
                .form
                .as_ref()
                .unwrap()
                .detail_radius();
            let pixels: &[f32] = if prop == Prop::Oak {
                &[
                    1.1,
                    trees::FULL_PIXELS,
                    0.9,
                    0.7,
                    0.5,
                    0.31,
                    trees::HIDDEN_PIXELS,
                    0.29,
                ]
            } else {
                &[29., FORMER_SKIRT_PIXELS, 27.]
            };
            // Include the interval where paired spokes approach each
            // other, and both sides of the actual index switch.
            for px in pixels.iter().copied().chain(
                [
                    17., 15., 13.125, 13.01, 12.99, 10., 20., 19.5, 19., 18., 17.75, 17.5, 17.25,
                    16.75, 16.5, 16.25, 16.125, 16.01, 15.99, 15.625, 15.5, 15.49,
                ]
                .map(|p| {
                    if prop == Prop::Oak {
                        p * radius * trees::limb_scale(1.) / width
                    } else {
                        p
                    }
                }),
            ) {
                let diameter = if prop == Prop::Oak {
                    radius * trees::limb_scale(1.)
                } else {
                    2. * radius
                };
                for (yaw, tilt) in [(0., 30.), (40., 50.), (75., 80.)] {
                    let cam = Camera {
                        size: [64, 64],
                        target_y: 3.,
                        ..camera([x, -x], diameter * 64. / px, yaw, tilt)
                    };
                    let (drawn, _) = render_drawn(&mut r, &square, &g, cam);
                    cases.push((Arc::clone(&world), cam, drawn));
                }
            }
        }
    }
    cases
        .par_iter()
        .for_each(|(world, cam, drawn)| verify_drawn(world, *cam, samples, drawn, false));
}
