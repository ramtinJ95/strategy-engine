use super::{near, reject, send, stepped_forecast, trip};
use serde_json::{Value, json};
use strategy_engine::{Command, Motion, MotionStatus, Route, Session, Waypoint};

fn scene() -> [Value; 2] {
    delivery(false)
}

fn delivery(turned: bool) -> [Value; 2] {
    let scene = if turned {
        include_str!("../../scenes/turned-grade.jsonl")
    } else {
        include_str!("../../scenes/grade.jsonl")
    };
    read_delivery(scene)
}

fn read_delivery(scene: &str) -> [Value; 2] {
    let mut lines = scene
        .lines()
        .map(|line| serde_json::from_str(line).unwrap());
    [lines.next().unwrap(), lines.next().unwrap()]
}

#[test]
fn support_and_mixed_walks_agree_on_equal_height_owners() {
    let mut s = Session::default();
    let surface = |x| json!({"op":"surface","at":[x,0]});
    let via = |a, b| trip(json!({"via":[{"at":[a,0]},{"at":[b,0]}]}), 0.6);
    // Before the first span there is no level field, even on a forecast.
    let mut flat = via(-9., -7.);
    flat["op"] = json!("forecast");
    for cmd in [surface(0.), flat] {
        assert!(send(&mut s, cmd).get("level").is_none());
    }
    let [map, _] = scene();
    send(&mut s, map);
    for (x, level) in [(-9., "ground"), (-8., "pass"), (-7., "pass")] {
        let q = send(&mut s, surface(x));
        assert_eq!(q["elevation"], 5.);
        assert_eq!(q["level"], level);
    }
    for (a, b, level) in [(-9., -7., "pass"), (-7., -9., "ground")] {
        let end = stepped_forecast(&mut s, via(a, b), 60);
        assert_eq!(end["level"], level);
        assert_eq!(end["status"], "arrived");
    }
    // A ground endpoint and a deck endpoint still need the complete pair.
    for (a, b) in [(-9., -8.), (-8., -9.), (-8.5, -7.), (-7., -8.5)] {
        reject(&mut s, via(a, b), "no connection");
    }
    reject(&mut s, surface(0.), "ambiguous");
    for (level, y) in [("ground", 0.), ("pass", 5.)] {
        let q = send(&mut s, json!({"op":"surface","at":[0,0],"level":level}));
        assert_eq!(q["elevation"], y);
        assert_eq!(q["level"], level);
    }
}

#[test]
fn oblique_centre_picks_keep_the_exact_rim_on_the_deck() {
    for (turned, target) in [(false, [-8, 0]), (true, [0, -8])] {
        let mut s = Session::default();
        let [map, _] = delivery(turned);
        send(&mut s, map);
        for (span, yaw) in [(12, 2), (36, 4), (204, 249)] {
            let pick = send(
                &mut s,
                json!({"op":"pick","camera":{
                "target":target,"target_y":5,"yaw":yaw,"tilt":75,"span":span
            },"pixel":[480,300]}),
            );
            assert_eq!(pick["level"], "pass", "{pick}");
            assert_eq!(pick["elevation"], 5.);
        }
    }
}

#[test]
fn a_road_across_a_grade_link_names_both_landings_instead_of_suggesting_a_level() {
    let [mut map, _] = scene();
    map["plan"]["roads"] = json!({});
    let mut s = Session::default();
    send(&mut s, map);
    for level in [None, Some("ground"), Some("pass")] {
        let mut road = json!({"op":"road","id":"lane","points":[[-10,0],[0,0]]});
        if let Some(level) = level {
            road["level"] = json!(level);
        }
        reject(
            &mut s,
            road,
            "grade link on span pass: end one road at each landing (ground [-9,0], pass [-7,0])",
        );
    }
}

fn contact_map(x: f64, d: f64) -> Value {
    let bank = if x < 0. { "west_bank" } else { "east_bank" };
    let door = if d > 0. { "west" } else { "east" };
    json!({"op":"map","plan":{
        "spans":{"pass":{"center":[0,0],"size":[32,12],"height":5,
            "clear_height":3.25,"opening_width":5,
            (bank):{"length":16,"height":5,"link_z":0}}},
        "sites":{"hut":{"center":[x+5.*d,0],"size":[6,6],"door":door,"door_angle":90}}
    }})
}

