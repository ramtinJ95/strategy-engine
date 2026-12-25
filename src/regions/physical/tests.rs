mod traffic;
mod walk;

use super::*;
use crate::{
    Command, Recipe, Session, World,
    regions::{Action, Change, Reply, Stream, sight::Viewer},
    sight::Look,
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const RANGE: &str = include_str!("../../../scenes/range.jsonl");
const HIGHLANDS: &str = include_str!("../../../scenes/highlands.jsonl");
const RIVER: &str = include_str!("../../../tests/fixtures/river-pass.jsonl");

struct Package(PathBuf, Recipe, Vec<Command>);

impl Package {
    // A scene: one generate line, then any road lines to bake with it.
    fn new(source: &str) -> Self {
        Self::with(source, |recipe| recipe.homes = 4)
    }

    fn with(source: &str, edit: impl FnOnce(&mut Recipe)) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let (mut recipe, roads) = crate::regions::bake::scene_source(source).unwrap();
        edit(&mut recipe);
        let path = std::env::temp_dir().join(format!(
            "physical-{}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        crate::regions::storage::bake(recipe, &roads, &path, true).unwrap();
        Self(path, recipe, roads)
    }

    fn resident(&self) -> Session {
        let mut s = Session::default();
        s.execute(Command::Generate { recipe: self.1 }).unwrap();
        for road in &self.2 {
            s.execute(road.clone()).unwrap();
        }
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

#[test]
fn moved_roof_is_found_from_across_the_seam_but_not_at_its_old_address() {
    let package = Package::new(
        r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":96,"trees":0,"rocks":0}}"#,
    );
    let mut stream = package.stream();
    let mut world = package.resident().world;
    let mut house = world.sites["plot4"].plan.clone();
    let old = house.center;
    world.remove("plot2").unwrap();
    stream
        .execute(Action::VacateSite { id: "plot2".into() })
        .unwrap();
    house.center.y = 0.5;
    stream
        .execute(Action::MoveSite {
            id: "plot4".into(),
            center: house.center.to_array(),
            door: None,
            turn: None,
        })
        .unwrap();
    world.place("plot4".into(), house).unwrap();
    let mut down = |z| {
        sweep(
            &mut stream,
            &world,
            [old.x, 15., z],
            [old.x, 1., z],
            [0.3; 3],
        )
    };
    // The full probe is on the other side from the centre.
    let hits = down(-1.2);
    assert_eq!(hits[0].hit.site, "plot4");
    assert_eq!(hits[0].owner, owner(96, DVec2::new(old.x, 0.5)));
    assert!(down(old.y).is_empty());
}

#[test]
fn a_streamed_road_is_refused_on_ground_a_baked_bed_moved() {
    // The lane clears the relief bands, but the bed beside it raises its
    // ground. Streamed admission judges the package's dug ground.
    let scene = [
        json!({"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":96,"homes":1,"trees":0,"rocks":0}}),
        json!({"op":"road","id":"deep","level":"native","points":[[11,8],[11,14]],"earthwork":{"cut_slope":2}}),
    ]
    .map(|line| line.to_string())
    .join("\n");
    let pkg = Package::with(&scene, |_| {});
    let lane = || Action::Road {
        id: "lane".into(),
        level: None,
        width: None,
        points: vec![[9., 8.], [9., 14.]],
        deck: None,
    };
    let Err(error) = pkg.stream().execute(lane()) else {
        panic!("lane accepted")
    };
    assert!(
        error.contains("the bed of road deep would move the ground under road lane"),
        "{error}"
    );
}

#[test]
fn streamed_door_approach_goes_round_the_abutment() {
    let pkg = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let (mut store, header) = Store::open(&pkg.0).unwrap();
    let mut sim = Simulation::new(&header).unwrap();
    let mut nav = store.navigation(&header).unwrap().unwrap();
    let field = Arc::make_mut(sim.ground.as_mut().unwrap().as_mut().unwrap());
    // Allow a building right beside the abutment: test the deck obstacle
    // itself rather than the edge of the grading on this seed.
    field.bench.as_mut().unwrap().landing.as_mut().unwrap()[1][1] = -60;
    let deck = &field.decks[0];
    nav.bench = field.bench;
    nav.laid = sim.laid.clone();
    let at = deck.b + DVec2::Y * 0.5;
    let edit = crate::regions::SiteEdit::MoveSite {
        id: "plot3".into(),
        center: (at + DVec2::X * 5.).to_array(),
        door: Some(crate::Side::West),
        turn: None,
    };
    let Update::Preview(p) = prepare(
        Action::PreviewSite {
            edit,
            ordered: false,
        },
        None,
        &mut sim,
        &mut store,
        &Arc::new(nav),
        &header,
        0,
    )
    .unwrap() else {
        unreachable!()
    };
    // Inspect the proposed path itself. A separate loaded-body check
    // can still veto the move on this sloping ground.
    let deck = &sim.laid.decks()[0];
    assert!(deck.station(at).is_some());
    assert!(
        p.path.last().is_some_and(|end| end.y < deck.b.y),
        "{:?}",
        p.path
    );
}

#[test]
fn canopy_feet_on_a_slope_reach_the_ground_beside_the_stairs() {
    let package = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut stream = package.stream();
    stream
        .execute(Action::PlaceSite {
            id: "site1".into(),
            role: crate::Role::of(crate::kit::shape("store")),
            center: [112., -48.],
            door: Some(crate::Side::East),
            turn: None,
        })
        .unwrap();
    // Above the grass but below the shoes: until the foundation followed
    // the assembled kit, a probe could pass under both posts here.
    for z in [-49.9, -46.1] {
        let Reading::Sweep { impacts } = probe(
            &mut stream,
            json!({
                "kind":"sweep", "from":[115.58,0.44,z], "to":[115.58,0.55,z], "size":[0.1,0.1,0.1]
            }),
        ) else {
            unreachable!()
        };
        assert!(
            impacts
                .iter()
                .any(|i| i.hit.site == "site1" && i.hit.part == crate::Part::Floor)
        );
    }
}

#[test]
fn riverside_buildings_fit_beyond_the_bench_but_roads_still_need_a_grade() {
    let mut scene: serde_json::Value = serde_json::from_str(RIVER).unwrap();
    scene["recipe"]["siting"] = json!("riverside");
    let pkg = Package::new(&scene.to_string());
    let mut resident = pkg.resident();
    let mut stream = pkg.stream();
    let pass = &resident.world.roads["pass"];
    let center = (pass[0] + pass[1]) * 0.5;
    let along = (pass[1] - pass[0]).normalize();
    let across = along.perp();
    let bakery = resident.world.sites["plot3"].plan.clone();
    for (shift, accepted) in [(-across * 6., false), (-along, true)] {
        let mut site = bakery.clone();
        site.center += shift;
        let edit = Action::MoveSite {
            door: None,
            turn: None,
            id: "plot3".into(),
            center: site.center.to_array(),
        };
        assert_eq!(resident.world.place("plot3".into(), site).is_ok(), accepted);
        // Both positions have sound ground, but only one is graded.
        stream.execute(edit).unwrap();
    }
    stream
        .execute(Action::VacateSite { id: "plot3".into() })
        .unwrap();
    let place = |at: DVec2| Action::PlaceSite {
        door: None,
        turn: None,
        id: "new_bakery".into(),
        role: crate::Role::of(crate::kit::shape("bakery")),
        center: at.to_array(),
    };
    stream.execute(place(bakery.center - across * 6.)).unwrap();
    stream
        .execute(Action::MoveSite {
            id: "new_bakery".into(),
            center: (bakery.center - across * 0.4).to_array(),
            door: None,
            turn: None,
        })
        .unwrap();
    // At this offset a 6 m shell would put the foundation margin off the bench.
    let refit = |side| {
        Action::RefitSite(crate::regions::RefitSite {
            id: "new_bakery".into(),
            size: Some([side; 2]),
            door: None,
            turn: None,
            role: None,
        })
    };
    stream.execute(refit(6.)).unwrap();
    stream.execute(refit(4.)).unwrap();
    // The streamed ground stays as baked: a wheel given no race says so.
    let wheel = Action::RefitSite(crate::regions::RefitSite {
        id: "new_bakery".into(),
        size: None,
        door: None,
        turn: None,
        role: Some(crate::Role::of(crate::kit::shape("watermill"))),
    });
    let Ok(Reply::SiteRefitted(fit)) = stream.execute(wheel) else {
        panic!("refit refused")
    };
    assert!(fit.dry.is_some_and(|why| why.contains("no race is dug")));
    // A baked mill keeps its race in place, as the resident world keeps it:
    // the race beside its walls is not water under its footprint.
    let mill = &resident.world.sites["plot2"].plan;
    let stay = Action::MoveSite {
        door: None,
        turn: None,
        id: "plot2".into(),
        center: mill.center.to_array(),
    };
    let Ok(Reply::SiteMoved { dry: None, .. }) = stream.execute(stay) else {
        panic!("the baked mill was refused or lost its race in place")
    };
    let door = Action::RefitSite(crate::regions::RefitSite {
        id: "plot2".into(),
        size: None,
        door: mill.door,
        turn: None,
        role: None,
    });
    let Ok(Reply::SiteRefitted(fit)) = stream.execute(door) else {
        panic!("the baked mill was refused a refit in place")
    };
    assert_eq!(fit.dry, None);
    // Where the wheel stands decides, not the building's centre: along
    // the race it still turns; off it, the reply says the wheel stands still.
    for (shift, still) in [([-0.5, 0.], false), ([0., 1.], true), ([0., 0.], false)] {
        let center = (mill.center + DVec2::from(shift)).to_array();
        let edit = Action::MoveSite {
            door: None,
            turn: None,
            id: "plot2".into(),
            center,
        };
        let Ok(Reply::SiteMoved { dry, .. }) = stream.execute(edit) else {
            panic!("move by {shift:?} refused")
        };
        assert_eq!(dry.is_some(), still, "{shift:?}");
    }
    for (length, accepted) in [(12., false), (6., true)] {
        let road = json!({"op":"road","id":"spur","points":[center, center + across * length]});
        assert_eq!(
            resident
                .execute(serde_json::from_value(road.clone()).unwrap())
                .is_ok(),
            accepted
        );
        assert_eq!(
            stream
                .execute(serde_json::from_value(road).unwrap())
                .is_ok(),
            accepted
        );
    }
}

fn order(route: serde_json::Value) -> serde_json::Value {
    json!({"op":"forecast","route":route,"speed":3.,"width":0.3,"height":3.})
}

fn predict(
    s: &mut Stream,
    resident: &mut Session,
    input: serde_json::Value,
) -> std::result::Result<Box<crate::Motion>, String> {
    let want = resident.execute(serde_json::from_value(input.clone()).unwrap());
    let got = s.execute(serde_json::from_value(input).unwrap());
    assert_eq!(
        got.as_ref().map(|m| serde_json::to_string(m).unwrap()),
        want.as_ref().map(|m| serde_json::to_string(m).unwrap())
    );
    let Reply::Forecast(actual) = got? else {
        unreachable!()
    };
    let crate::Reply::Forecast(expected) = want? else {
        unreachable!()
    };
    assert_eq!(actual, expected); // Include skipped levels, stop and cursor.
    Ok(actual)
}

/// What two pages of the range may hold with their models.
const PAGE_BYTES: usize = 72_000;

#[test]
fn forecast_crosses_seams_and_revisits_cold_pages() {
    let pkg = Package::new(RANGE);
    let mut r = pkg.resident();
    let mut s = pkg.stream();
    let trip = order(json!({"points":[[1,-150],[1,150],[1,-150]]}));
    let m = predict(&mut s, &mut r, trip).unwrap();
    assert_eq!(m.distance, 600.);
    let stats = s.cache.worker.stats;
    assert_eq!((stats.peak_pages, stats.loads), (2, 32));
    assert!(stats.peak_bytes <= PAGE_BYTES);
    let cost = stats.forecast;
    // A page is visited once more where the way passes its yard.
    assert!(cost.visits <= 621, "{}", cost.visits);
    assert_eq!((cost.contacts, cost.work), (0, 3_145_776));
    for route in [
        json!({"points":[[0,0],[1,48]]}),
        json!({"on":{"points":[[1,48],[0,0]],"level":"ground"}}),
        json!({"via":[{"at":[96.01,30.77],"level":"ground"},{"at":[96,31]}]}),
        json!({"points":[[22,0.001],[22,-0.001]]}),
        json!({"doorway":"plot1"}),
        json!({"path":"plot1"}),
    ] {
        predict(&mut s, &mut r, order(route)).unwrap();
    }
    assert_eq!(s.cache.worker.requests, 0);
    assert!(s.cache.focus.is_none());
}

#[test]
fn forecast_ties_at_seam_and_corner_use_site_order() {
    let pkg = Package::new(RANGE);
    let mut r = pkg.resident();
    // Two matching south walls. West page (rock2) visits first.
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    for (id, x) in [("rock1", 2.75), ("rock2", -2.75)] {
        let mut plan = r.world.sites["plot1"].plan.clone();
        plan.center = DVec2::new(x, 51.);
        let [i, j] = owner(384, plan.center);
        db.execute(
            "UPDATE sites SET x=?,z=?,plan=? WHERE id=?",
            rusqlite::params![i, j, serde_json::to_string(&plan).unwrap(), id],
        )
        .unwrap();
        db.execute("UPDATE nav_cover SET x0=3,x1=4,z0=4,z1=5 WHERE id=?", [id])
            .unwrap();
        r.world.sites.insert(id.into(), r.world.assemble(id, plan));
    }
    drop(db);
    let mut s = pkg.stream();
    // Twice the clearance to the assembled corner post and wall respectively.
    for (x, width, hits) in [(0., 0.870000002768372, 2), (1., 0.80000364580426, 1)] {
        let mut cmd = order(json!({"points":[[x,46],[x,50]]}));
        cmd["width"] = json!(width);
        let m = predict(&mut s, &mut r, cmd.clone()).unwrap();
        assert_eq!(m.position.z, 48.);
        assert_eq!(m.distance, 2.);
        assert_eq!(s.cache.worker.stats.forecast.contacts, hits);
        let crate::MotionStatus::Blocked { hit } = &m.status else {
            panic!()
        };
        assert_eq!(hit.site, "rock1");
        assert_eq!(s.cache.worker.stats.forecast.owner, Some([4, 5]));
        walk::check_steps(&mut s, &mut r, cmd, &m);
    }
}

#[test]
fn forecast_finds_cold_overhang_and_observes_save_revision() {
    let pkg = Package::new(RANGE);
    let mut r = pkg.resident();
    let mut s = pkg.stream();
    // Entire footprint west of -96. The foliage belongs to the east.
    let cmd = order(json!({"points":[[-96.5,-102],[-96.5,-99]]}));
    let before = predict(&mut s, &mut r, cmd.clone()).unwrap();
    let crate::MotionStatus::Blocked { hit } = &before.status else {
        panic!()
    };
    assert_eq!(hit.site, "tree108");
    assert_eq!(s.cache.worker.stats.forecast.owner, Some([2, 1]));
    s.execute(Action::Save {
        changes: vec![Change::Prop {
            id: hit.site.clone(),
            removed: true,
        }],
    })
    .unwrap();
    r.execute(Command::Remove {
        id: hit.site.clone(),
    })
    .unwrap();
    let Action::Forecast(old) = serde_json::from_value(cmd.clone()).unwrap() else {
        unreachable!()
    };
    assert_eq!(
        s.cache.worker.prepare(0, Request::Solo(old)).unwrap_err(),
        "stale physical read"
    );
    let after = predict(&mut s, &mut r, cmd).unwrap();
    assert!(matches!(after.status, crate::MotionStatus::Arrived));
    assert_eq!(s.cache.worker.stats.forecast.owner, None);
}

#[test]
fn stale_forecast_and_traffic_fail_before_validation_or_page_reads() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let old = s.cache.revision;
    s.execute(Action::Save {
        changes: vec![Change::Prop {
            id: "tree108".into(),
            removed: true,
        }],
    })
    .unwrap();
    let current = s.cache.revision;
    assert_eq!(current, old + 1);

    let forecast = |speed| {
        Request::Solo(Forecast {
            route: crate::Route::Path("plot1".into()),
            speed,
            width: 0.3,
            height: 3.,
        })
    };
    let traffic = |trips| {
        Request::Traffic(
            serde_json::from_value(json!([{
                "from":"plot1","to":"plot2","count":1,"interval_ticks":24,"trips":trips
            }]))
            .unwrap(),
        )
    };

    // Only the worker API can resubmit the old revision. A valid request
    // would get the same refusal from the first page, but pay for a visit.
    let worker = &mut s.cache.worker;
    for request in [forecast(3.), traffic(1), forecast(0.), traffic(0)] {
        assert_eq!(
            worker.prepare(old, request).unwrap_err(),
            "stale physical read"
        );
        assert_eq!((worker.stats.forecast.visits, worker.stats.reads), (0, 0));
    }
    // At the current revision the bad requests fail without touching a page.
    for (request, reason) in [
        (forecast(0.), "speed must be 0.1..120 m/s"),
        (traffic(0), "trips must be 1..256"),
    ] {
        assert_eq!(worker.prepare(current, request).unwrap_err(), reason);
        assert_eq!(worker.stats.reads, 0);
    }
    for request in [forecast(3.), traffic(1)] {
        worker.prepare(current, request).unwrap();
        assert!(worker.stats.forecast.visits > 0);
    }
}

#[test]
fn streamed_op_must_be_a_string_before_execution() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    for line in [
        r#"{"op":6,"changes":[{"kind":"door","id":"plot1","angle":25}]}"#,
        r#"{"op":0,"at":[0,0]}"#,
        r#"{"op":1}"#,
        r#"{"op":8,"route":{"points":[[0,-5],[0,5]]},"speed":2,"width":0.6,"height":1.8}"#,
        r#"{"op":123}"#,
        r#"{"op":true}"#,
        r#"{"op":null}"#,
    ] {
        let reply = serde_json::from_str::<Action>(line).map(|a| s.execute(a).map(drop));
        assert_eq!(s.cache.revision, 0, "{line}");
        assert!(s.cache.focus.is_none());
        let w = &s.cache.worker;
        assert_eq!(
            (w.requests, w.stats.loads, w.stats.forecast.visits),
            (0, 0, 0)
        );
        let error = reply.unwrap_err().to_string();
        assert!(
            error.contains("expected variant identifier at line 1 column"),
            "{line}: {error}"
        );
    }
}

#[test]
fn forecast_decode_stops_before_the_tail_even_when_route_precedes_op() {
    // Invalid JSON after point 4097 must not be read. A tagged-enum
    // Content buffer or an unbounded Vec would try to parse the tail.
    for (field, point) in [("points", "[1,2]"), ("via", r#"{"at":[1,2]}"#)] {
        let line = format!(
            r#"{{"route":{{"{field}":[{}not_json"#,
            format!("{point},").repeat(4097)
        );
        let error = serde_json::from_str::<Action>(&line).unwrap_err();
        assert_eq!(
            Action::forecast_limit(&error),
            Some("travel requires 2..4096 points within +/-10000 m"),
            "{error}"
        );
    }
    let long = "x".repeat(65);
    for route in [
        json!({"doorway":long}),
        json!({"path":long}),
        json!({"between":{"from":"plot1","to":long}}),
        json!({"between":{"from":long,"to":"plot1"}}),
        json!({"on":{"level":long,"points":[[1,1],[1,2]]}}),
        json!({"via":[{"at":[1,1],"level":long},{"at":[1,2]}]}),
    ] {
        let err = serde_json::from_value::<Action>(order(route)).unwrap_err();
        assert_eq!(err.to_string(), "forecast id exceeds 64 bytes");
    }
    let id = "x".repeat(64);
    serde_json::from_value::<Action>(order(json!({"path":id}))).unwrap();
}

#[test]
fn forecast_decode_keeps_4096_points_and_rejects_the_next_one() {
    let pkg = Package::new(RANGE);
    let mut r = pkg.resident();
    let mut s = pkg.stream();
    let points: Vec<_> = (0..4096).map(|i| [1., 1. + f64::from(i % 2)]).collect();
    let full = order(json!({"points":points}));
    let motion = predict(&mut s, &mut r, full).unwrap();
    assert_eq!(motion.points.len(), 4096);
    for route in [
        json!({"points":vec![[1,1];4097]}),
        json!({"via":vec![json!({"at":[1,1]});4097]}),
        json!({"on":{"level":"ground","points":vec![[1,1];4097]}}),
    ] {
        let cmd = order(route);
        let reason = "travel requires 2..4096 points within +/-10000 m";
        assert_eq!(
            r.execute(serde_json::from_value(cmd.clone()).unwrap())
                .unwrap_err(),
            reason
        );
        assert_eq!(
            serde_json::from_value::<Action>(cmd)
                .unwrap_err()
                .to_string(),
            reason
        );
    }
    predict(&mut s, &mut r, order(json!({"points":[[1,1],[1,2]]}))).unwrap();
}

#[test]
fn forecast_checks_water_and_resident_limits_before_sweeping() {
    let pkg = Package::new(RIVER);
    let mut r = pkg.resident();
    let mut s = pkg.stream();
    let wet = order(json!({"points":[[82,-74],[82,-78]]}));
    assert_eq!(
        predict(&mut s, &mut r, wet).unwrap_err(),
        "walking footprint crosses water; no bridge or ford"
    );
    // Two endpoint heights and one wet footprint in the same owner.
    // No visits left over for profiling or a sweep, even a clear one.
    let cost = s.cache.worker.stats.forecast;
    assert_eq!((cost.visits, cost.contacts), (3, 0));
    for route in [
        json!({"points":[[1,1],[1,1]]}),
        json!({"on":{"points":[[1,1],[1,2]],"level":"ridge"}}),
    ] {
        predict(&mut s, &mut r, order(route)).unwrap_err();
    }
    let mut cmd = order(json!({"points":[[1,1],[1,2]]}));
    cmd["speed"] = json!(0);
    predict(&mut s, &mut r, cmd.clone()).unwrap_err();
    cmd["speed"] = json!(1);
    cmd["width"] = json!(3);
    predict(&mut s, &mut r, cmd).unwrap_err();
}

#[test]
fn forecast_limits_refuse_instead_of_truncating() {
    let pkg = Package::new(RANGE);
    let mut r = pkg.resident();
    let action = serde_json::from_value(order(json!({"path":"plot1"}))).unwrap();
    // Navigation must have been requested, not merely present on disk.
    assert_eq!(
        Stream::open(&pkg.0, false)
            .unwrap()
            .execute(action)
            .unwrap_err(),
        "forecast requires --regions --navigation"
    );
    let mut s = pkg.stream();
    let long = (0..20)
        .map(|i| [100, if i % 2 == 0 { 180 } else { -180 }])
        .collect::<Vec<_>>();
    assert_eq!(
        predict(&mut s, &mut r, order(json!({"points":long}))).unwrap_err(),
        "terrain profile exceeds 4096 points"
    );
    // The Rust API can still receive a previously allocated request.
    let mut run = |route| {
        s.execute(Action::Forecast(Forecast {
            route: serde_json::from_value(route).unwrap(),
            speed: 3.,
            width: 0.3,
            height: 3.,
        }))
        .unwrap_err()
    };
    assert_eq!(
        run(json!({"points":[[1,1],[192.001,0]]})),
        "point outside baked terrain"
    );
    assert_eq!(
        run(json!({"path":"a".repeat(1_048_577)})),
        "forecast exceeds work budget"
    );
    let pass = (0..50)
        .map(|i| [1, if i % 2 == 0 { 190 } else { -190 }])
        .collect::<Vec<_>>();
    assert_eq!(run(json!({"points":pass})), "forecast exceeds page budget");
    assert_eq!(s.cache.worker.stats.forecast.visits, 16_384);
    assert_eq!(s.cache.worker.requests, 0);
    drop(s);
    // A real leg with the contact allowance already spent. No single
    // generated four-home collision produces this many impacts.
    let (store, _) = Store::open(&pkg.0).unwrap();
    let page = Page::load(&store, 384, 0, [4, 3]).unwrap();
    let cast = Cast::segment(DVec3::new(1., 1., -8.), DVec3::new(4., 1., -8.), DVec3::ONE);
    let mut q = Query::cast(Some(&[]), 384, 0, cast).unwrap();
    assert_eq!(MAX_HITS, 4096);
    assert_eq!(
        q.visit(384, &page, &mut 4096).unwrap_err().to_string(),
        "physical sweep exceeds contact budget"
    );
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
    // A prop belongs to the region of its building, or of where it stands.
    for (id, prop) in crate::dressing::resident(&world.snapshot()) {
        let host = crate::dressing::host(&id).map_or(prop.center, |host| world.sites[host].center);
        alone.sites.insert(id, prop);
        if let Some((t, hit)) = alone.sweep_cast(cast) {
            expected.push((t, hit, host.to_array().map(cell)));
        }
        alone.sites.clear();
    }
    expected.sort_by(|a, b| crate::geometry::contact_order((a.0, &a.1.site), (b.0, &b.1.site)));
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
fn neighbouring_regions_agree_on_slope_and_water_along_their_seam() {
    let mut s = Package::new(RIVER).stream();
    for line in [json!({"op":"focus","at":[0,0]}), json!({"op":"settle"})] {
        s.execute(serde_json::from_value(line).unwrap()).unwrap();
    }
    let grids: Vec<_> = s.cache.owned_grids().collect();
    let mut seams = 0;
    for &(a, side, left) in &grids {
        for &(b, _, right) in grids
            .iter()
            .filter(|g| g.0 == a + DVec2::new(side as f64, 0.))
        {
            for z in 0..side {
                let p = b + DVec2::new(0., z as f64);
                assert_eq!(left.slope(p).to_bits(), right.slope(p).to_bits(), "{p}");
                assert_eq!(left.sample(p), right.sample(p), "{p}");
                seams += 1;
            }
        }
    }
    assert!(seams >= 48, "{seams}");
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
                [82., -70.],
                [95.75, -76.],
                [96., -76.],
                [144., -48.],
                [144.05, -48.05],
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
    let hits: Vec<_> = (hits.into_iter())
        .filter(|i| crate::dressing::host(&i.hit.site).is_none())
        .collect();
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
    // Twelve pages for the sweep, then those of the four yards it passes.
    assert!(stats.loads <= 16, "{}", stats.loads);
    assert!(stats.peak_bytes <= PAGE_BYTES && stats.peak_work <= 550_000);
}

#[test]
fn replacing_an_evicted_page_charges_the_whole_payload_again() {
    use crate::{
        regions::Cache,
        render::{Multisample, Renderer, SUBMITTED_BYTES, Scene},
    };
    let pkg = Package::new(RANGE);
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let renderer = Renderer::with_device(device, queue, "noop".into(), Multisample::NOOP).unwrap();
    let mut cache = Cache::open(&pkg.0, Some(&renderer)).unwrap();
    // Request just one cell so each pump consumes one known result.
    cache.wanted.push([6, 1]);
    let publish = |cache: &mut Cache| {
        cache.schedule().unwrap();
        cache
            .worker
            .stage(Some(
                std::time::Instant::now() + std::time::Duration::from_secs(10),
            ))
            .unwrap();
        SUBMITTED_BYTES.set(0);
        let mut bytes = 0;
        cache.pump(Some(&renderer), Some(&mut bytes)).unwrap();
        assert_eq!(bytes, SUBMITTED_BYTES.get());
        bytes
    };
    let first = publish(&mut cache);
    assert!(first > 0);
    let before = cache.window.sizes();
    cache.retain(|_| false);
    assert_eq!(cache.evicted, 1);
    assert_eq!(publish(&mut cache), first);
    assert_eq!(cache.window.sizes(), before);
}

#[test]
fn streamed_yards_match_the_resident_valley_and_survive_a_reload() {
    use crate::{
        regions::Cache,
        render::{Multisample, Renderer},
    };
    // The valley, and a riverside valley whose spur road meets its loop
    // at a junction that holds a well.
    let spur = concat!(
        include_str!("../../../scenes/riverside-cart-road.jsonl"),
        r#"{"op":"road","id":"spur","level":"native","points":[[118,-25],[118,-40]]}"#
    );
    for source in [RIVER, spur] {
        let pkg = Package::new(source);
        let world = pkg.resident().world;
        // Which props stand where, on what ground and in what room.
        let set = |props: Vec<crate::dressing::Placed>| {
            let mut set: Vec<_> = (props.into_iter())
                .map(|(id, p)| (id, p.center, p.turn, p.prop, p.model.bounds))
                .collect();
            set.sort_by(|a, b| a.0.cmp(&b.0));
            set
        };
        let expected = set(crate::dressing::resident(&world.snapshot()));
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let renderer =
            Renderer::with_device(device, queue, "noop".into(), Multisample::NOOP).unwrap();
        let mut cache = Cache::open(&pkg.0, Some(&renderer)).unwrap();
        let side = i32::from(pkg.1.side);
        let common = |id: &str| crate::dressing::host(id).is_none();
        let wells = expected.iter().filter(|p| common(&p.0));
        let homes: std::collections::BTreeSet<Key> = (world.sites.values())
            .filter(|s| s.door.is_some())
            .map(|s| s.center)
            .chain(wells.map(|p| p.1))
            .map(|at| owner(side, at))
            .collect();
        let yards = |cache: &mut Cache| {
            cache.wanted = homes.iter().copied().collect();
            while homes
                .iter()
                .any(|k| !cache.window.residents.contains_key(k))
            {
                cache.schedule().unwrap();
                cache.worker.stage(None).unwrap();
                cache.pump(Some(&renderer), None).unwrap();
            }
            assert!(cache.worker.navigation().is_ok());
            let clear = crate::regions::clearance(&cache.worker, &cache.baked);
            let props = (cache.window.residents.values())
                .flat_map(|r| r.chunk.props(&clear, &cache.worker))
                .collect();
            let pages = cache.window.residents.values().flat_map(|r| &r.dressing);
            (
                set(props),
                pages.map(crate::render::Page::bytes).sum::<u64>(),
            )
        };
        let first = yards(&mut cache);
        assert!(first.1 > 0);
        cache.retain(|_| false);
        assert_eq!(yards(&mut cache), first);
        // The streamed land sets out the same yards and commons as the
        // resident world.
        assert_eq!(first.0, expected);
        assert_eq!(source == spur, first.0.iter().any(|p| common(&p.0)));
    }
}
#[test]
fn simulation_never_changes_the_presentation_lane() {
    let pkg = Package::new(RANGE);
    let run = |interleave: bool| {
        let mut s = pkg.stream();
        let mut trace = Vec::new();
        let mut step = |action| {
            let reply = serde_json::to_vec(&s.execute(action).unwrap()).unwrap();
            if interleave {
                s.execute(serde_json::from_value(order(json!({"points":[[0,0],[1,48]]}))).unwrap())
                    .unwrap();
                probe(&mut s, json!({"kind":"sample","at":[96.01,30.77]}));
                probe(
                    &mut s,
                    json!({"kind":"sweep","from":[0.,1.12,-6.],"to":[0.,1.12,110.],"size":[16.,1.8,2.]}),
                );
            }
            trace.push((
                reply,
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
    let mut sim = Simulation::new(&header).unwrap();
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
    sim.revision = store.save(close(), None, None).unwrap().0;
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
    assert_eq!(s.cache.worker.stats.peak_pages, 1);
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
    // Count the incoming page too, even though only the west page completed.
    assert_eq!(s.cache.worker.stats.loads, 1);
    assert_eq!(s.cache.worker.stats.peak_pages, 2);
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

#[test]
fn new_land_under_a_stream_is_the_resident_edit_and_a_refusal_changes_nothing() {
    let pkg = Package::new(RIVER);
    // A door angle an earlier session saved in the package.
    let door = vec![Change::Door {
        id: "plot1".into(),
        angle: 25.,
    }];
    pkg.stream()
        .execute(Action::Save {
            changes: door.clone(),
        })
        .unwrap();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: serde_json::Value| {
        let reply = s.execute(serde_json::from_value(line).unwrap())?;
        Ok::<_, String>(serde_json::to_string(&reply).unwrap())
    };
    let hydrology = pkg.resident().world.hydrology.unwrap();
    let terrain = |seed: u32, half_pass: u8, peak: f32| {
        let relief = crate::Relief {
            seed,
            side: 384,
            peak,
            half_pass,
            age: 0.,
        };
        Action::Terrain { relief, hydrology }
    };
    // A session road, closed, and a grain carrier under way.
    for line in [
        json!({"op":"focus","at":[0,0]}),
        json!({"op":"settle"}),
        json!({"op":"road","id":"lane","points":[[-9,20],[-9,40]]}),
        json!({"op":"road_closure","id":"lane","action":"close"}),
        json!({"op":"supply","plan":{"crews":[{"home":"plot3","count":1}],
            "stock":[{"site":"plot3","good":"grain","units":1}],
            "requests":[{"from":"plot3","to":"plot2","good":"grain","units":1}]}}),
        json!({"op":"step","ticks":30}),
    ] {
        run(&mut s, line).unwrap();
    }
    // A pass too narrow for the plots is refused; the delivery carries on.
    let census = run(&mut s, json!({"op":"census"})).unwrap();
    assert!(s.execute(terrain(73, 9, 14.)).is_err());
    assert_eq!(run(&mut s, json!({"op":"census"})).unwrap(), census);
    run(&mut s, json!({"op":"step","ticks":1})).unwrap();
    // New land is the resident terrain edit; the session's road and its
    // closure are taken again, and the delivery ends as it does resident. Only
    // the people keep their places.
    s.execute(terrain(74, 10, 14.)).unwrap();
    assert!(s.cache.traffic().unwrap().crews().is_empty());
    let mut resident = pkg.resident();
    let Action::Terrain { relief, hydrology } = terrain(74, 10, 14.) else {
        unreachable!()
    };
    resident
        .execute(Command::Terrain {
            relief,
            hydrology,
            bench: None,
        })
        .unwrap();
    run(&mut s, json!({"op":"settle"})).unwrap();
    let grid = &resident.world.relief.as_ref().unwrap().grid;
    for at in [[30., 74.], [-20., 10.], [9., -30.]] {
        let Reply::Surface { elevation, .. } = s.execute(Action::Surface { at }).unwrap() else {
            unreachable!()
        };
        assert_eq!(elevation, grid.height(at.into()), "{at:?}");
    }
    let reopen = json!({"op":"road_closure","id":"lane","action":"open"});
    assert!(run(&mut s, reopen).unwrap().contains(r#""closed":false"#));
    // The saved door survives new land; a save would miss the file, so it
    // is refused.
    let Reply::Regions {
        sites: Some(sites), ..
    } = s.execute(Action::Inspect {}).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(sites["plot1"].door_angle, Some(25.));
    assert!(s.execute(Action::Save { changes: door }).is_err());
    // The highest editable peak is land a package reads, far regions too.
    s.execute(terrain(74, 10, *crate::Relief::PEAK.end()))
        .unwrap();
    for line in [
        json!({"op":"focus","at":[-170,170]}),
        json!({"op":"settle"}),
    ] {
        run(&mut s, line).unwrap();
    }
    // Admission judges the land the package has now: a wider pass grades
    // ground for a new lane, and narrowing the pass under it is refused.
    s.execute(terrain(74, 12, 14.)).unwrap();
    let edge = json!({"op":"road","id":"edge","points":[[-11,20],[-11,40]]});
    run(&mut s, edge).unwrap();
    let narrowed = s.execute(terrain(74, 10, 14.)).unwrap_err();
    assert!(narrowed.contains("ungraded"), "{narrowed}");
    // The viewer takes the edits again through its own finish: the closed
    // lane stays closed, so the Roads menu offers to reopen it.
    #[cfg(feature = "viewer")]
    {
        let mut live = crate::regions::view::Live::new(s.cache);
        let close = json!({"op":"road_closure","id":"lane","action":"close"});
        live.execute(serde_json::from_value(close).unwrap())
            .unwrap();
        live.stage(std::time::Instant::now() + std::time::Duration::from_secs(60))
            .unwrap();
        let Action::Terrain { relief, hydrology } = terrain(74, 12, 13.) else {
            unreachable!()
        };
        let land = live.cache.bake_land(relief, hydrology).unwrap()().unwrap();
        let mut live = live.on_land(land, None).unwrap();
        assert_eq!(live.roads.closed_road.as_deref(), Some("lane"));
        assert!(live.roads.lines.contains_key("edge"));
        let reopen = json!({"op":"road_closure","id":"lane","action":"open"});
        live.execute(serde_json::from_value(reopen).unwrap())
            .unwrap();
        live.stage(std::time::Instant::now() + std::time::Duration::from_secs(60))
            .unwrap();
        assert_eq!(live.error, None);
        assert_eq!(live.roads.closed_road, None);
    }
}

#[test]
fn generated_wings_keep_their_doors_and_stream_like_resident() {
    let pkg = Package::with(RIVER, |recipe| {
        recipe.homes = 4;
        recipe.wings = 2;
    });
    let winged = pkg.resident().world;
    let plain = Package::with(RIVER, |recipe| {
        recipe.homes = 4;
        recipe.wings = 0;
    })
    .resident()
    .world;
    let grown: Vec<_> = (winged.sites.iter())
        .filter(|(_, s)| s.construction.is_some_and(|c| !c.wings.is_empty()))
        .collect();
    assert!(!grown.is_empty() && grown.len() <= 2);
    let mut s = pkg.stream();
    // The view reaches as far past a region edge as its longest plot needs.
    assert!(
        grown
            .iter()
            .all(|(_, site)| f64::from(s.cache.window.plot) >= site.size.max_element())
    );
    for (id, site) in grown {
        // The body is the plot the recipe placed, so the door is too.
        let before = &plain.sites[id];
        assert_eq!(site.entrance(), before.entrance());
        assert_eq!(site.body().center, before.center);
        // Rain falls on the wing's roof in the package as at home.
        let out = (site.center - before.center).normalize();
        let (_, offset, width, _) = site.construction.unwrap().wings[0].parts();
        let dir = glam::DVec2::new(out.y, -out.x);
        // Each edge falls on a post or the middle of a bay of its wall: it
        // covers any bay it reaches at least to the opening, grazing none.
        let wall = before.size.dot(dir.abs()) as f32;
        let half = wall / crate::geometry::bays(wall) as f32 * 0.5;
        for edge in [offset - width * 0.5, offset + width * 0.5] {
            let halves = (edge + wall * 0.5) / half;
            assert!((halves - halves.round()).abs() < 1e-3, "{id} {edge} {half}");
        }
        let along = dir * f64::from(offset);
        let [x, z] = (site.center + out * (site.size.dot(out.abs()) * 0.5 - 1.) + along).to_array();
        let hits = sweep(&mut s, &winged, [x, 32., z], [x, -8., z], [0.05; 3]);
        assert_eq!(
            (hits[0].hit.site.as_str(), hits[0].hit.part),
            (id.as_str(), crate::Part::Roof)
        );
    }
    // A wing can carry a watermill's centre into the next region while its
    // wheel still dips in water the first one holds: the package seats the
    // wheel on that water too.
    let cart = include_str!("../../../scenes/riverside-cart-road.jsonl");
    let pkg = Package::with(cart.lines().next().unwrap(), |recipe| {
        recipe.seed = 45;
        recipe.forest = true; // Include the far side of the wheel in the owning page’s halo.
        recipe.homes = 4;
        recipe.wings = 2;
    });
    let world = pkg.resident().world;
    let mill = &world.sites["plot2"];
    let wheel = &mill.model.rotors[0];
    assert_ne!(owner(384, mill.center), owner(384, wheel.bottom()));
    assert_ne!(wheel.rate(|p| Some(world.water(p))), 0.);
    let [x, z] = wheel.bottom().to_array();
    let hits = sweep(
        &mut pkg.stream(),
        &world,
        [x, 32., z],
        [x, -8., z],
        [0.05; 3],
    );
    assert_eq!(hits[0].hit.site, "plot2");
}

#[test]
fn a_streamed_wall_lays_fits_and_comes_down_as_one_undoable_edit() {
    let package = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut stream = package.stream();
    // The street's rows leave no gap a gate fits: clear one pair of homes.
    for id in ["plot8", "plot9"] {
        stream
            .execute(Action::VacateSite { id: id.into() })
            .unwrap();
    }
    let line = |openings: Vec<[i32; 2]>| Action::Wall {
        id: "wall1".into(),
        points: [[128, -1], [132, -1], [144, -1]],
        openings,
        kit: crate::barrier::default_kit(),
        top: None,
    };
    let preview = |stream: &mut crate::regions::Stream, openings| {
        let edit = crate::regions::WallEdit::Wall {
            id: "wall1".into(),
            points: vec![[128, -1], [132, -1], [144, -1]],
            openings,
            kit: crate::barrier::default_kit(),
            top: None,
        };
        let Ok(Reply::WallPreview(p)) = stream.execute(Action::PreviewWall {
            edit,
            ordered: false,
        }) else {
            panic!("no preview")
        };
        *p
    };
    // Looked at first: the cut street is named, the gated line is clear
    // and neither leaves anything standing or to undo.
    let cut = preview(&mut stream, Vec::new());
    assert!(cut.refusal.is_some() && cut.roads == [crate::generate::PASS]);
    let clear = preview(&mut stream, vec![[136, -1]]);
    assert!(clear.refusal.is_none() && clear.roads.is_empty());
    assert!(!clear.doors.is_empty() && clear.doors.iter().all(|d| !d.blocked));
    assert!(stream.execute(line(Vec::new())).is_err(), "cut the street");
    let Ok(Reply::Plots { added, removed }) = stream.execute(line(vec![[136, -1]])) else {
        panic!("wall refused")
    };
    assert!(added.len() >= 4 && added.contains(&"wall1-gate1".into()) && removed.is_empty());
    let gate = |action| Action::GateClosure {
        id: "wall1-gate1".into(),
        action,
    };
    let down = || Action::RemoveBarrier {
        id: "wall1-a1".into(),
        line: true,
    };
    stream.execute(gate(crate::ClosureAction::Close)).unwrap();
    assert!(stream.execute(down()).is_err(), "took down a closed gate");
    stream.execute(gate(crate::ClosureAction::Open)).unwrap();
    let Ok(Reply::Plots { removed, .. }) = stream.execute(down()) else {
        panic!("removal refused")
    };
    assert_eq!(removed, added);
    assert!(preview(&mut stream, vec![[136, -1]]).refusal.is_none());
    // One undo brings back every piece, the gate with it.
    stream.execute(Action::UndoLayout {}).unwrap();
    stream.execute(gate(crate::ClosureAction::Close)).unwrap();
    // A second gate fitted into a baked line keeps the first where it was.
    let fit = |at| Action::FitOpening {
        wall: "watch2".into(),
        at,
    };
    let Ok(Reply::Plots { removed, .. }) = stream.execute(fit([119, -2])) else {
        panic!("opening refused")
    };
    let Ok(Reply::Plots { added, .. }) = stream.execute(fit([119, 10])) else {
        panic!("opening refused")
    };
    assert!(added.contains(&"watch2-gate2".into()) && !added.contains(&"watch2-gate1".into()));
    // The panel the opening replaced is gone: it no longer names the line.
    let stale = Action::RemoveBarrier {
        id: removed[0].clone(),
        line: true,
    };
    assert!(stream.execute(stale).is_err());
}

/// The street's own houses, one road pinned and then let go, one lane drawn.
#[test]
fn links_and_roads_change_alone_and_an_unpinned_street_bends_round_a_house() {
    let package = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut stream = package.stream();
    let run = |stream: &mut Stream, op: serde_json::Value| {
        let action = serde_json::from_value(op).unwrap();
        let reply = stream.execute(action)?;
        Ok::<_, String>(serde_json::to_value(reply).unwrap())
    };
    let street = |stream: &Stream| stream.navigation().unwrap().layout()["pass"].to_vec();
    let door = |stream: &Stream, id: &str| {
        let nav = stream.navigation().unwrap();
        nav.paths[id].road.as_ref().map(|path| path.to_vec())
    };

    // A door leaves the road and joins it again; the building never moves.
    let link = |on: bool| json!({"op":"connect_site","id":"plot10","connected":on});
    let path = door(&stream, "plot10");
    let off = run(&mut stream, link(false)).unwrap();
    assert_eq!(off["reaches"], 0);
    let route = json!({"op":"route","from":"plot10","to":"plot4"});
    assert!(door(&stream, "plot10").is_none() && run(&mut stream, route).is_err());
    assert!(run(&mut stream, link(false)).is_err());
    let on = run(&mut stream, link(true)).unwrap();
    assert!(on["reaches"].as_u64().unwrap() >= 10);
    assert_eq!(door(&stream, "plot10"), path);

    // Widths: the street runs through a 2 m gate, a lane of its own does not.
    let width = |id: &str, w: f64| json!({"op":"road_width","id":id,"width":w});
    assert!(run(&mut stream, width("pass", 3.)).is_err());
    let lane = json!({"op":"road","id":"lane","width":1.2,"points":[[136,11],[124,11],[124,18]]});
    run(&mut stream, lane).unwrap();
    run(&mut stream, width("lane", 3.)).unwrap();
    assert!(run(&mut stream, width("lane", 1.)).is_err());
    assert_eq!(
        stream.navigation().unwrap().layout()["lane"].width(),
        3.,
        "a refused width leaves the road alone"
    );

    // A bridge's road is fitted to its banks: no width, no bends. A lane on
    // the bank beside it cannot be paved out into it.
    assert!(run(&mut stream, width("bridge", 2.)).is_err());
    let unpin = json!({"op":"pin_road","id":"bridge","pinned":false});
    assert!(run(&mut stream, unpin).is_err());
    let quay = json!({"op":"road","id":"quay","width":1.2,"points":[[128.3,-45.2],[134,-45.2]]});
    run(&mut stream, quay).unwrap();
    assert!(run(&mut stream, width("quay", 4.)).is_err());

    // A pinned street keeps its line. Let go, it bends round the house and
    // takes along the one door that opened on the moved stretch.
    run(&mut stream, json!({"op":"vacate_site","id":"plot8"})).unwrap();
    let aside = json!({"op":"move_site","id":"plot9","center":[127,-1]});
    run(&mut stream, aside).unwrap();
    let house =
        json!({"op":"place_site","id":"site1","role":"house","center":[136,-1],"door":"west"});
    assert!(run(&mut stream, house.clone()).is_err());
    run(
        &mut stream,
        json!({"op":"pin_road","id":"pass","pinned":false}),
    )
    .unwrap();
    let before = street(&stream);
    let doors = ["plot6", "plot9", "plot10"].map(|id| door(&stream, id));
    // Off centre, the only way round doubles back on itself.
    let hairpin =
        json!({"op":"place_site","id":"site1","role":"house","center":[136,0.5],"door":"west"});
    let preview = run(&mut stream, json!({"op":"preview_site","edit":hairpin})).unwrap();
    assert!(!preview["refusal"].is_null() && run(&mut stream, hairpin).is_err());
    let preview = run(&mut stream, json!({"op":"preview_site","edit":house})).unwrap();
    assert!(preview["refusal"].is_null() && !preview["bent"]["pass"].is_null());
    assert_eq!(street(&stream), before, "a preview publishes nothing");
    run(&mut stream, house).unwrap();
    let bent = street(&stream);
    assert!(bent.len() > before.len());
    assert_eq!([bent[0], bent[bent.len() - 1]], [before[0], before[1]]);
    let [six, nine, ten] = ["plot6", "plot9", "plot10"].map(|id| door(&stream, id));
    assert!(six == doors[0] && ten == doors[2] && nine != doors[1]);
    for (from, to) in [("plot10", "plot6"), ("plot9", "site1")] {
        run(&mut stream, json!({"op":"route","from":from,"to":to})).unwrap();
    }
    run(&mut stream, json!({"op":"undo_layout"})).unwrap();
    assert_eq!(street(&stream), before);
    assert_eq!(door(&stream, "plot9"), doors[1]);
}

/// A slanted lane through two cleared plots. The house beside it is drawn,
/// probed, reserved and served at the lane's angle.
#[test]
fn a_house_turned_to_a_slanted_lane_takes_a_delivery_and_turns_back_on_undo() {
    let package = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut stream = package.stream();
    let run = |stream: &mut Stream, op: serde_json::Value| {
        let reply = stream.execute(serde_json::from_value(op).unwrap())?;
        Ok::<_, String>(serde_json::to_value(reply).unwrap())
    };
    // The mill's nearest road runs past its side wall. Moved to the street,
    // its door still faces the road, as it does the one its path joins.
    let mill = crate::Site::new([142., -41.], [7., 5.], Some(crate::Side::West));
    for (at, turn) in [(DVec2::new(141., -1.), 0.), (DVec2::new(131., -1.), -180.)] {
        let nav = stream.navigation().unwrap();
        assert_eq!(nav.restood("plot2", &mill, at), Some(turn));
    }
    for id in ["plot9", "plot11"] {
        run(&mut stream, json!({"op":"vacate_site","id":id})).unwrap();
    }
    let lane = json!({"op":"road","id":"lane","points":[[136,9],[122,0]]});
    run(&mut stream, lane).unwrap();
    let house = |turn: serde_json::Value| json!({"op":"place_site","id":"site1","role":"house","center":[125.2,6.9],"turn":turn});
    let preview = |stream: &mut Stream, edit: serde_json::Value| {
        run(stream, json!({"op":"preview_site","edit":edit})).unwrap()
    };
    // The same centre has room square to the lane. Corner on, the house has
    // to stand further off.
    let at = json!([125.2, 6.9]);
    let cornered = preview(&mut stream, house(json!(-12.3)));
    assert_ne!(cornered["plan"]["center"], at);
    let square = preview(&mut stream, house(json!(null)));
    assert!(square["refusal"].is_null() && square["plan"]["center"] == at);
    assert_eq!(square["plan"]["turn"], 32.7);
    run(&mut stream, house(json!(null))).unwrap();
    let path = |stream: &Stream| {
        let nav = stream.navigation().unwrap();
        nav.paths["site1"].road.as_ref().unwrap().to_vec()
    };
    let step = path(&stream);
    let out = (step[1] - step[0]).normalize();
    assert!(
        out.dot(DVec2::new(14., 9.).normalize()).abs() < 0.01,
        "{out}"
    );

    // A corner stands where the upright house had none, and the other way.
    let mut above = |x: f64, z: f64| {
        let line = json!({"kind":"sweep","from":[x,15,z],"to":[x,1.5,z],"size":[0.1,0.1,0.1]});
        let Reading::Sweep { impacts } = probe(&mut stream, line) else {
            unreachable!()
        };
        impacts.iter().any(|i| i.hit.site == "site1")
    };
    assert!(above(125.2 + 0.7, 6.9 + 3.2) && !above(125.2 + 2.4, 6.9 + 2.4));

    // This doorstep and the ground at its foot differ by one rounding only.
    run(
        &mut stream,
        json!({"op":"refit_site","id":"plot12","turn":15}),
    )
    .unwrap();
    let askew = json!({"op":"refit_site","id":"site1","turn":25});
    run(&mut stream, askew).unwrap();
    assert_ne!(path(&stream), step);
    run(&mut stream, json!({"op":"undo_layout"})).unwrap();
    assert_eq!(path(&stream), step);
    let supply = json!({"op":"supply","plan":{"crews":[{"home":"plot10","count":1}],
        "stock":[{"site":"plot10","good":"grain","units":1}],
        "requests":[{"from":"plot10","to":"site1","good":"grain","units":1}]}});
    run(&mut stream, supply).unwrap();
    run(&mut stream, json!({"op":"step","ticks":3600})).unwrap();
    let end = run(&mut stream, json!({"op":"census"})).unwrap();
    assert_eq!(end["supply"]["delivered"], 1);
}

#[test]
fn undoing_the_road_a_crew_jammed_on_lets_its_delivery_finish() {
    let package = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut stream = package.stream();
    let mut run = |op: serde_json::Value| {
        let reply = stream.execute(serde_json::from_value(op).unwrap());
        serde_json::to_value(reply.unwrap()).unwrap()
    };
    for id in ["plot7", "plot9", "plot11"] {
        run(json!({"op":"vacate_site","id":id}));
    }
    run(json!({"op":"road","id":"yard","points":[[125,11],[125,-4]]}));
    run(json!({"op":"road","id":"lane","points":[[136,11],[125,11]]}));
    run(json!({"op":"place_site","id":"site1","role":"house","center":[130,-4],"door":"west"}));
    // Shorter than the lane, but it doubles back on itself.
    run(json!({"op":"road","id":"back",
        "points":[[136,5],[131,5],[130.4,2],[129.8,5],[125,5]]}));
    run(
        json!({"op":"supply","plan":{"crews":[{"home":"plot10","count":4}],
        "stock":[{"site":"plot10","good":"grain","units":4}],
        "requests":[{"from":"plot10","to":"site1","good":"grain","units":4}]}}),
    );
    // Whoever lived in the three houses walks by first.
    let jam = run(json!({"op":"step","ticks":1800}));
    assert_eq!(jam["status"], "stalled");
    run(json!({"op":"undo_layout"}));
    run(json!({"op":"step","ticks":3600}));
    let end = run(json!({"op":"census"}));
    assert_eq!(end["status"], "complete");
    assert_eq!(end["supply"]["delivered"], 4);
}

#[test]
fn a_gate_on_the_streamed_cart_ramp_turns_a_delivery_up_the_stairs() {
    let pkg = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: serde_json::Value| {
        let reply = s.execute(serde_json::from_value(line).unwrap())?;
        Ok::<_, String>(serde_json::to_value(&reply).unwrap())
    };
    let gate = |action| json!({"op":"gate_closure","id":"wall1-gate1","action":action});
    let wall = json!({"op":"wall","id":"wall1","points":[[153,-34],[148,-34],[140,-34]],
        "openings":[[142,-34]]});
    let laid = run(&mut s, wall).unwrap();
    assert!(laid["added"].as_array().unwrap().len() >= 3);
    let supply = json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":1}],
        "stock":[{"site":"plot1","good":"grain","units":1}],
        "requests":[{"from":"plot1","to":"plot2","good":"grain","units":1}]}});
    run(&mut s, supply.clone()).unwrap();
    // Close it with the grain on its way down to the ramp.
    let (mut closed, mut through, mut delivered) = (false, false, false);
    for _ in 0..600 {
        let t = run(&mut s, json!({"op":"step","ticks":15})).unwrap();
        let census = run(&mut s, json!({"op":"census"})).unwrap();
        let supply = &census["supply"];
        delivered = supply["delivered"] == 1;
        if delivered {
            break;
        }
        let at = &t["agents"][0]["position"];
        let Ok([x, _, z]) = serde_json::from_value::<[f64; 3]>(at.clone()) else {
            continue;
        };
        if !closed && supply["carried"] == 1 && z < 0. {
            let report = run(&mut s, gate("close")).unwrap();
            assert_eq!(report["stranded"], json!([]));
            closed = true;
        }
        through |= closed && (x - 142.).abs() < 1. && (z + 34.).abs() < 2.;
    }
    assert!(closed && delivered && !through);
    run(&mut s, gate("open")).unwrap();
    // The leaves wait for the whole cart, not only for the one who pulls it.
    run(&mut s, supply).unwrap();
    let past = (0..6000).find_map(|_| {
        let t = run(&mut s, json!({"op":"step","ticks":5})).unwrap();
        let at = &t["agents"][0]["position"];
        let [x, _, z] = serde_json::from_value::<[f64; 3]>(at.clone()).ok()?;
        // How far down the ramp the puller is, round its turn.
        let past = (-34. - z) + (142. - x);
        let on_ramp = (z > -36.9 && (x - 142.).abs() < 0.1) || (z + 37.).abs() < 0.1;
        (on_ramp && past > 0. && run(&mut s, gate("close")).unwrap()["stranded"] == json!([]))
            .then_some(past)
    });
    assert!(past.unwrap() > 3.75, "closed on the cart at {past:?}");
    run(&mut s, gate("open")).unwrap();
    run(&mut s, json!({"op":"undo_layout"})).unwrap();
    run(&mut s, gate("close")).unwrap_err();
}

#[test]
fn a_delivery_takes_the_way_through_a_breach_and_undo_closes_it() {
    let pkg = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: serde_json::Value| {
        let reply = s.execute(serde_json::from_value(line).unwrap())?;
        Ok::<_, String>(serde_json::to_value(&reply).unwrap())
    };
    let gate = |action| json!({"op":"gate_closure","id":"wall1-gate1","action":action});
    let wreck = |id, part| json!({"op":"break","id":id,"part":part});
    let road = json!({"op":"road","id":"breach","points":[[136,-4],[139.5,-4],[139.5,2],[136,2]]});
    for id in ["plot8", "plot9"] {
        run(&mut s, json!({"op":"vacate_site","id":id})).unwrap();
    }
    let wall = json!({"op":"wall","id":"wall1","points":[[128,-1],[132,-1],[144,-1]],
        "openings":[[136,-1]]});
    run(&mut s, wall).unwrap();
    let supply = json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":1}],
        "stock":[{"site":"plot1","good":"grain","units":1}],
        "requests":[{"from":"plot1","to":"plot2","good":"grain","units":1}]}});
    run(&mut s, supply).unwrap();
    // While the wall stands its gate is the only road. A crew goes round the
    // end of it on foot.
    run(&mut s, road.clone()).unwrap_err();
    let shut = run(&mut s, gate("close")).unwrap();
    assert_eq!(shut["stranded"], json!([]));
    run(&mut s, gate("open")).unwrap();
    // Only what rested on the broken part comes down, as the preview says.
    let edit = wreck("wall1-b1", "wall");
    let seen = run(&mut s, json!({"op":"preview_wall","edit":edit})).unwrap();
    assert_eq!(seen["refusal"], json!(null));
    let broken = run(&mut s, edit.clone()).unwrap();
    assert_eq!(broken["dropped"].as_array().unwrap().len(), 2);
    assert_eq!(seen["dropped"], broken["dropped"]);
    run(&mut s, edit).unwrap_err();
    run(&mut s, road.clone()).unwrap();
    let undo = |s: &mut Stream| run(s, json!({"op":"undo_layout"}));
    // Shut the gate on the road ahead of the grain.
    let (mut closed, mut through, mut delivered) = (false, false, false);
    for _ in 0..600 {
        let t = run(&mut s, json!({"op":"step","ticks":15})).unwrap();
        let census = run(&mut s, json!({"op":"census"})).unwrap();
        delivered = census["supply"]["delivered"] == 1;
        if delivered {
            break;
        }
        let at = &t["agents"][0]["position"];
        let Ok([x, _, z]) = serde_json::from_value::<[f64; 3]>(at.clone()) else {
            continue;
        };
        if !closed && census["supply"]["carried"] == 1 && z < 12. {
            let report = run(&mut s, gate("close")).unwrap();
            assert_eq!(report["rerouted"][0]["ids"], json!([0]));
            closed = true;
        }
        // While it is in the gap the wall cannot come back on top of it.
        if closed && !through && (x - 139.5).abs() < 0.5 && (z + 1.).abs() < 0.3 {
            undo(&mut s).unwrap();
            undo(&mut s).unwrap();
            undo(&mut s).unwrap_err();
            through = true;
        }
    }
    assert!(closed && through && delivered);
    undo(&mut s).unwrap();
    run(&mut s, road.clone()).unwrap_err();
    run(&mut s, wreck("wall1-b1", "wall")).unwrap();
    run(&mut s, road).unwrap();
    run(&mut s, gate("close")).unwrap();
    // A gate that loses a leaf stands open for good, until that is undone.
    run(&mut s, wreck("wall1-gate1", "leaf_a")).unwrap();
    run(&mut s, gate("close")).unwrap_err();
    undo(&mut s).unwrap();
    run(&mut s, gate("close")).unwrap_err();
    run(&mut s, gate("open")).unwrap();
}

#[test]
fn a_sign_falls_with_the_wall_it_hangs_on_and_a_stall_loses_what_a_post_held() {
    let pkg = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: serde_json::Value| {
        let reply = s.execute(serde_json::from_value(line).unwrap())?;
        Ok::<_, String>(serde_json::to_value(&reply).unwrap())
    };
    let wreck = |id, part| json!({"op":"break","id":id,"part":part});
    let undo = json!({"op":"undo_layout"});
    let sign = "store_sign/board";
    let fell = run(&mut s, wreck("plot1/stall", "post_a")).unwrap();
    assert_eq!(fell["dropped"], json!(["canopy"]));
    // One wall of the store holds its sign, and no prop on the ground.
    let hung = ["wall_front", "wall_back", "wall_left", "wall_right"].map(|wall| {
        let fell = run(&mut s, wreck("plot1", wall)).unwrap()["dropped"].to_string();
        assert!(!fell.contains("stall") && !fell.contains("barrel"));
        let gone = run(&mut s, wreck("plot1/store_sign", "board")).is_err();
        assert_eq!(gone, fell.contains(sign), "{wall}");
        if !gone {
            run(&mut s, undo.clone()).unwrap();
        }
        run(&mut s, undo.clone()).unwrap();
        gone
    });
    assert_eq!(hung.iter().filter(|gone| **gone).count(), 1);
    // The stall is still as it was broken, until that is undone too.
    run(&mut s, wreck("plot1/stall", "canopy")).unwrap_err();
    run(&mut s, undo.clone()).unwrap();
    run(&mut s, wreck("plot1/stall", "canopy")).unwrap();
    // A well at a junction and a lamp on a crossing are no building's.
    let world = pkg.resident().world;
    let props = crate::dressing::resident(&world.snapshot());
    for (kind, part, falls) in [
        ("well", "beam", "bucket"),
        ("lamp_post", "post", "lantern"),
        ("pier_lamp", "post", "lantern"),
    ] {
        let of = format!("commons/{kind}_");
        let (id, _) = props.iter().find(|p| p.0.starts_with(&of)).unwrap();
        let fell = run(&mut s, wreck(id, part)).unwrap();
        assert_eq!(fell["dropped"], json!([falls]), "{id}");
        run(&mut s, undo.clone()).unwrap();
    }
    // Closing a road at the well's junction leaves the well where it is.
    let (well, _) = props.iter().find(|p| p.0.starts_with("commons/")).unwrap();
    for id in ["ramp", "stairs", "bridge"] {
        for action in ["close", "open"] {
            run(&mut s, json!({"op":"road_closure","id":id,"action":action})).unwrap();
            let nav = s.navigation().unwrap();
            assert_eq!(nav.closed.is_some(), action == "close");
            run(&mut s, wreck(well, "beam")).unwrap();
            run(&mut s, undo.clone()).unwrap();
        }
    }
}

#[test]
fn a_broken_building_still_takes_its_delivery_and_is_moved_only_once_mended() {
    let pkg = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: serde_json::Value| {
        let reply = s.execute(serde_json::from_value(line).unwrap())?;
        Ok::<_, String>(serde_json::to_value(&reply).unwrap())
    };
    let wreck = |id, part| json!({"op":"break","id":id,"part":part});
    let undo = json!({"op":"undo_layout"});
    let aside = json!({"op":"move_site","id":"plot9","center":[127,-1]});
    run(&mut s, wreck("plot9", "wall_back")).unwrap();
    run(&mut s, aside.clone()).unwrap_err();
    run(&mut s, undo.clone()).unwrap();
    run(&mut s, aside).unwrap();
    // Only what stands can break.
    run(&mut s, wreck("nowhere", "wall_back")).unwrap_err();

    run(
        &mut s,
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":1}],
            "stock":[{"site":"plot1","good":"grain","units":1}],
            "requests":[{"from":"plot1","to":"plot2","good":"grain","units":1}]}}),
    )
    .unwrap();
    // While the grain is on its way the mill loses its front, which comes
    // back and goes again although the mill is in use.
    let (mut broken, mut delivered) = (false, false);
    for _ in 0..600 {
        run(&mut s, json!({"op":"step","ticks":15})).unwrap();
        let census = run(&mut s, json!({"op":"census"})).unwrap();
        delivered = census["supply"]["delivered"] == 1;
        if delivered {
            break;
        }
        if !broken && census["supply"]["carried"] == 1 {
            let fell = run(&mut s, wreck("plot2", "wall_front")).unwrap();
            assert!(fell["dropped"].to_string().contains("roof_front"));
            run(&mut s, undo.clone()).unwrap();
            run(&mut s, wreck("plot2", "wall_front")).unwrap();
            broken = true;
        }
    }
    assert!(broken && delivered);
}

#[test]
fn a_road_that_a_wreck_buries_carries_nobody_until_that_is_undone() {
    use crate::network::Routing;
    let pkg = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: serde_json::Value| {
        let reply = s.execute(serde_json::from_value(line).unwrap()).unwrap();
        serde_json::to_value(&reply).unwrap()
    };
    let open = |s: &Stream| s.navigation().unwrap().route("plot1", "plot2").is_ok();
    for id in ["plot8", "plot9", "plot10", "plot11", "plot12"] {
        run(&mut s, json!({"op":"vacate_site","id":id}));
    }
    run(
        &mut s,
        json!({"op":"wall","id":"wall1","kit":"palisade",
            "points":[[124,-1],[130,-1],[146,-1]],"openings":[[136,-1]]}),
    );
    // Between its posts the tower lets a road through, under its deck.
    run(&mut s, json!({"op":"break","id":"wall1","part":"stakes"}));
    let road = json!([[136, -5], [130, -5], [130, 3], [136, 3]]);
    run(&mut s, json!({"op":"road","id":"under","points":road}));
    run(
        &mut s,
        json!({"op":"gate_closure","id":"wall1-gate1","action":"close"}),
    );
    assert!(open(&s));
    run(&mut s, json!({"op":"break","id":"wall1","part":"frame"}));
    assert!(!open(&s));
    run(&mut s, json!({"op":"undo_layout"}));
    assert!(open(&s));
    // The frame may fall on the way of a carrier who has turned off towards
    // it: they go round it.
    let round = json!([[136, -5], [121.5, -5], [121.5, 3], [136, 3]]);
    run(&mut s, json!({"op":"road","id":"round","points":round}));
    run(
        &mut s,
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":1}],
            "stock":[{"site":"plot1","good":"grain","units":1}],
            "requests":[{"from":"plot1","to":"plot2","good":"grain","units":1}]}}),
    );
    let fell = || serde_json::from_value(json!({"op":"break","id":"wall1","part":"frame"}));
    let (mut fallen, mut there) = (false, false);
    for _ in 0..600 {
        let t = run(&mut s, json!({"op":"step","ticks":15}));
        let at = &t["agents"][0]["position"];
        let Ok([x, _, z]) = serde_json::from_value::<[f64; 3]>(at.clone()) else {
            continue;
        };
        if !fallen && (x - 130.).abs() < 0.1 && (1.5..2.8).contains(&z) {
            let broken = serde_json::to_value(s.execute(fell().unwrap()).unwrap()).unwrap();
            assert_eq!(broken["rerouted"][0]["ids"], json!([0]));
            fallen = true;
        }
        there |= fallen && z < -4.8;
    }
    assert!(fallen && there);
}

