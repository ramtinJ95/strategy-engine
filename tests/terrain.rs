use serde_json::{Value, json};
use strategy_engine::{Command, Session};

fn hillside() -> Session {
    let mut s = Session::default();
    s.execute(Command::Map {
        plan: serde_json::from_str(include_str!("../scenes/hillside.json")).unwrap(),
    })
    .unwrap();
    s
}

fn send(s: &mut Session, input: Value) -> Value {
    serde_json::to_value(s.execute(serde_json::from_value(input).unwrap()).unwrap()).unwrap()
}

fn trip(route: Value, width: f64) -> Value {
    json!({"op":"travel","route":route,"speed":2,"width":width,"height":1.8})
}

fn near(v: &Value, n: f64) {
    assert!((v.as_f64().unwrap() - n).abs() < 0.0001, "{v} != {n}");
}

const RIDGE: &str = include_str!("../scenes/ridge.jsonl");

fn ridge() -> Session {
    let mut s = Session::default();
    for line in RIDGE.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

fn reject(s: &mut Session, input: Value, reason: &str) {
    let err = s
        .execute(serde_json::from_value(input.clone()).unwrap())
        .unwrap_err();
    assert!(err.contains(reason), "{input}: {err}");
}

#[test]
fn the_foot_belongs_to_ground_and_the_top_landing_to_the_shelf() {
    for (mut s, x, edge, toe, part, height) in [
        (ridge(), -7., 6., 20., "span", 5.),
        (hillside(), 2., -3., 5., "terrace", 2.88),
    ] {
        let surface = |s: &mut Session, z| send(s, json!({"op":"surface","at":[x,z]}));
        let top = surface(&mut s, edge);
        assert_eq!(top["part"], part);
        near(&top["elevation"], height);
        assert_eq!(surface(&mut s, edge + 0.001)["part"], "stairs");
        let last = surface(&mut s, toe - 0.001);
        assert_eq!(last["part"], "stairs");
        near(
            &surface(&mut s, toe - 0.5)["elevation"],
            last["elevation"].as_f64().unwrap(),
        );
        let foot = surface(&mut s, toe);
        near(&foot["elevation"], 0.);
        assert!(foot["part"].is_null());
        assert_eq!(
            send(
                &mut s,
                json!({"op":"surface","at":[x,toe],"level":"ground"})
            ),
            foot
        );
        if part == "span" {
            assert_eq!(foot["level"], "ground");
            reject(
                &mut s,
                json!({"op":"surface","at":[x,toe],"level":"ridge"}),
                "outside span",
            );
        } else {
            assert!(foot.get("level").is_none());
        }
    }
}

#[test]
fn custom_routes_cannot_use_tread_edges_or_overhang_the_rim() {
    let mut s = ridge();
    for points in [
        [[-5.75, 6.5], [17., 6.]],
        [[-17., 6.], [-8.25, 6.5]],
        [[-8.25, 5.], [-8.25, 6.5]],
        [[-5.75, 6.49], [17., 5.]],
        [[4., 5.71], [9., 5.71]],
        [[17.71, -4.], [17.71, 4.]],
    ] {
        for route in [
            json!({"points":points}),
            json!({"on":{"level":"ridge","points":points}}),
        ] {
            let mut cmd = trip(route, 0.6);
            reject(&mut s, cmd.clone(), "full-width support");
            cmd["op"] = json!("forecast");
            reject(&mut s, cmd, "full-width support");
        }
    }
    // The last tread is lower than body clearance. A shoulder brushing
    // its side cannot rely on the obstacle sweep to keep it on ground.
    reject(
        &mut s,
        trip(json!({"points":[[-5.5,19.8],[-5.5,21]]}), 0.5),
        "full-width support",
    );
    send(&mut s, trip(json!({"points":[[4,5.7],[9,5.7]]}), 0.6));
    let mut s = hillside();
    for points in [
        [[0.75, -2.5], [-10., -3.]],
        [[3.25, -2.51], [10., -4.]],
        [[0.75, -4.], [0.75, -2.5]],
        [[4., -3.1], [6., -3.1]],
    ] {
        reject(
            &mut s,
            trip(json!({"points":points}), 0.6),
            "full-width support",
        );
    }
}

#[test]
fn lower_ground_walks_stop_at_the_terrace_wall_and_tall_stair_sides() {
    let mut s = hillside();
    // Exact hillside forecasts from 4d10bda, including tangency and
    // the tie between the cliff and the side of the flight.
    let y = 1.1200000071525573;
    for ([ax, az], [bx, bz], tick, distance, [x, z], part) in [
        ([5., 0.], [5., -2.8], 81, 2.7, [5., -2.7], "terrace"),
        (
            [5., 0.],
            [3.4, 0.],
            44,
            1.4500000000000002,
            [3.55, 0.],
            "stairs",
        ),
        (
            [5., 0.],
            [3.55, 0.],
            44,
            1.4500000000000002,
            [3.55, 0.],
            "stairs",
        ),
        (
            [5.25, -1.],
            [3.45, -2.8],
            73,
            2.4041630560342617,
            [3.55, -2.7],
            "terrace",
        ),
    ] {
        let mut cmd = trip(json!({"points":[[ax,az],[bx,bz]]}), 0.6);
        cmd["op"] = json!("forecast");
        assert_eq!(
            send(&mut s, cmd),
            json!({
                "result":"forecast", "tick":tick, "speed":2., "size":[0.6,1.8,0.6],
                "points":[[ax,y,az],[bx,y,bz]], "position":[x,y,z],
                "distance":distance, "status":"blocked",
                "hit":{"site":"$terrain","part":part,"position":[x,y,z],"distance":distance}
            })
        );
    }
    for z in [-3., -3.1] {
        reject(
            &mut s,
            trip(json!({"points":[[5,0],[5,z]]}), 0.6),
            "full-width support",
        );
    }
}

#[test]
fn lower_ground_routes_leave_solid_walls_to_the_sweep() {
    use glam::DVec2;
    use strategy_engine::{Motion, MotionStatus, Part, Route};
    let s = hillside();
    let mut seed = 641_u32;
    let mut rand = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / f64::from(u32::MAX)
    };
    let (mut stairs, mut cliff, mut low) = (0, 0, 0);
    for _ in 0..12000 {
        let width = 0.1 + 1.9 * rand();
        let a = DVec2::new(8. * rand() - 2., 10. * rand() - 3.);
        let b = DVec2::new(8. * rand() - 2., 10. * rand() - 3.);
        if [a, b].iter().any(|&p| s.world.surface(p).0 != 0.) {
            continue;
        }
        // Independent segment/rectangle test: project onto X, Z and the
        // leg normal. On hillside only the final 18 cm tread fits below
        // the body; higher steps and the cliff are physical obstacles.
        let crosses = |north: f64, pad: f64| {
            let extent = DVec2::new(1.25, (5. - north) / 2.) + pad;
            let offset = (a + b) / 2. - DVec2::new(2., (5. + north) / 2.);
            let arm = (b - a) / 2.;
            offset.abs().cmple(extent + arm.abs()).all()
                && arm.perp_dot(offset).abs() <= arm.perp().abs().dot(extent)
        };
        let route = Route::Points(vec![a.into(), b.into()]);
        let result = Motion::forecast(&s.world, route, 2., width, 1.8);
        if crosses(-3., 0.) || crosses(4.5, width / 2.) {
            assert!(result.unwrap_err().contains("full-width support"));
            if !crosses(-3., 0.) {
                low += 1;
            }
            continue;
        }
        let walk = result.unwrap_or_else(|e| panic!("{a} -> {b}, width {width}: {e}"));
        let lift = |p: DVec2| [p.x, 1.1200000071525573, p.y];
        let hit = s
            .world
            .sweep(lift(a), lift(b), [width, 1.8, width])
            .unwrap();
        match (hit, walk.status) {
            (None, MotionStatus::Arrived) => (),
            (Some(expected), MotionStatus::Blocked { hit }) => {
                assert_eq!(hit.part, expected.part);
                assert_eq!(hit.site, expected.site);
                match hit.part {
                    Part::Stairs => stairs += 1,
                    Part::Terrace => cliff += 1,
                    _ => (),
                }
            }
            other => panic!("{a} -> {b}: {other:?}"),
        }
    }
    assert!(
        stairs > 100 && cliff > 100 && low > 100,
        "{stairs} {cliff} {low}"
    );
}

