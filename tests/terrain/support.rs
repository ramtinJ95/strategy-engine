//! Check both admission and refusal, independently of the support geometry.
use super::{hillside, one_span, reject, ridge, send, stepped_forecast, trip};
use glam::{DVec2, Vec3Swizzles};
use serde_json::{Value, json};
use strategy_engine::{Command, Motion, MotionStatus, Part, Route, Session, Waypoint, World};

fn beside_relief(seed: u32, height: f64) -> Value {
    // Keep the second tread beside the same patch of sloping ground.
    let z = if height == 3.5 { -7.24 } else { -11.24 };
    json!({"op":"map","plan":{"sites":{},"relief":{"seed":seed,"peak":16,"half_pass":10},
        "spans":{"bridge":{"center":[0,z],"size":[20,8],"height":height,
            "clear_height":3.25,"opening_width":3,"stair_x":8.75}}}})
}

#[test]
fn a_relief_hit_cannot_support_a_cleared_span_shoulder() {
    let relief = json!({"seed":138764,"peak":16,"half_pass":18});
    let mut bare = Session::default();
    send(&mut bare, json!({"op":"relief","plan":relief}));
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"map","plan":{"sites":{},"relief":relief,"spans":{
            "bridge":{"center":[0,0],"size":[36,8],"height":3.5,"clear_height":3.25,"opening_width":3}
        }}}),
    );
    let points = vec![[-19., 0.], [-19.5, 0.]];
    let profile =
        Motion::forecast(&bare.world, Route::Points(points.clone()), 2., 2., 1.8).unwrap();
    assert!(
        matches!(&profile.status, MotionStatus::Blocked { hit } if hit.part == Part::Relief && hit.distance == 0.)
    );
    assert!(profile.position.y - profile.size.y * 0.5 > 3.5);
    assert!(!sample(&s.world, &profile, "ground", None, 0.).0);
    let mut cmd = trip(json!({"points":points}), 2.);
    reject(&mut s, cmd.clone(), "full-width support");
    cmd["op"] = json!("forecast");
    reject(&mut s, cmd, "full-width support");
}

#[test]
fn the_body_can_clear_a_second_tread_from_the_slope() {
    let mut s = Session::default();
    for rise in [3.5, 5.] {
        send(&mut s, beside_relief(3, rise));
        reject(
            &mut s,
            json!({"op":"surface","at":[9.96,6.01],"level":"ground"}),
            "solid rock or stairs",
        );
        for x in [10.15, 10.2] {
            let points = [[10.26, 6.01], [x, 6.01]];
            for route in [
                json!({"points":points}),
                json!({"on":{"level":"ground","points":points}}),
                json!({"via":points.map(|at|json!({"at":at,"level":"ground"}))}),
            ] {
                for width in [0.4, 0.48, 0.49] {
                    for height in [0.5, 1.8, 3.] {
                        for op in ["travel", "forecast"] {
                            reject(
                                &mut s,
                                json!({"op":op,"route":route,"speed":2,"width":width,"height":height}),
                                "full-width support",
                            );
                        }
                    }
                }
            }
        }
        assert!(s.motion().is_none());
    }
}

