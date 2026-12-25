mod buildings;
mod daylight;
mod native;
mod night;
mod vegetation;
mod walkers;
mod water;
use super::*;
use super::{
    frame::SceneUniform,
    mesh::{BodyVertex, Vertex},
    passes::Content,
};
use crate::{Landscape, Recipe, World, environment::Light};
use std::sync::mpsc;
use wgpu::util::DeviceExt;

pub(super) fn load(name: &str) -> World {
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
fn stacked_rock_triangles_fit_at_exact_clearance() {
    // Hand fixture: shoulders end at x = +/-9; deck [3.4944000244140625,5].
    // Seed zero makes the 7 m rock 7 * 1.56 * .32 m high (f32).
    let top = 3.4944000244140625_f64;
    let plan = |clear| {
        serde_json::from_value(serde_json::json!({
        "spans":{"pass":{"center":[0,0],"size":[36,22],"height":5,"clear_height":clear,"opening_width":18}},
        "sites":{"low":{"center":[5,5],"size":[7,7],"prop":"boulder","level":"ground"},
                 "high":{"center":[5,5],"size":[7,7],"prop":"boulder","level":"pass"}}
    })).unwrap()
    };
    let mut s = crate::Session::default();
    s.execute(crate::Command::Map { plan: plan(top) }).unwrap();
    for (name, floor) in [("low", 0.), ("high", 5.)] {
        let mesh = Mesh::sites(&mut [(name, &s.world.sites[name])]);
        let mut heights = Vec::new();
        for &i in &mesh.indices {
            let [x, y, z] = mesh.vertices[i as usize].position;
            assert!((x - 5.).abs() <= 3.5 && (z - 5.).abs() <= 3.5);
            heights.push(y);
        }
        assert_eq!(heights.iter().copied().reduce(f32::min), Some(floor));
        assert_eq!(
            heights.into_iter().reduce(f32::max),
            Some(floor + top as f32)
        );
        let cover = s
            .world
            .shelter([5., f64::from(floor) + 0.1, 5.], [0.; 2])
            .unwrap()
            .unwrap();
        assert_eq!(cover.site, name);
        assert!((cover.position.y - f64::from(floor + top as f32)).abs() < 1e-8);
    }
    let err = s
        .execute(crate::Command::Map {
            plan: plan(top.next_down()),
        })
        .unwrap_err();
    assert!(
        err.contains("site low") && err.contains("underside"),
        "{err}"
    );
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn stacked_prop_culling_cutaway_and_level_edit() {
    let mut w = load("stacked-props");
    let mut r = Renderer::new().unwrap();
    let mut g = r.upload(&w, None).unwrap();
    w.sites.remove("high");
    let mut lower = r.upload(&w, Some(&g)).unwrap();
    lower.disable_culling = true;
    let mut site = w.sites["low"].plan.clone();
    site.level = Some("pass".into());
    w.place("low".into(), site).unwrap();
    let edited = r.upload(&w, Some(&lower)).unwrap();
    assert!(edited.upload.rerouted);
    let fresh = r.upload(&w, None).unwrap();
    let camera = Camera {
        size: [384, 240],
        span: 18.,
        tilt: Some(30.),
        yaw: 0.,
        target_y: 3.,
        ..Default::default()
    }
    .resolve()
    .unwrap();
    let target = r.target(camera.size);
    let mut draw = |g: &Geometry, cut| {
        let stats = r
            .draw(g, camera, &target, cut, &Frame::default())
            .last_static;
        (stats, r.readback(&target.output).unwrap())
    };
    for cut in [None, Some("pass")] {
        g.disable_culling = false;
        let (_, pixels) = draw(&g, cut);
        g.disable_culling = true;
        assert!(pixels == draw(&g, cut).1);
    }
    let (closed, _) = draw(&g, None);
    let (open, _) = draw(&g, Some("pass"));
    assert_eq!(closed.shadow, open.shadow);
    assert_eq!(open.camera, draw(&lower, Some("pass")).0.camera);
    assert!(draw(&edited, None).1 == draw(&fresh, None).1);
}

/// The most a count may come to that was `measured` once: a seventh more,
/// so the kits can grow by a part without every scene being counted again.
fn budget(measured: u32) -> u32 {
    measured + measured / 7
}

// Exercise the real material lookup, filtering, relief and lighting. Only the
// texel data changes; the sampler, bindings and both passes are unmodified.
fn paint_layer(renderer: &Renderer, layer: u32, pixel: impl Fn(u32, u32, u32) -> [u8; 4]) {
    let texture = renderer.paint.texture();
    for level in 0..texture.mip_level_count() {
        let side = texture.width() >> level;
        let data: Vec<_> = (0..side * side)
            .flat_map(|i| pixel(level, i % side, i / side))
            .collect();
        renderer.queue.write_texture(
            gpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: gpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: gpu::TextureAspect::All,
            },
            &data,
            gpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(side * 4),
                rows_per_image: None,
            },
            gpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
        );
    }
}