// At a rounded tick sample (including a blocked forecast) the reported
// horizontal position is authoritative, not distance along the profile.
fn check_trip(s: &mut Session, route: Route, width: f64, speed: f64, blocked: bool) -> u64 {
    let check = |s: &Session, m: &Motion| {
        let p = m.position;
        let support = s.world.surface_at([p.x, p.z].into(), None).unwrap();
        assert_eq!(
            m.level.as_deref(),
            Some(support.level),
            "{route:?}, width {width}, speed {speed}, tick {}, position {p:?}",
            m.tick
        );
    };
    let end = Motion::forecast(&s.world, route.clone(), speed, width, 1.8).unwrap();
    check(s, &end);
    assert_eq!(
        matches!(end.status, MotionStatus::Blocked { .. }),
        blocked,
        "{route:?}, width {width}, speed {speed}"
    );
    s.execute(Command::Travel {
        route: route.clone(),
        speed,
        width,
        height: 1.8,
    })
    .unwrap();
    for tick in 0..=end.tick {
        let m = s.motion().unwrap();
        assert_eq!(m.tick, tick);
        check(s, m);
        if tick < end.tick {
            s.execute(Command::Step { ticks: 1 }).unwrap();
        }
    }
    assert_eq!(
        serde_json::to_value(s.motion().unwrap()).unwrap(),
        serde_json::to_value(&end).unwrap()
    );
    end.tick
}

fn grade_samples(count: usize) {
    let mut seed = 0x4b1d_0217u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / f64::from(u32::MAX)
    };
    let mut ticks = 0;
    for side in [-1., 1.] {
        for enter in [true, false] {
            let d = if enter { -side } else { side };
            let contact: f64 = if enter {
                1.7340004362926375
            } else {
                1.7339985289440045
            };
            let mut wall = Session::default();
            send(&mut wall, contact_map(16. * side, d));
            let mut open = Session::default();
            let [mut map, _] = scene();
            // The first two cases pin the moving and blocked residuals.
            send(&mut open, map.clone());
            ticks += check_trip(
                &mut open,
                Route::Points(vec![[8. * side - d, 2e-8], [8. * side + d, 2e-8]]),
                0.6,
                2.,
                false,
            );
            ticks += check_trip(
                &mut wall,
                Route::Points(vec![[16. * side - d, 5e-8], [16. * side + d, 5e-8]]),
                contact,
                2.,
                true,
            );
            map["plan"]["roads"] = json!({});
            map["plan"]["sites"] = json!({});
            let mut z = 0.;
            for i in 0..count {
                if i % 16 == 0 {
                    z = 9. * random() - 4.5;
                    for bank in ["west_bank", "east_bank"] {
                        map["plan"]["spans"]["pass"][bank]["link_z"] = json!(z);
                    }
                    send(&mut open, map.clone());
                }
                let blocked = i % 5 == 0;
                let (s, x, link) = if blocked {
                    (&mut wall, 16. * side, 0.)
                } else {
                    (&mut open, 8. * side, z)
                };
                // Sample both axes up to the open 100 nm limit, as well as
                // independently perturbed endpoints inside the tolerance disc.
                let mut endpoint = |x: f64| {
                    let r = (2. * random() - 1.) * 9.99999e-8;
                    let (dx, dz) = match i % 8 {
                        0 => (9.99999e-8, 0.),
                        1 => (0., -9.99999e-8),
                        2 => (r, 0.),
                        3 => (0., r),
                        _ => {
                            let (a, b) = (std::f64::consts::TAU * random()).sin_cos();
                            (a * r, b * r)
                        }
                    };
                    [x + dx, link + dz]
                };
                let a = endpoint(x - d);
                let b = endpoint(x + d);
                let width = match (blocked, i % 3) {
                    (_, 1) => 2.,
                    (true, 0) => contact.next_down(),
                    (true, _) => contact.next_up(),
                    (false, 0) => 0.6,
                    _ => 0.6 + 1.4 * random(),
                };
                // Aim a tick at the first rim, or one ulp to either side.
                let speed = (x - a[0]).hypot(link - a[1]) * 60. / (5. + (40. * random()).floor());
                let speed = match (i / 8) % 4 {
                    0 => speed.next_down(),
                    1 => speed.next_up(),
                    2 => speed,
                    _ => 2.,
                };
                let route = if (i / 3) % 3 == 2 {
                    Route::Via(
                        [a, b, a, b, a]
                            .map(|at| Waypoint { at, level: None })
                            .into(),
                    )
                } else {
                    Route::Points(vec![a, b])
                };
                ticks += check_trip(s, route, width, speed, blocked);
            }
        }
    }
    eprintln!(
        "{} grade routes, {ticks} stepped ticks plus spawn and forecast",
        4 * (count + 2)
    );
}

