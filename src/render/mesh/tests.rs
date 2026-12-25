use super::*;
use crate::{Camera, Landscape, Recipe};
use std::sync::Arc;

#[test]
fn diagonal_heading_and_foot_match_the_shader_layout() {
    use wgpu::naga::{
        self, BinaryOperator, Expression as E, Literal, MathFunction, ScalarKind, Statement,
    };

    let center = DVec3::Y;
    let forward = (DVec3::X - DVec3::Z).normalize();
    let side = (DVec3::X + DVec3::Z).normalize();
    // Box bottom at zero. Each sign differs from the bit below it
    // and (where present) the next field's low bit: 0x2ff, 0x100, 0xbff.
    let counts = [-257, 256, -1025];
    let pose = crate::Pose {
        position: Some(center),
        left: crate::Foot {
            position: (forward * counts[0] as f64 + side * counts[1] as f64) / 1024.
                + DVec3::Y * (counts[2] as f64 / 2560.),
            planted: true,
        },
        right: crate::Foot {
            position: DVec3::ZERO,
            planted: true,
        },
    };
    let walker = Walker::pose(
        Kind::default(),
        0,
        center,
        DVec3::new(0.6, 2., 0.6),
        forward,
        pose,
    );
    // 32767 / sqrt(2) = 23169.768 before rounding to signed normalised i16.
    assert_eq!(walker.forward, [23170, -23170]);

    // Read the offsets, widths and divisors from the shader, not a second
    // Rust copy of pack_foot. Naga does not constant-fold extractBits.
    let source = crate::render::shaders::settlement();
    let module = naga::front::wgsl::parse_str(&source).unwrap();
    let (_, foot) = module
        .functions
        .iter()
        .find(|(_, f)| f.name.as_deref() == Some("foot"))
        .unwrap();
    let e = &foot.expressions;
    let Some(Statement::Return { value: Some(value) }) = foot.body.last() else {
        panic!("foot return")
    };
    let E::Binary {
        op: BinaryOperator::Divide,
        left,
        right,
    } = e[*value]
    else {
        panic!("foot division")
    };
    let vector = |id| match &e[id] {
        E::Compose { components, .. } => components,
        other => panic!("foot vector: {other:?}"),
    };
    let integer = |id| match e[id] {
        E::Literal(Literal::U32(n)) => n,
        ref other => panic!("foot field: {other:?}"),
    };
    let decoded = [0, 1, 2].map(|i| {
        let E::As {
            expr,
            kind: ScalarKind::Float,
            ..
        } = e[vector(left)[i]]
        else {
            panic!("foot cast")
        };
        let E::Math {
            fun: MathFunction::ExtractBits,
            arg,
            arg1: Some(offset),
            arg2: Some(count),
            ..
        } = e[expr]
        else {
            panic!("foot extraction")
        };
        let E::As {
            kind: ScalarKind::Sint,
            convert: None,
            expr,
        } = e[arg]
        else {
            panic!("signed foot word")
        };
        assert!(matches!(e[expr], E::FunctionArgument(0)));
        let E::Literal(Literal::F32(scale)) = e[vector(right)[i]] else {
            panic!("foot divisor")
        };
        // Shift the sign bit to bit 31 before arithmetic right shift.
        let shift = 32 - integer(count);
        assert!(integer(offset) <= shift, "foot field {i} exceeds 32 bits");
        let signed = (walker.feet[0] << (shift - integer(offset))) as i32 >> shift;
        assert_eq!(signed, counts[i], "foot field {i}");
        signed as f32 / scale
    });
    assert_eq!(
        decoded,
        [counts[0] as f32 / 1024., 0.25, counts[2] as f32 / 2560.]
    );
}

#[test]
fn socket_offsets_round_once_before_the_face_extents() {
    let (body, _) = Walker::templates();
    // Blocks 1 and 3: hand .39 + .15. Block 8: torso .51 + .33.
    // Subtract the half-body origin, then half the local block height.
    // Faces 5 and 4 start at vertices 30 (bottom) and 24 (top).
    for (block, y, half) in [(1, 0.54_f32, 0.15), (3, 0.54, 0.15), (8, 0.84, 0.065)] {
        let bits = [30, 24].map(|i| body[36 * block + i].vertex.position[1].to_bits());
        assert_eq!(
            bits,
            [y - 0.5 - half, y - 0.5 + half].map(f32::to_bits),
            "block {block}"
        );
    }
}

