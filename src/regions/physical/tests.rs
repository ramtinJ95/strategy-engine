use super::*;
use crate::{
    Command, Recipe, Session, World,
    regions::{Action, Change, Reply, Stream, bake_with_navigation},
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const RANGE: &str = include_str!("../../../scenes/range.jsonl");
const HIGHLANDS: &str = include_str!("../../../scenes/highlands.jsonl");
const RIVER: &str = include_str!("../../../scenes/river.jsonl");

struct Package(PathBuf, Recipe);

impl Package {
    fn new(source: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let Command::Generate { mut recipe } = serde_json::from_str(source).unwrap() else {
            unreachable!()
        };
        recipe.homes = 4;
        let path = std::env::temp_dir().join(format!(
            "physical-{}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        bake_with_navigation(recipe, &path).unwrap();
        Self(path, recipe)
    }

    fn resident(&self) -> Session {
        let mut s = Session::default();
        s.execute(Command::Generate { recipe: self.1 }).unwrap();
        s
    }

    fn stream(&self) -> Stream {
        Stream::open_with_navigation(&self.0).unwrap()
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).unwrap();
    }
}

fn probe(s: &mut Stream, query: serde_json::Value) -> Reading {
    let action = serde_json::from_value(json!({"op":"probe","query":query})).unwrap();
    let Reply::Probe { revision, reading } = s.execute(action).unwrap() else {
        unreachable!()
    };
    assert_eq!(revision, s.cache.revision);
    reading
}

fn sample(s: &mut Stream, world: &World, at: [f64; 2]) -> (f64, Water) {
    let Reading::Sample {
        elevation,
        level,
        part,
        water,
    } = probe(s, json!({"kind":"sample","at":at}))
    else {
        unreachable!()
    };
    let surface = world.surface_at(at.into(), None).unwrap();
    assert_eq!(elevation.to_bits(), surface.elevation.to_bits(), "{at:?}");
    assert_eq!((level, part), (surface.level, surface.part));
    // Compare every float, including signed zeros and optional levels.
    assert_eq!(
        serde_json::to_string(&water).unwrap(),
        serde_json::to_string(&world.water(at.into())).unwrap(),
        "{at:?}"
    );
    (elevation, water)
}

// Recover all contacts with the resident API, one obstacle at a time.
// Stable sort preserves terrain first, then the original BTreeMap order.
fn sweep(
    s: &mut Stream,
    world: &World,
    from: [f64; 3],
    to: [f64; 3],
    size: [f64; 3],
) -> Vec<Impact> {
    let Reading::Sweep { impacts } =
        probe(s, json!({"kind":"sweep","from":from,"to":to,"size":size}))
    else {
        unreachable!()
    };
    let cast = Cast::segment(from.into(), to.into(), size.into());
    assert_eq!(
        impacts.first().map(|i| &i.hit),
        world.sweep(from, to, size).unwrap().as_ref()
    );
    let mut alone = world.clone();
    alone.sites.clear();
    let mut expected = Vec::new();
    let half = f64::from(s.cache.side / 2);
    let cell = |v: f64| (((v + half) / 48.).floor() as i32).clamp(0, s.cache.side / 48 - 1);
    if let Some((t, hit)) = alone.sweep_cast(cast) {
        let (_, _, [z, x]) = alone.relief.as_ref().unwrap().grid.hit(cast).unwrap();
        expected.push((t, hit, [cell(x.into()), cell(z.into())]));
    }
    alone.relief = None;
    for (id, site) in &world.sites {
        alone.sites.insert(id.clone(), site.clone());
        if let Some((t, hit)) = alone.sweep_cast(cast) {
            expected.push((t, hit, site.center.to_array().map(cell)));
        }
        alone.sites.clear();
    }
    expected.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    assert_eq!(impacts.len(), expected.len());
    for (impact, (t, hit, key)) in impacts.iter().zip(expected) {
        assert_eq!(impact.time.to_bits(), t.to_bits());
        assert_eq!(
            serde_json::to_string(&impact.hit).unwrap(),
            serde_json::to_string(&hit).unwrap()
        );
        assert_eq!(impact.owner, key);
    }
    impacts
}

#[test]
fn cold_samples_and_vertical_casts_match_resident_bits() {
    for source in [RANGE, HIGHLANDS, RIVER] {
        let pkg = Package::new(source);
        let world = pkg.resident().world;
        let mut s = pkg.stream();
        let half = f64::from(pkg.1.side / 2);
        let seam = half - 48.;
        for at in [
            [25.013, 30.77],
            [seam, 17.625],
            [seam, seam],
            [-half, half],
            [half, -half],
        ] {
            sample(&mut s, &world, at);
            let [x, z] = at;
            sweep(&mut s, &world, [x, 32., z], [x, -8., z], [0.2; 3]);
        }
        let x = half + 0.001;
        for query in [
            Probe::Sample { at: [x, 0.] },
            Probe::Sweep {
                from: [0.; 3],
                to: [x, 0., 0.],
                size: [0.2; 3],
            },
        ] {
            assert_eq!(
                s.execute(Action::Probe { query }).unwrap_err(),
                "point outside baked terrain"
            );
        }
        if source == HIGHLANDS {
            // At +1 mm the local row origin (-1 instead of -48) adds one ULP.
            for z in [-0.001, 0., 0.001] {
                let (elevation, w) = sample(&mut s, &world, [22., z]);
                if z > 0. {
                    assert_eq!(elevation.to_bits(), 0x4028_c617_8f33_3333);
                    assert_eq!(w.bed_elevation.to_bits(), 0x4028_c617_8f33_3333);
                }
            }
        }
        if source == RANGE {
            for i in 1..100 {
                let (elevation, w) = sample(&mut s, &world, [96. + f64::from(i) / 100., 30.77]);
                if i == 1 {
                    assert_eq!(elevation, 0.09442711934447255);
                    assert_eq!(w.bed_elevation, 0.09442711934447255);
                }
            }
        }
        if source == RIVER {
            for [x, z] in [
                [82., -76.],
                [82., -74.],
                [95.75, -76.],
                [96., -76.],
                [144., -48.],
                [144.1, -48.1],
            ] {
                let (_, water) = sample(&mut s, &world, [x, z]);
                if x == 82. {
                    assert_eq!(water.depth > 0., z == -76.);
                }
                sweep(&mut s, &world, [x, 32., z], [x, -32., z], [0.05; 3]);
            }
        }
        assert_eq!(s.cache.worker.requests, 0);
        assert!(s.cache.focus.is_none());
    }
}

#[test]
fn initial_overlap_orders_relief_before_the_boulder() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    // The box spans the ground and rock1 at t=0. Pin both obstacles;
    // checking just the resident winner could hide the same bug twice.
    let hits = sweep(
        &mut s,
        &pkg.resident().world,
        [-60.5, 0., 6.],
        [-60.5, 1., 6.],
        [3., 40., 3.],
    );
    let order = hits
        .iter()
        .map(|i| (i.hit.site.as_str(), i.time))
        .collect::<Vec<_>>();
    assert_eq!(order, [("$terrain", 0.), ("rock1", 0.)]);
}

#[test]
fn excess_contacts_refuse_the_whole_sweep() {
    let pkg = Package::new(RANGE);
    // 24 cells along the sweep, each holding 180 coincident boulders.
    // 4,320 site hits alone exceed 4,096, without overfilling a page.
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<180)
         INSERT INTO sites
         SELECT printf('pile_%d_%d_%d',x,z,i), x,z,
                json_set((SELECT plan FROM sites WHERE id='rock1'),
                         '$.center',json_array(48*x-168,48*z-168))
         FROM terrain CROSS JOIN n WHERE z BETWEEN 3 AND 5;
         INSERT INTO nav_cover SELECT id,0,x,z,x,z FROM sites WHERE id GLOB 'pile_*';",
    )
    .unwrap();
    drop(db);
    let mut s = pkg.stream();
    let query = Probe::Sweep {
        from: [-168., 0., 24.],
        to: [168., 0., 24.],
        size: [100.; 3],
    };
    assert_eq!(
        s.execute(Action::Probe { query }).map(drop).unwrap_err(),
        "physical sweep exceeds contact budget"
    );
    sample(&mut s, &pkg.resident().world, [96.01, 30.77]);
}

