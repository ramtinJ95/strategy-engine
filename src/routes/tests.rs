use super::auto::{Retry, generate_on, risks_junction, round_bends, shorten_retries};
use super::graph::{Visibility, nearest};
use super::*;
use crate::Side;
use std::cell::OnceCell;

#[test]
fn round_bends_filters_the_same_projection_by_owner() {
    let mut s = crate::Session::default();
    s.execute(
        serde_json::from_str(
            r#"{"op":"map","plan":{"sites":{},"spans":{
        "pass":{"center":[0,0],"size":[64,32],"height":5,"clear_height":4.5,"opening_width":10}
    }}}"#,
        )
        .unwrap(),
    )
    .unwrap();
    // Test the setback filter alone, not whether a ground road can be
    // installed on a shoulder. The opening and rim are far from this bend.
    let bend = vec![
        DVec2::new(-20., 8.),
        DVec2::new(-14., 8.),
        DVec2::new(-14., 2.),
    ];
    let mut rock = Site::new([-17.25, 4.75], [4., 4.], None);
    rock.prop = Some(crate::Prop::Boulder);
    rock.level = Some("pass".into());
    s.world.place("rock".into(), rock.clone()).unwrap();
    assert_eq!(round_bends(&s.world, "pass", bend.clone()), bend);
    let rounded = round_bends(&s.world, GROUND, bend.clone());
    assert_eq!(rounded.get(4), Some(&DVec2::new(-14.375, 7.625)));

    rock.level = None;
    s.world.place("rock".into(), rock).unwrap();
    assert_eq!(round_bends(&s.world, GROUND, bend.clone()), bend);
}

#[test]
fn rim_retry_junction_at_a_shared_end_depends_on_direction() {
    let cut = DVec2::new(-13., -9.);
    let landing = DVec2::new(-18., -9.);
    let mid = (cut + landing) * 0.5;
    for (a, b, risk) in [
        (cut, cut + DVec2::X, false),
        (cut, mid, true),
        (landing, landing - DVec2::X, false),
        (landing, mid, true),
        (cut, landing, true),
        (cut, cut, false),
        (landing, landing, false),
        (mid, mid, true),
    ] {
        for p in [[a, b], [b, a]] {
            assert_eq!(risks_junction(cut, landing, &p), risk, "{p:?}");
        }
    }
}

#[test]
fn rim_retry_guard_counts_the_upper_crossing_between_its_portals() {
    // Isolate substitution from the auction: supply a winning retry
    // across the deck and a feeder that would bypass its middle.
    let mut s = crate::Session::default();
    let map = include_str!("../../scenes/terrace-rim.jsonl")
        .lines()
        .next()
        .unwrap();
    s.execute(serde_json::from_str(map).unwrap()).unwrap();
    let start = DVec2::new(-4., 0.);
    let landing = DVec2::new(4., 0.);
    let join = DVec2::new(1., 1.);
    let feeder = [landing, join];
    let points = [start, landing];
    let mut roads = [points.to_vec()];
    let mut retries = [Retry {
        index: 0,
        portal: 0,
        points,
    }];
    shorten_retries(
        &s.world,
        "pass",
        &[&feeder, &[landing; 2]],
        1,
        &mut roads,
        &mut retries,
        |_, _| true,
    );
    // Neither end of the upper crossing touches the retry, but [0,0] does.
    assert_eq!(roads[0], points);
}

