#[path = "relief/landing.rs"]
mod landing;

use glam::DVec2;
use serde_json::{Value, json};
use strategy_engine::{Command, Landscape, Part, Recipe, Relief, Session};

fn send(s: &mut Session, input: Value) -> Value {
    serde_json::to_value(s.execute(serde_json::from_value(input).unwrap()).unwrap()).unwrap()
}

fn field() -> Session {
    let mut s = Session::default();
    s.execute(Command::Relief {
        plan: Relief {
            age: 0.,
            side: 96,
            seed: 73,
            peak: 14.,
            half_pass: 10,
        },
    })
    .unwrap();
    s
}

fn height(s: &Session, x: f64, z: f64) -> f64 {
    s.world.surface(DVec2::new(x, z)).0
}

const HILL: &str = include_str!("../scenes/hill-road.jsonl");

const CART: &str = include_str!("../scenes/cart-road.jsonl");

const RIVERSIDE: &str = include_str!("../scenes/riverside-cart-road.jsonl");

#[test]
fn a_road_bed_is_cut_from_the_base_land_whatever_the_build_order() {
    let lines: Vec<Value> = RIVERSIDE
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let [generate, bank, bed] = &lines[..] else {
        unreachable!("generate, the bank loop and the bed")
    };
    let build = |order: &[&Value]| {
        let mut s = Session::default();
        for &line in order {
            send(&mut s, line.clone());
        }
        s
    };
    let ground = |s: &Session| -> Vec<f64> {
        (5..=25)
            .flat_map(|z| (110..=170).map(move |x| (x, z)))
            .map(|(x, z)| height(s, x.into(), z.into()))
            .collect()
    };
    let mut cut = build(&[generate, bank, bed]);
    let bed_ground = ground(&cut);
    assert_eq!(ground(&build(&[generate, bed, bank])), bed_ground);
    let plan = serde_json::to_value(&cut.world).unwrap();
    let mut reopened = Session::default();
    send(&mut reopened, json!({"op":"map","plan":plan}));
    assert_eq!(ground(&reopened), bed_ground);

    // Natural ground is too steep for this cart road without its bed.
    let mut natural = build(&[generate, bank]);
    let base = ground(&natural);
    let mut plain = bed.clone();
    plain.as_object_mut().unwrap().remove("earthwork");
    assert!(
        natural
            .execute(serde_json::from_value(plain).unwrap())
            .is_err()
    );
    let deepest = base
        .iter()
        .zip(&bed_ground)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f64::max);
    assert!(deepest > 0.5 && deepest <= 2. + 1e-6, "{deepest}");
    // The limits bound what is really dug or filled, faces included: a bed
    // limited to its own deepest cut and highest fill is the same bed.
    let most = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a - b).fold(0., f64::max);
    let mut exact = bed.clone();
    exact["earthwork"] = json!({
        "max_cut": most(&base, &bed_ground) + 1e-4,
        "max_fill": most(&bed_ground, &base) + 1e-4,
    });
    send(&mut natural, exact);
    assert_eq!(ground(&natural), bed_ground);

    // A second bed on the same line would read and reshape the first one.
    let mut twin = bed.clone();
    twin["id"] = json!("twin_cut");
    let error = cut
        .execute(serde_json::from_value(twin).unwrap())
        .unwrap_err();
    assert!(error.contains("overlap"), "{error}");
    // A shallower limit refuses the same line and leaves the ground as it was.
    let mut shallow = bed.clone();
    shallow["earthwork"] = json!({"max_cut": 0.2, "max_fill": 0.2});
    assert!(
        cut.execute(serde_json::from_value(shallow).unwrap())
            .is_err()
    );
    assert_eq!(ground(&cut), bed_ground);
    // Removing the bed restores the natural ground exactly.
    send(&mut cut, json!({"op":"remove","id":bed["id"]}));
    assert_eq!(ground(&cut), base);
}