#[test]
fn a_drawn_crossing_over_a_seam_carries_flour_while_its_regions_come_and_go() {
    let pkg = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: serde_json::Value| {
        let reply = s.execute(serde_json::from_value(line).unwrap())?;
        Ok::<_, String>(serde_json::to_value(&reply).unwrap())
    };
    let focus = |s: &mut Stream, at: [i32; 2]| {
        run(s, json!({"op":"focus","at":at})).unwrap();
        run(s, json!({"op":"settle"})).unwrap();
    };
    let flow = |s: &mut Stream| {
        [-47.5, -50., -55.].map(|z| run(s, json!({"op":"water","at":[136,z]})).unwrap())
    };
    let road = |points: serde_json::Value, deck: serde_json::Value| {
        let mut road = json!({"op":"road","id":"span","points":points});
        if !deck.is_null() {
            road["deck"] = deck;
        }
        road
    };
    focus(&mut s, [136, -48]);
    let before = flow(&mut s);
    let line = json!([[136, -45], [136, -66], [127, -72]]);
    let timber = json!({"kit":"timber"});
    // A lane as close to the slope beside the pass as its width allows still
    // stands there when the bridge judges every road again.
    let lane = |x: f64| json!({"op":"road","id":"lane","width":1.2,"points":[[x,0],[x,3]]});
    run(&mut s, lane(9.5)).unwrap_err();
    run(&mut s, lane(9.2)).unwrap();
    // Water needs a crossing, and a crossing needs both banks.
    run(&mut s, road(line.clone(), json!(null))).unwrap_err();
    run(
        &mut s,
        road(json!([[136, -45], [136, -55]]), timber.clone()),
    )
    .unwrap_err();
    // Nor may it stand in another crossing, along it or half beside it:
    // closing one road would leave the same bridge open on the other.
    for along in [
        json!([[136, -45], [127, -45], [127, -79]]),
        json!([[136, -46], [128, -46], [128, -72]]),
    ] {
        for deck in [json!({}), timber.clone()] {
            let twin = run(&mut s, road(along.clone(), deck)).unwrap_err();
            assert!(twin.contains("in the deck of road bridge"), "{twin}");
        }
    }
    // The road turns too soon after the water for the arch, which would leave
    // its last leg too steep to walk. The best fit is then the timber deck.
    let short = json!([[136, -45], [136, -60.7], [127, -72]]);
    run(&mut s, road(short.clone(), json!({"kit":"arch"}))).unwrap_err();
    run(&mut s, road(short, json!({}))).unwrap();
    let Some(crate::Road::Native { deck, .. }) = s.navigation().unwrap().layout().remove("span")
    else {
        unreachable!()
    };
    assert_eq!(deck.unwrap().kit, "timber");
    run(&mut s, json!({"op":"undo_layout"})).unwrap();
    let supply = json!({"op":"supply","plan":{"crews":[{"home":"plot2","count":1}],
        "stock":[{"site":"plot2","good":"flour","units":1}],
        "requests":[{"from":"plot2","to":"plot3","good":"flour","units":1}]}});
    run(&mut s, road(line, timber)).unwrap();
    run(&mut s, supply).unwrap();
    let laid = s.navigation().unwrap().laid.clone();
    let mid = glam::DVec2::new(136., -55.);
    let deck = laid.decks().iter().find(|d| d.station(mid).is_some());
    let deck = deck.unwrap();
    let side = i32::from(pkg.1.side);
    let ends = [deck.a, deck.b].map(|p| owner(side, p));
    assert_ne!(ends[0], ends[1]);
    // The camera leaves and comes back all the way over, so each region
    // under the deck is evicted and loaded again beneath the carrier.
    let (mut over, mut delivered) = ([false; 2], false);
    for beat in 0..400 {
        focus(&mut s, [[136, -48], [-150, 150]][beat % 2]);
        let t = run(&mut s, json!({"op":"step","ticks":15})).unwrap();
        let at = &t["agents"][0]["position"];
        if let Ok([x, y, z]) = serde_json::from_value::<[f64; 3]>(at.clone())
            && let at = glam::DVec2::new(x, z)
            && let Some(station) = deck.station(at)
        {
            // A body's centre rides 1.12 m over its feet.
            assert!((y - deck.top(station) - 1.12).abs() < 0.01, "{at} {y}");
            let i = ends.iter().position(|&e| e == owner(side, at)).unwrap();
            if !over[i] {
                // Nobody takes the deck up from under a carrier.
                run(&mut s, json!({"op":"undo_layout"})).unwrap_err();
                // The river under it still answers for its flow.
                focus(&mut s, [136, -48]);
                assert_eq!(flow(&mut s), before);
            }
            over[i] = true;
        }
        let census = run(&mut s, json!({"op":"census"})).unwrap();
        delivered = census["supply"]["delivered"] == 1;
        if delivered {
            break;
        }
    }
    assert!(delivered && over == [true; 2], "{over:?}");
    assert!(s.cache.evicted > 0);
    focus(&mut s, [136, -48]);
    assert_eq!(flow(&mut s), before);
}

