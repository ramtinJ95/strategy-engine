//! Reference the original Snapshot traversal, not Inputs or Snapshot::roads.
//! Both paths feed the same intersection builder and search.
use super::*;
use crate::{Command, Session};
use serde_json::json;

fn original<'a>(map: &Snapshot<'a>) -> Result<Network<'a>, String> {
    let mut pairs = Vec::new();
    let pinned = map
        .world
        .roads
        .iter()
        .filter(|(id, _)| Some(id.as_str()) != map.avoid_road)
        .map(|(_, road)| road);
    for road in pinned.chain(&map.generated_roads) {
        let level = road.owner(map.world);
        for p in road.windows(2) {
            if p[0] != p[1] {
                pairs.push(([p[0], p[1]], [level; 2]));
            }
        }
    }
    if let Some(stairs) = map.stair_link {
        pairs.push((stairs, [GROUND; 2]));
    }
    for (&level, c) in &map.crossings {
        pairs.push((c.ground, [GROUND; 2]));
        pairs.push((c.upper, [level; 2]));
        pairs.extend(c.grades().map(|pair| (pair, [GROUND, level])));
        if let Some(stairs) = c.stairs {
            pairs.push((stairs, [level, GROUND]));
        }
    }
    Network::from_pairs(pairs, 0).map_err(|e| e.to_string())
}

pub(super) fn scene(commands: &str) -> World {
    let mut session = Session::default();
    for line in commands.lines() {
        let cmd = serde_json::from_str(line).unwrap();
        if matches!(cmd, Command::Traffic { .. }) {
            break;
        }
        session.execute(cmd).unwrap();
    }
    session.world
}

type Itinerary<'a> = (u64, Vec<([u64; 2], &'a str)>);

fn bits<'a>(via: &[RoutePoint<'a>]) -> Itinerary<'a> {
    let cost = via
        .windows(2)
        .fold(0., |d, p| d + p[0].at.distance(p[1].at));
    (
        cost.to_bits(),
        via.iter()
            .map(|p| (p.at.to_array().map(f64::to_bits), p.level))
            .collect(),
    )
}

fn compare(world: &World, avoid: Option<&str>) {
    compare_with(world, avoid, None);
}

pub(crate) fn compare_with(
    world: &World,
    avoid: Option<&str>,
    mut package: Option<crate::regions::Navigation>,
) {
    let mut reference = world.snapshot();
    let mut actual = world.snapshot();
    reference.avoid_road = avoid;
    actual.avoid_road = avoid;
    let old = original(&reference).unwrap();
    let input;
    let graph;
    let detached = if let Some(nav) = &package {
        assert_eq!(
            nav.inputs.roads,
            reference.roads().cloned().collect::<Vec<_>>()
        );
        assert_eq!(nav.paths.len(), actual.paths.len());
        for (id, path) in &mut actual.paths {
            *path = nav.paths[*id].2.clone();
        }
        assert_eq!(actual.paths, reference.paths);
        &nav.graph
    } else {
        input = Inputs::from(&actual);
        graph = Network::build(&input, |id| id).unwrap();
        &graph
    };
    // Node order is observable even when no door happens to use a link.
    assert_eq!(bits(&old.nodes).1, bits(&detached.nodes).1);
    assert_eq!(old.edges, detached.edges);
    for &a in &old.nodes {
        for &b in &old.nodes {
            let expected = old.shortest(a, b);
            let got = detached.shortest(a, b);
            assert_eq!(
                expected.as_deref().map(bits),
                got.as_deref().map(bits),
                "{a:?} -> {b:?}"
            );
        }
    }
    reference.network.set(Ok(old)).unwrap();
    if let Some(nav) = &mut package {
        // The pass ends are not buildings. Bind test-only, zero-length
        // approaches to the original and reopened road ends respectively.
        let pass = &world.roads["pass"];
        let road = nav.roads().find(|(id, _)| *id == "pass").unwrap().1;
        let last = pass.len() - 1;
        let ends = [
            ("pass_start", pass[0], road[0]),
            ("pass_end", pass[last], road[last]),
        ];
        for (id, original, stored) in ends {
            reference
                .paths
                .insert(id, Some(Road::Plain(vec![original])));
            let path = Some(Road::Plain(vec![stored]));
            nav.paths.insert(
                id.into(),
                (crate::Side::West, false, path, (stored, stored)),
            );
        }
    }
    let mut session = Session {
        world: world.clone(),
        ..Session::default()
    };
    let ids: Vec<_> = reference.paths.keys().copied().chain(["missing"]).collect();
    for &from in &ids {
        for &to in &ids {
            let expected = reference.between(from, to);
            let got = if let Some(nav) = &package {
                let route = nav.route(from, to);
                assert_eq!(
                    serde_json::to_vec(&expected).unwrap(),
                    serde_json::to_vec(&route).unwrap()
                );
                route
            } else if avoid.is_some() {
                actual.between(from, to)
            } else {
                session
                    .execute(Command::Route {
                        from: from.into(),
                        to: to.into(),
                    })
                    .map(|reply| match reply {
                        crate::Reply::Route { via } => via,
                        _ => unreachable!(),
                    })
            };
            assert_eq!(
                expected.as_deref().map(bits),
                got.as_deref().map(bits),
                "{from} -> {to}"
            );
        }
    }
}