#[test]
fn sampled_levels_match_surface() {
    grade_samples(4096);
}

#[test]
#[ignore = "larger release sweep of grade contacts"]
fn sampled_levels_match_surface_large() {
    grade_samples(65536);
}

#[test]
fn contact_exactly_on_either_rim_belongs_to_the_deck_in_both_directions() {
    let mut s = Session::default();
    for x in [-16., 16.] {
        // The door tip is stored in f32. Its rounding differs at the
        // inner and outer sites; choose widths for exact end-of-leg hits.
        for (enter, width) in [(false, 1.7339985289440045), (true, 1.7340004362926373)] {
            let d = if enter { -x / 16. } else { x / 16. };
            send(&mut s, contact_map(x, d));
            let cmd = trip(json!({"points":[[x-d,0],[x+d,0]]}), width);
            let stop = stepped_forecast(&mut s, cmd, 30);
            assert_eq!(stop["status"], "blocked");
            assert_eq!(stop["tick"], 30);
            assert_eq!(stop["distance"], 1.);
            assert_eq!(stop["position"], stop["points"][1]);
            assert_eq!(stop["position"][0], x);
            assert_eq!(stop["hit"]["level"], if enter { "pass" } else { "ground" });
            assert_eq!(stop["level"], "pass");
        }
    }
}

#[test]
fn holding_a_carrier_at_either_rim_keeps_it_on_the_deck() {
    for (ticks, x) in [(120, -8.), (600, 8.)] {
        let mut s = Session::default();
        for cmd in scene() {
            send(&mut s, cmd);
        }
        send(&mut s, json!({"op":"step","ticks":ticks}));
        send(&mut s, json!({"op":"convoy","lane":0,"action":"hold"}));
        let held = send(&mut s, json!({"op":"step","ticks":2}));
        let agent = &held["agents"][0];
        assert_eq!(agent["state"], "waiting");
        assert_eq!(agent["position"][0], x);
        assert_eq!(agent["level"], "pass");
    }
}

#[test]
fn the_crate_changes_surface_at_each_rim_without_climbing_or_waiting() {
    for (from, to, turned, sign) in [
        ("west", "east", false, 1.),
        ("east", "west", false, -1.),
        ("north", "south", true, 1.),
        ("south", "north", true, -1.),
    ] {
        let [map, mut flows] = delivery(turned);
        flows["flows"][0]["from"] = json!(from);
        flows["flows"][0]["to"] = json!(to);
        let mut traffic = Session::default();
        send(&mut traffic, map.clone());
        let start = send(&mut traffic, flows);
        let mut solo = Session::default();
        send(&mut solo, map.clone());
        let cmd = trip(json!({"between":{"from":from,"to":to}}), 0.8);
        let mut forecast = stepped_forecast(&mut solo, cmd.clone(), 720);
        assert_eq!(forecast["tick"], 720);
        assert_eq!(forecast["distance"], 24.);
        forecast.as_object_mut().unwrap().remove("result");
        assert_eq!(start["lanes"][0]["forecast"], forecast);
        send(&mut solo, cmd);

        let mut via = Session::default();
        send(&mut via, map);
        let route = send(&mut via, json!({"op":"route","from":from,"to":to}));
        let stops = [
            -11.5_f64, -10.75, -9.75, -9., -7., -3.5, 0., 3.5, 7., 9., 9.75, 10.75, 11.5,
        ];
        let expected = stops.map(|d| {
            let at = if turned {
                [0., sign * d]
            } else {
                [sign * d, 0.]
            };
            json!({"at":at,"level":if d.abs() < 8. { "pass" } else { "ground" }})
        });
        assert_eq!(route["via"], json!(expected));
        let cmd = trip(json!({"via":route["via"]}), 0.8);
        let doors = stepped_forecast(&mut via, cmd.clone(), 690);
        assert_eq!(doors["tick"], 690);
        send(&mut via, cmd);
        for tick in 0..720 {
            let agent = &traffic.traffic().unwrap().agents[0];
            let walker = solo.motion().unwrap();
            let level = if (120..=600).contains(&tick) {
                "pass"
            } else {
                "ground"
            };
            assert_eq!(agent.level.as_deref(), Some(level), "tick {tick}");
            assert_eq!(agent.position, Some(walker.position));
            let along = if turned {
                walker.position.z
            } else {
                walker.position.x
            };
            assert!((along - sign * (tick as f64 / 30. - 12.)).abs() < 1e-12);
            assert_eq!(agent.level, walker.level);
            assert_eq!(walker.position.y, walker.points[0].y);
            assert_eq!(agent.wait_ticks, 0);
            if tick == 360 {
                let below = &traffic.traffic().unwrap().agents[1];
                let p = below.position.unwrap();
                assert_eq!([p.x, p.z, walker.position.x, walker.position.z], [0.; 4]);
                assert_eq!(walker.position.y - p.y, 5.);
                assert_eq!(below.level.as_deref(), Some("ground"));
            }
            // Route starts on the threshold, half a metre (15 ticks) later.
            if (15..=705).contains(&tick) {
                let door = via.motion().unwrap();
                assert_eq!(door.level, walker.level);
                assert!(door.position.distance(walker.position) < 1e-12);
                via.execute(Command::Step { ticks: 1 }).unwrap();
            }
            traffic.execute(Command::Step { ticks: 1 }).unwrap();
            solo.execute(Command::Step { ticks: 1 }).unwrap();
        }
        let end = send(&mut traffic, json!({"op":"step","ticks":0}));
        for agent in end["agents"].as_array().unwrap() {
            assert_eq!(agent["arrived_at"], 720);
            assert_eq!(agent["wait_ticks"], 0);
        }
        assert_eq!(end["lanes"][0]["manifest"]["delivered"], 1);
    }
}