#[test]
fn randomized_walks_have_support_at_the_centre_shoulders_and_four_corners() {
    use glam::{DVec2, Vec3Swizzles};
    use strategy_engine::{Motion, MotionStatus, Route, Waypoint, World};

    // Sample each travelled leg, including bends and cuts at relief facets.
    // Stop just before a collision: the contact itself can be on a wall.
    fn check(world: &World, m: &Motion, level: &str, hills: Option<&World>) {
        assert_eq!(m.level.as_deref().unwrap_or("ground"), level);
        let half = m.size.x * 0.5;
        let mut start = 0.;
        for leg in m.points.windows(2) {
            let [a, b] = [leg[0], leg[1]];
            let end = start + a.distance(b);
            let blocked = matches!(m.status, MotionStatus::Blocked { .. }) && m.distance <= end;
            let target = if blocked { m.position } else { b };
            let shoulder = (b - a).xz().normalize().perp() * half;
            for i in 0..if blocked { 16 } else { 17 } {
                let p = a.lerp(target, f64::from(i) / 16.);
                for offset in [
                    DVec2::ZERO,
                    shoulder,
                    -shoulder,
                    DVec2::new(-half, -half),
                    DVec2::new(-half, half),
                    DVec2::new(half, -half),
                    DVec2::new(half, half),
                ] {
                    let at = p.xz() + offset;
                    let support = world.surface_at(at, Some(level)).unwrap();
                    assert_eq!(support.level, level);
                    // The centre follows the slope. A corner can be higher or
                    // lower; compare it to the same relief without the span.
                    let expected = match hills {
                        Some(bare) if level == "ground" && offset != DVec2::ZERO => {
                            bare.surface(at).0
                        }
                        _ => p.y - 1.12,
                    };
                    assert!(
                        (support.elevation - expected).abs() < 1e-7,
                        "{level} {a} -> {b} at {at}"
                    );
                }
            }
            if blocked {
                break;
            }
            start = end;
        }
    }

    let mut spans = Session::default();
    send(
        &mut spans,
        serde_json::from_str(
            include_str!("../scenes/spans.jsonl")
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap(),
    );
    let mut terrace = Session::default();
    let mut map = one_span();
    map["plan"]["terrace"] = json!({"edge_z":-8,"stair_x":16,"steps":12});
    send(&mut terrace, map);
    let mut relief = Session::default();
    let mut bare = Session::default();
    let mut map = one_span();
    let hills = json!({"seed":73,"peak":7,"half_pass":10});
    map["plan"]["relief"] = hills.clone();
    send(&mut relief, map);
    send(&mut bare, json!({"op":"relief","plan":hills}));

    let mut seed = 109_u32;
    let mut rand = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / f64::from(u32::MAX)
    };
    for (s, levels, slopes) in [
        (ridge(), &["ground", "ridge"][..], None),
        (spans, &["ground", "chalk", "basalt"][..], None),
        (hillside(), &["ground"][..], None),
        (terrace, &["ground", "high"][..], None),
        (relief, &["ground", "high"][..], Some(&bare.world)),
    ] {
        for &level in levels {
            let mut checked = [0; 3];
            for _ in 0..4000 {
                let width = 0.1 + rand() * 1.9;
                let a = DVec2::new(40. * rand() - 20., 32. * rand() - 12.);
                let b = a + DVec2::new(10. * rand() - 5., 10. * rand() - 5.);
                let c = b + (b - a).perp() * 0.25;
                let routes = [
                    Route::On {
                        level: level.into(),
                        points: vec![a.into(), b.into()],
                    },
                    Route::Points(vec![a.into(), b.into(), c.into()]),
                    Route::Via(vec![
                        Waypoint {
                            at: a.into(),
                            level: Some(level.into()),
                        },
                        Waypoint {
                            at: b.into(),
                            level: Some(level.into()),
                        },
                        Waypoint {
                            at: c.into(),
                            level: None,
                        },
                    ]),
                ];
                for (route, count) in routes.into_iter().zip(&mut checked) {
                    if matches!(route, Route::Points(_))
                        && !s.world.surface_at(a, None).is_ok_and(|s| s.level == level)
                    {
                        continue;
                    }
                    if let Ok(m) = Motion::forecast(&s.world, route, 2., width, 1.8)
                        && m.distance > 0.
                    {
                        check(&s.world, &m, level, slopes);
                        *count += 1;
                    }
                }
            }
            assert!(
                checked.iter().all(|&n| n > 20),
                "too few accepted walks on {level}: {checked:?}"
            );
        }
    }
}