#[test]
#[cfg(feature = "viewer")]
fn the_river_is_heard_less_from_afar_and_more_where_it_runs_faster() {
    use crate::sound::Levels;
    let valley = |seed, release_lps| {
        Package::with(include_str!("../../../scenes/river.jsonl"), |recipe| {
            recipe.seed = seed;
            recipe.hydrology.as_mut().unwrap().spillway.release_lps = release_lps;
        })
    };
    let heard = |pkg: &Package, ears: &[DVec3]| {
        let (store, _) = crate::regions::storage::Store::open(&pkg.0).unwrap();
        let water = store.overview().unwrap().water;
        let level = |&ear| Levels::at(ear, &water, 1.).report()["river"].unwrap();
        ears.iter().map(level).collect::<Vec<f32>>()
    };
    for seed in [73, 26] {
        // From just over the bridge up to where the whole valley shows.
        let ears = [5., 20., 80., 240.].map(|up| DVec3::new(126., up, -69.));
        let full = heard(&valley(seed, 1450), &ears);
        assert!(full.is_sorted_by(|a, b| *a > b + 0.5), "{seed}: {full:?}");
        assert!(
            (-40.0..-5.).contains(&full[0]) && full[3] > -70.,
            "{full:?}"
        );
        // The same bed with a third of the water, which runs slower.
        let low = heard(&valley(seed, 480), &ears);
        for (low, full) in low.iter().zip(&full) {
            assert!((2.0..12.).contains(&(full - low)), "{seed}: {low} {full}");
        }
    }
}