#[test]
fn detached_landings_still_connect_only_the_declared_owners() {
    let ridge = include_str!("../../scenes/ridge.jsonl");
    let grade = include_str!("../../scenes/grade.jsonl");
    let turned = include_str!("../../scenes/turned-grade.jsonl");
    let rim = include_str!("../../scenes/terrace-rim.jsonl");
    for (scene_text, id, foot, top) in [
        (ridge, "ridge", [-7., 21.], [-7., 5.]),
        (grade, "pass", [-9., 0.], [-7., 0.]),
        (turned, "pass", [0., -9.], [0., -7.]),
        (rim, "pass", [1., -9.], [1., -7.]),
    ] {
        let world = scene(scene_text);
        let input = Inputs::from(&world.snapshot());
        drop(world);
        let graph = Network::build(&input, |id| id).unwrap();
        let [a, b] = [(foot, GROUND), (top, id)].map(|(p, level)| RoutePoint {
            at: p.into(),
            level,
        });
        for (start, end) in [(a, b), (b, a)] {
            let mut path = graph.shortest(start, end).unwrap();
            path.dedup_by(|p, q| p.at == q.at && p.level == q.level);
            assert_eq!(bits(&path), bits(&[start, end]));
            let wrong = RoutePoint {
                level: start.level,
                ..end
            };
            assert!(graph.shortest(start, wrong).is_none());
        }
    }
}

#[test]
fn north_grade_precedes_south() {
    let world = scene(include_str!("../../scenes/terrace-rim.jsonl"));
    let links = world.spans.links("pass");
    assert!(
        links
            .grades()
            .eq([links.north.unwrap(), links.south.unwrap()])
    );
}

#[test]
fn skew_road_joins_the_north_grade_only_at_its_end() {
    let mut s = Session {
        world: scene(include_str!("../../scenes/terrace-rim.jsonl")),
        ..Session::default()
    };
    let road = |z: f64| {
        serde_json::from_value(json!({"op":"road","id":"north_lane",
        "level":"ground","points":[[-7,z],[1,-9]]}))
        .unwrap()
    };
    assert!(
        s.execute(road(-9.))
            .unwrap_err()
            .contains("north terrace landing")
    );
    assert!(
        s.execute(road(-9. - 1e-12))
            .unwrap_err()
            .contains("north terrace landing")
    );
    s.execute(road(-9. - 1e-6)).unwrap();
    let input = Inputs::from(&s.world.snapshot());
    let graph = Network::build(&input, |id| id).unwrap();
    let landing = DVec2::new(1., -9.);
    let lane = graph.segments.iter().find(|p| p.b == landing).unwrap();
    let grade = graph.segments.iter().find(|p| p.a == landing).unwrap();
    assert_eq!(grade.levels, [GROUND, "pass"]);
    assert_eq!(lane.a, DVec2::new(-7., -9. - 1e-6));
    let cuts = |s: &Segment| {
        s.cuts
            .iter()
            .map(|&i| graph.nodes[i].at)
            .collect::<Vec<_>>()
    };
    assert_eq!(cuts(lane), [lane.a, landing, landing]);
    // Both the skew lane and the existing deck road share their endpoints.
    let deck = DVec2::new(1., -7.);
    assert_eq!(cuts(grade), [landing, landing, deck, deck]);
    assert!(lane.cuts.iter().any(|i| grade.cuts.contains(i)));
}