// A lane one metre off centre must join the declared pairs, not
// the parallel upper crossing or the lower road beneath the deck.
#[test]
fn off_centre_pairs_join_only_their_own_roads() {
    let [mut map, traffic] = delivery(true);
    let p = &mut map["plan"];
    for end in ["north", "south"] {
        p["spans"]["pass"][format!("{end}_bank")]["link_x"] = json!(1);
        p["sites"][end]["center"][0] = json!(1);
    }
    for id in ["north_lane", "south_lane", "deck"] {
        for point in p["roads"][id]["points"].as_array_mut().unwrap() {
            point[0] = json!(1);
        }
    }
    let mut s = Session::default();
    send(&mut s, map);
    let route = send(&mut s, json!({"op":"route","from":"north","to":"south"}));
    let stops = [
        -11.5, -10.75, -9.75, -9., -7., 0., 7., 9., 9.75, 10.75, 11.5,
    ];
    let expected = stops.map(|z| {
        let level = if (-7. ..=7.).contains(&z) {
            "pass"
        } else {
            "ground"
        };
        json!({"at":[1.,z],"level":level})
    });
    assert_eq!(route["via"], json!(expected));
    reject(
        &mut s,
        json!({"op":"route","from":"north","to":"east"}),
        "no road connection",
    );
    send(&mut s, traffic);
    assert_eq!(send(&mut s, json!({"op":"step","ticks":720}))["arrived"], 2);
}

#[test]
fn a_closed_link_leaves_ground_intact_but_disconnects_the_delivery() {
    check_closures(false, ["west", "east"], "link_z");
    check_closures(true, ["north", "south"], "link_x");
}

fn check_closures(turned: bool, [from, to]: [&str; 2], key: &str) {
    let [map, traffic] = delivery(turned);
    let mut s = Session::default();
    send(&mut s, map.clone());
    let saved = serde_json::to_string(&s.world).unwrap();
    let before = send(&mut s, json!({"op":"inspect"}));
    let plan: Value = serde_json::from_str(&saved).unwrap();
    send(&mut s, json!({"op":"map","plan":plan}));
    assert_eq!(serde_json::to_string(&s.world).unwrap(), saved);
    assert_eq!(send(&mut s, json!({"op":"inspect"})), before);
    for (side, sign) in [(from, -1.), (to, 1.)] {
        let ends = [9., 7.].map(|d| {
            if turned {
                [0., d * sign]
            } else {
                [d * sign, 0.]
            }
        });
        assert_eq!(before["crossings"]["pass"][side], json!(ends));
        assert_eq!(before["paths"][side]["level"], "ground");
        let doorway = stepped_forecast(&mut s, trip(json!({"path":side}), 0.6), 120);
        assert_eq!(doorway["status"], "arrived");
        let mut closed = map.clone();
        closed["plan"]["spans"]["pass"][format!("{side}_bank")]
            .as_object_mut()
            .unwrap()
            .remove(key);
        send(&mut s, closed);
        assert_eq!(
            send(&mut s, json!({"op":"surface","at":ends[0]}))["elevation"],
            5.
        );
        reject(&mut s, trip(json!({"points":ends}), 0.6), "no connection");
        reject(
            &mut s,
            json!({"op":"route","from":from,"to":to}),
            "no road connection",
        );
        reject(&mut s, traffic.clone(), "no road connection");
        send(&mut s, map.clone());
    }
}