#[test]
#[ignore = "pan over a roof through the production shader; requires a wgpu adapter"]
fn brush_crosses_the_repeat_edge_continuously_at_every_scale() {
    let mut renderer = Renderer::new().unwrap();
    let mut world = crate::World::default();
    let mut hut = crate::Site::new([-2.5, 0.], [6., 6.], Some(crate::Side::North));
    hut.roof_rise = Some(2.2875);
    world.place("hut".into(), hut).unwrap();
    let geometry = renderer.upload(&world, None).unwrap();
    let tile = 2 * u32::from(finish_code("tile").unwrap());
    // At every mip the last column is dark, the first is bright and
    // green identifies the mip.
    paint_layer(&renderer, tile, |level, x, _| {
        let r = if x == 0 {
            180
        } else if x + 1 == 64 >> level {
            36
        } else {
            96
        };
        [r, (64 + level * 40) as u8, 128, 128]
    });
    paint_layer(&renderer, tile + 1, |_, _, _| [128, 128, 255, 255]);
    let size = [257, 65];
    let target = renderer.target(size);
    let sample = |renderer: &mut Renderer, span, offset| {
        let camera = Camera {
            size,
            span,
            yaw: 0.,
            tilt: Some(53.1301),
            target: [-4. + offset, 1.5],
            target_y: 4.1625,
        }
        .resolve()
        .unwrap();
        // Brush addressing only: the eave would dim the roof's lower edge.
        let frame = Frame::default().open_sky();
        renderer.draw(&geometry, camera, &target, None, &frame);
        let rgba = renderer.readback(&target.output).unwrap();
        let [r, g, b, _] = rgba.as_chunks::<4>().0[32 * 257 + 128];
        [r, g, b]
    };
    let mut last_green = 0;
    for footprint in [0.25f32, 0.4, 0.6, 0.8, 1., 2., 4., 8.] {
        let span = footprint * 257. / 16.;
        let step = footprint.max(1.) / 16.;
        let row: Vec<_> = (-4..=4)
            .map(|i| sample(&mut renderer, span, step * i as f32 / 8.))
            .collect();
        let [mid, g, b] = row[4];
        let contrast = i32::from(row[8][0]) - i32::from(row[0][0]);
        assert!(contrast > 70, "{footprint}: {row:?}");
        assert!(
            row.windows(2).all(|p| p[0][0] <= p[1][0] + 1),
            "{footprint}: {row:?}"
        );
        assert!(
            (2 * i32::from(mid) - i32::from(row[0][0]) - i32::from(row[8][0])).abs() < 5,
            "{footprint}: {row:?}"
        );
        if footprint >= 1. {
            assert!(row.windows(2).all(|p| p[0][0] + 3 < p[1][0]), "{row:?}");
            assert!(g > last_green + 8, "{row:?}");
            last_green = g;
        }
        assert!(
            row.iter()
                .all(|c| c[1].abs_diff(g) <= 1 && c[2].abs_diff(b) <= 1),
            "{row:?}"
        );
    }
    let edges =
        |renderer: &mut Renderer| [4., 16., 32., 64., 128.].map(|span| sample(renderer, span, 0.));
    let reference = edges(&mut renderer);
    for layer in [tile - 2, tile - 1, tile + 2, tile + 3] {
        paint_layer(&renderer, layer, |_, _, _| [0, 0, 255, 255]);
    }
    assert_eq!(reference, edges(&mut renderer), "neighbour leaked");
    paint_layer(&renderer, tile + 1, |_, _, _| [128, 128, 255, 128]);
    assert!(
        edges(&mut renderer)
            .iter()
            .zip(reference)
            .all(|(a, b)| a[0] + 10 < b[0]),
        "cavity not applied"
    );
}

// Encode addresses in actual atlas slices and read them back *after*
// shade(), including lighting and the sRGB round trip. A 3-byte step
// allows a one-byte conversion difference without losing a texel.
fn address_ramp(renderer: &Renderer, code: u8) {
    let layer = u32::from(code) * 2;
    paint_layer(renderer, layer, |_, x, y| {
        [32 + 3 * x as u8, 32 + 3 * y as u8, 16 * code, 128]
    });
    paint_layer(renderer, layer + 1, |_, _, _| [128, 128, 255, 255]);
}