#[test]
fn a_bed_is_refused_under_what_needs_its_ground_whichever_came_first() {
    let fresh = || {
        let mut s = Session::default();
        send(
            &mut s,
            json!({"op":"relief","plan":{"seed":73,"side":96,"peak":5,"half_pass":10}}),
        );
        s
    };
    let bed = |id: &str, x: i32, earthwork: Value| json!({"op":"road","id":id,"level":"native","points":[[x,0],[x,8]],"earthwork":earthwork});
    let lane = json!({"op":"road","id":"lane","points":[[9,-34],[9,34]]});
    let deep = bed("deep", 11, json!({}));
    // A graded road needs its level ground, and one bed's face may not
    // tilt another bed. The candidate is judged once, in either order.
    for (first, second, refusal) in [
        (
            &lane,
            &deep,
            "the bed of road deep would move the ground under road lane",
        ),
        (
            &bed("shallow", 9, json!({"max_fill":0})),
            &deep,
            "the bed of road shallow would tilt the bed of road deep",
        ),
    ] {
        for order in [[first, second], [second, first]] {
            let mut s = fresh();
            send(&mut s, order[0].clone());
            let error = s
                .execute(serde_json::from_value(order[1].clone()).unwrap())
                .unwrap_err();
            assert!(error.contains(refusal), "{error}");
        }
    }
    // A bed drawn far off the map is refused before its ground is walked.
    let far: Vec<[i32; 2]> = (0..32).map(|k| [-512 + 33 * k; 2]).collect();
    let error = fresh()
        .execute(
            serde_json::from_value(
                json!({"op":"road","id":"far","level":"native","points":far,"earthwork":{}}),
            )
            .unwrap(),
        )
        .unwrap_err();
    assert!(error.contains("would reach the map edge"), "{error}");
    // On a wider pass the same bed moves nothing. New land then digs it
    // under the lane, so that edit is judged like any other.
    let relief = |half_pass: u8| json!({"op":"relief","plan":{"seed":73,"side":96,"peak":5,"half_pass":half_pass}});
    let mut s = Session::default();
    for line in [relief(18), lane.clone(), deep.clone()] {
        send(&mut s, line);
    }
    let error = s
        .execute(serde_json::from_value(relief(10)).unwrap())
        .unwrap_err();
    assert!(
        error.contains("the bed of road deep would move the ground under road lane"),
        "{error}"
    );
    // A generated street and a span's ground landing are painted on the
    // land like the lane, so a bed may not move theirs either.
    let land = |peak: u8| json!({"seed":73,"side":96,"peak":peak,"half_pass":10});
    let door = |z: f64| json!({"center":[4.75,z],"size":[4,4],"door":"east"});
    let street = json!({"relief":land(10),"auto_roads":true,"roads":{"stub":[[9,-20],[9,-14]]},
        "sites":{"south":door(-20.),"north":door(20.)}});
    let span = json!({"relief":land(5),"sites":{},"spans":{"arch":{"center":[5,4],"size":[16,6],
        "height":5,"clear_height":4.5,"opening_width":4,"orientation":"north_south"}}});
    for (plan, earthwork, what) in [
        (street, json!({"cut_slope":2}), "a generated street"),
        (span, json!({}), "span arch"),
    ] {
        let mut s = Session::default();
        send(&mut s, json!({"op":"map","plan":plan}));
        let error = s
            .execute(serde_json::from_value(bed("deep", 11, earthwork)).unwrap())
            .unwrap_err();
        assert!(
            error.contains(&format!(
                "the bed of road deep would move the ground under {what}"
            )),
            "{error}"
        );
    }
}

#[test]
fn loaded_carrier_follows_cart_bends_to_the_forecast_arrival() {
    let mut s = Session::default();
    let mut scene = CART
        .lines()
        .map(|line| send(&mut s, serde_json::from_str(line).unwrap()));
    let [_, _, forecast, start] = std::array::from_fn(|_| scene.next().unwrap());
    assert_eq!(start["lanes"][0]["forecast"]["points"], forecast["points"]);
    let uphill = send(&mut s, json!({"op":"step","ticks":800}));
    assert_eq!(uphill["lanes"][0]["manifest"]["carried"], 1);
    let [x, y, z]: [f64; 3] =
        serde_json::from_value(uphill["agents"][0]["position"].clone()).unwrap();
    let lift = forecast["points"][0][1].as_f64().unwrap();
    assert!(y > lift + 0.7 && (y - lift - height(&s, x, z)).abs() < 1e-6);
    let ticks = forecast["tick"].as_u64().unwrap();
    let arrival = send(&mut s, json!({"op":"step","ticks":ticks - 800}));
    assert_eq!(arrival["agents"][0]["arrived_at"], ticks);
    assert_eq!(arrival["supply"]["requests"][0]["delivered"], 1);
}

#[test]
fn a_level_shortcut_over_the_crest_is_too_steep_for_a_cart() {
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"relief","plan":{"seed":73,"side":192,"peak":1.96,"half_pass":10}}),
    );
    // Both endpoints are at zero. The full ribbon clears the hill on foot.
    let points = [[7., 8.], [98., 8.]];
    send(
        &mut s,
        json!({"op":"native_road","id":"ridge","native_width":1.2,"points":points}),
    );
    let road = json!({"op":"road","id":"ridge","level":"native","points":points});
    let error = s
        .execute(serde_json::from_value(road).unwrap())
        .unwrap_err();
    assert!(error.contains("grade"));
}

