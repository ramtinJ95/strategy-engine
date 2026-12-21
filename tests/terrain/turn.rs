use super::{reject, send, trip};
use serde_json::{Value, json};
use strategy_engine::{Command, MotionStatus, Session};

const TURNED: &str = include_str!("../../scenes/turned-ridge.jsonl");
const SHELF: &str = include_str!("../../scenes/terrace-rim.jsonl");

fn plain() -> Value {
    json!({"op":"map","plan":{"sites":{},"spans":{"ridge":{
        "center":[0,0],"size":[16,12],"height":5,"clear_height":3.25,
        "opening_width":5,"orientation":"north_south"}}}})
}

#[test]
fn the_plan_records_only_a_supported_turn() {
    let mut s = Session::default();
    let mut map = plain();
    for invalid in [
        json!("north"),
        json!(90),
        Value::Null,
        json!({"north_south":null}),
    ] {
        map["plan"]["spans"]["ridge"]["orientation"] = invalid;
        assert!(serde_json::from_value::<Command>(map.clone()).is_err());
    }
    for field in ["stair_x", "east_bank", "west_bank"] {
        let mut map = plain();
        map["plan"]["spans"]["ridge"][field] = if field == "stair_x" {
            json!(-5)
        } else {
            json!({"length":4,"height":5})
        };
        reject(
            &mut s,
            map,
            "north_south spans do not support stairs or banks",
        );
    }
    let mut conflict = plain();
    let span = &mut conflict["plan"]["spans"]["ridge"];
    span["north_bank"] = json!({"length":2,"height":5,"link_x":1,"link_z":0});
    let err = serde_json::from_value::<Command>(conflict.clone()).unwrap_err();
    assert!(err.to_string().contains("link_z"));
    let span = &mut conflict["plan"]["spans"]["ridge"];
    span["north_bank"].as_object_mut().unwrap().remove("link_z");
    span["orientation"] = json!("east_west");
    reject(&mut s, conflict, "north_bank or south_bank");
    for (name, expected) in [("north_south", Some("north_south")), ("east_west", None)] {
        map["plan"]["spans"]["ridge"]["orientation"] = json!(name);
        send(&mut s, map.clone());
        let plan = serde_json::to_value(&s.world).unwrap();
        let saved = plan["spans"]["ridge"].get("orientation");
        assert_eq!(saved.cloned(), expected.map(Value::from));
        let snapshot = send(&mut s, json!({"op":"inspect"}));
        send(&mut s, json!({"op":"map","plan":plan}));
        assert_eq!(send(&mut s, json!({"op":"inspect"})), snapshot);
    }
}

// Use world intervals, not a production rectangle, for both the named and
// inferred levels. Compare directly at the faces: subtracting the centre
// first can round a one-ULP miss back onto a closed boundary.
#[test]
fn closed_rims_and_open_passage_agree_with_vertical_rays() {
    let mut s = Session::default();
    for (length, depth, gap) in [(16., 6., 2.5), (37., 13., 7.), (256., 64., 248.)] {
        for (u, v) in [(0., 0.), (-31., 17.), (31., -17.), (8192., -128.)] {
            for turn in [false, true] {
                let at = |a, b| if turn { [b, a] } else { [a, b] };
                let mut map = plain();
                let span = &mut map["plan"]["spans"]["ridge"];
                span["center"] = json!(at(u, v));
                span["size"] = json!([length, depth]);
                span["opening_width"] = json!(gap);
                if !turn {
                    span.as_object_mut().unwrap().remove("orientation");
                }
                send(&mut s, map);
                let (lo, hi) = (u - length / 2., u + length / 2.);
                let (left, right) = (u - gap / 2., u + gap / 2.);
                let (near, far) = (v - depth / 2., v + depth / 2.);
                let around = |a: f64| [a.next_down(), a, a.next_up()];
                for a in [lo, left, u, right, hi].into_iter().flat_map(around) {
                    for b in [near, v, far].into_iter().flat_map(around) {
                        let [x, z] = at(a, b);
                        let deck = lo <= a && a <= hi && near <= b && b <= far;
                        let tunnel = deck && left < a && a < right;
                        let support = |level| s.world.surface_at([x, z].into(), level);
                        assert_eq!(
                            support(Some("ridge")).ok().map(|p| p.elevation),
                            deck.then_some(5.)
                        );
                        assert_eq!(support(Some("ground")).is_ok(), !deck || tunnel);
                        assert_eq!(
                            support(None).ok().map(|p| p.level),
                            (!tunnel).then_some(if deck { "ridge" } else { "ground" })
                        );
                        let cover = s.world.shelter([x, 1., z], [0.; 2]).unwrap();
                        assert_eq!(
                            cover.map(|hit| (hit.level.unwrap(), hit.position.y)),
                            deck.then(|| ("ridge".into(), if tunnel { 3.25 } else { 1. }))
                        );
                    }
                }
                for cut in [false, true] {
                    let pick = send(
                        &mut s,
                        json!({"op":"pick","camera":{"target":at(u,v),
                        "tilt":75,"yaw":if turn {90} else {0}},"pixel":[480,300],
                        "cutaway":cut.then_some("ridge")}),
                    );
                    assert_eq!(pick["level"], if cut { "ground" } else { "ridge" });
                    assert_eq!(pick["elevation"], if cut { 0. } else { 5. });
                }
                for side in [-1., 1.] {
                    let [x, z] = at(u, v);
                    let [end_x, end_z] = at(u + side * length / 2., v);
                    let hit = s
                        .world
                        .sweep([x, 1., z], [end_x, 1., end_z], [0.5; 3])
                        .unwrap()
                        .unwrap();
                    assert_eq!(hit.level.as_deref(), Some("ridge"));
                    assert!((hit.distance - (gap / 2. - 0.25)).abs() < 1e-12);
                }
            }
        }
    }
}

#[test]
fn turned_mouth_caps_count_toward_base_separation() {
    let mut s = Session::default();
    let mut map = plain();
    let spans = &mut map["plan"]["spans"];
    spans["ridge"]["size"] = json!([16, 6]);
    spans["other"] = spans["ridge"].clone();
    // Two 3 m half-depths, two 2 m landings, and a strict half-metre gap.
    spans["other"]["center"] = json!([10.5, 0]);
    reject(&mut s, map.clone(), "overlaps another span");
    map["plan"]["spans"]["other"]["center"] = json!([10.5_f64.next_up(), 0]);
    send(&mut s, map);
}