#[test]
fn rim_retries_share_the_unchanged_road_set() {
    // All starts are at z=-9. The nearest portal to the four eastern
    // starts is x=-5, but reaching it would run along the rim. They
    // must retry west to the stair, losing to each 24 m western link.
    let mut session = crate::Session::default();
    let map = include_str!("../../scenes/terrace-rim.jsonl")
        .lines()
        .next()
        .unwrap();
    let crate::Command::Map { mut plan } = serde_json::from_str(map).unwrap() else {
        unreachable!()
    };
    plan.auto_roads = true;
    plan.roads.clear();
    plan.sites.clear();
    plan.spans.get_mut("pass").unwrap().north_terrace_x = Some(-5.);
    for (stair, width, starts, expected, max_solves, feeder_checks, max_projections) in [
        (
            -146.,
            4.,
            &[-8., -14., -20., -26., -50., -74., -98., -122.][..],
            &[
                [-122., -146.],
                [-98., -122.],
                [-74., -98.],
                [-50., -74.],
                // Keep following the branch back to the same stair.
                // Neither the 24 m retry nor the last 6 m retry
                // should duplicate any of the roads already built.
                [-26., -50.],
                [-20., -26.],
                [-14., -20.],
                [-8., -14.],
            ][..],
            10,    // Eight first attempts and two shorter joins.
            1..=7, // One landing: classify each earlier stroke at most once.
            416,   // Including feeder walks and both doorstep projections.
        ),
        // At x=-9 the new road and the rejected portal are both 4 m
        // away. Generated roads precede portals, so the retry must expire.
        (
            -19.,
            2.,
            &[-9., -13.][..],
            &[[-13., -19.], [-9., -13.]][..],
            3,
            0..=0, // A new primary, not a shortened retry.
            32,
        ),
    ] {
        let mut plan = plan.clone();
        plan.terrace.as_mut().unwrap().stair_x = stair;
        for (i, &x) in starts.iter().enumerate() {
            plan.sites.insert(
                format!("house{i}"),
                Site::new([x, -13.25], [width, 4.], Some(Side::South)),
            );
        }
        session.execute(crate::Command::Map { plan }).unwrap();
        ROUTERS.set(0);
        SOLVES.set(0);
        FEEDER_CHECKS.set(0);
        PROJECTIONS.set(0);
        let roads = generate_on(&session.world, GROUND);
        assert_eq!(roads.len(), expected.len());
        for (road, pair) in roads.iter().zip(expected) {
            assert_eq!(road, &pair.map(|x| DVec2::new(x, -9.)));
        }
        let (routers, solves) = (ROUTERS.get(), SOLVES.get());
        let checks = FEEDER_CHECKS.get();
        let projections = PROJECTIONS.get();
        eprintln!(
            "{} starts: {routers} routers, {solves} solves, {checks} feeder checks, {projections} projections",
            starts.len()
        );
        assert!((1..=roads.len()).contains(&routers), "{routers} routers");
        assert!((1..=max_solves).contains(&solves), "{solves} solves");
        assert!(feeder_checks.contains(&checks), "{checks} feeder checks");
        assert!(projections <= max_projections, "{projections} projections");
    }
}

#[cfg(all(test, debug_assertions))]
#[test]
fn routing_work_budget_for_local_and_shared_detours() {
    // Count exact footprint clips, not milliseconds on a shared runner.
    let measure = |world: &World, entrances, limit| {
        CLIPS.set(0);
        let map = world.snapshot();
        let clips = CLIPS.get();
        assert_eq!(map.paths.len(), entrances);
        assert!(map.paths.values().all(Option::is_some));
        eprintln!("{entrances} entrances: {clips} clips");
        assert!(
            (1..=limit).contains(&clips),
            "{clips} footprint clips (budget {limit})"
        );
    };
    let mut town = crate::Session::default();
    town.execute(
        serde_json::from_str(
            include_str!("../../scenes/town.jsonl")
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    town.world
        .place("block".into(), Site::new([-71.75, -48.25], [1., 1.], None))
        .unwrap();
    assert!(
        town.world.snapshot().paths["bakery"]
            .as_ref()
            .unwrap()
            .len()
            > 3
    );
    measure(&town.world, 112, 1_000);
    town.world.roads.clear();
    town.world.auto_roads = true;
    measure(&town.world, 112, 4_000_000);

    let mut wall = World::default();
    wall.roads.insert(
        "main".into(),
        Road::Plain(vec![DVec2::new(-200., -20.), DVec2::new(200., -20.)]),
    );
    wall.place("wall".into(), Site::new([0., 0.], [380., 6.], None))
        .unwrap();
    for i in 0..96 {
        let center = [f64::from(i % 24 - 12) * 8., 10. + f64::from(i / 24) * 8.];
        wall.place(
            format!("hut{i}"),
            Site::new(center, [4., 4.], Some(Side::North)),
        )
        .unwrap();
    }
    measure(&wall, 96, 400_000);
}

#[test]
fn local_detours_match_a_full_corner_search() {
    let mut world = World::default();
    for (i, p) in [
        [-6., 0.],
        [0., 0.],
        [6., 0.],
        [-3., 5.],
        [3., 5.],
        [0., 10.],
        [20., 12.],
    ]
    .into_iter()
    .enumerate()
    {
        world
            .place(format!("block{i}"), Site::new(p, [3., 3.], None))
            .unwrap();
    }
    let road = [DVec2::new(-16., -4.), DVec2::new(16., -4.)];
    let roads = [road.as_slice()];
    let graph = Visibility::new(&world, SETBACK, 0., GROUND);
    let route = graph.router(&roads);
    let mut blocked = 0;
    for x in -18..=18 {
        for z in [3., 8., 13.] {
            let start = DVec2::new(f64::from(x), z);
            let end = nearest(start, &roads).unwrap().next;
            let obstructed = graph.bounds.iter().any(|b| b.cuts(start, end));
            assert_eq!(graph.blocked(start, end), obstructed);
            if obstructed {
                blocked += 1;
                let expected = graph.detour(start, &roads, &graph.corners, &OnceCell::new());
                assert_eq!(graph.router(&roads)(start), expected);
                assert_eq!(route(start), expected);
            }
        }
    }
    assert!(blocked > 40);
}