#[test]
fn native_road_itinerary_forecast_and_lane() {
    let mut s = Session::default();
    let mut replies = HILL
        .lines()
        .map(|line| send(&mut s, serde_json::from_str(line).unwrap()));
    let [_, route, forecast, start, a, b, c, end] =
        std::array::from_fn(|_| replies.next().unwrap());
    // Knots belong to the shared motion profile, never to the route graph.
    let via = [4., 4.75, 7., 50., 52.25, 53.].map(|x| json!({"at":[x,10.25],"level":"ground"}));
    assert_eq!(route["via"], json!(via));
    assert_eq!(start["points"], forecast["points"]);
    assert_eq!(end["tick"], 1506);
    assert_eq!(end["status"], "arrived");
    for key in ["position", "status", "points", "distance", "tick", "level"] {
        assert_eq!(forecast[key], end[key]);
    }
    let pins = [
        (a, 15.990354591015667, 1.425234879720448),
        (b, 28.363356751255104, 1.8678934751304541),
        (c, 40.841962281281525, 1.4949388210485126),
    ];
    send(
        &mut s,
        json!({"op":"traffic","flows":[{"from":"west","to":"east","count":1,"interval_ticks":24}]}),
    );
    for (i, (motion, x, y)) in pins.into_iter().enumerate() {
        assert_eq!(motion["tick"], 375 * (i + 1));
        let lane = send(&mut s, json!({"op":"step","ticks":375}));
        for state in [&motion, &lane["agents"][0]] {
            assert_eq!(state["level"], "ground");
            let p: glam::DVec3 = serde_json::from_value(state["position"].clone()).unwrap();
            assert!(p.distance(glam::DVec3::new(x, y, 10.25)) < 1e-10);
        }
    }
    let finish = send(&mut s, json!({"op":"step","ticks":381}));
    assert_eq!(finish["agents"][0]["arrived_at"], 1506);

    let mut plan = serde_json::to_value(&s.world).unwrap();
    assert_eq!(plan["roads"]["climb"]["native_width"], 1.3);
    plan.as_object_mut().unwrap().remove("spans");
    send(&mut s, json!({"op":"map","plan":plan}));
    let trip: Value = serde_json::from_str(HILL.lines().nth(2).unwrap()).unwrap();
    let bare = send(&mut s, trip.clone());
    assert_eq!(bare["points"], forecast["points"]);
    assert_eq!(bare["tick"], 1506);

    // A junction splits climb into two legs. Neither now spans the
    // complete stroke; the second must still follow the hill.
    send(
        &mut s,
        json!({"op":"road","id":"spur","points":[[8.5,10.25],[8.5,12]]}),
    );
    let split = send(&mut s, trip);
    assert_eq!(split["tick"], 1506);
    assert_eq!(
        split["points"].as_array().unwrap().len(),
        bare["points"].as_array().unwrap().len() + 1
    );
    assert!((split["distance"].as_f64().unwrap() - 50.1692468318364).abs() < 1e-10);
}

#[test]
fn native_road_walks_both_ridges_on_a_single_diagonal() {
    let mut s = Session::default();
    let mut commands = include_str!("../scenes/diagonal-hill-road.jsonl")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let [_, route, forecast, start, west] =
        std::array::from_fn(|_| send(&mut s, commands.next().unwrap()));
    assert_eq!(route["via"].as_array().unwrap().len(), 6);

    // From each indoor point it's 3.5 m to the stroke. X = Z follows
    // lattice edges exactly, so only integer heights determine length.
    let mut distance = 7.;
    for i in -50..50 {
        let x = f64::from(i);
        let rise = height(&s, x + 1., x + 1.) - height(&s, x, x);
        distance += (2. + rise * rise).sqrt();
    }
    let arrival = (distance * 30.).ceil() as u64;
    assert_eq!(arrival, 4462);
    assert!((forecast["distance"].as_f64().unwrap() - distance).abs() < 1e-10);
    assert_eq!(forecast["tick"], arrival);

    let plan = serde_json::to_value(&s.world).unwrap();
    let road = &plan["roads"]["climb"];
    assert_eq!(road["native_width"], 1.2);
    let wider = json!({"op":"native_road","id":"climb","native_width":1.3,"points":road["points"]});
    assert_eq!(
        s.execute(serde_json::from_value(wider).unwrap())
            .unwrap_err(),
        "road climb: native road too steep for full-width foot clearance"
    );
    assert_eq!(plan, serde_json::to_value(&s.world).unwrap());
    assert_eq!(west, send(&mut s, json!({"op":"step","ticks":0})));
    let [east, last, end] = std::array::from_fn(|_| send(&mut s, commands.next().unwrap()));
    assert_eq!(last["tick"], arrival - 1);
    assert_eq!(last["status"], "moving");
    assert_eq!(end["tick"], arrival);
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["distance"], forecast["distance"]);

    // Reload just the plan and run the lane through both sampled slopes.
    send(&mut s, json!({"op":"map","plan":plan}));
    send(
        &mut s,
        json!({"op":"traffic","flows":[{"from":"west","to":"east","count":1,"interval_ticks":24}]}),
    );
    for (state, ticks) in [(west, 1000), (east, 2462)] {
        let [x, y, z]: [f64; 3] = serde_json::from_value(state["position"].clone()).unwrap();
        assert_eq!(x, z);
        assert!(height(&s, x, z) > 0.7);
        let lift = start["position"][1].as_f64().unwrap();
        assert!((y - lift - height(&s, x, z)).abs() < 1e-10);
        let lane = send(&mut s, json!({"op":"step","ticks":ticks}));
        let p: glam::DVec3 = serde_json::from_value(lane["agents"][0]["position"].clone()).unwrap();
        assert!(p.distance(glam::DVec3::new(x, y, z)) < 1e-10);
    }
    let finish = send(&mut s, json!({"op":"step","ticks":1000}));
    assert_eq!(finish["agents"][0]["arrived_at"], arrival);
}