#[test]
fn mixed_waypoints_can_revisit_the_same_point_only_by_taking_the_stairs() {
    let mut s = ridge();
    let mut route = json!({"via":[{"at":[0,0],"level":"ground"},{"at":[0,7]},{"at":[-3.75,7]},{"at":[-3.75,21]},{"at":[-7,21]},{"at":[-7,5]},{"at":[-7,0]},{"at":[0,0],"level":"ridge"}]});
    for (from, to) in [("ground", "ridge"), ("ridge", "ground")] {
        let mut cmd = trip(route.clone(), 0.6);
        let start = send(&mut s, cmd.clone());
        assert_eq!(start["level"], from);
        cmd["op"] = json!("forecast");
        let expected = send(&mut s, cmd);
        let end = send(&mut s, json!({"op":"step","ticks":3600}));
        assert_eq!(end["level"], to);
        assert_eq!(end["status"], "arrived");
        assert_eq!(expected["tick"], end["tick"]);
        assert_eq!(expected["position"], end["position"]);
        route["via"].as_array_mut().unwrap().reverse();
    }
    route["via"].as_array_mut().unwrap().remove(4);
    reject(&mut s, trip(route.clone(), 0.6), "no connection");
    route["via"][0].as_object_mut().unwrap().remove("level");
    reject(&mut s, trip(route, 0.6), "ambiguous");
    reject(
        &mut s,
        trip(
            json!({"via":[{"at":[0,0],"level":"ground"},{"at":[0,0],"level":"ridge"}]}),
            0.6,
        ),
        "no connection",
    );
}

