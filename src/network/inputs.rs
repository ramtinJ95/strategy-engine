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
    Network::from_pairs(pairs)
}

fn scene(commands: &str) -> World {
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
    let mut reference = world.snapshot();
    let mut actual = world.snapshot();
    reference.avoid_road = avoid;
    actual.avoid_road = avoid;
    let old = original(&reference).unwrap();
    let input = Inputs::from(&actual);
    let detached = Network::build(&input, |id| id).unwrap();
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
    let mut session = Session {
        world: world.clone(),
        ..Session::default()
    };
    let ids: Vec<_> = reference.paths.keys().copied().chain(["missing"]).collect();
    for &from in &ids {
        for &to in &ids {
            let expected = reference.between(from, to);
            let got = if avoid.is_some() {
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
fn span_endpoints_and_landing_routes_match() {
    compare(&scene(include_str!("../../scenes/grade.jsonl")), None);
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
