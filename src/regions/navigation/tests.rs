use super::*;
use crate::{
    Command,
    network::Routing,
    regions::{Action, Stream, bake_with_navigation},
};

impl Navigation {
    pub(crate) fn bind_pass_end(&mut self, id: &str, at: DVec2) {
        self.paths.insert(
            id.into(),
            Entrance {
                #[cfg(feature = "viewer")]
                role: crate::Role::of(crate::kit::shape("house")),
                side: Side::West,
                disconnected: false,
                approach: None,
                road: Some(Road::Plain(vec![at])),
                line: (at, at),
                center: at,
                owner: [0; 2], // Synthetic network endpoints never compile physical reads.
            },
        );
    }
}

#[test]
fn reopened_graph_matches_resident_endpoint_pairs() {
    for source in [
        include_str!("../../../scenes/range.jsonl"),
        include_str!("../../../scenes/highlands.jsonl"),
    ] {
        let Command::Generate { mut recipe } = serde_json::from_str(source).unwrap() else {
            unreachable!()
        };
        recipe.homes = 4;
        let path = std::env::temp_dir().join(format!(
            "navigation-{}-{}.sqlite",
            std::process::id(),
            recipe.side
        ));
        bake_with_navigation(recipe, &path).unwrap();
        let mut stream = Stream::open_with_navigation(&path).unwrap();
        let counters = |s: &Stream| {
            (
                s.cache.worker.requests,
                s.cache.worker.pending,
                serde_json::to_vec(&s.cache.window.upload).unwrap(),
            )
        };
        for at in [None, Some([0., 0.]), Some([180., 180.]), Some([0., 0.])] {
            if let Some(at) = at {
                if recipe.side == 96 {
                    break;
                }
                stream.execute(Action::Focus { at, pins: vec![] }).unwrap();
                stream.execute(Action::Settle {}).unwrap();
            }
            let before = counters(&stream);
            stream
                .execute(Action::Route {
                    from: "plot1".into(),
                    to: "plot2".into(),
                })
                .unwrap();
            assert_eq!(before, counters(&stream));
        }
        assert_eq!(
            stream.cache.worker.requests,
            if recipe.side == 96 { 0 } else { 9 + 4 + 8 } // one home chunk retained
        );
        let nav = stream
            .cache
            .worker
            .navigation
            .take()
            .expect("compiled navigation");
        drop(stream);
        std::fs::remove_file(path).unwrap();
        let nav = std::sync::Arc::into_inner(nav).expect("only the test owns the graph");
        crate::network::inputs::compare_with(&recipe.build().unwrap(), None, Some(nav));
    }
}

#[test]
fn two_pinned_roads_keep_ids_order_and_f64_bits() {
    // Highlands currently has only one road, with exactly representable coordinates.
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE source(recipe); INSERT INTO source VALUES('fixture');
        CREATE TABLE sites(id TEXT PRIMARY KEY, x, z, plan);",
    )
    .unwrap();
    let mut world = crate::World::default();
    for (id, x) in [("west", -1.1), ("pass", 1.1)] {
        world
            .place_road(
                id.into(),
                None,
                vec![DVec2::new(x, -3.), DVec2::new(x, 3.)],
                None,
            )
            .unwrap();
    }
    // Not plot1/plot2: a generator-aware ordinal must not reproduce the keys.
    for (id, x, door, owner) in [("farm", 8., Side::West, 1), ("mill", -8., Side::East, 0)] {
        let site = Site::new([x, 0.], [2., 2.], Some(door));
        db.execute(
            "INSERT INTO sites VALUES(?,?,1,?)",
            params![id, owner, serde_json::to_string(&site).unwrap()],
        )
        .unwrap();
        world.place(id.into(), site).unwrap();
    }
    let map = world.snapshot();
    write(&db, &map).unwrap();
    for (id, site) in &world.sites {
        cover(&db, 96, id, site).unwrap();
    }
    let header = super::super::storage::Header {
        bench: None,
        recipe: crate::Recipe {
            homes: 2,
            side: 96,
            ..Default::default()
        },
        roads: map.roads().cloned().collect(),
        road_ids: vec!["pass".into(), "west".into()],
        paths: map.paths.values().flatten().map(|r| r.to_vec()).collect(),
        bounds: [0., 0.],
        plot: 5.,
        revision: 0,
        scene: Vec::new(),
        land: None,
        digest: None,
        races: Default::default(),
    };
    let nav = read(&db, &header).unwrap().unwrap();
    assert_eq!(nav.paths().next().unwrap().0, "farm");
    assert_eq!(
        nav.roads()
            .map(|(id, r)| (id, r[0].x.to_bits()))
            .collect::<Vec<_>>(),
        [("pass", 1.1f64.to_bits()), ("west", (-1.1f64).to_bits())]
    );
    // Both doors reach a road, but the parallel roads are 2.2 m apart.
    // Reopening must not join the end of one line to the start of the next.
    let reason = "no road connection from farm to mill";
    assert_eq!(map.route("farm", "mill").unwrap_err(), reason);
    assert_eq!(nav.route("farm", "mill").unwrap_err(), reason);
}

#[test]
fn writer_refuses_each_unsupported_link_before_creating_tables() {
    let db = Connection::open_in_memory().unwrap();
    let world = crate::World::default();
    let mut map = world.snapshot();
    let reject = |map: &Snapshot| {
        assert_eq!(
            write(&db, map).unwrap_err().to_string(),
            "baked navigation requires pinned ground roads"
        );
        assert!(!db.table_exists(None, "navigation").unwrap());
    };
    let link = [DVec2::ZERO, DVec2::X];
    map.generated_roads.push(Road::Plain(link.to_vec()));
    reject(&map);
    map.generated_roads.clear();
    map.stair_link = Some(link);
    reject(&map);
    map.stair_link = None;
    map.crossings.insert(
        "ridge",
        crate::Crossing {
            ground: link,
            upper: link,
            stairs: None,
            west: None,
            east: None,
            north: None,
            south: None,
        },
    );
    reject(&map);
}

#[test]
fn global_budget_charges_lines_and_owner_cover_together() {
    let full = budget(16, 4, 16 * 32, MAX_SITES).unwrap();
    assert!(full < budget(1, 4, 18, 0).unwrap());
    assert!(budget(17, 4, 40, 0).is_err());
    assert!(budget(1, 4, 5 * 32 + 1, 0).is_err());
}
