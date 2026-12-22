use serde_json::{Value, json};
use strategy_engine::{Command, Landscape, Motion, MotionStatus, Part, Recipe, Route, Session};

fn send(s: &mut Session, input: Value) -> Value {
    serde_json::to_value(s.execute(serde_json::from_value(input).unwrap()).unwrap()).unwrap()
}

#[test]
fn riverside_plan_reopens_with_a_working_grain_route() {
    let scene: Value = serde_json::from_str(include_str!("../scenes/river.jsonl")).unwrap();
    let plan = send(&mut Session::default(), scene)["plan"].take();
    let plots = plan["sites"].as_object().unwrap();
    let houses = plots
        .values()
        .filter(|p| p["construction"]["archetype"] == "house")
        .count();
    assert!((8..=10).contains(&houses));
    assert!(
        plots
            .values()
            .filter(|p| p["construction"]["wings"].is_array())
            .count()
            >= 2
    );
    // Two crenellated stone towers flank the gate; a timber palisade with
    // its own watchtower stands on the graded frontage beside them.
    let towers = |kit: &str| {
        plots
            .values()
            .filter(|p| p["barrier"]["kit"] == kit && p["barrier"]["piece"] == "tower")
            .count()
    };
    assert_eq!(towers("stone"), 2);
    assert!(towers("palisade") >= 1);
    let mut s = Session::default();
    send(&mut s, json!({"op":"map","plan":plan}));
    let gate = |action| json!({"op":"gate_closure","id":"watch-gate1","action":action});
    send(&mut s, gate("close"));
    let route = json!({"op":"route","from":"plot1","to":"plot2"});
    assert!(
        s.execute(serde_json::from_value(route.clone()).unwrap())
            .is_err()
    );
    send(&mut s, gate("open"));
    send(&mut s, route);
    send(
        &mut s,
        json!({"op":"supply","plan":{
            "crews":[{"home":"plot1","count":1}],
            "stock":[{"site":"plot1","good":"grain","units":1}],
            "requests":[{"from":"plot1","to":"plot2","good":"grain","units":1}]
        }}),
    );
    s.execute(Command::Step { ticks: 2400 }).unwrap();
    assert_eq!(s.traffic().unwrap().census().supply.unwrap().delivered, 1);
}

#[test]
fn a_high_step_becomes_a_terrace_that_walkers_climb_and_loads_go_round() {
    let mut scene: Value = serde_json::from_str(include_str!("../scenes/river.jsonl")).unwrap();
    let plan = send(&mut Session::default(), scene.clone())["plan"].take();
    let incline = &plan["bench"]["incline"];
    let [low, high] = [0, 1].map(|i| incline["heights"][i].as_f64().unwrap());
    assert!(incline["step"].is_object() && (0.5..1.5).contains(&(high - low)));
    let mut s = Session::default();
    send(&mut s, json!({"op":"map","plan":plan}));
    // The flight is on the footway's last stretch, across the step.
    let line = plan["roads"]["stairs"]["points"].as_array().unwrap();
    let ends: [[f64; 2]; 2] =
        serde_json::from_value(line[line.len() - 2..].to_vec().into()).unwrap();
    let flight = glam::DVec2::from(ends[0]).midpoint(ends[1].into());
    // Whether the way from the mill to the store goes over the flight.
    let climbs = |width: f64| {
        let way = Route::Between {
            from: "plot2".into(),
            to: "plot1".into(),
        };
        let trip = Motion::forecast(&s.world, way, 2., width, 1.8).unwrap();
        trip.points.array_windows().any(|[a, b]| {
            let (a, b) = (glam::DVec2::new(a.x, a.z), glam::DVec2::new(b.x, b.z));
            a.distance(flight) + flight.distance(b) < a.distance(b) + 1e-3
        })
    };
    assert!(climbs(0.6) && !climbs(0.8));
    // A fall too low for the wall keeps its grassed slope and one road.
    scene["recipe"]["seed"] = json!(106);
    let plan = send(&mut Session::default(), scene)["plan"].take();
    assert!(plan["bench"]["incline"].is_object());
    assert!(plan["bench"]["incline"]["step"].is_null() && plan["roads"]["stairs"].is_null());
}