#[test]
fn stop_at_the_tall_side_even_when_the_continuation_would_overhang() {
    let mut hill = hillside();
    let mut ridge = ridge();
    let normal = 1.1200000071525573;
    let d = 1.4500000000000002;
    // Main's full forecasts. The span adds the two surface IDs.
    for (points, width, height, y, tick, distance, x, z) in [
        ([[5., 4.3], [3.4, 4.3]], 0.6, 1.8, normal, 44, d, 3.55, 4.3),
        ([[5., 4.3], [3.55, 4.3]], 0.6, 1.8, normal, 44, d, 3.55, 4.3),
        ([[6., 3.8], [4., 3.8]], 2., 1.8, normal, 53, 1.75, 4.25, 3.8),
        (
            [[4.531, 0.473], [3.155, 6.92]],
            1.891,
            2.744,
            1.5920000071525575,
            49,
            1.6073293906952084,
            4.1955,
            2.044924781976743,
        ),
        (
            [[-4., 19.3], [-5.6, 19.3]],
            0.6,
            1.8,
            normal,
            44,
            d,
            -5.45,
            19.3,
        ),
        (
            [[-4., 18.8], [-5.6, 18.8]],
            2.,
            1.8,
            normal,
            23,
            0.75,
            -4.75,
            18.8,
        ),
    ] {
        let mut expected = json!({
            "result":"forecast", "tick":tick, "speed":2., "size":[width,height,width],
            "points":points.map(|[x,z]| [x,y,z]), "position":[x,y,z],
            "distance":distance, "status":"blocked",
            "hit":{"site":"$terrain","part":"stairs","position":[x,y,z],"distance":distance}
        });
        let s = if x < 0. {
            expected["level"] = json!("ground");
            expected["hit"]["level"] = json!("ridge");
            &mut ridge
        } else {
            &mut hill
        };
        let mut cmd = trip(json!({"points":points}), width);
        cmd["height"] = json!(height);
        assert_eq!(stepped_forecast(s, cmd, 60), expected);
    }
    // A bend beyond the stop is no more reachable than a straight tail.
    for points in [
        json!([[-2, 1], [5, 1]]),
        json!([[5, 0], [3.4, 0], [3.4, 5.1]]),
    ] {
        let mut cmd = trip(json!({"points":points}), 0.6);
        cmd["op"] = json!("forecast");
        assert_eq!(send(&mut hill, cmd)["hit"]["part"], "stairs");
    }
}

#[test]
fn grazing_a_corner_stops_before_the_unchecked_tail() {
    let mut hill = hillside();
    let mut ridge = ridge();
    for (s, route, ticks, tick, site, part, x, z) in [
        (
            &mut hill,
            json!({"points":[[4.95,4.2],[3.34,4.89],[0.,4.89]]}),
            600,
            46,
            "$terrain",
            "stairs",
            3.55,
            4.8,
        ),
        (
            &mut ridge,
            json!({"points":[[-4.4,19.35],[-5.66,19.89],[-9.,19.89]]}),
            600,
            35,
            "$terrain",
            "stairs",
            -5.45,
            19.8,
        ),
    ] {
        let stop = stepped_forecast(s, trip(route, 0.6), ticks);
        assert_eq!(stop["tick"], tick);
        assert_eq!(stop["hit"]["site"], site);
        assert_eq!(stop["hit"]["part"], part);
        assert_eq!(stop["position"][0], x);
        assert_eq!(stop["position"][2], z);
    }

    // Both final points would leave a shoulder hanging over the upper rim.
    let on = json!({"on":{"level":"ridge","points":[
        [9.511111190577383,2.0000000844465027],[12.061111190577382,3.3500000844465028],
        [13.,5.99],[17.99,5.99]]}});
    let stop = stepped_forecast(&mut ridge, trip(on, 0.6), 1200);
    assert_eq!(stop["tick"], 56);
    assert_eq!(stop["hit"]["site"], "east");
    assert_eq!(stop["hit"]["part"], "wall");
    assert_eq!(stop["level"], "ridge");
    assert_eq!(
        stop["position"],
        json!([11.144999917341636, 6.120000007152557, 2.864999998615814])
    );
}

#[test]
fn contact_is_not_penetration_even_at_spawn_or_a_toe_corner() {
    let mut s = hillside();
    let mut forecast = |points: [[f64; 2]; 2]| {
        let mut cmd = trip(json!({"points":points}), 0.5);
        cmd["op"] = json!("forecast");
        s.execute(serde_json::from_value(cmd).unwrap())
            .map(|r| serde_json::to_value(r).unwrap())
    };
    let touch = forecast([[3.5, 1.], [4., 1.]]).unwrap();
    assert_eq!(touch["tick"], 0);
    assert_eq!(touch["hit"]["part"], "stairs");
    for path in [[[0., 5.25], [5., 5.25]], [[0., 4.75], [1., 5.75]]] {
        assert_eq!(forecast(path).unwrap()["status"], "arrived");
    }
    // Both overlaps are far thinner than the sampling interval below.
    for path in [
        [[3.499999999, 1.], [4., 1.]],
        [[0., 4.74999999], [1., 5.74999999]],
    ] {
        assert!(forecast(path).unwrap_err().contains("full-width support"));
    }
}