#[test]
fn excess_owners_refuse_before_the_first_load() {
    let pkg = Package::new(
        r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":1536,"trees":0,"rocks":0}}"#,
    );
    // The cast lies in [0,0]. Give 512 other owners conservative covers
    // reaching that cell. The 513th distinct page must fail preflight.
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    db.execute_batch(
        "INSERT INTO sites SELECT printf('side_%d_%d',x,z),x,z,
             json_object('center',json_array(48*x-744,48*z-744),'size',json_array(2,2),'prop','boulder')
         FROM terrain WHERE 32*z+x BETWEEN 1 AND 512;
         INSERT INTO nav_cover SELECT id,0,0,0,x,z FROM sites WHERE id GLOB 'side_*';"
    ).unwrap();
    drop(db);
    let mut s = pkg.stream();
    let query = Probe::Sweep {
        from: [-744., 24., -744.],
        to: [-744., 0., -744.],
        size: [1.; 3],
    };
    assert_eq!(
        s.execute(Action::Probe { query }).unwrap_err(),
        "physical sweep exceeds region budget"
    );
    assert_eq!(s.cache.worker.stats.loads, 0);
    let Reading::Sample { elevation, .. } = probe(&mut s, json!({"kind":"sample","at":[0.,0.]}))
    else {
        unreachable!()
    };
    assert_eq!(elevation, 0.);
}