/// How someone standing at `from` sees a body at `to`, by the clock and the
/// weather as they are.
fn look(s: &mut Stream, from: [f64; 2], to: [f64; 2]) -> (Look, Option<String>) {
    let anyone = Viewer::Tower("watch".into());
    let mut question = (s.cache)
        .sight_question(&anyone, Some((to.into(), None)))
        .unwrap()
        .unwrap();
    question.viewer = Viewer::Person("plot1.1".parse().unwrap());
    question.feet = Some(from.into());
    let answer = s.cache.ask_sight(question).unwrap().recv().unwrap();
    let point = answer.unwrap().unwrap().point.unwrap();
    (point.look, point.behind.map(|b| b.id))
}

#[test]
fn a_palisade_hides_the_ground_behind_it_until_it_is_breached() {
    let pkg = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line| {
        s.execute(serde_json::from_value(line).unwrap()).unwrap();
    };
    let hidden = (Look::Hidden, Some("watch2-b3".to_string()));
    // Along the seam at z = 0, and past the slits between the stakes.
    for z in [-0.5, 0., 0.5] {
        assert_eq!(look(&mut s, [112., 0.], [125., z]), hidden);
    }
    run(
        &mut s,
        json!({"op":"break","id":"watch2-b3","part":"stakes"}),
    );
    assert_eq!(look(&mut s, [112., 0.], [125., 0.]).0, Look::Seen);
    run(&mut s, json!({"op":"undo_layout"}));
    assert_eq!(look(&mut s, [112., 0.], [125., 0.]), hidden);
}

#[test]
fn a_bridge_is_seen_at_night_by_its_lamps() {
    let pkg = Package::with(include_str!("../../../scenes/river.jsonl"), |_| {});
    let mut s = pkg.stream();
    let mut at = |minute, lamps| {
        for line in [
            json!({"op":"set_time","minute":minute}),
            json!({"op":"hold","quantity":"cloud","value":60}),
            json!({"op":"hold","quantity":"lamps","value":lamps}),
        ] {
            s.execute(serde_json::from_value(line).unwrap()).unwrap();
        }
        look(&mut s, [136., -12.], [133., -48.]).0
    };
    let noon = at(720, json!(0));
    assert_eq!(noon, Look::Seen);
    assert_eq!(at(1320, json!(0)), Look::Dark);
    assert_eq!(at(1320, json!(null)), Look::Seen);
}