#[test]
fn opening_a_door_makes_an_unsupported_later_leg_reachable() {
    let mut s = hillside();
    let mut plan = serde_json::to_value(&s.world).unwrap();
    plan["sites"]
        .as_object_mut()
        .unwrap()
        .retain(|id, _| id == "bakery");
    let route = json!({"points":[[-9.5,8],[-7.5,8],[4.5,5.15],[2,5.15]]});
    plan["sites"]["bakery"]["door_angle"] = json!(0);
    send(&mut s, json!({"op":"map","plan":plan}));
    send(&mut s, trip(route.clone(), 0.5));
    let stop = send(&mut s, json!({"op":"step","ticks":10}));
    assert_eq!(stop["hit"]["part"], "door");
    plan["sites"]["bakery"]["door_angle"] = json!(90);
    send(&mut s, json!({"op":"map","plan":plan}));
    assert!(s.motion().is_none());
    reject(&mut s, trip(route, 0.5), "full-width support");
}

fn kind(part: Option<Part>) -> Option<Part> {
    part.filter(|p| *p != Part::Relief)
}

// The bare map supplies just the centreline and facet splits: it has
// neither spans nor terrace, hence no full-width support check. Sweep
// against the real map and ask only surface_at about the reachable area.
fn sample(
    world: &World,
    profile: &Motion,
    level: &str,
    part: Option<Part>,
    rise: f64,
) -> (bool, Option<Part>) {
    let half = profile.size.x * 0.5;
    for pair in profile.points.windows(2) {
        let [a, b] = [pair[0], pair[1]].map(|mut p| {
            p.y += rise;
            p
        });
        let hit = world
            .sweep(a.into(), b.into(), profile.size.into())
            .unwrap();
        let end = hit.as_ref().map_or(b, |h| h.position);
        let shoulder = (b - a).xz().normalize().perp() * half;
        let offsets = [
            DVec2::ZERO,
            shoulder,
            -shoulder,
            DVec2::new(-half, -half),
            DVec2::new(-half, half),
            DVec2::new(half, -half),
            DVec2::new(half, half),
        ];
        // Check the exact endpoint and just before impact: the last
        // interval can contain an overhang thinner than the 5 mm stride.
        let n = (a.distance(end) / 0.005).ceil().max(1.) as u32;
        let samples = (0..n).map(|i| a.lerp(end, f64::from(i) / f64::from(n)));
        let before = (hit.is_some() && a != end).then(|| end.lerp(a, 1e-9));
        let supported = |p| {
            world
                .surface_at(p, Some(level))
                .is_ok_and(|s| s.level == level && kind(s.part) == part)
        };
        for at in samples.chain(before).chain([end]) {
            if offsets.iter().any(|offset| {
                let p = at.xz() + offset;
                if supported(p) {
                    return false;
                }
                // Only an edge can be excused, never a straddling box.
                if at != end || hit.is_none() || !supported(p.lerp(at.xz(), 1e-12)) {
                    return true;
                }
                // Ask how high this face rises, not which face won the
                // sweep. A flight is tallest at the north end of the
                // touched edge. Sample both sides of a shared riser:
                // surface_at assigns the line itself to the lower tread.
                let Ok(face) = world.surface_at(p, None) else {
                    return true;
                };
                let bottom = at.y - profile.size.y * 0.5;
                if face.elevation >= bottom {
                    return false;
                }
                if face.part != Some(Part::Stairs) {
                    return true;
                }
                let north = at.z - half;
                ![north, north.next_down()].into_iter().any(|z| {
                    world.surface_at(DVec2::new(p.x, z), None).is_ok_and(|s| {
                        s.level == face.level && s.part == face.part && s.elevation >= bottom
                    })
                })
            }) {
                return (false, None);
            }
        }
        if let Some(h) = hit {
            return (true, Some(h.part));
        }
    }
    (true, None)
}

#[test]
fn simultaneous_faces_keep_the_original_tick_zero_hit() {
    let mut hill = hillside();
    let mut bridge = ridge();
    let mut pair = neighbours(Some([7.35, -13.]), Some(0.6));
    for (s, points, part, owner) in [
        (&mut hill, [[3.55, -2.7], [4.55, -1.7]], "terrace", None),
        (
            &mut bridge,
            [[-5.45, 6.3], [-4.45, 7.3]],
            "span",
            Some("ridge"),
        ),
        (&mut pair, [[-0.95, -5.], [-0.95, -4.]], "stairs", Some("a")),
    ] {
        let stop = stepped_forecast(s, trip(json!({"points": points}), 0.6), 1);
        let [x, z] = points[0];
        let pos = json!([x, 1.1200000071525573, z]);
        let mut hit = json!({"site":"$terrain","part":part,"distance":0.,"position":pos});
        if let Some(level) = owner {
            hit["level"] = json!(level);
        }
        assert_eq!(stop["tick"], 0);
        assert_eq!(stop["status"], "blocked");
        assert_eq!(stop["distance"], 0.);
        assert_eq!(stop["position"], pos);
        assert_eq!(stop["hit"], hit);
    }
}