#[test]
fn endpoint_tolerance_does_not_move_the_declared_crossing() {
    let mut s = Session::default();
    send(&mut s, scene()[0].clone());
    for (z, ticks) in [(0., 60), (5e-8, 61)] {
        let cmd = trip(json!({"points":[[-9,z],[-7,z]]}), 2.);
        let end = stepped_forecast(&mut s, cmd, ticks);
        assert_eq!(end["tick"], ticks);
        assert_eq!(end["points"][1][2], 0.);
        assert_eq!(end["status"], "arrived");
    }
}

#[test]
fn grade_links_require_a_full_flat_strip_and_both_landings() {
    let [mut map, _] = scene();
    map["plan"]["sites"] = json!({});
    map["plan"]["roads"] = json!({});
    let mut s = Session::default();
    for (key, value, reason) in [
        ("height", 4.999998, "match deck height"),
        ("height", 5.000002, "match deck height"),
        ("length", 1.999, "length requires 2..256 m of solid ground"),
        (
            "link_z",
            5.001,
            "link_z must leave 2 m of flat ground across the full width",
        ),
        (
            "link_z",
            -5.001,
            "link_z must leave 2 m of flat ground across the full width",
        ),
    ] {
        let mut invalid = map.clone();
        invalid["plan"]["spans"]["pass"]["west_bank"][key] = json!(value);
        reject(&mut s, invalid, reason);
    }
    for field in ["slope", "opening", "water"] {
        let mut invalid = map.clone();
        invalid["plan"]["spans"]["pass"]["west_bank"][field] = json!(1);
        assert!(
            serde_json::from_value::<Command>(invalid)
                .unwrap_err()
                .to_string()
                .contains(field)
        );
    }
    for (z, y) in [(5., 5.000001), (-5., 4.999999)] {
        map["plan"]["spans"]["pass"]["west_bank"] = json!({"length":2,"height":y,"link_z":z});
        send(&mut s, map.clone());
        let end = stepped_forecast(&mut s, trip(json!({"points":[[-9,z],[-7,z]]}), 2.), 60);
        assert_eq!(end["tick"], 60);
        assert_eq!(end["distance"], 2.);
        assert_eq!(end["level"], "pass");
        assert_eq!(end["points"][0][1], end["position"][1]);
    }
    for points in [
        [[-9., 0.], [-7., 0.]],
        [[-8.5, -5.], [-7., -5.]],
        [[7., 1.], [9., 1.]],
        [[-9., -5.], [-7., -5.00000001]],
    ] {
        reject(&mut s, trip(json!({"points":points}), 2.), "no connection");
    }
    for points in [
        [[9., 2.], [9., 7.]],
        [[9., 2.], [9., 5.71]],
        [[9., 2.], [8.29, 2.]],
    ] {
        reject(
            &mut s,
            trip(json!({"points":points}), 0.6),
            "full-width support",
        );
    }
    for points in [
        [[9., 2.], [8.98, 2.]],
        [[9., 2.], [9., 5.01]],
        [[18.01, 2.], [18.01, 3.]],
    ] {
        reject(
            &mut s,
            json!({"op":"road","id":"lane","level":"ground","points":points}),
            "bank rim",
        );
    }
}

#[test]
fn generated_lanes_end_on_their_own_bank_beside_relief() {
    let [mut map, _] = scene();
    let mut s = Session::default();
    let plan = &mut map["plan"];
    plan["auto_roads"] = json!(true);
    for side in ["west", "east"] {
        plan["roads"]
            .as_object_mut()
            .unwrap()
            .remove(&format!("{side}_lane"));
    }
    plan["relief"] = json!({"seed":73,"peak":12,"half_pass":18});
    // The deck fits but the banks intrude one metre into ungraded relief.
    reject(&mut s, map.clone(), "ungraded relief band");
    for side in ["west_bank", "east_bank"] {
        map["plan"]["spans"]["pass"][side]["length"] = json!(10);
    }
    send(&mut s, map);
    let snap = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        snap["generated_roads"],
        json!([
            {"level":"ground","points":[[9.25,0.],[9.,0.]]},
            {"level":"ground","points":[[-9.25,0.],[-9.,0.]]}
        ])
    );
    let path = send(&mut s, json!({"op":"route","from":"west","to":"east"}));
    let end = stepped_forecast(&mut s, trip(json!({"via":path["via"]}), 0.6), 690);
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["distance"], 23.);
    reject(
        &mut s,
        json!({"op":"route","from":"north","to":"east"}),
        "no road connection",
    );
}