#[test]
fn native_road_compares_close_cuts_to_the_last_retained_waypoint() {
    let mut s = Session::default();
    let mut commands = HILL
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let mut map = commands.next().unwrap();
    let plan = &mut map["plan"];
    plan.as_object_mut().unwrap().remove("spans");
    // At z=10.25 each diagonal is exactly halfway along. Space the cuts
    // by 2^-27 m so neither the endpoints nor the midpoints need rounding.
    let step = 1. / 134_217_728.;
    for (id, dx) in [("s1", 0.), ("s2", step), ("s3", 2. * step)] {
        plan["roads"][id] = json!([[7.5 + dx, 9.75], [8.5 + dx, 10.75]]);
    }
    send(&mut s, map);

    // Drop the 7.45 nm cut but keep x = 8 + 2^-26, 14.90 nm from x=8.
    let route_query = commands.next().unwrap();
    let route = send(&mut s, route_query.clone());
    let third = 8.000000014901161;
    let via = [4., 4.75, 7., 8., third, 50., 52.25, 53.]
        .map(|x| json!({"at":[x,10.25],"level":"ground"}));
    assert_eq!(route["via"], json!(via));

    // Eight waypoints, two indoor ends, 39 grid lines (10..=48)
    // and 38 diagonal cuts (10.25..=47.25) on the hill.
    let end = send(&mut s, commands.next().unwrap());
    assert_eq!(end["points"].as_array().unwrap().len(), 87);
    assert_eq!(end["points"][4][0], 8.);
    assert_eq!(end["points"][5][0], third);
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["tick"], 1506);

    // Without s3 the next cut after s2 is far away (x=50). That must
    // not rescue s2: it is still only 2^-27 m from the retained s1.
    send(&mut s, json!({"op":"remove","id":"s3"}));
    let pair = send(&mut s, route_query);
    let expected =
        [4., 4.75, 7., 8., 50., 52.25, 53.].map(|x| json!({"at":[x,10.25],"level":"ground"}));
    assert_eq!(pair["via"], json!(expected));
}

#[test]
fn native_road_survives_chained_junctions_in_both_directions() {
    let mut s = Session::default();
    let mut map: Value = serde_json::from_str(HILL.lines().next().unwrap()).unwrap();
    let plan = &mut map["plan"];
    plan.as_object_mut().unwrap().remove("spans");
    plan["sites"]["west"] = json!({"center":[4,15],"size":[4,4],"door":"east","door_angle":90});
    plan["roads"]["spur1"] = json!([[8.5, 10.250000008], [7.5, 10.250000008]]);
    plan["roads"]["spur2"] = json!([[8.5, 16], [8.5, 10.250000016]]);
    send(&mut s, map);

    // Both joins are 8 nm apart. Eastbound the route keeps the first
    // point, 16 nm off climb; westbound it keeps the nearer junction.
    for (from, to, z, y) in [
        ("west", "east", 10.250000016, 1.6246933630952995),
        ("east", "west", 10.250000008, 1.6084319169549217),
    ] {
        let route = send(&mut s, json!({"op":"route","from":from,"to":to}));
        assert_eq!(route["via"][3]["at"], json!([8.5, z]));
        let mut trip = json!({"op":"forecast","route":{"between":{"from":from,"to":to}},
            "speed":2,"width":0.6,"height":1.8});
        let forecast = send(&mut s, trip.clone());
        assert_eq!(forecast["status"], "arrived");
        assert_eq!(forecast["tick"], 1588);
        trip["op"] = json!("travel");
        let start = send(&mut s, trip);
        assert_eq!(start["points"], forecast["points"]);
        let sample = send(&mut s, json!({"op":"step","ticks":500}));
        let arrived = send(&mut s, json!({"op":"step","ticks":1088}));
        assert_eq!(arrived["status"], "arrived");
        assert_eq!(arrived["tick"], 1588);

        send(
            &mut s,
            json!({"op":"traffic","flows":[{"from":from,"to":to,"count":1,"interval_ticks":24}]}),
        );
        let traffic = send(&mut s, json!({"op":"step","ticks":500}));
        for state in [&sample, &traffic["agents"][0]] {
            assert!((state["position"][1].as_f64().unwrap() - y).abs() < 1e-10);
        }
        let end = send(&mut s, json!({"op":"step","ticks":1088}));
        assert_eq!(end["agents"][0]["arrived_at"], 1588);
    }
}

#[test]
fn native_road_rejects_a_bank_without_touching_the_walk() {
    let start = || {
        let mut s = Session::default();
        let map = json!({"op":"map","plan":{
            "sites":{},"relief":{"seed":73,"peak":1.5,"half_pass":10},
            "spans":{"ridge":{"center":[-60,72],"size":[16,12],"height":5,
                "clear_height":3.25,"opening_width":5,"east_bank":{"length":40,"height":5}}}
        }});
        let walk = json!({"op":"travel","route":{"points":[[0,0],[0,10]]},
            "speed":2,"width":0.6,"height":1.8});
        send(&mut s, map);
        send(&mut s, walk);
        send(&mut s, json!({"op":"step","ticks":30}));
        s
    };
    let (mut s, mut control) = (start(), start());
    // Both endpoints are inside the bank [-52,-12] x [66,78], away from
    // its rims. The field below it is flat, so grade cannot reject this.
    let road = json!({"op":"native_road","id":"bank","native_width":1.3,
        "points":[[-42,72],[-22,72]]});
    assert_eq!(
        s.execute(serde_json::from_value(road).unwrap())
            .unwrap_err(),
        "road bank: native road cannot lie on a span bank"
    );
    for cmd in [json!({"op":"inspect"}), json!({"op":"step","ticks":1})] {
        let bytes = |s: &mut Session| {
            let cmd = serde_json::from_value(cmd.clone()).unwrap();
            serde_json::to_vec(&s.execute(cmd).unwrap()).unwrap()
        };
        assert_eq!(bytes(&mut s), bytes(&mut control));
    }
}

