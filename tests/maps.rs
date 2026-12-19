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
