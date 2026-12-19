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
