use glam::DVec2;
use serde_json::{Value, json};
use strategy_engine::{Command, Session};

fn courtyard() -> Value {
    serde_json::from_str(include_str!("../scenes/courtyard.json")).unwrap()
}

fn edit(session: &mut Session, input: Value) -> Result<(), String> {
    let command: Command = serde_json::from_value(input).map_err(|e| e.to_string())?;
    session.execute(command).map(|_| ())
}

fn load(plan: Value) -> Session {
    let mut session = Session::default();
    edit(&mut session, json!({"op":"map", "plan":plan})).unwrap();
    session
}

fn between(from: &str, to: &str) -> Value {
    json!({"op":"travel","route":{"between":{"from":from,"to":to}},"speed":2,"width":0.6,"height":1.8})
}

fn finish(s: &mut Session) -> Value {
    serde_json::to_value(s.execute(Command::Step { ticks: 1200 }).unwrap()).unwrap()
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "release blocked approach and whole-town generation timings"]
fn benchmark_blocked_town() {
    use std::time::Instant;
    let mut session = Session::default();
    session
        .execute(
            serde_json::from_str(include_str!("../scenes/town.jsonl").lines().next().unwrap())
                .unwrap(),
        )
        .unwrap();
    let mut plan = serde_json::to_value(&session.world).unwrap();
    plan["sites"]["block"] = json!({"center":[-71.75,-48.25],"size":[1,1],"prop":"boulder"});
    for mode in ["blocked", "pinned", "unguided"] {
        plan["auto_roads"] = json!(mode != "blocked");
        if mode == "unguided" {
            plan["roads"] = json!({});
        }
        let world = load(plan.clone()).world;
        let mut times = Vec::new();
        for i in 0..23 {
            let start = Instant::now();
            let map = world.snapshot();
            let elapsed = start.elapsed();
            assert!(map.paths["bakery"].is_some());
            if mode == "unguided" {
                assert!(map.generated_roads.len() > 100);
            }
            if i >= 3 {
                times.push(elapsed);
            }
        }
        times.sort();
        eprintln!("{mode} snapshot p50 {:?} p95 {:?}", times[9], times[18]);
    }
}

#[test]
fn landmarks_are_plan_data_not_site_names_and_do_not_reroute_walkers() {
    let plan = courtyard();
    let mut plain = load(plan.clone());
    edit(&mut plain, between("bakery", "mill")).unwrap();
    let travel = finish(&mut plain);
    for kit in ["sails", "lantern", "twin_stacks"] {
        let mut marked = plan.clone();
        marked["sites"]["bakery"]["landmark"] = json!(kit);
        let mut s = load(marked);
        let exported = serde_json::to_value(&s.world).unwrap();
        assert_eq!(exported["sites"]["bakery"]["landmark"], kit);
        assert_eq!(
            serde_json::to_value(load(exported.clone()).world).unwrap(),
            exported
        );
        edit(&mut s, between("bakery", "mill")).unwrap();
        assert_eq!(finish(&mut s), travel);
        for bad in [
            json!({"op":"site","id":"bakery","center":[-12,0],"size":[3,4],"door":"east","landmark":kit}),
            json!({"op":"site","id":"bakery","center":[-12,0],"size":[5,5],"landmark":kit}),
        ] {
            assert!(edit(&mut s, bad).is_err());
            assert_eq!(serde_json::to_value(&s.world).unwrap(), exported);
        }
    }
}

