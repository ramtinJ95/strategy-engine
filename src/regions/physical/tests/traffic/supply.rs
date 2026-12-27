use super::*;
use crate::traffic::haul::Now;

fn supply() -> Value {
    serde_json::from_str(
        include_str!("../../../../../tests/terrain/pass-supply.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap()
}

/// The same, with so many bars asked for where they are made.
fn supply_of_bars(keeps: u32) -> Value {
    let mut trial = supply();
    trial["plan"]["needs"] = json!([
        {"site":"plot2","good":"bar","schedule":{"units":1,"ticks":100_000},"keeps":keeps}
    ]);
    trial
}

/// Plot 2 as a mill: nobody lives there, so that it uses its bars up itself.
fn plot2_mills(pkg: &Package) {
    let mill = "UPDATE sites SET plan=json_set(plan,'$.role','mill') WHERE id='plot2'";
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    db.execute(mill, []).unwrap();
}

/// Who has a seat of the delivery.
fn who(s: &mut Stream, seat: usize) -> crate::PersonId {
    let t = s.cache.traffic().unwrap();
    t.agents[seat].person.clone().expect("a crew of people")
}

/// The seats of a delivery, which come before whoever is on no crew.
fn crews(t: &crate::traffic::Traffic) -> usize {
    t.agents.iter().filter(|a| a.lane.is_some()).count()
}

fn step(s: &mut Stream, r: &mut Session, ticks: u32) {
    same(s, r, json!({"op":"step","ticks":ticks})).unwrap();
}

#[test]
fn a_closed_gate_cuts_only_the_road_under_its_leaves() {
    let mut scene: Value = serde_json::from_str(RIVER).unwrap();
    // One line, two openings: watch-gate1 spans the pass, watch-gate2 no road.
    scene["recipe"]["walls"] =
        json!([{"points":[[-8, 0], [4, 0], [8, 0]],"openings":[[0, 0], [-6, 0]]}]);
    let pkg = Package::new(&scene.to_string());
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    let gate = |id, action| json!({"op":"gate_closure","id":id,"action":action});
    let route = |to| json!({"op":"route","from":"plot1","to":to});
    same(&mut s, &mut r, supply()).unwrap();
    step(&mut s, &mut r, 120);
    same(&mut s, &mut r, gate("watch-gate2", "close")).unwrap();
    // Only a streamed crew leaves the road for it, and comes back.
    let Reply::GateClosure(shut) = s.execute(action(gate("watch-gate1", "close"))).unwrap() else {
        unreachable!()
    };
    assert_eq!((shut.rerouted.len(), shut.stranded.len()), (2, 0));
    s.execute(action(gate("watch-gate1", "open"))).unwrap();
    let nav = s.navigation().unwrap();
    assert!(
        nav.passages["watch-gate2"].gate_closed() && !nav.passages["watch-gate1"].gate_closed()
    );
    step(&mut s, &mut r, 1400);
    same(&mut s, &mut r, json!({"op":"custody_trace"})).unwrap();
    assert_eq!(
        s.cache
            .traffic()
            .unwrap()
            .census()
            .supply
            .unwrap()
            .delivered,
        2
    );
    same(&mut s, &mut r, json!({"op":"clear_motion"})).unwrap();
    same(&mut s, &mut r, gate("watch-gate1", "close")).unwrap();
    assert!(
        s.navigation()
            .unwrap()
            .passages
            .values()
            .all(|gate| gate.gate_closed())
    );
    same(&mut s, &mut r, route("plot2")).unwrap_err();
    same(&mut s, &mut r, route("plot4")).unwrap();
    same(&mut s, &mut r, gate("watch-gate1", "open")).unwrap();
    same(&mut s, &mut r, route("plot2")).unwrap();

    // A day that starts with the gate shut brings its bread all the same.
    let pkg = river_valley();
    let mut s = pkg.stream();
    for line in [gate("watch-gate1", "close"), json!({"op":"start_work"})] {
        s.execute(action(line)).unwrap();
    }
    step_until(&mut s, |t| {
        let board = t.supply.as_ref().unwrap();
        let house = |to: &str| board.needs.iter().any(|n| n.site == to);
        (board.requests.iter())
            .any(|r| r.demand.good == "bread" && house(&r.demand.to) && r.delivered > 0)
    });
}

#[test]
fn baked_openings_are_a_typed_fact_and_bake_open() {
    let mut scene: Value = serde_json::from_str(RIVER).unwrap();
    scene["recipe"]["walls"] = json!([{"points":[[-8, 0], [4, 0], [8, 0]],"openings":[[0, 0]]}]);
    let pkg = Package::new(&scene.to_string());
    let plan = |from: &str, to: &str| {
        rusqlite::Connection::open(&pkg.0)
            .unwrap()
            .execute(
                "UPDATE sites SET plan=replace(plan,?1,?2) WHERE id='watch-gate1'",
                [from, to],
            )
            .unwrap();
    };
    // The opening table, not the spelling of the plan, names a gate.
    plan(r#""opening""#, r#""\u006fpening""#);
    let (mut s, mut r) = (pkg.stream(), pkg.resident());
    let close = json!({"op":"gate_closure","id":"watch-gate1","action":"close"});
    same(&mut s, &mut r, close).unwrap();
    drop(s);
    // A closed pose is session state; a bake that claims one is refused.
    plan(r#""kit":"#, r#""closed":true,"kit":"#);
    assert!(Stream::open_with_navigation(&pkg.0).is_err());
}

#[test]
#[cfg(feature = "viewer")]
fn live_delivery_stops_at_a_saved_closed_door() {
    let pkg = Package::new(HIGHLANDS);
    pkg.stream()
        .execute(Action::Save {
            changes: vec![Change::Door {
                id: "plot2".into(),
                angle: 0.,
            }],
        })
        .unwrap();
    let mut live =
        crate::regions::view::Live::new(crate::regions::Cache::open(&pkg.0, None).unwrap());
    live.execute(action(supply())).unwrap();
    live.stage(std::time::Instant::now() + std::time::Duration::from_secs(10))
        .unwrap();
    live.execute(Action::Step { ticks: 1200 }).unwrap();
    let t = live.cache.delivery().unwrap();
    assert_eq!(t.status, TrafficStatus::Stalled);
    assert_eq!(t.first_blocker().unwrap().site, "plot2");
    assert_eq!(t.census().supply.unwrap().delivered, 0);
}

#[test]
fn live_pass_edits_match_resident_admission_and_custody() {
    // The west road below runs where the mill's wing stands.
    let pkg = Package::with(RIVER, |recipe| recipe.wings = 0);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    let road = json!({"op":"road","id":"west","points":[[0,-6],[0,-3.5],[-3.4,-1.2],[-3.4,1.2],[0,3.5],[0,6]]});
    let closure = |id, action| json!({"op":"road_closure","id":id,"action":action});
    // Change the layout during play. The resident control starts on the
    // finished layout because a resident pavement edit clears its trial.
    r.execute(serde_json::from_value(road.clone()).unwrap())
        .unwrap();
    s.execute(action(supply())).unwrap();
    s.execute(action(json!({"op":"step","ticks":120}))).unwrap();
    s.execute(action(road)).unwrap();
    r.execute(serde_json::from_value(supply()).unwrap())
        .unwrap();
    r.execute(Command::Step { ticks: 120 }).unwrap();
    same(&mut s, &mut r, closure("pass", "close")).unwrap();
    step(&mut s, &mut r, 220);
    same(&mut s, &mut r, closure("pass", "open")).unwrap();
    step(&mut s, &mut r, 1200);
    same(&mut s, &mut r, json!({"op":"custody_trace"})).unwrap();

    // Dispatch with the long way already in force. Reopening must
    // replan empty returns, not just trips present at the previous edit.
    same(&mut s, &mut r, json!({"op":"clear_motion"})).unwrap();
    // Those of the stream walk home first, or they would come from there.
    s.execute(action(json!({"op":"step","ticks":3600})))
        .unwrap();
    same(&mut s, &mut r, closure("pass", "close")).unwrap();
    same(&mut s, &mut r, supply()).unwrap();
    step(&mut s, &mut r, 340);
    let at = s.cache.traffic().unwrap().agents[0].position.unwrap();
    assert!(at.x < -3.);
    let parcel = crate::Site::new([at.x, at.z], [5., 5.], None);
    same(&mut s, &mut r, closure("pass", "open")).unwrap();
    // The carrier is still on the old detour even though the next trip
    // has switched to the pass. Only the unfinished leg reserves ground.
    let traffic = s.cache.traffic().unwrap();
    assert!(traffic.check_retained_paths(parcel.padded(0.)).is_err());
    step(&mut s, &mut r, 2200);
    let traffic = s.cache.traffic().unwrap();
    traffic.check_retained_paths(parcel.padded(0.)).unwrap();
    assert_eq!(traffic.status, TrafficStatus::Complete);
    same(&mut s, &mut r, closure("west", "close")).unwrap();
    assert_eq!(s.navigation().unwrap().closed.as_deref(), Some("west"));
    same(&mut s, &mut r, closure("west", "open")).unwrap();
}

#[test]
fn a_busy_door_keeps_its_inverse_until_the_load_is_safe() {
    let pkg = Package::new(RIVER);
    let mut s = pkg.stream();
    let role = |role| json!({"op":"refit_site","id":"plot3","role":role});
    s.execute(action(role("store"))).unwrap();
    let old = s.navigation().unwrap().paths["plot3"].line;
    s.execute(action(
        json!({"op":"refit_site","id":"plot3","door":"south"}),
    ))
    .unwrap();
    let fitted = s.navigation().unwrap().paths["plot3"].line;
    assert_ne!(old, fitted);
    s.execute(action(supply())).unwrap();
    s.execute(Action::Step { ticks: 48 }).unwrap();
    assert!(s.cache.traffic().unwrap().site_in_use("plot3"));
    assert!(s.execute(Action::UndoLayout {}).is_err());
    assert_eq!(s.navigation().unwrap().paths["plot3"].line, fitted);
    s.execute(Action::Step { ticks: 3600 }).unwrap();
    s.execute(Action::UndoLayout {}).unwrap();
    assert_eq!(s.navigation().unwrap().paths["plot3"].line, old);
    let t = s.cache.traffic().unwrap();
    assert!(t.status == TrafficStatus::Complete && t.census().supply.unwrap().delivered == 2);

    // The plan still counts on the store, so its role stays, by either way.
    assert!(s.execute(action(role("house"))).is_err());
    assert!(s.execute(Action::UndoLayout {}).is_err());
    s.execute(action(json!({"op":"clear_motion"}))).unwrap();
    s.execute(Action::UndoLayout {}).unwrap();
}

#[test]
fn a_preview_rolls_back_and_commit_checks_the_door_again() {
    let pkg = Package::new(RIVER);
    let mut s = pkg.stream();
    let old = s.navigation().unwrap().paths["plot3"].line;
    let preview = json!({"op":"preview_site","edit":{
        "op":"refit_site","id":"plot3","door":"south","role":"store"
    }});
    let Reply::SitePreview(clear) = s.execute(action(preview.clone())).unwrap() else {
        unreachable!()
    };
    assert!(clear.refusal.is_none());
    assert_eq!(clear.loaded.unwrap().status, crate::MotionStatus::Arrived);
    assert_ne!(clear.path[0], old.0);
    assert_eq!(s.navigation().unwrap().paths["plot3"].line, old);

    s.execute(Action::Save {
        changes: vec![Change::Door {
            id: "plot3".into(),
            angle: 0.,
        }],
    })
    .unwrap();
    let Reply::SitePreview(blocked) = s.execute(action(preview)).unwrap() else {
        unreachable!()
    };
    assert!(blocked.refusal.is_some());
    let crate::MotionStatus::Blocked { hit } = blocked.loaded.unwrap().status else {
        panic!("loaded carrier passed through the closed door")
    };
    assert_eq!(hit.part, crate::Part::Door);
    assert!(s.execute(clear.edit.into()).is_err());
    assert_eq!(s.navigation().unwrap().paths["plot3"].line, old);
}

#[test]
fn a_refit_reserves_the_new_wheel_before_publishing_the_door() {
    let pkg = Package::new(RIVER);
    let mut s = pkg.stream();
    let mut plan = pkg.resident().world.sites["plot3"].plan.clone();
    let neighbour = plan.center + glam::DVec2::Y * 8.5;
    s.execute(action(
        json!({"op":"place_site","id":"shed","center":neighbour,"role":"house"}),
    ))
    .unwrap();

    // The bakery clears the shed; an east-facing watermill puts its wheel
    // in the gap. A refused refit must leave the original entrance in use.
    let mill = json!({"op":"refit_site","id":"plot3","door":"east","role":"watermill"});
    assert!(s.execute(action(mill.clone())).is_err());
    assert_eq!(
        s.navigation().unwrap().paths["plot3"].line,
        plan.entrance().unwrap()
    );

    // Shrinking and changing the shell together needs no intermediate plot.
    let mut compact = mill;
    compact["size"] = json!([4, 4]);
    let Reply::SiteRefitted(fit) = s.execute(action(compact)).unwrap() else {
        unreachable!()
    };
    assert_eq!(fit.shell, crate::kit::shape("watermill"));
    plan.size = glam::DVec2::splat(4.);
    plan.door = Some(crate::Side::East);
    assert_eq!(
        s.navigation().unwrap().paths["plot3"].line,
        plan.entrance().unwrap()
    );
}

#[test]
fn a_store_refit_reserves_the_canopy_in_front_of_the_door() {
    let pkg = Package::new(RIVER);
    let mut s = pkg.stream();
    s.execute(action(json!({"op":"focus","at":[5, -7]})))
        .unwrap();
    let plan = |s: &mut Stream| {
        s.execute(Action::Settle {}).unwrap();
        let Reply::Regions {
            sites: Some(mut sites),
            ..
        } = s.execute(Action::Inspect {}).unwrap()
        else {
            unreachable!()
        };
        sites.remove("plot1").unwrap()
    };
    let walls = |s: &mut Stream| {
        let site = plan(s);
        let wings = site.construction.unwrap().wings;
        (wings.iter())
            .map(|w| crate::Side::facing(w.side().normal(site.door.unwrap())))
            .collect::<Vec<_>>()
    };
    // The store's wing stands on its north wall. Turning the door keeps
    // it there.
    assert_eq!(walls(&mut s), [crate::Side::North]);
    for door in ["south", "west"] {
        let turn = json!({"op":"refit_site","id":"plot1","door":door});
        s.execute(action(turn)).unwrap();
        assert_eq!(walls(&mut s), [crate::Side::North], "{door}");
    }
    // A refit reports the body's size, which it sets: sending that back
    // changes nothing and keeps the wing.
    let small = json!({"op":"refit_site","id":"plot1","size":[5, 4]});
    let Reply::SiteRefitted(fit) = s.execute(action(small)).unwrap() else {
        unreachable!()
    };
    assert_eq!(fit.size, [5., 4.]);
    let json = |site| serde_json::to_string(&site).unwrap();
    let before = json(plan(&mut s));
    let again = json!({"op":"refit_site","id":"plot1","size":fit.size});
    s.execute(action(again)).unwrap();
    assert_eq!(json(plan(&mut s)), before);
    assert_eq!(walls(&mut s), [crate::Side::North]);
    // The bakery walls fit here, but the loading canopy would reach
    // into the pass. Turning the door away makes room for it. The wing
    // no longer fits under the wider bakery's eaves and comes off, as the
    // reply says.
    let wide = json!({"op":"refit_site","id":"plot1","role":"bakery","size":[6,5]});
    let Reply::SiteRefitted(fit) = s.execute(action(wide)).unwrap() else {
        unreachable!()
    };
    assert_eq!(fit.wings_removed, [crate::Side::North]);
    let mut store = json!({"op":"refit_site","id":"plot1","role":"store"});
    assert!(s.execute(action(store.clone())).is_err());
    store["door"] = json!("north");
    s.execute(action(store)).unwrap();
    let (door, outside) = s.navigation().unwrap().paths["plot1"].line;
    assert!(door.distance(outside) > crate::Site::LOADING_REACH);
}

#[test]
fn a_new_house_cannot_take_an_island_or_an_occupied_plot() {
    let pkg = Package::new(RIVER);
    let mut stream = pkg.stream();
    let mut resident = pkg.resident();
    let site = &resident.world.sites["plot4"];
    let place = json!({"op":"place_site","id":"house","role":"house","center":site.center});
    assert!(stream.execute(action(place.clone())).is_err());
    let (door, outside) = site.entrance().unwrap();
    let forward = (outside - door).normalize();
    let mid = door + forward * 1.3;
    let across = forward.perp() * 0.5;
    let vacate = json!({"op":"vacate_site","id":"plot4"});
    stream.execute(action(vacate)).unwrap();
    resident.world.remove("plot4").unwrap();
    // An unconnected stroke in front of the former door must not become
    // the new house's only way out, even before anyone has orders.
    let road = json!({"op":"road","id":"stub","points":[mid-across,mid+across]});
    stream.execute(action(road)).unwrap();
    assert!(stream.execute(action(place)).is_err());
    assert!(!stream.navigation().unwrap().paths.contains_key("house"));
    same(
        &mut stream,
        &mut resident,
        json!({"op":"route","from":"plot1","to":"plot2"}),
    )
    .unwrap();
}

#[test]
fn moving_an_idle_door_keeps_the_load_and_rolls_back_an_island() {
    let pkg = Package::new(RIVER);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    let mut order = supply();
    for field in ["crews", "stock", "requests"] {
        order["plan"][field].as_array_mut().unwrap().truncate(1);
    }
    same(&mut s, &mut r, order).unwrap();
    step(&mut s, &mut r, 48);
    let move_to = |id, x, z| action(json!({"op":"move_site","id":id,"center":[x,z]}));
    assert!(s.execute(move_to("plot2", -5, 12)).is_err());
    assert!(s.execute(move_to("plot3", -5, 6)).is_err());
    // Queue the old owner for publication immediately before the move.
    s.execute(Action::Focus {
        at: [5., 6.],
        pins: vec![],
    })
    .unwrap();
    s.execute(move_to("plot3", 5, 12)).unwrap();
    s.execute(action(
        json!({"op":"road","id":"stub","points":[[1,14],[1,16]]}),
    ))
    .unwrap();
    assert!(s.execute(move_to("plot3", 5, 15)).is_err());
    s.execute(Action::Settle {}).unwrap();
    let Reply::Regions {
        sites: Some(sites), ..
    } = s.execute(Action::Inspect {}).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(sites["plot3"].center.y, 12.);
    same(&mut s, &mut r, json!({"op":"custody_trace"})).unwrap();
    step(&mut s, &mut r, 1500);
    assert_eq!(s.cache.traffic().unwrap().status, TrafficStatus::Complete);

    // Check both the connector and the collision model after the refused second move.
    let mut site = r.world.sites["plot3"].plan.clone();
    site.center.y = 12.;
    r.world.place("plot3".into(), site).unwrap();
    same(
        &mut s,
        &mut r,
        json!({"op":"forecast","route":{"path":"plot3"},"width":0.8,"height":1.8,"speed":2}),
    )
    .unwrap();
}

// Use the open frontage for both spur tests. On the river pass the x=1
// stroke hits the canopy setback before the connectivity check can run.
#[test]
fn detached_spur_cannot_take_an_idle_door() {
    let pkg = Package::new(HIGHLANDS);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    let spur = json!({"op":"road","id":"spur","points":[[1,-7],[1,-5]]});
    assert!(s.execute(action(spur)).is_err());
    same(&mut s, &mut r, supply()).unwrap();
    step(&mut s, &mut r, 2200);
    assert_eq!(s.cache.traffic().unwrap().status, TrafficStatus::Complete);
}

#[test]
fn a_new_approach_must_keep_the_active_load_connected() {
    let pkg = Package::new(HIGHLANDS);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    same(&mut s, &mut r, supply()).unwrap();
    step(&mut s, &mut r, 40);
    // The isolated stroke attracts plot1's door but strands its grain.
    let island = json!({"op":"road","id":"spur","points":[[1,-7],[1,-5]]});
    let why = s.execute(action(island)).unwrap_err();
    assert!(why.contains("plot1"), "{why}");
    same(
        &mut s,
        &mut r,
        json!({"op":"route","from":"plot1","to":"plot2"}),
    )
    .unwrap();
    step(&mut s, &mut r, 1);

    // Reuse the refused ID with an actual junction. This time it diverts
    // the loaded carrier and shortens the connector without a closure.
    let link = json!({"op":"road","id":"spur","points":[[1,-6],[1,-3],[0,-3]]});
    let Reply::Road(yes) = s.execute(action(link.clone())).unwrap() else {
        unreachable!()
    };
    assert_eq!(yes.rerouted[0].ids, [0]);
    r.execute(serde_json::from_value(link).unwrap()).unwrap();
    same(
        &mut s,
        &mut r,
        json!({"op":"route","from":"plot1","to":"plot2"}),
    )
    .unwrap();
    s.execute(Action::Step { ticks: 99 }).unwrap();
    assert_eq!(s.cache.traffic().unwrap().agents[0].position.unwrap().x, 1.);
}

#[test]
fn opposing_crews_credit_only_at_the_far_door() {
    for source in [RANGE, HIGHLANDS] {
        let pkg = Package::new(source);
        plot2_mills(&pkg);
        let mut r = pkg.resident();
        let mut s = pkg.stream();
        same(&mut s, &mut r, supply_of_bars(1)).unwrap();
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
                stock.production[0].due(),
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
        assert_eq!(t.status, TrafficStatus::Stalled);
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
        let (one, four) = std::thread::scope(|s| {
            let four = s.spawn(|| run("4"));
            (run("1"), four.join().unwrap())
        });
        assert_eq!(one, four);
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
            // Nobody but the crews, who live nowhere.
            let mut t = t.clone();
            let (status, mut board) = (t.status, t.supply.clone());
            let crews = crew(&t);
            let crew_set: std::collections::HashSet<&crate::PersonId> = crews.iter().collect();
            let trace = serde_json::to_value(t.custody_trace(Some(0), None).unwrap()).unwrap();
            let all = board.as_mut().unwrap();
            // What the crews eat is in one only. Sites come before people.
            let own = |e: &crate::traffic::needs::Eater| {
                e.person.as_ref().is_none_or(|p| !crew_set.contains(p))
            };
            (all.misses).retain(|m| m.by.is_none_or(|id| own(&all.eaters[id])));
            if all.misses.is_empty() {
                all.misses_dropped = 0;
            }
            all.eaters.retain(own);
            t.settle_in(Default::default(), None, None, |_| None, |_| false);
            (t.status, t.supply) = (status, board);
            let mut bare = t.clone();
            bare.agents.iter_mut().for_each(|a| a.person = None);
            let fp = bare.fingerprint(&plan);
            assert_eq!(fp.sections.len(), 9);
            // Who they are adds its own section and moves no other.
            let mut named = t.fingerprint(&plan).sections;
            assert!(named.remove("people").is_some() && named == fp.sections);
            let got = crate::Reply::Fingerprint(fp);
            let want = r.execute(Command::Fingerprint {}).unwrap();
            assert_eq!(
                serde_json::to_vec(&got).unwrap(),
                serde_json::to_vec(&want).unwrap()
            );
            println!("\nSUPPLY {}", json!([got, trace]));
        }
    }
}

fn independent_station() -> Value {
    // All freight stays north of the seam. The mill is south at plot2.
    let mut trial = supply_of_bars(1);
    let p = &mut trial["plan"];
    p["crews"] = json!([{"home":"plot1","count":1}]);
    p["requests"] = json!([{"from":"plot1","to":"plot4","good":"ore","units":1}]);
    p["stock"][1]["site"] = json!("plot2");
    p["stock"][1]["good"] = json!("ore");
    trial
}

#[test]
fn station_across_the_seam_is_read_from_its_centre_page() {
    // A mill with local stock needs no haul path. Its centre is in [3,4],
    // but its east door at x=1.5 opens into [4,4]. Keep both in the cover.
    let pkg = Package::new(RANGE);
    rusqlite::Connection::open(&pkg.0)
        .unwrap()
        .execute_batch(
            "
        UPDATE sites SET plan=json_set(plan,'$.center',json('[-1,30]')) WHERE id='plot2';
        UPDATE nav_cover SET x1=4 WHERE id='plot2';
        UPDATE navigation SET points=points-3;
        UPDATE routes SET paths=json_remove(paths,'$[1]');
        UPDATE nav_lines SET vertices=0,points=x'' WHERE id='plot2';",
        )
        .unwrap();
    let mut s = pkg.stream();
    let mill = &s.navigation().unwrap().paths["plot2"];
    assert_eq!(mill.owner, [3, 4]);
    assert_eq!(mill.line.0.to_array(), [1.5, 30.]);
    s.execute(action(independent_station())).unwrap();
    s.execute(Action::Step { ticks: 21 }).unwrap();
    assert_eq!(
        s.cache.traffic().unwrap().census().supply.unwrap().produced,
        1
    );
}

#[test]
fn station_owner_is_guarded_even_off_the_haul_route() {
    let mut trial = independent_station();
    let edit = || Action::Save {
        changes: vec![Change::Door {
            id: "plot2".into(),
            angle: 45.,
        }],
    };
    let pkg = Package::new(RANGE);
    plot2_mills(&pkg);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    same(&mut s, &mut r, trial.clone()).unwrap();
    step(&mut s, &mut r, 10);
    // The setup finished before this edit. The rejection covers even
    // the last independent machine, not just the first outbound leg.
    assert_eq!(
        s.execute(edit()).unwrap_err(),
        "cannot save a region used by the active walk"
    );
    assert_eq!(s.cache.revision, 0);
    s.execute(Action::Save {
        changes: vec![Change::Prop {
            id: "tree108".into(),
            removed: true,
        }],
    })
    .unwrap();
    assert_eq!(s.cache.revision, 1);
    let Action::Supply { plan } = action(trial.clone()) else {
        unreachable!()
    };
    assert_eq!(
        s.cache
            .worker
            .prepare(
                0,
                Request::Supply(plan, Default::default(), Default::default())
            )
            .unwrap_err(),
        "stale physical read"
    );
    assert_eq!(s.cache.worker.stats.forecast.visits, 0);
    step(&mut s, &mut r, 400);
    same(&mut s, &mut r, json!({"op":"supply_plan"})).unwrap();
    let t = s.cache.traffic().unwrap();
    assert_eq!(t.census().supply.unwrap().produced, 1);
    // Removing only the station releases its dependency.
    trial["plan"]["production"] = json!([]);
    trial["plan"]["needs"] = json!([]);
    trial["plan"]["stock"].as_array_mut().unwrap().pop();
    same(&mut s, &mut r, trial).unwrap();
    s.execute(edit()).unwrap();
}

#[test]
fn refused_plans_leave_claims_and_custody_intact() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    // Restock and reorder require an active supply and leave a solo walk intact.
    let walk = json!({"op":"travel","route":{"between":{"from":"plot1","to":"plot2"}},
                      "speed":2,"width":0.6,"height":1.8});
    same(&mut s, &mut r, walk).unwrap();
    step(&mut s, &mut r, 270);
    for cmd in [
        json!({"op":"restock","stock":{"site":"plot1","good":"ore","units":1}}),
        json!({"op":"reorder","request":0,"units":1}),
    ] {
        assert!(same(&mut s, &mut r, cmd).is_err());
    }
    step(&mut s, &mut r, 270);
    let Reply::Motion(end) = s.execute(Action::Step { ticks: 0 }).unwrap() else {
        unreachable!()
    };
    assert!(matches!(end.status, crate::MotionStatus::Arrived));

    // Eight directed demands: each loaded trip and its empty return
    // differ in width, even when another demand reverses the endpoints.
    let mut trial = supply();
    let request =
        |a, b| json!({"from":format!("plot{a}"),"to":format!("plot{b}"),"good":"ore","units":1});
    let p = &mut trial["plan"];
    p["crews"] = (1..=4)
        .map(|a| json!({"home":format!("plot{a}"),"count":1}))
        .collect();
    p["stock"] = json!([]);
    p["requests"] = (1..=4)
        .flat_map(|a| [request(a, a % 4 + 1), request(a, (a + 1) % 4 + 1)])
        .collect();
    same(&mut s, &mut r, trial.clone()).unwrap();
    let cost = s.cache.worker.stats.forecast;
    assert_eq!(cost.profiles, 16);
    let list = trial["plan"]["requests"].as_array_mut().unwrap();
    list.push(request(1, 2));
    same(&mut s, &mut r, trial.clone()).unwrap();
    let shared = s.cache.worker.stats.forecast;
    assert_eq!(
        (shared.profiles, shared.visits, shared.contacts),
        (16, cost.visits, cost.contacts)
    );

    // Invalid supply edits and production targeting a non-building fail cleanly.
    same(&mut s, &mut r, supply()).unwrap();
    step(&mut s, &mut r, 270);
    let mut bad = supply();
    bad["plan"]["production"][0]["site"] = json!("tree108");
    assert!(same(&mut s, &mut r, bad).is_err());
    same(&mut s, &mut r, json!({"op":"custody_trace"})).unwrap();
    step(&mut s, &mut r, 2000);
    same(&mut s, &mut r, json!({"op":"clear_motion"})).unwrap();
}

#[test]
fn repeated_dispatch_and_production_do_not_allocate_or_read_pages() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut order = supply_of_bars(3);
    for slot in 0..2 {
        order["plan"]["requests"][slot]["units"] = json!(3);
        order["plan"]["stock"][slot]["units"] = json!(3);
    }
    order["plan"]["production"][0]["batches"] = json!(3);
    // Nothing brings this, so the record of it wraps too.
    (order["plan"]["needs"].as_array_mut().unwrap())
        .push(json!({"site":"plot4","good":"bread","schedule":{"units":1,"ticks":5}}));
    s.execute(action(order)).unwrap();
    let before = s.cache.worker.stats.reads;
    assert!(before > 0);
    assert_eq!(s.cache.worker.stats.peak_pages, 2);
    assert_eq!(s.cache.traffic().unwrap().census().worker_limit, 1);
    ALLOCATIONS.set(0);
    for tick in 1..=3000 {
        let Reply::Traffic(t) = s.execute(Action::Step { ticks: 1 }).unwrap() else {
            unreachable!()
        };
        assert_eq!(t.tick, tick);
    }
    assert_eq!(s.cache.worker.stats.reads, before);
    assert_eq!(ALLOCATIONS.get(), 0);
    assert_eq!(s.cache.worker.requests, 0);
    let stock = s.cache.traffic().unwrap().census().supply.unwrap();
    assert!(stock.delivered >= 3 && stock.produced >= 2);
    let trace = s
        .cache
        .traffic()
        .unwrap()
        .custody_trace(None, None)
        .unwrap();
    assert!(trace.unmet.len() as u64 + trace.unmet_dropped >= 3000 / 5);
    assert!(trace.unmet_dropped != 0);
}

#[test]
fn a_lack_names_the_order_that_failed_and_a_save_keeps_it() {
    let pkg = Package::with(RIVER, |recipe| recipe.wings = 0);
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let ask =
        |s: &mut Stream, cmd: Value| serde_json::to_value(s.execute(action(cmd)).unwrap()).unwrap();
    let duty = |s: &mut Stream, on: bool| {
        for seat in 0..2 {
            let order = json!({"op":"duty","resident":who(s, seat),"on":on});
            ask(s, order);
        }
    };
    let every = |ticks: u32| json!({"op":"set_need","site":"plot2","good":"bread","schedule":{"units":1,"ticks":ticks}});
    ask(
        &mut s,
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":2}],
            "stock":[{"site":"plot1","good":"bread","units":2},{"site":"plot2","good":"bread","units":1}],
            "requests":[{"from":"plot1","to":"plot2","good":"bread","units":2}],
            "needs":[{"site":"plot2","good":"bread","schedule":{"units":1,"ticks":600}}]}}),
    );
    // One loaf is there; the carriers who should bring more are off the job.
    duty(&mut s, false);
    ask(&mut s, json!({"op":"step","ticks":1200}));
    let trace = ask(&mut s, json!({"op":"custody_trace"}));
    let unmet = trace["unmet"].as_array().unwrap();
    assert_eq!(unmet.len(), 1);
    let miss = &unmet[0];
    assert_eq!(
        (&miss["tick"], &miss["site"], &miss["good"], &miss["order"]),
        (&json!(1200), &json!("plot2"), &json!("bread"), &json!(0))
    );
    assert_eq!(
        (&miss["cause"], &miss["cause_site"]),
        (&json!("no_carrier"), &json!("plot1"))
    );
    // A change goes on with the wait that is left, and an ended need lets go
    // of its building.
    ask(&mut s, json!({"op":"step","ticks":300}));
    ask(&mut s, every(500));
    let mut other = every(500);
    other["site"] = json!("plot3");
    ask(&mut s, other.clone());
    let mut t = s.cache.traffic().unwrap();
    assert!((1501..1800).contains(&t.supply.as_ref().unwrap().needs[0].due));
    assert!(t.references_site("plot3") && t.keeps("plot3").is_ok());
    other["schedule"] = Value::Null;
    ask(&mut s, other);
    t = s.cache.traffic().unwrap();
    assert!(!t.references_site("plot3") && t.references_site("plot2"));
    let saved = told(&mut s);
    ask(&mut s, json!({"op":"save_slot","slot":"hungry"}));

    // Back at work the loaves come, and are eaten until the need ends.
    let rest = |s: &mut Stream| {
        duty(s, true);
        ask(s, json!({"op":"step","ticks":3000}));
        told(s)
    };
    let end = rest(&mut s);
    let used = |s: &mut Stream| {
        let t = s.cache.traffic().unwrap();
        t.supply.as_ref().unwrap().needs[0].used
    };
    assert_eq!(used(&mut s), 3);
    ask(&mut s, json!({"op":"load_slot","slot":"hungry"}));
    assert_eq!(told(&mut s), saved);
    assert_eq!(rest(&mut s), end);
    let mut stop = every(500);
    stop["schedule"] = Value::Null;
    ask(&mut s, stop);
    ask(&mut s, json!({"op":"step","ticks":600}));
    assert_eq!(used(&mut s), 3);
}

#[test]
fn a_good_is_ordered_for_a_place_that_nothing_served_or_the_order_says_what_lacks() {
    let pkg = Package::with(RIVER, |recipe| recipe.wings = 0);
    let mut s = pkg.stream();
    s.execute(bread(0)).unwrap();
    let order = |s: &mut Stream, site: &str| {
        let one = json!({"op":"order_good","site":site,"good":"bread","units":1});
        s.execute(action(one)).map(drop)
    };
    let came = |t: &crate::traffic::Traffic, site: &str| {
        let all = t.supply.as_ref().unwrap().requests.iter();
        let to = all.filter(|r| r.demand.to == site && r.demand.good == "bread");
        Vec::from_iter(to.map(|r| (r.delivered, r.demand.units)))
    };
    // The two loaves that are there go to whoever orders them, in one order.
    step_until(&mut s, |t| t.status != TrafficStatus::Running);
    order(&mut s, "plot4").unwrap();
    order(&mut s, "plot4").unwrap();
    step_until(&mut s, |t| came(t, "plot4") == [(2, 2)]);
    // Then there is no fuel to bake with, and none is under way.
    step_until(&mut s, |t| t.status != TrafficStatus::Running);
    let before = told(&mut s);
    let why = order(&mut s, "plot2").unwrap_err().to_string();
    assert!(why.contains("fuel") && why.contains("plot3"), "{why}");
    assert_eq!(told(&mut s), before);

    // The order counts at once, though the batch starts with the next tick. An
    // older one gets the first loaves, so there is grain for more.
    for (site, good) in [("plot1", "grain"), ("plot3", "fuel")] {
        let stock = json!({"site":site,"good":good,"units":4});
        s.execute(action(json!({"op":"restock","stock":stock})))
            .unwrap();
    }
    order(&mut s, "plot2").unwrap();
    step_until(&mut s, |t| came(t, "plot2") == [(1, 1)]);
    s.cache.sound().unwrap();

    // A need that is added is asked for at once, not when it first falls due.
    step_until(&mut s, |t| t.status != TrafficStatus::Running);
    s.execute(action(
        json!({"op":"set_need","site":"plot4","good":"bread",
        "schedule":{"units":3,"ticks":100_000}}),
    ))
    .unwrap();
    s.execute(action(json!({"op":"step","ticks":1}))).unwrap();
    let asked = came(s.cache.traffic().unwrap(), "plot4");
    assert!(matches!(asked[..], [(2, 3..)]), "{asked:?}");

    // A script hears of what a site went without, and can order on that.
    #[cfg(feature = "luau-dispatch")]
    {
        let more = "return { version = 2, unmet_need = function(event, ask, order)
                order.good(event.site, event.good, 1)
            end }";
        s.cache.apply_rule(crate::dispatch::Draft::fixture(more));
        let need = json!({"op":"set_need","site":"plot4","good":"bread",
            "schedule":{"units":3,"ticks":60}});
        s.execute(action(need)).unwrap();
        s.execute(action(json!({"op":"step","ticks":120}))).unwrap();
        let trace = s.execute(action(json!({"op":"custody_trace"}))).unwrap();
        let trace = serde_json::to_value(trace).unwrap();
        let mut orders = trace["orders"].as_array().unwrap().iter();
        assert!(
            orders.any(|o| o["order"]["op"] == "order_good"
                && o["by"]["on"]["unmet_need"]["site"] == "plot4"),
        );
    }
}

#[test]
fn custody_wrap_after_restock_or_reorder_needs_no_allocations_or_page_reads() {
    use crate::traffic::custody::Stage;

    // Prime the shared template once before fanning out across threads.
    let _ = Package::new(RANGE);
    let run = |stock: u32, demand: u32, edit: Value| {
        let pkg = Package::new(RANGE);
        let mut s = pkg.stream();
        let mut r = pkg.resident();
        let order = json!({"op":"supply","plan":{
            "crews":[{"home":"plot1","count":4095}],
            "stock":[{"site":"plot1","good":"ore","units":stock}],
            "requests":[{"from":"plot1","to":"plot4","good":"ore","units":demand}]
        }});
        same(&mut s, &mut r, order).unwrap();
        let before = s.cache.worker.stats.reads;
        assert!(before > 0);
        r.execute(serde_json::from_value(edit.clone()).unwrap())
            .unwrap();
        r.execute(Command::Step { ticks: 181 }).unwrap();
        let edit = action(edit);

        // The session keeps the order for a save; the tick that takes it up
        // needs nothing. A single lane advances on this counted thread.
        s.execute(edit).unwrap();
        ALLOCATIONS.set(0);
        s.execute(Action::Step { ticks: 1 }).unwrap();
        assert_eq!(ALLOCATIONS.get(), 0);

        // 4,095 reservations and the first pickup fill the ring on tick 1.
        let t = s.cache.traffic().unwrap();
        assert_eq!(t.census().districts, 1);
        let full = t.custody_trace(None, Some(1)).unwrap();
        assert_eq!((full.tick, full.truncated, full.oldest), (1, false, 0));
        assert_eq!(full.events[0].sequence, Some(4095));
        assert_eq!(full.events[0].event.stage, Stage::Carried);

        ALLOCATIONS.set(0);
        s.execute(Action::Step { ticks: 180 }).unwrap();
        assert_eq!(ALLOCATIONS.get(), 0);
        assert_eq!(s.cache.worker.stats.reads, before);
        assert_eq!(s.cache.worker.requests, 0);

        // Only the streamed session has a log to list the order from, and
        // people to do the work.
        let trace = json!({"op":"custody_trace","limit":3});
        let want = r.execute(serde_json::from_value(trace.clone()).unwrap());
        let crews = crew(s.cache.traffic().unwrap());
        let mut got = s.execute(action(trace)).unwrap();
        without_meals(&mut got, &crews);
        let got = anonymous(serde_json::to_string(&got).unwrap(), &crews);
        let mut got: Value = serde_json::from_str(&got).unwrap();
        let orders = got.as_object_mut().unwrap().remove("orders").unwrap();
        assert_eq!(orders.as_array().unwrap().len(), 1);
        assert_eq!(got, serde_json::to_value(want.unwrap()).unwrap());
        let t = s.cache.traffic().unwrap();
        assert_eq!(t.census().workers_last_tick, 1);

        // Six more pickups at 30-tick intervals and two hand-off events evict eight.
        let first = t.custody_trace(Some(0), Some(1)).unwrap();
        assert_eq!((first.tick, first.truncated, first.oldest), (181, true, 8));
        assert_eq!(first.events[0].sequence, Some(8));
        assert_eq!(first.events[0].event.resident, 8);
        assert_eq!(first.requests[0].delivered, 1);
        let last = t.custody_trace(None, Some(3)).unwrap();
        let events: Vec<_> = last
            .events
            .iter()
            .map(|row| (row.sequence, row.event.resident, row.event.stage))
            .collect();
        assert_eq!(
            events,
            [
                (Some(4101), 0, Stage::AtDestination),
                (Some(4102), 0, Stage::Delivered),
                (Some(4103), 6, Stage::Carried),
            ]
        );
    };
    std::thread::scope(|s| {
        let reorder = s.spawn(|| {
            run(4095, 0, json!({"op":"reorder","request":0,"units":4095}));
        });
        run(
            0,
            4095,
            json!({"op":"restock","stock":{"site":"plot1","good":"ore","units":4095}}),
        );
        reorder.join().unwrap();
    });
}

#[test]
fn overlays_on_a_raised_road_sit_on_its_painted_ground() {
    // A closure marker or draft drawn on a native road off the datum must
    // follow the ground under the ribbon, not the graded plane at y = 0.
    let pkg = Package::new(concat!(
        r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":384,"homes":4}}"#,
        "\n",
        r#"{"op":"road","id":"ridge","level":"native","points":[[46,-78],[53,-78]]}"#,
    ));
    let world = pkg.resident().world;
    let field = world.relief.as_ref().unwrap();
    let mut s = pkg.stream();
    s.execute(Action::Focus {
        at: [50., -78.],
        pins: vec![],
    })
    .unwrap();
    s.execute(Action::Settle {}).unwrap();
    let line = &world.roads["ridge"];
    let overlay = s.cache.ground_line(line, 0.02);
    assert!(overlay.len() > 2, "split at grid lines");
    for (p, y) in overlay {
        let ground = field.height(p);
        assert!(ground > 1., "the ridge is raised: {ground}");
        assert!(
            (y.unwrap() - 0.02 - ground).abs() < 1e-4,
            "{p} over {ground}"
        );
    }
    // A draft starts empty. A line into unloaded pages keeps its resident
    // part and leaves the rest without a height.
    assert!(s.cache.ground_line(&[], 0.02).is_empty());
    let far = s.cache.ground_line(&[line[0], DVec2::new(46., 180.)], 0.02);
    assert!(far.first().unwrap().1.is_some() && far.last().unwrap().1.is_none());
    // A click on the drawn ribbon picks the ribbon's point on that ground.
    let camera = crate::Camera {
        target: [49.5, -78.],
        target_y: field.height(DVec2::new(49.5, -78.)) as f32,
        span: 30.,
        size: [1024, 768],
        ..Default::default()
    }
    .resolve()
    .unwrap();
    for end in [line[0], line[1]] {
        let at = end.extend(field.height(end)).xzy().as_vec3();
        let picked = s
            .cache
            .ground_pick(camera, camera.project(at).as_dvec2())
            .unwrap();
        assert!(
            DVec2::new(picked.x, picked.z).distance(end) < 0.05,
            "{picked}"
        );
    }
    // Level ground is the datum plane, as in the resident pick; a page
    // that is not loaded gives no point.
    for (at, loaded) in [(DVec2::new(5., -60.), true), (DVec2::new(0., 170.), false)] {
        let camera = crate::Camera {
            target: at.as_vec2().to_array(),
            ..camera
        };
        let pixel = camera.project(at.extend(0.).xzy().as_vec3()).as_dvec2();
        let picked = s.cache.ground_pick(camera, pixel);
        assert_eq!(picked.is_some(), loaded, "{at}");
        if let Some(p) = picked {
            assert!(p.y == 0. && DVec2::new(p.x, p.z).distance(at) < 0.05, "{p}");
        }
    }
}

#[test]
fn a_package_whose_road_ids_differ_from_its_source_is_refused() {
    // Gate physics and closures key roads by ID. A renamed line, generated
    // or authored, must not reopen as a different road.
    let pkg = Package::new(include_str!(
        "../../../../../scenes/riverside-cart-road.jsonl"
    ));
    let db = rusqlite::Connection::open(&pkg.0).unwrap();
    for (id, other) in [("pass", "pash"), ("bank_loop", "bank_lop")] {
        let rename = |from: &str, to: &str| {
            db.execute("UPDATE nav_lines SET id=?2 WHERE id=?1", [from, to])
                .unwrap();
        };
        rename(id, other);
        let opened = Stream::open_with_navigation(&pkg.0);
        assert!(opened.is_err(), "{other} reopened");
        rename(other, id);
    }
    pkg.stream();
}

#[test]
fn the_streamed_grain_route_descends_the_cart_approach() {
    use glam::Vec3Swizzles;
    let pkg = river_valley();
    let mut stream = pkg.stream();
    let mut resident = pkg.resident();
    let trip = json!({"op":"forecast","route":{"between":{"from":"plot1","to":"plot2"}},
        "speed":2.,"width":0.8,"height":1.8});
    same(&mut stream, &mut resident, trip.clone()).unwrap();
    let Reply::Forecast(walk) = stream.execute(action(trip)).unwrap() else {
        unreachable!()
    };
    assert_eq!(walk.status, crate::MotionStatus::Arrived);
    let path = &walk.points;
    assert!(path[0].y - path.last().unwrap().y > 0.5);
    for pair in path.windows(2) {
        let d = pair[1] - pair[0];
        assert!(d.y.abs() <= 0.1 * d.xz().length());
    }
}

#[test]
fn a_baked_cart_road_streams_like_the_resident_road() {
    let pkg = Package::new(include_str!(
        "../../../../../scenes/riverside-cart-road.jsonl"
    ));
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    let road = r.world.roads["bank_loop"].clone();
    let nav = s.navigation().unwrap();
    assert_eq!(
        nav.roads().find(|(id, _)| *id == "bank_loop").unwrap().1,
        &road
    );
    // A closed cart road carries nothing, here as in the resident world.
    let ribbon = |s: &Stream| {
        use crate::network::Routing;
        s.navigation().unwrap().ribbon(road[0], road[1])
    };
    assert_eq!(ribbon(&s), crate::routes::Ribbon::Cart);
    same(&mut s, &mut r, closure_of("bank_loop", "close")).unwrap();
    assert_eq!(ribbon(&s), crate::routes::Ribbon::Graded);
    same(&mut s, &mut r, closure_of("bank_loop", "open")).unwrap();

    // A shut gate in the street leaves only the climb over the bank, across
    // the z = -48 seam. Forecast, profile and delivery tick must all agree.
    let wall = json!({"op":"wall","id":"bar","openings":[[136,-35]],
        "points":[[120,-35],[124,-35],[148,-35]]});
    s.execute(action(wall.clone())).unwrap();
    r.execute(serde_json::from_value(wall).unwrap()).unwrap();
    let shut = json!({"op":"gate_closure","id":"bar-gate1","action":"close"});
    same(&mut s, &mut r, shut).unwrap();
    let trip = json!({"op":"forecast","route":{"between":{"from":"plot1","to":"plot3"}},
        "speed":2.,"width":0.8,"height":1.8});
    same(&mut s, &mut r, trip.clone()).unwrap();
    let Reply::Forecast(m) = s.execute(action(trip)).unwrap() else {
        unreachable!()
    };
    let (low, high) = m.points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
        (lo.min(p.y), hi.max(p.y))
    });
    assert!(
        high - low > 0.6,
        "the carrier climbs the bank: {low}..{high}"
    );
    // A new door approach keeps off the ungraded slope beside the ribbon.
    let refit = json!({"op":"preview_site","edit":{"op":"refit_site","id":"plot3","door":"north"}});
    let Reply::SitePreview(preview) = s.execute(action(refit)).unwrap() else {
        unreachable!()
    };
    let mut world = r.world.clone();
    let mut plan = world.sites["plot3"].plan.clone();
    plan.door = Some(crate::Side::North);
    world.place("plot3".into(), plan).unwrap();
    let landing = *crate::network::Routing::path(&world.snapshot(), "plot3")
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(preview.path.last(), Some(&landing));
    same(
        &mut s,
        &mut r,
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":1}],
            "stock":[{"site":"plot1","good":"grain","units":1}],
            "requests":[{"from":"plot1","to":"plot3","good":"grain","units":1}]}}),
    )
    .unwrap();
    for _ in 0..60 {
        step(&mut s, &mut r, 100);
        if s.cache.traffic().unwrap().status == TrafficStatus::Complete {
            break;
        }
    }
    assert_eq!(s.cache.traffic().unwrap().status, TrafficStatus::Complete);
    same(&mut s, &mut r, json!({"op":"custody_trace"})).unwrap();
    drop(s);

    // Each region paints only the cells it owns, from its own baked ground,
    // and together they lay exactly the resident ribbon: on natural ground
    // and on a cut-and-fill bed.
    let (store, header) = crate::regions::storage::Store::open(&pkg.0).unwrap();
    // The bake keeps the race it dug as a fact, and a loaded region stands
    // the wheel on that race's water, as the resident world does.
    assert!(header.races.contains("plot2"));
    let mill = &r.world.sites["plot2"];
    let wheel = &mill.model.rotors[0];
    let side = i32::from(header.recipe.side);
    let chunk = store.load(owner(side, mill.center)).unwrap();
    let hub = chunk.sites["plot2"].model.rotors[0].hub;
    assert!(wheel.hub.y < wheel.rest - 0.5 && (hub - wheel.hub).abs().max_element() < 1e-4);
    let bits = |f: [DVec3; 3]| f.map(|p| p.to_array().map(f64::to_bits));
    let mut beds = 0;
    for road in r.world.roads.values() {
        let crate::Road::Native { native_width, .. } = *road else {
            continue;
        };
        beds += usize::from(road.shapes_ground());
        let line = &road[..];
        let mut want = Vec::new();
        r.world
            .relief
            .as_ref()
            .unwrap()
            .native_ribbon(line, native_width, |f| want.push(bits(f)))
            .unwrap();
        let lo = line.iter().copied().reduce(DVec2::min).unwrap() - 2.;
        let hi = line.iter().copied().reduce(DVec2::max).unwrap() + 2.;
        let ([x0, z0], [x1, z1]) = (owner(side, lo), owner(side, hi));
        let mut got = Vec::new();
        let mut painted = 0;
        for x in x0..=x1 {
            for z in z0..=z1 {
                let chunk = store.load([x, z]).unwrap();
                let before = got.len();
                crate::terrain::paint_ribbon(
                    line,
                    native_width,
                    None,
                    crate::regions::worker::region_cell(side, [x, z], &chunk.grid),
                    |f| got.push(bits(f)),
                )
                .unwrap();
                painted += usize::from(got.len() > before);
            }
        }
        assert!(painted >= 2, "the ribbon spans a seam");
        want.sort_unstable();
        got.sort_unstable();
        assert_eq!(got, want);
    }
    assert_eq!(beds, 1);
    // Live streamed edits judge the same final ground: the land under the
    // package now with the header's beds dug, vertex for vertex.
    let resident = r.world.relief.as_ref().unwrap();
    let dug = header.ground().unwrap().unwrap();
    let half = side / 2;
    for x in -half..=half {
        for z in -half..=half {
            let p = DVec2::new(x.into(), z.into());
            assert_eq!(dug.height(p).to_bits(), resident.height(p).to_bits());
        }
    }
    assert!(!dug.moved.is_empty() && dug.moved == resident.moved);
    drop(store);
    // A package baked before races may hold a bed today's race would tilt.
    // Its ground is rebuilt with only the races it baked, before its roads.
    let mut header = header;
    header.races.clear();
    let stub = json!({"op":"road","id":"stub","level":"native",
        "points":[[144.6, -44], [144.6, -42]],"earthwork":{}});
    header.scene.push(serde_json::from_value(stub).unwrap());
    let dug = header.ground().unwrap().unwrap();
    let race = |by: &crate::terrain::Mover| matches!(by, crate::terrain::Mover::Race(_));
    assert!(!dug.moved.values().any(race));

    // Without its baked race, a package is judged on its beds alone, never
    // on the race today's kit would dig: here a road over the race's bed.
    let vacate = json!({"op":"vacate_site","id":"plot2"});
    let stub = json!({"op":"road","id":"stub","points":[[140, -43.4], [142, -43.4]]});
    let mut s = pkg.stream();
    s.execute(action(vacate.clone())).unwrap();
    assert!(s.execute(action(stub.clone())).is_err());
    drop(s);
    rusqlite::Connection::open(&pkg.0)
        .unwrap()
        .execute("DROP TABLE races", [])
        .unwrap();
    let mut s = pkg.stream();
    s.execute(action(vacate)).unwrap();
    s.execute(action(stub)).unwrap();
    drop(s);

    // A package baked before road kinds were kept must be baked again.
    rusqlite::Connection::open(&pkg.0)
        .unwrap()
        .execute("UPDATE navigation SET version=1", [])
        .unwrap();
    assert!(crate::regions::Stream::open_with_navigation(&pkg.0).is_err());
}

fn closure_of(id: &str, action: &str) -> Value {
    json!({"op":"road_closure","id":id,"action":action})
}

/// What a save holds of who saw what, with the look under way.
fn kept_sightings(s: &mut Stream) -> Value {
    s.cache.await_look().unwrap();
    crate::state::Saved::write(&s.cache.sightings).unwrap()
}

/// The clock, the layout and everything the delivery reports about itself.
fn told(s: &mut Stream) -> Vec<String> {
    let nav = s.navigation().unwrap();
    let doors: Vec<_> = nav.paths.iter().map(|(id, p)| (id, p.center)).collect();
    let mut told = vec![
        format!("{:?} {:?}", s.cache.environment, nav.closed),
        serde_json::to_string(&(nav.layout(), doors)).unwrap(),
    ];
    let [first, second] = [0, 1].map(|seat| who(s, seat));
    let ask = [
        json!({"op":"census"}),
        json!({"op":"custody_trace"}),
        json!({"op":"resident","id":first}),
        json!({"op":"resident","id":second}),
    ];
    for query in ask {
        let mut reply = serde_json::to_value(s.execute(action(query)).unwrap()).unwrap();
        // How many threads moved them says nothing of the valley.
        for load in ["workers_last_tick", "task_workers_last_tick"] {
            reply.as_object_mut().unwrap().remove(load);
        }
        told.push(reply.to_string());
    }
    told
}

/// Everything there is of the layout, the people, what they saw and the
/// delivery, also what a save makes again.
fn whole(s: &mut Stream) -> [String; 4] {
    s.cache.await_look().unwrap();
    let state = serde_json::to_string(&s.cache.write_state().unwrap()).unwrap();
    let mut t = format!("{:?}", s.cache.traffic().unwrap());
    // Laid out anew on every tick, over what is left of the one before.
    let grid = t.find("storage: Storage").unwrap()..t.find("joined: ").unwrap();
    t.replace_range(grid, "");
    let people = format!("{:?}", s.cache.people);
    let nav = s.navigation().unwrap();
    let doors: Vec<_> = (nav.paths.iter())
        .map(|(id, p)| {
            let steps = p.approach.as_ref();
            let steps = steps.map(|a| (&a.walk, a.landing, &a.paint));
            (id, p.center, steps, nav.reaches(id))
        })
        .collect();
    let decks = nav.laid.ground.as_ref().map(|ground| &ground.decks);
    [
        state,
        people,
        format!("{:?} {:?} {decks:?} {doors:?}", nav.closed, nav.layout()),
        t,
    ]
}

/// Undo every edit there is to undo: each reply, and all there is after it.
fn undo_all(s: &mut Stream) -> Vec<String> {
    s.execute(Action::ClearMotion {}).unwrap();
    // Nothing is put up again where somebody stands.
    for who in ["stranger#1", "stranger#2", "stranger#4", "stranger#5"] {
        let leave = action(json!({"op":"remove_person","resident":who}));
        s.execute(leave).unwrap();
    }
    let mut seen = Vec::new();
    loop {
        let reply = s.execute(Action::UndoLayout {});
        let done = reply.map(|reply| serde_json::to_string(&reply).unwrap());
        seen.push(format!("{done:?}"));
        if done.is_err() {
            return seen;
        }
        let nav = s.navigation().unwrap();
        let doors: Vec<_> = nav.paths.iter().map(|(id, p)| (id, p.center)).collect();
        seen.push(format!("{:?} {doors:?} {:?}", nav.layout(), nav.closed));
        seen.push(serde_json::to_string(&s.cache.write_state().unwrap()).unwrap());
    }
}

/// The same package as another engine might have baked it: one house stands
/// a little further on, with its door path from there.
fn baked_otherwise(package: &std::path::Path, to: &std::path::Path, id: &str) {
    std::fs::copy(package, to).unwrap();
    let db = rusqlite::Connection::open(to).unwrap();
    let text = |sql: &str| {
        db.query_one(sql, [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    let mut plan: Value =
        serde_json::from_str(&text(&format!("SELECT plan FROM sites WHERE id='{id}'"))).unwrap();
    let was: crate::Site = serde_json::from_value(plan.clone()).unwrap();
    plan["center"][1] = json!(was.center.y + 0.125);
    let now: crate::Site = serde_json::from_value(plan).unwrap();
    let [from, door] = [&was, &now].map(|site| site.entrance().unwrap().0);
    let mut paths: Vec<Vec<glam::DVec2>> =
        serde_json::from_str(&text("SELECT paths FROM routes")).unwrap();
    let path = paths.iter_mut().find(|path| path[0] == from).unwrap();
    path[0] = door;
    let points: Vec<u8> = (path.iter().flat_map(|p| p.to_array()))
        .flat_map(f64::to_le_bytes)
        .collect();
    let (plan, paths) = (
        serde_json::to_string(&now).unwrap(),
        serde_json::to_string(&paths).unwrap(),
    );
    db.execute("UPDATE sites SET plan=? WHERE id=?", (plan, id))
        .unwrap();
    db.execute("UPDATE nav_lines SET points=? WHERE id=?", (points, id))
        .unwrap();
    db.execute("UPDATE routes SET paths=?", [paths]).unwrap();
}

/// The test of what a save holds, at the one moment when most is under way.
/// Whoever adds something that lasts adds an order for it here, before the
/// save, and no test of its own.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_busy_valley_plays_on_from_one_save() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let open = || {
        let mut s = pkg.stream();
        s.cache.saves = Some(slots.0.clone());
        s
    };
    let play = |s: &mut Stream, part: Vec<Value>| {
        for line in part {
            let done = s.execute(action(line.clone())).map(drop);
            done.unwrap_or_else(|e| panic!("{line}: {e}"));
        }
    };
    let step = |ticks: u32| json!({"op":"step","ticks":ticks});
    let put = |at: [f64; 2]| json!({"op":"put_person","kind":"stranger","at":at});
    let strike = |by: &str, target: Value| json!({"op":"strike","resident":by,"target":target});
    let part = |site: &str, part: &str| json!({"part":{"site":site,"part":part}});
    let mut s = open();
    play(
        &mut s,
        vec![
            json!({"op":"wall","id":"w1","kit":"palisade",
                "points":[[107,-80],[107,-74],[107,-58]],"openings":[[107,-70]]}),
            json!({"op":"road","id":"span","points":[[136,-45],[136,-66],[127,-72]],
                "deck":{"kit":"timber"}}),
            json!({"op":"place_site","id":"hut","role":"house","center":[156,-34]}),
            json!({"op":"break","id":"watch2-b7","part":"stakes"}),
            put([112., 0.]),
            put([112., 4.]),
            put([131., -14.]),
            put([110., 30.]),
            put([156., -29.]),
            json!({"op":"put_person","kind":"villager","at":[125,30]}),
        ],
    );
    let mut plan = bread(1);
    if let Action::Supply { plan } = &mut plan {
        plan.feeds = true;
        let need =
            json!({"site":"plot5","good":"bread","schedule":{"units":1,"ticks":500},"keeps":2});
        plan.needs.push(serde_json::from_value(need).unwrap());
    }
    s.execute(plan).unwrap();
    play(
        &mut s,
        vec![json!({"op":"order_good","site":"plot5","good":"bread","units":1})],
    );
    let rule = |tick: &str| {
        crate::dispatch::Draft::fixture(&format!(
            "return {{ version = 2, every = 60, tick = function(event, ask, order) {tick} end }}"
        ))
    };
    s.cache.apply_rule(rule("order.reorder(0, 1)"));
    play(
        &mut s,
        vec![json!({"op":"order_work","takes":{"goods":[],"ticks":3000},
                "work":{"kind":"repair","id":"watch2-b7","part":"stakes"}})],
    );
    use crate::traffic::build::Phase;
    let runs = |phase: &Phase| matches!(phase, Phase::Runs { .. });
    step_until(&mut s, |t| runs(&t.builds()[0].phase));
    let since = s.cache.traffic().unwrap().tick;
    let [struck, carrier, scout, one, two, miller] =
        [0, 1, 3, 4, 5, 6].map(|seat| who(&mut s, seat));
    let baker = who(&mut s, 7);
    let builder = s.cache.traffic().unwrap().builds()[0].worker.clone();
    let next = (s.cache.listing().unwrap().into_iter())
        .find(|p| p.work.is_none() && p.home.is_some() && Some(&p.id) != builder.as_ref())
        .unwrap()
        .id;
    // It gives orders, with one too many for a tick, and fails at the next look.
    s.cache.apply_rule(rule(&format!(
        "if event.tick > {since} + 60 then order.nobody() end
        order.set_need('plot4', 'bread', 1, 400)
        order.duty('{baker}', false)
        order.employ('{next}', 'plot3', 'bread', '{baker}')
        order.wall('w2', 'palisade', {{116, 8, 116, 14, 116, 20}})
        order.building('shop', 'workshop', 124, 6, 5)"
    )));
    play(
        &mut s,
        vec![
            json!({"op":"group","people":[one,two],"order":{"go":{"ground":[98,-68]}}}),
            json!({"op":"gate_closure","id":"w1-gate1","action":"close"}),
            json!({"op":"duty","resident":scout,"on":false}),
            json!({"op":"send","resident":scout,"to":{"ground":[108,-34]}}),
            strike("stranger#2", part("watch2-b4", "stakes")),
            strike("stranger#3", json!({"person":struck})),
            strike("stranger#4", json!({"kinds":["villager"]})),
            strike("stranger#5", part("hut", "wall_front")),
            json!({"op":"order_work","takes":{"goods":[{"good":"grain","units":1},{"good":"stone","units":2}],"ticks":60},
                "work":{"kind":"building","id":"yard1","role":"house","center":[112,-42]}}),
            json!({"op":"vacate_site","id":"plot9"}),
            step(191),
            // A house goes under the blows of whoever strikes it, and one of
            // the crew is given other work while they are out.
            json!({"op":"vacate_site","id":"hut"}),
            json!({"op":"duty","resident":miller,"on":false}),
            json!({"op":"employ","resident":carrier,"site":"plot2","makes":"flour","instead_of":miller}),
            step(1),
            // It has joined the delivery, and nobody has its places yet.
            json!({"op":"place_site","id":"mill2","role":"mill","center":[124,6]}),
        ],
    );
    let held = whole(&mut s);
    play(&mut s, vec![json!({"op":"save_slot","slot":"one"})]);
    assert!(whole(&mut s) == held, "a save changed something");
    // There was something to lose.
    let t = s.cache.traffic().unwrap();
    let works: Vec<_> = t.builds().iter().map(|b| b.phase.clone()).collect();
    assert!(t.agents[1].moves.is_some(), "a change of work under way");
    let seat = t.seat(&"stranger#4".parse().unwrap()).unwrap();
    let hunts = t.agents[seat].strike.as_ref().unwrap();
    assert!(hunts.now().is_some() && hunts.prey.last.is_some() && !stands(t, seat));
    let refused = &t.supply.as_ref().unwrap().rule_refusals;
    assert!(
        matches!(
            works[..],
            [Phase::Runs { .. }, Phase::Gathers, Phase::Gathers]
        ),
        "{works:?} {refused:?}"
    );
    let adrift = |a: &crate::traffic::Agent| a.free && a.home.is_none() && a.at().is_some();
    assert!(t.agents.iter().any(adrift), "people without a house");
    let mut eaters = t.supply.as_ref().unwrap().eaters.iter();
    let unserved = eaters.any(|e| e.schedule.is_some() && e.at.is_none());
    assert!(unserved, "a need that nothing serves");
    assert!(refused.iter().any(|r| r.tried[0].order.is_some()));
    assert_eq!(who(&mut s, 7), next, "the script gave work");
    assert!(s.cache.slot.failed().is_some() && !s.cache.groups().is_empty());
    assert!(held[3].contains("hires: Some("), "places to be given");
    assert!(
        held[0].contains("[\"hut\",\"wall_front\"]"),
        "a blow to undo"
    );
    play(&mut s, vec![step(300)]);
    let end = whole(&mut s);
    let undo = undo_all(&mut s);
    assert!(undo.len() >= 3 * 6, "{} {:?}", undo.len(), undo.last());
    drop(s);
    let mut s = open();
    play(&mut s, vec![json!({"op":"load_slot","slot":"one"})]);
    // How many threads moved them last is nothing a save holds.
    same_whole("one", &whole(&mut s)[..3], &held[..3]);
    play(&mut s, vec![step(300)]);
    same_whole("end", &whole(&mut s), &end);
    same_whole("undo", &undo_all(&mut s), &undo);
}

/// The long form of the test above, with a save at every stage. Only the gate
/// runs it, by its name. Something that lasts is added here as well only if it
/// has another moment that is worth a stage.
#[cfg(feature = "luau-dispatch")]
#[test]
#[ignore = "every stage of a busy valley: 3 minutes in a debug build, 11 on a slow machine; the gate names it"]
fn a_busy_valley_plays_on_from_a_save_as_if_it_had_never_been_saved() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let open = || {
        let mut s = pkg.stream();
        s.cache.saves = Some(slots.0.join("saves"));
        s
    };
    let step = |ticks: u32| json!({"op":"step","ticks":ticks});
    let put = |at: [f64; 2]| json!({"op":"put_person","kind":"stranger","at":at});
    let strike = |by: &str, target: Value| json!({"op":"strike","resident":by,"target":target});
    let panel = |site: &str| json!({"part":{"site":site,"part":"stakes"}});
    let build = |site: &str, takes: Value| {
        json!({"op":"order_work","takes":takes,
            "work":{"kind":"repair","id":site,"part":"stakes"}})
    };
    let mut s = open();
    s.execute(action(json!({"op":"save_slot","slot":"fresh"})))
        .unwrap();
    for line in [
        json!({"op":"refit_site","id":"plot3","turn":15}),
        json!({"op":"wall","id":"w1","kit":"palisade",
            "points":[[107,-80],[107,-74],[107,-58]],"openings":[[107,-70]]}),
        json!({"op":"road","id":"span","points":[[136,-45],[136,-66],[127,-72]],
            "deck":{"kit":"timber"}}),
        json!({"op":"place_site","id":"hill1","role":"house","center":[147.5,3]}),
        json!({"op":"set_time","minute":1100}),
        json!({"op":"break","id":"watch2-b7","part":"stakes"}),
        json!({"op":"break","id":"watch2-b8","part":"stakes"}),
        json!({"op":"break","id":"watch2-b9","part":"stakes"}),
        put([112., 0.]),
        put([112., 4.]),
        put([131., -14.]),
    ] {
        s.execute(action(line)).unwrap();
    }
    let nav = s.navigation().unwrap();
    assert!(nav.paths["hill1"].approach.is_some(), "it stands level");
    s.execute(bread(1)).unwrap();
    // A rule that orders more once, and is there when the next one fails.
    let first = "return { version = 2, every = 60, tick = function(event, ask, order)
            if event.tick < 120 then order.reorder(0, 1) end
        end }";
    s.cache.apply_rule(crate::dispatch::Draft::fixture(first));
    s.execute(action(step(180))).unwrap();
    // The first of them is on the stairs, and has to finish there.
    step_until(&mut s, |t| {
        (t.agents.iter()).any(|a| a.position.is_some_and(|at| at.z < -30.))
    });
    let seats = [0, 4, 5, 3].map(|seat| who(&mut s, seat));
    let [struck, two @ .., scout] = &seats;
    let [carrier, miller] = [1, 6].map(|seat| who(&mut s, seat));
    // The rule of the first two saves gives every order a script can give, to
    // a stranger by a voice for them.
    // Another is refused, and past the second save it fails.
    let since = s.cache.traffic().unwrap().tick;
    let (one, hand) = ("stranger#1", who(&mut s, 2));
    let second = format!(
        "return {{ version = 2, every = 60,
            load = function(job)
                local units = if job.free < job.unclaimed then job.free else job.unclaimed
                return if units < job.capacity then units else job.capacity
            end,
            tick = function(event, ask, order)
                local at = event.tick - {since}
                if at == 60 then order.reorder(1, 1) end
                if at == 120 then order.set_need('plot4', 'bread', 1, 400) end
                if at == 180 then order.duty('{hand}', false) end
                if at == 240 then order.duty('{hand}', true) end
                if at == 360 then order.repair('watch2-b9', 'stakes') end
                for _, shut in ask.shut() do
                    if (at == 420 or at == 480) and shut.told_by == 'player' then
                        if shut.id == 'stairs' then
                            order.road(shut.id, true)
                        else
                            order.gate(shut.id, true)
                        end
                    end
                end
                if at == 1200 then order.gate('w1-gate1', false) end
                if at == 1920 then order.road('stairs', false) end
                for _, work in ask.works() do
                    if at == 1980 and work.told_by ~= 'player' then order.call_off(work.id) end
                end
                if at == 1860 then order.reorder(99, 1) end
                if at == 2040 then order.nobody() end
            end,
            voices = {{ {{ kinds = {{ 'stranger' }}, tick = function(event, ask, order)
                local at = event.tick - {since}
                if at == 300 then order.send('{one}', 112, 20) end
                if at == 600 then order.strike('{one}', 'watch2-b5', 'stakes') end
                if at == 1800 then order.group({{'{one}'}}, 'hold') end
            end }} }} }}"
    );
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&second));
    let mut parts = [
        vec![
            json!({"op":"group","people":two,"order":{"go":{"ground":[98,-68]}}}),
            json!({"op":"gate_closure","id":"w1-gate1","action":"close"}),
            json!({"op":"duty","resident":scout,"on":false}),
            json!({"op":"send","resident":scout,"to":{"ground":[108,-34]}}),
            json!({"op":"road_closure","id":"stairs","action":"close"}),
            json!({"op":"gate_closure","id":"watch-gate1","action":"close"}),
            step(47),
        ],
        vec![
            json!({"op":"gate_closure","id":"watch-gate1","action":"open"}),
            json!({"op":"set_need","site":"plot8","good":"bread","schedule":{"units":1,"ticks":300}}),
            strike("stranger#2", panel("watch2-b4")),
            strike("stranger#3", json!({"person":struck})),
            build("watch2-b7", json!({"goods":[],"ticks":3000})),
            step(374),
            // The script opened the stairs, and has to find that it was the
            // player who closed them to open them once more.
            json!({"op":"road_closure","id":"stairs","action":"close"}),
            step(1529),
        ],
        vec![
            // The script closed them before the save.
            json!({"op":"road_closure","id":"stairs","action":"open"}),
            json!({"op":"gate_closure","id":"w1-gate1","action":"open"}),
            json!({"op":"break","id":"watch2-b6","part":"stakes"}),
            put([110., 30.]),
            json!({"op":"send","resident":"stranger#4","to":{"site":"plot2"}}),
            json!({"op":"order_work","takes":{"goods":[{"good":"grain","units":1}],"ticks":60},
                "work":{"kind":"building","id":"yard1","role":"house","center":[112,-42]}}),
            json!({"op":"place_site","id":"hut","role":"house","center":[156,-34]}),
            put([156., -29.]),
            strike(
                "stranger#5",
                json!({"part":{"site":"hut","part":"wall_front"}}),
            ),
            step(191),
        ],
        // One of the first crew is given other work while they are out, and
        // a house goes under the blows of whoever strikes it.
        vec![
            json!({"op":"vacate_site","id":"hut"}),
            json!({"op":"duty","resident":miller,"on":false}),
            json!({"op":"employ","resident":carrier,"site":"plot2","makes":"flour","instead_of":miller}),
            step(1),
        ],
        vec![], // Until they are in, below.
        vec![
            json!({"op":"group","people":two,"order":"stand_down"}),
            json!({"op":"send","resident":scout,"to":{"site":"plot1"}}),
            // The house that went.
            json!({"op":"undo_layout"}),
            step(2400),
        ],
    ];
    fn play(s: &mut Stream, part: &[Value]) {
        for line in part {
            let done = s.execute(action(line.clone())).map(drop);
            done.unwrap_or_else(|e| panic!("{line}: {e}"));
        }
    }
    let package = std::fs::read(&pkg.0).unwrap();
    let saves_dir = slots.0.join("saves");
    let copy_slot = |task_dir: &std::path::Path, slot: &str| {
        std::fs::create_dir_all(task_dir).unwrap();
        let name = format!("{slot}.sqlite");
        std::fs::copy(saves_dir.join(&name), task_dir.join(&name)).unwrap();
    };
    let hut = |s: &Stream| s.cache.harm().parts.keys().any(|(site, _)| site == "hut");
    let mut hit = 0;
    let (undo, undo_after) = std::thread::scope(|scope| {
        let mut block_c_handles = Vec::new();
        let mut spawn_block_c =
            |slot: &'static str, held: [String; 4], next: [String; 4], part: Vec<Value>| {
                let task_slots = crate::regions::storage::Temporary::new().unwrap();
                copy_slot(&task_slots.0.join("saves"), slot);
                block_c_handles.push(scope.spawn(move || {
                    let task_pkg = river_valley();
                    let mut s = task_pkg.stream();
                    s.cache.saves = Some(task_slots.0.join("saves"));
                    s.execute(action(json!({"op":"load_slot","slot":slot})))
                        .unwrap();
                    // How many threads moved them last is nothing a save holds.
                    same_whole(slot, &whole(&mut s)[..3], &held[..3]);
                    play(&mut s, &part);
                    same_whole(slot, &whole(&mut s), &next);
                    drop(s);
                    drop(task_pkg);
                    drop(task_slots);
                }));
            };

        let mut saved: Vec<(&'static str, [String; 4])> = Vec::with_capacity(5);
        for (slot, part) in ["one", "two", "three", "four", "five"]
            .into_iter()
            .zip(&mut parts)
        {
            play(&mut s, part);
            // The very tick, before the crew sets out again: they came by the
            // way round, longer than the road there is now.
            while slot == "five" && s.cache.traffic().unwrap().agents[1].arrived_at.is_none() {
                assert!(part.len() < 2400, "they are not in");
                part.push(step(1));
                play(&mut s, &part[part.len() - 1..]);
            }
            let held = whole(&mut s);
            s.execute(action(json!({"op":"save_slot","slot":slot})))
                .unwrap();
            assert!(whole(&mut s) == held, "{slot}: a save changed something");
            let rule = s.cache.rule().source.unwrap();
            let failed = s.cache.slot.failed().map(|f| f.text.source.clone());
            match slot {
                "one" | "two" => assert!(rule == second && failed.is_none(), "{slot}"),
                _ => assert!(rule == first && failed.as_ref() == Some(&second), "{slot}"),
            }
            assert_eq!(s.cache.slot.refused().is_some(), slot == "two");
            assert_eq!(hut(&s), slot == "three", "{slot}: what was hit of the hut");
            hit = hit.max(s.cache.harm().parts.len());
            if let Some((prev_slot, prev_held)) = saved.last() {
                let replay_part = if slot == "five" && !part.is_empty() {
                    vec![step(part.len() as u32)]
                } else {
                    part.clone()
                };
                spawn_block_c(prev_slot, prev_held.clone(), held.clone(), replay_part);
            }
            saved.push((slot, held));
        }
        let moves = |s: &mut Stream| s.cache.traffic().unwrap().agents[1].moves;
        assert_eq!(moves(&mut s), Some(6));
        let opened = s.cache.orders().filter(|o| {
            o.by.is_some()
                && matches!(
                    o.order,
                    Action::RoadClosure {
                        action: crate::ClosureAction::Open,
                        ..
                    }
                )
        });
        assert_eq!(opened.count(), 2, "the player closed them again");
        // There was something to lose.
        let given: std::collections::BTreeSet<_> = (s.cache.orders())
            .filter(|o| o.by.is_some())
            .map(|o| serde_json::to_value(o.order).unwrap()["op"].to_string())
            .collect();
        for op in [
            "reorder",
            "set_need",
            "duty",
            "send",
            "strike",
            "group",
            "order_work",
            "cancel_work",
            "gate_closure",
            "road_closure",
        ] {
            assert!(given.contains(&format!("{op:?}")), "{op}: {given:?}");
        }
        assert!(saved.iter().any(|(_, held)| held[3].contains("Tail {")));
        // A crew was out on a way that an edit had led round over open ground.
        assert!(
            saved
                .iter()
                .any(|(_, held)| held[3].contains("cause: Some("))
        );
        let news = s.cache.told(Some(scout), None).unwrap().sightings.len();
        let fallen = s.cache.people.get(struck).unwrap().fallen();
        let groups = s.cache.groups().len();
        assert!(
            fallen && [news, hit, groups].iter().all(|&n| n > 0),
            "{fallen} {news} {hit} {groups}"
        );
        // One half built, and one whose goods are still to come.
        let phases = |s: &mut Stream| -> Vec<_> {
            (s.cache.traffic().unwrap().builds().iter())
                .map(|b| b.phase.clone())
                .collect()
        };
        use crate::traffic::build::Phase;
        let half = phases(&mut s);
        assert!(
            matches!(
                half[..],
                [Phase::Runs { .. }, Phase::Cancelled { .. }, Phase::Gathers]
            ),
            "{half:?}"
        );
        play(&mut s, &parts[5]);
        assert_eq!(moves(&mut s), None);
        assert!(hut(&s), "an undo brings the house back as it was hit");
        let first = phases(&mut s).swap_remove(0);
        assert!(matches!(first, Phase::Stands { .. }), "{first:?}");
        let end = whole(&mut s);
        let (last_slot, last_held) = saved.last().unwrap();
        spawn_block_c(last_slot, last_held.clone(), end, parts[5].clone());

        // Work starts again, a house joins it, and then the house is undone.
        let lies = |s: &mut Stream| {
            let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
            board.stock.iter().map(|bin| bin.units).sum::<u32>()
        };
        play(
            &mut s,
            &[
                json!({"op":"start_work"}),
                json!({"op":"place_site","id":"new1","role":"house","center":[125.2,6.9],"turn":0.0}),
            ],
        );
        let with = lies(&mut s);
        play(&mut s, &[json!({"op":"undo_layout"})]);
        assert_eq!(lies(&mut s), with, "nothing goes with an undo");
        let undone = whole(&mut s);
        play(&mut s, &[json!({"op":"save_slot","slot":"undone"})]);

        // Run Block A, Block B, and Phase 1's `undo_all` in parallel, each
        // with its own package copy and per-task saves directory.
        let block_a_slots = crate::regions::storage::Temporary::new().unwrap();
        copy_slot(&block_a_slots.0.join("saves"), "undone");
        copy_slot(&block_a_slots.0.join("saves"), "three");
        let undone_a = undone.clone();
        let block_a = scope.spawn(move || {
            let task_pkg = river_valley();
            let mut s = task_pkg.stream();
            let dir = block_a_slots.0.join("saves");
            s.cache.saves = Some(dir.clone());
            play(&mut s, &[json!({"op":"load_slot","slot":"undone"})]);
            same_whole("undone", &whole(&mut s)[..3], &undone_a[..3]);
            let after = undo_all(&mut s);
            // Data that has another name for a broken part has no breach to show.
            let (_, head, state) = crate::slot_store::fetch(&dir, "undone").unwrap();
            let mut state: Value = serde_json::from_slice(&state).unwrap();
            let town = state["town"].to_string().replace("\"stakes\"", "\"poles\"");
            state["town"] = serde_json::from_str(&town).unwrap();
            let state = serde_json::to_vec(&state).unwrap();
            crate::slot_store::store(&dir, "renamed", &head, &state).unwrap();
            s.execute(action(json!({"op":"load_slot","slot":"renamed"})))
                .unwrap_err();
            // Once, a house that went left behind what was hit of it.
            let (_, head, state) = crate::slot_store::fetch(&dir, "three").unwrap();
            let mut state: Value = serde_json::from_slice(&state).unwrap();
            let harm = state["harm"].to_string().replace("\"hut\"", "\"gone\"");
            assert!(harm.contains("gone"), "{harm}");
            state["harm"] = serde_json::from_str(&harm).unwrap();
            let state = serde_json::to_vec(&state).unwrap();
            crate::slot_store::store(&dir, "stale", &head, &state).unwrap();
            play(&mut s, &[json!({"op":"load_slot","slot":"stale"})]);
            let mut left = s.cache.harm().parts.keys();
            assert!(left.all(|(site, _)| site != "gone"));
            drop(s);
            drop(task_pkg);
            drop(block_a_slots);
            after
        });

        let block_b_slots = crate::regions::storage::Temporary::new().unwrap();
        copy_slot(&block_b_slots.0.join("saves"), "fresh");
        copy_slot(&block_b_slots.0.join("saves"), "undone");
        let undone_b = undone;
        let block_b = scope.spawn(move || {
            let task_pkg = river_valley();
            // Where the package and the save differ, the saved town stands, also once
            // every edit is undone.
            let other = block_b_slots.0.join("other.sqlite");
            baked_otherwise(&task_pkg.0, &other, "plot5");
            let mut s = Stream::open_with_navigation(&other).unwrap();
            s.cache.saves = Some(block_b_slots.0.join("saves"));
            let place = |s: &Stream| s.navigation().unwrap().paths["plot5"].center;
            let baked = place(&s);
            // What the view draws of a town that nobody has changed: the loaded
            // page of the house, and the ground's paths, laid out anew.
            let load = (s.cache).load_slot::<crate::regions::view::Live>("fresh", false);
            let (live, _) = load.unwrap()().unwrap();
            let nav = live.cache.worker.navigation().unwrap();
            let (key, center) = (nav.paths["plot5"].owner, nav.paths["plot5"].center);
            let page = (live.cache.worker).run(move |_, store, _| store.load(key).unwrap());
            assert!(center != baked && page.sites["plot5"].plan.center == center);
            assert!(live.publish_road, "the package's own paths are drawn");
            drop(live);
            play(&mut s, &[json!({"op":"load_slot","slot":"undone"})]);
            assert_ne!(place(&s), baked);
            same_whole("other", &whole(&mut s)[1..3], &undone_b[1..3]);
            undo_all(&mut s);
            let nav = s.navigation().unwrap();
            let (key, center) = (nav.paths["plot5"].owner, place(&s));
            assert_ne!(center, baked);
            let stands = s.cache.worker.run(move |_, store, _| {
                let sites = store.load(key).unwrap().sites;
                sites["plot5"].plan.center
            });
            assert_eq!(stands, center);
            drop(s);
            drop(task_pkg);
            drop(block_b_slots);
        });

        // All that the player did since the script closed the stairs.
        let undo = undo_all(&mut s);
        assert!(undo.len() >= 3 * 5, "{} {:?}", undo.len(), undo.last());
        drop(s);

        let undo_after = block_a.join().unwrap();
        block_b.join().unwrap();
        for handle in block_c_handles {
            handle.join().unwrap();
        }
        (undo, undo_after)
    });
    same_whole("undo after a load", &undo_after, &undo);
    assert_eq!(std::fs::read(&pkg.0).unwrap(), package);
}

fn same_whole(slot: &str, now: &[String], then: &[String]) {
    for (now, then) in now.iter().zip(then) {
        let same = now.bytes().zip(then.bytes()).take_while(|(a, b)| a == b);
        let from = same.count().saturating_sub(120);
        let near = |text: &str| text.chars().skip(from).take(200).collect::<String>();
        assert!(now == then, "{slot}: {}\n{}", near(now), near(then));
    }
}

/// `valley-save-1.json` is the third save of the valley above as the first
/// engine that saved state wrote it. It is replaced only when `FORMAT` rises,
/// which the owner decides: a field that it lacks says what older saves get.
#[test]
fn a_save_kept_from_the_first_engine_that_saved_state_still_loads() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.clone());
    let kept = include_str!("../../../../../tests/fixtures/valley-save-1.json");
    let mut kept: Value = serde_json::from_str(kept).unwrap();
    // The land of a test may be baked anew. A player's may not.
    s.execute(action(json!({"op":"save_slot","slot":"now"})))
        .unwrap();
    let (_, now, _) = crate::slot_store::fetch(&slots.0, "now").unwrap();
    let now: Value = serde_json::from_str(&now).unwrap();
    kept["header"]["plan"] = now["plan"].clone();
    let state = serde_json::to_vec(&kept["state"]).unwrap();
    crate::slot_store::store(&slots.0, "kept", &kept["header"].to_string(), &state).unwrap();
    s.execute(action(json!({"op":"load_slot","slot":"kept"})))
        .unwrap();
    // Nobody without work had a seat in it, and they come out at home.
    let t = s.cache.walked().unwrap();
    assert!(t.agents.iter().filter(|a| a.rests_indoors()).count() > 5);
    assert!((s.cache.people.iter()).all(|(id, _)| t.seat(id).is_some()));
    // From when a house ate as one: every 300 ticks, next on tick 3827. Those
    // who live there share that out.
    let board = t.supply.as_ref().unwrap();
    let theirs = Vec::from_iter(board.eaters.iter().filter(|e| {
        let row = e.at.map(|at| &board.needs[at]);
        e.schedule.is_some() && row.is_some_and(|n| n.site == "plot8")
    }));
    let all = theirs.len() as u32;
    assert!(all > 1 && theirs.iter().all(|e| e.person.is_some()));
    assert!((theirs.iter()).all(|e| e.schedule.unwrap().ticks == 300 * all));
    assert_eq!(theirs.iter().map(|e| e.due).min(), Some(3827));
    // From before a save held a rule, or marks.
    assert_eq!(s.cache.rule().name, "built_in");
    assert!(!s.cache.marks.any());
    // And from when a process stopped for good after its batches. Now it goes
    // by what is asked, from the load on.
    let asked = |s: &mut Stream| {
        let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
        Vec::from_iter(board.production.iter().map(|job| job.asked))
    };
    let at_once = asked(&mut s);
    s.execute(Action::Step { ticks: 1 }).unwrap();
    assert!(at_once.iter().any(|&n| n != 0));
    assert_eq!(at_once, asked(&mut s));
    for ticks in [0, 600] {
        s.execute(Action::Step { ticks }).unwrap();
        s.cache.sound().unwrap();
        let people = s.cache.listing().unwrap();
        assert!((20..60).contains(&people.len()));
        assert!(
            people
                .iter()
                .any(|p| p.condition.is_some_and(|c| c.spent()))
        );
        let supply = s.cache.traffic().unwrap().census().supply.unwrap();
        let there = supply.available + supply.carried + supply.reserved;
        assert!((1..=12).contains(&there), "{there}");
    }
    // The store has kept stone only since, and takes some before any is asked for.
    let stone = json!({"site":"plot1","good":"stone","units":3});
    s.execute(action(json!({"op":"restock","stock":stone})))
        .unwrap();
    assert_eq!(s.cache.traffic().unwrap().spares("plot1", "stone"), Some(3));
    s.cache.sound().unwrap();

    // Whoever loses their house has a need of their own, fed there or given
    // nothing. Undo puts back what was. A house that was given nothing joins
    // the work then, which feeds everybody.
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let eat = |s: &mut Stream| {
        let all = s.cache.traffic().unwrap().supply.as_ref().unwrap();
        let now = all.eaters.iter().filter(|e| e.schedule.is_some());
        Vec::from_iter(now.map(|e| (e.person.clone(), e.at, e.schedule)))
    };
    let before = eat(&mut s);
    let fed = |p: &crate::Listed| before.iter().any(|(id, ..)| id.as_ref() == Some(&p.id));
    let spent = |p: &crate::Listed| p.condition.is_some_and(|c| c.spent());
    let list = s.cache.listing().unwrap();
    let unfed = list
        .iter()
        .find(|p| p.home.is_some() && !spent(p) && !fed(p));
    let house = unfed.unwrap().home.clone().unwrap();
    for site in [house, "plot8".into()] {
        run(&mut s, json!({"op":"vacate_site","id":site}));
        run(&mut s, json!({"op":"save_slot","slot":"lost"}));
        run(&mut s, json!({"op":"load_slot","slot":"lost"}));
        let lost = eat(&mut s).into_iter().filter(|(_, at, _)| at.is_none());
        let lived = list
            .iter()
            .filter(|p| p.home.as_ref() == Some(&site) && !spent(p));
        assert!(lost.count() >= lived.count());
        run(&mut s, json!({"op":"undo_layout"}));
        let now = eat(&mut s);
        assert!(before.iter().all(|e| now.contains(e)));
        assert_eq!(
            now.len(),
            list.iter()
                .filter(|p| p.home.is_some() && !spent(p))
                .count()
        );
    }
}

#[test]
fn news_is_known_on_arrival_and_a_save_keeps_it_with_whoever_carries_it() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, cmd| drop(s.execute(action(cmd)).unwrap());
    run(
        &mut s,
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":2}],
            "stock":[{"site":"plot1","good":"grain","units":2}],
            "requests":[{"from":"plot1","to":"plot2","good":"grain","units":2}]}}),
    );
    // Past the palisade, out of sight of the store.
    run(
        &mut s,
        json!({"op":"put_person","kind":"stranger","at":[112,0]}),
    );
    let (seen, scout) = ("stranger#1".parse().unwrap(), who(&mut s, 0));
    let send = |to| json!({"op":"send","resident":&scout,"to":to});
    run(&mut s, json!({"op":"duty","resident":&scout,"on":false}));
    run(&mut s, send(json!({"ground":[108,-34]})));
    // Off the beat of the looks, so that one is always under way.
    run(&mut s, json!({"op":"step","ticks":2130}));
    let told = |s: &Stream, person| {
        let told = s.cache.told(person, None).unwrap();
        (told.now, told.sightings, told.squares)
    };
    let carried = told(&s, Some(&scout));
    assert!(carried.1.len() == 1 && carried.1[0].who == seen);
    assert!(told(&s, None).1.is_empty());
    run(&mut s, json!({"op":"save_slot","slot":"news"}));

    let home = |s: &mut Stream| {
        run(s, send(json!({"site":"plot1"})));
        for _ in 0..100 {
            run(s, json!({"op":"step","ticks":60}));
            let known = told(s, None);
            if !known.1.is_empty() {
                return known;
            }
        }
        panic!("nobody came home with news");
    };
    let known = home(&mut s);
    let news = &known.1[0];
    assert!(news.who == seen && news.reported.unwrap().lived > news.seen.lived);
    assert!(news.age_minutes > carried.1[0].age_minutes && known.2[0] > 0);
    run(&mut s, json!({"op":"load_slot","slot":"news"}));
    assert_eq!(told(&s, Some(&scout)), carried);
    assert!(told(&s, None).1.is_empty());
    assert_eq!(home(&mut s), known);

    // Once the scout has neither house nor work here, it is still their news.
    run(&mut s, json!({"op":"clear_motion"}));
    run(&mut s, json!({"op":"vacate_site","id":"plot12"}));
    run(
        &mut s,
        json!({"op":"supply","plan":{"crews":[{"home":"plot2","count":1}],
            "stock":[{"site":"plot2","good":"grain","units":1}],
            "requests":[{"from":"plot2","to":"plot3","good":"grain","units":1}]}}),
    );
    let now = s.cache.person(&scout).unwrap();
    assert!(now.home.is_none() && now.work.is_none());
    let kept = told(&s, None);
    let by = (&kept.1[0].by, &kept.1[0].by_name);
    assert_eq!(by, (&Some(scout.clone()), &known.1[0].by_name));
    run(&mut s, json!({"op":"save_slot","slot":"gone"}));
    run(&mut s, json!({"op":"load_slot","slot":"gone"}));
    assert_eq!(told(&s, None), kept);
}

#[test]
fn a_breach_comes_back_from_a_save_with_its_rubble_and_the_roads_it_cut() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, cmds: Vec<Value>| {
        for cmd in cmds {
            s.execute(action(cmd)).unwrap();
        }
    };
    let wreck = |id, part| json!({"op":"break","id":id,"part":part});
    let road = |id, points| json!({"op":"road","id":id,"points":points});
    let step = |ticks: u32| json!({"op":"step","ticks":ticks});
    for id in ["plot8", "plot9", "plot10", "plot11", "plot12"] {
        run(&mut s, vec![json!({"op":"vacate_site","id":id})]);
    }
    // As near to plot1 as a house can be.
    let near = (0..80).map(|n| json!([131, 15. - 0.1 * f64::from(n)]));
    let near = near.map(|at| json!({"op":"place_site","id":"near","role":"house","center":at}));
    let mut near = near.map(|line| s.execute(action(line)).is_ok());
    assert!(near.any(|stands| stands));
    run(
        &mut s,
        vec![
            json!({"op":"wall","id":"wall1","kit":"palisade",
                "points":[[124,-1],[130,-1],[146,-1]],"openings":[[136,-1]]}),
            wreck("wall1", "stakes"),
            road("under", json!([[136, -5], [130, -5], [130, 3], [136, 3]])),
            road(
                "round",
                json!([[136, -5], [121.5, -5], [121.5, 3], [136, 3]]),
            ),
            json!({"op":"gate_closure","id":"wall1-gate1","action":"close"}),
            json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":2}],
                "stock":[{"site":"plot1","good":"grain","units":2}],
                "requests":[{"from":"plot1","to":"plot2","good":"grain","units":2}]}}),
            // The delivery loses its short way while it is on the road.
            step(60),
            wreck("wall1", "frame"),
            wreck("plot2", "wall_left"),
            step(60),
        ],
    );
    // Every broken piece as it lies, and the way past it.
    let ruins = |s: &mut Stream| {
        use crate::network::Routing;
        let nav = s.navigation().unwrap();
        let lies = |(id, site): (&String, &std::sync::Arc<crate::Site>)| {
            let model = crate::geometry::Model::build(id, site, 0., 0.);
            (site.broken.clone(), model.pieces)
        };
        let broken = nav
            .passages
            .iter()
            .filter(|(_, site)| !site.broken.is_empty());
        let pieces: Vec<_> = broken.map(lies).collect();
        let route = nav.route("plot1", "plot2").unwrap();
        (pieces, route.iter().map(|p| p.at).collect::<Vec<_>>())
    };
    let (saved, lies) = (told(&mut s), ruins(&mut s));
    assert_eq!(lies.0[0].0, ["wall_left"]);
    assert_eq!(lies.0[1].0, ["frame", "stakes"]);
    assert!(lies.1.iter().any(|p| p.x == 121.5));
    run(&mut s, vec![json!({"op":"save_slot","slot":"breach"})]);

    let rest = || {
        vec![
            wreck("wall1-gate1", "leaf_a"),
            json!({"op":"undo_layout"}),
            wreck("wall1-b1", "stakes"),
            json!({"op":"remove_barrier","id":"wall1-b1"}),
            step(3600),
            step(3600),
        ]
    };
    run(&mut s, rest());
    let end = told(&mut s);
    assert_eq!(s.cache.traffic().unwrap().status, TrafficStatus::Complete);
    let load = |s: &mut Stream, slot| {
        s.execute(action(json!({"op":"load_slot","slot":slot})))
            .map(drop)
    };
    load(&mut s, "breach").unwrap();
    assert!((told(&mut s), ruins(&mut s)) == (saved.clone(), lies.clone()));
    run(&mut s, rest());
    assert_eq!(told(&mut s), end);

    // As an engine wrote it that kept the town as its edits, and one from
    // before the data lost a kit.
    let dir = slots.0.join("saves");
    let (_, head, state) = crate::slot_store::fetch(&dir, "breach").unwrap();
    let mut old: Value = serde_json::from_slice(&state).unwrap();
    drop(old.as_object_mut().unwrap().remove("town").unwrap());
    crate::slot_store::store(&dir, "edits", &head, &serde_json::to_vec(&old).unwrap()).unwrap();
    let lost = String::from_utf8(state)
        .unwrap()
        .replace("palisade", "wattle");
    crate::slot_store::store(&dir, "lost", &head, lost.as_bytes()).unwrap();
    load(&mut s, "edits").unwrap();
    assert!((told(&mut s), ruins(&mut s)) == (saved.clone(), lies.clone()));
    // A save whose replayed edits no longer fit is refused without disturbing
    // the valley, while the snapshot save ("breach") still loads cleanly.
    let bad_edits = serde_json::to_string(&old)
        .unwrap()
        .replace(r#""id":"near""#, r#""id":"plot1""#);
    assert!(bad_edits.contains(r#""id":"plot1""#));
    crate::slot_store::store(&dir, "edits", &head, bad_edits.as_bytes()).unwrap();
    run(&mut s, vec![step(60)]);
    let before = told(&mut s);
    load(&mut s, "edits").unwrap_err();
    let lost = load(&mut s, "lost").unwrap_err();
    assert!(lost.contains("wattle"), "{lost}");
    assert!(told(&mut s) == before);
    load(&mut s, "breach").unwrap();
    assert!((told(&mut s), ruins(&mut s)) == (saved, lies));
    run(&mut s, vec![step(3600), step(3600)]);
    assert_eq!(s.cache.traffic().unwrap().status, TrafficStatus::Complete);
}

#[test]
fn a_refused_load_leaves_the_running_valley_as_it_is() {
    let pkg = Package::new(RIVER);
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let dir = slots.0.join("saves");
    let mut s = pkg.stream();
    s.cache.saves = Some(dir.clone());
    for cmd in [
        supply(),
        json!({"op":"step","ticks":120}),
        json!({"op":"restock","stock":{"site":"plot1","good":"ore","units":1}}),
        json!({"op":"save_slot","slot":"ford"}),
        json!({"op":"step","ticks":60}),
    ] {
        s.execute(action(cmd)).unwrap();
    }
    // More on the way than was ordered, one good turned into another, a field
    // nobody knows, and a log of orders as saves once were.
    let (_, manifest, payload) = crate::slot_store::fetch(&dir, "ford").unwrap();
    let state: Value = serde_json::from_slice(&payload).unwrap();
    let store = |slot, change: &dyn Fn(&mut Value, &mut Value)| {
        let (mut head, mut state) = (serde_json::from_str(&manifest).unwrap(), state.clone());
        change(&mut head, &mut state);
        let state = serde_json::to_vec(&state).unwrap();
        crate::slot_store::store(&dir, slot, &head.to_string(), &state).unwrap();
    };
    store("more", &|_, s| {
        s["prepared"]["trial"]["supply"]["requests"][0]["unclaimed"] = json!(9)
    });
    store("turned", &|_, s| {
        s["prepared"]["trial"]["supply"]["initial_stock"][0]["good"] = json!("grain")
    });
    store("unknown", &|_, s| s["harvest"] = json!(1));
    store("log", &|head, _| {
        drop(head.as_object_mut().unwrap().remove("format"))
    });
    store("land", &|head, _| head["land"] = json!("other trees"));
    // The same recipe on another seed.
    let other = Package::with(RIVER, |recipe| {
        recipe.homes = 4;
        recipe.seed += 1;
    });
    let mut o = other.stream();
    o.cache.saves = Some(dir.clone());
    o.execute(action(json!({"op":"save_slot","slot":"other"})))
        .unwrap();

    let before = told(&mut s);
    for slot in ["more", "turned", "unknown", "log", "land", "other", "never"] {
        let load = action(json!({"op":"load_slot","slot":slot}));
        assert!(s.execute(load).is_err(), "{slot}");
        assert_eq!(told(&mut s), before, "{slot}");
    }
    // Other land under the same package, and then its own land again.
    let load = || action(json!({"op":"load_slot","slot":"ford"}));
    let (relief, hydrology) = s.cache.land.unwrap();
    let lower = crate::Relief {
        peak: relief.peak - 1.,
        ..relief
    };
    s.execute(Action::Terrain {
        relief: lower,
        hydrology,
    })
    .unwrap();
    assert!(s.execute(load()).is_err());
    s.execute(Action::Terrain { relief, hydrology }).unwrap();
    s.execute(load()).unwrap();
    assert_eq!(s.cache.traffic().unwrap().tick, 120);
}

/// The strict checker is a program of its own, so scripts that come with
/// the game stand in here for checked ones.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_script_takes_over_between_ticks_and_a_refused_one_changes_nothing() {
    let pkg = Package::new(RIVER);
    let slots = crate::regions::storage::Temporary::new().unwrap();
    // A crew of two, with a load for each.
    let start = || {
        let mut start = supply();
        start["plan"]["crews"][0]["count"] = json!(2);
        start["plan"]["stock"][0]["units"] = json!(2);
        start["plan"]["requests"][0]["units"] = json!(2);
        start
    };
    let begin = || {
        let mut s = pkg.stream();
        s.cache.saves = Some(slots.0.clone());
        for cmd in [start(), json!({"op":"step","ticks":120})] {
            s.execute(action(cmd)).unwrap();
        }
        s
    };
    let ruled = |s: &mut Stream, name: &str| {
        s.cache
            .apply_rule(crate::dispatch::Draft::shipped(name))
            .tick
    };
    // Ticks to the end, the stock then, and the most units under way.
    let play = |s: &mut Stream| {
        let mut most = 0;
        loop {
            s.execute(action(json!({"op":"step","ticks":30}))).unwrap();
            let t = s.cache.traffic().unwrap();
            most = most.max(t.census().supply.unwrap().carried);
            if t.status != TrafficStatus::Running {
                let stock = serde_json::to_value(&t.supply.as_ref().unwrap().stock).unwrap();
                return (t.tick, stock, most);
            }
        }
    };
    let kept = |s: &mut Stream| {
        let slot = json!({"op":"save_slot","slot":"ford"});
        s.execute(action(slot)).unwrap();
        let slot = json!({"op":"load_slot","slot":"ford"});
        s.execute(action(slot)).unwrap();
    };
    let back = || action(json!({"op":"apply_script","script":"built_in"}));
    let mut s = begin();
    s.execute(action(json!({"op":"step","ticks":1}))).unwrap();
    s.execute(back()).unwrap();
    kept(&mut s);
    ruled(&mut s, "one_carrier");
    s.execute(back()).unwrap();
    kept(&mut s);
    drop(s);
    let built_in = play(&mut begin());
    // Begun again while it goes on, the crew first comes back from the road.
    let mut s = begin();
    s.execute(action(start())).unwrap();
    let restarted = play(&mut s);
    drop(s);

    let mut s = begin();
    assert_eq!(ruled(&mut s, "full_loads"), Some(120));
    let before = told(&mut s);
    for script in [
        json!({"source":"--!strict\nreturn { version = 2, load = function(job) while true do end end }\n"}),
        json!({"named":"nobody"}),
    ] {
        let apply = action(json!({"op":"apply_script","script":script}));
        assert!(s.execute(apply).is_err(), "{script}");
    }
    assert_eq!(
        (told(&mut s), &*s.cache.rule().name),
        (before, "full_loads")
    );
    assert_eq!(play(&mut s), built_in);
    drop(s);

    // Applied before a delivery, it already loads the first crews.
    let mut s = begin();
    assert_eq!(ruled(&mut s, "one_carrier"), Some(120));
    s.execute(action(start())).unwrap();
    assert_eq!(s.cache.rule().tick, None);
    let one = play(&mut s);
    assert_eq!(one.1, built_in.1, "the same goods end in the same places");
    assert!(one.0 > built_in.0 && one.2 < built_in.2, "{one:?}");
    // It is in the save, with the last moment of what it did.
    kept(&mut s);
    assert_eq!(s.cache.rule().name, "one_carrier");
    s.execute(back()).unwrap();
    kept(&mut s);

    // A script that fails gives that very decision to the rule before it.
    // This one loads a single carrier once, as the run above did, then asks
    // for more than there is.
    let failing = |s: &mut Stream, script: &str| {
        let script = format!("return {{ version = 2, load = function(job) {script} end }}");
        s.cache.apply_rule(crate::dispatch::Draft::fixture(&script));
        s.execute(action(start())).unwrap();
        play(s)
    };
    let failures = |s: &mut Stream| {
        assert_eq!(s.cache.rule().name, "built_in");
        let last = s.cache.slot.failed().map(|f| f.failure.clone());
        let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
        assert_eq!(board.rule_failures.last(), last.as_ref());
        (board.rule_failures.iter())
            .map(|f| (f.tick, f.reason.clone()))
            .collect::<Vec<_>>()
    };
    let too_many = "load exceeds stock, demand or crew capacity".to_owned();
    drop(s);
    let mut s = begin();
    assert_eq!(
        failing(&mut s, "if job.delivered > 0 then return 99 end return 1"),
        one
    );
    let failed = failures(&mut s);
    assert!(matches!(&failed[..], [(tick, why)] if *tick > 0 && *why == too_many));
    // Failing at the first load, it decided nothing, and the delivery saves.
    drop(s);
    let mut s = begin();
    assert_eq!(failing(&mut s, "return 99"), restarted);
    assert_eq!(failures(&mut s), [(0, too_many)]);
    kept(&mut s);
}

/// The rule hears a load come in, asks what is there and orders more, by the
/// player's own command. The order is in the log with the script's name, so
/// it plays back without the script.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_script_orders_on_an_arrival_and_one_that_fails_does_not_stop_play() {
    let pkg = Package::new(RIVER);
    let slots = crate::regions::storage::Temporary::new().unwrap();
    // One carrier brings one of two units; nobody asked for the second.
    let play = |script: Option<&str>| {
        let mut s = pkg.stream();
        s.cache.saves = Some(slots.0.clone());
        let mut start = supply();
        start["plan"]["stock"][0]["units"] = json!(2);
        s.execute(action(start)).unwrap();
        if let Some(script) = script {
            let rule = crate::dispatch::Draft::fixture(&format!(
                "return {{ version = 2, arrival = function(event, ask, order) {script} end }}"
            ));
            s.cache.apply_rule(rule);
        }
        for _ in 0..200 {
            s.execute(action(json!({"op":"step","ticks":60}))).unwrap();
            if s.cache.traffic().unwrap().status != TrafficStatus::Running {
                return s;
            }
        }
        panic!("the delivery never ended");
    };
    let delivered = |s: &mut Stream| {
        let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
        board.requests[0].delivered
    };
    let mut plain = play(None);
    let alone = delivered(&mut plain);
    drop(plain);

    // The first load of ore is all there is of it, until the site works it.
    let more = "if event.good == 'ore' and event.tick < 1000
            and ask.stock(event.site, event.good) < 2 then
            order.reorder(event.request, 1)
        end";
    let mut s = play(Some(more));
    assert_eq!(delivered(&mut s), alone + 1);
    let givers = |s: &mut Stream| {
        let trace = s.execute(action(json!({"op":"custody_trace"}))).unwrap();
        serde_json::to_value(trace).unwrap()["orders"].clone()
    };
    let orders = givers(&mut s);
    assert_eq!(orders.as_array().unwrap().len(), 1, "{orders}");
    assert_eq!(orders[0]["order"]["op"], "reorder");
    assert_eq!(orders[0]["by"]["on"]["arrival"]["tick"], orders[0]["tick"]);
    // Its rule comes with the save, whatever was applied since.
    let slot = |op: &str| action(json!({"op":op,"slot":"ford"}));
    let back = || action(json!({"op":"apply_script","script":"built_in"}));
    let rule = s.cache.rule();
    s.execute(slot("save_slot")).unwrap();
    s.execute(back()).unwrap();
    s.execute(slot("load_slot")).unwrap();
    assert_eq!((delivered(&mut s), givers(&mut s)), (alone + 1, orders));
    assert_eq!(s.cache.rule(), rule);
    // A save whose script this engine refuses loads on the built-in rule and
    // says why. One whose text is not what was saved is damaged.
    let (_, header, state) = crate::slot_store::fetch(&slots.0, "ford").unwrap();
    let mut state: Value = serde_json::from_slice(&state).unwrap();
    let later = "return { version = 99 }";
    state["slot"]["rule"]["source"] = json!(later);
    let store = |state: &Value| {
        let state = serde_json::to_vec(state).unwrap();
        crate::slot_store::store(&slots.0, "ford", &header, &state).unwrap()
    };
    store(&state);
    assert!(s.execute(slot("load_slot")).is_err());
    assert_eq!(s.cache.rule(), rule);
    state["slot"]["rule"]["identity"] = json!(crate::script::identity(later));
    store(&state);
    let Reply::SlotLoaded(report) = s.execute(slot("load_slot")).unwrap() else {
        panic!("another reply");
    };
    let [unfit] = &report.unfit[..] else {
        panic!("{:?}", report.unfit);
    };
    assert!(unfit.in_force && unfit.text.source == later && unfit.reason.is_some());
    let lost = report.unfit.clone();
    assert_eq!(s.cache.rule().name, "built_in");
    // A save over it does not lose the text.
    s.execute(slot("save_slot")).unwrap();
    s.execute(slot("load_slot")).unwrap();
    assert_eq!(s.cache.slot.unfit(), lost);
    assert_eq!(delivered(&mut s), alone + 1);
    s.execute(back()).unwrap();
    assert!(s.cache.slot.unfit().is_empty());
    drop(s);

    // Of two orders the second is refused, so neither is taken; the script
    // stays. One that never ends is out, and what it had ordered with it.
    let mut s = play(Some("order.reorder(event.request, 1) order.reorder(99, 1)"));
    assert_eq!(delivered(&mut s), alone);
    drop(s);
    // Only the land knows that no building stands there.
    let mut s = play(Some(
        "order.reorder(event.request, 1) order.set_need('plot99', 'ore', 1, 60)",
    ));
    assert_eq!(delivered(&mut s), alone);
    assert_eq!(givers(&mut s), serde_json::Value::Null);
    assert!(s.cache.slot.refused().is_some() && s.cache.slot.failed().is_none());
    s.execute(action(supply())).unwrap();
    assert!(s.cache.slot.refused().is_none());
    assert_eq!(s.cache.rule().name, "edited");
    drop(s);
    // Six looks fit in a tick, and so do six orders to nobody, whatever they
    // are: these are refused as orders. Six searches do not, and the script is
    // out. Of work the rest is left for a later tick.
    for (six, fits) in [
        ("order.duty('plot1.1', false)", true),
        ("order.duty('plot1.1', true)", true),
        ("order.gate('plot1', true)", false),
        ("order.repair('plot1', 'stakes')", true),
    ] {
        let mut s = play(Some(&format!("for _ = 1, 6 do {six} end")));
        assert_eq!(delivered(&mut s), alone);
        let slot = &s.cache.slot;
        assert_eq!(
            (slot.refused().is_some(), slot.failed().is_some()),
            (fits, !fits)
        );
    }
    let mut s = play(Some("order.reorder(event.request, 1) while true do end"));
    assert_eq!(delivered(&mut s), alone);
    assert_eq!(s.cache.rule().name, "built_in");
    let failed = s.cache.slot.failed().unwrap();
    assert!(matches!(failed.failure.at, crate::script::Task::News(_)));
    assert_eq!(givers(&mut s), serde_json::Value::Null);
    s.execute(action(supply())).unwrap();
    assert!(s.cache.slot.failed().is_none());
}

/// A rule hears that time has passed, and takes someone off the job and sends
/// them as the player would. A frame that does not wait for the rule comes to
/// the same delivery, and a load gives no order twice.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_script_sends_someone_once_by_the_way_the_player_would_see() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let start = json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":3}],
        "stock":[{"site":"plot1","good":"grain","units":5}],
        "requests":[{"from":"plot1","to":"plot2","good":"grain","units":5}]}});
    let play = |rule: Option<&str>, patience, until: u32| {
        let mut s = pkg.stream();
        s.cache.saves = Some(slots.0.join("saves"));
        s.execute(action(start.clone())).unwrap();
        if let Some(rule) = rule {
            s.cache.apply_rule(crate::dispatch::Draft::fixture(rule));
        }
        s.cache.patience = patience;
        while s.cache.traffic().unwrap().tick < until.into() {
            let ticks = until - s.cache.traffic().unwrap().tick as u32;
            s.execute(Action::Step { ticks }).unwrap();
        }
        assert!(s.cache.hear_out(None).unwrap());
        s
    };
    let metres = |s: &mut Stream| {
        let walk = s.cache.traffic().unwrap().agents[2].walk.as_ref();
        walk.map(|walk| walk.way.metres())
    };
    // The last of the crew has not set out yet.
    let mut s = play(None, None, 60);
    let sent = who(&mut s, 2);
    for order in [
        json!({"op":"duty","resident":sent,"on":false}),
        json!({"op":"send","resident":sent,"to":{"site":"plot8"}}),
    ] {
        s.execute(action(order)).unwrap();
    }
    let far = metres(&mut s).unwrap();
    drop(s);

    let rule = format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            local at = 0
            for _, one in ask.people() do
                if one.id == '{sent}' then at += 1 end
            end
            local way = ask.way('{sent}', 'plot8').metres
            if at ~= 1 or ask.person('{sent}').off or not way then return end
            if way < {far} - 0.1 or way > {far} + 0.1 then return end
            order.duty('{sent}', false)
            order.send('{sent}', 'plot8')
        end }}"
    );
    // Whom a rule takes off the job on the tick of a look is among those who
    // look then.
    let off = "return { version = 2, every = 60, tick = function(event, ask, order)
        for _, one in ask.people() do
            if ask.person(one.id).doing == 'carrying' then
                order.duty(one.id, false)
                return
            end
        end
    end }";
    let look = |patience| {
        let mut s = play(Some(off), patience, 100);
        kept_sightings(&mut s)["look"].clone()
    };
    let waited = look(None);
    assert!(waited["answer"][0]["by"].is_string(), "{waited}");
    assert_eq!(look(Some(std::time::Duration::ZERO)), waited);
    let mut hasty = play(Some(&rule), Some(std::time::Duration::ZERO), 600);
    let hurried = told(&mut hasty);
    drop(hasty);
    let mut s = play(Some(&rule), None, 600);
    assert!(metres(&mut s).is_some());
    assert_eq!(told(&mut s), hurried);
    let orders = |s: &mut Stream| {
        let trace = s.execute(action(json!({"op":"custody_trace"}))).unwrap();
        serde_json::to_value(trace).unwrap()["orders"].clone()
    };
    let given = orders(&mut s);
    assert_eq!(given.as_array().unwrap().len(), 2, "{given}");
    assert_eq!(given[1]["by"]["on"]["tick"]["tick"], given[1]["tick"]);
    for op in ["save_slot", "load_slot"] {
        s.execute(action(json!({"op":op,"slot":"watch"}))).unwrap();
    }
    assert_eq!(orders(&mut s), given);
    assert!(metres(&mut s).is_some());

    // Another script puts back whom that one took off, once, and leaves
    // alone whom the player told since.
    let takes_over = format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            local now = ask.person('{sent}')
            if now.off and now.told_by ~= 'player' then order.duty('{sent}', true) end
        end }}"
    );
    let rule = crate::dispatch::Draft::fixture(&takes_over);
    s.cache.apply_rule(rule);
    let later = |s: &mut Stream| {
        let until = s.cache.traffic().unwrap().tick + 130;
        while s.cache.traffic().unwrap().tick < until {
            s.execute(Action::Step { ticks: 10 }).unwrap();
        }
        orders(s).as_array().unwrap().len()
    };
    assert_eq!(later(&mut s), 3);
    let people = [&sent, &who(&mut s, 1)];
    s.execute(action(json!({"op":"group","people":people,"order":"hold"})))
        .unwrap();
    assert_eq!(later(&mut s), 4);
}

/// A rule hears whom a scout saw once the scout is home and not before, and
/// what it asks then is what the player reads. A frame that does not wait for
/// the rule comes to the same.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_script_hears_of_a_sighting_when_it_is_told_and_sees_what_a_player_sees() {
    use crate::traffic::walk::Place;
    let pkg = river_valley();
    let play = |patience| {
        let mut s = pkg.stream();
        bread_without(&mut s, [0]);
        let scout = who(&mut s, 0);
        for at in [[112., 0.], [115., 3.]] {
            let kind = "stranger".parse().unwrap();
            s.execute(Action::PutPerson { kind, at }).unwrap();
        }
        // Whatever is known too early, or not as it was told, stops the rule.
        s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
            "return {{ version = 2, every = 60,
                tick = function(event, ask)
                    local there = ask.ground(112, 0, 8)
                    local known = #ask.sightings() + #there.people
                    for _, one in ask.people() do
                        if one.kind == 'stranger' then known += 1 end
                    end
                    local walks = ask.person('{scout}').doing == 'walking'
                    if walks and known > 0 then known.early() end
                end,
                sighting = function(event, ask, order)
                    local one = event.people[1]
                    local there = ask.ground(one.x, one.z)
                    if #event.people ~= 2 or #ask.sightings() ~= 2
                        or event.by ~= '{scout}' or one.told ~= event.time or one.seen >= one.told
                        or one.age ~= (one.told - one.seen) // 1
                        or there.told ~= 1 or there.people[1].who ~= one.who
                    then one.wrong() end
                    local now = ask.person(one.who)
                    if now.x ~= one.x or now.z ~= one.z or now.age ~= one.age
                        or now.doing or now.off ~= nil or now.fallen ~= nil
                        or not ask.way(one.who, 'plot8').metres
                    then now.wrong() end
                    local units = 1
                    if ask.sight('watch', 128, -31).look == 'seen' then units += 4 end
                    order.reorder(0, units)
                end }}"
        )));
        s.cache.patience = patience;
        let send = |s: &mut Stream, to| {
            assert!(s.cache.hear_out(None).unwrap());
            let resident = scout.clone();
            s.execute(Action::Send { resident, to }).unwrap();
        };
        // To the very tick. A step on which the rule is still heard plays none.
        let until = |s: &mut Stream, done: &dyn Fn(&Stream) -> bool| {
            while !done(s) {
                s.execute(Action::Step { ticks: 1 }).unwrap();
                assert!(s.cache.trial_tick().unwrap() < 24_000);
            }
        };
        send(&mut s, Place::Ground([108., -34.]));
        until(&mut s, &|s| {
            let t = s.cache.delivery().unwrap();
            stands(t, t.seat(&scout).unwrap())
        });
        send(&mut s, Place::Site("plot12".into()));
        until(&mut s, &|s| {
            s.cache.slot.failed().is_some() || s.cache.orders().any(|o| o.by.is_some())
        });
        assert!(
            s.cache.slot.failed().is_none(),
            "{:?}",
            s.cache.slot.failed()
        );
        let given = s.cache.orders().find(|o| o.by.is_some()).expect("an order");
        let (tick, given) = (given.tick, serde_json::to_value(given).unwrap());
        (s, tick, given)
    };
    let (_, _, hurried) = play(Some(std::time::Duration::ZERO));
    let (mut s, tick, given) = play(None);
    assert_eq!(given, hurried);
    let told = s.cache.told(None, None).unwrap().sightings;
    assert_eq!(
        given["by"]["on"]["sighting"]["people"]
            .as_array()
            .unwrap()
            .len(),
        told.len()
    );
    assert_eq!(told[0].reported.unwrap().tick, s.cache.now().tick);
    // The clock stands at the tick of the telling.
    assert_eq!(s.cache.traffic().unwrap().tick, tick);
    let tower = crate::regions::Viewer::Tower("watch".into());
    let point = s
        .cache
        .sight(&tower, Some(([128., -31.].into(), None)))
        .unwrap();
    let point = u32::from(point.point.unwrap().look == crate::sight::Look::Seen);
    assert_eq!(given["order"]["units"], 1 + 4 * point);
    // Whoever tells the valley nothing tells a rule nothing of what they see.
    s.cache.apply_rule(crate::dispatch::Draft::fixture(
        "return { version = 2, every = 60, tick = function(event, ask, order)
            for _, one in ask.people() do
                if one.kind == 'stranger' then order.reorder(0, #ask.sight(one.id, 0, 0).look) end
            end
        end }",
    ));
    let orders = s.cache.orders().count();
    s.execute(Action::Step { ticks: 60 }).unwrap();
    assert!(s.cache.slot.failed().is_some() && s.cache.orders().count() == orders);
    // Nor is anybody sent to strike whom it was only told of.
    let own = who(&mut s, 0);
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            order.strike('{own}', ask.sightings()[1].who)
        end }}"
    )));
    s.execute(Action::Step { ticks: 60 }).unwrap();
    let refused = s.cache.slot.refused().expect("a refusal");
    assert!(refused.reason.contains("told"), "{}", refused.reason);
}

/// What stands round somebody in the street is what they see within so many
/// metres, the houses beside them first, and nothing further off.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_script_sees_what_stands_round_somebody_the_nearest_first() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    s.execute(bread(0)).unwrap();
    let (kind, at) = ("villager".parse().unwrap(), [138., -13.]);
    s.execute(Action::PutPerson { kind, at }).unwrap();
    s.cache.apply_rule(crate::dispatch::Draft::fixture(
        "return { version = 2, every = 60, tick = function(event, ask, order)
            local seen = ask.seen('villager#1', 15)
            local beside = { plot4 = true, plot6 = true }
            if not (beside[seen[1]] and beside[seen[2]]) then seen.wrong() end
            for _, one in seen do
                if one == 'plot1' or one == 'plot12' then seen.far() end
            end
            if #ask.seen('villager#1', 0) > 0 then seen.none() end
            order.reorder(0, #seen)
        end }",
    ));
    s.execute(Action::Step { ticks: 60 }).unwrap();
    let failed = s.cache.slot.failed();
    assert!(failed.is_none(), "{failed:?}");
    let given = s.cache.orders().find(|o| o.by.is_some()).expect("an order");
    let units = serde_json::to_value(given).unwrap()["order"]["units"].clone();
    assert!(units.as_u64().is_some_and(|n| n >= 2), "{units}");
}

/// Somebody nobody told of is nobody, whatever a script asks or orders: a
/// valley where they stand answers it as one where nobody ever came.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_script_cannot_tell_who_was_not_told_of_from_nobody() {
    let pkg = river_valley();
    // What it finds goes into the units it orders.
    let probes = [
        "order.reorder(0, 1 + #ask.people())",
        "ask.person('stranger#1')",
        "ask.way('stranger#1', 'plot8')",
        "ask.sight('stranger#1', 112, 0)",
        "order.reorder(0, ask.way('plot8', 112, 0).metres * 1000 // 1)",
        "order.duty('stranger#1', false)",
        "order.send('stranger#1', 112, 0)",
        "order.strike('stranger#1', 'watch2-b3', 'stakes')",
        "order.strike('{own}', 'stranger#1')",
        "local no = order.group({'{own}', 'stranger#1'}, 'go', 134, -27)
            for n, one in no do order.reorder(0, 100 * n + #one.person + #one.why) end",
        // The same id where a building is asked for.
        "for n, one in order.group({'{own}'}, 'go', 'stranger#1') do
            order.reorder(0, 100 * n + #one.why)
        end",
        "order.duty('{own}', false) order.send('{own}', 'stranger#1')",
        "order.reorder(0, #ask.way('{own}', 'stranger#1').refusal)",
        "order.set_need('stranger#1', 'bread', 0, 0)",
        // Neither of the two whom a job is about, nor who has one.
        "order.employ('stranger#1', 'plot2', 'flour')",
        "order.duty('{own}', false) order.employ('{own}', 'plot2', 'flour', 'stranger#1')",
        "for _, place in ask.places() do
            order.reorder(0, #(place.who or '') + #(place.comes or '') + 1)
        end",
    ];
    let answers = |stands: bool| {
        let mut s = pkg.stream();
        bread_without(&mut s, [0]);
        let own = who(&mut s, 0).to_string();
        if stands {
            striker(&mut s, [112., 0.]);
        }
        let answer = |s: &mut Stream, script: String| {
            s.cache.apply_rule(crate::dispatch::Draft::fixture(&script));
            let before = s.cache.orders().count();
            s.execute(Action::Step { ticks: 60 }).unwrap();
            let orders = s.cache.orders().skip(before);
            let orders: Vec<_> = orders.map(|o| format!("{:?}", o.order)).collect();
            let slot = &s.cache.slot;
            let failed = slot.failed().map(|f| f.failure.reason.clone());
            let refused = slot.refused().map(|r| r.reason.clone());
            assert!(!orders.is_empty() || failed.is_some() || refused.is_some());
            (orders, failed, refused)
        };
        let all = probes.map(|probe| {
            let tick = format!(
                "tick = function(event, ask, order) {} end",
                probe.replace("{own}", &own)
            );
            answer(
                &mut s,
                format!("return {{ version = 2, every = 60, {tick} }}"),
            )
        });
        // The same id where somebody who can strike looks for a site.
        striker(&mut s, [100., 4.]);
        if stands {
            let (kind, at) = ("villager".parse().unwrap(), [112., 6.]);
            s.execute(Action::PutPerson { kind, at }).unwrap();
        }
        let site = "return { version = 2, every = 60, voices = { { kinds = { 'stranger' },
            tick = function(event, ask, order)
                order.strike(ask.people()[1].id, 'villager#1', 'stakes')
            end } } }";
        let site = answer(&mut s, site.into());
        assert!(site.2.is_some(), "{site:?}");
        // Who works where is the valley's to know.
        let work = "return { version = 2, every = 60, voices = { { kinds = { 'stranger' },
            tick = function(event, ask) ask.places() end } } }";
        let work = answer(&mut s, work.into());
        assert!(work.1.is_some(), "{work:?}");
        // A seat at home shows nobody either.
        let mut seats = s.cache.traffic().unwrap().agents.iter();
        let home = seats.find(|a| a.rests_indoors() && a.home.is_some());
        let home = home.unwrap().person.as_ref().unwrap().to_string();
        let [home, never] = [&home, "plot99.1"].map(|id| {
            let asks = format!(
                "return {{ version = 2, every = 60, voices = {{ {{ kinds = {{ 'stranger' }},
                    tick = function(event, ask)
                        for _, one in ask.people() do if one.id == '{id}' then event.wrong() end end
                        ask.person('{id}')
                    end }} }} }}"
            );
            answer(&mut s, asks).1.unwrap().replace(id, "them")
        });
        assert_eq!(home, never);
        (all, [site, work])
    };
    let (there, never) = (answers(true), answers(false));
    for (n, probe) in probes.iter().enumerate() {
        assert_eq!(there.0[n], never.0[n], "{probe}");
    }
    assert_eq!(there.1, never.1);
}

/// A guard who fell keeps no other from being put back, and what they saw is
/// told by nobody. Whoever the player orders to strike was told by the player.
/// A blow tells each voice of its own people and of nobody else.
#[cfg(all(feature = "luau-dispatch", feature = "viewer"))]
#[test]
fn a_script_goes_on_without_who_fell_and_knows_who_ordered_a_strike() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, []);
    let foe = striker(&mut s, [100., 20.]);
    let two = [0, 1].map(|seat| who(&mut s, seat));
    let [scout, other] = &two;
    let off = |t: &crate::traffic::Traffic, id| t.agents[t.seat(id).unwrap()].off;
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            for _, id in {{'{scout}', '{other}'}} do
                if not ask.person(id).off then
                    order.duty(id, false)
                    order.send(id, 104, 22)
                end
            end
        end }}"
    )));
    step_until(&mut s, |t| {
        two.iter()
            .all(|id| off(t, id) && stands(t, t.seat(id).unwrap()))
    });
    assert!(s.cache.untold(scout).unwrap().is_some());
    strike(&mut s, &foe, crate::harm::Target::Person(scout.clone())).unwrap();
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60,
            tick = function(event, ask)
                if ask.person('{scout}').told_by == 'player' then ask.wrong() end
            end,
            strike = function(event, ask)
                if event.person ~= '{scout}' or event.by or not event.left then ask.wrong() end
            end,
            voices = {{ {{ kinds = {{ 'stranger' }}, tick = function(event, ask)
                local foe = ask.person('{foe}')
                if foe.told_by ~= 'player' or foe.told_at >= event.time then ask.wrong() end
            end, strike = function(event, ask, order)
                if event.by ~= '{foe}' then ask.wrong() end
                for _, of in {{ 'harm', 'left', 'takes' }} do
                    if (event[of] == nil) ~= (event.person == nil) then ask.wrong() end
                end
                order.group({{ event.person or 'nobody#1' }}, 'hold')
            end }} }} }}"
    )));
    step_until(&mut s, |t| {
        t.agents[t.seat(scout).unwrap()].fallen.is_some()
    });
    let heard = |s: &Stream| s.cache.slot.refused().map(|r| r.reason.clone());
    assert!(heard(&s).is_some_and(|why| why.contains("nobody#1")));
    // The valley hears nothing of what they do to each other.
    let at = s.cache.traffic().unwrap().body(0).unwrap();
    let other_foe = striker(&mut s, [at.x + 3., at.z + 3.]);
    strike(&mut s, &foe, crate::harm::Target::Person(other_foe.clone())).unwrap();
    let given = s.cache.orders().count();
    step_until(&mut s, |t| {
        t.agents[t.seat(&other_foe).unwrap()].fallen.is_some()
    });
    assert!(s.cache.orders().count() > given, "their own voice does");
    assert!(s.cache.slot.failed().is_none(), "the rule went wrong");
    assert!(s.cache.untold(scout).unwrap().is_none());
    assert_eq!(s.cache.lost_news(), std::slice::from_ref(scout));

    let stand_to = include_str!("../../../../../assets/scripts/stand-to.luau");
    s.cache
        .apply_rule(crate::dispatch::Draft::fixture(stand_to));
    s.execute(Action::Step { ticks: 600 }).unwrap();
    let t = s.cache.traffic().unwrap();
    assert!(off(t, scout) && !off(t, other));
    assert!(s.cache.slot.refused().is_none() && s.cache.slot.failed().is_none());
}

/// The shipped script gives the place of whoever fell to somebody without
/// work. A later order of one hearing goes by the earlier ones, new things are
/// built as work, and one refused order drops all that came with it.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_script_gives_work_on_and_has_new_things_built() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    s.execute(bread(1)).unwrap();
    let [miller, baker] = [6, 7].map(|seat| who(&mut s, seat));
    let foe = striker(&mut s, [106., 20.]);
    let off = |who: &crate::PersonId| json!({"op":"duty","resident":who,"on":false});
    run(&mut s, off(&baker));
    let to = json!({"ground":[100,20]});
    run(&mut s, json!({"op":"send","resident":baker,"to":to}));
    s.cache
        .apply_rule(crate::dispatch::Draft::shipped("stand_in"));
    step_until(&mut s, |t| stands(t, 7));
    // Whoever is only off the job keeps their place.
    let given = |s: &Stream| {
        let last = s.cache.orders().rev().find(|o| o.by.is_some())?;
        Some((last.order.clone(), last.by?.on.clone()))
    };
    assert!(given(&s).is_none());
    strike(&mut s, &foe, crate::harm::Target::Person(baker.clone())).unwrap();
    step_until(&mut s, |t| {
        t.agents[7].person.as_ref().is_some_and(|p| *p != baker)
    });
    let second = who(&mut s, 7);
    let (order, on) = given(&s).unwrap();
    assert!(matches!(on, crate::script::News::Tick(_)));
    assert!(matches!(order, Action::Employ { resident, .. } if resident == second));

    let job = |s: &Stream, id: &crate::PersonId| {
        let p = s.cache.person(id).unwrap();
        (p.work, p.makes)
    };
    let [mill, bakery] = [&miller, &second].map(|id| job(&s, id));
    let idle = (s.cache.listing().unwrap().into_iter())
        .find(|p| p.work.is_none() && p.home.is_some())
        .unwrap()
        .id;
    run(&mut s, off(&miller));
    run(&mut s, off(&second));
    // One hearing of these orders.
    let hear = |s: &mut Stream, orders: &str| {
        s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
            "return {{ version = 2, every = 60, tick = function(event, ask, order)
                {orders}
            end }}"
        )));
        run(s, json!({"op":"step","ticks":60}));
        assert!(
            s.cache.slot.failed().is_none(),
            "{:?}",
            s.cache.slot.failed()
        );
        s.cache.slot.refused().is_none()
    };
    let swap = format!("order.employ('{idle}', 'plot2', 'flour', '{miller}')");
    let far = format!("{swap} order.building('shop', 'workshop', 9000, 6)");
    assert!(!hear(&mut s, &far));
    assert_eq!(
        (job(&s, &idle), job(&s, &miller)),
        ((None, None), mill.clone())
    );
    // The miller has no work by the time that they get the bakery.
    let both = format!("{swap} order.employ('{miller}', 'plot3', 'bread', '{second}')");
    assert!(hear(&mut s, &both));
    for (id, has) in [(&idle, &mill), (&miller, &bakery), (&second, &(None, None))] {
        assert_eq!(&job(&s, id), has, "{id}");
    }
    let build = "order.building('shop', 'workshop', 124, 6)
        order.wall('w1', 'palisade', {107, -80, 107, -74, 107, -58}, {107, -70})";
    assert!(hear(&mut s, build), "{:?}", s.cache.slot.refused());
    let builds = s.cache.traffic().unwrap().builds();
    assert!(builds.len() == 2 && builds.iter().all(|b| b.open()));
    assert!(!s.navigation().unwrap().paths.contains_key("shop"));
}

/// The shipped script has strangers strike a palisade until it is down, hears
/// the blow that broke it and sends them through by one order. A group order
/// that one of them cannot follow names them and moves nobody, and the rest
/// may still be ordered; any other refused order drops the lot. A script reads
/// what a panel is made of, and the part somebody strikes at.
#[cfg(all(feature = "luau-dispatch", feature = "viewer"))]
#[test]
fn a_script_hears_a_breach_goes_through_it_and_learns_who_cannot() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, []);
    let raid = [[112., 0.], [112., 4.], [108., 2.]].map(|at| striker(&mut s, at));
    let working = who(&mut s, 0);
    let off = |s: &mut Stream| {
        let t = s.cache.traffic().unwrap();
        t.agents[t.seat(&working).unwrap()].off
    };
    let part = "ask.part('watch2-b3', 'stakes')";
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            local no = order.group({{'{working}', 'stranger#77'}}, 'go', 134, -27)
            local up = ask.parts('watch2-b3')
            if #no ~= 1 or no[1].person ~= 'stranger#77' or {part}.left ~= {part}.takes
                or #up ~= 2 or #up[1].on ~= 0 or up[2].on[1] ~= up[1].part
            then no.wrong() end
        end, voices = {{ {{ kinds = {{ 'stranger' }}, tick = function(event, ask, order)
            order.group({{'{}'}}, 'hold')
        end }} }} }}",
        raid[0]
    )));
    s.execute(Action::Step { ticks: 60 }).unwrap();
    let given = s.cache.orders().map(|o| o.order.told());
    let given: Vec<Vec<_>> = given
        .map(|who| who.into_iter().cloned().collect())
        .collect();
    assert_eq!(given.last().unwrap(), &raid[..1]);
    let by = s.cache.orders().last().unwrap().by.unwrap();
    assert_eq!(by.voice, ["stranger".parse().unwrap()]);
    assert!(s.cache.slot.refused().is_some() && !off(&mut s));

    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            order.group({{'{working}'}}, 'hold')
            order.strike('{working}', '{working}')
            for _, one in order.group({{'{working}'}}, 'hold') do one.wrong() end
        end }}"
    )));
    s.execute(Action::Step { ticks: 60 }).unwrap();
    assert!(
        s.cache.slot.failed().is_none(),
        "{:?}",
        s.cache.slot.failed()
    );
    assert!(s.cache.slot.refused().is_some() && !off(&mut s));
    assert_eq!(s.cache.orders().count(), given.len());

    // A roster that is no list of names is refused, never cut short.
    for roster in ["[1] = a, [3] = a", "a, [3] = b", "a, first = b", "a, 7"] {
        s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
            "local a, b = '{working}', '{}'
            return {{ version = 2, every = 60, tick = function(event, ask, order)
                order.group({{{roster}}}, 'hold')
            end }}",
            raid[0]
        )));
        s.execute(Action::Step { ticks: 60 }).unwrap();
        assert!(s.cache.slot.failed().is_none(), "{roster}");
        assert!(s.cache.slot.refused().is_some(), "{roster}");
        assert_eq!(s.cache.orders().count(), given.len(), "{roster}");
    }

    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, voices = {{ {{ kinds = {{ 'stranger' }},
            tick = function(event, ask, order)
                local aim = ask.person('{0}').striking
                if aim == nil then
                    order.strike('{0}', 'watch2-b3', 'stakes')
                elseif aim.site ~= 'watch2-b3' or aim.part ~= 'stakes' then
                    aim.wrong()
                end
            end }} }} }}",
        raid[0]
    )));
    s.execute(Action::Step { ticks: 120 }).unwrap();
    assert!(
        s.cache.slot.failed().is_none(),
        "{:?}",
        s.cache.slot.failed()
    );
    assert_eq!(s.cache.orders().count(), given.len() + 1);

    s.cache
        .apply_rule(crate::dispatch::Draft::shipped("breach"));
    let through = |t: &crate::traffic::Traffic| {
        raid.iter().all(|id| {
            let seat = t.seat(id).unwrap();
            stands(t, seat) && t.agents[seat].at().unwrap().x > 120.
        })
    };
    step_until(&mut s, through);
    assert!(
        s.cache.slot.failed().is_none(),
        "{:?}",
        s.cache.slot.failed()
    );
    let orders: Vec<_> = s.cache.orders().collect();
    let last = orders.last().unwrap();
    let Some(crate::script::News::Strike(news)) = last.by.map(|by| &by.on) else {
        panic!("{last:?}");
    };
    assert_eq!(news.blow.outcome, crate::harm::Outcome::Breaks);
    assert_eq!(
        (news.blow.tick, last.order.told()),
        (last.tick, raid.iter().collect())
    );

    // Whoever puts it up again has that for work, though they are on no crew:
    // called away they are off it, and the same script stands them down.
    let work = json!({"kind":"repair","id":"watch2-b3","part":"stakes"});
    let takes = json!({"goods":[],"ticks":1200});
    s.execute(action(json!({"op":"order_work","work":work,"takes":takes})))
        .unwrap();
    step_until(&mut s, |t| t.builds()[0].phase.name() == "runs");
    let builder = s.cache.traffic().unwrap().builds()[0].worker.clone();
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            local one = ask.person('{0}')
            if not one.told_by and one.doing ~= 'working' then one.wrong() end
            order.group({{'{0}'}}, one.off and 'stand_down' or 'hold')
        end }}",
        builder.unwrap()
    )));
    for away in [true, false] {
        s.execute(Action::Step { ticks: 60 }).unwrap();
        assert!(s.cache.slot.failed().is_none(), "at work, or not");
        assert_eq!(s.cache.traffic().unwrap().builds()[0].resting, away);
    }
}

/// Nobody walks to work where raiders strike. The siege calls off the repairs
/// that are open at dusk, more than one tick has steps for, over a few looks.
/// One that the player orders at night is worked on, and called off once its
/// builder has fallen, so that nobody else is sent there.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_siege_calls_a_repair_off_at_dusk_and_once_its_builder_has_fallen() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    run(&mut s, json!({"op":"start_work"}));
    run(&mut s, json!({"op":"set_day_length","minutes":24}));
    run(&mut s, json!({"op":"set_time","minute":1075}));
    s.cache
        .apply_rule(crate::dispatch::Draft::shipped("river_siege"));
    let repair = |id: &str, part: &str| {
        json!({"op":"order_work","work":{"kind":"repair","id":id,"part":part},
            "takes":{"goods":[],"ticks":100_000}})
    };
    let houses =
        ["plot4", "plot6", "plot7", "plot8", "plot10", "plot11"].map(|id| (id, "wall_front"));
    let open = [("watch2-b3", "stakes")].into_iter().chain(houses);
    for (id, part) in open.clone() {
        run(&mut s, json!({"op":"break","id":id,"part":part}));
        run(&mut s, repair(id, part));
    }
    step_until(&mut s, |t| t.builds().iter().all(|b| !b.open()));

    run(&mut s, repair("watch2-b3", "stakes"));
    fn night(t: &crate::traffic::Traffic) -> &crate::traffic::build::Build {
        t.builds().last().unwrap()
    }
    step_until(&mut s, |t| night(t).phase.name() == "runs");
    let builder = night(s.cache.traffic().unwrap()).worker.clone();
    let foe = striker(&mut s, [112., 0.]);
    strike(&mut s, &foe, crate::harm::Target::Person(builder.unwrap())).unwrap();
    step_until(&mut s, |t| !night(t).open());
    run(&mut s, json!({"op":"step","ticks":3600}));
    let agents = s.cache.traffic().unwrap().agents.iter();
    assert_eq!(agents.filter(|a| a.fallen.is_some()).count(), 1);
    let off = |o: &crate::regions::Ordered| matches!(o.order, Action::CancelWork { .. });
    assert_eq!(s.cache.orders().filter(off).count(), open.count() + 1);
    assert!(s.cache.slot.refused().is_none() && s.cache.slot.failed().is_none());
}

/// More raiders than one wave stand in the settlement by day, none of them told
/// to strike: all go back to the hollow, a wave at a look, each sent once.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_siege_sends_every_raider_in_the_settlement_home_by_day() {
    use glam::Vec3Swizzles;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    run(&mut s, json!({"op":"start_work"}));
    run(&mut s, json!({"op":"set_day_length","minutes":24}));
    run(&mut s, json!({"op":"set_time","minute":480}));
    let band: Vec<_> = (0..6)
        .map(|i| striker(&mut s, [128. + 3. * f64::from(i), -13.]))
        .collect();
    s.cache
        .apply_rule(crate::dispatch::Draft::shipped("river_siege"));
    let hollow = glam::DVec2::new(108., 2.);
    step_until(&mut s, |t| {
        band.iter().all(|id| {
            let seat = t.seat(id).unwrap();
            let home = |at: glam::DVec3| at.xz().distance(hollow) <= 13.;
            stands(t, seat) && t.agents[seat].at().is_some_and(home)
        })
    });
    // One who cannot go with their wave holds until they can.
    let sent = s.cache.orders().filter_map(|o| match o.order {
        Action::Group { people, order } => Some((people.clone(), order.clone())),
        _ => None,
    });
    let sent: Vec<_> = sent.collect();
    for id in &band {
        let to = |order: &crate::traffic::group::GroupOrder| {
            matches!(order, crate::traffic::group::GroupOrder::Go(_))
        };
        let go = sent
            .iter()
            .filter(|(people, order)| people.contains(id) && to(order));
        assert_eq!(go.count(), 1, "{sent:?}");
    }
    assert!(s.cache.slot.failed().is_none());
}

/// Raiders in a closed ring of palisade have no way to the street while its
/// gate is shut: at night they break what hides the street from them and go
/// through, three waves of them as well as one. With the gate open they walk
/// out by it and break nothing.
#[cfg(feature = "luau-dispatch")]
#[test]
fn raiders_break_out_of_a_ring_only_while_its_gate_is_shut() {
    use glam::Vec3Swizzles;
    let aim = glam::DVec2::new(138., -13.);
    for shut in [true, false] {
        let pkg = river_valley();
        let mut s = pkg.stream();
        let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
        run(&mut s, json!({"op":"start_work"}));
        run(&mut s, json!({"op":"set_day_length","minutes":24}));
        run(&mut s, json!({"op":"set_time","minute":1310}));
        run(
            &mut s,
            json!({"op":"wall","id":"ring","kit":"palisade",
                "points":[[80,-4],[96,-4],[96,12]],"openings":[[96,6]]}),
        );
        run(
            &mut s,
            json!({"op":"wall","id":"ring2","kit":"palisade",
                "points":[[95,12],[80,12],[80,-3]]}),
        );
        if shut {
            run(
                &mut s,
                json!({"op":"gate_closure","id":"ring-gate1","action":"close"}),
            );
        }
        let mut spots = vec![[86., 2.], [88., 4.], [90., 6.]];
        if shut {
            spots.extend([[83., -1.], [83., 3.], [83., 7.], [83., 10.], [86., 8.]]);
            spots.extend([[88., 10.], [92., 0.], [92., 9.], [94., 2.]]);
        }
        let band: Vec<_> = spots.into_iter().map(|at| striker(&mut s, at)).collect();
        s.cache
            .apply_rule(crate::dispatch::Draft::shipped("river_siege"));
        step_until(&mut s, |t| {
            let there = |at: glam::DVec3| at.xz().distance(aim) <= 20.;
            (band.iter()).any(|id| t.agents[t.seat(id).unwrap()].at().is_some_and(there))
        });
        let Reply::Losses(lost) = s.execute(Action::ShowLosses { since: Some(0.) }).unwrap() else {
            panic!("another reply");
        };
        let ring = lost.broken.iter().filter(|b| b.site.starts_with("ring"));
        assert_eq!(ring.count(), lost.broken.len(), "{:?}", lost.broken);
        assert_eq!(!lost.broken.is_empty(), shut, "{:?}", lost.broken);
        assert!(s.cache.slot.failed().is_none());
    }
}

/// The siege's own start closes the settlement: the raiders have a way to the
/// street by its open gate, and none once that is shut. Then the panel that one
/// strikes comes down, wherever the carriers stand whom the gate shuts out.
#[test]
fn a_siege_starts_closed_and_its_wall_falls_past_whoever_is_shut_out() {
    use glam::Vec3Swizzles;
    let starts = include_str!("../../../../../assets/starts.json");
    let starts: Vec<Value> = serde_json::from_str(starts).unwrap();
    let siege = starts.iter().find(|s| s["name"] == "A siege on the river");
    let opening = siege.unwrap()["opening"].as_array().unwrap();
    let foe: crate::PersonId = "stranger#1".parse().unwrap();
    // On the road up to the gate, and close before it.
    for z in [-38., -31.] {
        let pkg = river_valley();
        let mut s = pkg.stream();
        s.execute(action(json!({"op":"start_work"}))).unwrap();
        for order in opening {
            s.execute(action(order.clone())).unwrap();
        }
        let seat = s.cache.traffic().unwrap().seat(&foe).unwrap();
        let street = [138., -13.];
        assert!(on_foot(&mut s, seat, street).is_some());
        let near = glam::DVec2::new(136., z);
        step_until(&mut s, |t| {
            let close = |at: glam::DVec3| at.xz().distance(near) <= 1.5;
            (0..crews(t)).any(|i| t.agents[i].at().is_some_and(close))
        });
        let shut = json!({"op":"gate_closure","id":"watch-gate1","action":"close"});
        s.execute(action(shut)).unwrap();
        assert_eq!(on_foot(&mut s, seat, street), None);
        let panel = json!({"part":{"site":"watch2-b3","part":"stakes"}});
        strike(&mut s, &foe, serde_json::from_value(panel).unwrap()).unwrap();
        for _ in 0..100 {
            s.execute(Action::Step { ticks: 60 }).unwrap();
        }
        assert!(on_foot(&mut s, seat, street).is_some(), "shut out at {z}");
    }
}

/// Once all of a house have fallen the siege still ends the day's meals in every
/// other house, and begins them there at dawn.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_siege_feeds_the_other_houses_once_all_of_one_have_fallen() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    run(&mut s, json!({"op":"start_work"}));
    let house = ["plot6.1", "plot6.2"].map(|id| id.parse::<crate::PersonId>().unwrap());
    s.execute(group_order(&house, json!({"go":{"ground":[104.,22.]}})))
        .unwrap();
    stops(&mut s, &house);
    for (one, at) in house.iter().zip([[100., 20.], [102., 18.]]) {
        let foe = striker(&mut s, at);
        strike(&mut s, &foe, crate::harm::Target::Person(one.clone())).unwrap();
        step_until(&mut s, |t| t.agents[t.seat(one).unwrap()].fallen.is_some());
    }
    s.cache
        .apply_rule(crate::dispatch::Draft::shipped("river_siege"));
    run(&mut s, json!({"op":"set_day_length","minutes":24}));
    for (minute, ends) in [(355, false), (1065, true)] {
        run(&mut s, json!({"op":"set_time","minute":minute}));
        run(&mut s, json!({"op":"step","ticks":600}));
        assert!(s.cache.slot.refused().is_none() && s.cache.slot.failed().is_none());
        let meals = s.cache.orders().filter_map(|o| match o.order {
            Action::SetNeed { site, schedule, .. } => Some((site.clone(), schedule.is_none())),
            _ => None,
        });
        let fed: std::collections::BTreeSet<_> = meals.filter(|m| m.1 == ends).collect();
        assert_eq!(fed.len(), 8, "{fed:?}");
        assert!(fed.iter().all(|(site, _)| site != "plot6"));
    }
    assert_eq!(s.cache.rule().name, "river_siege");
}

/// Who fell and what broke is the valley's to know: it outlives a delivery and
/// a load, and a script reads what the player does, but for a fall between two
/// others. What an undo took back is not listed, and an answer that reaches
/// past the bound, or into a save from before any of it was kept, says so.
#[cfg(feature = "luau-dispatch")]
#[test]
fn what_was_lost_outlives_a_delivery_and_a_script_reads_what_the_player_does() {
    use crate::{regions::Stands, traffic::still::Why};
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let lost = |s: &mut Stream, since| {
        let since = Some(since);
        match s.execute(Action::ShowLosses { since }).unwrap() {
            Reply::Losses(lost) => lost,
            _ => panic!("another reply"),
        }
    };
    let start = json!({"op":"start_work"});
    run(&mut s, start.clone());
    let t = s.cache.traffic().unwrap();
    let seat = (0..crews(t)).find(|&seat| t.works_on(seat).is_some());
    let baker = who(&mut s, seat.unwrap());
    let [foe, rival] = [[100., 20.], [102., 18.]].map(|at| striker(&mut s, at));
    run(&mut s, json!({"op":"duty","resident":&baker,"on":false}));
    let out = json!({"ground":[104,22]});
    run(&mut s, json!({"op":"send","resident":&baker,"to":out}));
    step_until(&mut s, |t| stands(t, t.seat(&baker).unwrap()));
    for (by, who) in [(&foe, &baker), (&rival, &foe)] {
        strike(&mut s, by, crate::harm::Target::Person(who.clone())).unwrap();
        step_until(&mut s, |t| t.agents[t.seat(who).unwrap()].fallen.is_some());
    }
    let stakes = json!({"op":"break","id":"watch2-b3","part":"stakes"});
    run(&mut s, stakes.clone());
    assert_eq!(lost(&mut s, 0.).broken.len(), 1);
    run(&mut s, json!({"op":"undo_layout"}));
    assert!(lost(&mut s, 0.).broken.is_empty());
    run(&mut s, stakes);

    let night = lost(&mut s, 0.);
    let ([fell, other], [broke]) = (&night.fallen[..], &night.broken[..]) else {
        panic!("{night:?}");
    };
    assert!(fell.person == baker && fell.work.is_some() && fell.home.is_some());
    assert!(other.person == foe && other.kind.name() == "stranger" && other.home.is_none());
    assert!(broke.now == Stands::Down && broke.order.is_none());
    let stops = |s: &&crate::traffic::still::Still| s.why == Why::Fell;
    let who = &night.still.iter().find(stops).unwrap().who;
    assert_eq!(who[..], *std::slice::from_ref(&baker));
    let later = other.at.minutes() + 1.;
    assert!(lost(&mut s, later).fallen.is_empty());

    run(&mut s, json!({"op":"save_slot","slot":"night"}));
    let dawn = |s: &mut Stream| {
        run(s, start.clone());
        let work = json!({"kind":"repair","id":"watch2-b3","part":"stakes"});
        run(s, json!({"op":"order_work","work":work}));
        run(s, json!({"op":"step","ticks":600}));
        lost(s, 0.)
    };
    let read = dawn(&mut s);
    assert_eq!(read.fallen, night.fallen);
    assert!(read.broken[0].at == broke.at && read.broken[0].order.is_some());
    run(&mut s, json!({"op":"load_slot","slot":"night"}));
    assert_eq!(dawn(&mut s), read);

    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            local lost = ask.losses(0)
            local fell, broke = lost.fallen[1], lost.broken[1]
            if fell.who ~= '{baker}' or #lost.fallen > 1 or not broke.order or #ask.losses(event.time).fallen > 0
            then lost.wrong() end
            order.show_losses(event.time)
        end }}"
    )));
    run(&mut s, json!({"op":"step","ticks":60}));
    let slot = &s.cache.slot;
    assert!(slot.failed().is_none() && slot.refused().is_none());
    let shown = s.cache.losses_shown().unwrap();
    assert!(shown.since > fell.at.minutes() && shown.fallen.is_empty());

    assert!(lost(&mut s, 0.).forgotten.is_none());
    let now = s.cache.now();
    for _ in 0..300 {
        s.cache.harm.lost.fell(now, &foe);
    }
    let late = lost(&mut s, 0.);
    assert!(late.forgotten.is_some() && late.fallen.len() < 300);

    let dir = slots.0.join("saves");
    let (_, head, state) = crate::slot_store::fetch(&dir, "night").unwrap();
    let mut old: Value = serde_json::from_slice(&state).unwrap();
    let harm = old["harm"].as_object_mut().unwrap();
    assert!(harm.remove("lost").is_some());
    crate::slot_store::store(&dir, "old", &head, &serde_json::to_vec(&old).unwrap()).unwrap();
    run(&mut s, json!({"op":"load_slot","slot":"old"}));
    let old = lost(&mut s, 0.);
    assert!(old.forgotten == Some(old.now) && old.fallen.is_empty() && old.broken.is_empty());
    assert!(lost(&mut s, later + 1e4).forgotten.is_none());
}

/// An aim that the player drops while a rule is being heard stays dropped. An
/// order given meanwhile waits, and has no answer yet.
#[cfg(all(feature = "luau-dispatch", feature = "viewer"))]
#[test]
fn an_aim_dropped_while_a_rule_is_heard_does_not_come_back() {
    let pkg = river_valley();
    let mut live =
        crate::regions::view::Live::new(crate::regions::Cache::open(&pkg.0, None).unwrap());
    let soon = || std::time::Instant::now() + std::time::Duration::from_secs(60);
    live.execute(action(supply())).unwrap();
    live.stage(soon()).unwrap();
    let rule = "return { version = 2, every = 60, tick = function() end }";
    live.cache.apply_rule(crate::dispatch::Draft::fixture(rule));
    live.cache.patience = Some(std::time::Duration::ZERO);
    let held = live.cache.worker.hold();
    live.execute(Action::Step { ticks: 60 }).unwrap();
    assert!(live.hearing());
    drop(held);

    let put = |op| action(json!({"op":op,"kind":"stranger","at":[0, 12]}));
    live.execute(put("preview_put")).unwrap();
    assert!(live.roads.put_preview.is_some());
    live.roads.put_preview = None;
    live.stage(soon()).unwrap();
    live.execute(put("put_person")).unwrap();
    assert!(live.answering() && !live.preparing());

    live.hear_out(None);
    live.stage(soon()).unwrap();
    assert!(!live.hearing() && !live.answering());
    assert!(live.roads.put_preview.is_none());
    assert_eq!(live.error, None);
    let people = live.cache.listing().unwrap();
    assert!(people.iter().any(|p| p.id.to_string() == "stranger#1"));
}

/// What a rule was told once of a shut gate it is told again, and no longer
/// once the gate is open. The same goes for whoever is only out on the ground.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_script_finds_a_way_again_once_a_gate_opens() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, [5]);
    // A gate is the only way onto a tongue of land in a bend of the river.
    let points = [[107, -80], [107, -74], [107, -58]];
    s.execute(action(json!({"op":"wall","id":"wall1","kit":"palisade",
        "points":points,"openings":[[107,-70]]})))
        .unwrap();
    s.execute(action(
        json!({"op":"put_person","kind":"stranger","at":[125,30]}),
    ))
    .unwrap();
    s.cache.apply_rule(crate::dispatch::Draft::fixture(
        "return { version = 2, every = 60, tick = function(event, ask, order)
            local lost = 0
            for n, one in ask.people() do
                if n <= 4 and ask.way(one.id, 98, -68).refusal then lost += 1 end
            end
            order.reorder(0, lost + 1)
        end, voices = { { kinds = { 'stranger' }, tick = function(event, ask, order)
            local out = ask.people()[1].id
            if ask.way(out, 98, -68).refusal then order.group({ out }, 'hold') end
        end } } }",
    ));
    for (act, lost) in [("close", 4), ("open", 0), ("close", 4)] {
        let act = json!({"op":"gate_closure","id":"wall1-gate1","action":act});
        s.execute(action(act)).unwrap();
        assert_eq!(on_foot(&mut s, 5, [98., -68.]).is_none(), lost > 0);
        s.execute(Action::Step { ticks: 120 }).unwrap();
        let now = s.cache.trial_tick().unwrap();
        let (mut asked, mut held) = (0, 0);
        for told in s.cache.orders().rev().take_while(|o| o.tick + 120 > now) {
            match told.order {
                Action::Reorder { units, .. } => {
                    assert_eq!(*units, lost + 1, "{lost} of them have no way");
                    asked += 1;
                }
                Action::Group { .. } => held += 1,
                Action::GateClosure { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        assert!(asked >= 2, "once in each interval");
        assert_eq!(held > 0, lost > 0, "nor has whoever is out there");
    }
}

/// Somebody stands in the only gap onto a tongue of land, goes, and comes
/// back. Whatever was remembered of it before, everyone who asks for a way is
/// told what they would be without. Nothing is searched through twice while
/// the same people stand there.
#[cfg(feature = "luau-dispatch")]
#[test]
fn what_is_remembered_of_a_way_that_someone_closes_changes_no_answer() {
    use crate::regions::physical::{Update, forecast::Closed, prepare};
    use crate::traffic::walk::Place;
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, [4, 5]);
    s.execute(action(json!({"op":"wall","id":"wall1","kit":"palisade",
        "points":[[107, -80], [107, -74], [107, -60]]})))
        .unwrap();
    let [other, one] = [[125., 30.], [107., -58.5]].map(|at| {
        let kind = "stranger".parse().unwrap();
        match s.execute(Action::PutPerson { kind, at }).unwrap() {
            Reply::PersonPut { resident, .. } => resident,
            _ => panic!("another reply"),
        }
    });
    let asks: Vec<_> = [who(&mut s, 4), who(&mut s, 5), other.clone()]
        .into_iter()
        .flat_map(|who| [[98., -68.], [110., -20.]].map(|to| (who.clone(), Place::Ground(to))))
        .map(|(resident, to)| Action::PreviewSend { resident, to })
        .collect();
    let told = |s: &mut Stream| {
        let (asks, trial) = (asks.clone(), s.cache.prepared.clone());
        let nav = s.cache.worker.navigation.clone().unwrap();
        s.cache.worker.run(move |sim, store, header| {
            let revision = sim.revision;
            let mut ask = |sim: &mut _| {
                let answer = |ask: &Action| {
                    let (ask, trial) = (ask.clone(), trial.clone());
                    match prepare(ask, trial, sim, store, &nav, header, revision) {
                        Ok(Update::SendPreview(way)) => (way.points, way.refusal),
                        _ => panic!("another update"),
                    }
                };
                asks.iter().map(answer).collect::<Vec<_>>()
            };
            let mut known = sim.closed.take();
            let without = ask(sim);
            Closed::keep(&mut known, &nav, revision);
            sim.closed = known;
            assert_eq!(ask(sim), without);
            let floods = sim.floods;
            assert_eq!(ask(sim), without);
            assert_eq!(sim.floods, floods);
            without.into_iter().map(|a| a.1).collect::<Vec<_>>()
        })
    };
    let name = one.to_string();
    for (to, shut) in [
        (None, true),
        (Some([115., -40.]), false),
        (Some([107., -58.5]), true),
    ] {
        if let Some(to) = to {
            let (resident, to) = (one.clone(), Place::Ground(to));
            s.execute(Action::Send { resident, to }).unwrap();
            step_until(&mut s, |t| stands(t, t.seat(&one).unwrap()));
        }
        let told = told(&mut s);
        let names = |r: &Option<String>| r.as_ref().map(|why| why.contains(&name));
        let right = shut.then_some(true);
        assert!(
            told.iter().step_by(2).all(|r| names(r) == right),
            "{told:?}"
        );
        assert!(told.iter().skip(1).step_by(2).all(Option::is_none));
    }

    // Whoever stands there is in the way of their own kind. A voice that was
    // not told of them has its way, as if nobody did.
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            local lost = 0
            for n, one in ask.people() do
                if n <= 2 and ask.way(one.id, 98, -68).refusal then lost += 1 end
            end
            order.reorder(0, lost + 1)
        end, voices = {{ {{ kinds = {{ 'stranger' }}, tick = function(event, ask, order)
            for _ = 1, 3 do
                if not ask.way('{other}', 98, -68).refusal then return end
            end
            order.group({{ '{other}' }}, 'hold')
        end }} }} }}"
    )));
    let floods = [120, 60, 60].map(|ticks| {
        s.execute(Action::Step { ticks }).unwrap();
        let mut told = s.cache.orders().rev().filter(|o| o.by.is_some());
        assert!(matches!(told.next().unwrap().order, Action::Group { .. }));
        assert!(matches!(
            told.next().unwrap().order,
            Action::Reorder { units: 1, .. }
        ));
        s.cache.worker.run(|sim, _, _| sim.floods)
    });
    assert_eq!(floods[1..], [floods[0]; 2]);

    // The script does not hear why an order was refused. The player reads it
    // in full, with who is in the way.
    let own = who(&mut s, 4);
    let give = |s: &mut Stream, order: &str| {
        s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
            "return {{ version = 2, every = 60, tick = function(event, ask, order)
                if not ask.person('{own}').off then order.duty('{own}', false) end
                {order}
            end }}"
        )));
        s.execute(Action::Step { ticks: 60 }).unwrap();
        s.cache.slot.refused().map(|r| r.reason.clone())
    };
    for order in [
        format!("order.send('{own}', 98, -68)"),
        format!("order.group({{'{own}'}}, 'go', 98, -68)"),
    ] {
        let why = give(&mut s, &order).expect("no way there");
        assert!(why.contains(&name), "{order}: {why}");
    }
}

#[test]
fn a_carrier_taken_off_at_any_point_of_a_trip_brings_back_only_what_they_hold() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    fn duty(s: &mut Stream, resident: usize, on: bool) -> String {
        let order = json!({"op":"duty","resident":who(s, resident),"on":on});
        let reply = serde_json::to_value(s.execute(action(order)).unwrap()).unwrap();
        reply["outcome"].as_str().unwrap().to_owned()
    }
    // All the while each unit is in one place.
    fn until(s: &mut Stream, limit: u32, done: impl Fn(&crate::traffic::Traffic) -> bool) {
        for _ in 0..limit / 5 {
            let t = s.cache.traffic().unwrap();
            let held = t.census().supply.unwrap();
            assert_eq!(held.available + held.carried + held.reserved, 5);
            if done(t) {
                return;
            }
            s.execute(Action::Step { ticks: 5 }).unwrap();
        }
        panic!("not within {limit} ticks");
    }
    let stock = |t: &crate::traffic::Traffic| {
        let board = t.supply.as_ref().unwrap();
        (board.stock[0].units, board.stock[1].units)
    };
    s.execute(action(
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":3}],
        "stock":[{"site":"plot1","good":"grain","units":5}],
        "requests":[{"from":"plot1","to":"plot2","good":"grain","units":5}]}}),
    ))
    .unwrap();
    // The last has not set out: what was set aside for them is free again.
    until(&mut s, 60, |t| t.agents[1].position.is_some());
    assert_eq!(duty(&mut s, 2, false), "unreserved");
    assert_eq!(stock(s.cache.traffic().unwrap()), (3, 0));
    // The first is on the road with one behind, who passes and delivers.
    until(&mut s, 400, |t| t.tick == 400);
    assert_eq!(duty(&mut s, 0, false), "carries_back");
    until(&mut s, 200, |t| t.agents[0].position.unwrap().x > 137.);
    s.execute(action(json!({"op":"save_slot","slot":"aside"})))
        .unwrap();
    let saved = told(&mut s);
    until(&mut s, 900, |t| stock(t) == (4, 0));
    until(&mut s, 2400, |t| stock(t) == (4, 1));
    // After the hand-off the mill keeps it, and they only walk home.
    assert_eq!(duty(&mut s, 1, false), "unladen");
    until(&mut s, 2400, |t| t.status == TrafficStatus::Shortage);
    assert_eq!(stock(s.cache.traffic().unwrap()), (4, 1));
    s.execute(action(json!({"op":"load_slot","slot":"aside"})))
        .unwrap();
    assert_eq!(told(&mut s), saved);
    // The same three people finish it once they are back at work.
    for id in [0, 2] {
        assert_eq!(duty(&mut s, id, true), "back_to_work");
    }
    until(&mut s, 20000, |t| t.status == TrafficStatus::Complete);
    assert_eq!(stock(s.cache.traffic().unwrap()), (0, 5));
    // Two with one cart, both taken off while the game is paused: it goes
    // home with one of them, whoever was first.
    s.execute(action(
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":2}],
        "stock":[{"site":"plot1","good":"grain","units":5}],
        "requests":[{"from":"plot1","to":"plot2","good":"grain","units":5}]}}),
    ))
    .unwrap();
    until(&mut s, 3000, |t| t.carts(0) == 1);
    s.execute(Action::Step { ticks: 200 }).unwrap();
    let paused = s.cache.prepared.clone();
    for order in [[0, 1], [1, 0]] {
        s.cache.prepared = paused.clone();
        for id in order {
            assert_eq!(duty(&mut s, id, false), "carries_back");
        }
        for _ in 0..200 {
            assert_eq!(s.cache.traffic().unwrap().carts(0), 1, "{order:?}");
            s.execute(Action::Step { ticks: 1 }).unwrap();
        }
        until(&mut s, 6000, |t| {
            assert!(t.carts(0) <= 1);
            stock(t) == (5, 0)
        });
    }
}

#[test]
fn a_carrier_taken_off_anywhere_on_the_way_never_stops_the_delivery() {
    use rayon::prelude::*;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let bread = include_str!("../../../../../scenes/production.jsonl");
    let bread = (bread.lines().last().unwrap())
        .replace("\"store\"", "\"plot1\"")
        .replace("\"mill\"", "\"plot2\"")
        .replace("\"bakery\"", "\"plot3\"");
    s.execute(serde_json::from_str(&bread).unwrap()).unwrap();
    // Everyone with a load, at a coarse step of the whole delivery.
    let coarse = 700;
    let (mut released, mut back) = (Vec::new(), 0);
    loop {
        s.execute(Action::Step { ticks: coarse }).unwrap();
        let before = s.cache.prepared.clone();
        let t = s.cache.traffic().unwrap();
        if !at_work(t) {
            break;
        }
        let tick = t.tick;
        for id in 0..t.agents.len() {
            if !s.cache.traffic().unwrap().resident(id).unwrap().carrying {
                continue;
            }
            let (resident, on) = (who(&mut s, id), false);
            let reply = s.execute(Action::Duty { resident, on }).unwrap();
            let reply = serde_json::to_value(reply).unwrap();
            back += usize::from(reply["outcome"] == "carries_back");
            released.push((tick, id, s.cache.traffic().unwrap().clone()));
            s.cache.prepared = before.clone();
        }
    }
    let stock = |t: &crate::traffic::Traffic| {
        let board = t.supply.as_ref().unwrap();
        board.stock.iter().map(|b| b.units).collect::<Vec<_>>()
    };
    let end = stock(s.cache.traffic().unwrap());
    // Only right before the door is there nowhere left to turn.
    assert!(
        back * 10 >= released.len() * 9,
        "{back} of {}",
        released.len()
    );
    let bad: Vec<_> = (released.into_par_iter())
        .filter_map(|(tick, id, mut t)| {
            let near = |t: &crate::traffic::Traffic| {
                let out: Vec<_> = t.agents.iter().filter_map(|a| a.position).collect();
                (out.iter().enumerate()).any(|(i, p)| {
                    let within = crate::traffic::WIDTH;
                    out[..i]
                        .iter()
                        .any(|q| (*p - *q).abs().max_element() < within)
                })
            };
            while t.agents[id].position.is_some() && at_work(&t) {
                t.advance(1).unwrap();
                if near(&t) {
                    return Some(format!("{id} at {tick}: two in one place at {}", t.tick));
                }
                if t.carts(t.agents[id].lane.unwrap()) > 1 {
                    return Some(format!("{id} at {tick}: two carts at {}", t.tick));
                }
            }
            t.back_to_work(id);
            t.advance(100_000).unwrap();
            (stock(&t) != end).then(|| format!("{id} at {tick}: {:?} {:?}", t.status, stock(&t)))
        })
        .collect();
    assert!(bad.is_empty(), "{} {bad:#?}", bad.len());
}

/// How far someone's body is from the middle of the nearest road or door path.
fn off_road(s: &mut Stream, at: glam::DVec3) -> f64 {
    let nav = s.navigation().unwrap();
    let lines = nav.roads().map(|(_, r)| r);
    (lines.chain(nav.paths.values().filter_map(|p| p.road.as_ref())))
        .map(|line| crate::routes::closest(at.xz(), line).distance(at.xz()))
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn someone_off_the_job_walks_where_they_are_sent_waits_there_and_comes_back() {
    use crate::traffic::walk::Phase;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    s.execute(action(
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":3}],
        "stock":[{"site":"plot1","good":"grain","units":5}],
        "requests":[{"from":"plot1","to":"plot2","good":"grain","units":5}]}}),
    ))
    .unwrap();
    fn order(s: &mut Stream, order: serde_json::Value) -> String {
        let reply = serde_json::to_value(s.execute(action(order)).unwrap()).unwrap();
        reply["outcome"].as_str().unwrap().to_owned()
    }
    let phase = |s: &mut Stream| {
        let t = s.cache.traffic().unwrap();
        t.agents[2].walk.as_ref().map(|w| (w.phase, w.position))
    };
    let until = |s: &mut Stream, done: &dyn Fn(&mut Stream) -> bool| {
        for _ in 0..4000 {
            if done(s) {
                return;
            }
            s.execute(Action::Step { ticks: 5 }).unwrap();
        }
        panic!("not within 20000 ticks");
    };
    let sent = who(&mut s, 2);
    let mill = json!({"op":"send","resident":sent,"to":{"site":"plot2"}});
    assert!(s.execute(action(mill.clone())).is_err(), "still at work");
    order(&mut s, json!({"op":"duty","resident":sent,"on":false}));
    order(&mut s, mill.clone());
    until(&mut s, &|s| matches!(phase(s), Some((Phase::Walks, _))));
    until(&mut s, &|s| matches!(phase(s), Some((Phase::Stands, _))));
    let at = phase(&mut s).unwrap().1.unwrap();
    assert!(off_road(&mut s, at) >= 1.25 - 1e-6);
    // Sent on, and elsewhere again on the way: the save knows all of it.
    let gate = json!({"op":"send","resident":sent,"to":{"road":[136.0,-20.0]}});
    order(&mut s, gate);
    until(&mut s, &|s| matches!(phase(s), Some((Phase::Walks, _))));
    s.execute(Action::Step { ticks: 300 }).unwrap();
    s.execute(action(json!({"op":"save_slot","slot":"out"})))
        .unwrap();
    let saved = told(&mut s);
    order(&mut s, mill);
    until(&mut s, &|s| matches!(phase(s), Some((Phase::Stands, _))));
    assert!(phase(&mut s).unwrap().1.unwrap().distance(at) < 1e-6);
    s.execute(action(json!({"op":"load_slot","slot":"out"})))
        .unwrap();
    assert_eq!(told(&mut s), saved);
    // Called back on the way, they work again and the order is filled.
    let on = json!({"op":"duty","resident":sent,"on":true});
    assert_eq!(order(&mut s, on), "back_to_work");
    until(&mut s, &|s| phase(s).is_none());
    until(&mut s, &|s| {
        s.cache.traffic().unwrap().status == TrafficStatus::Complete
    });
    let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
    assert_eq!([board.stock[0].units, board.stock[1].units], [0, 5]);
}

#[test]
fn only_an_edit_that_sets_a_prop_on_a_carriers_way_waits_for_them() {
    use crate::traffic::walk::Place;
    use glam::Vec3Swizzles;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop);
    let wreck = json!({"op":"break","id":"plot3","part":"wall_left"});
    let undo = json!({"op":"undo_layout"});
    // Someone waits beside a tub that was there before them.
    bread_without(&mut s, [5]);
    let (resident, to) = (who(&mut s, 5), Place::Site("plot8".into()));
    s.execute(Action::Send { resident, to }).unwrap();
    step_until(&mut s, |t| stands(t, 5));
    let at = s.cache.traffic().unwrap().agents[5].at().unwrap().xz();
    let world = pkg.resident().world;
    let props = crate::dressing::resident(&world.snapshot());
    let near = |prop: &crate::Site| prop.padded(0.).expanded(0.5).contains(at);
    assert!(props.iter().any(|(_, prop)| near(prop)), "{at}");
    for edit in [&wreck, &undo] {
        run(&mut s, edit.clone()).unwrap();
    }

    // A lane between two houses moves a yard; the rest go that way.
    let round = [
        [136., 15.],
        [136., 19.],
        [125., 19.],
        [125., -27.],
        [136., -27.],
    ];
    let lane = [[136., -5.5], [125., -5.5]];
    for edit in [
        json!({"op":"road","id":"round","points":round}),
        json!({"op":"gate_closure","id":"watch-gate1","action":"close"}),
        json!({"op":"road","id":"lane","points":lane,"width":1.2}),
    ] {
        run(&mut s, edit).unwrap();
    }
    step_until(&mut s, |t| {
        let on = |p: DVec3| (p.z + 5.5).abs() < 0.1 && (127.0..133.).contains(&p.x);
        t.agents[0].position.is_some_and(on)
    });
    for edit in [&wreck, &undo] {
        run(&mut s, edit.clone()).unwrap();
    }
    run(&mut s, undo.clone()).unwrap_err();
}

#[test]
fn someone_sent_anywhere_at_any_time_is_in_nobodys_way() {
    use crate::traffic::walk::{Phase, Place};
    use rayon::prelude::*;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let bread = include_str!("../../../../../scenes/production.jsonl");
    let bread = (bread.lines().last().unwrap())
        .replace("\"store\"", "\"plot1\"")
        .replace("\"mill\"", "\"plot2\"")
        .replace("\"bakery\"", "\"plot3\"");
    s.execute(serde_json::from_str(&bread).unwrap()).unwrap();
    let places = [
        Place::Site("plot3".into()),
        Place::Site("plot2".into()),
        Place::Ground([136., -20.]),
        // Off every road.
        Place::Ground([110., -30.]),
    ];
    let mut sent = Vec::new();
    loop {
        s.execute(Action::Step { ticks: 2500 }).unwrap();
        let before = s.cache.prepared.clone();
        let t = s.cache.traffic().unwrap();
        if !at_work(t) {
            break;
        }
        let (tick, count) = (t.tick, crews(t));
        for resident in 0..count {
            // Two go at once, to one place.
            let to = &places[(resident + sent.len()) % places.len()];
            for seat in [resident, (resident + 3) % count] {
                let resident = who(&mut s, seat);
                let off = Action::Duty {
                    resident: resident.clone(),
                    on: false,
                };
                s.execute(off).unwrap();
                let to = to.clone();
                s.execute(Action::Send { resident, to }).unwrap();
            }
            sent.push((tick, resident, s.cache.traffic().unwrap().clone()));
            s.cache.prepared = before.clone();
        }
    }
    assert!(!sent.is_empty());
    let bad: Vec<_> = (sent.into_par_iter())
        .filter_map(|(tick, id, mut t)| {
            let pair = [id, (id + 3) % crews(&t)];
            let there = |t: &crate::traffic::Traffic, id: usize| {
                (t.agents[id].walk.as_ref()).is_some_and(|w| w.phase == Phase::Stands)
            };
            while at_work(&t) {
                t.advance(1).unwrap();
                let out: Vec<_> = t.agents.iter().filter_map(|a| a.at()).collect();
                let within = crate::traffic::WIDTH;
                let close = |p: glam::DVec3, q: glam::DVec3| (p - q).abs().max_element() < within;
                let near =
                    (out.iter().enumerate()).any(|(i, &p)| out[..i].iter().any(|&q| close(p, q)));
                if near {
                    return Some(format!("{id} at {tick}: two in one place at {}", t.tick));
                }
            }
            // Everything is over: both got there, and no crew is stuck.
            let done = pair.iter().all(|&id| there(&t, id));
            (!done || t.status == TrafficStatus::Stalled)
                .then(|| format!("{id} at {tick}: {:?} at {}", t.status, t.tick))
        })
        .collect();
    assert!(bad.is_empty(), "{} {bad:#?}", bad.len());
}

#[test]
fn everyone_sent_at_once_gets_there_about_as_fast_as_alone() {
    use crate::traffic::walk::{Phase, Place};
    let pkg = river_valley();
    let mut s = pkg.stream();
    let bread = include_str!("../../../../../scenes/production.jsonl");
    let bread = (bread.lines().last().unwrap())
        .replace("\"store\"", "\"plot1\"")
        .replace("\"mill\"", "\"plot2\"")
        .replace("\"bakery\"", "\"plot3\"");
    s.execute(serde_json::from_str(&bread).unwrap()).unwrap();
    let count = crews(s.cache.traffic().unwrap());
    for seat in 0..count {
        let (resident, on) = (who(&mut s, seat), false);
        s.execute(Action::Duty { resident, on }).unwrap();
    }
    // Whoever was out already brings their load home first.
    step_until(&mut s, |t| t.agents.iter().all(|a| a.at().is_none()));
    let home = s.cache.prepared.clone();
    // When each of them stands still, and how long each was kept waiting.
    let mut go = |seats: &[usize], to: &dyn Fn(usize) -> Place| {
        s.cache.prepared = home.clone();
        for &seat in seats {
            let (resident, to) = (who(&mut s, seat), to(seat));
            s.execute(Action::Send { resident, to }).unwrap();
        }
        let mut t = s.cache.traffic().unwrap().clone();
        let start = t.tick;
        let mut there = vec![(0, 0); count];
        while seats.iter().any(|&id| there[id].0 == 0) && t.tick < start + 20_000 {
            t.advance(1).unwrap();
            for &id in seats {
                let walk = t.agents[id].walk.as_ref().unwrap();
                there[id].1 += u64::from(walk.waits_for.is_some());
                if walk.phase == Phase::Stands && there[id].0 == 0 {
                    there[id].0 = t.tick - start;
                }
            }
        }
        there
    };
    let all: Vec<_> = (0..count).collect();
    let street = |_| Place::Ground([136., -5.]);
    let across = |id: usize| Place::Site(["plot2", "plot3", "plot1"][id / 2].into());
    let meadow = |_| Place::Ground([110., -30.]);
    for to in [&street as &dyn Fn(usize) -> Place, &across, &meadow] {
        let together = go(&all, to);
        for &id in &all {
            let (alone, waited) = go(&[id], to)[id];
            assert!(alone > 0, "{id} never gets there");
            assert_eq!(waited, 0, "{id} waits for nobody");
            // A few steps for each of the others, and one meeting at the bridge.
            let late = 120 * count as u64 + 1200;
            let (tick, _) = together[id];
            assert!(
                tick > 0 && tick <= alone + late,
                "{id}: {tick}, alone {alone}"
            );
        }
    }
}

/// The bread delivery of the default valley, with this many people at each
/// process.
fn bread(workers: u16) -> Action {
    let bread = include_str!("../../../../../scenes/production.jsonl");
    let bread = (bread.lines().last().unwrap())
        .replace("\"store\"", "\"plot1\"")
        .replace("\"mill\"", "\"plot2\"")
        .replace("\"bakery\"", "\"plot3\"");
    let mut bread = serde_json::from_str(&bread).unwrap();
    if let Action::Supply { plan } = &mut bread {
        for job in &mut plan.production {
            job.workers = workers;
        }
    }
    bread
}

/// That delivery with processes that run by themselves and these off the job.
fn bread_without(s: &mut Stream, off: impl IntoIterator<Item = usize>) {
    s.execute(bread(0)).unwrap();
    for seat in off {
        let (resident, on) = (who(s, seat), false);
        s.execute(Action::Duty { resident, on }).unwrap();
    }
}

/// Step until this holds, within a few minutes of the valley's clock.
#[track_caller]
fn step_until(s: &mut Stream, done: impl Fn(&crate::traffic::Traffic) -> bool) {
    for _ in 0..400 {
        if done(s.cache.traffic().unwrap()) {
            return;
        }
        s.execute(Action::Step { ticks: 60 }).unwrap();
    }
    panic!("not within 24000 ticks");
}

/// The same, looking often enough to see what lasts for a moment.
fn step_by(s: &mut Stream, done: impl Fn(&crate::traffic::Traffic) -> bool) {
    for _ in 0..1000 {
        if done(s.cache.traffic().unwrap()) {
            return;
        }
        s.execute(Action::Step { ticks: 6 }).unwrap();
    }
    panic!("not within 6000 ticks");
}

/// Whether anything is under way, up to a tick no delivery here needs.
fn at_work(t: &crate::traffic::Traffic) -> bool {
    t.status == TrafficStatus::Running && t.tick < 60_000
}

fn stands(t: &crate::traffic::Traffic, id: usize) -> bool {
    use crate::traffic::walk::Phase;
    (t.agents[id].walk.as_ref()).is_some_and(|w| w.phase == Phase::Stands)
}

#[test]
fn people_called_to_one_place_from_all_sides_all_get_there() {
    use crate::traffic::walk::Place;
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, 0..6);
    // Whoever was out already brings their load home first.
    step_until(&mut s, |t| t.agents.iter().all(|a| a.at().is_none()));
    let home = s.cache.prepared.clone();
    let mut call = |places: &[[f64; 2]]| {
        for (seat, &at) in places.iter().enumerate() {
            let (resident, to) = (who(&mut s, seat), Place::Ground(at));
            s.execute(Action::Send { resident, to }).unwrap();
        }
        let start = s.cache.traffic().unwrap().tick;
        step_until(&mut s, |t| !at_work(t));
        let t = s.cache.traffic().unwrap();
        let there = (0..places.len()).all(|id| stands(t, id));
        assert!(there, "{places:?} {:?}", t.status);
        t.tick - start
    };
    // Along a street from both ends, and from the three roads of a junction.
    let street = |z: f64| [136., z];
    let to = street(-5.);
    for from in [
        vec![street(-8.), street(-2.)],
        vec![street(-10.), street(0.), street(-14.)],
    ] {
        call(&from);
        let took = call(&vec![to; from.len()]);
        assert!(took < 1200, "{from:?}: {took} ticks");
    }
    call(&[street(-20.), [142., -32.], street(-41.)]);
    let took = call(&[street(-27.); 3]);
    assert!(took < 2400, "the junction: {took} ticks");
    // Two who stand on either side of a road both step onto it.
    call(&[to, to]);
    call(&[street(10.), street(-15.)]);
    s.cache.prepared = home;
}

#[test]
fn people_sent_against_a_working_crew_never_block_it() {
    use crate::traffic::walk::Place;
    use rayon::prelude::*;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let pair = [1, 3];
    bread_without(&mut s, pair);
    let mut rest = s.cache.traffic().unwrap().clone();
    let stock = |t: &crate::traffic::Traffic| -> Vec<u32> {
        (t.supply.as_ref().unwrap().stock.iter())
            .map(|b| b.units)
            .collect()
    };
    while at_work(&rest) {
        rest.advance(1).unwrap();
    }
    let start = s.cache.prepared.clone();
    // One stands beside the crews' way and one by the Store. As a crew comes
    // up, both are sent past each other, a little later every time.
    let store = Place::Site("plot1".into());
    let bakery = Place::Site("plot3".into());
    let mut sent = Vec::new();
    for from in [[136., -44.], [127., -52.]] {
        s.cache.prepared = start.clone();
        for (seat, to) in pair.into_iter().zip([Place::Ground(from), store.clone()]) {
            let resident = who(&mut s, seat);
            s.execute(Action::Send { resident, to }).unwrap();
        }
        step_until(&mut s, |t| pair.iter().all(|&id| stands(t, id)));
        // When a crew at work comes close, on the way there or back.
        let mut t = s.cache.traffic().unwrap().clone();
        let mut close = Vec::new();
        let mut was = false;
        while at_work(&t) && close.len() < 3 {
            let is = (t.agents.iter().filter(|a| !a.off))
                .filter_map(|a| a.position)
                .any(|p| p.xz().distance(from.into()) < 8.);
            if is && !was {
                close.push(t.tick);
            }
            was = is;
            t.advance(1).unwrap();
        }
        for at in close {
            for _ in 0..6 {
                let next = s.cache.traffic().unwrap().tick + 35;
                while let now = s.cache.traffic().unwrap().tick
                    && now < next.max(at)
                {
                    let ticks = (next.max(at) - now).min(3000) as u32;
                    s.execute(Action::Step { ticks }).unwrap();
                }
                let before = s.cache.prepared.clone();
                for (seat, to) in pair.into_iter().zip([&store, &bakery]) {
                    let (resident, to) = (who(&mut s, seat), to.clone());
                    s.execute(Action::Send { resident, to }).unwrap();
                }
                sent.push(s.cache.traffic().unwrap().clone());
                s.cache.prepared = before;
            }
        }
    }
    assert_eq!(sent.len(), 36, "meetings");
    let bad: Vec<_> = (sent.into_par_iter())
        .filter_map(|mut t| {
            let start = t.tick;
            while t.status == TrafficStatus::Running && t.tick < rest.tick + 20_000 {
                t.advance(1).unwrap();
            }
            let there = pair.iter().all(|&id| stands(&t, id));
            let same = t.status == rest.status && stock(&t) == stock(&rest);
            let at = pair.map(|id| t.agents[id].at());
            (!there || !same).then(|| format!("{start}: {:?} at {} {at:?}", t.status, t.tick))
        })
        .collect();
    assert!(bad.is_empty(), "{} {bad:#?}", bad.len());
}

#[test]
fn an_order_for_later_changes_nothing_about_who_carries_a_load_home() {
    use crate::traffic::walk::Place;
    struct Flat;
    impl crate::motion::Footing for Flat {
        fn seat(&self, _: &crate::Motion, _: usize, _: &mut glam::DVec3, _: f64) {}
    }
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, []);
    s.execute(Action::Step { ticks: 900 }).unwrap();
    let (resident, on) = (who(&mut s, 0), false);
    let first = resident.clone();
    s.execute(Action::Duty { resident, on }).unwrap();
    let mut alone = s.cache.traffic().unwrap().clone();
    let to = Place::Site("plot3".into());
    let resident = first;
    s.execute(Action::Send { resident, to }).unwrap();
    let mut sent = s.cache.traffic().unwrap().clone();
    let all = crate::Camera {
        target: [136., -15.],
        span: 140.,
        ..Default::default()
    };
    let camera = all.resolve().unwrap();
    let mut out = 0;
    while sent.agents[0].position.is_some() {
        let [a, b] = [&alone, &sent].map(|t| {
            let mut frame = crate::render::Frame::default();
            t.poses_on(|_| Some(&Flat), |_| false, &mut frame, camera, 0.);
            frame
        });
        assert!(a.len() > 0 && a == b, "drawn another way at {}", sent.tick);
        out += 1;
        alone.advance(1).unwrap();
        sent.advance(1).unwrap();
    }
    assert!(out > 600, "only {out} ticks on the way home");
}

#[test]
fn whoever_turns_round_first_lets_those_behind_them_by() {
    use crate::traffic::{Traffic, walk::Place};
    use rayon::prelude::*;
    const BUDGET: u64 = 12_000;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let (crew, alone) = (4, 5);
    let [store, bakery] = ["plot1", "plot3"].map(|id| Place::Site(id.into()));
    let stairs = s
        .navigation()
        .unwrap()
        .roads()
        .find(|(id, _)| *id == "stairs");
    let stairs = stairs.expect("a flight of stairs").1.to_vec();
    bread_without(&mut s, [alone]);
    let people: Vec<_> = (0..6).map(|seat| who(&mut s, seat)).collect();
    let duty = |seat: usize, on| Action::Duty {
        resident: people[seat].clone(),
        on,
    };
    let send = |seat: usize, to: &Place| Action::Send {
        resident: people[seat].clone(),
        to: to.clone(),
    };
    // The last loaf goes over the bridge and up to the Store with nobody
    // else about, and nothing in the oven.
    let begin = s.cache.prepared.clone();
    let loaded = |t: &Traffic, id| {
        let r = t.resident(id).unwrap();
        r.carrying && r.agent.position.is_some()
    };
    let mut last = s.cache.traffic().unwrap().clone();
    let (mut leaves, mut was) = (0, false);
    while at_work(&last) {
        last.advance(1).unwrap();
        let is = loaded(&last, crew);
        if is && !was {
            leaves = last.tick;
        }
        was = is;
    }
    assert!(leaves > 0 && last.status != TrafficStatus::Running);
    let to = |s: &mut Stream, tick: u64| {
        while let t = s.cache.traffic().unwrap()
            && t.tick < tick
        {
            let ticks = (tick - t.tick).min(3000) as u32;
            s.execute(Action::Step { ticks }).unwrap();
        }
    };
    // All along the way the first of the two gets each of these orders.
    let mut turned = Vec::new();
    let mut turn = |s: &mut Stream, first: usize, second: usize, orders: &[Action], case: &str| {
        let on_the_way = |t: &Traffic| {
            let walks = |w: &crate::traffic::walk::Walk| w.position.is_some();
            loaded(t, first) || t.agents[first].walk.as_deref().is_some_and(walks)
        };
        let from = s.cache.traffic().unwrap().tick;
        for i in 1.. {
            to(s, from + 180 * i);
            let t = s.cache.traffic().unwrap();
            if !on_the_way(t) || stands(t, first) {
                assert!(i > 3, "{case}: only {i} places");
                break;
            }
            let before = s.cache.prepared.clone();
            for order in orders {
                s.execute(order.clone()).unwrap();
                let t = s.cache.traffic().unwrap().clone();
                turned.push((format!("{case}, {order:?}"), [first, second], t));
                s.cache.prepared = before.clone();
            }
        }
    };
    let back = [send(alone, &bakery), duty(alone, true)];
    to(&mut s, leaves - 100);
    let start = s.cache.prepared.clone();
    // Someone alone comes up behind the loaf,
    for behind in [90, 150, 240] {
        s.cache.prepared = start.clone();
        to(&mut s, leaves + behind);
        s.execute(send(alone, &store)).unwrap();
        turn(
            &mut s,
            crew,
            alone,
            &[duty(crew, false)],
            "alone behind the crew",
        );
    }
    // or goes before it.
    s.cache.prepared = start.clone();
    s.execute(send(alone, &store)).unwrap();
    to(&mut s, leaves + 1);
    turn(&mut s, alone, crew, &back, "the crew behind");
    // Two alone, over the bridge and up the stairs.
    s.cache.prepared = start;
    to(&mut s, last.tick);
    s.execute(duty(crew, false)).unwrap();
    // Their far end, as seen from the bridge.
    let top = stairs.iter().max_by(|a, b| a.y.total_cmp(&b.y)).unwrap();
    let top = Place::Ground([top.x, top.y]);
    s.execute(send(alone, &top)).unwrap();
    s.execute(Action::Step { ticks: 100 }).unwrap();
    s.execute(send(crew, &top)).unwrap();
    s.execute(Action::Step { ticks: 1 }).unwrap();
    turn(&mut s, alone, crew, &back, "alone behind another");
    // Someone alone behind the first cart of flour, with all the crews out.
    s.cache.prepared = begin;
    let foot = [127., -54.];
    s.execute(send(alone, &Place::Ground(foot))).unwrap();
    let past = |t: &Traffic, id: usize| {
        loaded(t, id) && t.agents[id].at().is_some_and(|p| p.z < foot[1] - 1.)
    };
    step_until(&mut s, |t| [2, 3].iter().any(|&id| past(t, id)));
    let t = s.cache.traffic().unwrap();
    let cart = [2, 3].into_iter().find(|&id| past(t, id)).unwrap();
    s.execute(send(alone, &bakery)).unwrap();
    let off = [duty(cart, false)];
    turn(&mut s, cart, alone, &off, "alone behind the cart");

    let bad: Vec<_> = (turned.par_iter())
        .filter_map(|(case, pair, start)| {
            let mut t = start.clone();
            // Each is where they were sent, or home.
            let arrived = |t: &Traffic| {
                pair.iter().all(|&id| {
                    let sent = t.agents[id].walk.is_some();
                    sent && stands(t, id) || !sent && t.agents[id].at().is_none()
                })
            };
            while !arrived(&t) && t.tick < start.tick + BUDGET {
                t.advance(1).unwrap();
            }
            let there = arrived(&t);
            let delivered = pair[0] != alone
                || t.supply.as_ref().unwrap().stock[0].units
                    == last.supply.as_ref().unwrap().stock[0].units;
            (!there || !delivered).then(|| {
                let at = |t: &Traffic| pair.map(|id| t.agents[id].at());
                format!(
                    "{case}: {:?} at {} -> {:?} {:?} at {}",
                    at(start),
                    start.tick,
                    t.status,
                    at(&t),
                    t.tick
                )
            })
        })
        .collect();
    assert!(bad.is_empty(), "{} of {} {bad:#?}", bad.len(), turned.len());
}

/// How far someone would walk to this point of the ground, or that they
/// would not go.
fn on_foot(s: &mut Stream, seat: usize, at: [f64; 2]) -> Option<f64> {
    let resident = who(s, seat);
    let to = crate::traffic::walk::Place::Ground(at);
    match s.execute(Action::PreviewSend { resident, to }).unwrap() {
        Reply::SendPreview(way) if way.refusal.is_none() => {
            Some(way.points.windows(2).map(|p| p[0].distance(p[1])).sum())
        }
        Reply::SendPreview(way) => {
            assert!(way.points.is_empty());
            None
        }
        _ => panic!("another reply"),
    }
}

#[test]
fn someone_crosses_open_ground_and_a_breach_in_the_palisade_shortens_their_way() {
    use crate::traffic::walk::Place;
    use glam::{DVec2, Vec3Swizzles};
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, [5]);
    let send = |s: &mut Stream, at: [f64; 2]| {
        let to = Place::Ground(at);
        let resident = who(s, 5);
        s.execute(Action::Send { resident, to }).map(drop)
    };
    let (within, beyond) = ([125., 30.], [110., 30.]);
    send(&mut s, within).unwrap();
    step_until(&mut s, |t| stands(t, 5));
    // What cannot be reached is refused, and changes nothing.
    let before = told(&mut s);
    for (what, at) in [("the river", [102., -78.]), ("a wall", [138., -22.])] {
        assert!(on_foot(&mut s, 5, at).is_none(), "{what}");
        assert!(send(&mut s, at).is_err(), "{what}");
    }
    let round = on_foot(&mut s, 5, beyond).unwrap();
    assert_eq!(told(&mut s), before);
    assert!(round > 100., "round the end of the palisade: {round}");
    s.execute(action(
        json!({"op":"break","id":"watch2-b3","part":"stakes"}),
    ))
    .unwrap();
    let through = on_foot(&mut s, 5, beyond).unwrap();
    assert!(through < round - 20., "{through} of {round}");
    s.execute(action(json!({"op":"undo_layout"}))).unwrap();
    assert_eq!(on_foot(&mut s, 5, beyond), Some(round));
    // They go the way that was shown, off every road.
    send(&mut s, beyond).unwrap();
    let start = s.cache.traffic().unwrap().tick;
    step_until(&mut s, |t| stands(t, 5));
    let t = s.cache.traffic().unwrap();
    let at = t.agents[5].at().unwrap().xz();
    assert!(at.distance(DVec2::from(beyond)) < 0.5, "{at}");
    // 2 m/s at 60 ticks a second, and a few steps to set out.
    assert!((t.tick - start) as f64 <= round * 30. + 600.);
}

#[test]
fn someone_whose_way_is_cut_stops_and_goes_on_once_it_opens() {
    use crate::traffic::walk::{Phase, Place};
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    bread_without(&mut s, 0..6);
    step_until(&mut s, |t| t.agents.iter().all(|a| a.at().is_none()));
    // A gate is the only way onto a tongue of land in a bend of the river.
    let points = [[107, -80], [107, -74], [107, -58]];
    run(
        &mut s,
        json!({"op":"wall","id":"wall1","kit":"palisade","points":points,"openings":[[107,-70]]}),
    );
    let seat = 5;
    let (resident, far) = (who(&mut s, seat), [98., -68.]);
    let to = Place::Ground(far);
    s.execute(Action::Send { resident, to }).unwrap();
    let walk = |s: &mut Stream| {
        s.cache.traffic().unwrap().agents[seat]
            .walk
            .clone()
            .unwrap()
    };
    step_until(&mut s, |t| {
        t.agents[seat]
            .at()
            .is_some_and(|p| p.x < 120. && p.z < -50.)
    });
    let gate = |act: &str| json!({"op":"gate_closure","id":"wall1-gate1","action":act});
    run(&mut s, gate("close"));
    // With nobody else about, the delivery itself comes to rest.
    step_until(&mut s, |t| {
        stands(t, seat) && t.status != TrafficStatus::Running
    });
    let cut = walk(&mut s);
    assert!(cut.barred && cut.to == Some(Place::Ground(far)));
    assert!(cut.position.unwrap().x > 107.5);
    // The save knows whom it keeps waiting.
    run(&mut s, json!({"op":"save_slot","slot":"cut"}));
    let saved = told(&mut s);
    run(&mut s, json!({"op":"load_slot","slot":"cut"}));
    assert_eq!(told(&mut s), saved);
    run(&mut s, gate("open"));
    assert!(!walk(&mut s).barred && walk(&mut s).phase != Phase::Stands);
    let status = s.cache.traffic().unwrap().status;
    assert_eq!(status, TrafficStatus::Running);
    step_until(&mut s, |t| stands(t, seat));
    let at = walk(&mut s).position.unwrap();
    assert!((at.x - far[0]).hypot(at.z - far[1]) < 0.5, "{at}");
}

#[test]
fn a_load_undoes_as_many_edits_as_before_the_save() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    run(&mut s, json!({"op":"vacate_site","id":"plot12"}));
    // One edit more than the layout keeps undos for. After one undo there
    // are fewer undos than edits.
    for n in 0..16 {
        let turn = ["close", "open"][n % 2];
        run(
            &mut s,
            json!({"op":"gate_closure","id":"watch-gate1","action":turn}),
        );
    }
    run(&mut s, json!({"op":"undo_layout"}));
    run(&mut s, json!({"op":"save_slot","slot":"home"}));
    let undo = |s: &mut Stream| {
        let offered = s.cache.worker.undos;
        let done = std::iter::from_fn(|| s.execute(Action::UndoLayout {}).ok().map(drop)).count();
        (offered, done, s.cache.worker.undos, s.cache.people.clone())
    };
    let before = undo(&mut s);
    assert_eq!((before.0, before.1, before.2), (15, 15, 0));
    run(&mut s, json!({"op":"load_slot","slot":"home"}));
    assert!(undo(&mut s) == before);
    // With none left and an edit still in it, the view offers none.
    run(&mut s, json!({"op":"save_slot","slot":"spent"}));
    let load = (s.cache).load_slot::<crate::regions::view::Live>("spent", false);
    let (live, _) = load.unwrap()().unwrap();
    assert_eq!((live.cache.edits.len(), live.roads.undo_depth), (1, 0));
}

#[test]
fn an_undo_gives_a_house_back_its_goods_order_and_need() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let part = |s: &mut Stream| {
        let t = s.cache.traffic().unwrap();
        let board = t.supply.as_ref().unwrap();
        let order = board.requests.iter().find(|r| r.demand.to == "plot8");
        let need = board.needs.iter().find(|n| n.site == "plot8");
        (
            board.stock.iter().find(|b| b.site == "plot8").cloned(),
            order.map(|r| (r.demand.units, r.unclaimed, r.closed)),
            need.map(|n| (n.schedule, n.due)),
        )
    };
    let undo = json!({"op":"undo_layout"});
    let vacate = json!({"op":"vacate_site","id":"plot8"});
    run(&mut s, json!({"op":"start_work"}));
    for (edit, meanwhile) in [
        (vacate.clone(), 50),
        // As a store it takes people on, and then stays one.
        (json!({"op":"refit_site","id":"plot8","role":"store"}), 0),
        (
            json!({"op":"connect_site","id":"plot8","connected":false}),
            50,
        ),
    ] {
        run(&mut s, json!({"op":"step","ticks":100}));
        let was = part(&mut s);
        assert!(was.0.as_ref().unwrap().units > 0 && !was.1.unwrap().2);
        let stays = edit["op"] != "vacate_site";
        run(&mut s, edit);
        assert!(part(&mut s).1.unwrap().2);
        // Only a building that goes takes what is there.
        let left = if stays {
            was.0.as_ref().unwrap().units
        } else {
            0
        };
        assert_eq!(part(&mut s).0.unwrap().units, left);
        s.cache.sound().unwrap();
        run(&mut s, json!({"op":"save_slot","slot":"home"}));
        run(&mut s, json!({"op":"load_slot","slot":"home"}));
        run(&mut s, json!({"op":"step","ticks":meanwhile}));
        run(&mut s, undo.clone());
        assert_eq!(part(&mut s), was);
    }
    // Without a road nothing brings what it is set to use up, once it has eaten
    // what it had: not its old order.
    run(
        &mut s,
        json!({"op":"connect_site","id":"plot8","connected":false}),
    );
    run(
        &mut s,
        json!({"op":"set_need","site":"plot8","good":"bread","schedule":{"units":1,"ticks":60}}),
    );
    run(&mut s, json!({"op":"step","ticks":601}));
    let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
    let misses = board.miss_rows(usize::MAX).1;
    let miss = misses.iter().rfind(|m| m.site == Some("plot8")).unwrap();
    assert_eq!((miss.order, miss.stopped), (None, None));
    run(&mut s, undo.clone());
    // A delivery that began without it has nothing to give back: it joins
    // that, and brings nothing.
    run(&mut s, vacate);
    run(&mut s, json!({"op":"start_work"}));
    assert_eq!(part(&mut s), (None, None, None));
    run(&mut s, undo);
    let (stock, order, need) = part(&mut s);
    assert!(stock.is_none_or(|bin| bin.units == 0) && need.is_some());
    assert!(order.is_some_and(|(units, unclaimed, closed)| units == unclaimed && !closed));
}

/// A house asks for those who live there and are on their feet. Whoever has
/// no house takes their need along, and nothing serves it.
#[test]
fn a_need_goes_with_the_person_and_a_house_asks_for_who_lives_there() {
    use crate::traffic::{Traffic, needs::Cause};
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| {
        s.execute(action(line)).map(drop).unwrap();
        s.cache.sound().unwrap();
    };
    // Who eats of what is at a site, and when next.
    let at = |t: &Traffic, site: Option<&str>| {
        let board = t.supply.as_ref().unwrap();
        let theirs = board
            .eaters
            .iter()
            .filter(|e| e.schedule.is_some() && e.at.map(|at| &*board.needs[at].site) == site);
        Vec::from_iter(theirs.map(|e| (e.person.clone().unwrap(), e.due)))
    };
    let lives = |s: &Stream, site: &str| {
        let list = s.cache.listing().unwrap();
        (list.iter().filter(|p| p.home.as_deref() == Some(site))).count()
    };
    run(&mut s, json!({"op":"start_work"}));
    run(&mut s, json!({"op":"step","ticks":100}));
    let before = at(s.cache.traffic().unwrap(), Some("plot9"));
    assert!(before.len() > 1 && before.len() == lives(&s, "plot9"));

    // Without the house they have their needs and nothing serves them, and
    // with it back they go on by the same clocks.
    let vacate = json!({"op":"vacate_site","id":"plot9"});
    run(&mut s, vacate.clone());
    let t = s.cache.traffic().unwrap();
    assert!(at(t, Some("plot9")).is_empty());
    assert_eq!(at(t, None), before);
    let mut orders = t.supply.as_ref().unwrap().requests.iter();
    assert!(orders.all(|r| r.demand.to != "plot9" || r.closed));
    run(&mut s, json!({"op":"undo_layout"}));
    assert_eq!(at(s.cache.traffic().unwrap(), Some("plot9")), before);
    run(&mut s, vacate);
    let first = before.iter().min_by_key(|(_, due)| due).unwrap();
    step_until(&mut s, |t| t.tick >= first.1);
    let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
    let (_, misses) = board.miss_rows(usize::MAX);
    let miss = misses.last().unwrap();
    assert_eq!(
        (miss.person, miss.site, miss.cause),
        (Some(&first.0), None, Cause::NoHome)
    );

    // One of a house falls: it asks for the others, at the rate set there.
    let carrier = who(&mut s, 0);
    let home = s.cache.person(&carrier).unwrap().home.unwrap();
    run(
        &mut s,
        json!({"op":"set_need","site":home,"good":"bread","schedule":{"units":1,"ticks":900}}),
    );
    let all = at(s.cache.traffic().unwrap(), Some(&home)).len();
    let mut both = vec![carrier.clone()];
    let there = at(s.cache.traffic().unwrap(), Some(&home));
    both.extend(there.into_iter().map(|e| e.0).filter(|id| *id != carrier));
    assert_eq!((both.len(), all), (2, 2));
    let foe = striker(&mut s, [106., 20.]);
    let meadow = json!({"go":{"ground":[100,20]}});
    s.execute(group_order(&both, meadow)).unwrap();
    step_until(&mut s, |t| t.groups()[0].people.iter().all(|p| p.holds));
    let fell = |s: &mut Stream, id: &crate::PersonId| {
        strike(s, &foe, crate::harm::Target::Person(id.clone())).unwrap();
        step_until(s, |t| t.agents[t.seat(id).unwrap()].fallen.is_some());
        s.cache.sound().unwrap();
    };
    fell(&mut s, &both[0]);
    let left = at(s.cache.traffic().unwrap(), Some(&home));
    assert_eq!(Vec::from_iter(left.iter().map(|e| &e.0)), [&both[1]]);

    // Once the last of them has fallen, no more is brought than is on its way.
    let order = |s: &mut Stream| {
        let requests = &s.cache.traffic().unwrap().supply.as_ref().unwrap().requests;
        let id = requests.iter().position(|r| r.demand.to == home).unwrap();
        (id, requests[id].unclaimed, requests[id].closed)
    };
    // Nor does an undo give an order back to nobody.
    let (id, ..) = order(&mut s);
    run(&mut s, json!({"op":"reorder","request":id,"units":50}));
    run(&mut s, json!({"op":"save_slot","slot":"one-left"}));
    fell(&mut s, &both[1]);
    assert_eq!(order(&mut s), (id, 0, false));
    run(&mut s, json!({"op":"load_slot","slot":"one-left"}));
    run(
        &mut s,
        json!({"op":"connect_site","id":home,"connected":false}),
    );
    fell(&mut s, &both[1]);
    run(&mut s, json!({"op":"undo_layout"}));
    assert_eq!(order(&mut s), (id, 0, false));
}

/// What a delivery is set to do: how much of each good every place gets that
/// uses it, how many people each crew is for, what is made where, and what is
/// used up.
fn shape(s: &mut Stream) -> [Vec<String>; 4] {
    let roles: Vec<_> = (s.cache.roles().iter())
        .map(|&(id, role)| (id.to_owned(), role))
        .collect();
    let t = s.cache.traffic().unwrap();
    let board = t.supply.as_ref().unwrap();
    let keeps = |site: &str, good: &String| {
        (roles.iter()).any(|(id, role)| *id == site && role.entry().keeps.contains(good))
    };
    let mut orders = std::collections::BTreeMap::new();
    for d in board
        .requests
        .iter()
        .filter(|r| !r.closed)
        .map(|r| &r.demand)
    {
        let at = if keeps(&d.to, &d.good) {
            &d.from
        } else {
            &d.to
        };
        *orders.entry((at.clone(), d.good.clone())).or_insert(0) += d.units;
    }
    let mut lists = [
        orders.iter().map(|o| format!("{o:?}")).collect(),
        t.crews().iter().map(|c| format!("{c:?}")).collect(),
        (board.production.iter())
            .map(|p| format!("{:?}", p.process))
            .collect(),
        (board.eaters.iter())
            .filter_map(|e| Some((&board.needs[e.at?].site, &e.good, e.schedule?)))
            .map(|eats| format!("{eats:?}"))
            .collect(),
    ];
    lists.iter_mut().for_each(|list: &mut Vec<_>| list.sort());
    lists
}

/// Work started on a layout is the work of the same layout built one building
/// at a time while the delivery runs, order for order. Who has which place, and
/// from where a unit comes once some were claimed, may differ, and so does
/// what lay in a new store when work started.
#[test]
fn a_building_that_comes_to_stand_joins_the_delivery_that_runs() {
    let pkg = river_valley();
    let place = |id: &str, role: &str, at: [f64; 2]| json!({"op":"place_site","id":id,"role":role,"center":at});
    let built = [
        place("new1", "house", [156., -34.]),
        place("new2", "mill", [124., 6.]),
        place("new3", "house", [126., 0.]),
        json!({"op":"refit_site","id":"new3","role":"workshop"}),
        place("new4", "store", [120., -24.]),
    ];
    let start = json!({"op":"start_work"});
    let run = |s: &mut Stream, line: &Value| {
        let done = s.execute(action(line.clone())).map(drop);
        done.unwrap_or_else(|e| panic!("{line}: {e}"));
    };
    let sound = |s: &mut Stream| s.cache.traffic().unwrap().sound().unwrap();
    let orders = |s: &mut Stream, claimed: bool| {
        let t = s.cache.traffic().unwrap();
        let open = t.supply.as_ref().unwrap().requests.iter();
        let open = open.filter(|r| !r.closed && r.demand.units != 0);
        let mut all: Vec<_> = open
            .map(|r| {
                assert!(claimed || r.unclaimed == r.demand.units);
                format!("{:?}", r.demand)
            })
            .collect();
        all.sort();
        all
    };
    let fresh = |built: &[Value]| {
        let mut s = pkg.stream();
        built.iter().for_each(|line| run(&mut s, line));
        run(&mut s, &start);
        (orders(&mut s, true), shape(&mut s))
    };
    let (every, _) = fresh(&built[..4]);
    let (_, whole) = fresh(&built);

    // With everybody off the job, and home, nothing is claimed.
    let mut s = pkg.stream();
    run(&mut s, &start);
    for seat in 0..crews(s.cache.traffic().unwrap()) {
        let off = json!({"op":"duty","resident":who(&mut s, seat),"on":false});
        run(&mut s, &off);
    }
    step_until(&mut s, |t| {
        let mut all = t.supply.as_ref().unwrap().requests.iter();
        all.all(|r| r.unclaimed == r.demand.units)
    });
    let tick = json!({"op":"step","ticks":1});
    for (i, line) in built.iter().enumerate() {
        if i == 4 {
            // What is asked for goes up the chain with the next tick.
            run(&mut s, &tick);
            assert_eq!(orders(&mut s, false), every);
        }
        let was = orders(&mut s, false);
        run(&mut s, line);
        let joined = orders(&mut s, false);
        run(&mut s, &json!({"op":"undo_layout"}));
        assert_eq!(orders(&mut s, false), was, "{line}");
        run(&mut s, line);
        assert_eq!(orders(&mut s, false), joined, "{line}");
        sound(&mut s);
    }
    run(&mut s, &tick);
    assert_eq!(shape(&mut s), whole);
    drop(s);

    // A house that comes and goes again leaves the bread it asked for on order,
    // so the workshop is one from the start.
    let mut built = built.to_vec();
    built[2]["role"] = "workshop".into();
    built.remove(3);
    let mut s = pkg.stream();
    run(&mut s, &start);
    for line in &built {
        run(&mut s, &json!({"op":"step","ticks":400}));
        let was = shape(&mut s);
        run(&mut s, line);
        sound(&mut s);
        let joined = shape(&mut s);
        assert_ne!(was, joined, "{line}");
        // Nothing of it is under way yet, so it goes as it came.
        run(&mut s, &json!({"op":"undo_layout"}));
        sound(&mut s);
        assert_eq!(shape(&mut s), was, "{line}");
        run(&mut s, line);
        assert_eq!(shape(&mut s), joined, "{line}");
        for _ in 0..40 {
            run(&mut s, &json!({"op":"step","ticks":1}));
            sound(&mut s);
        }
    }
    assert_eq!(shape(&mut s), whole);
    let undo = s.execute(action(json!({"op":"undo_layout"})));
    assert!(undo.is_err(), "somebody was given work there");
    // Both that make something are supplied and work.
    let made = |t: &crate::traffic::Traffic, site: &str| {
        let mut works = t.supply.as_ref().unwrap().production.iter();
        works.any(|p| p.process.site == site && p.finished > 0)
    };
    step_until(&mut s, |t| made(t, "new2") && made(t, "new3"));
    sound(&mut s);
}

/// What joins has what it had. No edit but taking a building away makes any
/// goods or loses some, and neither does its undo.
#[test]
fn no_goods_come_with_a_building_that_joins() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: &Value| {
        let done = s.execute(action(line.clone())).map(drop);
        done.unwrap_or_else(|e| panic!("{line}: {e}"));
    };
    let goods = |s: &mut Stream| {
        let t = s.cache.traffic().unwrap();
        t.sound().unwrap();
        let mut all = std::collections::BTreeMap::new();
        for bin in &t.supply.as_ref().unwrap().stock {
            *all.entry(bin.good.clone()).or_insert(0) += bin.units;
        }
        all.retain(|_, units| *units != 0);
        all
    };
    let place = |id: &str, role: &str, at: [f64; 2]| json!({"op":"place_site","id":id,"role":role,"center":at});
    let road = |on: bool| json!({"op":"connect_site","id":"plot8","connected":on});
    let undo = json!({"op":"undo_layout"});
    // One that stood when work started got its goods then.
    run(&mut s, &place("new0", "house", [147.5, 3.]));
    run(&mut s, &json!({"op":"start_work"}));
    run(&mut s, &json!({"op":"step","ticks":100}));
    let was = goods(&mut s);
    assert!(s.execute(action(undo.clone())).is_err());
    assert_eq!(goods(&mut s), was);
    let meal = |s: &mut Stream| {
        let mut needs = s
            .cache
            .traffic()
            .unwrap()
            .supply
            .as_ref()
            .unwrap()
            .needs
            .iter();
        needs.find(|n| n.site == "plot8").unwrap().due
    };
    // The player lets them eat more than they have, and half as often as a
    // house does by itself.
    let seldom = json!({"units":6,"ticks":7200});
    run(
        &mut s,
        &json!({"op":"set_need","site":"plot8","good":"bread","schedule":seldom}),
    );
    let due = meal(&mut s);
    for line in [
        place("new1", "house", [156., -34.]),
        place("new2", "bakery", [124., 6.]),
        place("new3", "store", [120., -24.]),
        json!({"op":"refit_site","id":"new1","role":"store"}),
        json!({"op":"refit_site","id":"plot9","role":"store"}),
        road(false),
        road(true),
    ] {
        for again in [&line, &undo, &line] {
            run(&mut s, again);
            assert_eq!(goods(&mut s), was, "{line}");
        }
    }
    let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
    let larder = |site: &str| (board.stock.iter()).find(|b| b.site == site && b.good == "bread");
    assert_eq!(larder("plot8").unwrap().units, 5);
    assert_eq!(meal(&mut s), due, "no road puts a meal off");
    // A meal between two edits of its road stays eaten when both are undone,
    // and the next one is due when it was.
    step_until(&mut s, |t| {
        let mut needs = t.supply.as_ref().unwrap().needs.iter();
        needs.any(|n| n.site == "plot8" && n.used == 5)
    });
    let was = goods(&mut s);
    let next = meal(&mut s);
    run(&mut s, &undo);
    run(&mut s, &undo);
    assert_eq!(goods(&mut s), was);
    let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
    let mut needs = board.needs.iter();
    let need = needs.find(|n| n.site == "plot8").unwrap();
    assert!(need.schedule.is_some_and(|s| s.ticks == 7200) && need.lacked);
    assert_eq!((need.used, need.due), (5, next));
    run(&mut s, &json!({"op":"save_slot","slot":"fed"}));
}

#[test]
fn an_undo_never_takes_what_was_brought_to_a_house_that_joined() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop);
    // With one house left there is bread for another.
    for i in 5..=12 {
        run(&mut s, json!({"op":"vacate_site","id":format!("plot{i}")})).unwrap();
    }
    // The bakery bakes once, so that all the bread is ordered in the end.
    let mut plan = s.cache.work().unwrap();
    let bakery = |p: &&mut crate::traffic::Process| p.site == "plot3";
    plan.production.iter_mut().find(bakery).unwrap().batches = 1;
    let bakes = |d: &&mut crate::traffic::Demand| d.from == "plot3";
    plan.requests.iter_mut().find(bakes).unwrap().units = 2;
    s.execute(Action::Supply { plan }).unwrap();
    run(&mut s, json!({"op":"step","ticks":600})).unwrap();
    let house =
        |id: &str, at: [i32; 2]| json!({"op":"place_site","id":id,"role":"house","center":at});
    let bread = json!({"site":"plot1","good":"bread","units":2});
    run(&mut s, house("new1", [126, 0])).unwrap();
    run(&mut s, json!({"op":"restock","stock":bread})).unwrap();
    step_until(&mut s, |t| {
        let mut orders = t.supply.as_ref().unwrap().requests.iter();
        let brought = orders.any(|r| r.demand.to == "new1" && r.delivered != 0);
        brought && !t.site_in_use("new1")
    });
    let there = |s: &mut Stream| {
        let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
        board.stock.iter().find(|b| b.site == "new1").unwrap().units
    };
    let was = there(&mut s);
    assert!(was > 0 && run(&mut s, json!({"op":"undo_layout"})).is_err());
    assert_eq!(there(&mut s), was);
    // With no bread left anywhere the next house is to get its own from where
    // it would if work started now.
    let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
    let left = |site: &str| {
        (board.stock.iter()).any(|b| b.site == site && b.good == "bread" && b.units != 0)
    };
    assert!(!left("plot1") && !left("plot3"));
    run(&mut s, house("new2", [156, -34])).unwrap();
    let to = |d: &crate::traffic::Demand| (d.to == "new2").then(|| format!("{d:?}"));
    let plan = s.cache.work().unwrap();
    let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
    let open = board.requests.iter().filter(|r| !r.closed);
    let orders: Vec<_> = open.filter_map(|r| to(&r.demand)).collect();
    assert!(!orders.is_empty());
    assert_eq!(
        orders,
        plan.requests.iter().filter_map(to).collect::<Vec<_>>()
    );
}

#[test]
fn one_more_is_carried_to_a_house_from_where_the_good_lies() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let undo = json!({"op":"undo_layout"});
    // An edit that closed a house's order does not keep out bread ordered after
    // it.
    let orders = |t: &crate::traffic::Traffic, site: &str| {
        let all = t.supply.as_ref().unwrap().requests.iter();
        Vec::from_iter(all.filter(|r| r.demand.to == site).cloned())
    };
    let connect = |on: bool| json!({"op":"connect_site","id":"plot8","connected":on});
    let more = |site: &str| json!({"op":"order_good","site":site,"good":"bread","units":1});
    let restock =
        |site: &str| json!({"op":"restock","stock":{"site":site,"good":"bread","units":30}});
    let store = json!({"op":"refit_site","id":"plot8","role":"store"});
    let lies = |s: &mut Stream| {
        let bins = s.cache.traffic().unwrap().lies_at("plot8");
        bins.iter().map(|b| b.units).sum::<u32>()
    };
    run(&mut s, json!({"op":"start_work"}));
    run(&mut s, connect(false));
    run(&mut s, connect(true));
    run(&mut s, restock("plot1"));
    run(&mut s, more("plot8"));
    step_until(&mut s, |t| orders(t, "plot8")[0].delivered != 0);
    // What comes to a house that is a store for a while is not lost when that
    // is undone, but the house has no place for timber.
    drop(s);
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    // With few houses to serve it is soon brought.
    for i in [5, 6, 7, 9, 10, 11, 12] {
        run(&mut s, json!({"op":"vacate_site","id":format!("plot{i}")}));
    }
    run(&mut s, json!({"op":"start_work"}));
    run(&mut s, json!({"op":"step","ticks":1200}));
    step_until(&mut s, |t| t.keeps("plot8").is_ok());
    let had = lies(&mut s);
    run(&mut s, store.clone());
    run(&mut s, restock("plot8"));
    run(&mut s, undo.clone());
    assert_eq!(lies(&mut s), had + 30);
    run(&mut s, json!({"op":"save_slot","slot":"undone"}));
    run(&mut s, store.clone());
    let timber = json!({"site":"plot8","good":"timber","units":1});
    run(&mut s, json!({"op":"restock","stock":timber}));
    let why = s.execute(action(undo.clone())).map(drop).unwrap_err();
    assert!(why.to_string().contains("timber"), "{why}");
    // Once one more was brought it stays a store, and nothing is lost by that.
    run(&mut s, restock("plot1"));
    run(&mut s, more("plot8"));
    step_until(&mut s, |t| {
        let mut to = orders(t, "plot8").into_iter();
        to.any(|r| r.demand.from == "plot1" && r.delivered != 0)
    });
    let came = lies(&mut s);
    let why = s.execute(action(undo)).map(drop).unwrap_err();
    assert!(why.to_string().contains("plot8"), "{why}");
    assert_eq!(lies(&mut s), came);
    run(&mut s, json!({"op":"save_slot","slot":"brought"}));
    // A store that came later is asked for one more if it has some.
    let grown = |s: &mut Stream| {
        let two = orders(s.cache.traffic().unwrap(), "plot4");
        assert!(two.len() == 2);
        run(s, restock(&two[1].demand.from));
        run(s, more("plot4"));
        let now = orders(s.cache.traffic().unwrap(), "plot4");
        [0, 1].map(|n| now[n].demand.units - two[n].demand.units)
    };
    drop(s);
    let mut s = pkg.stream();
    run(&mut s, json!({"op":"start_work"}));
    run(&mut s, store);
    assert_eq!(grown(&mut s), [0, 1]);
    // In a delivery where nobody carries from there, one more does not wait at
    // the empty one: it is refused, and the store that has bread is named.
    let mut plan = s.cache.work().unwrap();
    plan.crews.retain(|crew| crew.home != "plot8");
    plan.requests.retain(|d| d.from != "plot8");
    for goods in [&mut plan.stock, &mut plan.kept] {
        goods.retain(|bin| bin.site != "plot8");
    }
    s.execute(Action::Supply { plan }).unwrap();
    run(&mut s, restock("plot8"));
    let before = told(&mut s);
    let why = s.execute(action(more("plot4"))).map(drop).unwrap_err();
    assert!(why.to_string().contains("plot8"), "{why}");
    assert_eq!(told(&mut s), before);
    // Nor for the little at the other store that is promised: both are named.
    let little = json!({"site":"plot1","good":"bread","units":3});
    run(&mut s, json!({"op":"restock","stock":little}));
    let why = s.execute(action(more("plot4"))).map(drop).unwrap_err();
    let named = |id| why.to_string().contains(id);
    assert!(named("plot8") && named("plot1"), "{why}");
    // With two stores from the start, it is asked of the one that has any.
    run(&mut s, json!({"op":"start_work"}));
    assert_eq!(grown(&mut s), [0, 1]);
}

#[test]
fn a_person_is_the_same_one_when_their_house_is_rebuilt_and_after_a_load() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let ids = |list: &[crate::Listed]| list.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
    // The crews are people of the houses, each with one job.
    let settled = s.cache.listing().unwrap();
    bread_without(&mut s, []);
    let before = s.cache.listing().unwrap();
    assert_eq!(ids(&before), ids(&settled));
    let carriers = before.iter().filter(|p| p.work.is_some()).count();
    assert_eq!(carriers, crews(s.cache.traffic().unwrap()));
    let seat = 0;
    let id = who(&mut s, seat);
    let person = s.cache.person(&id).unwrap();
    assert_eq!(person.home.as_deref(), Some("plot12"));
    assert_eq!(person.work.as_deref(), Some("plot1"));
    let first = s.cache.people.clone();
    let center = s.navigation().unwrap().paths["plot12"].center;
    let vacate = json!({"op":"vacate_site","id":"plot12"});
    let place = json!({"op":"place_site","id":"site1","role":"house","center":center});
    // Without their house they work on.
    run(&mut s, vacate);
    let homeless = s.cache.person(&id).unwrap();
    assert_eq!((homeless.home, &homeless.work), (None, &person.work));
    run(&mut s, json!({"op":"step","ticks":900}));
    assert!(s.cache.traffic().unwrap().agents[seat].position.is_some());
    let vacated = s.cache.people.clone();
    // Another house there takes them in before it registers anyone new.
    run(&mut s, place.clone());
    let rebuilt = s.cache.listing().unwrap();
    for was in &before {
        let now = rebuilt.iter().find(|p| p.id == was.id).unwrap();
        let home = was
            .home
            .as_deref()
            .map(|h| if h == "plot12" { "site1" } else { h });
        assert_eq!((now.home.as_deref(), &now.work), (home, &was.work));
    }
    run(&mut s, json!({"op":"undo_layout"}));
    assert_eq!(s.cache.people, vacated);
    run(&mut s, place);
    // Off the job, over a save and a load, and back at it.
    let duty = |on| json!({"op":"duty","resident":id,"on":on});
    run(&mut s, duty(false));
    run(&mut s, json!({"op":"save_slot","slot":"home"}));
    let saved = s.cache.listing().unwrap();
    run(&mut s, json!({"op":"step","ticks":300}));
    run(&mut s, json!({"op":"load_slot","slot":"home"}));
    assert_eq!(s.cache.listing().unwrap(), saved);
    run(&mut s, duty(true));
    assert_eq!(s.cache.traffic().unwrap().seat(&id), Some(seat));
    // What was built before the save can still be undone, person by person.
    run(&mut s, json!({"op":"undo_layout"}));
    run(&mut s, json!({"op":"undo_layout"}));
    assert_eq!(s.cache.people, first);
}

#[test]
fn someone_of_a_kind_that_carries_nothing_stays_out_whatever_is_delivered() {
    use crate::traffic::walk::Place;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let id: crate::PersonId = "stranger#1".parse().unwrap();
    let at = |s: &mut Stream| {
        let t = s.cache.traffic().unwrap();
        t.agents[t.seat(&id).unwrap()].at().unwrap()
    };
    let settled = s.cache.people.clone();
    run(&mut s, json!({"op":"save_slot","slot":"before"}));
    // Nobody delivers anything, and they walk all the same.
    let put = json!({"op":"put_person","kind":"stranger","at":[110,30]});
    run(&mut s, put);
    let far = [112., 14.];
    let (resident, to) = (id.clone(), Place::Ground(far));
    s.execute(Action::Send { resident, to }).unwrap();
    run(&mut s, json!({"op":"step","ticks":300}));
    let first = at(&mut s);
    assert!((first.z - 30.).abs() > 3., "{first}");
    // A delivery finds them there, and leaves them there. They walk on.
    bread_without(&mut s, []);
    assert!(crews(s.cache.traffic().unwrap()) > 0);
    let second = at(&mut s);
    assert!(second.z <= first.z + 0.1, "{first} {second}");
    let before = told(&mut s);
    for on in [true, false] {
        let duty = json!({"op":"duty","resident":id,"on":on});
        assert!(s.execute(action(duty)).is_err());
    }
    assert_eq!(told(&mut s), before);
    run(&mut s, json!({"op":"clear_motion"}));
    assert_eq!(crews(s.cache.traffic().unwrap()), 0);
    assert!(at(&mut s).distance(second) < 0.1);
    run(&mut s, json!({"op":"save_slot","slot":"out"}));
    let saved = (at(&mut s), s.cache.people.clone());
    let arrive = |s: &mut Stream| {
        step_until(s, |t| stands(t, t.seat(&id).unwrap()));
        at(s)
    };
    let end = arrive(&mut s);
    assert!((end.x - far[0]).hypot(end.z - far[1]) < 0.5, "{end}");
    run(&mut s, json!({"op":"load_slot","slot":"out"}));
    assert_eq!((at(&mut s), s.cache.people.clone()), saved);
    assert_eq!(arrive(&mut s), end);
    // Whoever lives here stays.
    let settler = settled.iter().next().unwrap().0.clone();
    let remove = |id: &crate::PersonId| json!({"op":"remove_person","resident":id});
    assert!(s.execute(action(remove(&settler))).is_err());
    run(&mut s, remove(&id));
    assert!(s.cache.people.get(&id).is_none());
    assert!(s.cache.walked().is_none_or(|t| t.seat(&id).is_none()));
    // A save from before they came knows nothing of them.
    run(&mut s, json!({"op":"load_slot","slot":"before"}));
    assert_eq!(s.cache.people, settled);
}

/// Somebody new who can strike, put on the ground here.
fn striker(s: &mut Stream, at: [f64; 2]) -> crate::PersonId {
    let kind = "stranger".parse().unwrap();
    match s.execute(Action::PutPerson { kind, at }).unwrap() {
        Reply::PersonPut { resident, .. } => resident,
        _ => panic!("another reply"),
    }
}

/// Order somebody to strike a target. Why they only wait close by, if so.
fn strike(
    s: &mut Stream,
    resident: &crate::PersonId,
    target: crate::harm::Target,
) -> std::result::Result<Option<crate::traffic::strike::Wait>, String> {
    let (resident, target) = (resident.clone(), Some(target));
    match s.execute(Action::Strike { resident, target })? {
        Reply::Strike { order, .. } => Ok(order.waits),
        _ => panic!("another reply"),
    }
}

#[test]
fn two_strike_a_panel_until_it_breaks_and_a_load_between_blows_ends_the_same() {
    use crate::harm::Target;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    bread_without(&mut s, []);
    let two = [[112., 0.], [112., 4.]].map(|at| striker(&mut s, at));
    let seat = (s.cache.traffic().unwrap()).seat(&two[0]).unwrap();
    let within = [125., 30.];
    let round = on_foot(&mut s, seat, within).unwrap();
    let panel = |part: &str| Target::Part {
        site: "watch2-b3".into(),
        part: part.into(),
    };
    let before = told(&mut s);
    let villager = who(&mut s, 0);
    // Whoever is at work strikes nothing.
    assert!(strike(&mut s, &villager, panel("stakes")).is_err());
    run(&mut s, json!({"op":"duty","resident":villager,"on":false}));
    assert!(strike(&mut s, &two[0], panel("roof")).is_err());
    assert!(strike(&mut s, &two[0], Target::Person(two[0].clone())).is_err());
    run(&mut s, json!({"op":"duty","resident":villager,"on":true}));
    assert_eq!(told(&mut s)[..2], before[..2]);
    for one in &two {
        assert_eq!(strike(&mut s, one, panel("stakes")).unwrap(), None);
    }
    let left = |s: &Stream| s.cache.harm().parts.values().next().map(|h| h.0);
    let struck = |s: &mut Stream| {
        for _ in 0..2000 {
            if left(s).is_some_and(|c| c.left < c.of / 2) {
                return;
            }
            run(s, json!({"op":"step","ticks":1}));
        }
        panic!("nobody strikes");
    };
    struck(&mut s);
    run(&mut s, json!({"op":"save_slot","slot":"blows"}));
    let saved = (left(&s), told(&mut s));
    let down = |s: &mut Stream| {
        for _ in 0..2000 {
            if left(s).is_none() {
                return s.cache.traffic().unwrap().tick;
            }
            run(s, json!({"op":"step","ticks":1}));
        }
        panic!("it never breaks");
    };
    let tick = down(&mut s);
    let by: std::collections::BTreeSet<_> = s
        .cache
        .harm()
        .blows()
        .iter()
        .map(|b| b.by.clone())
        .collect();
    assert_eq!(by, two.iter().cloned().collect());
    let through = on_foot(&mut s, seat, within).unwrap();
    assert!(through < round - 20., "{through} of {round}");
    run(&mut s, json!({"op":"load_slot","slot":"blows"}));
    assert_eq!((left(&s), told(&mut s)), saved);
    assert_eq!(down(&mut s), tick);
    // It is no break by hand, and an undo leaves it.
    assert!(s.execute(action(json!({"op":"undo_layout"}))).is_err());
    assert_eq!(on_foot(&mut s, seat, within).unwrap(), through);
}

/// A break by a blow, a gate that a rule shuts and a repair that it orders end
/// the undo history, also through a load. What the player does next is theirs
/// to undo, and no more than that.
#[cfg(feature = "luau-dispatch")]
#[test]
fn an_undo_takes_back_only_what_the_player_did() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let broken = |s: &Stream| {
        let passages = &s.navigation().unwrap().passages;
        let down = |id| (passages.get(id)).is_some_and(|site| !site.broken.is_empty());
        ["watch2-b3", "watch2-b7", "watch2-b8"].map(down)
    };
    let wreck = |id: &str| json!({"op":"break","id":id,"part":"stakes"});
    let refused = |s: &mut Stream, since: &str| {
        assert_eq!(s.cache.worker.undos, 0);
        let before = broken(s);
        let why = s.execute(Action::UndoLayout {}).map(drop).unwrap_err();
        assert!(why.contains(since), "{why}");
        assert_eq!(broken(s), before);
    };
    run(&mut s, json!({"op":"start_work"}));
    run(&mut s, wreck("watch2-b8"));
    assert_eq!(s.cache.worker.undos, 1);
    let foe = striker(&mut s, [112., 0.]);
    let panel = crate::harm::Target::Part {
        site: "watch2-b3".into(),
        part: "stakes".into(),
    };
    strike(&mut s, &foe, panel).unwrap();
    for _ in 0..200 {
        if broken(&s)[0] {
            break;
        }
        run(&mut s, json!({"op":"step","ticks":60}));
    }
    assert_eq!(broken(&s), [true, false, true]);
    refused(&mut s, "watch2-b3");
    run(&mut s, json!({"op":"save_slot","slot":"breach"}));
    run(&mut s, json!({"op":"load_slot","slot":"breach"}));
    refused(&mut s, "watch2-b3");

    run(&mut s, wreck("watch2-b7"));
    run(&mut s, json!({"op":"undo_layout"}));
    assert_eq!(broken(&s), [true, false, true]);
    refused(&mut s, "watch2-b3");

    run(&mut s, wreck("watch2-b7"));
    let since = s.cache.traffic().unwrap().tick;
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            local at = event.tick - {since}
            if at > 0 and at <= 60 then order.gate('watch-gate1', false) end
            if at > 60 and at <= 120 then order.repair('watch2-b8', 'stakes') end
        end }}"
    )));
    run(&mut s, json!({"op":"step","ticks":60}));
    assert!(s.navigation().unwrap().passages["watch-gate1"].gate_closed());
    refused(&mut s, "watch-gate1");
    assert!(s.navigation().unwrap().passages["watch-gate1"].gate_closed());

    run(&mut s, wreck("watch2-b9"));
    run(
        &mut s,
        json!({"op":"restock","stock":{"site":"plot1","good":"timber","units":9}}),
    );
    step_until(&mut s, |t| {
        t.builds()
            .first()
            .is_some_and(|b| b.phase.name() == "stands")
    });
    assert_eq!(broken(&s), [true, true, false]);
    refused(&mut s, "watch2-b8");
    assert!(s.cache.slot.refused().is_none() && s.cache.slot.failed().is_none());
}

#[test]
fn a_carrier_struck_down_lies_beside_their_load_through_a_save_and_the_next_delivery() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    s.execute(bread(1)).unwrap();
    let one = striker(&mut s, [131., -14.]);
    // The first one out carries a load. Whoever works somewhere walks alone.
    let out = |a: &crate::traffic::Agent| a.lane.is_some() && a.position.is_some();
    step_by(&mut s, |t| t.agents.iter().any(out));
    let mut agents = s.cache.traffic().unwrap().agents.iter();
    let carrier = agents.find(|a| out(a)).unwrap().person.clone().unwrap();
    let home = s.cache.people.get(&carrier).cloned().unwrap();
    strike(&mut s, &one, crate::harm::Target::Person(carrier.clone())).unwrap();
    let lies = |t: &crate::traffic::Traffic| {
        t.agents[t.seat(&carrier).unwrap()]
            .fallen
            .as_deref()
            .cloned()
    };
    step_until(&mut s, |t| lies(t).is_some());
    let fell = lies(s.cache.traffic().unwrap()).unwrap();
    // The load is on record where it fell, and its unit is asked for again.
    let trace = serde_json::to_value(
        s.execute(Action::CustodyTrace {
            since: None,
            limit: None,
        })
        .unwrap(),
    )
    .unwrap();
    assert_eq!(trace["lost"].as_array().map(Vec::len), Some(1), "{trace}");
    assert_eq!(trace["lost"][0]["by"], json!(carrier));
    assert!(fell.load.is_some());
    let person = s.cache.people.get(&carrier).cloned().unwrap();
    assert!(person.fallen() && person.home == home.home && person.work == home.work);
    let resident = carrier.clone();
    assert!(s.execute(Action::Duty { resident, on: true }).is_err());
    run(&mut s, json!({"op":"save_slot","slot":"fell"}));
    let saved = told(&mut s);
    run(&mut s, json!({"op":"load_slot","slot":"fell"}));
    assert_eq!(told(&mut s), saved);
    // The same body and load without a delivery, and in the next one, which
    // hires others.
    run(&mut s, json!({"op":"clear_motion"}));
    assert_eq!(lies(s.cache.traffic().unwrap()), Some(fell.clone()));
    s.execute(bread(1)).unwrap();
    let t = s.cache.traffic().unwrap();
    assert_eq!(lies(t), Some(fell));
    assert_eq!(t.agents[t.seat(&carrier).unwrap()].lane, None);
    // Whoever cannot carry changes nothing. Somebody who can brings it, by the
    // same name, and a save on the way ends the same.
    let take = |s: &mut Stream, who: &crate::PersonId| {
        let (resident, load) = (who.clone(), carrier.clone());
        s.execute(Action::TakeLoad { resident, load }).map(drop)
    };
    let before = told(&mut s);
    assert!(take(&mut s, &one).is_err());
    assert_eq!(told(&mut s), before);
    let now = |t: &crate::traffic::Traffic| t.losses()[0].now.clone();
    // Whoever comes for it and is taken away leaves it to others.
    let placed = json!({"op":"put_person","kind":"villager","at":[131., -14.]});
    let Reply::PersonPut { resident, .. } = s.execute(action(placed)).unwrap() else {
        panic!("somebody was put")
    };
    take(&mut s, &resident).unwrap();
    // They come for it in the next delivery as well.
    run(&mut s, json!({"op":"clear_motion"}));
    s.execute(bread(1)).unwrap();
    assert!(matches!(
        now(s.cache.traffic().unwrap()),
        Now::Awaits { .. }
    ));
    s.execute(Action::RemovePerson { resident }).unwrap();
    assert_eq!(now(s.cache.traffic().unwrap()), Now::Lies);
    let other = who(&mut s, 0);
    run(&mut s, json!({"op":"duty","resident":other,"on":false}));
    take(&mut s, &other).unwrap();
    step_until(&mut s, |t| matches!(now(t), Now::Carried { .. }));
    // No delivery ends or starts over it.
    let held = told(&mut s);
    assert!(s.execute(action(json!({"op":"clear_motion"}))).is_err());
    assert!(s.execute(bread(1)).is_err());
    assert_eq!(told(&mut s), held);
    assert_eq!(lies(s.cache.traffic().unwrap()).unwrap().load, None);
    run(&mut s, json!({"op":"save_slot","slot":"taken"}));
    let brought = |s: &mut Stream| {
        step_until(s, |t| matches!(now(t), Now::Brought { .. }));
        s.cache.traffic().unwrap().sound().unwrap();
        told(s)
    };
    let ends = brought(&mut s);
    run(&mut s, json!({"op":"load_slot","slot":"taken"}));
    assert_eq!(brought(&mut s), ends);
    // Whoever is stopped with it goes on if there is a way.
    run(&mut s, json!({"op":"load_slot","slot":"taken"}));
    s.execute(Action::Step { ticks: 120 }).unwrap();
    let t = s.cache.traffic().unwrap();
    let seat = t.seat(&other).unwrap();
    t.agents[seat].walk.as_mut().unwrap().cut();
    s.execute(Action::Step { ticks: 60 }).unwrap();
    let t = s.cache.traffic().unwrap();
    let on = matches!(now(t), Now::Carried { .. }) && !stands(t, seat);
    assert!(on, "{:?} {:?}", now(t), t.agents[seat].walk);
    // With none it lies where they stand, also in the next delivery, and
    // somebody else can bring it.
    let at = t.agents[seat].at();
    t.lift(seat, &mut crate::traffic::walk::Nowhere);
    let left = |t: &crate::traffic::Traffic| (now(t), Some(t.losses()[0].at));
    assert_eq!(left(t), (Now::Lies, at));
    run(&mut s, json!({"op":"clear_motion"}));
    s.execute(bread(1)).unwrap();
    assert_eq!(left(s.cache.traffic().unwrap()), (Now::Lies, at));
    let placed = json!({"op":"put_person","kind":"villager","at":[131., -14.]});
    let Reply::PersonPut { resident, .. } = s.execute(action(placed)).unwrap() else {
        panic!("somebody was put")
    };
    take(&mut s, &resident).unwrap();
    brought(&mut s);
    // Whoever was under an order before still is.
    let t = s.cache.traffic().unwrap();
    assert!(!t.agents[t.seat(&resident).unwrap()].free);
}

/// Work gets another load for the one that fell. That one goes back to the
/// store then, and no unit is lost or made.
#[test]
fn a_load_whose_order_got_another_goes_back_to_where_it_came_from() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    run(&mut s, json!({"op":"start_work"}));
    run(
        &mut s,
        json!({"op":"break","id":"watch2-b3","part":"stakes"}),
    );
    run(
        &mut s,
        json!({"op":"order_work","work":{"kind":"repair","id":"watch2-b3","part":"stakes"},
            "takes":{"goods":[{"good":"planks","units":1}],"ticks":60}}),
    );
    run(
        &mut s,
        json!({"op":"restock","stock":{"site":"plot1","good":"planks","units":2}}),
    );
    let laden = |t: &crate::traffic::Traffic| {
        let theirs = Some(t.builds()[0].requests[0]);
        let mut crews = (0..t.agents.len()).filter_map(|seat| t.resident(seat).ok());
        let r = crews.find(|r| r.carrying && r.request == theirs)?;
        r.agent.person.clone()
    };
    step_by(&mut s, |t| laden(t).is_some());
    let carrier = laden(s.cache.traffic().unwrap()).unwrap();
    // Beside the way out of the store.
    let foe = striker(&mut s, [134., 12.5]);
    strike(&mut s, &foe, crate::harm::Target::Person(carrier.clone())).unwrap();
    step_until(&mut s, |t| !t.losses().is_empty());
    assert_eq!(s.cache.traffic().unwrap().losses()[0].good, "planks");
    let stands = |t: &crate::traffic::Traffic| {
        matches!(
            t.builds()[0].phase,
            crate::traffic::build::Phase::Stands { .. }
        )
    };
    step_until(&mut s, stands);
    let planks = |s: &mut Stream| {
        let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
        let bins = board.stock.iter().filter(|b| b.good == "planks");
        bins.map(|b| b.units).sum::<u32>()
    };
    let left = planks(&mut s);
    // Somebody without work comes for it from home.
    let mut others = s.cache.traffic().unwrap().agents.iter();
    let other = others.find(|a| a.rests_indoors() && a.home.is_some() && a.kind.carries());
    let resident = other.unwrap().person.clone().unwrap();
    let (taker, load) = (resident.clone(), carrier);
    s.execute(Action::TakeLoad { resident, load }).unwrap();
    // A save on the way knows that nothing else holds them.
    let slots = crate::regions::storage::Temporary::new().unwrap();
    s.cache.saves = Some(slots.0.clone());
    run(&mut s, json!({"op":"save_slot","slot":"comes"}));
    run(&mut s, json!({"op":"load_slot","slot":"comes"}));
    step_until(
        &mut s,
        |t| matches!(&t.losses()[0].now, Now::Brought { to, .. } if to == "plot1"),
    );
    assert_eq!((left, planks(&mut s)), (0, 1));
    s.cache.traffic().unwrap().sound().unwrap();
    // Nothing holds them any more, and they go home by themselves.
    step_until(&mut s, |t| t.at_home(&taker));
}

#[test]
fn somebody_outside_a_door_can_be_reached_from_the_street() {
    use crate::harm::Target;
    let pkg = river_valley();
    // Both orders must find narrow standing space between the usual samples,
    // without relaxing clearance or walking through the person already there.
    for at_sight in [false, true] {
        let mut s = pkg.stream();
        bread_without(&mut s, 0..6);
        s.execute(action(json!({"op":"wall","id":"remote","kit":"palisade",
            "points":[[107,-80],[107,-74],[107,-58]],"openings":[[107,-70]]})))
            .unwrap();
        let kind = "villager".parse().unwrap();
        let at = [134.35, -18.5];
        let Reply::PersonPut { resident, .. } = s.execute(Action::PutPerson { kind, at }).unwrap()
        else {
            panic!("another reply")
        };
        let foe = striker(&mut s, [138., -13.]);
        let target = if at_sight {
            Target::Kinds(vec![kind])
        } else {
            Target::Person(resident.clone())
        };
        strike(&mut s, &foe, target).unwrap();
        step_by(&mut s, |t| {
            t.agents[t.seat(&foe).unwrap()]
                .walk
                .as_ref()
                .is_some_and(|w| w.to.is_some())
        });
        let t = s.cache.traffic().unwrap();
        let line: Vec<_> = t
            .line_ahead(t.seat(&foe).unwrap())
            .into_iter()
            .map(|p| p.xz())
            .collect();
        let victim = glam::DVec2::from(at);
        let nearest = crate::routes::closest(victim, &line);
        assert!(
            nearest.distance(victim) >= crate::traffic::walk::PAST - 1e-6,
            "{line:?}"
        );
        let gate = |state| action(json!({"op":"gate_closure","id":"remote-gate1","action":state}));
        s.execute(gate("close")).unwrap();
        step_by(&mut s, |t| t.agents[t.seat(&foe).unwrap()].ready != 0);
        let person = s.cache.people.get(&resident).unwrap();
        assert!(person.hurt > 0 && !person.fallen());
        s.execute(gate("open")).unwrap();
        step_until(&mut s, |t| {
            t.agents[t.seat(&resident).unwrap()].fallen.is_some()
        });
        s.execute(gate("close")).unwrap();
        s.execute(action(json!({"op":"vacate_site","id":"plot9"})))
            .unwrap();
    }
}

#[test]
fn contact_still_needs_an_open_approach_and_somebody_outdoors() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, 0..6);
    let foe = striker(&mut s, [112., -68.]);
    let kind = "villager".parse().unwrap();
    let at = [98., -68.];
    let Reply::PersonPut { resident, .. } = s.execute(Action::PutPerson { kind, at }).unwrap()
    else {
        panic!("another reply")
    };
    let target = crate::harm::Target::Person(resident);
    // A real obstruction of the attacker's standing place is still refused.
    assert!(
        s.execute(action(json!({"op":"wall","id":"occupied","kit":"palisade",
        "points":[[112,-80],[112,-74],[112,-58]]})))
            .is_err()
    );
    s.execute(action(json!({"op":"wall","id":"wall1","kit":"palisade",
        "points":[[107,-80],[107,-74],[107,-58]],"openings":[[107,-70]]})))
        .unwrap();
    s.execute(action(
        json!({"op":"gate_closure","id":"wall1-gate1","action":"close"}),
    ))
    .unwrap();
    assert!(strike(&mut s, &foe, target.clone()).is_err());
    let indoors = crate::harm::Target::Person("plot5.2".parse().unwrap());
    assert!(strike(&mut s, &foe, indoors).is_err());
    s.execute(action(
        json!({"op":"gate_closure","id":"wall1-gate1","action":"open"}),
    ))
    .unwrap();
    strike(&mut s, &foe, target).unwrap();
}

#[test]
fn as_many_as_fit_strike_and_the_idle_make_room() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let kind = "villager".parse().unwrap();
    let at = [92., 20.];
    let Reply::PersonPut {
        resident: target, ..
    } = s.execute(Action::PutPerson { kind, at }).unwrap()
    else {
        panic!("another reply")
    };
    let ring = [
        [-10., 0.],
        [-10., 4.],
        [-10., -4.],
        [-6., 8.],
        [-2., 10.],
        [3., 10.],
        [8., 8.],
        [10., 3.],
        [10., -2.],
        [8., -7.],
        [2., -10.],
        [-5., -9.],
    ];
    let group = ring.map(|[x, z]| striker(&mut s, [at[0] + x, at[1] + z]));
    let waits = group.each_ref().map(|one| {
        let target = crate::harm::Target::Person(target.clone());
        strike(&mut s, one, target).unwrap()
    });
    let placed = waits.iter().filter(|w| w.is_none()).count();
    assert!(placed >= 4 && placed < group.len(), "{waits:?}");
    step_until(&mut s, |t| {
        t.agents[t.seat(&target).unwrap()].fallen.is_some()
    });
    // It ends the order for everyone.
    assert!(
        !s.cache
            .traffic()
            .unwrap()
            .agents
            .iter()
            .any(|a| a.strikes())
    );
    // Whoever only stands before a panel makes room for one who strikes it, on
    // this side of the wall, and so does that one once they stop.
    for z in [0.5, 3., 5.5, 8.] {
        striker(&mut s, [116., z]);
    }
    let panel = crate::harm::Target::Part {
        site: "watch2-b4".into(),
        part: "stakes".into(),
    };
    let left = |s: &Stream| s.cache.harm().parts.values().next().map(|h| h.0.left);
    for one in [[108., 4.], [108., 7.]].map(|at| striker(&mut s, at)) {
        strike(&mut s, &one, panel.clone()).unwrap();
        let before = left(&s);
        let struck = (0..15).any(|_| {
            s.execute(Action::Step { ticks: 60 }).unwrap();
            left(&s) != before
        });
        let t = s.cache.traffic().unwrap();
        let at = t.agents[t.seat(&one).unwrap()].at().unwrap();
        assert!(struck && left(&s).is_some() && at.x < 118., "{one} {at}");
        let (resident, target) = (one, None);
        s.execute(Action::Strike { resident, target }).unwrap();
    }
    // Beside the houses a way leads only to a few of the places in reach.
    let at = [130., 0.5];
    let Reply::PersonPut { resident, .. } = s.execute(Action::PutPerson { kind, at }).unwrap()
    else {
        panic!("another reply")
    };
    let waits = [95., 98., 101., 104.].map(|x| {
        let one = striker(&mut s, [x, 32.]);
        strike(&mut s, &one, crate::harm::Target::Person(resident.clone())).unwrap()
    });
    let room = Some(crate::traffic::strike::Wait::Room);
    assert!(waits.contains(&None) && waits.contains(&room), "{waits:?}");
}

/// Whoever strikes at sight goes back to their post once whom they went for
/// lies there. While others fill it they ask less and less often, and go once
/// there is room.
#[test]
fn whoever_finds_their_post_full_asks_less_and_less_often() {
    use crate::{harm::Target, traffic::walk::Place};
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, 0..6);
    let post = [138., -13.];
    let put = |s: &mut Stream, kind: &str, at| {
        let kind = kind.parse().unwrap();
        match s.execute(Action::PutPerson { kind, at }) {
            Ok(Reply::PersonPut { resident, .. }) => Some(resident),
            _ => None,
        }
    };
    let foe = put(&mut s, "stranger", post).unwrap();
    let (resident, to) = (foe.clone(), Place::Ground(post));
    s.execute(Action::Send { resident, to }).unwrap();
    let kinds = Target::Kinds(vec!["villager".parse().unwrap()]);
    strike(&mut s, &foe, kinds).unwrap();
    let prey = put(&mut s, "villager", [134.8, -36.]).unwrap();
    let seat = |t: &crate::traffic::Traffic, id| t.seat(id).unwrap();
    step_until(&mut s, |t| t.agents[seat(t, &prey)].fallen.is_some());
    let spots = (0..289).map(|n| [n % 17, n / 17].map(|i| f64::from(i) * 1.5 - 12.));
    let crowd: Vec<_> = spots
        .filter_map(|[x, z]| put(&mut s, "stranger", [post[0] + x, post[1] + z]))
        .collect();
    s.execute(Action::Step { ticks: 1_500 }).unwrap();
    let t = s.cache.traffic().unwrap();
    let hunt = serde_json::to_value(&t.agents[seat(t, &foe)].strike).unwrap();
    let asked = hunt["lost"].as_u64().unwrap();
    assert!(
        (2..=6).contains(&asked),
        "{} stand there: {hunt}",
        crowd.len()
    );
    for resident in crowd {
        s.execute(Action::RemovePerson { resident }).unwrap();
    }
    step_until(&mut s, |t| {
        let foe = seat(t, &foe);
        stands(t, foe) && t.body(foe).unwrap().xz().distance(post.into()) < 3.
    });
}

/// Whoever is to strike a kind at sight goes for the nearest they see and then
/// for the next. The voice that told them so hears what came of their blows,
/// and learns of nobody: nor does the valley.
#[cfg(all(feature = "luau-dispatch", feature = "viewer"))]
#[test]
fn a_voice_has_its_own_strike_at_sight_and_learns_nothing_of_whom() {
    use crate::{
        harm::{Outcome, Target},
        traffic::walk::Place,
    };
    let pkg = river_valley();
    let mut s = pkg.stream();
    bread_without(&mut s, 0..6);
    let put = |s: &mut Stream, at| {
        let kind = "villager".parse().unwrap();
        match s.execute(Action::PutPerson { kind, at }).unwrap() {
            Reply::PersonPut { resident, .. } => resident,
            _ => panic!("another reply"),
        }
    };
    let [next, near] = [[92., 34.], [92., 20.]].map(|at| put(&mut s, at));
    let foe = striker(&mut s, [92., 10.]);
    s.cache.apply_rule(crate::dispatch::Draft::fixture(
        "return { version = 2, every = 60, tick = function() end,
            voices = { { kinds = { 'stranger' }, tick = function(event, ask, order)
                local all = ask.people()
                if #all ~= 1 or #ask.sightings() > 0 then all.wrong() end
                -- Told so again and again, they still land a blow.
                order.strike(all[1].id, { 'villager' })
            end, strike = function(event)
                if event.person or event.harm or event.left or event.takes or not event.outcome
                then event.wrong() end
            end } } }",
    ));
    let lies = |t: &crate::traffic::Traffic, id| t.agents[t.seat(id).unwrap()].fallen.is_some();
    step_until(&mut s, |t| lies(t, &next));
    s.execute(Action::Step { ticks: 180 }).unwrap();
    let slot = &s.cache.slot;
    assert!(slot.failed().is_none() && slot.refused().is_none());
    let blows = s.cache.harm().blows().iter();
    let fell = blows.filter(|b| b.outcome == Outcome::Falls);
    let fell: Vec<_> = fell.map(|b| b.target.clone()).collect();
    assert_eq!(fell, [near, next.clone()].map(Target::Person));
    // Nobody is left: they stand, and the order does too.
    let t = s.cache.traffic().unwrap();
    let seat = t.seat(&foe).unwrap();
    assert!(stands(t, seat) && t.agents[seat].strike.as_ref().unwrap().now().is_none());
    assert!(s.cache.told(None, None).unwrap().sightings.is_empty());
    assert!(s.cache.untold(&foe).unwrap().is_none());

    // Whom they walk after is gone, which they cannot know: they go on to where
    // they saw them last, and not to where they were to meet.
    let gone = put(&mut s, [100., 20.]);
    let (resident, to) = (gone.clone(), Place::Ground([108., -34.]));
    s.execute(Action::Send { resident, to }).unwrap();
    step_until(&mut s, |t| !stands(t, seat));
    s.execute(Action::Step { ticks: 60 }).unwrap();
    let t = s.cache.traffic().unwrap();
    let last = t.body(t.seat(&gone).unwrap()).unwrap();
    s.execute(Action::RemovePerson { resident: gone }).unwrap();
    step_until(&mut s, |t| stands(t, seat));
    let far = s
        .cache
        .traffic()
        .unwrap()
        .body(seat)
        .unwrap()
        .distance(last);
    assert!(far < 5., "{far}");

    let foes = std::cell::RefCell::new(vec![foe]);
    // One who stands behind the gate is out of sight on the way through it.
    // They go on to where they saw them.
    let hunts = |s: &mut Stream, prey| {
        let resident = foes.borrow_mut().pop().unwrap();
        s.execute(Action::RemovePerson { resident }).unwrap();
        let (foe, prey) = (striker(s, [138., -13.]), put(s, prey));
        let kinds = Target::Kinds(vec!["villager".parse().unwrap()]);
        strike(s, &foe, kinds).unwrap();
        foes.borrow_mut().push(foe.clone());
        (foe, prey)
    };
    let (_, behind) = hunts(&mut s, [134.8, -36.]);
    step_until(&mut s, |t| lies(t, &behind));
    // Whoever sees them fall where nobody may stand stops just beyond.
    let gate = s.navigation().unwrap().passages["watch-gate1"].center;
    let (foe, prey) = hunts(&mut s, [134.8, -31.]);
    let far = |t: &crate::traffic::Traffic| {
        let at = t.body(t.seat(&foe).unwrap()).unwrap();
        at.xz().distance(gate)
    };
    let sees = |t: &crate::traffic::Traffic| {
        let strike = t.agents[t.seat(&foe).unwrap()].strike.as_ref();
        strike.unwrap().now().is_some()
    };
    step_by(&mut s, |t| far(t) < 1. && sees(t));
    let t = s.cache.traffic().unwrap();
    t.fall(t.seat(&prey).unwrap());
    s.execute(Action::Step { ticks: 300 }).unwrap();
    let t = s.cache.traffic().unwrap();
    assert!(
        stands(t, t.seat(&foe).unwrap()) && far(t) < 5.,
        "{}",
        far(t)
    );

    // An order that is not the voice's is refused before its cost is looked
    // at, or what follows would say how many steps the valley's handler took.
    let [idle, busy] = ["", "for _ = 1, 4 do ask.way('plot1', 'plot2') end"].map(|spends| {
        s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
            "return {{ version = 2, every = 60, tick = function(event, ask) {spends} end,
                voices = {{ {{ kinds = {{ 'stranger' }}, tick = function(event, ask, order)
                    order.repair('watch2-b4', 'stakes')
                    if #order.group({{ 'stranger#99' }}, 'hold') > 0 then event.wrong() end
                end }} }} }}"
        )));
        s.execute(Action::Step { ticks: 60 }).unwrap();
        let slot = &s.cache.slot;
        let failed = slot.failed().map(|f| f.failure.reason.clone());
        (failed, slot.refused().map(|r| r.reason.clone()))
    });
    assert_eq!(idle, busy);
    assert!(idle.0.is_none() && idle.1.is_some(), "{idle:?}");

    // When the steps of a tick run out, the reason names whose handler it was
    // and who took the most before it.
    s.cache.apply_rule(crate::dispatch::Draft::fixture(
        "local function tick(event, ask)
            for _ = 1, 4 do ask.way('plot1', 'plot2') end
        end
        return { version = 2, every = 60, tick = tick,
            voices = { { kinds = { 'stranger' }, tick = tick } } }",
    ));
    s.execute(Action::Step { ticks: 120 }).unwrap();
    let why = &s.cache.slot.failed().expect("too few steps").failure.reason;
    assert!(why.contains("the valley's handlers"), "{why}");
    assert!(why.contains("the voice for stranger"), "{why}");
}

/// Somebody looks for a way to their target on the tick somebody else strikes
/// it down.
#[test]
fn a_last_blow_ends_the_search_that_is_due_on_its_tick() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let points = [[107, -80], [107, -74], [107, -58]];
    run(
        &mut s,
        json!({"op":"wall","id":"wall1","kit":"palisade","points":points,"openings":[[107,-70]]}),
    );
    run(
        &mut s,
        json!({"op":"gate_closure","id":"wall1-gate1","action":"close"}),
    );
    // No way leads off the tongue of land behind the gate.
    let cut_off = striker(&mut s, [98., -68.]);
    let kind = "villager".parse().unwrap();
    let at = [86., 20.];
    let Reply::PersonPut { resident, .. } = s.execute(Action::PutPerson { kind, at }).unwrap()
    else {
        panic!("another reply")
    };
    let target = crate::harm::Target::Person(resident.clone());
    let to = crate::traffic::walk::Place::Ground([90., 20.]);
    s.execute(Action::Send {
        resident: resident.clone(),
        to,
    })
    .unwrap();
    strike(&mut s, &cut_off, target.clone()).unwrap();
    let agent = |s: &mut Stream, who: &crate::PersonId| {
        let t = s.cache.traffic().unwrap();
        (t.tick, t.agents[t.seat(who).unwrap()].clone())
    };
    let looks = |s: &mut Stream| {
        let strike = serde_json::to_value(agent(s, &cut_off).1.strike).unwrap();
        strike["look"].as_u64().unwrap()
    };
    // Three blows take all of a body, 40 ticks apart, from the next tick on.
    step_by(&mut s, |t| stands(t, t.seat(&resident).unwrap()));
    while looks(&mut s) < agent(&mut s, &cut_off).0 + 90 {
        run(&mut s, json!({"op":"step","ticks":1}));
    }
    let due = looks(&mut s);
    let near = striker(&mut s, [92.5, 20.]);
    let wait = due - 81 - agent(&mut s, &near).0;
    run(&mut s, json!({"op":"step","ticks":wait}));
    strike(&mut s, &near, target).unwrap();
    run(&mut s, json!({"op":"step","ticks":80}));
    assert!(agent(&mut s, &resident).1.fallen.is_none());
    assert_eq!(looks(&mut s), due);
    run(&mut s, json!({"op":"step","ticks":1}));
    let (tick, body) = agent(&mut s, &resident);
    assert!(tick == due && body.fallen.is_some());
    assert!(!agent(&mut s, &cut_off).1.strikes());
    run(&mut s, json!({"op":"step","ticks":60}));
}

#[test]
fn one_blow_breaks_a_part_and_a_new_order_brings_none_sooner() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let two = [[112., 0.], [112., 4.]].map(|at| striker(&mut s, at));
    let panel = crate::harm::Target::Part {
        site: "watch2-b3".into(),
        part: "stakes".into(),
    };
    let stop = |s: &mut Stream, one: &crate::PersonId| {
        let (resident, target) = (one.clone(), None);
        s.execute(Action::Strike { resident, target }).unwrap();
    };
    let left = |s: &Stream| s.cache.harm().parts.values().next().map(|h| h.0.left);
    // Up to a tick on which this holds.
    let until = |s: &mut Stream, done: &dyn Fn(&Stream) -> bool| {
        for _ in 0..2000 {
            if done(s) {
                return;
            }
            run(s, json!({"op":"step","ticks":1}));
        }
        panic!("not within 2000 ticks");
    };
    for one in &two {
        strike(&mut s, one, panel.clone()).unwrap();
    }
    until(&mut s, &|s| {
        let blows = s.cache.harm().blows();
        two.iter().all(|one| blows.iter().any(|b| b.by == *one))
    });
    stop(&mut s, &two[1]);
    until(&mut s, &|s| left(s) == Some(40));
    stop(&mut s, &two[0]);
    run(&mut s, json!({"op":"step","ticks":40}));
    // Both strike on one tick, and there is one blow left in it.
    for one in &two {
        strike(&mut s, one, panel.clone()).unwrap();
    }
    run(&mut s, json!({"op":"step","ticks":1}));
    let tick = s.cache.traffic().unwrap().tick;
    let last = s.cache.harm().blows().iter().filter(|b| b.tick == tick);
    let last: Vec<_> = last.map(|b| b.outcome).collect();
    assert_eq!(
        (left(&s), &last[..]),
        (None, &[crate::harm::Outcome::Breaks][..])
    );
    run(
        &mut s,
        json!({"op":"repair","id":"watch2-b3","part":"stakes"}),
    );
    assert_eq!(left(&s), None);

    // Whoever stops and strikes again, in this delivery or the next, does it
    // no sooner than if they had gone on.
    strike(&mut s, &two[0], panel.clone()).unwrap();
    for ends in [false, true] {
        let was = left(&s);
        until(&mut s, &|s| left(s) != was);
        let was = left(&s);
        stop(&mut s, &two[0]);
        if ends {
            run(&mut s, json!({"op":"clear_motion"}));
        }
        strike(&mut s, &two[0], panel.clone()).unwrap();
        run(&mut s, json!({"op":"step","ticks":39}));
        assert_eq!(left(&s), was, "ends: {ends}");
        run(&mut s, json!({"op":"step","ticks":1}));
        assert_ne!(left(&s), was, "ends: {ends}");
    }
}

/// Eight people on their way over open ground, all to the point of it where
/// a ninth stands.
fn group_to(s: &mut Stream, to: [f64; 2]) -> Vec<crate::PersonId> {
    let from = (0..8).map(|n| [95. + 5. * f64::from(n % 4), -30. + 4. * f64::from(n / 4)]);
    let group = Vec::from_iter(from.chain([to]).map(|at| {
        let kind = "stranger".parse().unwrap();
        match s.execute(Action::PutPerson { kind, at }).unwrap() {
            Reply::PersonPut { resident, .. } => resident,
            _ => panic!("another reply"),
        }
    }));
    for resident in group[..8].iter().cloned() {
        let to = crate::traffic::walk::Place::Ground(to);
        s.execute(Action::Send { resident, to }).unwrap();
    }
    group
}

/// Where each of them is.
fn places(s: &mut Stream, group: &[crate::PersonId]) -> Vec<DVec3> {
    let t = s.cache.traffic().unwrap();
    let at = |id| t.agents[t.seat(id).unwrap()].at().unwrap();
    group.iter().map(at).collect()
}

/// Where each of them stops, once all of them have.
fn stops(s: &mut Stream, group: &[crate::PersonId]) -> Vec<DVec3> {
    step_until(s, |t| group.iter().all(|id| stands(t, t.seat(id).unwrap())));
    places(s, group)
}

#[test]
fn a_group_under_way_gets_there_when_the_delivery_changes_meanwhile() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let to = [112., -50.];
    let group = group_to(&mut s, to);
    run(&mut s, json!({"op":"step","ticks":600}));
    bread_without(&mut s, []);
    run(&mut s, json!({"op":"step","ticks":120}));
    let before = places(&mut s, &group);
    run(&mut s, json!({"op":"clear_motion"}));
    // They go on from where they are.
    let after = places(&mut s, &group);
    assert!(before.iter().zip(&after).all(|(a, b)| a.distance(*b) < 0.1));
    run(&mut s, json!({"op":"save_slot","slot":"out"}));
    let end = stops(&mut s, &group);
    for (n, a) in end.iter().enumerate() {
        assert!((a.x - to[0]).hypot(a.z - to[1]) < 13., "{a}");
        assert!(end[..n].iter().all(|b| a.distance(*b) > 2.), "{end:?}");
    }
    assert!(after.iter().zip(&end).any(|(a, b)| a.distance(*b) > 1.));
    run(&mut s, json!({"op":"load_slot","slot":"out"}));
    assert_eq!(places(&mut s, &group), after);
    assert_eq!(stops(&mut s, &group), end);
}

#[test]
fn an_edit_far_from_a_group_under_way_is_taken_and_changes_nothing_for_them() {
    let pkg = river_valley();
    let ends = [false, true].map(|edits| {
        let mut s = pkg.stream();
        let group = group_to(&mut s, [112., -50.]);
        for n in 0..16 {
            s.execute(Action::Step { ticks: 60 }).unwrap();
            if edits {
                let turn = ["close", "open"][n % 2];
                let gate = json!({"op":"gate_closure","id":"watch-gate1","action":turn});
                s.execute(action(gate)).unwrap();
            }
        }
        stops(&mut s, &group)
    });
    assert_eq!(ends[0], ends[1]);
}

/// These strangers, all sent to one place on the ground.
fn sent(s: &mut Stream, from: &[[f64; 2]], to: [f64; 2]) -> Vec<crate::PersonId> {
    let mut group = Vec::new();
    for &at in from {
        let kind = "stranger".parse().unwrap();
        match s.execute(Action::PutPerson { kind, at }).unwrap() {
            Reply::PersonPut { resident, .. } => group.push(resident),
            _ => panic!("another reply"),
        }
    }
    send_all(s, &group, to).unwrap();
    group
}

fn send_all(
    s: &mut Stream,
    group: &[crate::PersonId],
    to: [f64; 2],
) -> std::result::Result<(), String> {
    group.iter().try_for_each(|id| {
        let (resident, to) = (id.clone(), crate::traffic::walk::Place::Ground(to));
        s.execute(Action::Send { resident, to }).map(drop)
    })
}

#[test]
fn a_wall_goes_up_where_someone_set_out_who_now_waits_elsewhere() {
    use crate::traffic::walk::Phase;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let west = [
        [92., 14.],
        [92., 20.],
        [92., 26.],
        [97., 14.],
        [97., 20.],
        [97., 26.],
    ];
    let east = [[119., -24.], [116., -24.], [122., -26.], [119., -28.]];
    let mut group = sent(&mut s, &west, [119., -24.]);
    group.extend(sent(&mut s, &east, [94., 20.]));
    // Someone lets the others by, well away from where they set out.
    let start = DVec2::new(97., 26.);
    step_by(&mut s, |t| {
        let walk = (t.agents[t.seat(&group[5]).unwrap()].walk.as_ref()).unwrap();
        walk.phase == Phase::Waits && walk.position.unwrap().xz().distance(start) > 10.
    });
    let points = [[87, 26], [92, 26], [97, 26]];
    let wall = json!({"op":"wall","id":"wall1","kit":"palisade","points":points});
    s.execute(action(wall)).unwrap();
    let t = s.cache.traffic().unwrap();
    assert!((t.agents.iter()).all(|a| a.walk.as_ref().is_none_or(|w| !w.barred)));
}

/// Whoever is sent to where goods for work are to be set down stands beside
/// that place, so the crew gets there. So it stays until they are home again.
#[test]
fn nobody_stands_where_a_crew_has_to_set_down_its_goods() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let mut s = pkg.stream();
    for line in [
        json!({"op":"start_work"}),
        json!({"op":"break","id":"watch2-b2","part":"stakes"}),
        json!({"op":"order_work","work":{"kind":"repair","id":"watch2-b2","part":"stakes"},
            "takes":{"goods":[{"good":"planks","units":2}],"ticks":1}}),
        json!({"op":"restock","stock":{"site":"plot1","good":"planks","units":2}}),
    ] {
        s.execute(action(line)).unwrap();
    }
    let pile = s.cache.traffic().unwrap().builds()[0].drop.side;
    let one = sent(&mut s, &[[134.4, 6.]], pile.to_array());
    step_until(&mut s, |t| stands(t, t.seat(&one[0]).unwrap()));
    // All ways are looked for anew, past whoever stands there by now.
    assert!(!matches!(
        s.cache.traffic().unwrap().builds()[0].phase,
        Phase::Stands { .. }
    ));
    let other = json!({"op":"break","id":"watch2-b4","part":"stakes"});
    s.execute(action(other)).unwrap();
    step_until(&mut s, |t| {
        matches!(t.builds()[0].phase, Phase::Stands { .. })
    });
    // Those who brought the planks are still there.
    send_all(&mut s, &one, pile.to_array()).unwrap();
    s.execute(Action::Step { ticks: 2400 }).unwrap();
    let t = s.cache.traffic().unwrap();
    let seat = t.seat(&one[0]).unwrap();
    let at = t.agents[seat].at().unwrap().xz();
    assert!(stands(t, seat) && at.distance(pile) > 0.9);
}

/// What nobody can walk through: whole pieces of walls and the closed leaves
/// of gates.
fn solid(valley: &crate::World) -> Vec<crate::spatial::Rect> {
    (valley
        .sites
        .values()
        .filter(|p| p.defence() && p.broken.is_empty()))
    .flat_map(|p| match p.gate() {
        true => p.shut_ground().into_iter().map(Into::into).collect(),
        false => vec![p.padded(0.)],
    })
    .collect()
}

fn out_and_about(a: &crate::traffic::Agent) -> bool {
    use crate::traffic::walk::Phase::{Waits, Walks};
    (a.walk.as_ref()).is_some_and(|w| matches!(w.phase, Waits | Walks))
}

/// Where everyone out of doors is.
fn whereabouts(t: &crate::traffic::Traffic) -> Vec<Option<DVec3>> {
    t.agents.iter().map(|a| a.at()).collect()
}

fn record_whereabouts(t: &crate::traffic::Traffic, dst: &mut Vec<Option<DVec3>>) {
    dst.clear();
    dst.extend(t.agents.iter().map(|a| a.at()));
}

/// Who got further from where they were than these ticks allow. A step aside
/// onto open ground is up to twice as quick as a walk.
fn jumps(t: &crate::traffic::Traffic, last: &[Option<DVec3>], ticks: u32) -> Option<String> {
    let most = f64::from(ticks) * 2. * crate::traffic::SPEED / f64::from(crate::TICK_HZ);
    last.iter()
        .zip(&t.agents)
        .enumerate()
        .find_map(|(i, (a, agent))| {
            let far = a.as_ref()?.xz().distance(agent.at()?.xz());
            (far > most + 1e-6).then(|| format!("{} jumps {far} m", agent.who(i)))
        })
}

/// What is wrong with how people walk or stand just now, if anything.
fn amiss_with(
    t: &crate::traffic::Traffic,
    shut: &[crate::spatial::Rect],
    out: &mut Vec<(usize, DVec3)>,
) -> Option<String> {
    out.clear();
    out.extend((0..t.agents.len()).filter_map(|i| Some((i, t.agents[i].at()?))));
    for (n, &(i, p)) in out.iter().enumerate() {
        if shut.iter().any(|b| b.contains(p.xz())) {
            return Some(format!("{} goes through a wall at {p}", t.agents[i].who(i)));
        }
        let close = |q: DVec3| (p - q).abs().max_element() < crate::traffic::WIDTH;
        if let Some(&(j, _)) = out[..n].iter().find(|o| close(o.1)) {
            let [a, b] = [i, j].map(|i| t.agents[i].who(i));
            return Some(format!("{a} and {b} in one place at {p}"));
        }
    }
    None
}

fn amiss(t: &crate::traffic::Traffic, shut: &[crate::spatial::Rect]) -> Option<String> {
    amiss_with(t, shut, &mut Vec::new())
}

/// How many of this group are not at the place they were all sent to, and how
/// many others are still out or were stopped.
fn astray(t: &crate::traffic::Traffic, group: &[crate::PersonId], to: [f64; 2]) -> usize {
    let there = |id: &&crate::PersonId| {
        let who = t.seat(id).unwrap();
        let near = |p: DVec3| p.xz().distance(to.into()) < 13.;
        stands(t, who) && t.agents[who].at().is_some_and(near)
    };
    let stopped = |a: &crate::traffic::Agent| a.walk.as_ref().is_some_and(|w| w.barred);
    let out = (t.agents.iter()).filter(|a| out_and_about(a) || stopped(a));
    group.iter().filter(|id| !there(id)).count() + out.count()
}

/// A march that an edit cuts, and is undone, at one moment after another.
struct March {
    name: &'static str,
    first: Vec<Value>,
    s: Stream,
    group: Vec<crate::PersonId>,
    to: [f64; 2],
    edit: Value,
    /// What is solid before the edit and after it.
    solid: [Vec<crate::spatial::Rect>; 2],
}

impl March {
    /// In the valley after these edits.
    fn new(name: &'static str, pkg: &Package, first: &[Value], edit: Value) -> Self {
        let (mut s, mut valley) = (pkg.stream(), pkg.resident());
        for line in first {
            s.execute(action(line.clone())).unwrap();
            valley
                .execute(serde_json::from_value(line.clone()).unwrap())
                .unwrap();
        }
        let before = solid(&valley.world);
        valley
            .execute(serde_json::from_value(edit.clone()).unwrap())
            .unwrap();
        Self {
            name,
            first: first.to_vec(),
            s,
            group: Vec::new(),
            to: [0.; 2],
            edit,
            solid: [before, solid(&valley.world)],
        }
    }

    /// People of both kinds by turns, sent to one place.
    fn sent(mut self, from: &[[f64; 2]], count: usize, to: [f64; 2]) -> Self {
        self.to = to;
        for (n, &at) in from.iter().cycle().take(count).enumerate() {
            let kind = ["stranger", "villager"][n % 2].parse().unwrap();
            match self.s.execute(Action::PutPerson { kind, at }).unwrap() {
                Reply::PersonPut { resident, .. } => self.group.push(resident),
                _ => panic!("another reply"),
            }
        }
        send_all(&mut self.s, &self.group, to).unwrap();
        self
    }

    /// Cut at up to this many moments, for at least so many runs. Every run
    /// goes on to its end. What went wrong.
    fn sweep(mut self, every: u32, moments: usize, least: usize) -> Vec<String> {
        use rayon::prelude::*;
        let mut snapshots = Vec::new();
        for n in 0.. {
            let t = self.s.cache.traffic().unwrap();
            if !t.agents.iter().any(out_and_about) && !at_work(t) || n == moments {
                break;
            }
            snapshots.push((
                n,
                t.tick,
                self.s.cache.prepared.clone(),
                self.s.cache.people.clone(),
            ));
            // Closer together at first, when some are just out of a door.
            let ticks = if n < 8 { every / 4 } else { every };
            self.s.execute(Action::Step { ticks }).unwrap();
        }
        let undo = || Action::UndoLayout {};
        let March {
            name: march_name,
            first,
            s: initial_stream,
            group,
            to,
            edit,
            solid,
        } = self;
        type Snapshot = (
            usize,
            u64,
            Option<crate::regions::physical::Prepared>,
            crate::people::People,
        );
        struct Scratch {
            last_before_edit: Vec<Option<DVec3>>,
            last: Vec<Option<DVec3>>,
            amiss_buf: Vec<(usize, DVec3)>,
        }
        let run_one = |s: &mut Stream, scratch: &mut Scratch, (n, tick, base, people): Snapshot| {
            let mut runs = Vec::with_capacity(2);
            let mut bad = Vec::new();
            let mut refused = [0usize; 2];
            s.cache.people = people;
            s.cache.prepared = base.clone();
            record_whereabouts(s.cache.traffic().unwrap(), &mut scratch.last_before_edit);
            // A gate that cannot close is an answer, not an error.
            let taken =
                (s.execute(action(edit.clone()))).is_ok_and(|r| {
                    match serde_json::to_value(&r).unwrap().get("stranded") {
                        Some(who) => who == &json!([]),
                        None => true,
                    }
                });
            if !taken {
                refused[0] += 1;
                s.cache.prepared = base;
                return (runs, bad, refused);
            }
            let after_edit = s.cache.prepared.clone();

            // undone = false
            let again_keep = n % 3 == 0;
            let name_keep = format!("{march_name} at {tick}, undone false, again {again_keep}");
            if again_keep {
                for id in &group {
                    let _ = send_all(s, std::slice::from_ref(id), to);
                }
            }
            match jumps(s.cache.traffic().unwrap(), &scratch.last_before_edit, 0) {
                Some(what) => bad.push(format!("{name_keep}: {what}")),
                None => runs.push((name_keep, s.cache.traffic().unwrap().clone(), true)),
            }

            // undone = true (reuses the edit already in force on the layout)
            s.cache.prepared = after_edit;
            let again_undo = (n + 1) % 3 == 0;
            let name_undo = format!("{march_name} at {tick}, undone true, again {again_undo}");
            if again_undo {
                for id in &group {
                    let _ = send_all(s, std::slice::from_ref(id), to);
                }
            }
            let mut wrong = jumps(s.cache.traffic().unwrap(), &scratch.last_before_edit, 0);
            let ticks = 120 * (1 + n as u32 % 3);
            wrong = wrong.or_else(|| {
                (0..ticks / 5).find_map(|_| {
                    record_whereabouts(s.cache.traffic().unwrap(), &mut scratch.last);
                    s.execute(Action::Step { ticks: 5 }).unwrap();
                    let t = s.cache.traffic().unwrap();
                    jumps(t, &scratch.last, 5)
                        .or_else(|| amiss_with(t, &solid[1], &mut scratch.amiss_buf))
                })
            });
            record_whereabouts(s.cache.traffic().unwrap(), &mut scratch.last);
            let stays = s.execute(undo()).is_err();
            let t = s.cache.traffic().unwrap();
            wrong = wrong.or_else(|| jumps(t, &scratch.last, 0));
            refused[1] += usize::from(stays);
            if again_undo {
                for id in &group {
                    let _ = send_all(s, std::slice::from_ref(id), to);
                }
            }
            match wrong {
                Some(what) => bad.push(format!("{name_undo}: {what}")),
                None => runs.push((name_undo, s.cache.traffic().unwrap().clone(), stays)),
            }
            s.cache.prepared = base.clone();
            if stays {
                s.execute(undo()).unwrap();
                s.cache.prepared = base;
            }
            (runs, bad, refused)
        };

        let results: Vec<_> = if snapshots.len() <= 4 {
            let mut s = initial_stream;
            let mut scratch = Scratch {
                last_before_edit: Vec::new(),
                last: Vec::new(),
                amiss_buf: Vec::new(),
            };
            snapshots
                .into_iter()
                .map(|snap| run_one(&mut s, &mut scratch, snap))
                .collect()
        } else {
            drop(initial_stream);
            struct Worker {
                // Drop `s` before `_pkg` so SQLite closes before the temp file is removed.
                s: Stream,
                _pkg: Package,
                scratch: Scratch,
            }
            snapshots
                .into_par_iter()
                .map_init(
                    || {
                        let pkg = river_valley();
                        let mut s = pkg.stream();
                        for line in &first {
                            s.execute(action(line.clone())).unwrap();
                        }
                        Worker {
                            s,
                            _pkg: pkg,
                            scratch: Scratch {
                                last_before_edit: Vec::new(),
                                last: Vec::new(),
                                amiss_buf: Vec::new(),
                            },
                        }
                    },
                    |worker, snap| run_one(&mut worker.s, &mut worker.scratch, snap),
                )
                .collect()
        };
        let mut runs = Vec::new();
        let mut bad = Vec::new();
        let mut refused = [0usize; 2];
        for (r, b, ref_c) in results {
            runs.extend(r);
            bad.extend(b);
            refused[0] += ref_c[0];
            refused[1] += ref_c[1];
        }
        let count = runs.len() + bad.len();
        let on: Vec<_> = (runs.into_par_iter())
            .filter_map(|(name, mut t, stays)| {
                let end = t.tick + 30_000;
                let mut last = Vec::new();
                let mut out = Vec::new();
                while astray(&t, &group, to) > 0 && t.tick < end {
                    for _ in 0..5 {
                        record_whereabouts(&t, &mut last);
                        t.advance(1).unwrap();
                        if let Some(what) = jumps(&t, &last, 1) {
                            return Some(format!("{name}: {what} at {}", t.tick));
                        }
                    }
                    if let Some(what) = amiss_with(&t, &solid[usize::from(stays)], &mut out) {
                        return Some(format!("{name}: {what} at {}", t.tick));
                    }
                }
                // There is always a way round.
                let lost = astray(&t, &group, to);
                (lost > 0).then(|| format!("{name}: {lost} never get there"))
            })
            .collect();
        bad.extend(on);
        println!(
            "{march_name}: {count} runs, {} edits and {} undos refused",
            refused[0], refused[1]
        );
        assert!(count >= least, "{march_name}: {count} runs");
        bad
    }
}

/// The watch gate shuts ahead of a march that has a road round it.
fn through_the_gate(name: &'static str, pkg: &Package) -> March {
    let close = json!({"op":"gate_closure","id":"watch-gate1","action":"close"});
    let points = [[136, 15], [136, 19], [125, 19], [125, -27], [136, -27]];
    let round = json!({"op":"road","id":"road1","points":points});
    March::new(name, pkg, &[round], close)
}

const AT_THE_GATE: [[f64; 2]; 2] = [[136., 2.], [134.4, 6.]];
const PAST_THE_GATE: [f64; 2] = [136., -34.];

#[test]
fn whenever_the_gate_shuts_on_a_march_everyone_gets_there_the_way_round() {
    let pkg = river_valley();
    let march = through_the_gate("gate", &pkg).sent(&AT_THE_GATE, 6, PAST_THE_GATE);
    let bad = march.sweep(480, 4, 6);
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
#[ignore = "an edit every 2 s of four marches; two minutes in a release build"]
fn everyone_on_the_march_gets_there_whenever_an_edit_cuts_their_way() {
    use rayon::prelude::*;
    const EVERY: u32 = 120;
    // Prime the shared river template once before fanning out across threads.
    let _ = river_valley();
    let jobs: Vec<Box<dyn FnOnce() -> Vec<String> + Send>> = vec![
        Box::new(|| {
            let pkg = river_valley();
            let west = [
                [100., 18.],
                [104., 22.],
                [98., 24.],
                [92., 20.],
                [96., 30.],
                [104., 30.],
            ];
            let stakes = json!({"op":"break","id":"watch2-b3","part":"stakes"});
            March::new("break", &pkg, &[], stakes)
                .sent(&west, 12, [121., 0.])
                .sweep(EVERY, 100, 80)
        }),
        Box::new(|| {
            let pkg = river_valley();
            let points = [[126, -48], [118, -48], [110, -48]];
            let wall = json!({"op":"wall","id":"wall1","kit":"palisade","points":points});
            let south = [[119., -28.], [122., -26.], [116., -30.]];
            March::new("wall", &pkg, &[], wall)
                .sent(&south, 12, [119., -60.])
                .sweep(EVERY, 100, 10)
        }),
        Box::new(|| {
            let pkg = river_valley();
            through_the_gate("gate", &pkg)
                .sent(&AT_THE_GATE, 6, PAST_THE_GATE)
                .sweep(EVERY, 100, 20)
        }),
        Box::new(|| {
            let pkg = river_valley();
            // A delivery, and those who walk to their work by themselves.
            let mut crew = through_the_gate("delivery", &pkg);
            crew.s.execute(bread(1)).unwrap();
            // One of the carriers has the day off and comes out of the door.
            let (resident, on) = (who(&mut crew.s, 1), false);
            crew.group.push(resident.clone());
            crew.s.execute(Action::Duty { resident, on }).unwrap();
            crew.sent(&AT_THE_GATE, 2, PAST_THE_GATE)
                .sweep(EVERY, 100, 80)
        }),
    ];
    let bad: Vec<String> = jobs.into_par_iter().flat_map(|job| job()).collect();
    assert!(bad.is_empty(), "{} {bad:#?}", bad.len());
}

#[test]
fn whoever_stands_in_a_crowd_can_leave_it_and_a_blocked_way_names_who_blocks_it() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    // In the open, and with the palisade at their back.
    for (at, count) in [([110., 30.], 16), ([117., -3.], 9)] {
        let mut crowd = Vec::new();
        for _ in 0..count {
            let kind = "stranger".parse().unwrap();
            match s.execute(Action::PutPerson { kind, at }).unwrap() {
                Reply::PersonPut { resident, .. } => crowd.push(resident),
                _ => panic!("another reply"),
            }
        }
        for resident in crowd {
            let to = crate::traffic::walk::Place::Ground([112., 14.]);
            let who = resident.to_string();
            match s.execute(Action::PreviewSend { resident, to }).unwrap() {
                Reply::SendPreview(way) => assert_eq!(way.refusal, None, "{who}"),
                _ => panic!("another reply"),
            }
        }
    }
}

#[test]
fn a_batch_waits_for_its_worker_and_the_same_person_goes_on_with_it() {
    use crate::{people::At, traffic::Batch};
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let mill = |s: &mut Stream| {
        let job = &s
            .cache
            .traffic()
            .unwrap()
            .supply
            .as_ref()
            .unwrap()
            .production[0];
        (job.finished, job.batch)
    };
    s.execute(bread(1)).unwrap();
    // Three crews of two carry; the next seat is of the first process.
    let seat = 6;
    let id = who(&mut s, seat);
    let person = s.cache.person(&id).unwrap();
    assert_eq!(person.work.as_deref(), Some("plot2"));
    assert_ne!(person.home, person.work);
    let duty = |on| json!({"op":"duty","resident":id,"on":on});
    // The baker of the same house waits for them to clear its door. Called
    // off and back in there, they still have the way to work before them.
    let baker = who(&mut s, seat + 1);
    let indoors = s.cache.person(&baker).unwrap();
    assert_eq!(indoors.at, At::Site(indoors.home.clone().unwrap()));
    for on in [false, true] {
        run(&mut s, json!({"op":"duty","resident":baker,"on":on}));
        assert_eq!(s.cache.person(&baker).unwrap().at, indoors.at);
    }
    // Taken off half way they stay out there, in sight.
    step_until(&mut s, |t| t.agents[seat].at().is_some());
    run(&mut s, json!({"op":"step","ticks":120}));
    run(&mut s, duty(false));
    step_until(&mut s, |t| stands(t, seat));
    let at = s.cache.person(&id).unwrap().at;
    assert!(matches!(at, At::Ground(_)), "{at:?}");
    run(&mut s, duty(true));
    step_until(&mut s, |t| {
        t.supply.as_ref().unwrap().production[0].batch.is_some()
    });
    assert!(s.cache.traffic().unwrap().agents[seat].walk.is_none());
    run(&mut s, duty(false));
    run(&mut s, json!({"op":"step","ticks":1}));
    let stopped = mill(&mut s);
    let (0, Some(Batch::Waits { ticks_left })) = stopped else {
        panic!("{stopped:?}")
    };
    // Bread that lacks meanwhile is traced over the flour to the empty mill.
    let bakery = (s
        .cache
        .traffic()
        .unwrap()
        .supply
        .as_ref()
        .unwrap()
        .production[1])
        .process
        .site
        .clone();
    let mut eats =
        json!({"op":"set_need","site":bakery,"good":"bread","schedule":{"units":1,"ticks":600}});
    run(&mut s, eats.clone());
    run(&mut s, json!({"op":"step","ticks":2000}));
    assert_eq!(mill(&mut s), stopped);
    let trace = s.execute(action(json!({"op":"custody_trace"}))).unwrap();
    let trace = serde_json::to_value(trace).unwrap();
    let miss = trace["unmet"].as_array().unwrap().last().unwrap();
    assert_eq!(
        (&miss["cause"], &miss["cause_site"], &miss["cause_good"]),
        (&json!("no_worker"), &json!("plot2"), &json!("flour"))
    );
    eats["schedule"] = Value::Null;
    run(&mut s, eats);
    // They are as far away as the Store when a save and a load come between.
    run(
        &mut s,
        json!({"op":"send","resident":id,"to":{"site":"plot1"}}),
    );
    step_until(&mut s, |t| stands(t, seat));
    run(&mut s, json!({"op":"save_slot","slot":"idle"}));
    let saved = told(&mut s);
    run(&mut s, duty(true));
    run(&mut s, json!({"op":"load_slot","slot":"idle"}));
    assert_eq!((told(&mut s), mill(&mut s)), (saved, stopped));
    // On the way back they are not there yet.
    run(&mut s, duty(true));
    run(&mut s, json!({"op":"step","ticks":60}));
    assert_eq!(mill(&mut s), stopped);
    step_until(&mut s, |t| t.agents[seat].walk.is_none());
    assert_eq!(who(&mut s, seat), id);
    let now = s.cache.traffic().unwrap().tick;
    let (0, Some(Batch::Runs { due })) = mill(&mut s) else {
        panic!("{:?}", mill(&mut s))
    };
    // The walk ended within the last sixty ticks.
    assert!((ticks_left.saturating_sub(60)..=ticks_left).contains(&(due - now)));
    run(&mut s, json!({"op":"step","ticks":due - now + 1}));
    assert_eq!(mill(&mut s).0, 1);
    // The next delivery finds them at the same job.
    assert_eq!(s.cache.person(&id).unwrap().makes.as_deref(), Some("flour"));
    s.execute(bread(1)).unwrap();
    assert_eq!(who(&mut s, seat), id);
    // Between deliveries the mill becomes a house: nobody works there until
    // that is undone, and then the same person does.
    run(&mut s, json!({"op":"clear_motion"}));
    let employed = s.cache.people.clone();
    let hands = |s: &Stream| {
        let list = s.cache.listing().unwrap();
        (list.iter().filter(|p| p.work.as_deref() == Some("plot2"))).count()
    };
    assert!(hands(&s) > 0);
    run(
        &mut s,
        json!({"op":"refit_site","id":"plot2","role":"house"}),
    );
    assert_eq!(hands(&s), 0);
    run(&mut s, json!({"op":"undo_layout"}));
    assert_eq!(s.cache.people, employed);
    // The last batch makes all that is asked for. Left standing, it still
    // waits for its worker, by the custody list as by the card.
    run(
        &mut s,
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":1}],
            "stock":[{"site":"plot1","good":"grain","units":1}],
            "requests":[{"from":"plot1","to":"plot2","good":"grain","units":1}],
            "production":[{"site":"plot2","inputs":[{"good":"grain","units":1}],
                "output":{"good":"flour","units":2},"batches":1,"ticks":900,"workers":1}],
            "needs":[{"site":"plot2","good":"flour","schedule":{"units":1,"ticks":600}}]}}),
    );
    let job = |t: &crate::traffic::Traffic| t.supply.as_ref().unwrap().production[0].clone();
    step_until(&mut s, |t| job(t).batch.is_some());
    let id = who(&mut s, 1);
    run(&mut s, json!({"op":"duty","resident":id,"on":false}));
    run(&mut s, json!({"op":"step","ticks":1200}));
    let t = s.cache.traffic().unwrap();
    assert_eq!((job(t).asked, t.waits_for(&job(t))), (0, vec![1]));
    let trace = s.execute(action(json!({"op":"custody_trace"}))).unwrap();
    let trace = serde_json::to_value(trace).unwrap();
    let miss = trace["unmet"].as_array().unwrap().last().unwrap();
    assert_eq!(miss["cause"], "no_worker", "{miss}");
}

#[test]
fn work_that_somebody_leaves_goes_to_another_and_everyone_has_theirs_the_next_day() {
    use crate::people::At;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let made = |t: &crate::traffic::Traffic, job: usize| {
        t.supply.as_ref().unwrap().production[job].finished
    };
    s.execute(bread(1)).unwrap();
    // Three crews of two carry. Then come the miller and the baker.
    let [miller, baker] = [6, 7].map(|seat| who(&mut s, seat));
    let job = |s: &Stream, id: &crate::PersonId| {
        let p = s.cache.person(id).unwrap();
        (p.work, p.makes)
    };
    let [mill, bakery] = [&miller, &baker].map(|id| job(&s, id));
    let give = |who: &crate::PersonId, (site, makes): &(Option<String>, Option<String>)| json!({"op":"employ","resident":who,"site":site,"makes":makes});
    let idle = (s.cache.listing().unwrap().into_iter())
        .find(|p| p.work.is_none() && p.home.is_some())
        .unwrap()
        .id;
    // The baker is struck down off the job. Somebody without any has that work
    // now, and comes from their house.
    let one = striker(&mut s, [106., 20.]);
    run(&mut s, json!({"op":"duty","resident":baker,"on":false}));
    run(
        &mut s,
        json!({"op":"send","resident":baker,"to":{"ground":[100,20]}}),
    );
    step_until(&mut s, |t| {
        (t.agents[7].walk.as_ref()).is_some_and(|w| w.phase == crate::traffic::walk::Phase::Stands)
    });
    strike(&mut s, &one, crate::harm::Target::Person(baker.clone())).unwrap();
    step_until(&mut s, |t| t.agents[7].fallen.is_some());
    // Neither a stranger nor a place that is taken: nothing changes.
    let before = told(&mut s);
    for no in [give(&one, &bakery), give(&idle, &mill), give(&baker, &mill)] {
        assert!(s.execute(action(no.clone())).is_err(), "{no}");
        assert_eq!(told(&mut s), before);
    }
    run(&mut s, give(&idle, &bakery));
    let home = s.cache.person(&idle).unwrap();
    assert_eq!(home.at, At::Site(home.home.clone().unwrap()));
    assert_eq!(job(&s, &idle), bakery);
    // Whoever fell lies there still, and had that work.
    assert!(s.cache.person(&baker).unwrap().condition.unwrap().spent());

    // A carrier with a load takes over from the miller once they are home.
    run(&mut s, json!({"op":"duty","resident":miller,"on":false}));
    step_until(&mut s, |t| {
        (0..6).any(|seat| t.resident(seat).unwrap().carrying)
    });
    let t = s.cache.traffic().unwrap();
    let seat = (0..6).find(|&seat| t.resident(seat).unwrap().carrying);
    let carrier = who(&mut s, seat.unwrap());
    let crew = job(&s, &carrier);
    assert!(s.execute(action(give(&carrier, &mill))).is_err());
    let mut order = give(&carrier, &mill);
    order["instead_of"] = json!(miller);
    run(&mut s, order);
    let duty = json!({"op":"duty","resident":carrier,"on":true});
    assert!(s.execute(action(duty)).is_err());
    run(&mut s, json!({"op":"save_slot","slot":"between"}));
    let saved = told(&mut s);
    run(&mut s, json!({"op":"step","ticks":600}));
    run(&mut s, json!({"op":"load_slot","slot":"between"}));
    assert_eq!(told(&mut s), saved);
    step_until(&mut s, |t| t.seat(&carrier) == Some(6));
    // The one who lost it has no work, and takes the seat that is free now.
    assert_eq!(job(&s, &miller), (None, None));
    run(&mut s, give(&miller, &crew));
    // Both work again, until the fuel here is used up.
    step_until(&mut s, |t| made(t, 0) > 0 && made(t, 1) > 0);
    step_until(&mut s, |t| t.status == TrafficStatus::Shortage);
    // What the seat did before is still on record as the other's.
    let trace = s
        .execute(action(json!({"op":"custody_trace","limit":256})))
        .unwrap();
    let trace = serde_json::to_value(trace).unwrap();
    let rows = trace["events"].as_array().unwrap();
    let of = |who: &crate::PersonId| rows.iter().any(|r| r["person"] == json!(who));
    assert!(of(&carrier) && of(&miller), "{trace}");

    // The next delivery finds everyone at what they were given.
    s.execute(bread(1)).unwrap();
    for (id, had) in [(&idle, &bakery), (&carrier, &mill), (&miller, &crew)] {
        assert_eq!(&job(&s, id), had, "{id}");
        let t = s.cache.traffic().unwrap();
        assert!(t.agents[t.seat(id).unwrap()].lane.is_some());
    }
}

fn group_order(people: &[crate::PersonId], order: Value) -> Action {
    action(json!({"op":"group","people":people,"order":order}))
}

#[test]
fn one_order_calls_people_from_work_or_nobody_and_they_go_back_to_it() {
    use crate::traffic::group::Waits;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    s.execute(bread(1)).unwrap();
    let carries = |t: &crate::traffic::Traffic| (0..4).any(|i| t.resident(i).unwrap().carrying);
    step_until(&mut s, carries);
    let seats = s.cache.traffic().unwrap().agents.len();
    let makers = Vec::from_iter((0..seats).filter(|&i| {
        let t = s.cache.traffic().unwrap();
        t.works_on(i).is_some()
    }));
    let six = Vec::from_iter((0..4).chain(makers.clone()).map(|seat| who(&mut s, seat)));
    assert_eq!(six.len(), 6);
    let jobs = |s: &Stream| Vec::from_iter(six.iter().map(|id| s.cache.person(id).unwrap().work));
    // One who cannot go keeps all of them at work, and is named.
    let homes = Vec::from_iter(six.iter().map(|id| s.cache.person(id).unwrap().home));
    let mut others = s.cache.listing().unwrap().into_iter();
    let idle = others.find(|p| p.work.is_none() && !homes.contains(&p.home));
    let idle = idle.unwrap();
    let cut = json!({"op":"connect_site","id":idle.home,"connected":false});
    run(&mut s, cut);
    let idle = idle.id;
    let (before, worked) = (told(&mut s), jobs(&s));
    let gate = json!({"go":{"ground":[136,2]}});
    let seven = [six.clone(), vec![idle.clone()]].concat();
    assert!(s.execute(group_order(&seven, gate.clone())).is_err());
    let look = json!({"op":"preview_group","people":seven,"order":gate});
    match s.execute(action(look)).unwrap() {
        Reply::GroupPreview(p) => {
            assert!(p.ways.is_empty() && p.refused.len() == 1);
            assert_eq!(p.refused[0].resident, idle);
        }
        _ => panic!("another reply"),
    }
    let river = json!({"go":{"ground":[102,-78]}});
    assert!(s.execute(group_order(&six, river)).is_err());
    assert_eq!(told(&mut s), before);
    assert!(s.cache.groups().is_empty());

    s.execute(group_order(&six, gate)).unwrap();
    step_until(&mut s, |t| t.groups()[0].people.iter().all(|p| p.holds));
    let groups = s.cache.groups();
    assert_eq!((groups.len(), groups[0].people.len()), (1, 6));
    for p in &groups[0].people {
        let at = six.iter().position(|id| *id == p.resident).unwrap();
        assert_eq!(p.site, worked[at]);
    }
    let waits =
        |what: fn(&Waits) -> bool| (groups[0].people.iter()).any(|p| p.waits.iter().any(what));
    assert!(waits(|w| matches!(w, Waits::Process { .. })));
    assert!(waits(|w| matches!(w, Waits::Order { .. })));
    run(&mut s, json!({"op":"save_slot","slot":"held"}));
    run(&mut s, json!({"op":"load_slot","slot":"held"}));
    assert_eq!(s.cache.groups(), groups);

    s.execute(group_order(&six, json!("stand_down"))).unwrap();
    assert!(s.cache.groups().is_empty());
    assert_eq!(jobs(&s), worked);
    let made = |t: &crate::traffic::Traffic, seat| t.works_on(seat).unwrap().finished;
    step_until(&mut s, |t| makers.iter().all(|&seat| made(t, seat) > 0));

    // Who loses their group with the delivery is on record, and why.
    s.execute(group_order(&six, json!("hold"))).unwrap();
    run(&mut s, json!({"op":"clear_motion"}));
    let groups = s.cache.groups();
    assert!(groups[0].people.is_empty() && groups[0].parted.len() == 6);
    run(&mut s, json!({"op":"save_slot","slot":"parted"}));
    run(&mut s, json!({"op":"load_slot","slot":"parted"}));
    assert_eq!(s.cache.groups(), groups);
}

#[test]
fn a_group_order_loses_no_look_and_its_people_tell_their_news_on_arrival() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    run(
        &mut s,
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":2}],
            "stock":[{"site":"plot1","good":"grain","units":2}],
            "requests":[{"from":"plot1","to":"plot2","good":"grain","units":2}]}}),
    );
    run(
        &mut s,
        json!({"op":"put_person","kind":"stranger","at":[112,0]}),
    );
    let two = [0, 1].map(|seat| who(&mut s, seat));
    let out = json!({"go":{"ground":[108,-34]}});
    s.execute(group_order(&two, out)).unwrap();
    // Off the beat of the looks, so that one is always under way.
    run(&mut s, json!({"op":"step","ticks":2130}));
    let known = |s: &Stream, of| s.cache.told(of, None).unwrap().sightings.len();
    assert!(two.iter().any(|id| known(&s, Some(id)) == 1) && known(&s, None) == 0);
    // Asked, refused and given: the look and the news are as they were.
    let river = json!({"go":{"ground":[102,-78]}});
    run(
        &mut s,
        json!({"op":"preview_group","people":two,"order":river}),
    );
    assert!(s.execute(group_order(&two, river)).is_err());
    let before = kept_sightings(&mut s);
    assert!(before["look"].is_object(), "{before}");
    s.execute(group_order(&two, json!("hold"))).unwrap();
    s.execute(group_order(&two, json!("stand_down"))).unwrap();
    assert_eq!(kept_sightings(&mut s), before);
    for _ in 0..100 {
        run(&mut s, json!({"op":"step","ticks":60}));
        if known(&s, None) == 1 {
            return;
        }
    }
    panic!("nobody came home with news");
}

#[test]
fn a_group_whose_way_is_walled_off_says_so_indoors_too_and_goes_on_once_it_opens() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    s.execute(bread(1)).unwrap();
    // Two carriers are on their way back to the Store by now.
    run(&mut s, json!({"op":"step","ticks":2400}));
    let t = s.cache.traffic().unwrap();
    let makers = Vec::from_iter((0..t.agents.len()).filter(|&i| t.works_on(i).is_some()));
    let six = Vec::from_iter((0..4).chain(makers).map(|seat| who(&mut s, seat)));
    let there = json!({"go":{"ground":[98,-68]}});
    s.execute(group_order(&six, there.clone())).unwrap();
    let wall = json!({"op":"wall","id":"w1","kit":"palisade",
        "points":[[107,-80],[107,-74],[107,-58]]});
    run(&mut s, wall);
    let all = |t: &crate::traffic::Traffic, is: fn(&crate::traffic::group::Mustered) -> bool| {
        t.groups()[0].people.iter().all(is)
    };
    // Those two have not set out, and never do. All six are told of the same,
    // at once and when the two are indoors.
    let indoors = |t: &crate::traffic::Traffic| {
        let idle = |p: &&crate::traffic::group::Mustered| p.doing == crate::traffic::Doing::Idle;
        t.groups()[0].people.iter().filter(idle).count()
    };
    let t = s.cache.traffic().unwrap();
    assert!(all(t, |p| p.stopped && !p.holds) && indoors(t) == 0);
    step_until(&mut s, |t| indoors(t) == 2);
    assert!(all(s.cache.traffic().unwrap(), |p| p.stopped && !p.holds));
    // One search tells of them all, and of the next who ask.
    let dear = |s: &mut Stream| {
        let floods = |s: &Stream| s.cache.worker.run(|sim, _, _| sim.floods);
        let before = floods(s);
        assert!(s.execute(group_order(&six, there.clone())).is_err());
        floods(s) - before
    };
    assert!(dear(&mut s) <= 2);
    assert_eq!(dear(&mut s), 0);
    run(&mut s, json!({"op":"undo_layout"}));
    step_until(&mut s, |t| all(t, |p| p.holds && !p.stopped));
}

/// Whoever falls stays on the list of their group, follows no order, and is
/// left out for the others to follow one.
#[test]
fn a_group_goes_on_without_who_fell_and_its_orders_end_a_strike() {
    use crate::harm::Target;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    s.execute(bread(1)).unwrap();
    let carrier = who(&mut s, 0);
    let [mate, foe] = [[100., 24.], [106., 20.]].map(|at| striker(&mut s, at));
    let both = [carrier.clone(), mate.clone()];
    let meadow = json!({"go":{"ground":[100,20]}});
    s.execute(group_order(&both, meadow)).unwrap();
    step_until(&mut s, |t| t.groups()[0].people.iter().all(|p| p.holds));
    strike(&mut s, &foe, Target::Person(carrier.clone())).unwrap();
    step_until(&mut s, |t| {
        t.agents[t.seat(&carrier).unwrap()].fallen.is_some()
    });
    let listed = |s: &Stream| {
        let people = s.cache.groups().swap_remove(0).people;
        Vec::from_iter(
            people
                .into_iter()
                .map(|p| (p.resident, p.fallen, p.holds, p.site.is_some())),
        )
    };
    let now = listed(&s);
    assert!(
        now.contains(&(carrier.clone(), true, false, true)),
        "{now:?}"
    );
    assert!(now.contains(&(mate.clone(), false, true, false)), "{now:?}");
    let why = s.execute(group_order(&both, json!("hold"))).map(drop);
    assert!(why.unwrap_err().contains(&carrier.to_string()));

    // They lie there after the delivery, still of the group.
    run(&mut s, json!({"op":"clear_motion"}));
    let groups = s.cache.groups();
    assert!(groups[0].people.len() == 2 && groups[0].parted.is_empty());
    assert!(listed(&s).iter().any(|p| p.0 == carrier && p.1));
    run(&mut s, json!({"op":"save_slot","slot":"fell"}));
    run(&mut s, json!({"op":"load_slot","slot":"fell"}));
    assert_eq!(s.cache.groups(), groups);

    strike(&mut s, &foe, Target::Person(mate.clone())).unwrap();
    s.execute(group_order(&[mate, foe], json!("hold"))).unwrap();
    let t = s.cache.traffic().unwrap();
    assert!(!t.agents.iter().any(|a| a.strikes()));
}

#[test]
fn a_group_without_work_holds_through_a_delivery_and_goes_back_where_it_stood() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let group = Vec::from_iter((0..12).map(|n| {
        let at = [100. + 4. * f64::from(n % 4), 20. + 4. * f64::from(n / 4)];
        let kind = "stranger".parse().unwrap();
        match s.execute(Action::PutPerson { kind, at }).unwrap() {
            Reply::PersonPut { resident, .. } => resident,
            _ => panic!("another reply"),
        }
    }));
    let left = places(&mut s, &group);
    let to = [112., 0.];
    s.execute(group_order(&group, json!({"go":{"ground":to}})))
        .unwrap();
    s.execute(Action::Step { ticks: 300 }).unwrap();
    s.execute(bread(1)).unwrap();
    // Somebody of the crews comes along and is gone with the delivery.
    let carrier = who(&mut s, 0);
    let all = [group.clone(), vec![carrier.clone()]].concat();
    s.execute(group_order(&all, json!("hold"))).unwrap();
    let held = stops(&mut s, &group);
    assert!(held.iter().all(|p| p.xz().distance(to.into()) < 13.));
    s.execute(action(json!({"op":"clear_motion"}))).unwrap();
    let now = s.cache.groups();
    assert_eq!((now.len(), now[0].people.len()), (1, 12));
    assert_eq!(now[0].parted[0].resident, carrier);
    assert_eq!(places(&mut s, &group), held);
    // Sent alone, one of them is on their own.
    let (resident, there) = (group[0].clone(), [100., 10.]);
    let place = crate::traffic::walk::Place::Ground(there);
    s.execute(Action::Send {
        resident,
        to: place,
    })
    .unwrap();
    assert_eq!(s.cache.groups()[0].people.len(), 11);
    s.execute(group_order(&group[1..], json!("stand_down")))
        .unwrap();
    assert!(s.cache.groups().is_empty());
    let back = stops(&mut s, &group[1..]);
    assert!(
        back.iter()
            .zip(&left[1..])
            .all(|(a, b)| a.distance(*b) < 3.)
    );
}

#[test]
fn a_repair_stands_by_the_clock_and_a_load_and_an_undo_agree_on_it() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, cmd: Value| s.execute(action(cmd)).map(drop);
    let digest = |s: &mut Stream| whole(s)[..3].to_vec();
    let phase = |t: &crate::traffic::Traffic| t.builds()[0].phase.clone();
    let broken = |s: &Stream| {
        let nav = s.navigation().unwrap();
        (nav.passages.get("watch2-b3")).is_some_and(|site| !site.broken.is_empty())
    };
    run(&mut s, json!({"op":"start_work"})).unwrap();
    run(
        &mut s,
        json!({"op":"break","id":"watch2-b3","part":"stakes"}),
    )
    .unwrap();
    let order =
        json!({"op":"order_work","work":{"kind":"repair","id":"watch2-b3","part":"stakes"}});
    run(&mut s, order.clone()).unwrap();
    assert!(run(&mut s, order).is_err(), "ordered twice");
    for takes_it in [
        json!({"op":"undo_layout"}),
        json!({"op":"remove_barrier","id":"watch2-b3"}),
        json!({"op":"repair","id":"watch2-b3","part":"stakes"}),
    ] {
        assert!(run(&mut s, takes_it).is_err());
    }

    // Off the work half way, it waits. Saved there, it goes on the same.
    step_until(&mut s, |t| matches!(phase(t), Phase::Runs { .. }));
    assert!(broken(&s));
    let worker = s.cache.traffic().unwrap().builds()[0].worker.clone();
    let duty = |on| json!({"op":"duty","resident":worker,"on":on});
    run(&mut s, duty(false)).unwrap();
    run(&mut s, json!({"op":"step","ticks":900})).unwrap();
    assert!(matches!(
        phase(s.cache.traffic().unwrap()),
        Phase::Waits { .. }
    ));
    let half = digest(&mut s);
    run(&mut s, json!({"op":"save_slot","slot":"half"})).unwrap();
    let rest = |s: &mut Stream| {
        run(s, duty(true)).unwrap();
        step_until(s, |t| matches!(phase(t), Phase::Stands { .. }));
        assert!(!broken(s));
        run(s, json!({"op":"step","ticks":600})).unwrap();
        digest(s)
    };
    let end = rest(&mut s);
    run(&mut s, json!({"op":"load_slot","slot":"half"})).unwrap();
    assert_eq!(digest(&mut s), half);
    assert_eq!(rest(&mut s), end);

    // A part that stood by the clock stands again after a load, and its undo
    // takes it down.
    run(&mut s, json!({"op":"save_slot","slot":"end"})).unwrap();
    run(&mut s, json!({"op":"undo_layout"})).unwrap();
    assert!(broken(&s));
    let undone = digest(&mut s);
    run(&mut s, json!({"op":"load_slot","slot":"end"})).unwrap();
    assert_eq!(digest(&mut s), end);
    run(&mut s, json!({"op":"undo_layout"})).unwrap();
    assert_eq!(digest(&mut s), undone);
}

#[test]
fn the_last_of_a_good_goes_to_the_older_of_two_repairs() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let mut run = |cmd| s.execute(action(cmd)).map(drop).unwrap();
    run(json!({"op":"start_work"}));
    // Each takes three, and the store gets four.
    for id in ["watch2-b3", "watch2-b4"] {
        run(json!({"op":"break","id":id,"part":"stakes"}));
        run(
            json!({"op":"order_work","work":{"kind":"repair","id":id,"part":"stakes"},
            "takes":{"goods":[{"good":"planks","units":3}],"ticks":60}}),
        );
    }
    run(json!({"op":"restock","stock":{"site":"plot1","good":"planks","units":4}}));
    step_until(&mut s, |t| {
        matches!(t.builds()[0].phase, Phase::Stands { .. })
    });
    let t = s.cache.traffic().unwrap();
    assert_eq!(t.builds()[1].phase, Phase::Gathers);
}

/// Work out in the meadow gets its goods over the grass, half of them after
/// a load. Behind a shut gate nothing comes, which the order says at once; and
/// goods whose place something fell on go to another.
#[test]
fn goods_are_brought_to_the_work_wherever_it_stands() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop);
    let takes = |units: u32| json!({"goods":[{"good":"timber","units":units}],"ticks":60});
    let off_road = |s: &Stream, p: DVec2| {
        let nav = s.navigation().unwrap();
        let roads = nav
            .roads()
            .map(|(_, road)| crate::routes::closest(p, road).distance(p));
        roads.fold(f64::INFINITY, f64::min)
    };
    run(&mut s, json!({"op":"start_work"})).unwrap();
    let palisade = json!({"kind":"wall","id":"far","kit":"palisade",
        "points":[[100,8],[100,14],[100,26]]});
    run(
        &mut s,
        json!({"op":"order_work","work":palisade,"takes":takes(3)}),
    )
    .unwrap();
    let pile = s.cache.traffic().unwrap().builds()[0].drop.side;
    let beside = pile.distance(pile.clamp(DVec2::new(100., 8.), DVec2::new(100., 26.)));
    assert!(beside < 6. && off_road(&s, pile) > 10., "{pile}");

    // Aimed at, it leaves off for whatever else waits for the land.
    let aim = |s: &mut Stream, waits: bool| {
        let held = s.cache.worker.hold();
        let edit = json!({"op":"wall","id":"next","kit":"palisade",
            "points":[[-156,164],[-156,170],[-156,176]]});
        let edit = serde_json::from_value(edit).unwrap();
        let ordered = Action::PreviewWall {
            edit,
            ordered: true,
        };
        let answer = s.cache.request_live(ordered).unwrap();
        let _next = waits.then(|| s.cache.worker.hold());
        drop(held);
        answer.recv().unwrap()
    };
    let gave_way = aim(&mut s, true).err();
    assert_eq!(gave_way.as_deref(), Some(crate::regions::GAVE_WAY));
    let seen = aim(&mut s, false).unwrap().update;
    assert!(matches!(seen, crate::regions::physical::Update::WallPreview(p) if p.goods.is_some()));

    // A wall comes to stand where the goods of a repair were to lie.
    run(
        &mut s,
        json!({"op":"break","id":"watch2-b3","part":"stakes"}),
    )
    .unwrap();
    let repair = json!({"kind":"repair","id":"watch2-b3","part":"stakes"});
    let wall = json!({"kind":"wall","id":"near","kit":"palisade",
        "points":[[124,-6],[124,0],[124,6]]});
    for (work, takes) in [(repair, takes(2)), (wall, json!({"goods":[],"ticks":60}))] {
        let order = json!({"op":"order_work","work":work,"takes":takes});
        run(&mut s, order).unwrap();
    }
    let was = s.cache.traffic().unwrap().builds()[1].drop;
    let stands =
        |t: &crate::traffic::Traffic, i: usize| matches!(t.builds()[i].phase, Phase::Stands { .. });
    step_until(&mut s, |t| stands(t, 2));
    run(&mut s, json!({"op":"step","ticks":2})).unwrap();
    let b = &s.cache.traffic().unwrap().builds()[1];
    assert!(b.drop != was && !b.crowded, "{:?}", b.drop);

    let come = |t: &crate::traffic::Traffic| t.supply.as_ref().unwrap().came_for(&t.builds()[0]);
    step_until(&mut s, |t| (1..3).contains(&come(t)));
    run(&mut s, json!({"op":"save_slot","slot":"half"})).unwrap();
    let play = |s: &mut Stream| {
        step_until(s, |t| stands(t, 0) && stands(t, 1));
        told(s)
    };
    let end = play(&mut s);
    run(&mut s, json!({"op":"load_slot","slot":"half"})).unwrap();
    assert_eq!(play(&mut s), end);

    // A bend of the river, shut off by a wall: that no way leads there is all
    // that is known, and neither the land nor anything else gets the blame.
    let neck = |openings: Value| {
        json!({"op":"wall","id":"neck","kit":"palisade",
            "points":[[107,-80],[107,-74],[107,-58]],"openings":openings})
    };
    let hut = json!({"op":"order_work","takes":takes(2),
        "work":{"kind":"wall","id":"in","kit":"palisade","points":[[100,-74],[100,-68],[100,-62]]}});
    run(&mut s, neck(json!([]))).unwrap();
    let why = run(&mut s, hut.clone()).unwrap_err();
    assert!(why.starts_with("No way") && !why.contains('·'), "{why}");
    run(&mut s, json!({"op":"undo_layout"})).unwrap();

    // With a gate in its neck that is shut, it is the gate.
    run(&mut s, neck(json!([[107, -70]]))).unwrap();
    let gate = |shut: &str| json!({"op":"gate_closure","id":"neck-gate1","action":shut});
    run(&mut s, gate("close")).unwrap();
    let before = whole(&mut s);
    let why = run(&mut s, hut.clone()).unwrap_err();
    assert!(why.contains("neck"), "{why}");
    assert!(whole(&mut s) == before, "a refused order changed something");
    run(&mut s, gate("open")).unwrap();
    run(&mut s, hut).unwrap();

    // It shuts all the same on goods that are on their way. They wait before
    // it, whatever else is built meanwhile, and go on once it opens. Nobody
    // who is taken off the job there holds that up: they turn back then.
    let last = |t: &crate::traffic::Traffic| t.builds().last().unwrap().clone();
    step_until(&mut s, |t| {
        let out = |a: &crate::traffic::Agent| a.position.is_some_and(|p| p.z < -50.);
        t.goods_come(&last(t)) && t.agents.iter().any(out)
    });
    run(&mut s, gate("close")).unwrap();
    let shut_by = |s: &mut Stream| {
        let t = s.cache.traffic().unwrap();
        t.supply.as_ref().unwrap().requests[last(t).requests[0]]
            .shut_by
            .clone()
    };
    run(&mut s, json!({"op":"step","ticks":3600})).unwrap();
    let t = s.cache.traffic().unwrap();
    let left = |t: &crate::traffic::Traffic| {
        let board = t.supply.as_ref().unwrap();
        board.bins(last(t).requests[0]).0.units
    };
    let store = left(t);
    let far = |a: &crate::traffic::Agent| {
        let at = a.position.map(|p| p.xz().distance(DVec2::new(107., -70.)));
        at.unwrap_or(f64::INFINITY)
    };
    let first =
        (0..t.agents.len()).min_by(|&i, &j| far(&t.agents[i]).total_cmp(&far(&t.agents[j])));
    let first = first.unwrap();
    let off = json!({"op":"duty","resident":who(&mut s, first),"on":false});
    run(&mut s, off).unwrap();
    let shed = json!({"op":"wall","id":"shed","kit":"palisade",
        "points":[[-156,164],[-156,170],[-156,176]]});
    run(&mut s, shed).unwrap();
    assert_eq!(shut_by(&mut s).as_deref(), Some("neck-gate1"));
    assert_eq!(last(s.cache.traffic().unwrap()).phase, Phase::Gathers);
    run(&mut s, gate("open")).unwrap();
    assert_eq!(shut_by(&mut s), None);
    step_until(&mut s, |t| {
        let recall = t.agents[first].recall.as_ref();
        recall.is_some_and(|r| r.phase == crate::traffic::recall::Phase::Home)
    });
    step_until(&mut s, |t| stands(t, t.builds().len() - 1));
    let t = s.cache.traffic().unwrap();
    assert!(t.agents[first].off && t.agents[first].position.is_none());
    assert_eq!(left(t), store);
}

/// The yard of a building may be set out where its builder stood, a breach has
/// its goods and its builder on the one side of it, and a gate has them by the
/// gate and not by the wall it goes into.
#[test]
fn work_that_stands_is_in_the_way_of_neither_its_builder_nor_its_goods() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let takes = json!({"goods":[{"good":"timber","units":1}],"ticks":60});
    for line in [
        json!({"op":"start_work"}),
        json!({"op":"order_work","takes":takes,"work":{
            "kind":"building","id":"nb","role":"bakery","center":[124,6]}}),
        json!({"op":"wall","id":"wall1","kit":"palisade",
            "points":[[148,-41],[148,-34],[148,-27]]}),
        json!({"op":"break","id":"wall1-a1","part":"stakes"}),
        json!({"op":"order_work","takes":takes,"work":{
            "kind":"repair","id":"wall1-a1","part":"stakes"}}),
        json!({"op":"order_work","takes":takes,"work":{
            "kind":"fit_opening","wall":"watch2","at":[119,-12]}}),
    ] {
        s.execute(action(line)).unwrap();
    }
    let breach = &s.cache.traffic().unwrap().builds()[1];
    let [pile, builder] = [breach.drop.side, breach.spot].map(|p| p.x - 148.);
    assert!(pile * builder > 0., "{pile} {builder}");
    let gate = &s.cache.traffic().unwrap().builds()[2];
    let [pile, builder] = [gate.drop.side, gate.spot].map(|p| p.distance(DVec2::new(119., -12.)));
    assert!(pile < 6. && builder < 3., "{pile} {builder}");
    step_until(&mut s, |t| {
        (t.builds().iter()).all(|b| matches!(b.phase, Phase::Stands { .. }))
    });

    // With a tower and the panel beside it down, the tower's builder waits for
    // timber off the panel's ground, and the panel is done first.
    let late = json!({"goods":[{"good":"timber","units":9}],"ticks":60});
    for line in [
        json!({"op":"break","id":"wall1","part":"frame"}),
        json!({"op":"break","id":"wall1-b1","part":"stakes"}),
        json!({"op":"order_work","takes":{"goods":[],"ticks":60},"work":{
            "kind":"repair","id":"wall1-b1","part":"stakes"}}),
        json!({"op":"order_work","takes":late,"work":{
            "kind":"repair","id":"wall1","part":"frame"}}),
    ] {
        s.execute(action(line)).unwrap();
    }
    step_until(&mut s, |t| {
        let [panel, tower] = [3, 4].map(|i| &t.builds()[i].phase);
        assert!(!matches!(panel, Phase::Held { .. }), "{panel:?}");
        matches!(panel, Phase::Stands { .. }) && *tower == Phase::Gathers
    });
}

/// Every part costs what its own kit says it is made of, and what an order
/// has not taken when it is called off is still in the store. Work that takes
/// two goods waits for both.
#[test]
fn work_is_paid_in_each_good_its_parts_are_made_of() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let spare = |s: &mut Stream| {
        let t = s.cache.traffic().unwrap();
        ["stone", "timber"].map(|good| t.spares("plot1", good))
    };
    run(&mut s, json!({"op":"start_work"}));
    let before = spare(&mut s);
    // Wood throughout, masonry, and masonry with a roof on posts over its tower.
    for (id, part) in [("watch-a1", "wall"), ("watch2-b3", "stakes")] {
        run(&mut s, json!({"op":"break","id":id,"part":part}));
    }
    let wall = |kit: &str, z: i32| {
        json!({"kind":"wall","id":kit,"kit":kit,
            "points":[[124, z], [124, z + 6], [124, z + 12]]})
    };
    let stakes = json!({"kind":"repair","id":"watch2-b3","part":"stakes"});
    for (work, made_of) in [
        (wall("palisade", 2), &["timber"][..]),
        (stakes.clone(), &["timber"]),
        (
            json!({"kind":"repair","id":"watch-a1","part":"wall"}),
            &["stone"],
        ),
        (wall("stone", -14), &["stone", "timber"]),
    ] {
        run(&mut s, json!({"op":"order_work","work":work}));
        let b = s.cache.traffic().unwrap().builds().last().unwrap().clone();
        let mut goods: Vec<_> = b.takes.goods.iter().map(|a| &*a.good).collect();
        goods.sort();
        assert_eq!(goods, made_of);
        assert_ne!(spare(&mut s), before);
        run(&mut s, json!({"op":"cancel_work","order":b.id}));
        assert_eq!(spare(&mut s), before);
    }
    let both = json!({"goods":[{"good":"stone","units":1},{"good":"timber","units":1}],"ticks":60});
    run(
        &mut s,
        json!({"op":"order_work","work":stakes,"takes":both}),
    );
    step_until(&mut s, |t| {
        let b = t.builds().last().unwrap();
        let board = t.supply.as_ref().unwrap();
        let mut goods = b.requests.iter().map(|&r| &board.requests[r]);
        assert!(b.phase == Phase::Gathers || goods.all(|r| r.delivered == r.demand.units));
        matches!(b.phase, Phase::Stands { .. })
    });
}

/// The work of a builder who is struck down goes to somebody else, and a save
/// made after it ends the same.
#[test]
fn work_goes_on_with_another_builder_once_the_first_has_fallen() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    run(&mut s, json!({"op":"start_work"}));
    run(
        &mut s,
        json!({"op":"break","id":"watch2-b3","part":"stakes"}),
    );
    run(
        &mut s,
        json!({"op":"order_work","work":{"kind":"repair","id":"watch2-b3","part":"stakes"},
            "takes":{"goods":[],"ticks":1200}}),
    );
    let runs = |t: &crate::traffic::Traffic| matches!(t.builds()[0].phase, Phase::Runs { .. });
    step_until(&mut s, runs);
    let worker = |s: &mut Stream| s.cache.traffic().unwrap().builds()[0].worker.clone();
    let first = worker(&mut s).unwrap();
    let foe = striker(&mut s, [112., 0.]);
    strike(&mut s, &foe, crate::harm::Target::Person(first.clone())).unwrap();
    step_until(&mut s, |t| {
        t.agents[t.seat(&first).unwrap()].fallen.is_some()
    });
    run(&mut s, json!({"op":"save_slot","slot":"fell"}));
    let second = worker(&mut s).expect("somebody else is free");
    assert_ne!(first, second);
    let stands = |s: &mut Stream| {
        step_until(s, |t| matches!(t.builds()[0].phase, Phase::Stands { .. }));
        let t = s.cache.traffic().unwrap();
        // They lie there still, and count as out like anybody who fell.
        assert!(t.agents[t.seat(&first).unwrap()].fallen.is_some());
        assert!(s.cache.people.get(&first).unwrap().out.is_some());
        told(s)
    };
    let ends = stands(&mut s);
    run(&mut s, json!({"op":"load_slot","slot":"fell"}));
    assert_eq!(stands(&mut s), ends);
}

/// Whoever holds with others when their work is called off stays with them
/// until they stand down. Whose house is undone while they are out stays
/// too, on their feet or fallen.
#[test]
fn whoever_is_out_for_work_stays_through_a_call_off_and_the_undo_of_their_house() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let who: crate::PersonId = "new1.1".parse().unwrap();
    let order = json!({"op":"order_work","worker":who,
        "work":{"kind":"repair","id":"watch2-b3","part":"stakes"},
        "takes":{"goods":[],"ticks":1200}});
    let runs = |t: &crate::traffic::Traffic| {
        matches!(t.builds().last().unwrap().phase, Phase::Runs { .. })
    };
    run(&mut s, json!({"op":"start_work"}));
    run(
        &mut s,
        json!({"op":"break","id":"watch2-b3","part":"stakes"}),
    );
    run(
        &mut s,
        json!({"op":"place_site","id":"new1","role":"house","center":[125.2,6.9],"turn":0.0}),
    );
    run(&mut s, order.clone());
    step_until(&mut s, runs);
    let group = [who.clone(), striker(&mut s, [112., -6.])];
    s.execute(group_order(&group, json!({"go":{"ground":[112.,4.]}})))
        .unwrap();
    stops(&mut s, &group);
    run(&mut s, json!({"op":"cancel_work","order":"build#1"}));
    run(&mut s, json!({"op":"step","ticks":1200}));
    assert_eq!(s.cache.groups()[0].people.len(), 2);
    s.execute(group_order(&group, json!("stand_down"))).unwrap();
    step_until(&mut s, |t| t.at_home(&who));

    run(&mut s, order);
    step_until(&mut s, runs);
    run(&mut s, json!({"op":"save_slot","slot":"works"}));
    let foe = striker(&mut s, [112., 0.]);
    for falls in [false, true] {
        if falls {
            run(&mut s, json!({"op":"load_slot","slot":"works"}));
            striker(&mut s, [112., 0.]);
            strike(&mut s, &foe, crate::harm::Target::Person(who.clone())).unwrap();
            step_until(&mut s, |t| t.agents[t.seat(&who).unwrap()].fallen.is_some());
            // The next one comes out of the same house, and is off its ground
            // when they work.
            let next = |t: &crate::traffic::Traffic| t.builds()[1].worker != Some(who.clone());
            step_until(&mut s, |t| next(t) && runs(t));
        }
        run(&mut s, json!({"op":"undo_layout"}));
        assert_eq!(s.cache.person(&who).unwrap().home, None);
        step_until(&mut s, |t| {
            matches!(t.builds()[1].phase, Phase::Stands { .. })
        });
    }
}

/// Whoever is stopped on open ground is told to go where they are: a builder
/// on the way to the work, and one on the way home from it.
#[test]
fn a_builder_under_way_in_the_open_can_be_stopped_and_sent_on() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    run(&mut s, json!({"op":"start_work"}));
    run(
        &mut s,
        json!({"op":"break","id":"watch2-b3","part":"stakes"}),
    );
    run(
        &mut s,
        json!({"op":"order_work","work":{"kind":"repair","id":"watch2-b3","part":"stakes"},
            "takes":{"goods":[],"ticks":1200}}),
    );
    let who = s.cache.traffic().unwrap().builds()[0]
        .worker
        .clone()
        .unwrap();
    let group = [who.clone()];
    // Within a few metres of the work there is no road.
    let near = |s: &mut Stream| {
        step_by(s, |t| {
            let at = t.agents[t.seat(&who).unwrap()].at();
            at.is_some_and(|at| (1.0..4.0).contains(&at.xz().distance(t.builds()[0].spot)))
        });
        places(s, &group)[0]
    };
    let at = near(&mut s);
    run(&mut s, json!({"op":"duty","resident":who,"on":false}));
    assert!(stops(&mut s, &group)[0].distance(at) < 1.);
    run(&mut s, json!({"op":"duty","resident":who,"on":true}));
    step_until(&mut s, |t| {
        matches!(t.builds()[0].phase, Phase::Runs { .. })
    });
    run(&mut s, json!({"op":"cancel_work","order":"build#1"}));
    near(&mut s);
    s.execute(group_order(&group, json!({"go":{"ground":[116.,-3.]}})))
        .unwrap();
    let there = stops(&mut s, &group)[0].xz();
    assert!(there.distance(DVec2::new(116., -3.)) < 1.);
    s.execute(group_order(&group, json!("stand_down"))).unwrap();
    let at = near(&mut s);
    // Called back on the way, they hold where they are.
    s.execute(group_order(&group, json!("hold"))).unwrap();
    assert!(stops(&mut s, &group)[0].distance(at) < 1.);
    s.execute(group_order(&group, json!("stand_down"))).unwrap();
    let at = near(&mut s);
    // And by a script that wants them to stay where they are.
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "return {{ version = 2, every = 60, tick = function(event, ask, order)
            local p = ask.person('{who}')
            if p.doing == 'walking' then order.send('{who}', p.x, p.z) end
        end }}"
    )));
    let stops_at = stops(&mut s, &group)[0];
    assert!(s.cache.slot.failed().is_none() && s.cache.slot.refused().is_none());
    assert!(stops_at.distance(at) < 3.);
}

#[test]
fn work_that_finds_nobody_free_gets_whoever_is_free_next() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, cmd: Value| s.execute(action(cmd)).map(drop).unwrap();
    run(&mut s, json!({"op":"start_work"}));
    // Few enough are free.
    for p in s.cache.listing().unwrap() {
        let near = matches!(p.home.as_deref(), Some("plot10" | "plot11"));
        if p.work.is_none() && !near {
            let to = crate::traffic::walk::Place::Ground([100., 10.]);
            s.execute(Action::Send { resident: p.id, to }).unwrap();
        }
    }
    let mut workers = Vec::new();
    for n in 1..9 {
        let (id, part) = (format!("watch2-b{n}"), "stakes");
        run(&mut s, json!({"op":"break","id":id,"part":part}));
        let work = json!({"kind":"repair","id":id,"part":part});
        // Long enough for the last of them to come while the first works.
        let takes = json!({"goods":[],"ticks":2400});
        let order = json!({"op":"order_work","work":work,"takes":takes});
        match s.execute(action(order)).unwrap() {
            Reply::WorkOrdered(taken) => workers.push(taken.worker),
            _ => panic!("another reply"),
        }
        if workers.last() == Some(&None) {
            break;
        }
    }
    assert_eq!(workers.last(), Some(&None), "more work than people");

    // One of them can not go home, and is as free as the others. One has no
    // home any more, and is out on the ground like anybody else.
    let home = |s: &Stream, who: &crate::PersonId| s.cache.person(who).unwrap().home;
    let cut = workers[0].clone().unwrap();
    let house = home(&s, &cut).expect("they live here");
    let mut others = workers.iter().flatten();
    let lost = others.find(|who| home(&s, who).as_ref() != Some(&house));
    let lost = lost.expect("somebody from another house").clone();
    let road = |on: bool| json!({"op":"connect_site","id":house,"connected":on});
    step_until(&mut s, |t| {
        let mut theirs = (t.builds().iter()).filter(|b| b.worker.is_some());
        theirs.all(|b| matches!(b.phase, Phase::Runs { .. }))
    });
    run(&mut s, road(false));
    let gone = home(&s, &lost);
    run(&mut s, json!({"op":"vacate_site","id":gone}));
    let out: Vec<_> = (workers.iter().flatten())
        .filter(|who| home(&s, who).is_none())
        .cloned()
        .collect();
    assert!(out.contains(&lost));
    step_until(&mut s, |t| {
        let stands = |b: &crate::traffic::build::Build| matches!(b.phase, Phase::Stands { .. });
        t.builds().iter().all(stands)
    });
    run(&mut s, road(true));
    step_until(&mut s, |t| {
        let workers = t.builds().iter().filter_map(|b| b.worker.as_ref());
        { workers }.all(|who| t.at_home(who) != out.contains(who))
    });
    let t = s.cache.traffic().unwrap();
    assert!(t.agents[t.seat(&lost).unwrap()].at().is_some());
}

/// What is ordered bars nobody and houses nobody until it stands, keeps its
/// place against other edits, waits for whoever is on it, and comes through a
/// save.
#[test]
fn a_wall_and_a_house_ordered_as_work_hold_their_place_and_stand_by_the_clock() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop);
    let line = [[148, -41], [148, -34], [148, -27]];
    let house = json!({"kind":"building","id":"site1","role":"house","center":[125.2,6.9]});
    let order =
        |work: Value| json!({"op":"order_work","work":work,"takes":{"goods":[],"ticks":600}});
    run(&mut s, json!({"op":"start_work"})).unwrap();
    run(
        &mut s,
        order(json!({"kind":"wall","id":"wall1","kit":"palisade","points":line})),
    )
    .unwrap();
    run(&mut s, order(house.clone())).unwrap();
    let stood = |s: &Stream| {
        let laid = |(edit, _): &(Action, _)| matches!(edit, Action::Wall { .. });
        let nav = s.navigation().unwrap();
        (
            s.cache.edits.iter().any(laid),
            nav.paths.contains_key("site1"),
        )
    };
    assert_eq!(stood(&s), (false, false));
    // Neither a second order nor an edit at once takes their place.
    let on_it = json!({"op":"wall","id":"wall2","kit":"palisade",
        "points":[[149,-41],[149,-34],[149,-27]]});
    for takes_it in [
        order(house),
        json!({"op":"place_site","id":"site2","role":"house","center":[126.2,6.9]}),
        order(json!({"kind":"wall","id":"wall2","kit":"palisade",
            "points":[[149,-41],[149,-34],[149,-27]]})),
        on_it.clone(),
    ] {
        assert!(run(&mut s, takes_it).is_err());
    }
    // Its door path crosses the outline. It has a way round once that stands.
    let beyond = json!({"op":"place_site","id":"site2","role":"house","center":[156,-34],
        "door":"west"});
    assert!(run(&mut s, beyond.clone()).is_err());
    // One with a gate in it, for which timber has to come.
    run(
        &mut s,
        json!({"op":"order_work","work":{"kind":"wall","id":"wall3","kit":"palisade",
            "points":[[107,-80],[107,-74],[107,-58]],"openings":[[107,-70]]}}),
    )
    .unwrap();
    assert!(
        !s.cache.traffic().unwrap().builds()[2]
            .takes
            .goods
            .is_empty()
    );
    // It gets that and no more, whoever asks: nothing is on the way to it
    // when it is done.
    let timber = s.cache.traffic().unwrap().builds()[2].requests[0];
    assert!(run(&mut s, json!({"op":"reorder","request":timber,"units":1})).is_err());
    let there = |s: &mut Stream| {
        let board = s.cache.traffic().unwrap().supply.as_ref().unwrap();
        let to = &board.requests[timber].demand;
        let mut bins = board.stock.iter();
        let bin = bins.find(|bin| bin.site == to.to && bin.good == to.good);
        bin.expect("where its timber goes").clone()
    };
    let bin = there(&mut s);
    let put = json!({"op":"restock","stock":{"site":bin.site,"good":bin.good,"units":1}});
    assert!(run(&mut s, put).is_err());
    assert_eq!(there(&mut s).units, bin.units);
    let by = striker(&mut s, [148., -30.]);
    run(&mut s, json!({"op":"save_slot","slot":"ordered"})).unwrap();
    let saved = told(&mut s);
    let rest = |s: &mut Stream| {
        step_until(s, |t| matches!(t.builds()[0].phase, Phase::Held { .. }));
        assert!(!stood(s).0);
        let away = json!({"op":"send","resident":by,"to":{"ground":[140.,-36.]}});
        run(s, away).unwrap();
        step_until(s, |t| {
            let stands = |b: &crate::traffic::build::Build| matches!(b.phase, Phase::Stands { .. });
            t.builds()[..2].iter().all(stands)
        });
        assert_eq!(stood(s), (true, true));
        let lives_there = |p: &crate::people::Person| p.home.as_deref() == Some("site1");
        assert!(s.cache.people.iter().any(|(_, p)| lives_there(p)));
        told(s)
    };
    // Called off, the place is free again.
    run(&mut s, json!({"op":"cancel_work","order":"build#1"})).unwrap();
    let away = json!({"op":"send","resident":by,"to":{"ground":[140.,-36.]}});
    run(&mut s, away).unwrap();
    stops(&mut s, std::slice::from_ref(&by));
    run(&mut s, on_it).unwrap();
    // The save still has the order, and ends the same every time.
    run(&mut s, json!({"op":"load_slot","slot":"ordered"})).unwrap();
    assert_eq!(told(&mut s), saved);
    let ends = rest(&mut s);
    run(&mut s, json!({"op":"load_slot","slot":"ordered"})).unwrap();
    assert_eq!(rest(&mut s), ends);
    run(&mut s, beyond).unwrap();
}

/// An ordered building stands where its outline is, and one of the last
/// places in the town is its own.
#[test]
fn an_ordered_house_keeps_its_exact_place_and_a_slot_in_the_town() {
    use crate::traffic::build::Phase;
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop);
    let house = |id: &str, center: [f64; 2]| json!({"op":"place_site","id":id,"role":"house","center":center});
    run(&mut s, json!({"op":"start_work"})).unwrap();
    let order = json!({"op":"order_work","work":{"kind":"building","id":"site1","role":"house",
        "center":[112,-42]},"takes":{"goods":[],"ticks":60}});
    run(&mut s, order).unwrap();
    // A quarter of a metre too near.
    assert!(run(&mut s, house("near", [118.25, -42.])).is_err());
    // Twelve stand, and one is ordered.
    for (id, at) in [("a", [148., -30.]), ("b", [124., -6.]), ("c", [136., -66.])] {
        run(&mut s, house(id, at)).unwrap();
    }
    assert!(run(&mut s, house("d", [124.2, 6.9])).is_err());
    step_until(&mut s, |t| {
        matches!(t.builds()[0].phase, Phase::Stands { .. })
    });
    let door = &s.navigation().unwrap().paths["site1"];
    assert_eq!(door.center, glam::DVec2::new(112., -42.));
}

/// Whoever is out when a delivery ends, or when an edit wants their ground,
/// goes on from where they are: nobody is gone, jumps or refuses it.
#[test]
fn whoever_is_free_walks_from_where_they_are_and_holds_up_no_edit() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    let out = |s: &mut Stream| {
        let all = s.cache.listing().unwrap().into_iter();
        all.filter_map(|p| match p.at {
            crate::people::At::Ground(at) => Some((p.id, glam::DVec2::from(at))),
            _ => None,
        })
        .collect::<std::collections::BTreeMap<_, _>>()
    };
    run(&mut s, json!({"op":"start_work"}));
    let sent = who(&mut s, 0);
    run(&mut s, json!({"op":"duty","resident":sent,"on":false}));
    run(
        &mut s,
        json!({"op":"send","resident":sent,"to":{"ground":[112.0,4.0]}}),
    );
    step_until(&mut s, |t| stands(t, t.seat(&sent).unwrap()));
    let before = out(&mut s);
    assert!(before.len() > 1, "{before:?}");
    run(&mut s, json!({"op":"clear_motion"}));
    let after = out(&mut s);
    for (id, at) in &before {
        assert!(after[id].distance(*at) < 0.1, "{id}: {at} {:?}", after[id]);
    }
    // Everybody but the one with an order of their own goes home.
    let housed = |s: &mut Stream| {
        let all = s.cache.listing().unwrap();
        let ids = all.into_iter().filter(|p| p.home.is_some() && p.id != sent);
        ids.map(|p| p.id).collect::<Vec<_>>()
    };
    let homes = housed(&mut s);
    step_until(&mut s, |t| homes.iter().all(|who| t.at_home(who)));
    assert!(out(&mut s)[&sent].distance(before[&sent]) < 0.1);
    let back = || group_order(std::slice::from_ref(&sent), json!("stand_down"));
    s.execute(back()).unwrap();
    // Given again it changes nothing, and a script takes them over by it.
    s.execute(back()).unwrap();
    step_until(&mut s, |t| t.at_home(&sent));

    // A house goes with nobody at work anywhere, and comes back on whoever
    // stands at its door.
    run(&mut s, json!({"op":"clear_motion"}));
    run(&mut s, json!({"op":"vacate_site","id":"plot7"}));
    let left = out(&mut s);
    assert!(!left.is_empty());
    run(&mut s, json!({"op":"undo_layout"}));
    for (id, at) in out(&mut s) {
        assert!(left[&id].distance(at) < 0.1, "{id}");
    }
    let mut last = whereabouts(s.cache.traffic().unwrap());
    for _ in 0..40 {
        run(&mut s, json!({"op":"step","ticks":30}));
        let t = s.cache.traffic().unwrap();
        assert_eq!(jumps(t, &last, 30), None);
        last = whereabouts(t);
    }
    let homes = housed(&mut s);
    step_until(&mut s, |t| homes.iter().all(|who| t.at_home(who)));

    // It comes back over them once they are a few steps off: beside each
    // other, on the grass, and where they have to turn twice.
    for (house, ticks) in [("plot10", 72), ("plot11", 48), ("plot8", 264)] {
        run(&mut s, json!({"op":"vacate_site","id":house}));
        run(&mut s, json!({"op":"step","ticks":ticks}));
        run(&mut s, json!({"op":"undo_layout"}));
        step_until(&mut s, |t| homes.iter().all(|who| t.at_home(who)));
    }

    // Something else goes up right where they stand.
    run(&mut s, json!({"op":"vacate_site","id":"plot7"}));
    let (id, at) = out(&mut s).pop_first().unwrap();
    assert!(
        s.execute(action(json!({"op":"remove_person","resident":id})))
            .is_err()
    );
    run(
        &mut s,
        json!({"op":"place_site","id":"new1","role":"store","center":at.to_array(),"turn":0.0}),
    );
    assert!(out(&mut s)[&id].distance(at) < 0.1);
    run(&mut s, json!({"op":"step","ticks":1200}));
    assert_eq!(amiss(s.cache.traffic().unwrap(), &[]), None);
    assert!(out(&mut s).values().all(|p| p.distance(at) > 2.));
}

/// The player and a rule set a mark by one command, and only a declared mark
/// on whom it is for. A voice for raiders neither reads nor sets one on a
/// villager. Marks outlive the Apply of another rule, and a load brings back
/// those of the save.
#[cfg(feature = "luau-dispatch")]
#[test]
fn a_mark_is_one_command_for_the_player_and_a_rule_and_a_save_keeps_it() {
    let pkg = river_valley();
    let slots = crate::regions::storage::Temporary::new().unwrap();
    let mut s = pkg.stream();
    s.cache.saves = Some(slots.0.join("saves"));
    let run = |s: &mut Stream, cmd| s.execute(action(cmd)).map(drop);
    run(
        &mut s,
        json!({"op":"supply","plan":{"crews":[{"home":"plot1","count":2}],
            "stock":[{"site":"plot1","good":"grain","units":2}],
            "requests":[{"from":"plot1","to":"plot2","good":"grain","units":2}]}}),
    )
    .unwrap();
    let (a, b) = (who(&mut s, 0), who(&mut s, 1));
    let mark = |set: bool, who: &crate::PersonId| json!({"op":"mark","mark":"levy","set":set,"people":[who]});
    run(&mut s, mark(true, &a)).unwrap();
    for bad in [
        json!({"op":"mark","mark":"levee","set":true,"people":[&b]}),
        json!({"op":"mark","mark":"camp","set":true,"people":[&b]}),
        json!({"op":"mark","mark":"levy","set":true,"people":[&b, "plot99.1"]}),
    ] {
        assert!(run(&mut s, bad).is_err());
    }
    let on = |s: &Stream, mark| -> Vec<String> {
        let people = s.cache.marks.people_with(mark).map(ToString::to_string);
        people
            .chain(s.cache.marks.sites_with(mark).cloned())
            .collect()
    };
    assert_eq!(on(&s, "levy"), [a.to_string()]);
    // The rule moves the mark to the other, and camps at the mill. The voice
    // for raiders knows of no levy, and is refused a mark on a villager.
    s.cache.apply_rule(crate::dispatch::Draft::fixture(&format!(
        "local raid = {{ kinds = {{ 'stranger' }}, tick = function(event, ask, order)
            local known = ask.marked('levy')
            if #known > 0 then known.wrong() end
            order.mark({{ '{b}' }}, 'exempt', true)
        end }}
        return {{ version = 2, every = 60, voices = {{ raid }},
            tick = function(event, ask, order)
                local on = ask.marked('levy')
                if #on == 1 and on[1] == '{a}' and ask.marks('{a}')[1] == 'levy' then
                    order.mark(on, 'levy', false)
                    order.mark({{ '{b}' }}, 'levy', true)
                    order.mark({{ 'plot2' }}, 'camp', true)
                end
            end }}"
    )));
    run(&mut s, json!({"op":"step","ticks":120})).unwrap();
    assert!(
        s.cache.slot.failed().is_none(),
        "{:?}",
        s.cache.slot.failed()
    );
    assert!(s.cache.slot.refused().is_some());
    let marked = |s: &Stream| (on(s, "levy"), on(s, "camp"), on(s, "exempt"));
    let moved = (vec![b.to_string()], vec!["plot2".to_owned()], vec![]);
    assert_eq!(marked(&s), moved);
    // The log keeps who gave each: the player once, then the rule thrice.
    let given: Vec<bool> = (s.cache.orders())
        .filter(|o| matches!(o.order, Action::Mark { .. }))
        .map(|o| o.by.is_some())
        .collect();
    assert_eq!(given, [false, true, true, true]);
    run(&mut s, json!({"op":"apply_script","script":"built_in"})).unwrap();
    run(&mut s, json!({"op":"save_slot","slot":"marks"})).unwrap();
    run(&mut s, mark(false, &b)).unwrap();
    assert!(on(&s, "levy").is_empty());
    run(&mut s, json!({"op":"load_slot","slot":"marks"})).unwrap();
    assert_eq!(marked(&s), moved);
}

/// Raiders break the front walls of six houses, and what fell of them lies
/// astride the seams of the ground's pages. A way across the village for three
/// still reads each page it passes about once, not again at every step.
#[test]
fn a_way_past_broken_houses_reads_its_pages_about_once() {
    let pkg = river_valley();
    let mut s = pkg.stream();
    let run = |s: &mut Stream, line: Value| s.execute(action(line)).map(drop).unwrap();
    run(&mut s, json!({"op":"start_work"}));
    run(&mut s, json!({"op":"set_time","minute":1300}));
    let band = [[108., 2.], [110., 0.], [106., 4.]].map(|at| striker(&mut s, at));
    for plot in ["plot4", "plot6", "plot7", "plot8", "plot10", "plot11"] {
        run(&mut s, json!({"op":"break","id":plot,"part":"wall_front"}));
    }
    let loads = |s: &mut Stream| {
        probe(s, json!({"kind":"sample","at":[138., -13.]}));
        s.cache.worker.stats.loads
    };
    let before = loads(&mut s);
    let go = json!({"op":"group","people":band,"order":{"go":{"ground":[138, -13]}}});
    run(&mut s, go);
    let read = loads(&mut s) - before;
    assert!(read <= 30, "{read} pages read");
}
