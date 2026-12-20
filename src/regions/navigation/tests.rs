use super::*;
use crate::{
    Command,
    regions::{Action, Stream, bake_with_navigation},
};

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
            .place_road(id.into(), None, vec![DVec2::new(x, -3.), DVec2::new(x, 3.)])
            .unwrap();
    }
    // Not plot1: even a generator-aware ordinal must not reproduce this key.
    let farm = Site::new([8., 0.], [2., 2.], Some(Side::West));
    db.execute(
        "INSERT INTO sites VALUES('farm',1,1,?)",
        [serde_json::to_string(&farm).unwrap()],
    )
    .unwrap();
    world.place("farm".into(), farm).unwrap();
    write(&db, &world.snapshot()).unwrap();
    cover(&db, 96, "farm", &world.sites["farm"]).unwrap();
    let nav = read(&db, 96, 1).unwrap().unwrap();
    assert_eq!(nav.paths().next().unwrap().0, "farm");
    assert_eq!(
        nav.roads()
            .map(|(id, r)| (id, r[0].x.to_bits()))
            .collect::<Vec<_>>(),
        [("pass", 1.1f64.to_bits()), ("west", (-1.1f64).to_bits())]
    );
}

#[test]
fn global_budget_charges_dense_graph_and_owner_cover_together() {
    budget(1, 4, 18, 19460).unwrap();
    budget(1, 4, 32, 0).unwrap();
    assert_eq!(
        budget(1, 4, 32, 19460).unwrap_err().to_string(),
        "navigation counts exceed 4 MiB budget"
    );
}