#[test]
fn passage_and_deck_restrict_the_entire_road_and_its_caps() {
    let mut s = Session::default();
    send(&mut s, plain());
    let road = |level: Option<&str>, points: [[f64; 2]; 2]| json!({"op":"road","id":"r","level":level,"points":points});
    let lower = [[-9., 1.5], [9., 1.5]];
    let upper = [[5., 7.], [5., -7.]];
    for p in [lower, upper] {
        reject(&mut s, road(None, p), "specify a level");
    }
    send(&mut s, road(Some("ground"), lower));
    send(&mut s, road(Some("ridge"), upper));
    reject(
        &mut s,
        road(Some("ground"), [lower[0], [9., 1.51]]),
        "intersects a shoulder",
    );
    for point in [[5.01, 0.], [0., 7.01]] {
        reject(
            &mut s,
            road(Some("ridge"), [point, upper[1]]),
            "would leave the deck",
        );
    }
    let svg = send(&mut s, json!({"op":"preview"}));
    let svg = svg["svg"].as_str().unwrap();
    assert!(svg.contains(r#"<rect x="-6" y="-8" width="12" height="16""#));
    assert!(svg.contains(r#"points="-7,0 7,0 ""#));
    assert!(svg.contains(r#"points="0,-3.5 0,3.5 ""#));
}

#[test]
fn swapped_walks_match_every_tick_including_blocked_approaches() {
    let mut twins = [Session::default(), Session::default()];
    let mut ew = plain();
    ew["plan"]["spans"]["ridge"]
        .as_object_mut()
        .unwrap()
        .remove("orientation");
    send(&mut twins[0], ew);
    send(&mut twins[1], plain());
    for width in [0.1, 0.5, 0.6, 0.8, 1.25, 2.] {
        for d in [-1., 1.] {
            for (level, points, blocked) in [
                ("ridge", [[-7. * d, 5.], [7. * d, 5.]], false),
                ("ground", [[1., -9. * d], [1., 9. * d]], false),
                ("ground", [[2.5 * d, -9. * d], [2.5 * d, 9. * d]], true),
            ] {
                for (s, path) in twins.iter_mut().zip([points, points.map(|[x, z]| [z, x])]) {
                    let cmd = trip(json!({"on":{"level":level,"points":path}}), width);
                    send(s, cmd);
                }
                for tick in 0..=540 {
                    let [a, b] = twins.each_ref().map(|s| s.motion().unwrap());
                    assert_eq!(a.tick, tick);
                    assert_eq!(
                        [a.position.x, a.position.y, a.position.z],
                        [b.position.z, b.position.y, b.position.x]
                    );
                    assert_eq!(a.level.as_deref(), Some(level));
                    assert_eq!(
                        (&a.level, a.tick, a.distance),
                        (&b.level, b.tick, b.distance)
                    );
                    if !matches!(a.status, MotionStatus::Moving) {
                        for m in [a, b] {
                            match &m.status {
                                MotionStatus::Blocked { hit } if blocked => {
                                    assert_eq!(hit.level.as_deref(), Some("ridge"));
                                    assert!((m.distance - (3. - width / 2.)).abs() < 1e-12);
                                }
                                MotionStatus::Arrived if !blocked => {
                                    assert_eq!(tick, if level == "ground" { 540 } else { 420 });
                                }
                                status => panic!("unexpected {status:?}"),
                            }
                        }
                        break;
                    }
                    assert!(a.tick < 540);
                    for s in &mut twins {
                        s.execute(Command::Step { ticks: 1 }).unwrap();
                    }
                }
            }
        }
    }
}

fn crossing(turned: bool) -> Session {
    let mut s = Session::default();
    let mut scene = if turned { TURNED } else { super::RIDGE }.lines();
    let mut map: Value = serde_json::from_str(scene.next().unwrap()).unwrap();
    if !turned {
        // Strip the flight and both stair roads from the original scene.
        map["plan"]["spans"]["ridge"]
            .as_object_mut()
            .unwrap()
            .remove("stair_x");
        map["plan"]["roads"] = json!({});
        map["plan"]["auto_roads"] = json!(false);
    }
    send(&mut s, map);
    if !turned {
        for line in include_str!("layered-roads.jsonl").lines() {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
    }
    for line in scene {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

#[test]
fn turning_the_graph_preserves_both_trips_without_adding_a_junction() {
    let mut s = crossing(true);
    let mut twin = crossing(false);
    let snapshot = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        snapshot["crossings"]["ridge"],
        json!({"ground":[[-7.,0.],[7.,0.]],"upper":[[0.,-3.5],[0.,3.5]]})
    );
    reject(
        &mut s,
        json!({"op":"route","from":"north","to":"west"}),
        "no road connection",
    );
    for (level, landing) in [("ridge", 3.5), ("ground", 7.)] {
        let deck = level == "ridge";
        for (session, vertical) in [(&mut s, deck), (&mut twin, !deck)] {
            let (from, to) = if vertical {
                ("north", "south")
            } else {
                ("west", "east")
            };
            let route = send(session, json!({"op":"route","from":from,"to":to}));
            let stops = [
                -11.5, -10.75, -9.25, -landing, 0., landing, 9.25, 10.75, 11.5,
            ];
            let expected = stops.map(|p| {
                let at = if vertical { [0., p] } else { [p, 0.] };
                json!({"at":at,"level":level})
            });
            assert_eq!(route["via"], json!(expected));
        }
    }
    for tick in 0..720 {
        let agents = &s.traffic().unwrap().agents;
        for (i, a) in agents.iter().enumerate() {
            let p = a.position.unwrap();
            let q = twin.traffic().unwrap().agents[i].position.unwrap();
            assert_eq!([p.x, p.y, p.z], [q.z, q.y, q.x]);
            let d = tick as f64 / 30. - 12.;
            assert_eq!(
                a.level.as_deref(),
                Some(if i == 0 { "ridge" } else { "ground" })
            );
            assert!((p.x - if i == 0 { 0. } else { d }).abs() < 1e-12);
            assert!((p.z - if i == 0 { d } else { 0. }).abs() < 1e-12);
        }
        let [a, b] = [0, 1].map(|i| agents[i].position.unwrap());
        assert_eq!(a.y - b.y, 5.);
        if tick == 360 {
            assert_eq!([a.x, a.z, b.x, b.z], [0.; 4]);
        }
        s.execute(Command::Step { ticks: 1 }).unwrap();
        twin.execute(Command::Step { ticks: 1 }).unwrap();
    }
    for session in [s, twin] {
        for a in &session.traffic().unwrap().agents {
            assert_eq!((a.arrived_at, a.wait_ticks), (Some(720), 0));
        }
    }
}

#[test]
fn blocked_off_centre_exit_stays_on_deck() {
    let mut s = Session::default();
    let mut map = plain();
    let span = &mut map["plan"]["spans"]["ridge"];
    span["size"] = json!([32, 16]);
    span["south_bank"] = json!({"length":16,"height":5,"link_x":2});
    map["plan"]["sites"]["hut"] =
        json!({"center":[2,21],"size":[6,6],"door":"north","door_angle":90});
    send(&mut s, map);
    let cmd = trip(json!({"points":[[2,15],[2,17]]}), 2.);
    let stop = super::stepped_forecast(&mut s, cmd, 30);
    assert_eq!(stop["tick"], 27);
    assert_eq!(stop["status"], "blocked");
    assert_eq!(stop["level"], "ridge");
    assert_eq!(stop["hit"]["part"], "door");
    assert_eq!(stop["hit"]["level"], "ground");
    reject(
        &mut s,
        json!({"op":"road","id":"r","points":[[2.5,15.5],[2.5,16.5]],"level":"ground"}),
        "ground [2,17], ridge [2,15]",
    );
    let svg = send(&mut s, json!({"op":"preview"}));
    let svg = svg["svg"].as_str().unwrap();
    assert!(svg.contains(r#"<rect x="-8" y="16" width="16" height="16""#));
    assert!(svg.contains(r#"points="2,17 2,15 ""#));
}

fn cross(s: &mut Session, [a, b]: [[f64; 2]; 2], turned: bool, u: f64) {
    for width in [0.1, 0.5, 0.8, 2.] {
        send(s, trip(json!({"points":[a,b]}), width));
        for tick in 0..=60 {
            let m = s.motion().unwrap();
            let p = m.position;
            let t = f64::from(tick) / 60.;
            assert!((p.x - (a[0] + t * (b[0] - a[0]))).abs() < 1e-12);
            assert!((p.z - (a[1] + t * (b[1] - a[1]))).abs() < 1e-12);
            let along = if turned { p.z } else { p.x };
            let deck = (u - 8. ..=u + 8.).contains(&along);
            assert_eq!(
                m.level.as_deref(),
                Some(if deck { "ridge" } else { "ground" })
            );
            assert_eq!(matches!(m.status, MotionStatus::Arrived), tick == 60);
            if tick < 60 {
                s.execute(Command::Step { ticks: 1 }).unwrap();
            }
        }
    }
}

// Reflect the end, transpose and translate literal world intervals.
// Probe both faces of the 2 m bank, including one ULP beyond the corners.
#[test]
fn thin_banks_have_closed_faces_and_exactly_one_crossing() {
    let mut s = Session::default();
    for (u, v) in [(0., 0.), (-31., 17.), (31., -17.)] {
        for (turned, names, key) in [
            (false, ["west", "east"], "link_z"),
            (true, ["north", "south"], "link_x"),
        ] {
            let at = |a, b| if turned { [b, a] } else { [a, b] };
            for (end, sign) in names.into_iter().zip([-1., 1.]) {
                let mut map = plain();
                let span = &mut map["plan"]["spans"]["ridge"];
                if !turned {
                    span["orientation"] = json!("east_west");
                }
                span["center"] = json!(at(u, v));
                let bank = format!("{end}_bank");
                let rim = u + sign * 8.;
                for link in [v - 5., v + 2., v + 5.] {
                    map["plan"]["spans"]["ridge"][&bank] =
                        json!({"length":2,"height":5,(key):link});
                    send(&mut s, map.clone());
                    let pair = [at(rim + sign, link), at(rim - sign, link)];
                    let snap = send(&mut s, json!({"op":"inspect"}));
                    assert_eq!(snap["crossings"]["ridge"][end], json!(pair));
                    for i in [0, 1] {
                        let mut wrong = pair;
                        wrong[i][usize::from(!turned)] -= 0.01;
                        reject(&mut s, trip(json!({"points":wrong}), 0.1), "no connection");
                    }
                    cross(&mut s, pair, turned, u);
                    cross(&mut s, [pair[1], pair[0]], turned, u);
                }
                let around = |a: f64| [a.next_down(), a, a.next_up()];
                for a in [rim, rim + 2. * sign].into_iter().flat_map(around) {
                    for b in [v - 6., v + 6.].into_iter().flat_map(around) {
                        let [x, z] = at(a, b);
                        let solid =
                            (v - 6. ..=v + 6.).contains(&b) && (u - 10. ..=u + 10.).contains(&a);
                        let deck = solid && (u - 8. ..=u + 8.).contains(&a);
                        let level = if deck { "ridge" } else { "ground" };
                        let surface = s.world.surface_at([x, z].into(), None).unwrap();
                        assert_eq!(
                            (surface.level, surface.elevation),
                            (level, if solid { 5. } else { 0. })
                        );
                        let rain = s.world.shelter([x, 1., z], [0.; 2]).unwrap();
                        assert_eq!(rain.and_then(|h| h.level), solid.then(|| level.into()));
                    }
                }
                map["plan"]["spans"]["ridge"][&bank][key] = json!((v + 5.).next_up());
                reject(&mut s, map, "must leave 2 m");
            }
        }
    }
}

// Rotate a west bank onto a north shelf, reflect the link and translate.
// The shelf is unbounded across the face but the deck ends at v +/- 6.
#[test]
fn terrace_rim_uses_both_landings_and_the_complete_strip() {
    let mut s = Session::default();
    for (u, v) in [(0., 0.), (-31., 17.), (31., -17.)] {
        let rim: f64 = u - 8.;
        for side in [-1., 1.] {
            let x: f64 = v + 5. * side;
            for turned in [true, false] {
                let at = |a, b| if turned { [b, a] } else { [a, b] };
                let mut map = plain();
                let span = &mut map["plan"]["spans"]["ridge"];
                span["center"] = json!(at(u, v));
                span["height"] = json!(3.6);
                let end = if turned {
                    span["north_terrace_x"] = json!(x);
                    map["plan"]["terrace"] = json!({"edge_z":rim,"steps":20,"stair_x":v-12.});
                    "north"
                } else {
                    span["orientation"] = json!("east_west");
                    span["west_bank"] = json!({"length":2,"height":3.6,"link_z":x});
                    "west"
                };
                send(&mut s, map);
                let pair = [at(rim - 1., x), at(rim + 1., x)];
                let snap = send(&mut s, json!({"op":"inspect"}));
                assert_eq!(snap["crossings"]["ridge"][end], json!(pair));
                for a in [rim.next_down(), rim, rim.next_up()] {
                    for b in [x - 1., x, x + 1.] {
                        let [px, pz] = at(a, b);
                        let level = if a >= rim { "ridge" } else { "ground" };
                        let surface = s.world.surface_at([px, pz].into(), None).unwrap();
                        assert_eq!(surface.level, level);
                        assert_eq!(surface.elevation, if turned { 20. * 0.18 } else { 3.6 });
                        let rain = s.world.shelter([px, 1., pz], [0.; 2]).unwrap().unwrap();
                        assert_eq!(rain.level.as_deref(), Some(level));
                    }
                }
                cross(&mut s, pair, turned, u);
                cross(&mut s, [pair[1], pair[0]], turned, u);
                for i in [0, 1] {
                    let mut wrong = pair;
                    let axis = usize::from(!turned);
                    wrong[i][axis] = x - 0.01 * side;
                    reject(&mut s, trip(json!({"points":wrong}), 0.1), "no connection");
                    wrong[i][axis] = if side < 0. {
                        x.next_down()
                    } else {
                        x.next_up()
                    };
                    for width in [0.1, 2.] {
                        let cmd = trip(json!({"points":wrong}), width);
                        let inset = v - 6. + width / 2. ..=v + 6. - width / 2.;
                        if inset.contains(&wrong[i][axis]) {
                            send(&mut s, cmd);
                        } else {
                            reject(&mut s, cmd, "no connection");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn terrace_rim_pick_keeps_height_and_fractional_pixels() {
    let mut s = Session::default();
    send(
        &mut s,
        serde_json::from_str(SHELF.lines().next().unwrap()).unwrap(),
    );
    // At 249°, lowering the aim to f32(3.6) shifts the ray north by
    // (3.6 - target_y) * cot(75°) * |cos(249°)| ≈ 9 nm at deck height.
    // At 90°, screen right is -Z and each pixel spans 10/100 m.
    for (yaw, span, x, z, owner) in [
        (249, 204, 50., -8., "pass"),
        (90, 10, 50., -8., "pass"),
        (90, 10, 50.000001, -8.0000001, "ground"),
    ] {
        let pick = send(
            &mut s,
            json!({"op":"pick","camera":{"target":[1,-8],"target_y":3.6,
                "yaw":yaw,"tilt":75,"span":span,"size":[100,100]},"pixel":[x,50]}),
        );
        let surface = send(&mut s, json!({"op":"surface","at":[1,z]}));
        assert_eq!(surface["level"], owner);
        assert_eq!(pick["level"], owner, "{pick}");
        assert_eq!(pick["terrain"], surface["part"]);
        assert_eq!(pick["ground"][1], z);
        assert!((pick["ground"][0].as_f64().unwrap() - 1.).abs() < 1e-12);
        assert!((pick["elevation"].as_f64().unwrap() - 3.6).abs() < 1e-12);
    }
}

fn terrace_face(center: f64, length: f64, edge: f64) -> Value {
    let mut cmd: Value = serde_json::from_str(SHELF.lines().next().unwrap()).unwrap();
    let plan = &mut cmd["plan"];
    plan["spans"]["pass"]["center"] = json!([0., center]);
    plan["spans"]["pass"]["size"] = json!([length, 12.]);
    plan["terrace"]["edge_z"] = json!(edge);
    // Only the north face attaches. The free south bank still uses
    // the unmodified binary sum for its exact road endpoints.
    let south = center + length * 0.5;
    let roads = &mut plan["roads"];
    roads["north_lane"]["points"][1][1] = json!(edge - 1.);
    roads["deck"]["points"] = json!([[1, edge + 1.], [1, 0], [1, south - 1.]]);
    roads["south_lane"]["points"][0][1] = json!(south + 1.);
    cmd
}

#[test]
fn decimal_rim_pick_and_surface_agree_at_the_reported_ground() {
    let mut s = Session::default();
    send(&mut s, terrace_face(0.2, 16.2, -7.9));
    let target = [1., -7.9];
    let top = 20. * 0.18;
    for yaw in [0, 22, 45, 90, 135, 180, 225, 249, 270, 300, 315] {
        for tilt in [30, 45, 75, 80] {
            for span in [4, 44, 204] {
                for target_y in [top, 3.6] {
                    let camera = json!({"target":target,"target_y":target_y,
                        "yaw":yaw,"tilt":tilt,"span":span,"size":[100,100]});
                    let pick = send(&mut s, json!({"op":"pick","camera":camera,"pixel":[50,50]}));
                    let ground = &pick["ground"];
                    let surface = send(&mut s, json!({"op":"surface","at":ground}));
                    assert_eq!(pick["level"], surface["level"], "{camera}: {pick}");
                    assert_eq!(pick["terrain"], surface["part"], "{camera}: {pick}");
                    // 3.6 is just above the top. The headline view still
                    // hits at t = 1, but not every oblique view does.
                    if target_y == top || (yaw, tilt, span) == (0, 30, 44) {
                        assert_eq!(*ground, json!(target), "{camera}");
                        assert_eq!(pick["level"], "pass", "{camera}");
                    }
                }
            }
        }
    }
}

#[test]
fn terrace_rim_unit_depth_keeps_the_point_on_the_face_it_names() {
    let top = 20. * 0.18;
    let mut s = Session::default();
    let grade = include_str!("../../scenes/grade.jsonl");
    let bank = [-8.000000000000002, 0.];
    let shelf = [1., -8.000000000000002];
    let beyond = [9., -7.999999999999999];
    let rim = [1., -8.];
    for (scene, target, y, yaw, expected, elevation, terrain) in [
        (SHELF, shelf, top, 0, shelf, top, "terrace"),
        (grade, bank, 5., 22, bank, 5., "terrace"),
        // Just beyond the shelf only its face clips at t=1.
        (SHELF, beyond, top, 0, [9., -8.], top, "terrace"),
        // A 3.6 m aim reports the physical top, not the camera height.
        (SHELF, rim, 3.6, 0, rim, top, "span"),
        // One step below the top clips there too. Clamping the aim
        // alone would leave this point just inside the slab.
        (
            SHELF,
            [1., -7.],
            3.599999999999999,
            0,
            [1., -7.],
            top,
            "span",
        ),
    ] {
        send(
            &mut s,
            serde_json::from_str(scene.lines().next().unwrap()).unwrap(),
        );
        let pick = send(
            &mut s,
            json!({"op":"pick","camera":{"target":target,"target_y":y,
            "yaw":yaw,"tilt":30,"span":44,"size":[100,100]},"pixel":[50,50]}),
        );
        assert_eq!(pick["ground"], json!(expected));
        assert_eq!(pick["terrain"], terrain);
        assert_eq!(pick["elevation"], elevation);
        let surface = send(&mut s, json!({"op":"surface","at":expected}));
        assert_eq!(pick["level"], surface["level"]);
        assert_eq!(pick["terrain"], surface["part"]);
    }
}

#[test]
fn oblique_pick_from_above_the_rim_can_round_back_onto_it() {
    let mut s = Session::default();
    send(
        &mut s,
        serde_json::from_str(SHELF.lines().next().unwrap()).unwrap(),
    );
    let pick = send(
        &mut s,
        json!({"op":"pick","camera":{"target":[-6,-8],"target_y":3.6,
            "yaw":22,"tilt":75,"span":4,"size":[100,100]},"pixel":[50,50]}),
    );
    assert_eq!(pick["level"], "ground");
    assert_eq!(pick["terrain"], "terrace");
    assert_eq!(pick["ground"], json!([-6., -8.]));
    assert_eq!(pick["elevation"], 3.599999999999998);
    let surface = send(&mut s, json!({"op":"surface","at":pick["ground"]}));
    assert_eq!(surface["level"], "pass");
    assert_eq!(surface["part"], "span");
    assert_eq!(surface["elevation"], 20. * 0.18);
}

#[test]
fn decimal_terrace_rim_uses_the_declared_edge_across_map_reloads() {
    let mut s = Session::default();
    let traffic: Value = serde_json::from_str(SHELF.lines().nth(1).unwrap()).unwrap();
    let route = json!({"op":"route","from":"north","to":"south"});
    let decimal = -7.9_f64;
    let raw = decimal.next_up();
    assert_eq!(0.2 - 16.2 * 0.5, raw);
    // Same ID each time. Change just the declared edge, then the length,
    // then the centre. The final decimal correction goes the opposite way.
    for (center, length, edge) in [
        (0.2, 16.2, decimal),
        (0.2, 16.2, raw),
        (0.2, 16.4, -8.),
        (0.3, 16.4, decimal),
        (0.01, 16.1, -8.04),
    ] {
        let cmd = terrace_face(center, length, edge);
        send(&mut s, cmd.clone());
        let saved = serde_json::to_value(&s.world).unwrap();
        assert_eq!(
            saved["spans"]["pass"]["center"],
            cmd["plan"]["spans"]["pass"]["center"]
        );
        assert_eq!(
            saved["spans"]["pass"]["size"],
            cmd["plan"]["spans"]["pass"]["size"]
        );
        assert_eq!(saved["terrace"]["edge_z"], edge);
        assert!(saved["spans"]["pass"].get("resolved_north_z").is_none());
        let observe = |s: &mut Session| {
            for z in [edge.next_down(), edge, edge.next_up()] {
                let surface = send(s, json!({"op":"surface","at":[1,z]}));
                assert_eq!(surface["level"], if z < edge { "ground" } else { "pass" });
                assert_eq!(surface["elevation"], 20. * 0.18);
                // At yaw 90 the centre ray keeps this exact Z, even one
                // representable coordinate either side of the declared rim.
                let pick = send(
                    s,
                    json!({"op":"pick","camera":{"target":[1,z],"target_y":3.6,
                        "yaw":90,"tilt":75,"span":10,"size":[100,100]},"pixel":[50,50]}),
                );
                assert_eq!(pick["level"], surface["level"], "{pick}");
                assert_eq!(pick["terrain"], surface["part"]);
                assert_eq!(pick["ground"][1], z);
            }
            let path = send(s, route.clone());
            assert_eq!(path["via"][3], json!({"at":[1.,edge-1.],"level":"ground"}));
            assert_eq!(path["via"][4], json!({"at":[1.,edge+1.],"level":"pass"}));
            send(s, traffic.clone());
            send(s, json!({"op":"fingerprint"}))
        };
        let first = observe(&mut s);
        send(&mut s, json!({"op":"map","plan":saved}));
        assert_eq!(observe(&mut s), first);
    }
}

#[test]
fn decimal_terrace_rim_rejects_drift_not_just_visible_gaps() {
    let mut s = Session::default();
    let mut cmd = plain();
    let (z, length, edge) = (0.2_f64, 16.2_f64, -7.9_f64);
    for (c, l, e) in [
        (z, length, edge.next_down()),
        (z, length, edge.next_up().next_up()),
        (z.next_down(), length, edge),
        (z.next_up(), length, edge),
        (z, length.next_down(), edge),
        (z, length.next_up(), edge),
        (0.204, length, edge),
        (0.196, length, edge),
    ] {
        let span = &mut cmd["plan"]["spans"]["ridge"];
        span["center"] = json!([0, c]);
        span["size"] = json!([l, 12]);
        span["north_terrace_x"] = json!(1);
        span["height"] = json!(3.6);
        cmd["plan"]["terrace"] = json!({"edge_z":e,"stair_x":-12,"steps":20});
        reject(&mut s, cmd.clone(), "meet the terrace edge exactly");
    }
    cmd["plan"]["spans"]["ridge"]["resolved_north_z"] = json!(edge);
    assert!(serde_json::from_value::<Command>(cmd).is_err());
}

#[test]
fn terrace_rim_requires_a_declared_flush_end() {
    let mut s = Session::default();
    let map: Value = serde_json::from_str(SHELF.lines().next().unwrap()).unwrap();
    for (key, value, reason) in [
        (
            "north_bank",
            json!({"length":2,"height":3.6}),
            "without north_bank",
        ),
        ("stair_x", json!(1), "north terrace"),
        ("orientation", json!("east_west"), "north terrace"),
        ("north_terrace_x", Value::Null, "overlaps raised terrace"),
        (
            "north_terrace_x",
            json!(5_f64.next_up()),
            "full-width support",
        ),
        ("height", json!(3.6_f64.next_up()), "north rim height"),
        (
            "height",
            json!((20. * 0.18_f64).next_down()),
            "north rim height",
        ),
    ] {
        let mut bad = map.clone();
        bad["plan"]["spans"]["pass"][key] = value;
        reject(&mut s, bad, reason);
    }
    for z in [(-8_f64).next_up(), (-8_f64).next_down()] {
        let mut bad = map.clone();
        bad["plan"]["roads"] = json!({});
        bad["plan"]["terrace"]["edge_z"] = json!(z);
        reject(&mut s, bad, "meet the terrace edge exactly");
    }
    let mut missing = map.clone();
    missing["plan"]["terrace"] = Value::Null;
    reject(&mut s, missing, "requires a terrace");

    let mut blocked = map;
    blocked["plan"]["roads"] = json!({});
    blocked["plan"]["sites"] =
        json!({"hut":{"center":[1,-13],"size":[6,6],"door":"south","door_angle":90}});
    send(&mut s, blocked);
    let stop = super::stepped_forecast(&mut s, trip(json!({"points":[[1,-7],[1,-9]]}), 2.), 30);
    assert_eq!(stop["tick"], 27);
    assert_eq!(stop["level"], "pass");
    assert_eq!(stop["hit"]["part"], "door");
    assert_eq!(stop["hit"]["level"], "ground");
}

#[test]
fn terrace_rim_rejects_roads_within_network_tolerance() {
    let mut s = Session::default();
    send(
        &mut s,
        serde_json::from_str(SHELF.lines().next().unwrap()).unwrap(),
    );
    for (level, z, sign) in [("ground", -9., -1.), ("pass", -7., 1.)] {
        let road = |gap: f64| {
            let at = z + sign * gap;
            json!({"op":"road","id":"lane","level":level,"points":[[-4,at],[4,at]]})
        };
        reject(&mut s, road(1e-12), "north terrace landing");
        send(&mut s, road(1e-6));
    }
    let skew = json!({"op":"road","id":"lane","level":"ground",
        "points":[[-7,-9.000000000001],[7,-9.000000000002]]});
    reject(&mut s, skew, "north terrace landing");
}

#[test]
fn terrace_rim_distinguishes_parallel_and_skew_approaches_to_the_landing() {
    let mut s = Session::default();
    send(
        &mut s,
        serde_json::from_str(SHELF.lines().next().unwrap()).unwrap(),
    );
    // Start outside the face (x = -6..6) and end at the exact landing.
    let road =
        |x: f64, z: f64| json!({"op":"road","id":"lane","level":"ground","points":[[x,z],[1,-9]]});
    // The long approach drifts 2e-8 m overall but only 7/101 of that
    // between the west edge and the landing.
    for (x, z) in [(-7., -9.), (-7., -9. - 1e-12), (-100., -9. - 2e-8)] {
        assert_eq!(
            s.execute(serde_json::from_value(road(x, z)).unwrap())
                .unwrap_err(),
            "end the road at the north terrace landing of span pass",
            "x={x}, z={z}"
        );
    }
    assert_eq!(send(&mut s, road(-7., -11.)), json!({"result":"applied"}));
}

#[test]
fn terrace_rim_counts_the_tolerance_at_the_face_edge_from_the_landing() {
    // Put the ground landing at Z = 0 so adding the offset cannot round it.
    let mut map = plain();
    let span = &mut map["plan"]["spans"]["ridge"];
    span["center"] = json!([0, 9]);
    span["height"] = json!(3.6);
    span["north_terrace_x"] = json!(1);
    map["plan"]["terrace"] = json!({"edge_z":1,"steps":20,"stair_x":-12});
    // The east edge (x=6) is halfway from the landing to x=11 in either
    // direction. The skew approach from x=-5 pins the end-to-end 1e-8
    // boundary with the far endpoint inside the face. Both `cap` and `side`
    // refuse it at the limit, so `side`'s clamp alone isn't observable here.
    for (x, from_landing, limit) in [
        (11., true, 2e-8_f64),
        (11., false, 2e-8),
        (-5., false, 1e-8),
    ] {
        let mut s = Session::default();
        send(&mut s, map.clone());
        // Every case adds a new road, never replaces an earlier lane.
        assert_eq!(send(&mut s, json!({"op":"inspect"}))["roads"], json!({}));
        let road = |dz: f64| {
            let mut points = [[x, -dz], [1., 0.]];
            if from_landing {
                points.reverse();
            }
            json!({"op":"road","id":"lane","level":"ground","points":points})
        };
        assert_eq!(
            s.execute(serde_json::from_value(road(limit)).unwrap())
                .unwrap_err(),
            "end the road at the north terrace landing of span ridge",
            "x={x}, from_landing={from_landing}"
        );
        assert_eq!(
            send(&mut s, road(limit.next_up())),
            json!({"result":"applied"})
        );
    }
}

fn automatic_shelf() -> Value {
    let mut map: Value = serde_json::from_str(SHELF.lines().next().unwrap()).unwrap();
    let plan = &mut map["plan"];
    plan["auto_roads"] = json!(true);
    plan["roads"] = json!({});
    plan["spans"]["pass"]["north_terrace_x"] = json!(-5);
    plan["sites"] = json!({
        "shelf":{"center":[-8,-13.25],"size":[5,4],"door":"south","door_angle":90},
        "south":{"center":[-12,9],"size":[5,4],"door":"north","door_angle":90}
    });
    map
}

#[test]
fn terrace_rim_auto_roads_try_the_stairs_after_a_forbidden_shortcut() {
    let mut s = Session::default();
    send(&mut s, automatic_shelf());
    // The 3 m segment east from the shelf runs along the shared face.
    // The 4 m segment west stays outside it and meets the top stair.
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"],
        json!([
            {"level":"ground","points":[[-12.,4.75],[-12.,3.]]},
            {"level":"ground","points":[[-8.,-9.],[-12.,-9.]]}
        ])
    );
    let walk = trip(json!({"between":{"from":"shelf","to":"south"}}), 0.8);
    let end = super::stepped_forecast(&mut s, walk, 900);
    // 19.25 m north-south, 4 m west and 20 rises of 0.18 m at 2 m/s.
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["tick"], 806);
}

#[test]
fn terrace_rim_retry_joins_the_authored_spur() {
    let mut s = Session::default();
    let mut map = automatic_shelf();
    let plan = &mut map["plan"];
    plan["sites"].as_object_mut().unwrap().remove("south");
    plan["terrace"]["stair_x"] = json!(-18);
    plan["roads"]["spur"] = json!({"level":"ground","points":[[-18,-9],[-13,-9]]});
    send(&mut s, map);
    // The 3 m shortcut east is forbidden. The 10 m route west to the stair
    // is already paved for 5 m. Build only the missing half.
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"],
        json!([{"level":"ground","points":[[-8.,-9.],[-13.,-9.]]}])
    );

    assert_eq!(
        view["roads"]["spur"]["points"],
        json!([[-18., -9.], [-13., -9.]])
    );

    // Pinning the missing half suppresses the generated connector.
    let short = json!({"op":"road","id":"short","level":"ground","points":[[-8,-9],[-13,-9]]});
    assert_eq!(send(&mut s, short), json!({"result":"applied"}));
    assert!(s.world.snapshot().generated_roads.is_empty());
}

#[test]
fn terrace_rim_retry_only_shortens_a_visible_join_to_the_same_landing() {
    // At (-8,-9) the nearest portal (-5,-9) is forbidden. Project onto
    // (-13.25,-9.5) + t(0.25,-1): t=13/17. The last segment ends
    // closer but the line to it cuts the house. Try both directions.
    let join = [-13.25 + 0.25 * 13. / 17., -9.5 - 13. / 17.];
    for (stair, points, end) in [
        (
            -18,
            json!([[-18, -9], [-13.25, -9.5], [-13, -10.5], [-12, -11]]),
            join,
        ),
        (
            -18,
            json!([[-12, -11], [-13, -10.5], [-13.25, -9.5], [-18, -9]]),
            join,
        ),
        // (-17,-12) would save only 10 - sqrt(90) m and leave
        // sqrt(10) m to the stair. Not worth the extra walk.
        (-18, json!([[-18, -9], [-15, -18], [-13, -14]]), [-18., -9.]),
        (-18, json!([[-13, -14], [-15, -18], [-18, -9]]), [-18., -9.]),
        // A feeder can itself end at the forbidden portal. Recheck
        // the join, not just the legality of the authored stroke.
        (
            -18,
            json!([[-18, -9], [-18, -20], [-3, -20], [-3, -11], [-5, -9]]),
            [-18., -9.],
        ),
        // The shorter projection is blocked by the same house.
        (-18, json!([[-18, -9], [-15, -15]]), [-18., -9.]),
        // 5.6 m along this elbow fits twice the 3.75 m saved.
        // But the doorstep shifts 0.46 m down the new diagonal;
        // that and the approach reserve exceed half the slack.
        (
            -17,
            json!([[-17, -9], [-17, -10.6], [-13, -10.6]]),
            [-17., -9.],
        ),
        // 7-24-25: a tie does not replace the straight portal retry.
        (-33, json!([[-33, -9], [-33, -18], [-32, -16]]), [-33., -9.]),
    ] {
        let mut s = Session::default();
        let mut map = automatic_shelf();
        let plan = &mut map["plan"];
        plan["sites"].as_object_mut().unwrap().remove("south");
        plan["terrace"]["stair_x"] = json!(stair);
        plan["roads"]["spur"] = json!({"level":"ground","points":points});
        send(&mut s, map);
        let view = send(&mut s, json!({"op":"inspect"}));
        assert_eq!(
            view["generated_roads"],
            json!([{"level":"ground","points":[[-8.,-9.],end]}]),
            "{points}"
        );
    }
}

#[test]
fn terrace_rim_retry_does_not_strand_the_delivery_on_a_detached_spur() {
    let mut s = Session::default();
    let mut map = automatic_shelf();
    let plan = &mut map["plan"];
    plan["terrace"]["stair_x"] = json!(-18);
    plan["sites"]["south"]["center"] = json!([-18, 9]);
    // Joining this road 5 m west instead of continuing to the landing
    // would disconnect the upper house from the only stairs.
    plan["roads"]["spur"] = json!({"level":"ground","points":[[-13,-9],[-13,-11]]});
    send(&mut s, map);
    let walk = trip(json!({"between":{"from":"shelf","to":"south"}}), 0.8);
    let end = super::stepped_forecast(&mut s, walk, 1000);
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["tick"], 806 + 6 * 30); // 6 m farther than the -12 stair.
}

#[test]
fn terrace_rim_retry_keeps_the_other_crate_on_the_way_to_the_stair() {
    // At -18 the long feeder fails the walking bound. At -30 it fits:
    // 31.5 m along f is less than twice (22 - hypot(3, 1.5)).
    // Both shortcuts would miss d, the only way out for b.
    for (stair, a_tick, b_tick) in [(-18, 986, 776), (-30, 1346, 1136)] {
        let mut s = Session::default();
        let mut map = automatic_shelf();
        let plan = &mut map["plan"];
        plan["terrace"]["stair_x"] = json!(stair);
        plan["sites"] = json!({
            "a":{"center":[-8,-12.25],"size":[2,2],"door":"south","door_angle":90},
            "b":{"center":[-15,-12.25],"size":[2,2],"door":"south","door_angle":90},
            "south":{"center":[stair,9],"size":[5,4],"door":"north","door_angle":90}
        });
        plan["roads"] = json!({
            "d":{"level":"ground","points":[[-16,-9],[-14,-9]]},
            "f":{"level":"ground","points":[[stair,-9],[stair,-16],[-11,-16],[-11,-10.5]]}
        });
        send(&mut s, map);
        // Same stairs and door approaches as the 986-tick guide. Starting
        // seven metres farther west saves b 210 ticks. Moving the stairs
        // and destination 12 m west costs both carriers 360 ticks.
        let walk = trip(json!({"between":{"from":"b","to":"south"}}), 0.8);
        let b = super::stepped_forecast(&mut s, walk, 1400);
        assert_eq!(b["tick"], b_tick);
        let flows = ["a", "b"].map(
            |from| json!({"from":from,"to":"south","count":1,"interval_ticks":24,"cargo":"crate"}),
        );
        send(&mut s, json!({"op":"traffic","flows":flows}));
        let end = send(&mut s, json!({"op":"step","ticks":1400}));
        assert_eq!(end["status"], "complete");
        assert_eq!(end["agents"][0]["arrived_at"], a_tick);
        assert_eq!(end["agents"][1]["arrived_at"], b_tick);
    }
}

#[test]
fn terrace_rim_retry_keeps_the_junction_with_a_generated_feeder() {
    let mut s = Session::default();
    let mut map = automatic_shelf();
    let plan = &mut map["plan"];
    plan["terrace"]["stair_x"] = json!(-40);
    plan["roads"]["r2"] = json!({"level":"ground",
        "points":[[-40,-9],[-40,-16],[-25.25,-16],[-25.25,-11],[-23.25,-11]]});
    plan["sites"] = json!({
        "a0":{"center":[-10,-12.25],"size":[1.5,2],"door":"south","door_angle":90},
        "s1":{"center":[-16,-12.5],"size":[2,1],"door":"west","door_angle":90},
        "s2":{"center":[-15,-20.5],"size":[1,2],"door":"west","door_angle":90},
        "s3":{"center":[-21,-18.5],"size":[2,4],"door":"west","door_angle":90},
        "s4":{"center":[-32,-12.25],"size":[2,2],"door":"south","door_angle":90},
        "s5":{"center":[-46.5,-26],"size":[5,2],"door":"east","door_angle":90},
        "b1":{"center":[-47,20],"size":[3,2],"door":"north","door_angle":90},
        "b2":{"center":[-17,16],"size":[2,4],"door":"west","door_angle":90}
    });
    send(&mut s, map);
    // Joining r2 at [-23.25,-11] would miss s4's generated feeder
    // at [-32,-9]. The doors still fit their allowances, but b1 would
    // have to go around the bend instead of turning at that junction.
    let strategy_engine::Reply::Route { via } = s
        .execute(Command::Route {
            from: "b1".into(),
            to: "s4".into(),
        })
        .unwrap()
    else {
        unreachable!()
    };
    let metres: f64 = via.windows(2).map(|p| p[0].at.distance(p[1].at)).sum();
    // Horizontal door-to-door: b1 approach, diagonal to stair, stair
    // run, 8 m east, then project s4's 1.5 m setback onto (6.75,-2).
    // The dot product is 3; the last turn is 0.75 m to the midpoint
    // of the right triangle's 1.5 m hypotenuse, then 1.5 m to the door.
    let expected = 2.25 + 7_f64.hypot(13.75) + 12. + 8. + 3. / 6.75_f64.hypot(2.) + 0.75 + 1.5;
    assert!(
        (metres - expected).abs() < 1e-8,
        "{metres} m instead of {expected} m"
    );
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"].as_array().unwrap().last().unwrap()["points"],
        json!([[-10., -9.], [-40., -9.]])
    );
}

#[test]
fn terrace_rim_retry_preserves_a_second_contact_with_the_same_feeder() {
    // h serves the stair but returns to the full retry at x=-21.
    // Joining h at [-26,-19] instead drops that second junction:
    // c must then go around the bend, taking 1,759 ticks instead of 1,278.
    let mut s = Session::default();
    let mut map = automatic_shelf();
    let plan = &mut map["plan"];
    plan["terrace"]["stair_x"] = json!(-36);
    plan["sites"]["south"]["center"] = json!([-36, 9]);
    plan["sites"]["shelf"]["size"] = json!([2, 4]);
    plan["sites"]["c"] = json!({"center":[-25,-13],"size":[2,1],"door":"east","door_angle":90});
    plan["roads"]["h"] =
        json!({"level":"ground","points":[[-36,-9],[-26,-19],[-31,-10.5],[-21,-10.5],[-21,-9]]});
    send(&mut s, map);
    let walk = trip(json!({"between":{"from":"c","to":"south"}}), 0.4);
    let end = super::stepped_forecast(&mut s, walk, 1800);
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["tick"], 1278);
    super::near(&end["distance"], 42.6);
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"][2]["points"],
        json!([[-8., -9.], [-36., -9.]])
    );
}

#[test]
fn terrace_rim_retry_never_spends_more_walking_than_it_saves_in_road() {
    // A U from the stair to x=-13 saves 5 m of road. Its two sides
    // cost 5 m of extra walking at equality (150 more ticks), then
    // 2 mm too much. A tall U must not impose a walk round the shelf.
    for (z, x, tick) in [(-11.5, -13., 1136), (-11.501, -18., 986), (-39., -18., 986)] {
        for reverse in [false, true] {
            let mut s = Session::default();
            let mut map = automatic_shelf();
            let plan = &mut map["plan"];
            plan["terrace"]["stair_x"] = json!(-18);
            plan["sites"]["south"]["center"] = json!([-18, 9]);
            let mut points = [[-18., -9.], [-18., z], [-13., z], [-13., -9.]];
            if reverse {
                points.reverse();
            }
            plan["roads"]["spur"] = json!({"level":"ground","points":points});
            send(&mut s, map);
            let view = send(&mut s, json!({"op":"inspect"}));
            assert_eq!(
                view["generated_roads"][1]["points"],
                json!([[-8., -9.], [x, -9.]]),
                "{points:?}"
            );
            let walk = trip(json!({"between":{"from":"shelf","to":"south"}}), 0.8);
            let end = super::stepped_forecast(&mut s, walk, 1200);
            assert_eq!(end["status"], "arrived");
            assert_eq!(end["tick"], tick);
        }
    }
}

#[test]
fn terrace_rim_retry_does_not_preempt_the_road_to_the_other_landing() {
    // At x=-7 the 7 m shortcut east runs along the rim. A 9 m road
    // from x=-15 to the stair wins before the 17 m retry. Promoting
    // that retry to an 8 m join now would divert the back house west
    // instead of east, cutting off the delivery to the far house.
    let mut s = Session::default();
    let mut map = automatic_shelf();
    let plan = &mut map["plan"];
    plan["terrace"]["stair_x"] = json!(-24);
    plan["spans"]["pass"]["north_terrace_x"] = json!(0);
    plan["sites"] = json!({});
    for (id, x, z) in [
        ("west", -15, -13.25),
        ("shelf", -7, -13.25),
        ("far", 3, -13.25),
        ("back", -7, -22.25),
    ] {
        plan["sites"][id] = json!({"center":[x,z],"size":[4,4],"door":"south","door_angle":90});
    }
    send(&mut s, map);
    let view = send(&mut s, json!({"op":"inspect"}));
    let roads = &view["generated_roads"];
    assert_eq!(roads[0]["points"], json!([[-15., -9.], [-24., -9.]]));
    assert_eq!(roads[1]["points"][0], json!([-7., -18.])); // back before shelf
    assert_eq!(roads[2]["points"][0], json!([-7., -9.]));
    let walk = trip(json!({"between":{"from":"shelf","to":"far"}}), 0.6);
    let end = super::stepped_forecast(&mut s, walk, 600);
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["tick"], 482);
}

#[test]
fn terrace_rim_retry_checks_visibility_and_competes_at_its_real_length() {
    let mut s = Session::default();
    let mut map = automatic_shelf();
    map["plan"]["terrace"]["stair_x"] = json!(-20);
    map["plan"]["sites"]["south"]["center"] = json!([-20, 12]);
    send(&mut s, map);
    // The west mouth [-7,0] is closer than the stairs, but the shelf
    // edge blocks it. The 12 m retry loses to the 4.75 m lower road,
    // unlike the rejected 3 m shortcut.
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"],
        json!([
            {"level":"ground","points":[[-20.,7.75],[-20.,3.]]},
            {"level":"ground","points":[[-8.,-9.],[-20.,-9.]]}
        ])
    );

    // With a spur already present at the time of rejection, the 4 m
    // join would beat the 4.75 m southern road. Keep pricing the full
    // 12 m until the retry wins, then build just its missing part.
    send(
        &mut s,
        json!({"op":"road","id":"spur","level":"ground","points":[[-20,-9],[-12,-9]]}),
    );
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"],
        json!([
            {"level":"ground","points":[[-20.,7.75],[-20.,3.]]},
            {"level":"ground","points":[[-8.,-9.],[-12.,-9.]]}
        ])
    );

    // With stairs east of the shared face, neither landing is legal.
    let mut map = automatic_shelf();
    map["plan"]["terrace"]["stair_x"] = json!(12);
    map["plan"]["sites"]
        .as_object_mut()
        .unwrap()
        .remove("south");
    send(&mut s, map);
    let view = send(&mut s, json!({"op":"inspect"}));
    assert!(view.get("generated_roads").is_none());
}

#[test]
fn terrace_rim_retry_prefers_the_nearer_of_two_visible_portals() {
    let mut s = Session::default();
    let mut map = automatic_shelf();
    let plan = &mut map["plan"];
    plan["terrace"]["stair_x"] = json!(-20);
    let pass = &mut plan["spans"]["pass"];
    pass.as_object_mut().unwrap().remove("south_bank");
    pass["north_terrace_x"] = json!(0);
    let mut east = pass.clone();
    east["center"] = json!([17, 0]);
    east["north_terrace_x"] = json!(12);
    plan["spans"]["east_pass"] = east;
    plan["sites"] = json!({
        "shelf":{"center":[0,-18.25],"size":[5,4],"door":"south","door_angle":90},
        "blocker":{"center":[0,-10.95],"size":[1,1]}
    });
    send(&mut s, map);
    // The detour to [0,-9] runs along the rim: the blocker's padded
    // corner is at z=-10.95+0.5+1.45=-9. Both diagonals are clear.
    // Stairs come first, but sqrt(20²+5²) > sqrt(12²+5²) = 13 m.
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"],
        json!([{"level":"ground","points":[[0.,-14.],[12.,-9.]]}])
    );
}

#[test]
fn terrace_rim_retry_keeps_its_place_in_a_ten_metre_tie() {
    let mut s = Session::default();
    let mut map = automatic_shelf();
    map["plan"]["terrace"]["stair_x"] = json!(-18);
    map["plan"]["sites"] = json!({
        "a_shelf":{"center":[-8,-13.25],"size":[5,4],"door":"south","door_angle":90},
        "b_shelf":{"center":[-12,-21.25],"size":[5,4],"door":"south","door_angle":90}
    });
    send(&mut s, map);
    // After a's forbidden 3 m shortcut, its retry runs 10 m west.
    // The other shelf has a 6-8-10 diagonal to the same stair.
    // With a first, b can join its road 8 m due south instead.
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"],
        json!([
            {"level":"ground","points":[[-8.,-9.],[-18.,-9.]]},
            {"level":"ground","points":[[-12.,-17.],[-12.,-9.]]}
        ])
    );
}

#[test]
fn terrace_rim_retry_on_the_deck_connects_to_the_upper_crossing() {
    let mut s = Session::default();
    let mut map = automatic_shelf();
    let plan = &mut map["plan"];
    plan["terrace"] = json!({"edge_z":-14,"steps":20,"stair_x":-22});
    plan["spans"]["pass"] = json!({"center":[0,0],"size":[28,36],"orientation":"north_south",
        "height":3.6,"clear_height":3.25,"opening_width":4,"north_terrace_x":11});
    plan["sites"] = json!({
        "deck_h":{"center":[11,-6.25],"size":[2,2],"door":"north","door_angle":90},
        "blocker":{"center":[11,-11.05],"size":[1,1]},
        "south":{"center":[-14.5,9],"size":[2,2],"door":"east","door_angle":90}
    });
    send(&mut s, map);
    // The blocker forces a detour along z=-13 to the rim landing.
    // Stay on the deck and join the upper crossing at its north end.
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(view["paths"]["deck_h"]["level"], "pass");
    assert_eq!(
        view["generated_roads"],
        json!([
            {"level":"pass","points":[[-11.25,9.],[0.,3.]]},
            {"level":"pass","points":[[11.,-9.5],[0.,-3.]]}
        ])
    );
    let walk = trip(json!({"between":{"from":"deck_h","to":"south"}}), 0.6);
    let end = super::stepped_forecast(&mut s, walk, 1200);
    // The north doorstep joins 1.5*6.5/L along the L=hypot(11,6.5)
    // diagonal. Add two 2.75 m approaches, 6 m across and the 12.75 m
    // southern road (11.25 m west and 6 m south).
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["level"], "pass");
    super::near(&end["distance"], 36.26383837);
    assert_eq!(end["tick"], 1088);

    // Build less road, not necessarily a faster trip. This existing
    // stroke reaches the same upper crossing and saves over 4 m of new
    // road. Its 8-by-1.5 m join still comes after the southern road.
    send(
        &mut s,
        json!({"op":"road","id":"spur","level":"pass","points":[[0,-3],[3,-8]]}),
    );
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"],
        json!([
            {"level":"pass","points":[[-11.25,9.],[0.,3.]]},
            {"level":"pass","points":[[11.,-9.5],[3.,-8.]]}
        ])
    );
    let walk = trip(json!({"between":{"from":"deck_h","to":"south"}}), 0.6);
    let end = super::stepped_forecast(&mut s, walk, 1200);
    let join = 8_f64.hypot(1.5);
    // Same approaches and crossing. Project the north doorstep onto
    // the join and follow the existing 3-by-5 m stroke to the crossing.
    let metres = 2. * 2.75 + join - 1.5 * 1.5 / join + 3_f64.hypot(5.) + 6. + 12.75;
    super::near(&end["distance"], metres);
    assert_eq!(end["level"], "pass");
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["tick"], 1139);
}

#[test]
fn terrace_rim_delivery_survives_rejected_edits() {
    let mut s = Session::default();
    for line in SHELF.lines() {
        send(&mut s, serde_json::from_str(line).unwrap());
    }
    let rim = send(&mut s, json!({"op":"step","ticks":120}));
    assert_eq!(rim["agents"][0]["position"][2], -8.);
    assert_eq!(rim["agents"][0]["level"], "pass");
    let hit = s
        .world
        .sweep([1., 5., -8.], [1., 2., -8.], [0.1; 3])
        .unwrap()
        .unwrap();
    assert_eq!(hit.level.as_deref(), Some("pass"));
    for yaw in [-22, 0, 90, 180, 270] {
        for (z, level, part) in [(-8.01, "ground", "terrace"), (-7.99, "pass", "span")] {
            let pick = send(
                &mut s,
                json!({"op":"pick","camera":{"target":[1,z],"target_y":3.6,
                "span":12,"tilt":75,"yaw":yaw},"pixel":[480,300]}),
            );
            assert_eq!(pick["level"], level, "{pick}");
            assert_eq!(pick["terrain"], part, "{pick}");
            assert!(
                (pick["ground"][0].as_f64().unwrap() - 1.).abs() < 1e-6,
                "{pick}"
            );
            assert!(
                (pick["ground"][1].as_f64().unwrap() - z).abs() < 1e-6,
                "{pick}"
            );
            assert!(
                (pick["elevation"].as_f64().unwrap() - 3.6).abs() < 1e-6,
                "{pick}"
            );
        }
    }
    let state =
        |s: &mut Session| ["inspect", "fingerprint", "census"].map(|op| send(s, json!({"op":op})));
    let before = state(&mut s);
    // At 7.75 the flight misses the authored roads but violates the base gap.
    for x in [7.75, 1.] {
        reject(
            &mut s,
            json!({"op":"move_stairs","x":x}),
            "overlaps raised terrace",
        );
        assert_eq!(state(&mut s), before);
    }
    for (points, reason) in [
        (json!([[9, -10], [9, -6]]), "cross the terrace edge"),
        (json!([[-2, -10], [-2, -9]]), "north terrace landing"),
        (json!([[-7, -9], [7, -9]]), "north terrace landing"),
    ] {
        reject(
            &mut s,
            json!({"op":"road","id":"bad","level":"ground","points":points}),
            reason,
        );
        assert_eq!(state(&mut s), before);
    }
    let end = send(&mut s, json!({"op":"step","ticks":600}));
    assert_eq!(end["agents"][0]["arrived_at"], 720);
    for (from, to, d) in [("north", "south", 1.), ("south", "north", -1.)] {
        let via = send(&mut s, json!({"op":"route","from":from,"to":to}));
        let stops = [
            -11.5, -10.75, -9.75, -9., -7., 0., 7., 9., 9.75, 10.75, 11.5,
        ];
        let expected = stops
            .map(|z: f64| json!({"at":[1.,d*z],"level":if z.abs()<=7. {"pass"} else {"ground"}}));
        assert_eq!(via["via"], json!(expected));
        let cmd = trip(json!({"between":{"from":from,"to":to}}), 0.8);
        let arrived = super::stepped_forecast(&mut s, cmd, 720);
        assert_eq!(arrived["tick"], 720);
        assert_eq!(arrived["status"], "arrived");
    }
    let plan = serde_json::to_value(&s.world).unwrap();
    assert_eq!(plan["spans"]["pass"]["north_terrace_x"], 1.);
    assert_eq!(
        send(&mut s, json!({"op":"map","plan":plan}))["result"],
        "applied"
    );
    assert_eq!(send(&mut s, json!({"op":"inspect"})), before[0]);
    send(&mut s, json!({"op":"remove","id":"deck"}));
    reject(
        &mut s,
        json!({"op":"route","from":"north","to":"south"}),
        "no road connection",
    );
}

// Hold the leader 0.7 m ahead (0.9 m loaded). The follower has no hold order: its
// proposed step crosses the rim but loses the physical reservation.
#[test]
fn a_reservation_wait_keeps_the_committed_rim_owner() {
    let grade = include_str!("../../scenes/grade.jsonl");
    let turned = include_str!("../../scenes/turned-grade.jsonl");
    for (scene, from, to, tick, rim, level, loaded) in [
        (TURNED, "west", "east", 561, 6., "ground", false),
        (TURNED, "east", "west", 567, -6., "ground", true),
        (grade, "west", "east", 621, 8., "pass", false),
        (turned, "north", "south", 627, 8., "pass", true),
        (SHELF, "south", "north", 627, -8., "pass", true),
    ] {
        let axis = if matches!(from, "north" | "south") {
            2
        } else {
            0
        };
        let mut s = Session::default();
        send(
            &mut s,
            serde_json::from_str(scene.lines().next().unwrap()).unwrap(),
        );
        let mut flow = json!({"from":from,"to":to,"count":1,"interval_ticks":24});
        if loaded {
            flow["cargo"] = json!("crate");
        }
        send(&mut s, json!({"op":"traffic","flows":[flow,flow]}));
        let before = send(&mut s, json!({"op":"step","ticks":tick}));
        let follower = &before["agents"][1];
        assert_eq!(follower["position"][axis], rim);
        assert_eq!(follower["state"], "walking");
        send(&mut s, json!({"op":"convoy","lane":0,"action":"hold"}));
        let waiting = send(&mut s, json!({"op":"step","ticks":5}));
        let held = &waiting["agents"][1];
        assert_eq!(held["state"], "waiting");
        assert_eq!(held["position"], follower["position"]);
        assert_eq!(held["level"], level);
        assert_eq!(
            held["wait_ticks"].as_u64().unwrap(),
            follower["wait_ticks"].as_u64().unwrap() + 5
        );
        send(&mut s, json!({"op":"convoy","lane":0,"action":"release"}));
        let after = send(&mut s, json!({"op":"step","ticks":1}));
        let position = after["agents"][1]["position"][axis].as_f64().unwrap();
        assert!(if rim > 0. {
            position > rim
        } else {
            position < rim
        });
        assert_eq!(after["agents"][1]["level"], "ground");
    }
}