#[test]
fn native_roads_keep_separate_ids_and_replace_in_place() {
    let mut s = field();
    let road =
        |id, z| json!({"op":"native_road","id":id,"native_width":1.3,"points":[[-5,z],[5,z]]});
    send(
        &mut s,
        json!({"op":"road","id":"lane","points":[[-5,-5],[5,-5]]}),
    );
    send(&mut s, road("one", 0));
    send(&mut s, road("two", 5));
    send(&mut s, road("one", -2));
    let roads = &send(&mut s, json!({"op":"inspect"}))["roads"];
    assert_eq!(roads["lane"], json!([[-5., -5.], [5., -5.]]));
    assert_eq!(roads["one"]["points"], json!([[-5.0, -2.0], [5.0, -2.0]]));
    assert_eq!(roads["two"]["points"], json!([[-5.0, 5.0], [5.0, 5.0]]));
}

#[test]
fn relief_profile_counts_the_final_grid_cut_with_and_without_spans() {
    let mut s = Session::default();
    let mut map: Value = serde_json::from_str(HILL.lines().next().unwrap()).unwrap();
    for layered in [true, false] {
        if !layered {
            map["plan"].as_object_mut().unwrap().remove("spans");
        }
        send(&mut s, map.clone());
        // All but the last point lie in one facet. At z=10 the x=22
        // grid and diagonal cuts coincide, adding exactly one point.
        for n in [4095, 4096] {
            let mut points: Vec<_> = (0..n - 1)
                .map(|i| [21.25 + f64::from(i) / 8192., 10.])
                .collect();
            points.push([22.25, 10.]);
            let cmd = json!({"op":"forecast","route":{"points":points},
                "speed":2,"width":0.6,"height":1.8});
            if n == 4095 {
                let end = send(&mut s, cmd);
                assert_eq!(end["status"], "arrived");
                assert_eq!(end["points"].as_array().unwrap().len(), 4096);
                assert_eq!(end["points"][4094][0], 22.);
            } else {
                assert_eq!(
                    s.execute(serde_json::from_value(cmd).unwrap()).unwrap_err(),
                    "terrain profile exceeds 4096 points"
                );
            }
        }
    }
}

// A flat lane outside the field. The two thresholds and setbacks add four
// graph points; door-to-door motion adds two more just inside the houses.
fn flat_lane(n: i32, native_start: bool) -> Session {
    let mut s = field();
    let lane: Vec<_> = (0..n).map(|i| [100. + f64::from(i) / 32., 90.]).collect();
    let x = lane.last().unwrap()[0];
    for (id, x, door) in [("west", 95., "east"), ("east", x + 5., "west")] {
        send(
            &mut s,
            json!({"op":"site","id":id,"center":[x,90],"size":[4,5],"door":door,"door_angle":90}),
        );
    }
    if native_start {
        send(
            &mut s,
            json!({"op":"native_road","id":"first","points":lane[..2],"native_width":1.3}),
        );
    }
    send(
        &mut s,
        json!({"op":"road","id":"lane","points":lane[usize::from(native_start)..]}),
    );
    let route = send(&mut s, json!({"op":"route","from":"west","to":"east"}));
    assert_eq!(route["via"].as_array().unwrap().len(), n as usize + 4);
    s
}

#[test]
fn native_road_profile_counts_both_inside_points() {
    let trip: Value = serde_json::from_str(HILL.lines().nth(2).unwrap()).unwrap();
    let end = send(&mut flat_lane(4090, true), trip.clone());
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["points"].as_array().unwrap().len(), 4096);
    assert_eq!(
        flat_lane(4091, true)
            .execute(serde_json::from_value(trip).unwrap())
            .unwrap_err(),
        "terrain profile exceeds 4096 points"
    );
}

#[test]
fn unrelated_native_road_does_not_limit_a_flat_trip() {
    let mut s = flat_lane(4091, false);
    let trip: Value = serde_json::from_str(HILL.lines().nth(2).unwrap()).unwrap();
    let before = send(&mut s, trip.clone());
    assert_eq!(before["status"], "arrived");
    assert_eq!(before["tick"], 4045);
    assert_eq!(before["points"].as_array().unwrap().len(), 4097);
    // A remote stroke, a single junction, a collinear extension and a
    // parallel near miss are all outside the flat itinerary.
    for points in [
        [[0., 0.], [0., 2.]],
        [[100., 90.], [100., 91.]],
        [[0., 90.], [2., 90.]],
        [[100., 90.0001], [102., 90.0001]],
    ] {
        send(
            &mut s,
            json!({"op":"native_road","id":"spur","points":points,"native_width":1.3}),
        );
        assert_eq!(send(&mut s, trip.clone()), before);
    }
}