#[test]
fn foot_words_round_then_saturate_each_axis() {
    assert_eq!(size_of::<Walker>(), 32);
    for (shift, bits, scale) in [(0, 10, 1024.), (10, 10, 1024.), (20, 12, 2560.)] {
        let limit = 1 << (bits - 1);
        for i in -limit - 1..=limit {
            for fraction in [-0.5, 0., 0.5] {
                let v = (f64::from(i) + fraction) / scale;
                let word = pack_foot(v, v, v);
                let value = ((word << (32 - shift - bits)) as i32 >> (32 - bits)) as f64;
                let clamped = v.clamp(f64::from(-limit) / scale, f64::from(limit - 1) / scale);
                assert!((value / scale - clamped).abs() <= 0.5 / scale + 1e-15);
            }
        }
    }
    assert_eq!(pack_foot(-0.5, 511. / 1024., -0.8), 0x8007_fe00);
    assert_eq!(pack_foot(1., -1., 1.), 0x7ff8_01ff);
}

#[test]
#[should_panic(expected = "invalid mesh finish byte 255")]
fn invalid_finish_cannot_enter_vertex_buffer() {
    Mesh::default().vertex(Vec3::ZERO, [128, 128, 128, 255]);
}

#[test]
fn only_deck_paint_over_the_opening_lifts_with_the_cap() {
    let mut session = crate::Session::default();
    for line in include_str!("../../../scenes/ridge.jsonl")
        .lines()
        .take(1)
        .chain(include_str!("../../../tests/terrain/layered-roads.jsonl").lines())
    {
        session
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    check_lifted_paint(&session.world, |p| p);
}

#[test]
fn turned_paint_splits_along_z_and_both_mouths_fit_the_chunk() {
    let mut session = crate::Session::default();
    let map = include_str!("../../../scenes/turned-ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    session.execute(serde_json::from_str(map).unwrap()).unwrap();
    // Reverse the upper stroke and remove the vertex inside the gap.
    session
        .execute(crate::Command::Road {
            id: "deck".into(),
            level: Some("ridge".into()),
            points: vec![[0., 9.25], [0., -9.25]],
            earthwork: None,
            deck: None,
        })
        .unwrap();
    check_lifted_paint(&session.world, |[x, y, z]| [z, y, x]);
    let ground = Mesh::ground(&session.world);
    let base = Mesh::base_ground(&session.world);
    for v in &ground.vertices[base.vertices.len()..] {
        assert!(
            ground.chunks[0].contains(v.position.into()),
            "{:?}",
            v.position
        );
    }
}

fn check_lifted_paint(world: &World, local: impl Fn([f32; 3]) -> [f32; 3]) {
    let mesh = Mesh::default().with_ribbons(&world.snapshot());
    let [cap] = &mesh.sections[..] else {
        panic!("expected one lifted strip")
    };
    assert_eq!((cap.id, cap.part), ("ridge", Part::Roof));
    let mut visible = Vec::new();
    for (i, &v) in mesh.indices.iter().enumerate() {
        let [x, y, z] = local(mesh.vertices[v as usize].position);
        if cap.range.contains(&i) {
            assert_eq!(y, 5.02);
        } else {
            assert!(y < 1. || x.abs() >= 2.5);
            visible.push([x, y, z]);
        }
    }
    for point in [[0., 0.02, 0.], [-9.25, 5.02, 0.], [9.25, 5.02, 0.]] {
        assert!(visible.contains(&point), "missing {point:?}");
    }
}

#[test]
fn disconnected_bases_keep_daylight_between_drawn_triangles() {
    // Project the actual f32 mesh, including the round road caps. Even
    // triangle bounding boxes from different bases must stay separated.
    fn boxes(mesh: &Mesh<'_>) -> Vec<(Vec2, Vec2)> {
        mesh.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|tri| {
                let [a, b, c] = tri.map(|i| {
                    let [x, _, z] = mesh.vertices[i as usize].position;
                    Vec2::new(x, z)
                });
                (a.min(b).min(c), a.max(b).max(c))
            })
            .collect()
    }
    let flat = crate::Span::new([0., 0.], [16., 8.], 3.5, 3.25, 3.);
    let stairs = crate::Span {
        stair_x: Some(-5.),
        ..flat
    };
    let terrace = crate::Terrace {
        edge_z: -10.,
        stair_x: 0.,
        steps: 10,
    };
    // A left face can round up by half the spacing below it;
    // the right face can round down by half the spacing above it.
    fn clears(end: f32, start: f32) -> bool {
        let gap = f64::from(start) - f64::from(end);
        let loss = (f64::from(end - end.next_down()) + f64::from(start.next_up() - start)) / 2.;
        0.5 - gap <= loss
    }
    let check = |first: Option<crate::Span>, center: [f64; 2], expected: bool| {
        let mut spans = std::collections::BTreeMap::new();
        let mut left = Mesh::default();
        if let Some(span) = first {
            spans.insert("a".into(), span);
            left.span("a", span, span.links());
        } else {
            left.terrace(terrace);
        }
        for stair_x in [None, Some(center[0] + 5.)] {
            let second = crate::Span {
                center,
                stair_x,
                ..flat
            };
            spans.insert("b".into(), second);
            let valid =
                crate::terrain::Spans::check(&spans, first.is_none().then_some(terrace)).is_ok();
            assert_eq!(valid, expected, "{first:?} to {second:?}");
            if valid {
                let mut right = Mesh::default();
                right.span("b", second, second.links());
                let right = boxes(&right);
                for (lo, hi) in boxes(&left) {
                    for &(min, max) in &right {
                        assert!(
                            (0..2)
                                .any(|axis| clears(hi[axis], min[axis])
                                    || clears(max[axis], lo[axis])),
                            "{first:?} to {second:?}: {lo}..{hi} vs {min}..{max}"
                        );
                    }
                }
            }
        }
    };
    for g in [0., 1e-9, 0.499999, 0.5, 0.500001] {
        for (first, center) in [
            // Rock faces and corners; facing mouth caps in X, Z and diagonally.
            (Some(flat), [16. + g, 0.]),
            (Some(flat), [10., 8. + g]),
            (Some(flat), [16. + g, 8. + g]),
            (Some(flat), [2. + g, 11.]),
            (Some(flat), [0., 12. + g]),
            (Some(flat), [2. + g, 12. + g]),
            (
                Some(crate::Span {
                    center: [9970., 0.],
                    ..flat
                }),
                [9986. + g, 0.],
            ),
            // Span flight ends at (-5,14); landing extends to z=16.
            (Some(stairs), [4.25 + g, 11.]),
            (Some(stairs), [4.25 + g, 18. + g]),
            (Some(stairs), [-3. + g, 21.]),
            (Some(stairs), [-5., 22. + g]),
            (Some(stairs), [-3. + g, 22. + g]),
            // Terrace flight ends at (0,-5); landing extends to z=-3.
            (None, [9.25 + g, -3.]),
            (None, [9.25 + g, -1. + g]),
            (None, [2. + g, 2.]),
            (None, [0., 3. + g]),
            (None, [2. + g, 3. + g]),
            (None, [20., -4. + g]),
        ] {
            check(first, center, g > 0.5);
        }
    }
    // Opposite sides of 8192 round the gap down to 0.49951171875 m.
    // Fractional faces and caps near zero catch double rounding.
    for (center, other) in [
        ([8183.50025, 0.], [8200.000251, 0.]),
        ([-7.9, 0.], [8.6000000001, 0.]),
        ([0., -5.7], [0., 6.8000000001]),
    ] {
        check(Some(crate::Span { center, ..flat }), other, true);
    }
}

#[test]
fn ridge_casts_match_drawn_rock_faces() {
    let mut shelf = crate::Span::new([7., -4.], [32., 10.], 5., 3.25, 5.);
    shelf.stair_x = Some(12.);
    let world = World {
        spans: crate::terrain::Spans::new([("shelf".into(), shelf)].into(), None).unwrap(),
        ..World::default()
    };
    let mesh = Mesh::ground(&world);
    assert_eq!(mesh.moving_vertices, 0);
    for paint in [
        [148, 135, 118, finish::ROCK],
        [148, 135, 118, finish::STONE],
        [211, 191, 151, finish::STONE],
    ] {
        assert!(mesh.vertices.iter().any(|v| v.paint == paint));
    }
    // Probe the mouth, side, ceiling and top away from road paint.
    for (at, delta) in [
        ([7., 1., 3.], -DVec3::Z),
        ([7., 1., -4.], DVec3::X),
        ([7., 1., -4.], DVec3::Y),
        ([9., 9., -2.], -DVec3::Y),
        ([15., 1., 3.], -DVec3::Z),
        ([12., 9., 4.8], -DVec3::Y), // eighth tread, y = 3.75
    ] {
        for half in [DVec3::ZERO, DVec3::splat(0.25)] {
            let cast = Cast {
                start: at.into(),
                delta,
                half,
                limit: 16.,
                along: glam::DVec2::X,
            };
            let drawn = mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .filter_map(|t| {
                    let points = t.map(|i| Vec3::from(mesh.vertices[i as usize].position));
                    cast.contact(Shape::Triangle(points))
                })
                .min_by(f64::total_cmp);
            // Triangle SAT expands by one nanometre; slab clipping is exact.
            let physical = world.land_hit(cast).map(|(t, _, _)| t);
            assert_eq!(physical.is_some(), drawn.is_some(), "{at:?}");
            if let Some((a, b)) = physical.zip(drawn) {
                assert!((a - b).abs() < 2e-9, "{at:?}: {a} vs {b}");
            }
        }
    }
}

#[test]
fn indexed_site_stream_preserves_every_corner_and_paint() {
    let generated = [(Landscape::Highlands, 20, 10), (Landscape::Street, 0, 0)].map(
        |(landscape, trees, rocks)| {
            let recipe = Recipe {
                seed: 73,
                landscape,
                homes: 4,
                trees,
                rocks,
                ..Recipe::default()
            };
            recipe.build().unwrap()
        },
    );
    // Every flue starts and stops with the light of its fire; at most
    // `share` of them draw from one.
    let burn_with_their_fires = |mesh: &Mesh, share: usize| {
        let flues = &mesh.blocks.flues;
        let fire = |f: &super::super::smoke::Flue| {
            let same = |l: &&Lit| l.lead == f.lit && l.light.hours == f.smoke.hours;
            mesh.blocks.lights.iter().find(same).map(|l| l.at)
        };
        assert!(flues.iter().all(|f| fire(f).is_some()));
        let shared = |f| flues.iter().filter(|g| fire(g) == fire(f)).count();
        assert_eq!(flues.iter().map(shared).max(), Some(share));
    };
    // A workshop's solids are instanced, so only its flues count here.
    let mut bakery = World::default();
    let kit = crate::kit::kit().unwrap();
    let kinds = kit.variants(crate::kit::shape("bakery"), crate::Side::East);
    let (_, site) = kinds.unwrap().swap_remove(0);
    bakery.place("bakery".into(), site).unwrap();
    let mut sites: Vec<_> = (bakery.sites.iter())
        .map(|(id, s)| (id.as_str(), s))
        .collect();
    burn_with_their_fires(&Mesh::sites(&mut sites), 4);
    for world in generated {
        let mut sites: Vec<_> = world.sites.iter().map(|(id, s)| (id.as_str(), s)).collect();
        let mesh = Mesh::sites(&mut sites);
        // Mesh::sites sorts the input before emitting sections. Compare
        // in that order: a kit site has two distinct Door ranges.
        // Pieces of a part placement are instanced, not streamed.
        let mut sources = sites.iter().flat_map(|(id, site)| {
            let model = &site.model;
            model.parts().enumerate().map(move |(k, (part, pieces))| {
                let base = model.sections.get(k).map(|s| s.range.start);
                let streamed = pieces.enumerate().filter(move |(j, _)| {
                    base.is_none_or(|b| placement_at(model, b + j).is_none())
                });
                (*id, part, streamed.map(|(_, piece)| piece))
            })
        });
        let placements: usize = sites.iter().map(|(_, s)| s.model.placements.len()).sum();
        assert_eq!(mesh.blocks.placed.len(), placements);
        burn_with_their_fires(&mesh, 1);
        for section in &mesh.sections {
            let (id, part, source) = sources.next().unwrap();
            assert_eq!((id, part), (section.id, section.part));
            let mut corners = mesh.indices[section.range.clone()]
                .iter()
                .map(|&i| mesh.vertices[i as usize]);
            for (shape, paint) in source {
                let mut check = |p: Vec3| {
                    let actual = corners.next().unwrap();
                    assert_eq!(actual.paint, paint);
                    assert_eq!(actual.position, p.to_array());
                };
                match shape {
                    Shape::Triangle(points) => points.into_iter().for_each(check),
                    Shape::Block {
                        center,
                        axes: [x, y, z],
                    } => {
                        // Expand the six faces independently, as before indexing.
                        for (u, v, axis) in [(x, y, z), (z, y, x), (x, z, y)] {
                            for o in [center + axis, center - axis] {
                                for p in [
                                    o - u - v,
                                    o + u - v,
                                    o + u + v,
                                    o - u - v,
                                    o + u + v,
                                    o - u + v,
                                ] {
                                    check(p);
                                }
                            }
                        }
                    }
                }
            }
            assert!(corners.next().is_none());
        }
        assert!(sources.next().is_none());
    }
}

#[test]
fn terrain_shares_every_lattice_corner_across_tile_seams() {
    let world = Recipe {
        seed: 73,
        landscape: Landscape::Highlands,
        trees: 0,
        rocks: 0,
        homes: 0,
        ..Recipe::default()
    }
    .build()
    .unwrap();
    let mesh = Mesh::ground(&world);
    let field = world.relief.as_ref().unwrap();
    let mut seen = std::collections::BTreeMap::new();
    // The base plane occupies the first two triangles.
    let mut stream = mesh.indices[6..].iter();
    for p in field.grid.triangles(&[]).flatten() {
        let index = *stream.next().unwrap();
        let v = mesh.vertices[index as usize];
        assert_eq!(v.position, p.to_array());
        assert_eq!(v.paint[3], finish::SCREE);
        assert_eq!(
            *seen.entry((p.x as i32, p.z as i32)).or_insert(index),
            index
        );
    }
    assert!(seen.len() > 3000);
    // No other relief vertices precede the road.
    assert_eq!(
        mesh.vertices
            .iter()
            .filter(|v| v.paint[3] == finish::SCREE)
            .count(),
        seen.len()
    );
}

#[test]
fn clipped_picker_matches_exhaustive_site_triangles() {
    let recipe = Recipe {
        seed: 73,
        landscape: Landscape::Hillside,
        ..Recipe::default()
    };
    let world = recipe.build().unwrap();
    let mut reference = recipe.build().unwrap();
    // Keep the triangle and cutaway tests identical, but force every
    // assembly through them on the reference path.
    for site in reference.sites.values_mut() {
        // Disable spatial pruning without changing the camera height range.
        let bounds = &mut Arc::get_mut(&mut site.model).unwrap().bounds;
        bounds[0] = DVec3::NEG_INFINITY;
        bounds[1].x = f64::INFINITY;
        bounds[1].z = f64::INFINITY;
    }
    let mut hits = 0;
    for (yaw, tilt, span) in [
        (0., 30., 32.),
        (64., 48., 48.),
        (90., 80., 18.),
        (247., 35., 34.),
    ] {
        let camera = Camera {
            yaw,
            tilt: Some(tilt),
            span,
            ..Camera::default()
        }
        .resolve()
        .unwrap();
        for y in 0..6 {
            for x in 0..10 {
                let pixel = Vec2::new(48. + x as f32 * 96., 50. + y as f32 * 100.);
                let cutaway = (x % 2 == 0).then_some("mill");
                let (_, ray, _, _) = camera.terrain(&world, pixel, cutaway);
                let pick = |w| Mesh::pick(w, ray, cutaway);
                let expected = pick(&reference);
                hits += usize::from(expected.is_some());
                assert_eq!(pick(&world), expected, "{camera:?} at {pixel}");
            }
        }
    }
    assert!(hits > 30 && hits < 210);
}

#[test]
fn turning_wheels_keep_their_phase_read_local_water_and_pick_as_drawn() {
    let world = super::super::tests::load("river");
    let mill = &world.sites["plot2"];
    let rotor = &mill.model.rotors[0];
    // A wet region lattice that ends short of the wheel: the paddles
    // read no water there instead of sampling past its edge.
    let wet = crate::terrain::Sample {
        depth: 0.5,
        current: glam::Vec2::X,
        wetness: 1.,
        discharge_lps: 900.,
    };
    let grid = crate::terrain::Lattice::with_water(
        DVec2::splat(-16.),
        16,
        0,
        vec![0.; 17 * 17],
        Some(vec![wet; 17 * 17]),
    );
    assert!(grid.water_within(rotor.bottom()).is_none());
    let sites = [("plot2".to_owned(), mill.clone())].into();
    super::super::buffers::RegionMeshes::prepare(&grid, &sites);

    // A new rate continues from the angle shown at the change, a
    // stopped wheel holds its pose, and the clock wraps seamlessly.
    let mut at_rest = Mesh::sites(&mut [("plot2", mill)]).blocks.placed;
    at_rest.retain(|(_, t)| t.turns());
    assert_eq!(at_rest.len(), rotor.pieces.len());
    let with_rate = |rate: f32| {
        let mut pieces = at_rest.clone();
        for (_, t) in &mut pieces {
            t.spin[3] = wrapped_rate(rate);
        }
        pieces
    };
    let poses =
        |p: &[(crate::kit::parts::PartId, Placed)]| p.iter().map(|(_, t)| *t).collect::<Vec<_>>();
    let slow = with_rate(0.4);
    let mut fast = with_rate(0.6);
    carry(&mut fast, &poses(&slow), 5.);
    let mut stopped = with_rate(0.);
    carry(&mut stopped, &poses(&fast), 9.);
    let [slow, fast, stopped] = [slow, fast, stopped].map(|p| poses(&p));
    let period = super::super::MOTION_PERIOD as f32;
    let same = |a: f32, b: f32| (a - b).abs().min(TAU - (a - b).abs()) < 1e-3;
    for ((s, f), x) in slow.iter().zip(&fast).zip(&stopped) {
        assert!(
            same(s.angle(5.), f.angle(5.)),
            "{} {}",
            s.angle(5.),
            f.angle(5.)
        );
        assert!(same(f.angle(9.), x.angle(9.)) && same(x.angle(9.), x.angle(300.)));
        assert!(same(f.angle(5.), f.angle(5. + period)));
    }

    // Cast along the axle onto a paddle turned to any angle: the pick
    // lands on the mill wherever the wheel is drawn.
    let hub = rotor.hub.as_dvec3();
    let axle = rotor.axle.as_dvec3();
    let outer = mill.model.pieces[rotor.pieces.clone()]
        .iter()
        .filter_map(|(s, _)| match s {
            Shape::Block { center, .. } => Some(center.as_dvec3()),
            Shape::Triangle(_) => None,
        })
        .max_by(|a, b| (*a - hub).length().total_cmp(&(*b - hub).length()))
        .unwrap();
    for step in 1..12 {
        let turned = glam::DQuat::from_axis_angle(axle, f64::from(step) * 0.29) * (outer - hub);
        let at = hub + turned;
        let cast = Cast::segment(at + axle * 3., at, DVec3::ZERO);
        let id = "plot2".to_owned();
        assert_eq!(
            Mesh::pick_sites([(&id, mill)].into_iter(), cast, None),
            Some((id.clone(), Part::Wall)),
            "step {step}"
        );
    }

    // Look just beyond the wheel at the far bank. Its location
    // follows the axle, not the orientation of the generated street.
    let outward = rotor.axle;
    let bank = rotor.hub + outward * 2.;
    let camera = Camera {
        target: [bank.x, bank.z],
        target_y: 0.,
        yaw: outward.x.atan2(outward.z).to_degrees(),
        tilt: Some(30.),
        span: 6.,
        size: [916, 740],
    }
    .resolve()
    .unwrap();
    let (_, cast, _, _) = camera.terrain(&world, glam::Vec2::new(458., 370.), None);
    let id = "plot2".to_owned();
    assert_eq!(
        Mesh::pick_sites([(&id, mill)].into_iter(), cast, None),
        None
    );
}