#[test]
fn a_dry_pass_keeps_its_settlement_and_leaves_out_walls_its_ground_refuses() {
    let mut scene: Value = serde_json::from_str(include_str!("../scenes/river.jsonl")).unwrap();
    // This seed's river has no calm bench, so the street keeps the pass.
    scene["recipe"]["seed"] = json!(74);
    let plan = send(&mut Session::default(), scene)["plan"].take();
    assert!(plan["bench"].is_null());
    let plots = plan["sites"].as_object().unwrap();
    assert!(plots.contains_key("watch-gate1"));
    assert!(!plots.values().any(|p| p["barrier"]["kit"] == "palisade"));
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "release CPU pick latency; no graphics device"]
fn benchmark_picking() {
    use std::time::Instant;
    use strategy_engine::{Camera, Reply};

    for (landscape, span) in [(Landscape::Town, 182.), (Landscape::Highlands, 108.)] {
        let mut s = Session::default();
        s.execute(Command::Generate {
            recipe: Recipe {
                landscape,
                seed: 73,
                homes: 4,
                trees: 240,
                rocks: 64,
                ..Recipe::default()
            },
        })
        .unwrap();
        let mut times = Vec::new();
        let mut sites = 0;
        let mut slopes = 0;
        for yaw in [0., 33., 90., 146., 225., 277.] {
            let camera = Camera {
                yaw,
                span,
                tilt: Some(48.),
                ..Camera::default()
            };
            for y in 0..15 {
                for x in 0..24 {
                    let pixel = [20. + 40. * f64::from(x), 20. + 40. * f64::from(y)];
                    let start = Instant::now();
                    let reply = std::hint::black_box(
                        s.execute(Command::Pick {
                            camera: camera.into(),
                            pixel,
                            cutaway: None,
                        })
                        .unwrap(),
                    );
                    times.push(start.elapsed());
                    let Reply::Pick { site, terrain, .. } = reply else {
                        unreachable!()
                    };
                    sites += usize::from(site.is_some());
                    slopes += usize::from(terrain == Some(Part::Relief));
                }
            }
        }
        times.sort_unstable();
        eprintln!(
            "{landscape:?} {} picks, {sites} sites, {slopes} slopes; p50/p95/p99 {:?}",
            times.len(),
            [50, 95, 99].map(|p| times[(times.len() * p).div_ceil(100) - 1])
        );
        assert!(sites > 0);
        assert_eq!(slopes > 0, landscape == Landscape::Highlands);
    }
}

#[test]
fn generation_is_repeatable_and_the_result_is_a_normal_editable_plan() {
    let mut s = Session::default();
    let input: Value = serde_json::from_str(include_str!("../scenes/village.jsonl")).unwrap();
    let initial = send(&mut s, input.clone());
    assert_eq!(initial["result"], "generated");
    let plan = &initial["plan"];
    assert_eq!(plan["sites"].as_object().unwrap().len(), 27);
    assert!(plan.get("paths").is_none() && plan.get("generated_roads").is_none());
    let first = send(&mut s, json!({"op":"inspect"}));
    let bare = send(
        &mut s,
        json!({"op":"generate","recipe":{"seed":17,"trees":0,"rocks":0}}),
    );
    for (id, site) in bare["plan"]["sites"].as_object().unwrap() {
        assert_eq!(*site, plan["sites"][id]);
    }
    let empty = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(empty["generated_roads"], first["generated_roads"]);
    assert_eq!(empty["paths"], first["paths"]);
    let other = send(&mut s, json!({"op":"generate","recipe":{"seed":18}}));
    assert_ne!(other["plan"]["sites"]["home1"], plan["sites"]["home1"]);
    assert_eq!(send(&mut s, input), initial);
    send(&mut s, json!({"op":"vary","id":"home1","seed":42}));
    send(&mut s, json!({"op":"remove","id":"tree1"}));
    let edited = serde_json::to_value(&s.world).unwrap();
    assert_eq!(edited["sites"]["bakery"], plan["sites"]["bakery"]);
    assert_eq!(edited["sites"]["home1"]["asset_seed"], 42);
    assert!(edited["sites"].get("tree1").is_none());
    let mut restored = Session::default();
    send(&mut restored, json!({"op":"map","plan":edited}));
    assert_eq!(
        send(&mut restored, json!({"op":"inspect"})),
        send(&mut s, json!({"op":"inspect"}))
    );
    assert_eq!(
        journey(&s.world, "mill").tick,
        journey(&restored.world, "mill").tick
    );
}

#[test]
fn invalid_generation_preserves_the_world_and_live_trial() {
    let mut s = Session::default();
    send(&mut s, json!({"op":"generate","recipe":{}}));
    send(
        &mut s,
        json!({"op":"travel","route":{"between":{"from":"bakery","to":"mill"}},"speed":2,"width":0.6,"height":1.8}),
    );
    let before = send(&mut s, json!({"op":"step","ticks":4}));
    let plan = serde_json::to_value(&s.world).unwrap();
    for invalid in [
        json!({"op":"generate","recipe":{"trees":29}}),
        json!({"op":"generate","recipe":{"rocks":11}}),
        json!({"op":"generate","recipe":{"homes":5}}),
        json!({"op":"site","id":"mill","prop":"oak","center":[0,0],"size":[3,3],"door":"south"}),
        json!({"op":"vary","id":"missing","seed":4}),
    ] {
        assert!(s.execute(serde_json::from_value(invalid).unwrap()).is_err());
    }
    assert!(serde_json::from_str::<Command>(r#"{"op":"generate","recipe":{"tree":1}}"#).is_err());
    assert_eq!(plan, serde_json::to_value(&s.world).unwrap());
    assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), before);
    send(
        &mut s,
        json!({"op":"generate","recipe":{"seed":4294967295_u32}}),
    );
    assert!(s.motion().is_none());
}