// Flight a has its east edge at -1.25, its last riser at 0.5 and toe at 1.
fn neighbours(center: Option<[f64; 2]>, stairs: Option<f64>) -> Session {
    let mut map = json!({"op":"map","plan":{"sites":{},"spans":{"a":{
        "center":[-9.25,-13],"size":[16,8],"height":3.5,"clear_height":3.25,
        "opening_width":3,"stair_x":-2.5
    }}}});
    if let Some(center) = center {
        let mut b = map["plan"]["spans"]["a"].clone();
        b["center"] = json!(center);
        b["stair_x"] = json!(stairs);
        map["plan"]["spans"]["b"] = b;
    }
    let mut s = Session::default();
    send(&mut s, map);
    s
}

// The raw sweep fixes the point being tested even for refused routes.
fn check_corner(
    s: &mut Session,
    points: [[f64; 2]; 2],
    width: f64,
    at: [f64; 2],
    obstacle: Option<Part>,
    supported: bool,
) {
    let profile = Motion::forecast(
        &World::default(),
        Route::Points(points.to_vec()),
        2.,
        width,
        1.8,
    )
    .unwrap();
    let hit = s
        .world
        .sweep(
            profile.points[0].into(),
            profile.points[1].into(),
            profile.size.into(),
        )
        .unwrap();
    assert_eq!(hit.as_ref().map(|h| h.part), obstacle, "{points:?}");
    if let Some(h) = &hit {
        assert_eq!(h.position.xz(), DVec2::from(at));
        assert_eq!(h.distance == 0., points[0] == at);
    }
    assert_eq!(
        sample(&s.world, &profile, "ground", None, 0.).0,
        supported,
        "{points:?}"
    );
    let mut cmd = trip(json!({"points":points}), width);
    if supported {
        let stop = stepped_forecast(s, cmd, 300);
        assert_eq!(stop["tick"] == 0, points[0] == at);
        assert_eq!(stop["hit"], json!(hit));
    } else {
        reject(s, cmd.clone(), "full-width support");
        cmd["op"] = json!("forecast");
        reject(s, cmd, "full-width support");
    }
}

#[test]
fn low_tread_edge_is_unsupported_at_spawn_stop_and_free_endpoint() {
    let mut pair = neighbours(Some([7.5, -3.25]), None);
    let (a, edge, b) = ([-0.5, 1.5], [-0.75, 1.25], [-1., 1.]);
    for points in [[a, b], [edge, b]] {
        check_corner(&mut pair, points, 1., edge, Some(Part::Span), false);
    }
    check_corner(
        &mut neighbours(None, None),
        [a, edge],
        1.,
        edge,
        None,
        false,
    );
}

#[test]
fn seeded_exact_corners_check_every_face_at_spawn_and_after_approach() {
    let mut hill = hillside();
    let mut bridge = ridge();
    let mut seed = 7521_u32;
    // Dyadic widths and offsets keep both entry times exactly equal.
    let mut draw = |n: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from((seed >> 8) % n)
    };
    for _ in 0..32 {
        let width = (13. + draw(18)) / 16.;
        let half = width * 0.5;
        let dx = (1. + draw(11)) / 32.;
        let dz = (1. + draw(11)) / 32.;
        let z = (17. + draw(15)) / 32.;
        let mut low = neighbours(Some([7.5, z - 4.]), None);
        for (s, x, z, part, supported) in [
            (&mut hill, 3.25, -3., Part::Terrace, true),
            (&mut bridge, -5.75, 6., Part::Span, true),
            (&mut low, -1.25, z, Part::Span, false),
        ] {
            let [x, z] = [x + half, z + half];
            let at = [x, z];
            for path in [[at, [x + dx, z + dz]], [[x + dx, z + dz], [x - dx, z - dz]]] {
                check_corner(s, path, width, at, Some(part), supported);
            }
        }

        // Fit exactly between two parallel flights. Approaching along
        // the gap hits both risers together, but crosses both cleared
        // tread edges first. Starting at the hit itself crosses neither.
        let mut pair = neighbours(Some([6.75 + width, -13.]), Some(width));
        let x = -1.25 + half;
        let at = [x, 0.5 + half];
        let inside = [x, -1. - draw(96) / 16.];
        for start in [inside, at] {
            check_corner(
                &mut pair,
                [start, [x, -8.]],
                width,
                start,
                Some(Part::Stairs),
                true,
            );
        }
        check_corner(
            &mut pair,
            [[x, 1. + half + dz], inside],
            width,
            at,
            Some(Part::Stairs),
            false,
        );
    }
}