#[test]
fn stairs_are_the_only_link_for_deliveries_and_single_walkers() {
    let supply = json!({"op":"supply","plan":{
        "crews":[{"home":"north","count":1}],
        "stock":[{"site":"north","good":"ore","units":1}],
        "requests":[{"from":"north","to":"west","good":"ore","units":1}]
    }});
    let mut s = ridge();
    let mut removed = serde_json::to_value(&s.world).unwrap();
    removed["spans"]["ridge"]
        .as_object_mut()
        .unwrap()
        .remove("stair_x");
    send(&mut s, json!({"op":"map","plan":removed}));
    reject(
        &mut s,
        supply.clone(),
        "no connected stairs between ground and ridge",
    );
    reject(
        &mut s,
        trip(json!({"between":{"from":"west","to":"south"}}), 0.6),
        "no road connection",
    );
    reject(
        &mut s,
        trip(json!({"points":[[-7,21],[-7,5]]}), 0.6),
        "no connection",
    );
    assert!(s.traffic().is_none() && s.motion().is_none());

    let mut traffic = ridge();
    send(&mut traffic, supply);
    let mut solo = ridge();
    send(
        &mut solo,
        trip(json!({"between":{"from":"north","to":"west"}}), 0.8),
    );
    let mut climbed = false;
    for _ in 0..2131 {
        let a = &traffic.traffic().unwrap().agents[0];
        let m = solo.motion().unwrap();
        let p = a.position.unwrap();
        assert!(p.distance(m.position) < 1e-8);
        assert_eq!(a.level, m.level);
        if p.y > 1.12 + 1e-8 && p.y < 6.12 - 1e-8 {
            assert_eq!(p.x, -7.);
            assert!((6.5..=20.).contains(&p.z));
            climbed = true;
        }
        // At the foot of the first riser the walker still stands on ground.
        let owner = if p.y > 1.12 + 1e-8 { "ridge" } else { "ground" };
        assert_eq!(a.level.as_deref(), Some(owner), "{p}");
        traffic.execute(Command::Step { ticks: 1 }).unwrap();
        solo.execute(Command::Step { ticks: 1 }).unwrap();
    }
    assert!(climbed);
    let result = send(&mut traffic, json!({"op":"census"}));
    assert_eq!(result["supply"]["delivered"], 1);
    assert_eq!(result["arrived"], 1);
    assert_eq!(
        send(&mut solo, json!({"op":"step","ticks":0}))["status"],
        "arrived"
    );

    send(&mut solo, trip(json!({"points":[[-7,5],[-7,21]]}), 0.6));
    for _ in 0..630 {
        solo.execute(Command::Step { ticks: 1 }).unwrap();
        let m = solo.motion().unwrap();
        let level = if m.position.y <= 1.12 + 1e-8 {
            "ground"
        } else {
            "ridge"
        };
        assert_eq!(m.level.as_deref(), Some(level), "{:?}", m.position);
    }
    assert_eq!(
        send(&mut solo, json!({"op":"step","ticks":0}))["status"],
        "arrived"
    );
}

#[test]
fn distinct_spans_share_neither_identity_nor_cutaway_even_at_equal_height() {
    let mut s = Session::default();
    let mut lines = include_str!("../scenes/spans.jsonl").lines();
    let mut map: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    send(&mut s, map.clone());
    for (line, (id, y)) in lines.zip([("chalk", 4.), ("basalt", 6.), ("ground", 0.)]) {
        let support = send(&mut s, serde_json::from_str(line).unwrap());
        assert_eq!(support["level"], id);
        near(&support["elevation"], y);
    }
    for (x, id) in [(-11, "chalk"), (11, "basalt")] {
        let rain = send(&mut s, json!({"op":"shelter","at":[x,1,0]}));
        assert_eq!(rain["cover"]["level"], id);
    }
    map["plan"]["spans"]["chalk"]["height"] = json!(6);
    send(&mut s, map);
    reject(
        &mut s,
        json!({"op":"surface","at":[11,0],"level":"chalk"}),
        "outside span chalk",
    );
    reject(
        &mut s,
        trip(json!({"points":[[-5,0],[5,0]]}), 0.6),
        "no connection",
    );
    for (x, id, y) in [(-11, "ground", 0.), (11, "basalt", 6.)] {
        let pick = send(
            &mut s,
            json!({"op":"pick","camera":{"target":[x,0],"target_y":y,"tilt":75,"yaw":0},"pixel":[480,300],"cutaway":"chalk"}),
        );
        assert_eq!(pick["level"], id);
        near(&pick["elevation"], y);
    }
}

fn one_span() -> Value {
    json!({"op":"map","plan":{"sites":{},"spans":{"high":{
        "center":[0,0],"size":[16,8],"height":3.5,"clear_height":3.25,"opening_width":2.5
    }}}})
}