#[test]
fn two_seams_keep_resident_ties_not_page_order() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let world = pkg.resident().world;
    let hits = sweep(
        &mut s,
        &world,
        [0., 1.12, -6.],
        [0., 1.12, 110.],
        [16., 1.8, 2.],
    );
    let keys = hits
        .iter()
        .take(4)
        .map(|i| (i.hit.site.as_str(), i.owner))
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [
            ("plot1", [4, 3]),
            ("plot4", [3, 3]),
            ("plot2", [3, 4]),
            ("plot3", [4, 4])
        ]
    );
    assert_eq!(hits[0].time, 0.);
    assert_eq!(hits[1].time, 0.);
    assert_eq!(hits[2].time, hits[3].time);
    assert!(hits[2].time > 0.);
}

#[test]
fn overhanging_owner_and_blocked_prefix_follow_saves() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut resident = pkg.resident();
    let tree =
        |s: &mut Stream, w: &World| sweep(s, w, [-96.5, 32., -99.], [-96.5, 0., -99.], [0.05; 3]);
    let before = tree(&mut s, &resident.world);
    assert_eq!(
        (before[0].hit.site.as_str(), before[0].owner),
        ("tree108", [2, 1])
    );
    s.execute(Action::Save {
        changes: vec![Change::Prop {
            id: "tree108".into(),
            removed: true,
        }],
    })
    .unwrap();
    resident
        .execute(Command::Remove {
            id: "tree108".into(),
        })
        .unwrap();
    assert_eq!(tree(&mut s, &resident.world).len() + 1, before.len());
    let pass =
        |s: &mut Stream, w: &World| sweep(s, w, [1., 1.12, -6.], [4., 1.12, -6.], [0.3, 1.8, 0.3]);
    assert!(pass(&mut s, &resident.world).is_empty());
    let id = String::from("plot1");
    s.execute(Action::Save {
        changes: vec![Change::Door {
            id: id.clone(),
            angle: 0.,
        }],
    })
    .unwrap();
    let mut site = resident.world.sites[&id].plan.clone();
    site.door_angle = Some(0.);
    resident.execute(Command::Site { id, site }).unwrap();
    let blocked = pass(&mut s, &resident.world);
    assert_eq!(blocked[0].hit.part, crate::Part::Door);
    assert!((0.4..0.5).contains(&blocked[0].time));
    assert_eq!(s.cache.revision, 2);
}