#[test]
fn a_basin_cannot_make_a_low_tread_into_support_at_spawn() {
    let mut s = hillside();
    let points = [[4.25, 5.6], [4.25, 6.5]];
    for post in [false, true] {
        if post {
            send(
                &mut s,
                json!({"op":"site","id":"post","center":[6.25,5.6],"size":[2.,2.]}),
            );
        }
        check_corner(
            &mut s,
            points,
            2.,
            points[0],
            post.then_some(Part::Basin),
            false,
        );
    }
}

#[test]
fn oracle_distinguishes_spawn_contact_and_the_last_millimetres_before_a_stop() {
    let s = hillside();
    let raw =
        |points| Motion::forecast(&World::default(), Route::Points(points), 2., 0.6, 1.8).unwrap();
    for (x, supported) in [(3.55, true), (3.549, false)] {
        let profile = raw(vec![[x, 1.], [4., 1.]]);
        assert_eq!(sample(&s.world, &profile, "ground", None, 0.).0, supported);
    }
    // The west edge crosses the bottom tread at [3.55,4.802] and
    // the next tread stops the body at [3.548,4.8], 2.83 mm later.
    let points = vec![[4.55, 5.802], [3.4, 4.652]];
    let profile = raw(points.clone());
    let hit = s
        .world
        .sweep(
            profile.points[0].into(),
            profile.points[1].into(),
            profile.size.into(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(hit.part, Part::Stairs);
    assert!((hit.position.xz() - DVec2::new(3.548, 4.8)).length() < 1e-12);
    assert!(!sample(&s.world, &profile, "ground", None, 0.).0);
    assert!(
        Motion::forecast(&s.world, Route::Points(points), 2., 0.6, 1.8)
            .unwrap_err()
            .contains("full-width support")
    );
}

fn compare(name: &str, mut s: Session, bare: &World, patches: &[(&str, [f64; 2])]) {
    let mut seed = 641_u32;
    let mut rand = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / f64::from(u32::MAX)
    };
    let (mut started, mut refused, mut sides) = (0, 0, 0);
    for i in 0..180 {
        let (level, [x, z]) = patches[i % patches.len()];
        // Choose only valid, unambiguous (for points) same-surface
        // waypoints: a missing landing is a separate admission rule.
        let form = (i / patches.len()) % 6;
        let (points, part, rise) = (0..1000)
            .find_map(|_| {
                let points: Vec<_> = (0..2 + form % 2)
                    .map(|_| [x + 4. * rand() - 2., z + 4. * rand() - 2.])
                    .collect();
                let query = |at: [f64; 2]| {
                    s.world
                        .surface_at(at.into(), (form >= 2).then_some(level))
                        .ok()
                };
                let start = query(points[0])?;
                let part = kind(start.part);
                if part == Some(Part::Stairs)
                    || !points.iter().all(|&p| {
                        query(p).is_some_and(|q| q.level == level && kind(q.part) == part)
                    })
                {
                    return None;
                }
                Some((
                    points,
                    part,
                    if part.is_none() { 0. } else { start.elevation },
                ))
            })
            .expect("patch must contain walkable terrain");
        let width = 0.1 + 1.9 * rand();
        let height = 0.5 + 2.5 * rand();
        let profile =
            Motion::forecast(bare, Route::Points(points.clone()), 2., width, height).unwrap();
        let (supported, stop) = sample(&s.world, &profile, level, part, rise);
        let route = match form / 2 {
            0 => Route::Points(points),
            1 => Route::On {
                level: level.into(),
                points,
            },
            _ => Route::Via(
                points
                    .into_iter()
                    .map(|at| Waypoint {
                        at,
                        level: Some(level.into()),
                    })
                    .collect(),
            ),
        };
        let forecast = Motion::forecast(&s.world, route.clone(), 2., width, height);
        let travel = s
            .execute(Command::Travel {
                route: route.clone(),
                speed: 2.,
                width,
                height,
            })
            .map(|_| ());
        let case =
            || format!("{name} {route:?} w={width} h={height} expected supported={supported}");
        for result in [forecast.as_ref().map(|_| ()), travel.as_ref().map(|_| ())] {
            assert_eq!(result.is_ok(), supported, "{}: {result:?}", case());
            if let Err(e) = result {
                assert!(e.contains("full-width support"), "{}: {e}", case());
            }
        }
        if !supported {
            refused += 1;
            continue;
        }
        started += 1;
        s.execute(Command::Step { ticks: 3600 }).unwrap();
        let expected = forecast.unwrap();
        let stepped = s.motion().unwrap();
        assert_eq!(
            serde_json::to_value(stepped).unwrap(),
            serde_json::to_value(&expected).unwrap(),
            "{}",
            case()
        );
        let actual = match &stepped.status {
            MotionStatus::Blocked { hit } => Some(hit.part),
            MotionStatus::Arrived => None,
            MotionStatus::Moving => panic!("{}", case()),
        };
        assert_eq!(actual, stop, "{}", case());
        if matches!(stop, Some(Part::Stairs | Part::Terrace | Part::Span)) {
            sides += 1;
        }
    }
    eprintln!("{name}: started {started}, refused {refused}, blocked at side/cliff {sides}");
    assert!(started > 0 && refused > 0 && sides > 0, "{name}");
}

fn layouts(mut compare: impl FnMut(&str, Session, &World, &[(&str, [f64; 2])])) {
    let flat = World::default();
    compare(
        "hillside",
        hillside(),
        &flat,
        &[
            ("ground", [3.7, 4.]),
            ("ground", [4., -2.]),
            ("ground", [3.6, 0.]),
        ],
    );
    compare(
        "ridge",
        ridge(),
        &flat,
        &[
            ("ground", [-5., 19.]),
            ("ground", [-5., 11.]),
            ("ridge", [-6., 5.]),
            ("ground", [2., 6.]),
        ],
    );
    let mut spans = Session::default();
    send(
        &mut spans,
        serde_json::from_str(
            include_str!("../../scenes/spans.jsonl")
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap(),
    );
    compare(
        "spans",
        spans,
        &flat,
        &[
            ("ground", [-10., 4.5]),
            ("chalk", [-13., 3.]),
            ("ground", [7., 5.]),
            ("basalt", [18., 1.]),
        ],
    );
    let mut terrace = Session::default();
    let mut map = one_span();
    map["plan"]["terrace"] = json!({"edge_z":-8,"stair_x":16,"steps":12});
    send(&mut terrace, map);
    compare(
        "terrace + span",
        terrace,
        &flat,
        &[
            ("ground", [18., -3.]),
            ("ground", [14., -7.]),
            ("high", [7., 3.]),
            ("ground", [2., -5.]),
        ],
    );
    for seed in [3, 73, 109] {
        for rise in [3.5, 5.] {
            let map = beside_relief(seed, rise);
            let mut bare = Session::default();
            send(
                &mut bare,
                json!({"op":"relief","plan":map["plan"]["relief"]}),
            );
            let mut s = Session::default();
            send(&mut s, map);
            compare(
                &format!("relief {seed} + {rise}m"),
                s,
                &bare.world,
                &[
                    ("ground", [10., 6.]),
                    ("ground", [10., 4.]),
                    ("ground", [7., 4.]),
                ],
            );
        }
    }
}

#[test]
fn refusal_matches_public_surface_samples_up_to_the_raw_sweep_stop() {
    layouts(compare);
}

#[test]
fn full_segment_contacts_survive_steps_at_seeded_grazing_angles() {
    use Part::{Basin, Span, Stairs, Terrace, Trunk, Wall};
    let mut seed = 5081_u32;
    let mut rand = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / f64::from(u32::MAX)
    };
    let mut graze = |name: &str, mut s: Session| {
        // Centre positions for a 0.6 m body grazing a specific corner
        // (0.12 m on the steep east flank to avoid striking the slope).
        // Cliffs meet stair sides; the rim is the outside corner of a
        // solid shoulder. Sites use measured sweep faces.
        type Target = (Part, [f64; 2], [f64; 2], f64);
        let targets: &[Target] = match name {
            "fountain" => &[(Basin, [-2.199999999, 8.800000001], [-1., 1.], 0.6)],
            "hillside" => &[
                (Stairs, [3.55, 4.8], [-1., 1.], 0.6),
                (Terrace, [3.55, -2.7], [-1., -1.], 0.6),
            ],
            "ridge" => &[
                (Stairs, [-5.45, 19.8], [-1., 1.], 0.6),
                (Wall, [11.144999917341636, 2.864999998615814], [1., 1.], 0.6),
                (
                    Trunk,
                    [11.559999991463258, 11.059999991463258],
                    [-1., 1.],
                    0.6,
                ),
            ],
            "spans" => &[
                (Span, [-2.7, 4.3], [-1., 1.], 0.6),
                (Span, [2.7, 4.3], [1., 1.], 0.6),
            ],
            "terrace + span" => &[
                (Stairs, [17.55, -2.2], [-1., 1.], 0.6),
                (Terrace, [17.55, -7.7], [-1., -1.], 0.6),
                (Span, [8.3, 4.3], [-1., 1.], 0.6),
            ],
            _ => &[
                (Stairs, [7.2, 6.56], [1., 1.], 0.6),
                (Stairs, [10.06, 5.82], [-1., 1.], 0.12),
            ],
        };
        let (mut blocked, mut arrived, mut refused) = (0, 0, 0);
        for &(part, corner, direction, width) in targets {
            let at = DVec2::from(corner);
            let mut hits = 0;
            for i in 0..60 {
                let ray = DVec2::from(direction) * DVec2::new(1., 0.35 + 0.33 * rand());
                // Include one-ulp neighbours of the measured face on
                // both sides, independently of the movement speed.
                let mut through = at;
                through.y = match i / 3 % 3 {
                    0 => at.y,
                    1 => at.y.next_down(),
                    _ => at.y.next_up(),
                };
                let a = through - ray * (0.25 + 0.95 * rand());
                let b = through + ray * width * (0.08 + 0.36 * rand());
                let points = vec![a.into(), b.into()];
                let route = if part == Wall {
                    Route::On {
                        level: "ridge".into(),
                        points,
                    }
                } else {
                    Route::Points(points)
                };
                let height = if part == Trunk { 0.5 } else { 1.8 };
                let speed = [0.75, 2., 120.][i % 3];
                let forecast = Motion::forecast(&s.world, route.clone(), speed, width, height);
                let travel = s
                    .execute(Command::Travel {
                        route,
                        speed,
                        width,
                        height,
                    })
                    .map(|_| ());
                // Rounding on either side of the corner can turn a graze
                // into a miss, or expose an unsupported tread behind it.
                let expected = match forecast {
                    Ok(m) => {
                        travel.unwrap();
                        m
                    }
                    Err(e) => {
                        assert!(e.contains("full-width support"), "{name} {part:?}: {e}");
                        assert_eq!(travel.unwrap_err(), e);
                        refused += 1;
                        continue;
                    }
                };
                for ticks in [1, 11, 600] {
                    s.execute(Command::Step { ticks }).unwrap();
                }
                let actual = s.motion().unwrap();
                assert_eq!(
                    serde_json::to_value(actual).unwrap(),
                    serde_json::to_value(&expected).unwrap(),
                    "{name} {part:?} {a} -> {b}, speed {speed}"
                );
                match &actual.status {
                    MotionStatus::Blocked { hit } => {
                        blocked += 1;
                        if hit.part == part && hit.position.xz().distance(at) < 1e-10 {
                            hits += 1;
                        }
                    }
                    MotionStatus::Arrived => arrived += 1,
                    MotionStatus::Moving => unreachable!(),
                }
            }
            assert!(hits > 0, "{name}: no {part:?} contacts at {at}");
        }
        eprintln!("{name} grazing: blocked {blocked}, arrived {arrived}, refused {refused}");
    };
    layouts(|name, s, _, _| graze(name, s));
    // Append the basin without changing any of the existing seeded rays.
    graze("fountain", hillside());
}