#[test]
fn span_endpoints_and_landing_routes_match() {
    compare(&scene(include_str!("../../scenes/grade.jsonl")), None);
    compare(
        &scene(include_str!("../../scenes/turned-grade.jsonl")),
        None,
    );
    compare(&scene(include_str!("../../scenes/terrace-rim.jsonl")), None);
    compare(
        &scene(include_str!("../../scenes/turned-ridge.jsonl")),
        None,
    );
    compare(&layered(), None);
}

fn layered() -> World {
    scene(&format!(
        "{}\n{}",
        include_str!("../../scenes/ridge.jsonl")
            .lines()
            .next()
            .unwrap(),
        include_str!("../../tests/terrain/layered-roads.jsonl")
    ))
}

#[test]
fn pinned_generated_terrace_then_span() {
    let mut plan: serde_json::Value =
        serde_json::from_str(include_str!("../../scenes/hillside.json")).unwrap();
    plan["spans"] = json!({"chalk":{"center":[40,40],"size":[16,8],"height":4,"clear_height":3.4,"opening_width":3}});
    plan["roads"] = json!({"lane":[[32,20],[37,20]]});
    let world = scene(&json!({"op":"map","plan":plan}).to_string());
    assert!(!world.snapshot().generated_roads.is_empty());
    compare(&world, None);
}

#[test]
fn start_path_keeps_its_own_level_before_the_stairs() {
    let world = layered();
    let snapshot = world.snapshot();
    // Both doors are 13.5 - 2 m from the centre. Leave by 0.75 m,
    // then join the authored deck or tunnel at its 9.25 m endpoint.
    let east = ("east", "ridge", [[11.5, 0.], [10.75, 0.], [9.25, 0.]]);
    let north = ("north", GROUND, [[0., -11.5], [0., -10.75], [0., -9.25]]);
    for ((from, start, first), (to, end, last)) in [(east, north), (north, east)] {
        let via = snapshot.between(from, to).unwrap();
        for (p, at) in via[..3].iter().zip(first) {
            assert_eq!((p.at.to_array(), p.level), (at, start));
        }
        for (p, at) in via[via.len() - 3..].iter().rev().zip(last) {
            assert_eq!((p.at.to_array(), p.level), (at, end));
        }
    }
}

#[test]
fn route_merges_cuts_exactly_ten_nanometres_apart() {
    // Both vertical roads cross at their midpoints. With the first cut at
    // x=0 the distance to the second is exactly its X coordinate.
    let gap = 1e-8_f64;
    for dx in [gap, gap.next_up()] {
        let world = scene(
            &json!({"op":"map","plan":{"sites":{
                "a":{"center":[-8,0],"size":[4,4],"door":"east","door_angle":90},
                "b":{"center":[8,0],"size":[4,4],"door":"west","door_angle":90}
            },"roads":{
                "main":[[-4,0],[4,0]],"s1":[[0,-1],[0,1]],"s2":[[dx,-2],[dx,2]]
            }}})
            .to_string(),
        );
        let snapshot = world.snapshot();
        let via = snapshot.between("a", "b").unwrap();
        let xs: Vec<_> = via.iter().map(|p| p.at.x).collect();
        if dx == gap {
            assert_eq!(xs, [-6., -5.25, -4., 0., 4., 5.25, 6.]);
        } else {
            assert_eq!(
                xs,
                [-6., -5.25, -4., 0., 1.0000000000000002e-8, 4., 5.25, 6.]
            );
        }
    }
}