#[test]
fn revisits_pin_cache_and_work() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let world = pkg.resident().world;
    let a = [96.01, 30.77];
    let b = [-180., -170.];
    let c = [15., 15.];
    for (at, loads) in [(a, 1), (b, 2), (a, 2), (c, 3), (a, 4)] {
        sample(&mut s, &world, at);
        assert_eq!(s.cache.worker.stats.loads, loads);
    }
    sweep(
        &mut s,
        &world,
        [0., 1.12, -6.],
        [0., 1.12, 110.],
        [16., 1.8, 2.],
    );
    let stats = s.cache.worker.stats;
    assert_eq!(stats.peak_pages, 2);
    assert_eq!(
        (stats.loads, stats.peak_bytes, stats.peak_work),
        // #86: 4 + 6 cached models at peak; 63414 + 16 × 10 = 63574 bytes.
        // #88: level and support add 32 bytes per site; 63574 + 32 × 10 = 63894.
        (12, 63_894, 527_216)
    );
}

#[test]
fn simulation_never_changes_the_presentation_lane() {
    let pkg = Package::new(RANGE);
    let run = |interleave: bool| {
        let mut s = pkg.stream();
        let mut trace = Vec::new();
        let mut step = |action| {
            let reply = s.execute(action).unwrap();
            if interleave {
                probe(&mut s, json!({"kind":"sample","at":[96.01,30.77]}));
                probe(
                    &mut s,
                    json!({"kind":"sweep","from":[0.,1.12,-6.],"to":[0.,1.12,110.],"size":[16.,1.8,2.]}),
                );
            }
            trace.push((
                serde_json::to_vec(&reply).unwrap(),
                s.cache.worker.pending,
                s.cache.worker.requests,
                serde_json::to_vec(&s.cache.window.upload).unwrap(),
            ));
        };
        step(Action::Inspect {});
        for at in [[0., 0.], [180., 180.], [-180., -180.], [0., 0.]] {
            step(Action::Focus { at, pins: vec![] });
            step(Action::Inspect {});
            step(Action::Settle {});
            step(Action::Inspect {});
        }
        assert!(s.cache.evicted > 0);
        trace
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn saves_invalidate_unpublished_reads_and_partial_casts() {
    let pkg = Package::new(RANGE);
    let close = || {
        vec![Change::Door {
            id: "plot1".into(),
            angle: 0.,
        }]
    };
    let sample = || Probe::Sample { at: [4., -6.] };
    let mut s = pkg.stream();
    s.cache.worker.submit(0, sample()).unwrap();
    assert_eq!(
        s.cache.worker.submit(0, sample()).unwrap_err(),
        "physical read already pending"
    );
    s.execute(Action::Focus {
        at: [0., 0.],
        pins: vec![],
    })
    .unwrap();
    s.execute(Action::Save { changes: close() }).unwrap();
    assert_eq!(
        s.cache.worker.finish(s.cache.revision).unwrap_err(),
        "stale physical read"
    );
    s.execute(Action::Settle {}).unwrap();
    drop(s);
    let (mut store, header) = Store::open(&pkg.0).unwrap();
    let mut sim = Simulation::new(384, header.revision);
    sim.start(
        &store,
        1,
        Probe::Sweep {
            from: [0., 1., -70.],
            to: [0., 1., 90.],
            size: [1.; 3],
        },
    )
    .unwrap();
    assert!(sim.step(&store).unwrap().is_none());
    sim.revision = store.save(close()).unwrap().0;
    assert_eq!(
        sim.step(&store).unwrap_err().to_string(),
        "stale physical read"
    );
    assert!(!sim.busy());
}

#[test]
fn disabled_and_oversize_reads_are_visible_errors() {
    let pkg = Package::new(RANGE);
    let query = || Action::Probe {
        query: Probe::Sample { at: [-96., -99.] },
    };
    assert_eq!(
        Stream::open(&pkg.0, false)
            .unwrap()
            .execute(query())
            .unwrap_err(),
        "probe requires --regions --navigation"
    );
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    db.execute(
        "UPDATE sites SET plan=plan||? WHERE id='tree108'",
        [" ".repeat(4096)],
    )
    .unwrap();
    drop(db);
    let mut s = pkg.stream();
    assert_eq!(
        s.execute(query()).unwrap_err(),
        "physical region exceeds site budget"
    );
    assert_eq!(s.cache.worker.stats.loads, 0);
    sample(&mut s, &pkg.resident().world, [96.01, 30.77]);
}

#[test]
fn assembled_overflow_is_not_cached_or_published() {
    let pkg = Package::new(RANGE);
    // Keep every individual row within budget but concentrate the most
    // expensive assemblies on one page. No fallback to a partial page.
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    db.execute_batch(
        "UPDATE sites SET plan=(SELECT plan FROM sites WHERE id='plot1'),x=4,z=3
        WHERE id NOT LIKE 'plot%';
        UPDATE nav_cover SET x0=4,x1=4,z0=3,z1=3 WHERE id NOT LIKE 'plot%'",
    )
    .unwrap();
    drop(db);
    let mut s = pkg.stream();
    let query = Probe::Sweep {
        from: [0., 1.12, -6.],
        to: [4., 1.12, -6.],
        size: [0.3; 3],
    };
    assert_eq!(
        s.execute(Action::Probe { query }).unwrap_err(),
        "physical region exceeds 1 MiB"
    );
    // Only the west page completed.
    assert_eq!(s.cache.worker.stats.loads, 1);
    assert_eq!(s.cache.worker.requests, 0);
}

#[test]
fn streamed_sweep_accepts_4096_contacts_but_not_4097() {
    let pkg = Package::new(
        r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":384,"trees":0,"rocks":0}}"#,
    );
    // Two rows of eight cells, 256 boulders per cell. Keep the box
    // above flat ground so no relief contacts count before deduplication.
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    db.execute_batch(
        "UPDATE terrain SET samples=zeroblob(length(samples));
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<256)
         INSERT INTO sites
         SELECT printf('pile_%d_%d_%d',x,z,i),x,z,
                json_object('center',json_array(48*x-168,48*z-168),'size',json_array(2,2),'prop','boulder')
         FROM terrain CROSS JOIN n WHERE z IN (0,1);
         INSERT INTO nav_cover SELECT id,0,x,z,x,z FROM sites WHERE id GLOB 'pile_*';",
    ).unwrap();
    let sweep = || Action::Probe {
        query: Probe::Sweep {
            from: [-168., 0.6, -144.],
            to: [168., 0.6, -144.],
            size: [1., 1., 60.],
        },
    };
    let Reply::Probe {
        reading: Reading::Sweep { impacts },
        ..
    } = pkg.stream().execute(sweep()).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(impacts.len(), 4096);
    let ids: std::collections::BTreeSet<_> = impacts.iter().map(|i| i.hit.site.as_str()).collect();
    assert_eq!(ids.len(), 4096);
    assert!(ids.iter().all(|id| id.starts_with("pile_")));

    db.execute_batch(
        "INSERT INTO sites SELECT 'extra',x,z,plan FROM sites WHERE id='pile_7_1_1';
         INSERT INTO nav_cover VALUES('extra',0,7,1,7,1);",
    )
    .unwrap();
    assert_eq!(
        pkg.stream().execute(sweep()).unwrap_err(),
        "physical sweep exceeds contact budget"
    );
}