fn address(
    renderer: &mut Renderer,
    geometry: &Geometry,
    target: &Target,
    camera: Camera,
    pixel: [usize; 2],
    normal: glam::Vec3,
    code: u8,
) -> [u8; 2] {
    use glam::Vec3;
    // Read the paint under the open sky; the sky pass has its own test.
    let frame = Frame::default().open_sky();
    renderer.draw(geometry, camera, target, None, &frame);
    let rgba = renderer.readback(&target.output).unwrap();
    let i = pixel[1] * camera.size[0] as usize + pixel[0];
    let [r, g, b, _] = rgba.as_chunks::<4>().0[i];
    // The test surfaces face the sky and have no shadow casters.
    let sun = normal.dot(camera::SUN.normalize()).max(0.);
    let [sky, key] = [Vec3::new(0.44, 0.49, 0.60), Vec3::new(0.93, 0.79, 0.54)];
    let ground = Vec3::new(0.21, 0.17, 0.11) * (sky + key * camera::SUN.normalize().y);
    let light = sky * (0.84 + 0.16 * normal.y) + key * sun + ground * (0.5 - 0.5 * normal.y);
    let decode = |byte: u8, illumination: f32| {
        (f32::from(byte) + 14.025) / illumination.powf(1. / 2.4) - 14.025
    };
    assert_eq!((decode(b, light.z) / 16.).round() as u8, code, "{camera:?}");
    let index = |value: f32| ((value - 32.) / 3.).round() as u8;
    [index(decode(r, light.x)), index(decode(g, light.y))]
}

