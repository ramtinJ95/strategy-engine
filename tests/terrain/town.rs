use strategy_engine::{
    Command, Landscape, Motion, MotionStatus, Recipe, Route, Session, traffic::TrafficStatus,
};

fn town(shared: bool, per_ward: u16) -> Session {
    let mut s = Session::default();
    for line in include_str!("../../scenes/town.jsonl").lines() {
        let mut cmd = serde_json::from_str(line).unwrap();
        if let Command::Traffic { flows } = &mut cmd {
            for (i, flow) in flows.iter_mut().enumerate() {
                flow.count = per_ward;
                if shared {
                    flow.to = format!("mill-{}", (i / 4 + 1) * 4);
                }
            }
        }
        s.execute(cmd).unwrap();
    }
    s
}

#[test]
fn the_town_is_connected_and_scenery_does_not_move_doorsteps() {
    let mut s = Session::default();
    let seeds = if cfg!(debug_assertions) { 5 } else { 100 };
    for seed in 0..seeds {
        let mut recipe = Recipe {
            seed,
            homes: (seed % 5) as u8,
            trees: 0,
            rocks: 0,
            landscape: Landscape::Town,
            ..Recipe::default()
        };
        s.execute(Command::Generate { recipe }).unwrap();
        let bare = serde_json::to_value(s.world.snapshot()).unwrap();
        (recipe.trees, recipe.rocks) = Landscape::Town.scenery_limits();
        s.execute(Command::Generate { recipe }).unwrap();
        let map = s.world.snapshot();
        assert_eq!(map.paths.len(), 16 * (usize::from(recipe.homes) + 3));
        assert!(map.paths.values().all(Option::is_some));
        assert_eq!(serde_json::to_value(&map.paths).unwrap(), bare["paths"]);
        let ids = map.paths.keys().filter(|&&id| id != "bakery");
        for &id in ids {
            let trip = Motion::forecast(
                &s.world,
                Route::Between {
                    from: "bakery".into(),
                    to: id.into(),
                },
                2.,
                0.6,
                1.8,
            )
            .unwrap();
            assert!(
                matches!(trip.status, MotionStatus::Arrived),
                "{seed} {id} {:?}",
                trip.status
            );
        }
    }
}

#[test]
fn exact_axis_turns_clear_the_follower_at_every_market() {
    // At z = -50.25 a weighted lerp on an eastbound leg used to drift
    // into the follower's clearance by one ulp, deadlocking the lane.
    let mut s = town(false, 20);
    s.execute(Command::StepCensus { ticks: 3600 }).unwrap();
    let t = s.traffic().unwrap();
    assert_eq!(t.status, TrafficStatus::Complete);
    assert_eq!(t.arrived, 320);
    assert_eq!(t.work.unwrap().units_done, 1600);
}