#[test]
fn equal_forks_overlap_opt_out_and_avoidance() {
    let world = scene(
        &json!({"op":"map","plan":{"sites":{
            "a":{"center":[-14,0],"size":[6,6],"door":"east"},
            "b":{"center":[14,0],"size":[6,6],"door":"west"},
            "c":{"center":[0,12],"size":[4,4],"door":"north","disconnected":true}
        },"roads":{
            "north":[[-4,0],[-4,-4],[4,-4],[4,0]],
            "south":[[-4,0],[-4,4],[4,4],[4,0]],
            "west":[[-9,0],[-6,0]],"overlap":[[-4,0],[-7,0]],"east":[[4,0],[9,0]]
        }}})
        .to_string(),
    );
    compare(&world, None);
    // Both forks cost 30 m door to door. The tied route goes south.
    let map = world.snapshot();
    let route = map.between("a", "b").unwrap();
    assert_eq!(bits(&route).0, 30f64.to_bits());
    assert!(route.iter().any(|p| p.at == DVec2::new(-4., 4.)));
    assert_eq!(
        map.between("a", "c").unwrap_err(),
        "c disconnected from roads"
    );
    compare(&world, Some("south"));
    compare(&world, Some("overlap"));
}

fn check_tie(plan: serde_json::Value, [from, to]: [&str; 2], level: &str, expected: &[[f64; 2]]) {
    let mut session = Session {
        world: scene(&json!({"op":"map","plan":plan}).to_string()),
        ..Session::default()
    };
    let crate::Reply::Route { via } = session
        .execute(Command::Route {
            from: from.into(),
            to: to.into(),
        })
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(
        via.iter().map(|p| p.at.to_array()).collect::<Vec<_>>(),
        expected
    );
    assert!(via.iter().all(|p| p.level == level));
    compare(&session.world, None);
}

#[test]
fn grades_before_stairs_break_a_deck_tie() {
    let deck = |points: [[i32; 2]; 2]| json!({"level":"pass","points":points});
    let plan = json!({
        "spans":{"pass":{"center":[0,0],"size":[50,30],"height":5,"clear_height":3.25,
            "opening_width":4,"stair_x":-10,"west_bank":{"length":3,"height":5,"link_z":0}}},
        "sites":{
            "start":{"center":[-17,7],"size":[2,2],"door":"west","door_angle":90},
            "dest":{"center":[-6,-5],"size":[2,2],"door":"south","door_angle":90}
        },
        "roads":{
            "r1":deck([[-24,-14],[-24,14]]), "r2":deck([[-24,14],[-4,14]]),
            "r3":deck([[-24,0],[-4,0]]), "r4":deck([[-10,14],[-10,-14]]),
            "spur":deck([[-24,14],[-20,10]])
        }
    });
    // Both sides of the square cost 28 m. Visit the grade landing at
    // [-24,0] rather than the stair landing at [-10,14].
    check_tie(
        plan,
        ["start", "dest"],
        "pass",
        &[
            [-18., 7.],
            [-19.5, 7.],
            [-20., 10.],
            [-24., 14.],
            [-24., 0.],
            [-10., 0.],
            [-6., 0.],
            [-6., -3.25],
            [-6., -4.],
        ],
    );
}

#[test]
fn span_id_order_breaks_a_tie_between_tunnels() {
    let span = |x: i32| json!({"center":[x,0],"size":[16,8],"height":4,"clear_height":3.4,"opening_width":3});
    let plan = json!({
        "spans":{"a":span(-10),"b":span(10)},
        "roads":{"north_road":[[-12,-5],[12,-5]],"south_road":[[-12,5],[12,5]]},
        "sites":{
            "north":{"center":[0,-10],"size":[4,4],"door":"south","door_angle":90},
            "south":{"center":[0,10],"size":[4,4],"door":"north","door_angle":90}
        }
    });
    // Both passages cost 30 m between projections. Take a, not b.
    check_tie(
        plan,
        ["north", "south"],
        GROUND,
        &[
            [0., -8.],
            [0., -7.25],
            [0., -5.],
            [-10., -5.],
            [-10., 5.],
            [0., 5.],
            [0., 7.25],
            [0., 8.],
        ],
    );
}