fn wide_pass() -> Value {
    let [mut map, _] = scene();
    let plan = &mut map["plan"];
    plan["sites"] = json!({});
    plan["roads"] = json!({});
    let span = &mut plan["spans"]["pass"];
    span["size"] = json!([32, 12]);
    for bank in ["east_bank", "west_bank"] {
        span[bank]["length"] = json!(16);
    }
    map
}

fn bank_hit(s: &mut Session, [x, z]: [f64; 2], [u, v]: [f64; 2]) -> Value {
    send(
        s,
        json!({"op":"sweep","from":[x,2,z],"to":[u,2,v],"size":[0.6,0.6,0.6]}),
    )["hit"]
        .take()
}

fn contact(hit: &Value, x: f64, z: f64) {
    assert_eq!(hit["part"], "terrace");
    assert_eq!(hit["level"], "ground");
    assert_eq!(hit["position"], json!([x, 2., z]));
}

#[test]
fn sweeps_and_picks_reach_the_outer_and_side_walls_of_both_banks() {
    for (map, end) in [(scene()[0].clone(), 19.), (wide_pass(), 32.)] {
        let mut s = Session::default();
        send(&mut s, map);
        for side in [-1., 1.] {
            let outer = side * end;
            let x = outer - side * 2.;
            for (at, normal, yaw) in [
                ([outer, 0.], [side, 0.], side * 90.),
                ([x, -6.], [0., -1.], 180.),
                ([x, 6.], [0., 1.], 0.),
            ] {
                let offset = |r: f64| [at[0] + r * normal[0], at[1] + r * normal[1]];
                let [u, v] = offset(0.3);
                contact(&bank_hit(&mut s, offset(3.), offset(-1.)), u, v);
                let pick = send(
                    &mut s,
                    json!({"op":"pick","camera":{"target":at,"target_y":2,"yaw":yaw,"span":12},"pixel":[480,300]}),
                );
                assert_eq!(pick["terrain"], "terrace");
                assert_eq!(pick["level"], "ground");
                near(&pick["elevation"], 2.);
                near(&pick["ground"][0], at[0]);
                near(&pick["ground"][1], at[1]);
            }
        }
    }
}

#[test]
fn bank_corners_are_closed_but_not_padded() {
    let mut s = Session::default();
    send(&mut s, wide_pass());
    for x in [-1., 1.] {
        for z in [-1., 1.] {
            let corner = [32.3 * x, 6.3 * z];
            for approach in [[2. * x, 0.], [0., 2. * z], [2. * x, 2. * z]] {
                let at = |r: f64| [corner[0] + r * approach[0], corner[1] + r * approach[1]];
                contact(&bank_hit(&mut s, at(1.), at(-1.)), corner[0], corner[1]);
            }
            let u = (32.3 + 1e-8) * x;
            let v = (6.3 + 1e-8) * z;
            assert!(bank_hit(&mut s, [u, 9. * z], [u, 3. * z]).is_null());
            assert!(bank_hit(&mut s, [35. * x, v], [29. * x, v]).is_null());
        }
    }
}

