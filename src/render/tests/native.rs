use super::*;
use crate::{Command, Motion, Route, Session, terrain::Lattice};
use glam::{DVec2, DVec3, Vec3, Vec3Swizzles};

// Integer nodes on an 8x8 field, dyadic heights. The x*z term puts
// different slopes on opposite sides of every diagonal.
fn h(x: f64, z: f64) -> f64 {
    (x * x + x * z + z * z) / 128.
}

fn plane(p: DVec2) -> f64 {
    let DVec2 { x, y: z } = p.floor();
    let (u, v) = (p.x - x, p.y - z);
    let a = h(x, z);
    let c = h(x + 1., z + 1.);
    if u >= v {
        let b = h(x + 1., z);
        a + u * (b - a) + v * (c - b)
    } else {
        let d = h(x, z + 1.);
        a + u * (c - d) + v * (d - a)
    }
}

// Clip the complete footprint against three cell half-planes, rather
// than cutting a 3D terrain face against the stroke.
fn oracle() -> Vec<DVec2> {
    let mut vertices = Vec::new();
    let arc = |x, start| {
        (start..=start + 8).map(move |i| {
            let t = f64::from(i) * std::f64::consts::PI / 8.;
            DVec2::new(x + 0.75 * t.cos(), 3.25 + 0.75 * t.sin())
        })
    };
    let rim: Vec<_> = arc(2., 4).chain(arc(6., 12)).collect();
    for x in 0..8 {
        for z in 0..8 {
            let (x, z) = (f64::from(x), f64::from(z));
            for planes in [
                [(1., 0., x + 1.), (0., -1., -z), (-1., 1., z - x)],
                [(-1., 0., -x), (0., 1., z + 1.), (1., -1., x - z)],
            ] {
                let mut poly = rim.clone();
                for (a, b, c) in planes {
                    let dist = |p: DVec2| a * p.x + b * p.y - c;
                    let mut out = vec![];
                    for (&p, &q) in poly.iter().zip(poly.iter().cycle().skip(1)) {
                        let (s, t) = (dist(p), dist(q));
                        if s <= 0. {
                            out.push(p);
                        }
                        if (s <= 0.) != (t <= 0.) {
                            out.push((s * q - t * p) / (s - t));
                        }
                    }
                    poly = out;
                }
                vertices.extend(poly);
            }
        }
    }
    vertices
}