#[test]
fn foliage_trunks_and_rocks_have_physical_geometry() {
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"site","id":"oak","center":[0,0],"size":[3,3],"prop":"oak","asset_seed":10}),
    );
    let hit = s
        .world
        .sweep([-4., 0.4, 0.], [4., 0.4, 0.], [0.1; 3])
        .unwrap()
        .unwrap();
    assert_eq!(hit.part, Part::Trunk);
    let rain = s.world.shelter([0.66, 0.2, 0.], [0.; 2]).unwrap().unwrap();
    assert_eq!(rain.part, Part::Foliage);
    let pick = send(
        &mut s,
        json!({"op":"pick","camera":{"span":12,"yaw":0,"target_y":3.0},"pixel":[480,300]}),
    );
    assert_eq!(pick["part"], "foliage");
    send(&mut s, json!({"op":"vary","id":"oak","seed":7}));
    let changed = s.world.shelter([0.66, 0.2, 0.], [0.; 2]).unwrap().unwrap();
    assert_ne!(changed.distance, rain.distance);
    send(
        &mut s,
        json!({"op":"site","id":"rock","center":[-6,0],"size":[2,2],"prop":"boulder"}),
    );
    let hit = s
        .world
        .sweep([-9., 0.3, 0.], [0., 0.3, 0.], [0.1; 3])
        .unwrap()
        .unwrap();
    assert_eq!(hit.part, Part::Rock);
}

fn journey(world: &strategy_engine::World, to: &str) -> Motion {
    Motion::forecast(
        world,
        Route::Between {
            from: "bakery".into(),
            to: to.into(),
        },
        2.,
        0.6,
        1.8,
    )
    .unwrap()
}

#[test]
fn village_destinations() {
    let mut s = Session::default();
    let samples = if cfg!(debug_assertions) { 10 } else { 10_000 };
    for seed in 0..samples {
        let recipe = Recipe {
            seed,
            homes: (seed % 5) as u8,
            trees: 28,
            rocks: 10,
            landscape: if seed % 2 == 0 {
                Landscape::Meadow
            } else {
                Landscape::Hillside
            },
            ..Recipe::default()
        };
        s.execute(Command::Generate { recipe }).unwrap();
        let snapshot = s.world.snapshot();
        assert_eq!(snapshot.paths.len(), 3 + usize::from(recipe.homes));
        for &id in snapshot.paths.keys().filter(|&&id| id != "bakery") {
            let trip = journey(&s.world, id);
            assert!(
                matches!(trip.status, MotionStatus::Arrived),
                "{recipe:?} {id} {:?}",
                trip.status
            );
        }
    }
}

#[test]
#[ignore = "release stress and timing probe"]
fn village_sweep() {
    use std::time::Instant;
    for (trees, rocks, homes) in [(16, 6, 2), (28, 10, 4)] {
        let mut bake = Vec::new();
        let mut routes = Vec::new();
        let mut trips = Vec::new();
        let mut s = Session::default();
        let samples = if cfg!(debug_assertions) { 5 } else { 200 };
        for seed in 0..samples {
            let landscape = if seed % 2 == 0 {
                Landscape::Meadow
            } else {
                Landscape::Hillside
            };
            let recipe = Recipe {
                seed,
                trees,
                rocks,
                homes,
                landscape,
                ..Recipe::default()
            };
            let now = Instant::now();
            s.execute(Command::Generate { recipe }).unwrap();
            bake.push(now.elapsed());
            let now = Instant::now();
            let snap = std::hint::black_box(s.world.snapshot());
            routes.push(now.elapsed());
            assert!(snap.paths.values().all(Option::is_some), "{recipe:?}");
            let now = Instant::now();
            let trip = journey(&s.world, "mill");
            trips.push(now.elapsed());
            assert!(
                matches!(trip.status, MotionStatus::Arrived),
                "{recipe:?} {:?}",
                trip.status
            );
        }
        for (name, mut results) in [
            ("generation", bake),
            ("snapshot", routes),
            ("forecast", trips),
        ] {
            results.sort_unstable();
            eprintln!(
                "{trees} trees {name} p50/p95/max: {:?}",
                [50, 95, 100].map(|p| results[(results.len() * p).div_ceil(100) - 1])
            );
        }
    }
}