#[test]
fn authored_opening_passes_the_largest_body_and_rejects_bad_geometry() {
    let mut s = Session::default();
    send(&mut s, one_span());
    let mut cargo = trip(json!({"points":[[0,-6],[0,6]]}), 2.);
    cargo["height"] = json!(3.);
    send(&mut s, cargo);
    assert_eq!(
        send(&mut s, json!({"op":"step","ticks":360}))["status"],
        "arrived"
    );
    for (field, v) in [
        ("height", 3.4),
        ("height", 8.1),
        ("clear_height", 3.21),
        ("clear_height", 3.3),
        ("opening_width", 2.4),
        ("opening_width", 8.1),
        ("stair_x", 0.),
    ] {
        let mut bad = one_span();
        bad["plan"]["spans"]["high"][field] = json!(v);
        reject(&mut s, bad, "span high");
    }
    for (key, reason) in [("ground", "reserved"), ("other", "overlaps another span")] {
        let mut bad = one_span();
        bad["plan"]["spans"][key] = bad["plan"]["spans"]["high"].clone();
        reject(&mut s, bad, reason);
    }
}

#[test]
fn ground_approaches_cannot_touch_or_look_joined_without_a_road() {
    let mut s = Session::default();
    for stairs in [false, true] {
        for gap in [2.000000001, 2.01, 4., 4.01, 4.5, 4.500001] {
            let mut map = one_span();
            let spans = &mut map["plan"]["spans"];
            spans["south"] = spans["high"].clone();
            // A 3.5 m rise has twenty half-metre treads.
            let (x, toe) = if stairs {
                spans["high"]["stair_x"] = json!(-5.);
                (-5., 10.)
            } else {
                (0., 0.)
            };
            spans["south"]["center"] = json!([x, 8. + toe + gap]);
            if gap <= 4.5 {
                reject(&mut s, map, "overlaps another span");
            } else {
                send(&mut s, map);
            }
        }
    }
}

#[test]
fn span_validation_matches_the_road_bands_and_validates_the_terrace_first() {
    let mut s = Session::default();
    let mut map = one_span();
    map["plan"]["terrace"] = json!({"edge_z":0,"stair_x":0,"steps":25});
    reject(&mut s, map, "terrace needs 2..24 steps");

    let mut map = one_span();
    map["plan"]["spans"]["high"]["center"] = json!([46, -46]);
    map["plan"]["relief"] = json!({"seed":73,"peak":7,"half_pass":10});
    reject(&mut s, map.clone(), "ungraded relief band");
    // Only the ground landing enters the band.
    map["plan"]["spans"]["high"]["center"] = json!([24, -53]);
    reject(&mut s, map.clone(), "ungraded relief band");
    map["plan"]["spans"]["high"]["center"] = json!([24, -55]);
    send(&mut s, map);
}

#[test]
fn spans_keep_existing_ground_and_require_flat_footings_and_landings() {
    let mut s = Session::default();
    let mut map = one_span();
    map["plan"]["terrace"] = json!({"edge_z":-8,"stair_x":16,"steps":12});
    send(&mut s, map.clone());
    let shelf = send(&mut s, json!({"op":"surface","at":[0,-9],"level":"ground"}));
    near(&shelf["elevation"], 2.16);
    assert_eq!(shelf["level"], "ground");
    reject(
        &mut s,
        json!({"op":"move_stairs","x":0}),
        "overlaps raised terrace",
    );
    map["plan"]["terrace"]["edge_z"] = json!(-5.5);
    reject(&mut s, map, "overlaps raised terrace");

    let mut map = one_span();
    map["plan"]["relief"] = json!({"seed":73,"peak":7,"half_pass":10});
    send(&mut s, map);
    let hill = send(&mut s, json!({"op":"surface","at":[27,0],"level":"ground"}));
    assert_eq!(hill["part"], "relief");
    assert!(hill["elevation"].as_f64().unwrap() > 0.);
    let lower = send(&mut s, json!({"op":"surface","at":[0,0],"level":"ground"}));
    near(&lower["elevation"], 0.);
    reject(
        &mut s,
        json!({"op":"relief","plan":{"seed":73,"peak":7,"half_pass":4}}),
        "overlaps raised relief",
    );
    assert_eq!(send(&mut s, json!({"op":"surface","at":[27,0]})), hill);
}