#[test]
fn the_only_door_on_a_deck_can_receive_a_delivery() {
    let mut map = wide_pass();
    map["plan"]["auto_roads"] = json!(true);
    map["plan"]["sites"]["source"] =
        json!({"center":[-24,0],"size":[4,5],"door":"east","door_angle":90});
    let mill = json!({"center":[-9,0],"size":[4,5],"door":"west","door_angle":90});
    let route = json!({"op":"route","from":"source","to":"mill"});
    let delivery = json!({"op":"traffic","flows":[{"from":"source","to":"mill","count":1,"interval_ticks":24,"cargo":"crate"}]});
    for live in [true, false] {
        let mut s = Session::default();
        send(&mut s, map.clone());
        let empty = send(&mut s, json!({"op":"inspect"}));
        assert_eq!(empty["paths"].as_object().unwrap().len(), 1);
        if live {
            let mut add = mill.clone();
            add["op"] = json!("site");
            add["id"] = json!("mill");
            send(&mut s, add);
        } else {
            let mut full = map.clone();
            full["plan"]["sites"]["mill"] = mill.clone();
            send(&mut s, full);
        }
        let paths = send(&mut s, json!({"op":"inspect"}));
        assert_eq!(paths["paths"]["source"], empty["paths"]["source"]);
        assert_eq!(paths["paths"]["mill"]["level"], "pass");
        let way = send(&mut s, route.clone());
        assert_eq!(way["via"][3], json!({"at":[-17.,0.],"level":"ground"}));
        assert_eq!(way["via"][4], json!({"at":[-15.,0.],"level":"pass"}));
        send(&mut s, delivery.clone());
        let end = send(&mut s, json!({"op":"step","ticks":360}));
        assert_eq!(end["agents"][0]["arrived_at"], 360);
        assert_eq!(end["lanes"][0]["manifest"]["delivered"], 1);
        send(&mut s, json!({"op":"remove","id":"mill"}));
        assert_eq!(send(&mut s, json!({"op":"inspect"})), empty);
        reject(&mut s, route.clone(), "no connected path for mill");
        reject(
            &mut s,
            delivery.clone(),
            "doorway requires a building: mill",
        );
    }
}

fn compare_bank_probes(s: &mut Session, fresh: &mut Session, points: &[[f64; 3]]) {
    for &[x, y, z] in points {
        for probe in [
            json!({"op":"surface","at":[x,z]}),
            json!({"op":"sweep","from":[x,6,z],"to":[x,1,z],"size":[0.6,0.6,0.6]}),
            json!({"op":"shelter","at":[x,2,z]}),
            json!({"op":"pick","camera":{"target":[x,z],"target_y":y,"yaw":0,"span":10},"pixel":[480,300]}),
        ] {
            let expected = send(fresh, probe.clone());
            assert_eq!(send(s, probe.clone()), expected, "{probe}");
        }
    }
}

fn compare_banks(s: &mut Session, expected: Value) {
    let mut fresh = Session::default();
    send(&mut fresh, expected);
    // Probe both the old and replacement footprints, including the
    // old scene's west bank at [-12,0] after returning to bare ground.
    compare_bank_probes(s, &mut fresh, &[-12., 12., 38., 62.].map(|x| [x, 5., 0.]));
}

#[test]
fn bank_probes_follow_only_committed_layouts() {
    let [mut map, _] = scene();
    map["plan"]["sites"] = json!({});
    map["plan"]["roads"] = json!({});
    let mut moved = map.clone();
    moved["plan"]["spans"]["pass"]["center"] = json!([50, 0]);
    let mut s = Session::default();
    send(&mut s, map.clone());
    compare_banks(&mut s, map.clone());
    // Fail after the new spans have been built, while seating a site.
    let mut invalid = moved.clone();
    invalid["plan"]["sites"]["bad"] = json!({"center":[42,0],"size":[4,5],"door":"east"});
    reject(&mut s, invalid, "span edge");
    compare_banks(&mut s, map.clone());
    send(&mut s, moved.clone());
    compare_banks(&mut s, moved);
    for cmd in [
        json!({"op":"map","plan":{"sites":{}}}),
        json!({"op":"reset"}),
        json!({"op":"generate","recipe":{"seed":17,"trees":0,"rocks":0}}),
    ] {
        send(&mut s, map.clone());
        send(&mut s, cmd.clone());
        compare_banks(&mut s, cmd);
    }
}

// The live edit must agree with loading the finished plan. Try the
// conflicting edit with the crate halfway across, not in an idle world.
fn check_bank_edit(
    s: &mut Session,
    expected: Value,
    traffic: Value,
    points: &[[f64; 3]],
    refused: Value,
    reason: &str,
) {
    let mut fresh = Session::default();
    send(&mut fresh, expected);
    // A replacement road changes the saved plan even where the bank
    // surface stays exactly the same.
    assert_eq!(json!(s.world), json!(fresh.world));
    compare_bank_probes(s, &mut fresh, points);
    send(s, traffic.clone());
    let before = send(s, json!({"op":"step","ticks":360}));
    assert_eq!(before["agents"][0]["level"], "pass");
    reject(s, refused, reason);
    assert_eq!(json!(s.world), json!(fresh.world));
    compare_bank_probes(s, &mut fresh, points);
    assert_eq!(send(s, json!({"op":"step","ticks":0})), before);

    send(&mut fresh, traffic);
    let end = send(s, json!({"op":"step","ticks":360}));
    assert_eq!(end, send(&mut fresh, json!({"op":"step","ticks":720})));
    assert_eq!(end["agents"][0]["arrived_at"], 720);
    assert_eq!(end["lanes"][0]["manifest"]["delivered"], 1);
}