#[test]
fn native_road_window_counts_only_the_swept_rows_before_paint() {
    let mut s = field();
    let road = |a, b| json!({"op":"native_road","id":"lane","native_width":1.3,"points":[a,b]});
    let window = "road lane: native road bounding window exceeds 2048 cells (4096 terrain facets)";
    let paint = "road lane: native road exceeds 4096 paint triangles";
    // Both sides of the old 32×64 and 45² box thresholds now fit.
    let a = [100.65, 100.65];
    for b in [
        [131.35, 163.35],
        [131.351, 163.35],
        [144.35, 144.35],
        [144.351, 144.351],
    ] {
        send(&mut s, road(a, b));
    }
    // Axis-aligned paint limits are unchanged; 3 × 683 fails the
    // window check before the triangle limit can fire.
    for (from, fits, exceeds) in [
        ([100.65, 100.], [779.65, 100.], [780.65, 100.]),
        ([100.65, 100.5], [608.65, 100.5], [609.65, 100.5]),
    ] {
        send(&mut s, road(from, fits));
        let next = serde_json::from_value(road(from, exceeds)).unwrap();
        assert_eq!(s.execute(next).unwrap_err(), paint);
    }
    let wide = road([100.65, 100.5], [782.35, 100.5]);
    assert_eq!(
        s.execute(serde_json::from_value(wide).unwrap())
            .unwrap_err(),
        window
    );

    // Even the longer thin diagonal fits in the same 3 × 683 box as wide.
    // Clip its centre to each row padded by 1/8 m, then expand X by
    // 1/8 m: 249 + 311 + 249 cells (the shorter has 312 in the middle).
    for x in [781.875, 782.875] {
        s.execute(Command::NativeRoad {
            id: "lane".into(),
            native_width: 0.25,
            points: [[100.125, 100.125], [x, 102.875]],
        })
        .unwrap();
    }

    // X = Z + 0.5 at width 0.25 touches only columns z and z+1
    // in 1,024 rows. Extending by 0.25 adds one cell in row 1,124.
    for (b, reason) in [([1124.25, 1123.75], paint), ([1124.5, 1124.], window)] {
        let next = json!({"op":"native_road","id":"lane","native_width":0.25,"points":[[100.75,100.25],b]});
        assert_eq!(
            s.execute(serde_json::from_value(next).unwrap())
                .unwrap_err(),
            reason
        );
    }
}

#[test]
fn native_road_paints_exactly_4096_triangles_but_not_4097() {
    let mut s = field();
    let road = |x| Command::NativeRoad {
        id: "lane".into(),
        native_width: 0.75,
        points: [[100.5, 100.6875], [x, 100.6875]],
    };
    // Both rims cross 680 verticals (101..=780), z=101 and 680
    // diagonals (x-z=0..=679) twice each. No rim vertex is on a grid
    // line in the first case: B = 18 + 2*(680+1+680) = 2740.
    // Inside are I = 679 grid points (101..=779 at z=101); (780,101)
    // is sqrt(41)/16 from the east centre, outside the 6/16 cap.
    // Euler: 2I + B - 2 = 4096. Extending the rail adds (780,101)
    // inside, but its end (780.0625,101.0625) now lies on x-z=679,
    // merging one boundary crossing with a corner: 4096 + 2 - 1 = 4097.
    s.execute(road(779.75)).unwrap();
    assert_eq!(
        s.execute(road(780.0625)).unwrap_err(),
        "road lane: native road exceeds 4096 paint triangles"
    );
}