#[test]
fn ridge_and_tunnel_share_xz_at_tick_360_but_not_right_of_way() {
    let mut s = ridge();
    let plan = serde_json::to_value(&s.world).unwrap();
    assert!(plan.get("crossings").is_none());
    let map = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        map["crossings"]["ridge"],
        json!({"ground":[[0.,-7.],[0.,7.]],"upper":[[-3.5,0.],[3.5,0.]],"stairs":[[-7.,5.],[-7.,21.]]})
    );
    let check = |s: &mut Session| {
        let middle = send(s, json!({"op":"step","ticks":360}));
        for (i, level, height) in [(0, "ridge", 6.12), (1, "ground", 1.12)] {
            let a = &middle["agents"][i];
            assert_eq!(a["level"], level);
            assert_eq!(a["state"], "walking");
            let p = &a["position"];
            assert_eq!((p[0].as_f64(), p[2].as_f64()), (Some(0.), Some(0.)));
            near(&p[1], height);
            for point in middle["lanes"][i]["forecast"]["points"].as_array().unwrap() {
                near(&point[1], height);
            }
        }
        let end = send(s, json!({"op":"step","ticks":360}));
        assert_eq!(end["arrived"], 2);
        for a in end["agents"].as_array().unwrap() {
            assert_eq!(a["arrived_at"], 720);
            assert_eq!(a["wait_ticks"], 0);
        }
        (middle, end)
    };
    let first = check(&mut s);
    send(&mut s, json!({"op":"map","plan":plan}));
    assert_eq!(send(&mut s, json!({"op":"inspect"})), map);
    s.execute(serde_json::from_str(RIDGE.lines().nth(1).unwrap()).unwrap())
        .unwrap();
    assert_eq!(check(&mut s), first);

    // Exercise convoy admission too: traffic alone uses only body reservations.
    send(
        &mut s,
        json!({"op":"supply","plan":{
            "crews":[{"home":"west","count":1},{"home":"north","count":1}],
            "stock":[{"site":"west","good":"ore","units":1},{"site":"north","good":"ore","units":1}],
            "requests":[{"from":"west","to":"east","good":"ore","units":1},{"from":"north","to":"south","good":"ore","units":1}]
        }}),
    );
    let middle = send(&mut s, json!({"op":"step_census","ticks":360}));
    assert_eq!(middle["supply"]["yielding_crews"], 0);
    assert_eq!(middle["on_road"], 2);
    let end = send(&mut s, json!({"op":"step_census","ticks":360}));
    assert_eq!(end["supply"]["delivered"], 2);
}

#[test]
fn ridge_rejects_ambiguous_points_false_junctions_and_illegal_edits_atomically() {
    let mut s = ridge();
    let before = send(&mut s, json!({"op":"step","ticks":360}));
    for (cmd, reason) in [
        (json!({"op":"surface","at":[0,0]}), "ambiguous"),
        (
            json!({"op":"surface","at":[4,0],"level":"ground"}),
            "solid rock",
        ),
        (
            json!({"op":"surface","at":[0,8],"level":"ridge"}),
            "outside span ridge",
        ),
        (trip(json!({"points":[[0,0],[0,8]]}), 0.6), "ambiguous"),
        (trip(json!({"points":[[4,0],[0,8]]}), 0.6), "no connection"),
        (
            trip(json!({"points":[[-8.25,5],[-8.25,19]]}), 0.6),
            "stair landings",
        ),
        (
            json!({"op":"site","id":"hut","center":[0,0],"size":[2,2]}),
            "span",
        ),
        (
            json!({"op":"road","id":"cut","points":[[-4,1],[4,1]]}),
            "span",
        ),
        (
            json!({"op":"road","id":"drop","points":[[5,3],[5,9]]}),
            "span",
        ),
        (
            json!({"op":"map","plan":{"sites":{},"spans":{"ridge":{"center":[0,0],"size":[6,6],"height":5,"clear_height":3.25,"opening_width":5}}}}),
            "span",
        ),
        (
            json!({"op":"relief","plan":{"seed":73,"peak":7,"half_pass":10}}),
            "span",
        ),
    ] {
        let error = s
            .execute(serde_json::from_value(cmd.clone()).unwrap())
            .unwrap_err();
        assert!(error.contains(reason), "{cmd}: {error}");
    }
    assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), before);
}