#[test]
fn bank_probes_follow_relief_edits() {
    let [mut map, traffic] = scene();
    // Keep the doors at ±11.5 m but pull the plot setbacks inside
    // ±17 m. Only the banks reach ±18 m.
    for (side, x, door) in [("west", -13, "east"), ("east", 13, "west")] {
        map["plan"]["sites"][side] =
            json!({"center":[x,0],"size":[3,5],"door":door,"door_angle":90});
        map["plan"]["spans"]["pass"][format!("{side}_bank")]["length"] = json!(10);
    }
    let mut s = Session::default();
    send(&mut s, map.clone());
    let mut relief = json!({"seed":73,"peak":4,"half_pass":18});
    send(&mut s, json!({"op":"relief","plan":relief}));
    map["plan"]["relief"] = relief.clone();
    relief["half_pass"] = json!(17);
    check_bank_edit(
        &mut s,
        map,
        traffic,
        &[[-17., 5., 3.], [17., 5., 3.], [38., 1.1, 0.]],
        json!({"op":"relief","plan":relief}),
        "ungraded relief band",
    );
}

#[test]
fn bank_probes_follow_lane_replacements() {
    let [mut map, traffic] = scene();
    let mut s = Session::default();
    send(&mut s, map.clone());
    // The 2 m road just touches the bank edge at z=6.
    let lane = |z: f64| {
        json!({"op":"road","id":"east_lane","level":"ground",
        "points":[[9,0],[9.75,0],[9.75,z]]})
    };
    send(&mut s, lane(5.));
    map["plan"]["roads"]["east_lane"]["points"] = lane(5.)["points"].take();
    check_bank_edit(
        &mut s,
        map,
        traffic,
        &[[-17., 5., 3.], [9.75, 5., 5.], [17., 5., 3.]],
        lane(5.01),
        "bank rim",
    );
}

#[test]
fn bank_probes_follow_stair_moves() {
    let [mut map, traffic] = read_delivery(include_str!("../../scenes/terrace-rim.jsonl"));
    let mut s = Session::default();
    send(&mut s, map.clone());
    send(&mut s, json!({"op":"move_stairs","x":12}));
    map["plan"]["terrace"]["stair_x"] = json!(12);
    // Probe the south bank and both stair footprints. At x=7.75 the
    // flight clears the roads but violates the span's base clearance.
    check_bank_edit(
        &mut s,
        map,
        traffic,
        &[[1., 3.6, 9.], [-12., 2.7, -5.25], [12., 2.7, -5.25]],
        json!({"op":"move_stairs","x":7.75}),
        "overlaps raised terrace",
    );
}

#[test]
fn bank_probes_and_cutaway_agree_at_both_ends() {
    let mut s = Session::default();
    send(&mut s, scene()[0].clone());
    for x in [-9_f64, -8., -7., 7., 8., 9.] {
        let (level, part) = if x.abs() <= 8. {
            ("pass", "span")
        } else {
            ("ground", "terrace")
        };
        let at = [x, 0.];
        let surface = send(&mut s, json!({"op":"surface","at":at}));
        assert_eq!(surface["level"], level);
        assert_eq!(surface["part"], part);
        assert_eq!(surface["elevation"], 5.);
        for cutaway in [None, Some("pass")] {
            let pick = send(
                &mut s,
                json!({"op":"pick","camera":{"target":at,"target_y":5,"yaw":0,"span":16},"pixel":[480,300],"cutaway":cutaway}),
            );
            assert_eq!(pick["terrain"], part);
            assert_eq!(pick["level"], level);
            near(&pick["elevation"], 5.);
        }
        let down = send(
            &mut s,
            json!({"op":"sweep","from":[x,6,0],"to":[x,4,0],"size":[0.1,0.1,0.1]}),
        );
        assert_eq!(down["hit"]["level"], level);
        near(&down["hit"]["distance"], 0.95);
        let rain = send(&mut s, json!({"op":"shelter","at":[x,4,0]}));
        assert_eq!(rain["cover"]["level"], level);
        assert!(send(&mut s, json!({"op":"shelter","at":[x,5.1,0]}))["cover"].is_null());
    }
}