#[test]
#[ignore = "read atlas coordinates from real wall and roof fragments; requires a wgpu adapter"]
fn painted_metres_stay_put_during_orbit() {
    use crate::geometry::finish::{PLASTER, TILE};
    use glam::Vec3;
    let mut renderer = Renderer::new().unwrap();
    for code in [PLASTER, TILE] {
        address_ramp(&renderer, code);
    }
    let size = [513, 65];
    let target = renderer.target(size);
    for distance in [1024., 1536., -1536., 9996., -9996.] {
        let offset = Vec3::new(distance, 0., -distance);
        let mut world = crate::World::default();
        let mut hut = crate::Site::new(
            [distance as f64, -distance as f64],
            [6., 6.],
            Some(crate::Side::North),
        );
        // Including overhang and lip, pitch is 2.4375 / 3.25 = 3/4.
        hut.roof_rise = Some(2.2875);
        world.place("hut".into(), hut).unwrap();
        let model =
            std::sync::Arc::get_mut(&mut world.sites.get_mut("hut").unwrap().model).unwrap();
        for (_, paint) in &mut model.pieces {
            paint[..3].fill(128);
        }
        let geometry = renderer.upload(&world, None).unwrap();
        // Deliberately off-centre within each texel, including a wrap in U.
        for (code, start, uphill) in [
            (PLASTER, Vec3::new(-0.485, 0.765, 3.), Vec3::Y),
            (TILE, Vec3::new(1.89, 4.1625, 1.5), Vec3::new(0., 0.6, -0.8)),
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
                    address(
                        &mut renderer,
                        &geometry,
                        &target,
                        camera,
                        [256, 32],
                        Vec3::X.cross(uphill),
                        code,
                    )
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
}

#[test]
#[ignore = "read the moving panel, both braces and knob; requires a wgpu adapter"]
fn door_quads_carry_paint_through_rotation_and_distant_orbit() {
    use crate::geometry::{Shape, finish};
    use glam::Vec3;
    let mut renderer = Renderer::new().unwrap();
    for code in [finish::OAK, finish::TIMBER, finish::PLASTER] {
        address_ramp(&renderer, code);
    }
    let size = [513, 65];
    let target = renderer.target(size);
    for (distance, angle, paired) in [
        (100., 0., false),
        (100., 15., false),
        (1536., 45., false),
        (-1536., 70., false),
        (10000., 45., false),
        (-10000., 45., false),
        (100., 0., true),
        (9996., 45., true),
        (-1536., 90., true),
    ] {
        let mut world = crate::World::default();
        let mut hut = crate::Site::new(
            [distance, -distance + distance.signum() * 8.],
            [6., 6.],
            Some(crate::Side::South),
        );
        if paired {
            crate::kit::kit()
                .unwrap()
                .roll(&mut hut, crate::kit::shape("house"), 25);
        }
        hut.door_angle = Some(angle);
        world.place("hut".into(), hut).unwrap();
        let site = world.sites.get_mut("hut").unwrap();
        let model = std::sync::Arc::get_mut(&mut site.model).unwrap();
        model.sections.retain(|s| s.part == Part::Door);
        let parts: Vec<_> = model
            .sections
            .iter()
            .flat_map(|s| s.range.clone())
            .collect();
        assert_eq!(model.sections.len(), if paired { 2 } else { 1 });
        assert_eq!(parts.len(), if paired { 9 } else { 4 });
        model.sections.truncate(1);
        for i in parts {
            // Isolate each real box so that we can see its top edge and
            // recover lighting without any shadow from adjacent pieces.
            let model =
                std::sync::Arc::get_mut(&mut world.sites.get_mut("hut").unwrap().model).unwrap();
            model.sections[0].range = i..i + 1;
            let (
                Shape::Block {
                    center,
                    axes: [x, y, z],
                },
                paint,
            ) = model.pieces[i]
            else {
                panic!("expected door block")
            };
            // Brass is normally flat. Give it a diagnostic finish to ensure
            // local mapping follows the part rather than its finish byte.
            let code = if paint[3] == finish::PLAIN {
                finish::PLASTER
            } else {
                paint[3]
            };
            model.pieces[i].1 = [128, 128, 128, code];
            let geometry = renderer.upload(&world, None).unwrap();
            if paired {
                assert!(x.cross(y).dot(z) > 0. && y.y > 0. && y.x == 0. && y.z == 0.);
            }
            let yaw0 = z.x.atan2(z.z).to_degrees();
            let mut faces = vec![(x, y, z, yaw0), (x, z, y, yaw0)];
            if paired {
                // Look at the other face as well, not through the box.
                faces.push((x, y, -z, yaw0 + 180.));
            }
            for (u, v, axis, heading) in faces {
                let mut normal = axis.normalize();
                if paired {
                    // A grazing side can shadow itself. Encode -V as the
                    // diagnostic normal on both vertical faces: lighting
                    // now checks that the grain points up on both leaves
                    // and does not depend on the shadow map.
                    let relief = if normal.y == 0. {
                        normal = -Vec3::Y;
                        [128, 0, 128, 255]
                    } else {
                        [128, 128, 255, 255]
                    };
                    paint_layer(&renderer, u32::from(code) * 2 + 1, |_, _, _| relief);
                }
                let heading = if paired { heading } else { -angle };
                for yaw in [heading - 23., heading + 35.] {
                    let (sin, cos) = yaw.to_radians().sin_cos();
                    // Offset the camera 160 pixels to expose interpolation
                    // drift that a dead-centre probe could miss.
                    let right = Vec3::new(cos, 0., -sin);
                    let shift = distance.signum() as f32 * 160.;
                    for (a, b) in [(1.25, 0.7), (0.75, 1.55)] {
                        let uv = glam::Vec2::new(a * u.length(), b * v.length());
                        let p = center + axis - u - v + u.normalize() * uv.x + v.normalize() * uv.y
                            - right * (shift * 4. / 513.);
                        let camera = Camera {
                            size,
                            yaw,
                            span: 4.,
                            tilt: Some(42.),
                            target: [p.x, p.z],
                            target_y: p.y,
                        }
                        .resolve()
                        .unwrap();
                        let observed = address(
                            &mut renderer,
                            &geometry,
                            &target,
                            camera,
                            [(256. + shift) as usize, 32],
                            normal,
                            code,
                        );
                        assert_eq!(
                            observed,
                            (uv * 16.).to_array().map(|t| t.floor() as u8),
                            "{distance}m door {angle}° code {code} at {yaw}° on {normal} uv {uv} block {i}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "grazing door coverage under 4x MSAA; requires a wgpu adapter"]
fn partial_door_pixels_never_use_world_mapping() {
    let mut renderer = Renderer::new().unwrap();
    // At grazing angles even a wrong coordinate can sample the same 1x1
    // mip. Compare shade() against a probe that marks just the world path.
    let source = crate::render::shaders::settlement().replace(
        "m = mapping(p, n, material);",
        "return vec4f(1., 0., 1., 1.);",
    );
    let mut probe = Renderer::with_shader(
        renderer.device.clone(),
        renderer.queue.clone(),
        renderer.backend.clone(),
        renderer.msaa,
        gpu::ShaderModuleDescriptor {
            label: Some("world mapping marker"),
            source: gpu::ShaderSource::Wgsl(source.into()),
        },
        SHADOW_SIDE,
    )
    .unwrap();
    let size = [321, 129];
    let target = renderer.target(size);
    for (paired, leaf, grazing) in [(false, 0, 45.), (true, 0, 45.), (true, 1, -45.)] {
        let mut world = World::default();
        let mut hut = crate::Site::new([0., 0.], [6., 6.], Some(crate::Side::South));
        if paired {
            crate::kit::kit()
                .unwrap()
                .roll(&mut hut, crate::kit::shape("house"), 25);
        }
        hut.door_angle = Some(45.);
        world.place("hut".into(), hut).unwrap();
        // Its yard props are world-mapped too: keep the built leaf, drop the yard.
        world.sites.get_mut("hut").unwrap().plan.door = None;
        // Isolate each leaf: the control must detect coverage on that leaf
        // even if the other leaf would hide its grazing edge.
        let model =
            std::sync::Arc::get_mut(&mut world.sites.get_mut("hut").unwrap().model).unwrap();
        model.sections.retain(|s| s.part == Part::Door);
        assert_eq!(model.sections.len(), if paired { 2 } else { 1 });
        let selected = model.sections.remove(leaf);
        model.sections = vec![selected];
        for part in [Part::Door, Part::Wall] {
            let model =
                std::sync::Arc::get_mut(&mut world.sites.get_mut("hut").unwrap().model).unwrap();
            // Make even the normally flat knob exercise the mapping branch.
            for i in model.sections[0].range.clone() {
                model.pieces[i].1[3] = crate::geometry::finish::OAK;
            }
            // Same geometry as a static part is the positive control: each
            // view must contain visible fragments and detect the marker.
            model.sections[0].part = part;
            let geometry = renderer.upload(&world, None).unwrap();
            for offset in [0., -0.1, 0.1, -1., 1.] {
                let yaw = grazing + offset;
                for shift in [0., 0.055, 0.11] {
                    let camera = Camera {
                        size,
                        yaw,
                        span: 64.,
                        tilt: Some(57.),
                        target: [shift, -3.],
                        target_y: 1.2,
                    }
                    .resolve()
                    .unwrap();
                    let draw = |r: &mut Renderer| {
                        r.draw(&geometry, camera, &target, None, &Frame::default());
                        r.readback(&target.output).unwrap()
                    };
                    assert_eq!(
                        draw(&mut renderer) == draw(&mut probe),
                        part == Part::Door,
                        "{part:?} paired={paired} leaf={leaf} yaw {yaw} shift {shift}"
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "turned span landing culling; requires a wgpu adapter"]
fn turned_span_culling_keeps_both_landing_tips_and_cutaway_shadows() {
    let span = |x| {
        serde_json::json!({"center":[x,0],"size":[36,12],"height":5,
        "clear_height":3.25,"opening_width":5,"orientation":"north_south"})
    };
    // Put the offscreen chunk last by ID. An interior gap this small
    // stays batched with its neighbours, but a suffix always trims.
    let map = serde_json::json!({"op":"map","plan":{"sites":{},
        "spans":{"near":span(0),"remote":span(80)}}});
    let mut session = crate::Session::default();
    session
        .execute(serde_json::from_value(map).unwrap())
        .unwrap();
    let mut renderer = Renderer::new().unwrap();
    let mut geometry = renderer.upload(&session.world, None).unwrap();
    let size = [320, 240];
    let target = renderer.target(size);
    // Both mouths end at |x|=6, the landing discs at |x|=8. The tight
    // views begin at |x|=7.1: only the outer part of each disc is visible.
    for (x, span) in [(-9.1, 4.), (9.1, 4.), (0., 24.)] {
        let camera = Camera {
            size,
            span,
            target: [x, 0.],
            yaw: 0.,
            tilt: Some(70.),
            ..Camera::default()
        }
        .resolve()
        .unwrap();
        let frame = Frame::default();
        let mut closed = None;
        for cutaway in [None, Some("near")] {
            geometry.disable_culling = false;
            let clipped = renderer.draw(&geometry, camera, &target, cutaway, &frame);
            let pixels = renderer.readback(&target.output).unwrap();
            geometry.disable_culling = true;
            let full = renderer.draw(&geometry, camera, &target, cutaway, &frame);
            assert!(
                pixels == renderer.readback(&target.output).unwrap(),
                "{x} {cutaway:?}"
            );
            assert!(clipped.last_static.camera < full.last_static.camera);
            if let Some((shadow, image)) = closed {
                assert_eq!(clipped.last_static.shadow, shadow);
                assert_eq!(image != pixels, x == 0.);
            }
            closed = Some((clipped.last_static.shadow, pixels));
        }
    }
}

#[test]
#[ignore = "span chunk culling; requires a wgpu adapter"]
fn distant_spans_cull_without_losing_visible_landings_or_cutaway_shadows() {
    let mut spans = std::collections::BTreeMap::new();
    for i in 0..16 {
        let x = f64::from(i) * 48.;
        let mut span = crate::Span::new([x, 0.], [16., 8.], 8., 3.25, 3.);
        span.stair_x = Some(x - 5.);
        spans.insert(format!("s{i:02}"), span);
    }
    let world = crate::World {
        spans: crate::terrain::Spans::new(spans, None).unwrap(),
        ..Default::default()
    };
    let mut renderer = Renderer::new().unwrap();
    let mut geometry = renderer.upload(&world, None).unwrap();
    let size = [320, 240];
    let target = renderer.target(size);
    for (at, cutaway) in [([0., 0.], Some("s00")), ([-5., 27.5], None)] {
        let camera = Camera {
            size,
            target: at,
            span: 22.,
            ..Camera::default()
        }
        .resolve()
        .unwrap();
        let poses = Frame::default();
        geometry.disable_culling = false;
        let clipped = renderer.draw(&geometry, camera, &target, cutaway, &poses);
        let pixels = renderer.readback(&target.output).unwrap();
        geometry.disable_culling = true;
        let all = renderer.draw(&geometry, camera, &target, cutaway, &poses);
        assert!(pixels == renderer.readback(&target.output).unwrap());
        assert!(clipped.last_static.camera * 8 < all.last_static.camera);
        eprintln!("{at:?}: {:?} vs {:?}", clipped.last_static, all.last_static);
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
        assert_eq!(size_of::<crate::geometry::nature::Tree>(), 208);
        for (_, site) in &trees {
            assert!(site.model.form.is_some());
            assert!(site.model.pieces.is_empty() && site.model.sections.is_empty());
        }
        let mesh = Mesh::sites(&mut trees);
        let bytes =
            mesh.vertices.len() * size_of::<Vertex>() + mesh.indices.len() * size_of::<u32>();
        eprintln!(
            "{count} {species:?}: {bytes} expanded bytes, {} bytes/tree, {} triangles/tree",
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
        assert!((1..=12 * 208).contains(&upload.site_bytes));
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
        assert!((1..=pages as u64 * 12 * 208).contains(&upload.site_bytes));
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
    assert_eq!(packed.upload.site_bytes, 24 * 208);
    // Compare the same two pages expanded, including all the old corners.
    let copies = renderer.upload_copies(&grove).unwrap();
    assert_eq!(copies.upload.site_bytes, 24 * 5_344);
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
#[ignore = "resident river edits; requires a wgpu adapter"]
fn tree_edits_never_upload_water_but_a_release_does() {
    let renderer = Renderer::new().unwrap();
    let mut session = crate::Session::default();
    session
        .execute(serde_json::from_str(include_str!("../../scenes/river.jsonl")).unwrap())
        .unwrap();
    let mut geometry = renderer.upload(&session.world, None).unwrap();
    assert!(geometry.upload.terrain_bytes > 0);
    let id = String::from("tree1");
    let mut site = session.world.sites[&id].plan.clone();
    site.center = glam::DVec2::new(-203., -20.);
    for edit in [
        crate::Command::Site {
            id: id.clone(),
            site,
        },
        crate::Command::Vary {
            id: id.clone(),
            seed: 511,
        },
        crate::Command::Remove { id },
    ] {
        session.execute(edit).unwrap();
        geometry = renderer.upload(&session.world, Some(&geometry)).unwrap();
        assert_eq!(geometry.upload.terrain_bytes, 0);
    }
    let mut plan = session.world.hydrology.unwrap();
    let calmer = geometry.surface_current();
    plan.spillway.release_lps = 2600;
    session.execute(crate::Command::Hydrology { plan }).unwrap();
    geometry = renderer.upload(&session.world, Some(&geometry)).unwrap();
    assert!(geometry.upload.terrain_bytes > 0);
    // On average the uploaded surface runs faster with the larger release.
    assert!(geometry.surface_current() > calmer, "{calmer}");
}

#[test]
fn water_vertices_carry_the_solved_current() {
    let crate::Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../scenes/river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    let world = Recipe {
        trees: 0,
        rocks: 0,
        ..recipe
    }
    .build()
    .unwrap();
    let mesh = Mesh::ground(&world);
    let (mut corners, mut fastest) = (0, 0f32);
    for v in &mesh.vertices {
        let Some(carried) = mesh::water_current(v.paint) else {
            continue;
        };
        fastest = fastest.max(carried.length());
        // Shoreline cuts mix their face's corners; compare lattice points.
        let [x, _, z] = v.position.map(f64::from);
        if x.fract() != 0. || z.fract() != 0. {
            continue;
        }
        let solved = world.water(glam::DVec2::new(x, z)).current.as_vec2();
        let error = (carried - solved).abs().max_element();
        assert!(
            error <= 0.5 * crate::geometry::finish::CURRENT_STEP + 1e-5,
            "{x},{z}: {carried} vs {solved}"
        );
        corners += 1;
    }
    assert!(
        corners > 100 && fastest > 1.,
        "{corners} corners, {fastest} m/s"
    );
}

#[test]
fn surface_clock_runs_only_while_moving_water_can_be_seen() {
    let mut session = crate::Session::default();
    session
        .execute(serde_json::from_str(include_str!("../../scenes/readiness.jsonl").trim()).unwrap())
        .unwrap();
    let mesh = Mesh::ground(&session.world);
    let water = buffers::Water::of(&mesh);
    let heights = session.world.height_bounds();
    let view = |target| {
        Camera {
            target,
            yaw: 338.,
            span: 58.,
            tilt: Some(56.),
            size: [916, 740],
            ..Camera::default()
        }
        .view(heights)
    };
    // The town view stops about a metre and a half short of the river by
    // the bridge; the reach upstream is in plain sight.
    assert!(!water.moves_in(view([214.34, 39.43]), true));
    assert!(water.moves_in(view([140., 35.]), true));

    // A close view onto slow water near the edge of its cell's faces.
    let world = Recipe {
        seed: 103,
        landscape: Landscape::Highlands,
        side: 384,
        homes: 4,
        trees: 0,
        rocks: 0,
        hydrology: Some(crate::Hydrology {
            spillway: crate::Spillway {
                id: 1,
                at: [88, 20],
                release_lps: 1450,
            },
            water: crate::WaterInput::Runoff(20),
            paint: Default::default(),
        }),
        ..Recipe::default()
    }
    .build()
    .unwrap();
    let mesh = Mesh::ground(&world);
    let water = buffers::Water::of(&mesh);
    let close = Camera {
        target: [54.845768, 1.8888321],
        yaw: 0.1667,
        span: 4.,
        tilt: Some(33.68),
        ..Camera::default()
    };
    assert!(water.moves_in(close.view(world.height_bounds()), true));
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
        renderer.draw(&mesh, camera, &target, None, &Frame::default());
        let image = renderer.readback(&target.output).unwrap();
        assert!(image.as_chunks::<4>().0.iter().all(|p| p[..3] != [0, 0, 0]));
        image[4 * (64 * 128 + 64)..][..3].to_vec()
    };
    let grass = render(&world);
    world.place("hut".into(), hut).unwrap();
    let (_, ray, _, _) = camera.terrain(&world, pixel, None);
    assert!(ray.limit < camera.ray(pixel.as_dvec2(), world.height_bounds()).limit);
    assert_eq!(
        Mesh::pick(&world, ray, None),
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
    let poses = Frame::default();
    // Crowns, cloth and boards lean out of the bounds they rest in.
    let gale = Frame {
        wind: crate::environment::Wind {
            velocity: glam::Vec2::new(-9., 8.),
            gusts: 1.,
        },
        seconds: 3.,
        ..Frame::default()
    };
    for (landscape, side, wet) in [
        (Landscape::Town, 96, false),
        (Landscape::Highlands, 96, false),
        (Landscape::Highlands, 384, false),
        (Landscape::Highlands, 384, true),
    ] {
        let world = if wet {
            let mut session = crate::Session::default();
            session
                .execute(serde_json::from_str(include_str!("../../scenes/river.jsonl")).unwrap())
                .unwrap();
            session.world
        } else {
            scene(landscape, side)
        };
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
            } else if wet {
                [96., -76.]
            } else if side == 384 {
                [148., -124.]
            } else {
                [24., -16.]
            };
            let camera = Camera {
                size,
                target: center,
                target_y: if wet && cutaway.is_none() {
                    let y = world.surface(glam::Vec2::from(center).as_dvec2()).0 as f32;
                    assert!(y < 0.);
                    y
                } else {
                    0.
                },
                span,
                yaw,
                tilt: Some(tilt),
            }
            .resolve()
            .unwrap();
            let [_, (stats, reference)] = [&gale, &poses].map(|frame| {
                let stats = renderer.draw(&geometry, camera, &target, cutaway, frame);
                let clipped = renderer.readback(&target.output).unwrap();
                geometry.disable_culling = true;
                let reference = renderer.draw(&geometry, camera, &target, cutaway, frame);
                assert!(
                    clipped == renderer.readback(&target.output).unwrap(),
                    "{camera:?}"
                );
                geometry.disable_culling = false;
                (stats, reference)
            });
            let last = stats.last_static;
            // All that is drawn stands still but the smoke, two triangles a puff.
            let view = camera.view(world.height_bounds());
            let smoking = (geometry.pages().flat_map(|p| &p.flues))
                .filter(|f| f.level(poses.lamps, view) > 0.)
                .count();
            assert_eq!(
                u64::from(last.camera + last.shadow) + 2 * u64::from(smoke::PUFFS) * smoking as u64,
                stats.triangles
            );
            assert!(stats.triangles <= reference.triangles);
            assert_eq!(stats.scene_vertex_bytes, reference.scene_vertex_bytes);
            let trees: u64 = world
                .sites
                .values()
                .map(|s| match s.prop {
                    Some(crate::Prop::Oak) => 200,
                    Some(crate::Prop::Fir) => 68,
                    _ => 0,
                })
                .sum();
            // The tree templates, the unit cube and the shared part meshes
            // live on the renderer, outside the per-scene index allocation.
            let batches = || geometry.pages().filter_map(|p| p.blocks.as_ref());
            let blocks: u64 = batches()
                .map(|b| b.poses.size() / size_of::<mesh::Block>() as u64)
                .sum();
            let parts: u64 = batches()
                .filter_map(|b| b.parts.as_ref())
                .map(|p| u64::from(renderer.parts.uploaded(p)))
                .sum();
            assert_eq!(
                stats.scene_index_bytes + 12 * (trees + 12 * blocks + parts),
                12 * u64::from(last.uploaded)
            );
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
        let stats = renderer.draw(&geometry, camera, &target, None, &Frame::default());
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
        // Keep the built house but no yard props on the ground page.
        world.sites.get_mut(id).unwrap().plan.door = None;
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
        crate::Road::Plain(vec![glam::DVec2::new(-65., 8.), glam::DVec2::new(65., 8.)]),
    );
    let initial = world.clone();
    let mut geometry = renderer.upload(&world, None).unwrap();
    let mut verify = |world: &crate::World, pages, rerouted| {
        let next = renderer.upload(world, Some(&geometry)).unwrap();
        assert_eq!(next.upload.site_pages, pages);
        assert_eq!(next.upload.rerouted, rerouted);
        assert_eq!(next.upload.terrain_bytes, 0);
        // The ribbon page also carries the yard props.
        let dressed = !crate::dressing::resident(&world.snapshot()).is_empty();
        assert_eq!(
            next.upload.ribbon_bytes > 0,
            rerouted && (dressed || !world.roads.is_empty())
        );
        let reference = renderer.upload(world, None).unwrap();
        for cutaway in [None, Some("right")] {
            let draw = |renderer: &mut Renderer, g: &Geometry| {
                let stats = renderer.draw(g, camera, &target, cutaway, &Frame::default());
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
    let poses = Frame::default();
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
fn rotors_turn_with_the_current_under_their_buckets() {
    let crate::Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../scenes/river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    let world = Recipe {
        trees: 0,
        rocks: 0,
        ..recipe
    }
    .build()
    .unwrap();
    let (at, water) = Mesh::ground(&world)
        .vertices
        .iter()
        .filter(|v| mesh::water_current(v.paint).is_some())
        .map(|v| glam::DVec2::new(v.position[0].into(), v.position[2].into()))
        .map(|p| (p, world.water(p)))
        .filter(|(_, w)| w.surface_elevation.is_some())
        .max_by(|a, b| a.1.current.length().total_cmp(&b.1.current.length()))
        .unwrap();
    let current = water.current.as_vec2();
    let surface = water.surface_elevation.unwrap() as f32;
    let (radius, dip) = (1.5, 0.25);
    // Buckets a full dip deep, the axle square to the current.
    let mut rotor = crate::geometry::Rotor {
        hub: glam::Vec3::new(at.x as f32, surface - dip + radius, at.y as f32),
        axle: glam::Vec3::new(current.x, 0., current.y)
            .normalize()
            .cross(glam::Vec3::Y),
        radius,
        dip,
        rim_ratio: 0.45,
        frame: 0..0,
        rest: surface - dip + radius,
        pieces: 0..0,
        race: None,
    };
    let rate = rotor.rate(|p| Some(world.water(p)));
    let expected = 0.45 * current.length() / radius;
    assert!(
        current.length() > 1. && (rate - expected).abs() < 1e-4 * expected,
        "{rate} rad/s vs {expected} in {current} m/s"
    );
    // The other way round on its axle; then lifted clear of the water.
    rotor.axle = -rotor.axle;
    assert!((rotor.rate(|p| Some(world.water(p))) + rate).abs() < 1e-6);
    rotor.hub.y += dip + 0.01;
    assert_eq!(rotor.rate(|p| Some(world.water(p))), 0.);
}

#[test]
fn races_carry_the_river_under_their_rotors_and_go_with_them() {
    let source = std::fs::read_to_string("scenes/riverside-cart-road.jsonl").unwrap();
    let mut session = crate::Session::default();
    for line in source.lines() {
        session
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    // The riverside mill's race takes water past the wheel: the paddles
    // sit a full dip deep and the current along the race turns them.
    let world = &session.world;
    let rotor = &world.sites["plot2"].model.rotors[0];
    let water = world.water(rotor.bottom());
    let surface = water.surface_elevation.unwrap() as f32;
    let run = glam::Vec3::Y.cross(rotor.axle);
    let along = water.current.as_vec2().dot(glam::Vec2::new(run.x, run.z));
    assert!((rotor.hub.y - (surface - rotor.dip + rotor.radius)).abs() < 1e-3);
    assert!(rotor.hub.y < rotor.rest - 0.5 && along.abs() > 0.2);
    assert!(rotor.rate(|p| Some(world.water(p))).abs() > 0.05);
    let (bottom, bed) = (rotor.bottom(), world.surface(rotor.bottom()).0);

    // An exported plan reopens on the same dug ground with the same wheel.
    // Without a door a mill's walls are unknown: refused, not a panic.
    let mut reopened = crate::Session::default();
    let plan = serde_json::from_value(serde_json::to_value(world).unwrap()).unwrap();
    reopened.execute(crate::Command::Map { plan }).unwrap();
    let again = &reopened.world;
    assert_eq!(again.sites["plot2"].model.rotors[0].hub, rotor.hub);
    assert_eq!(again.surface(bottom).0, bed);
    let fresh = again.sites["plot2"].model.clone();
    let site = world.sites["plot2"].plan.clone();
    // Moved off and back, the mill is rebuilt on the final ground, not on
    // the race bed its own move had dug there: as freshly opened.
    for center in [glam::DVec2::new(141., -36.7), site.center] {
        let site = crate::Site {
            center,
            ..site.clone()
        };
        let id = "plot2".to_owned();
        reopened.execute(crate::Command::Site { id, site }).unwrap();
    }
    assert_eq!(reopened.world.sites["plot2"].model, fresh);
    let doorless = crate::Site { door: None, ..site };
    let id = "mill2".to_owned();
    assert!(
        reopened
            .execute(crate::Command::Site { id, site: doorless })
            .is_err()
    );

    // The race is derived from the base land: without the mill the ground
    // and the river are as they were before it.
    session
        .execute(crate::Command::Remove { id: "plot2".into() })
        .unwrap();
    let world = &session.world;
    assert!(world.surface(bottom).0 > bed + 0.5);
    assert!(world.water(bottom).surface_elevation.is_none());
}