#[test]
fn three_spans_break_a_tunnel_tie_by_id_not_position() {
    let span =
        |x| json!({"center":[x,0],"size":[16,8],"height":4,"clear_height":3.4,"opening_width":3});
    let plan = json!({
        "spans":{"z":span(-10),"a":span(10),"m":span(-34)},
        "roads":{"north_road":[[-36,-5],[12,-5]],"south_road":[[-36,5],[12,5]]},
        "sites":{
            "north":{"center":[0,-10],"size":[4,4],"door":"south","door_angle":90},
            "south":{"center":[0,10],"size":[4,4],"door":"north","door_angle":90}
        }
    });
    // West to east: m, z, a. The two 30 m alternatives are z and a.
    // Check all three ordinals, not just the winning passage.
    let world = scene(&json!({"op":"map","plan":plan}).to_string());
    let input = Inputs::from(&world.snapshot());
    let graph = Network::build(&input, |id| id).unwrap();
    let decks: Vec<_> = graph
        .nodes
        .iter()
        .filter(|p| p.level != GROUND)
        .map(|p| (p.level, p.at.x))
        .collect();
    // The upper link ends 1 m beyond each side of the 3 m opening.
    assert_eq!(
        decks,
        [
            ("a", 7.5),
            ("a", 12.5),
            ("m", -36.5),
            ("m", -31.5),
            ("z", -12.5),
            ("z", -7.5)
        ]
    );
    check_tie(
        plan,
        ["north", "south"],
        GROUND,
        &[
            [0., -8.],
            [0., -7.25],
            [0., -5.],
            [10., -5.],
            [10., 5.],
            [0., 5.],
            [0., 7.25],
            [0., 8.],
        ],
    );
}

#[test]
fn duplicate_consecutive_point_adds_no_segment() {
    let input = |points| Inputs {
        roads: vec![Road::Plain(points)],
        terrace: None,
        spans: vec![],
    };
    let [a, b, c] = [DVec2::ZERO, DVec2::X, DVec2::ONE];
    let clean = input(vec![a, b, c]);
    let repeated = input(vec![a, b, b, c]);
    let original = Network::build(&clean, |id| id).unwrap();
    let graph = Network::build(&repeated, |id| id).unwrap();
    let counts = |g: &Network| (g.nodes.len(), g.edges.iter().map(Vec::len).sum::<usize>());
    assert_eq!(counts(&original), (4, 8));
    assert_eq!(counts(&graph), counts(&original));
    let [start, end] = [a.midpoint(b), b.midpoint(c)].map(|at| RoutePoint { at, level: GROUND });
    assert_eq!(
        bits(&graph.shortest(start, end).unwrap()),
        bits(&original.shortest(start, end).unwrap())
    );
    // The raw graph keeps two coincident nodes, but takes this corner once.
    let via = graph.shortest(start, end).unwrap();
    assert_eq!(
        via.iter()
            .map(|p| (p.at.to_array(), p.level))
            .collect::<Vec<_>>(),
        [
            ([0.5, 0.], "ground"),
            ([1., 0.], "ground"),
            ([1., 0.5], "ground")
        ]
    );
}

#[test]
fn dense_input_still_rejects_a_million_and_one_overlaps() {
    // 1415 * 1414 / 2 = 1,000,405 candidate pairs.
    let points: Vec<_> = (0..=1415).map(|i| [i % 2, 0]).collect();
    let world = scene(&json!({"op":"road","id":"dense","points":points}).to_string());
    let map = world.snapshot();
    let input = Inputs::from(&map);
    let expected = "road graph exceeds one million overlapping segment pairs";
    assert_eq!(original(&map).unwrap_err(), expected);
    assert_eq!(Network::build(&input, |id| id).unwrap_err(), expected);
}

#[test]
fn measured_raw_nodes_and_directed_arcs() {
    for (world, counts) in [
        (
            scene(include_str!("../../scenes/highlands.jsonl")),
            (10, 26),
        ),
        (scene(include_str!("../../scenes/town.jsonl")), (26, 86)),
        (
            scene(include_str!("../../scenes/avenues.jsonl")),
            (128, 128),
        ),
        (layered(), (24, 84)),
    ] {
        let input = Inputs::from(&world.snapshot());
        drop(world);
        let graph = Network::build(&input, |id| id).unwrap();
        assert_eq!(
            (
                graph.nodes.len(),
                graph.edges.iter().map(Vec::len).sum::<usize>()
            ),
            counts
        );
    }
}