#[test]
fn native_road_clipped_paint_and_every_step_match_planes() {
    let mut s = Session::default();
    s.execute(
        serde_json::from_str(r#"{"op":"relief","plan":{"seed":73,"peak":2,"half_pass":10}}"#)
            .unwrap(),
    )
    .unwrap();
    let samples = (0..81)
        .map(|i| h(f64::from(i % 9), f64::from(i / 9)) as f32)
        .collect();
    s.world.relief.as_mut().unwrap().grid =
        std::sync::Arc::new(Lattice::new(DVec2::ZERO, 8, 0, samples));
    let points = [[2., 3.25], [6., 3.25]];
    s.execute(Command::NativeRoad {
        id: "hill".into(),
        native_width: 1.5,
        points,
    })
    .unwrap();
    let mesh = mesh::Mesh::default().with_ribbons(&s.world.snapshot());
    let vertices: Vec<_> = mesh
        .indices
        .iter()
        .map(|&i| Vec3::from(mesh.vertices[i as usize].position).as_dvec3())
        .collect();
    let expected = oracle();
    for p in &expected {
        assert!(
            vertices.iter().any(|q| q.xz().distance(*p) < 1e-6),
            "missing {p}"
        );
    }
    let mut area = 0.;
    for &[a, b, c] in vertices.as_chunks::<3>().0 {
        for v in [a, b, c] {
            assert!(
                expected.iter().any(|p| p.distance(v.xz()) < 1e-6),
                "extra {v}"
            );
        }
        for v in [a, b, c, (a + b + c) / 3.] {
            assert!((v.y - plane(v.xz()) - 0.02).abs() < 1e-6, "{v}");
        }
        area += (b - a).xz().perp_dot((c - a).xz()).abs() / 2.;
    }
    assert!((area - (6. + 8. * 0.75 * 0.75 * (std::f64::consts::PI / 8.).sin())).abs() < 1e-5);
    // At lattice x=4 the vertical mesh edges span the whole cross section.
    let [low, mid, high] = [2.5, 3.25, 4.].map(|z| {
        let edge = vertices.iter().filter(|v| v.x == 4.);
        let a = edge
            .clone()
            .filter(|v| v.z <= z)
            .max_by(|a, b| a.z.total_cmp(&b.z))
            .unwrap();
        let b = edge
            .filter(|v| v.z >= z)
            .min_by(|a, b| a.z.total_cmp(&b.z))
            .unwrap();
        let y = if a.z == b.z {
            a.y
        } else {
            a.lerp(*b, (z - a.z) / (b.z - a.z)).y
        };
        let bed = plane(DVec2::new(4., z));
        assert!((y - bed - 0.02).abs() < 1e-6);
        let camera = Camera {
            size: [320, 240],
            target: [4., z as f32],
            target_y: bed as f32,
            span: 8.,
            ..Camera::default()
        };
        let crate::Reply::Pick { elevation, .. } = s
            .execute(Command::Pick {
                camera: camera.into(),
                pixel: [160., 120.],
                cutaway: None,
            })
            .unwrap()
        else {
            unreachable!()
        };
        assert!((elevation - bed).abs() < 1e-5);
        y
    });
    assert!(low < mid && mid < high);

    let route = Route::Points(points.to_vec());
    let forecast = Motion::forecast(&s.world, route.clone(), 2., 0.6, 1.8).unwrap();
    s.execute(Command::Travel {
        route,
        speed: 2.,
        width: 0.6,
        height: 1.8,
    })
    .unwrap();
    let path = [2., 2.25, 3., 3.25, 4., 4.25, 5., 5.25, 6.].map(|x| {
        DVec3::new(
            x,
            plane(DVec2::new(x, 3.25)) + f64::from(0.18_f32) + 0.04 + 0.9,
            3.25,
        )
    });
    let length: f64 = path.windows(2).map(|p| p[0].distance(p[1])).sum();
    assert!((forecast.distance - length).abs() < 1e-12);
    assert_eq!(forecast.tick, (length * 30.).ceil() as u64);
    for tick in 1..=forecast.tick {
        s.execute(Command::Step { ticks: 1 }).unwrap();
        let mut left = tick as f64 / 30.;
        let mut position = path[8];
        for pair in path.windows(2) {
            let d = pair[1] - pair[0];
            if left < d.length() {
                position = pair[0] + d.normalize() * left;
                break;
            }
            left -= d.length();
        }
        assert!(
            s.motion().unwrap().position.distance(position) < 1e-10,
            "tick {tick}"
        );
    }
}

#[test]
fn retained_fill_has_both_walls_and_clipped_road() {
    let world = load("dry-landing");
    let terrain = mesh::Mesh::base_ground(&world);
    // Two 10 m flanks and the 2 m end. Two triangles per metre,
    // except that each flank tapers to a single vertex at the toe.
    let stone = terrain
        .vertices
        .iter()
        .filter(|v| v.paint[3] == crate::geometry::finish::STONE);
    assert_eq!(stone.count(), (2 * 22 - 2) * 3);
    // No buried native vertices, even below the level lip.
    let mut at_lip = terrain
        .vertices
        .iter()
        .filter(|v| {
            let [x, _, z] = v.position;
            x == 96. && z == -87.
        })
        .peekable();
    assert!(at_lip.peek().is_some());
    assert!(at_lip.all(|v| v.position[1] == 2.35));
    let paint = mesh::Mesh::default().with_ribbons(&world.snapshot());
    assert!(!paint.indices.is_empty());
    for face in paint.indices.as_chunks::<3>().0 {
        let [a, b, c] = face.map(|i| Vec3::from(paint.vertices[i as usize].position).as_dvec3());
        for v in [a, b, c, (a + b + c) / 3.] {
            assert!((v.y - world.surface(v.xz()).0 - 0.02).abs() < 1e-6, "{v}");
        }
    }
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn retained_fill_rebuilds_both_terrain_and_road() {
    // Change only the fill. The same saved centreline needs different paint.
    let world = load("dry-landing");
    let mut plan = serde_json::json!(world);
    plan.as_object_mut().unwrap().remove("fills");
    let mut original = Session::default();
    original
        .execute(Command::Map {
            plan: serde_json::from_value(plan).unwrap(),
        })
        .unwrap();
    let mut renderer = Renderer::new().unwrap();
    let before = renderer.upload(&original.world, None).unwrap();
    let after = renderer.upload(&world, Some(&before)).unwrap();
    assert!(after.upload.terrain_bytes > 0 && after.upload.ribbon_bytes > 0);
    let same = renderer.upload(&world, Some(&after)).unwrap();
    assert_eq!(same.upload.terrain_bytes + same.upload.ribbon_bytes, 0);
    let mut fresh = renderer.upload(&world, None).unwrap();
    fresh.disable_culling = true;
    let size = [480, 320];
    let camera = Camera {
        size,
        target: [96., -91.],
        target_y: 2.,
        yaw: 55.,
        tilt: Some(32.),
        span: 18.,
    }
    .resolve()
    .unwrap();
    let target = renderer.target(size);
    let mut draw = |g| {
        renderer.draw(g, camera, &target, None, &Frame::default());
        renderer.readback(&target.output).unwrap()
    };
    let pixels = draw(&after);
    assert!(pixels != draw(&before));
    assert!(pixels == draw(&fresh));
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn native_road_culling_matches_full_draw() {
    let world = load("hill-road");
    let mut renderer = Renderer::new().unwrap();
    let mut geometry = renderer.upload(&world, None).unwrap();
    let size = [480, 320];
    let target = renderer.target(size);
    let camera = Camera {
        size,
        target: [28., 10.25],
        span: 34.,
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    renderer.draw(&geometry, camera, &target, None, &Frame::default());
    let pixels = renderer.readback(&target.output).unwrap();
    geometry.disable_culling = true;
    renderer.draw(&geometry, camera, &target, None, &Frame::default());
    assert!(pixels == renderer.readback(&target.output).unwrap());
}