#[test]
fn ridge_support_walk_pick_sweep_and_rain_agree_through_a_cutaway() {
    let mut s = ridge();
    for (level, y, cutaway) in [("ridge", 5., None), ("ground", 0., Some("ridge"))] {
        let support = send(&mut s, json!({"op":"surface","at":[0,0],"level":level}));
        let pick = send(
            &mut s,
            json!({"op":"pick","camera":{"tilt":75,"yaw":0,"target_y":y},"pixel":[480,300],"cutaway":cutaway}),
        );
        assert_eq!(pick["terrain"], support["part"]);
        for reply in [support, pick] {
            assert_eq!(reply["level"], level);
            near(&reply["elevation"], y);
        }
        send(
            &mut s,
            trip(
                json!({"on":{"level":level,"points":[[0,-2],[0,0],[0,2]]}}),
                0.6,
            ),
        );
        let middle = send(&mut s, json!({"op":"step","ticks":60}));
        assert_eq!(middle["level"], level);
        near(&middle["position"][1], y + 1.12);
        assert_eq!(
            send(&mut s, json!({"op":"step","ticks":60}))["status"],
            "arrived"
        );
    }
    let cover = send(&mut s, json!({"op":"shelter","at":[0,1,0]}));
    assert_eq!(cover["cover"]["part"], "span");
    assert_eq!(cover["cover"]["level"], "ridge");
    let door = send(
        &mut s,
        json!({"op":"doorway","id":"west","width":0.6,"height":1.8}),
    );
    assert_eq!(door["vertical"]["level"], "ridge");
    near(&cover["cover"]["position"][1], 3.25);
    assert!(send(&mut s, json!({"op":"shelter","at":[0,6,0]}))["cover"].is_null());
    let hit = send(
        &mut s,
        json!({"op":"sweep","from":[0,1,0],"to":[0,6,0],"size":[0.4,0.5,0.4]}),
    );
    assert_eq!(hit["hit"]["part"], "span");
    assert_eq!(hit["hit"]["level"], "ridge");
    near(&hit["hit"]["position"][1], 3.);
    for (x, status) in [(0, "arrived"), (4, "blocked")] {
        let mut walk = trip(json!({"points":[[x,-8],[x,8]]}), 0.6);
        walk["speed"] = json!(120);
        let mut forecast = walk.clone();
        forecast["op"] = json!("forecast");
        let expected = send(&mut s, forecast);
        send(&mut s, walk);
        let end = send(&mut s, json!({"op":"step","ticks":8}));
        assert_eq!(end["status"], status);
        if x == 4 {
            assert_eq!(end["hit"]["level"], "ridge");
            assert_eq!(expected["hit"]["level"], "ridge");
            assert_eq!(end["hit"]["part"], "span");
            near(&end["position"][2], -6.3);
        }
    }
}

#[test]
fn edits_and_shortcuts_cannot_cut_the_cliff_or_erase_a_live_trial() {
    let mut s = hillside();
    let snapshot = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(snapshot["stair_link"], json!([[2., -4.], [2., 6.]]));
    assert_eq!(snapshot["generated_roads"].as_array().unwrap().len(), 3);
    for road in snapshot["generated_roads"].as_array().unwrap() {
        let points = road.as_array().unwrap();
        let top = points[0][1].as_f64().unwrap() < -3.;
        assert!(points.iter().all(|p| (p[1].as_f64().unwrap() < -3.) == top));
    }
    let trial = send(
        &mut s,
        trip(json!({"between":{"from":"bakery","to":"mill"}}), 0.6),
    );
    for cmd in [
        json!({"op":"map","plan":{"sites":{},"terrace":{"edge_z":0,"stair_x":0,"steps":25}}}),
        json!({"op":"map","plan":{"sites":{},"terrace":{"edge_z":9999,"stair_x":0,"steps":3}}}),
        json!({"op":"road","id":"cross","points":[[18,1],[18,-8]]}),
        json!({"op":"road","id":"side","points":[[-5,2],[5,2]]}),
        json!({"op":"site","id":"fountain","center":[-4,-3],"size":[3,3]}),
        json!({"op":"site","id":"fountain","center":[2,6],"size":[3,3]}),
        json!({"op":"surface","at":[10001,0]}),
        trip(json!({"points":[[0,0],[0,-5]]}), 0.6),
        trip(json!({"points":[[2,6],[2,2],[2,-4]]}), 0.6),
        trip(json!({"points":[[-2,1],[5,1]]}), 0.6),
    ] {
        assert!(
            s.execute(serde_json::from_value(cmd.clone()).unwrap())
                .is_err(),
            "{cmd}"
        );
    }
    assert_eq!(send(&mut s, json!({"op":"inspect"})), snapshot);
    assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), trial);
}

#[test]
fn sliding_the_flight_revalidates_the_plan_and_moves_every_support() {
    let mut s = hillside();
    assert!(
        Session::default()
            .execute(Command::MoveStairs { x: 9. })
            .is_err()
    );
    send(
        &mut s,
        json!({"op":"road","id":"pinned","points":[[12,2],[18,2]]}),
    );
    let before = send(&mut s, json!({"op":"inspect"}));
    let motion = send(&mut s, trip(json!({"points":[[2,6],[2,-4]]}), 0.6));
    for x in [-4., 14., 10001.] {
        assert!(s.execute(Command::MoveStairs { x }).is_err());
        assert_eq!(send(&mut s, json!({"op":"inspect"})), before);
        assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), motion);
    }
    send(&mut s, json!({"op":"move_stairs","x":9}));
    assert!(s.motion().is_none());
    let after = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(after["stair_link"], json!([[9., -4.], [9., 6.]]));
    assert_eq!(after["sites"], before["sites"]);
    assert_eq!(after["roads"], before["roads"]);
    assert_ne!(after["generated_roads"], before["generated_roads"]);
    assert_eq!(
        send(&mut s, json!({"op":"surface","at":[2,1]}))["elevation"],
        0.
    );
    assert_eq!(
        send(&mut s, json!({"op":"surface","at":[9,1]}))["part"],
        "stairs"
    );
    for x in [2, 9] {
        let hit = send(
            &mut s,
            json!({"op":"sweep","from":[x,4,0],"to":[x,1,0],"size":[0.1,0.1,0.1]}),
        );
        assert_eq!(!hit["hit"].is_null(), x == 9);
    }
    let plan = serde_json::to_value(&s.world).unwrap();
    send(&mut s, json!({"op":"map","plan":plan}));
    assert_eq!(send(&mut s, json!({"op":"inspect"})), after);
}