#[test]
fn courtyard_walk_uses_every_sample_and_tracks_a_moved_fountain() {
    let mut s = load(courtyard());
    let walk = between("bakery", "mill");
    edit(&mut s, walk.clone()).unwrap();
    let before = finish(&mut s);
    assert_eq!(before["status"], "arrived");
    let snapshot = s.world.snapshot();
    let road = &snapshot.generated_roads[0];
    let actual = &s.motion().unwrap().points;
    let offset = snapshot.paths["bakery"].as_ref().unwrap().len();
    for (p, q) in road.iter().rev().zip(&actual[offset..offset + road.len()]) {
        assert_eq!([p.x, p.y], [q.x, q.z]);
    }
    assert_eq!(before["tick"], 649);
    edit(&mut s, between("mill", "bakery")).unwrap();
    let reverse = finish(&mut s);
    assert_eq!(reverse["status"], "arrived");
    assert!(
        reverse["points"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .eq(before["points"].as_array().unwrap())
    );
    edit(
        &mut s,
        json!({"op":"site","id":"fountain","center":[0,-6],"size":[4,4]}),
    )
    .unwrap();
    assert!(s.motion().is_none());
    edit(&mut s, walk).unwrap();
    let direct = finish(&mut s);
    assert_eq!(direct["status"], "arrived");
    assert_eq!(direct["distance"], 19.);
    assert_eq!(direct["tick"], 570);
}

#[test]
fn a_closed_leaf_stops_departure_or_arrival_but_does_not_change_the_route() {
    for id in ["bakery", "mill"] {
        let mut plan = courtyard();
        plan["sites"][id]["door_angle"] = json!(0);
        let mut s = load(plan);
        edit(&mut s, between("bakery", "mill")).unwrap();
        let reply = finish(&mut s);
        assert_eq!(reply["status"], "blocked");
        assert_eq!(reply["hit"]["site"], id);
        assert_eq!(reply["hit"]["part"], "door");
        assert_eq!(reply["distance"].as_f64().unwrap() < 0.5, id == "bakery");
    }
}

#[test]
fn junctions_split_at_projections_crossings_and_collinear_overlaps() {
    // The projected approaches are (-6,0) and (0,6). The main route
    // crosses at (0,0); an alternate, longer road goes around the outside.
    let mut s = load(json!({"sites":{
        "a":{"center":[-6,-6],"size":[4,4],"door":"south","door_angle":90},
        "b":{"center":[6,6],"size":[4,4],"door":"west","door_angle":90}
    },"roads":{
        "west":[[-10,0],[-2,0]], "overlap":[[3,0],[-4,0]],
        "south":[[0,-2],[0,10]], "long":[[-9,0],[-9,9],[0,9]]
    }}));
    edit(&mut s, between("a", "b")).unwrap();
    let short = finish(&mut s);
    assert_eq!(short["status"], "arrived");
    assert_eq!(short["distance"], 21.);
    assert!(
        s.motion()
            .unwrap()
            .points
            .iter()
            .any(|p| p.x == 0. && p.z == 0.)
    );
    edit(&mut s, json!({"op":"remove","id":"overlap"})).unwrap();
    edit(&mut s, between("a", "b")).unwrap();
    let long = finish(&mut s);
    assert_eq!(long["status"], "arrived");
    assert_eq!(long["distance"], 33.);
}

#[test]
fn disconnected_networks_and_bad_endpoints_leave_the_previous_trial_intact() {
    let mut s = load(json!({"sites":{
        "a":{"center":[-6,5],"size":[4,4],"door":"north"},
        "b":{"center":[6,5],"size":[4,4],"door":"north"},
        "c":{"center":[0,-5],"size":[4,4],"door":"south","disconnected":true}
    },"roads":{"a1":[[-9,0],[0,0]],"b1":[[0.01,0],[9,0]]}}));
    edit(
        &mut s,
        json!({"op":"travel","route":{"path":"a"},"speed":2,"width":0.6,"height":1.8}),
    )
    .unwrap();
    let before = serde_json::to_value(s.motion()).unwrap();
    for id in ["b", "c", "a", "missing"] {
        assert!(edit(&mut s, between("a", id)).is_err());
        assert_eq!(serde_json::to_value(s.motion()).unwrap(), before);
    }
}

#[test]
fn failed_entrances_retry_after_the_gate_builds_a_road_into_the_yard() {
    let mut plan = json!({
        "auto_roads":true, "roads":{"ground":[[-50,-10],[50,-10]]},
        "sites":{
            "wn":  {"center":[0,30], "size":[41,1]},
            "ww":  {"center":[-20,15], "size":[1,25.8]},
            "we":  {"center":[20,15], "size":[1,25.8]},
            "wsl": {"center":[-10.25,0], "size":[20.5,1]},
            "wsr": {"center":[11.35,0], "size":[18.3,1]},
            "gate":{"center":[1.1,24.75], "size":[2,4], "door":"north"},
            "h1":  {"center":[-8,6], "size":[3,3], "door":"south"},
            "h2":  {"center":[8,14], "size":[3,3], "door":"west"}
        }
    });
    // The 2.2 m gate leaves x=1..1.2 through z=-1.5..1.5 after
    // 1 m clearance. To see through it from the yard needs
    // |x-1.1| <= z/15. Neither side start nor any interior detour
    // corner fits: even the nearest corners (0.75 and 1.45 at z=1.95)
    // miss by 0.35 - 1.95/15 = 0.22 m. Keep the obstacles but omit
    // the only start that can see the road.
    plan["sites"]["gate"]["disconnected"] = json!(true);
    assert!(
        load(plan.clone())
            .world
            .snapshot()
            .generated_roads
            .is_empty()
    );

    // Starts 2.25 m beyond the doors have bounds 19.75, 24 and 30.5 m
    // to z=-10. Both side starts fail before the gate builds its road.
    // They now project straight onto it, h2 (3.15 m) before h1 (9.1 m).
    plan["sites"]["gate"]["disconnected"] = json!(false);
    let s = load(plan);
    let snapshot = s.world.snapshot();
    assert_eq!(snapshot.generated_roads.len(), 3);
    for (road, [x, z, end_z]) in snapshot.generated_roads.iter().zip([
        [1.1, 20.5, -10.],
        [4.25, 14., 14.],
        [-8., 9.75, 9.75],
    ]) {
        assert_eq!(road.len(), 2);
        assert_eq!(road[0], DVec2::new(x, z));
        assert!(road[1].abs_diff_eq(DVec2::new(1.1, end_z), 1e-12));
    }
}

#[test]
fn generated_roads_detour_clear_and_return_without_changing_the_plan() {
    let mut session = load(courtyard());
    let before = session.world.snapshot();
    assert_eq!(before.generated_roads.len(), 1);
    let road = &before.generated_roads[0];
    assert!(road.len() > 4, "expected sampled bends");
    for (id, end) in [("mill", road.first()), ("bakery", road.last())] {
        assert_eq!(before.paths[id].as_ref().unwrap().last(), end);
    }
    assert!(
        before
            .svg()
            .contains(&format!("{},{} ", road[2].x, road[2].y))
    );
    let original = serde_json::to_value(before).unwrap();
    let authored = serde_json::to_value(&session.world).unwrap();
    assert!(authored.get("generated_roads").is_none());
    assert_eq!(authored["roads"], json!({}));
    assert_eq!(
        serde_json::to_value(load(authored).world.snapshot()).unwrap(),
        original
    );

    for z in (-12_i32..=12).rev() {
        let center = DVec2::new(0., z as f64 / 3.);
        edit(
            &mut session,
            json!({"op":"site", "id":"fountain", "center":center, "size":[4,4]}),
        )
        .unwrap();
        let snapshot = session.world.snapshot();
        assert_eq!(snapshot.generated_roads.len(), 1);
        let route = &snapshot.generated_roads[0];
        if z.abs() >= 9 {
            assert_eq!(route.len(), 2);
        }
        for pair in route.windows(2) {
            for step in 0..=50 {
                let p = pair[0].lerp(pair[1], step as f64 / 50.);
                assert!((p - center).abs().max_element() >= 3. - 1e-9);
            }
        }
        if z == 0 {
            assert_eq!(serde_json::to_value(snapshot).unwrap(), original);
        }
    }
}

#[test]
fn facing_doors_share_a_short_lane_instead_of_losing_both_connections() {
    for gap in [2.5, 3., 4.5, 4.501] {
        let x = 2. + gap * 0.5;
        let session = load(json!({"auto_roads":true, "sites":{
            "a":{"center":[-x,0],"size":[4,4],"door":"east"},
            "b":{"center":[x,0],"size":[4,4],"door":"west"}
        }}));
        let snapshot = session.world.snapshot();
        assert_eq!(snapshot.generated_roads.len(), 1);
        assert!(snapshot.paths.values().all(Option::is_some));
        let lane = &snapshot.generated_roads[0];
        assert_eq!(lane.len(), 2);
        assert!(lane[0].distance(lane[1]) >= 0.01);
        assert!(lane.iter().all(|p| p.x.abs() <= gap * 0.5 - 1.));
    }
}

#[test]
fn opting_out_removes_only_the_demand_not_the_obstacle() {
    let mut plan = courtyard();
    plan["sites"]["fountain"]["door"] = json!("north");
    plan["sites"]["fountain"]["disconnected"] = json!(true);
    let mut session = load(plan);
    let initial = session.world.snapshot();
    assert!(initial.paths["fountain"].is_none());
    assert!(initial.generated_roads[0].len() > 2);
    let original = serde_json::to_value(initial).unwrap();
    let mut store = json!({"op":"site","id":"store","center":[0,10],"size":[5,4],"door":"north"});
    edit(&mut session, store.clone()).unwrap();
    let joined = session.world.snapshot();
    assert_eq!(joined.generated_roads.len(), 2);
    assert!(joined.paths["store"].is_some());
    store["disconnected"] = json!(true);
    edit(&mut session, store).unwrap();
    assert_eq!(
        serde_json::to_value(session.world.snapshot()).unwrap(),
        original
    );
    edit(&mut session, json!({"op":"remove","id":"mill"})).unwrap();
    let alone = session.world.snapshot();
    assert!(alone.generated_roads.is_empty());
    assert!(alone.paths["bakery"].is_none());
    assert!(alone.svg().contains("#e04226"));
    assert!(alone.svg().contains("#879498"));
}

#[test]
fn pinned_roads_seed_the_network_and_rejected_edits_are_atomic() {
    let mut plan = courtyard();
    plan["roads"] = json!({"main":[[-20,-9],[20,-9]]});
    let mut session = load(plan.clone());
    edit(&mut session, between("bakery", "mill")).unwrap();
    let trip = finish(&mut session);
    assert_eq!(trip["status"], "arrived");
    assert_eq!(trip["distance"], 37.);
    let before = serde_json::to_value(session.world.snapshot()).unwrap();
    assert_eq!(before["roads"], json!({"main":[[-20.,-9.],[20.,-9.]]}));
    assert!(
        session
            .world
            .snapshot()
            .generated_roads
            .iter()
            .any(|r| r.last().unwrap().y == -9.)
    );
    plan["sites"]["store"]["wall_height"] = json!(1.);
    for bad in [
        json!({"op":"site","id":"fountain","center":[0,-9],"size":[4,4]}),
        json!({"op":"site","id":"bakery","center":[0,0],"size":[4,4],"door":"north","roof_rise":9}),
        json!({"op":"site","id":"fountain","center":[0,0],"size":[4,4],"disconnected":true}),
        json!({"op":"site","id":"fountain","center":[0,0],"size":[4,4],"typo":1}),
        json!({"op":"map","plan":plan}),
        json!({"op":"map","plan":before}),
    ] {
        assert!(edit(&mut session, bad).is_err());
        assert_eq!(
            serde_json::to_value(session.world.snapshot()).unwrap(),
            before
        );
    }
}
