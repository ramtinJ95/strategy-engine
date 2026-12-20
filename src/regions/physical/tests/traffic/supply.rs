use super::*;

fn supply() -> Value {
    serde_json::from_str(
        include_str!("../../../../../tests/terrain/pass-supply.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap()
}

fn step(s: &mut Stream, r: &mut Session, ticks: u32) {
    same(s, r, json!({"op":"step","ticks":ticks})).unwrap();
}

#[test]
fn opposing_crews_credit_only_at_the_far_door() {
    for source in [RANGE, HIGHLANDS] {
        let pkg = Package::new(source);
        let mut r = pkg.resident();
        let mut s = pkg.stream();
        same(&mut s, &mut r, supply()).unwrap();
        assert_eq!(s.cache.worker.stats.forecast.profiles, 4);
        for tick in 0..=2164 {
            if tick > 0 {
                step(&mut s, &mut r, 1);
            }
            if matches!(tick, 0 | 270 | 539..=541 | 560 | 561 | 1080 | 1081 | 2164) {
                for cmd in [
                    json!({"op":"census"}),
                    json!({"op":"resident","id":0}),
                    json!({"op":"resident","id":1}),
                    json!({"op":"custody_trace","since":0}),
                ] {
                    same(&mut s, &mut r, cmd).unwrap();
                }
            }

            let t = s.cache.traffic().unwrap();
            assert_eq!(t.tick, tick);
            let stock = t.supply.as_ref().unwrap();
            // The first walker crosses both seams at 270, but the
            // destination cannot spend the ore until hand-off at 540.
            if tick == 270 {
                assert_eq!(
                    t.agents[0].position.unwrap().to_array(),
                    [0., 1.1200000071525573, 0.]
                );
                let totals = t.census().supply.unwrap();
                assert_eq!(
                    (totals.yielding_crews, totals.carried, totals.reserved),
                    (1, 1, 1)
                );
            }
            assert_eq!(stock.requests[0].delivered, u32::from(tick >= 540));
            assert_eq!(stock.requests[1].delivered, u32::from(tick >= 1081));
            assert_eq!(stock.stock[0].units, 0);
            assert_eq!(stock.stock[1].units, u32::from(tick == 540));
            assert_eq!(stock.stock[3].units, u32::from(tick >= 1081));
            assert_eq!(stock.stock[4].units, u32::from(tick >= 561));
            assert_eq!(
                stock.production[0].due,
                (541..561).contains(&tick).then_some(561)
            );
        }
        let t = s.cache.traffic().unwrap();
        assert_eq!(t.status, TrafficStatus::Complete);
        let trace = json!(t.custody_trace(Some(0), None).unwrap());
        assert_eq!(trace["active"], json!([]));
        let stages: Vec<_> = trace["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| json!([e["tick"], e["resident"], e["stage"]]))
            .collect();
        assert_eq!(
            json!(stages),
            json!([
                [0, 0, "reserved"],
                [0, 1, "reserved"],
                [0, 0, "carried"],
                [540, 0, "at_destination"],
                [540, 0, "delivered"],
                [541, 1, "carried"],
                [1081, 1, "at_destination"],
                [1081, 1, "delivered"]
            ])
        );
        same(&mut s, &mut r, json!({"op":"supply_plan"})).unwrap();
        let mut unguarded = supply();
        unguarded["plan"]["right_of_way"] = json!(false);
        same(&mut s, &mut r, unguarded).unwrap();
        step(&mut s, &mut r, 1000);
        let t = s.cache.traffic().unwrap();
        assert_eq!((t.tick, t.status), (258, TrafficStatus::Stalled));
        assert_eq!(s.cache.worker.requests, 0);
    }
}

#[test]
fn cargo_and_grants_survive_eviction_and_reload() {
    let pkg = Package::new(RANGE);
    let baseline = Package::new(RANGE);
    let mut r = pkg.resident();
    let mut s = pkg.stream();
    let mut control = baseline.stream();
    compare_view(&mut s, &mut control, Some([0., 0.]));
    same(&mut s, &mut r, supply()).unwrap();
    // Force presentation eviction while both a carried and a queued
    // ticket exist, then reload at hand-off. Also churn the CPU cache.
    for (ticks, at) in [(270, 180.), (270, 0.), (1, -180.), (540, 0.), (1083, 180.)] {
        step(&mut s, &mut r, ticks);
        compare_view(&mut s, &mut control, Some([at, at]));
        for p in [[180., 180.], [-180., -180.], [0., 0.]] {
            probe(&mut s, json!({"kind":"sample","at":p}));
        }
        same(&mut s, &mut r, json!({"op":"custody_trace","since":0})).unwrap();
        same(
            &mut s,
            &mut r,
            json!({"op":"custody_trace","since":1,"limit":2}),
        )
        .unwrap();
        same(&mut s, &mut r, json!({"op":"census"})).unwrap();
    }
    assert!(s.cache.evicted > 0);
    assert_eq!(s.cache.traffic().unwrap().status, TrafficStatus::Complete);
}

// Fingerprint includes the entire plan. Only this oracle materializes
// it, from the package's recipe, keyed roads and every saved site, before
// handing the file over to the exclusive streaming worker.
fn baked_world(pkg: &Package) -> World {
    let (store, header) = Store::open(&pkg.0).unwrap();
    let mut world = header.recipe.build().unwrap();
    world.roads = store
        .navigation(&header)
        .unwrap()
        .unwrap()
        .roads()
        .map(|(id, road)| (id.to_owned(), road.clone()))
        .collect();
    world.sites.clear();
    let cells = i32::from(header.recipe.side) / SIDE;
    for z in 0..cells {
        for x in 0..cells {
            world.sites.extend(store.load([x, z]).unwrap().sites);
        }
    }
    world
}

#[test]
fn supply_sections_and_custody_match_at_one_and_four_workers() {
    // The pool is process-wide. Do not compare worker telemetry or
    // manufacture parallelism by changing the production dispatch rule.
    const CHILD: &str = "STREAM_SUPPLY_WORKERS";
    let Ok(limit) = std::env::var(CHILD) else {
        let run = |n: &str| {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    concat!(
                        module_path!(),
                        "::supply_sections_and_custody_match_at_one_and_four_workers"
                    )
                    .split_once("::")
                    .unwrap()
                    .1,
                    "--nocapture",
                ])
                .env(CHILD, n)
                .env("STRATEGY_WORKERS", n)
                .output()
                .unwrap();
            let stdout = String::from_utf8(out.stdout).unwrap();
            assert!(
                out.status.success(),
                "{stdout}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let stops: Vec<_> = stdout
                .lines()
                .filter_map(|line| line.strip_prefix("SUPPLY "))
                .map(str::to_owned)
                .collect();
            assert_eq!(stops.len(), 6, "{stdout}");
            stops
        };
        assert_eq!(run("1"), run("4"));
        return;
    };
    let pkg = Package::new(RANGE);
    let plan = baked_world(&pkg);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    // Two disjoint streets with 2,048 slots exercise real pool dispatch.
    // The small opposing pair separately exercises contested grants.
    for parallel in [false, true] {
        let mut order = supply();
        let stops = if parallel {
            let p = &mut order["plan"];
            p["crews"] = json!([{"home":"plot1","count":1024},{"home":"plot2","count":1024}]);
            p["requests"][0]["to"] = json!("plot4");
            p["requests"][1]["from"] = json!("plot2");
            p["requests"][1]["to"] = json!("plot3");
            p["stock"][1]["site"] = json!("plot2");
            p["production"][0]["site"] = json!("plot4");
            [90, 180, 361]
        } else {
            [270, 541, 2164]
        };
        same(&mut s, &mut r, order).unwrap();
        let mut before = 0;
        for stop in stops {
            step(&mut s, &mut r, stop - before);
            before = stop;
            same(&mut s, &mut r, json!({"op":"custody_trace","since":0})).unwrap();
            let t = s.cache.traffic().unwrap();
            assert_eq!(t.tick, u64::from(stop));
            if parallel {
                let c = t.census();
                assert_eq!((c.districts, c.worker_limit), (2, limit.parse().unwrap()));
            }
            let fp = t.fingerprint(&plan);
            assert_eq!(fp.sections.len(), 9);
            let got = crate::Reply::Fingerprint(fp);
            let want = r.execute(Command::Fingerprint {}).unwrap();
            assert_eq!(
                serde_json::to_vec(&got).unwrap(),
                serde_json::to_vec(&want).unwrap()
            );
            let trace = t.custody_trace(Some(0), None).unwrap();
            println!("\nSUPPLY {}", json!([got, trace]));
        }
    }
}