#[test]
fn surface_camera_and_solid_probes_agree_on_treads_and_shelf() {
    let mut s = hillside();
    for (p, y, part) in [
        ([2., 4.75], 0.18, Some("stairs")),
        ([2., -2.75], 2.88, Some("stairs")),
        ([0., -5.], 2.88, Some("terrace")),
        ([5., 2.], 0., None),
    ] {
        let surface = send(&mut s, json!({"op":"surface","at":p}));
        near(&surface["elevation"], y);
        assert_eq!(surface["part"], json!(part));
        let pick = send(
            &mut s,
            json!({"op":"pick","camera":{"target":p,"target_y":y,"yaw":0},"pixel":[480,300]}),
        );
        near(&pick["elevation"], y);
        assert_eq!(pick["terrain"], json!(part));
        near(&pick["ground"][0], p[0]);
        near(&pick["ground"][1], p[1]);
        assert!(pick["site"].is_null());
    }
    let sweep = send(
        &mut s,
        json!({"op":"sweep","from":[0,1,1],"to":[0,1,-6],"size":[0.6,1.5,0.6]}),
    );
    assert_eq!(sweep["hit"]["site"], "$terrain");
    assert_eq!(sweep["hit"]["part"], "terrace");
    near(&sweep["hit"]["distance"], 3.7);
    let rain = send(
        &mut s,
        json!({"op":"shelter","at":[0,0.5,-2],"drift":[0,1]}),
    );
    assert_eq!(rain["cover"]["part"], "terrace");
    let down = send(
        &mut s,
        json!({"op":"sweep","from":[2,5,4.75],"to":[2,0,4.75],"size":[0.1,0.1,0.1]}),
    );
    assert_eq!(down["hit"]["part"], "stairs");
    near(&down["hit"]["position"][1], 0.23);
    let mill = send(
        &mut s,
        json!({"op":"pick","camera":{"target":[11,-8],"target_y":2.88,"tilt":75},"pixel":[480,300]}),
    );
    assert_eq!(mill["site"], "mill");
    assert_eq!(mill["part"], "roof");
}

#[test]
fn ascent_and_descent_pay_for_every_riser_even_with_a_wide_body() {
    let mut s = hillside();
    for width in [0.1, 0.6, 1., 1.4, 2.] {
        let mut path = vec![[2, 6], [2, -4]];
        let mut previous = None;
        for _ in 0..2 {
            let start = send(&mut s, trip(json!({"points":path}), width));
            let points = start["points"].as_array().unwrap();
            assert_eq!(points.len(), 34);
            for riser in points[1..33].as_chunks::<2>().0 {
                assert_eq!(riser[0][2], riser[1][2]);
                let dy = riser[0][1].as_f64().unwrap() - riser[1][1].as_f64().unwrap();
                assert!((dy.abs() - 0.18).abs() < 1e-10);
            }
            if let Some(reverse) = previous.take() {
                assert_eq!(*points, reverse);
            }
            previous = Some(points.iter().rev().cloned().collect::<Vec<_>>());
            let end = send(&mut s, json!({"op":"step","ticks":1000}));
            assert_eq!(end["status"], "arrived", "{end}");
            assert_eq!(end["tick"], 387);
            near(&end["distance"], 12.88);
            path.reverse();
        }
    }
}

#[test]
fn both_directions_use_the_landings_and_a_closed_upper_door_still_blocks_entry() {
    let mut s = hillside();
    for (from, to, y) in [("bakery", "mill", 4.), ("mill", "bakery", 1.12)] {
        send(&mut s, trip(json!({"between":{"from":from,"to":to}}), 0.6));
        let end = send(&mut s, json!({"op":"step","ticks":1500}));
        assert_eq!(end["status"], "arrived");
        assert_eq!(end["tick"], 1078);
        near(&end["position"][1], y);
    }
    let mut plan = serde_json::to_value(&s.world).unwrap();
    plan["sites"]["mill"]["door_angle"] = json!(0);
    send(&mut s, json!({"op":"map","plan":plan}));
    send(
        &mut s,
        trip(json!({"between":{"from":"bakery","to":"mill"}}), 0.6),
    );
    let end = send(&mut s, json!({"op":"step","ticks":1500}));
    assert_eq!(end["status"], "blocked");
    assert_eq!(end["hit"]["site"], "mill");
    assert_eq!(end["hit"]["part"], "door");
    near(&end["position"][1], 4.);
}