#[test]
fn native_road_refuses_width_and_regrade_without_replacing_trial() {
    let mut s = Session::default();
    for line in HILL.lines().take(5) {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let before = serde_json::to_value(&s.world).unwrap();
    let trial = send(&mut s, json!({"op":"step","ticks":0}));
    let points = &before["roads"]["climb"]["points"];
    for edit in [
        json!({"op":"native_road","id":"climb","native_width":2,"points":points}),
        json!({"op":"relief","plan":{"seed":73,"peak":3,"half_pass":10}}),
    ] {
        let e = s
            .execute(serde_json::from_value(edit).unwrap())
            .unwrap_err();
        assert_eq!(
            e,
            "road climb: native road too steep for full-width foot clearance"
        );
    }
    let old = json!({"op":"road","id":"climb","points":points,"level":"ground"});
    assert_eq!(
        s.execute(serde_json::from_value(old).unwrap()).unwrap_err(),
        "road would enter an ungraded relief band"
    );
    let huge = json!({"op":"native_road","id":"climb","points":[[-10000,-10000],[10000,10000]],"native_width":1});
    assert!(
        s.execute(serde_json::from_value(huge).unwrap())
            .unwrap_err()
            .contains("4096 terrain facets")
    );
    let long =
        json!({"op":"native_road","id":"climb","points":[[100,0.5],[1500,0.5]],"native_width":0.5});
    assert!(
        s.execute(serde_json::from_value(long).unwrap())
            .unwrap_err()
            .contains("4096 paint triangles")
    );
    assert_eq!(before, serde_json::to_value(&s.world).unwrap());
    assert_eq!(trial, send(&mut s, json!({"op":"step","ticks":0})));
    assert_eq!(send(&mut s, json!({"op":"step","ticks":1}))["tick"], 376);
}

#[test]
fn shared_facets_agree_at_interiors_seams_and_the_peak() {
    let mut s = field();
    let mut summit = [0.; 2];
    for x in -48..=48 {
        for z in -48..=48 {
            let (x, z) = (f64::from(x), f64::from(z));
            let h = height(&s, x, z);
            assert!((0.0..=14.).contains(&h));
            if x.abs() <= 10. || x.abs() == 48. || z.abs() == 48. {
                assert_eq!(h, 0.);
            }
            if h == 14. {
                summit = [x, z];
            }
        }
    }
    let [x, z] = summit;
    assert_eq!(height(&s, x, z), 14.);
    let ground = |x, z| height(&s, x, z);
    let [a, b, c, d] = [
        ground(x, z),
        ground(x + 1., z),
        ground(x + 1., z + 1.),
        ground(x, z + 1.),
    ];
    for (u, v, y) in [
        (0., 0., a),
        (0.5, 0., (a + b) / 2.),
        (0.5, 0.5, (a + c) / 2.),
        (0.75, 0.25, (a + 2. * b + c) / 4.),
        (0.25, 0.75, (a + 2. * d + c) / 4.),
    ] {
        let p = [x + u, z + v];
        assert_eq!(height(&s, p[0], p[1]), y);
        let hit = send(
            &mut s,
            json!({"op":"pick","camera":{"target":p,"target_y":y,"yaw":32,"tilt":80},"pixel":[480,300]}),
        );
        assert_eq!(hit["terrain"], "relief");
        assert!(
            (hit["elevation"].as_f64().unwrap() - y).abs() < 0.0002,
            "{hit}"
        );
    }
    let down = s
        .world
        .sweep([x, 100., z], [x, -50., z], [1., 2., 1.])
        .unwrap()
        .unwrap();
    assert_eq!(down.part, Part::Relief);
    assert!((down.position.y - 15.).abs() < 1e-7);
    let across = s
        .world
        .sweep([0., 10., z], [x * 2., 10., z], [0.1; 3])
        .unwrap()
        .unwrap();
    assert_eq!(across.part, Part::Relief);
    assert!(across.distance > 10. && across.distance < x.abs());
    assert!(
        s.world
            .sweep([0., 1., -60.], [0., 1., 60.], [1.; 3])
            .unwrap()
            .is_none()
    );
    assert!(
        s.world
            .snapshot()
            .svg()
            .contains("viewBox=\"-51 -51 102 102\"")
    );
}

#[test]
fn traverse_each_facet_instead_of_joining_waypoints_in_the_air() {
    let mut s = field();
    check_profile(
        &mut s,
        json!([[-62.5, 13.3], [61., -8.], [20., 15.], [0., -5.]]),
    );
}

fn check_profile(s: &mut Session, route: Value) {
    let trip = send(
        s,
        json!({"op":"travel","route":{"points":route},"speed":5,"height":1.8,"width":0.1}),
    );
    let points = trip["points"].as_array().unwrap();
    let lift = points[0][1].as_f64().unwrap();
    assert!(points.len() > 100);
    for pair in points.windows(2) {
        let [a, b] =
            [&pair[0], &pair[1]].map(|p| serde_json::from_value::<glam::DVec3>(p.clone()).unwrap());
        assert_ne!(a, b);
        for t in [0., 0.25, 0.5, 0.75, 1.] {
            let p = a.lerp(b, t);
            assert!((height(s, p.x, p.z) + lift - p.y).abs() < 1e-8, "{p}");
        }
    }
}

#[test]
fn distant_ridges_support_picks_collision_and_travel_after_reload() {
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"relief","plan":{"seed":73,"peak":14,"half_pass":10,"side":384}}),
    );
    let plan = serde_json::to_value(&s.world).unwrap();
    assert_eq!(plan["relief"]["side"], 384);
    send(&mut s, json!({"op":"map","plan":plan}));
    for edit in [
        json!({"op":"relief","plan":{"seed":73,"peak":14,"half_pass":10,"side":385}}),
        json!({"op":"generate","recipe":{"landscape":"town","side":192}}),
        json!({"op":"site","id":"plot","center":[160,-125],"size":[3,3]}),
        json!({"op":"road","id":"lane","points":[[160,-125],[164,-125]]}),
    ] {
        assert!(s.execute(serde_json::from_value(edit).unwrap()).is_err());
    }
    assert_eq!(serde_json::to_value(&s.world).unwrap(), plan);
    // The entire footprint sits on one triangle. First contact occurs
    // at its highest corner, not at the height under the box centre.
    let (x, z) = (160.75, -124.75);
    let y = height(&s, x, z);
    assert!(y > 5.);
    let pick = send(
        &mut s,
        json!({"op":"pick","camera":{"target":[x,z],"target_y":y,"yaw":32,"tilt":80},"pixel":[480,300]}),
    );
    assert_eq!(pick["terrain"], "relief");
    assert!((pick["elevation"].as_f64().unwrap() - y).abs() < 0.0002);
    let mut top = 0_f64;
    for dx in [-0.125, 0.125] {
        for dz in [-0.125, 0.125] {
            top = top.max(height(&s, x + dx, z + dz));
        }
    }
    let hit = s
        .world
        .sweep([x, 30., z], [x, 0., z], [0.25, 2., 0.25])
        .unwrap()
        .unwrap();
    assert_eq!(hit.part, Part::Relief);
    assert!((hit.position.y - top - 1.).abs() < 1e-7);
    check_profile(&mut s, json!([[200., -124.75], [5., -120.25]]));
}

#[test]
fn reseating_changes_only_elevation_and_reloads_exactly() {
    let mut s = field();
    let point = [29., 0.];
    send(
        &mut s,
        json!({"op":"site","id":"pine","center":point,"size":[3,3],"prop":"fir","asset_seed":10}),
    );
    let top = |s: &Session| {
        let hit = s
            .world
            .sweep([29., 40., 0.], [29., 0., 0.], [0.1; 3])
            .unwrap()
            .unwrap();
        assert_eq!(hit.site, "pine");
        hit.position.y
    };
    let old = serde_json::to_value(&s.world).unwrap();
    let before = top(&s);
    let y = height(&s, 29., 0.);
    assert!(y > 1.);
    send(
        &mut s,
        json!({"op":"relief","plan":{"seed":73,"peak":7,"half_pass":10}}),
    );
    let after = top(&s);
    assert!((before - after - y / 2.).abs() < 1e-5);
    let plan = serde_json::to_value(&s.world).unwrap();
    assert_eq!(old["sites"], plan["sites"]);
    assert_eq!(plan["relief"], json!({"seed":73,"peak":7.,"half_pass":10}));
    send(&mut s, json!({"op":"map","plan":plan}));
    assert_eq!(top(&s), after);
}

#[test]
fn reject_clipping_edits_and_route_around_ungraded_ground() {
    let mut s = field();
    send(
        &mut s,
        json!({"op":"road","id":"west","points":[[-56.,-4.],[-56.,4.]]}),
    );
    send(
        &mut s,
        json!({"op":"site","id":"plot","center":[5.,0.],"size":[5.,5.],"door":"west"}),
    );
    let before = send(&mut s, json!({"op":"inspect"}));
    let path = before["paths"]["plot"].as_array().unwrap();
    assert!(path.iter().any(|p| p[1].as_f64().unwrap().abs() > 48.));
    let trial = send(
        &mut s,
        json!({"op":"travel","route":{"points":[[0.,0.],[0.,6.]]},"speed":1,"width":0.6,"height":1.8}),
    );
    for cmd in [
        json!({"op":"site","id":"plot","center":[25,0],"size":[3,3]}),
        json!({"op":"road","id":"west","points":[[-56,0],[0,0]]}),
        json!({"op":"relief","plan":{"seed":42,"peak":4,"half_pass":4}}),
        json!({"op":"relief","plan":{"seed":42,"peak":17,"half_pass":10}}),
        json!({"op":"map","plan":{"sites":{},"terrace":{"edge_z":0,"stair_x":0,"steps":4},"relief":before["relief"]}}),
    ] {
        assert!(
            s.execute(serde_json::from_value(cmd.clone()).unwrap())
                .is_err(),
            "{cmd}"
        );
    }
    assert_eq!(send(&mut s, json!({"op":"inspect"})), before);
    assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), trial);
}

#[test]
fn dense_recipes_are_repeatable_and_keep_approaches_clear() {
    let mut s = Session::default();
    let count = if cfg!(debug_assertions) { 3 } else { 100 };
    for seed in (0..count).chain([u32::MAX, 0]) {
        let recipe = Recipe {
            seed,
            landscape: Landscape::Highlands,
            homes: 4,
            trees: 240,
            rocks: 64,
            ..Recipe::default()
        };
        s.execute(Command::Generate { recipe }).unwrap();
        let plan = serde_json::to_value(&s.world).unwrap();
        assert_eq!(plan["sites"].as_object().unwrap().len(), 308);
        if seed == 0 {
            assert!(s.world.snapshot().paths.values().all(Option::is_some));
            s.execute(Command::Generate { recipe }).unwrap();
            assert_eq!(plan, serde_json::to_value(&s.world).unwrap());
        }
    }
}

#[test]
fn a_bed_face_runs_at_its_slope_until_it_meets_the_ground() {
    // East of this bed the hill rises faster than the 1:1 cut face for
    // about eight metres. The face must follow it all the way: a 3 m cut
    // limit refuses, and the unused fill limit never changes the answer.
    let row = |s: &Session| -> Vec<f64> { (12..=26).map(|x| height(s, x.into(), 4.)).collect() };
    let bed = |earthwork: Value| json!({"op":"road","id":"b","level":"native","points":[[10,4],[10,10]],"earthwork":earthwork});
    let base = row(&field());
    let refusals: Vec<String> = [1.5, 3.]
        .map(|fill| {
            let mut s = field();
            let error = s
                .execute(serde_json::from_value(bed(json!({"max_cut":3,"max_fill":fill}))).unwrap())
                .unwrap_err();
            assert_eq!(row(&s), base);
            error
        })
        .into();
    assert_eq!(refusals[0], refusals[1]);
    assert!(
        refusals[0].contains("cut face would not meet the ground"),
        "{}",
        refusals[0]
    );
    // A deep enough limit cuts the whole face, and it ends on the ground
    // without a step steeper than its slope.
    let mut s = field();
    send(&mut s, bed(json!({"max_cut":4,"max_fill":4})));
    let cut = row(&s);
    let end = (0..cut.len()).find(|&i| cut[i] == base[i]).unwrap();
    assert!(end > 8, "the face runs past the old scan window: {cut:?}");
    for pair in cut[..=end].windows(2) {
        assert!(pair[1] - pair[0] <= 1. + 1e-3, "{cut:?}");
    }
}
