use super::*;
use crate::{Motion, MotionStatus, motion::LEG_CHECKS, traffic::allocations::ALLOCATIONS};
use serde_json::Value;

fn travel(route: Value, speed: f64) -> Value {
    json!({"op":"travel","route":route,"speed":speed,"width":0.6,"height":1.8})
}

fn send<'a>(
    s: &'a mut Stream,
    r: &mut Session,
    input: Value,
) -> std::result::Result<&'a Motion, String> {
    let want = r.execute(serde_json::from_value(input.clone()).unwrap());
    let action = serde_json::from_value(input).unwrap();
    let step = matches!(action, Action::Step { ticks: 1 });
    LEG_CHECKS.set(0);
    ALLOCATIONS.set(0);
    let got = s.execute(action);
    if step && got.is_ok() {
        assert_eq!(ALLOCATIONS.get(), 0);
        assert!(LEG_CHECKS.get() <= 4095);
    }
    assert_eq!(
        got.as_ref().map(|m| serde_json::to_string(m).unwrap()),
        want.as_ref().map(|m| serde_json::to_string(m).unwrap())
    );
    let Reply::Motion(actual) = got? else {
        unreachable!()
    };
    let crate::Reply::Motion(expected) = want? else {
        unreachable!()
    };
    assert_eq!(actual, expected);
    Ok(actual)
}

fn replay(s: &mut Stream, r: &mut Session, mut cmd: Value) -> Box<Motion> {
    cmd["op"] = json!("forecast");
    let end = predict(s, r, cmd.clone()).unwrap();
    check_steps(s, r, cmd, &end);
    end
}

pub(super) fn check_steps(s: &mut Stream, r: &mut Session, mut cmd: Value, end: &Motion) {
    cmd["op"] = json!("travel");
    send(s, r, cmd).unwrap();
    for tick in 1..=end.tick {
        assert_eq!(
            send(s, r, json!({"op":"step","ticks":1})).unwrap().tick,
            tick
        );
    }
    // A further tick cannot move the body, even for an initial overlap.
    assert_eq!(send(s, r, json!({"op":"step","ticks":1})).unwrap(), end);
}

#[test]
fn every_plot_pair_matches_every_resident_tick() {
    for source in [RANGE, HIGHLANDS] {
        let pkg = Package::new(source);
        let mut s = pkg.stream();
        let mut r = pkg.resident();
        for from in 1..=4 {
            for to in 1..=4 {
                if from == to {
                    continue;
                }
                let cmd = travel(
                    json!({"between":{"from":format!("plot{from}"),"to":format!("plot{to}")}}),
                    2.,
                );
                let end = replay(&mut s, &mut r, cmd);
                assert!(matches!(end.status, MotionStatus::Arrived));
                if (from, to) == (1, 2) {
                    assert_eq!(end.tick, 540);
                }
            }
        }
        assert_eq!(s.cache.worker.requests, 0);
    }
}

#[test]
fn exact_seams_and_fractional_positions_survive_churn() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    // Positive side owns the starting seam: (4,4) and (4,5) fill the cache
    // before the sweep reaches west into (3,4).
    let cmd = travel(json!({"points":[[0,1],[1,1],[1,49]]}), 60.);
    send(&mut s, &mut r, cmd).unwrap();
    let stats = s.cache.worker.stats;
    assert_eq!(
        (
            stats.loads,
            stats.peak_pages,
            stats.peak_bytes,
            stats.forecast.visits
        ),
        // #86: 3 + 9 cached models at peak; 62869 + 16 × 12 = 63061 bytes.
        // #88: level and support add 32 bytes per site; 63061 + 32 × 12 = 63445.
        // Rotors add 24 bytes per model; 63445 + 24 × 12 = 63733.
        // Part placements add 24 bytes per model and 88 per placement;
        // 63733 + 24 × 12 + 88 × 8 = 64725.
        // A tower top adds 8 bytes per site; 64725 + 8 × 12 = 64821.
        // A wing slot adds 16 bytes per model; 64821 + 16 × 12 = 65013.
        // Room for three wings adds 32 more; 65013 + 32 × 12 = 65397.
        // Each lattice keeps an 8-byte stamp; 65397 + 8 × 2 = 65413.
        // Broken parts add 24 bytes per site and a part's name 16 per section;
        // 65413 + 24 × 12 + 16 × 20 = 66021.
        (6, 2, 66_021, 55)
    );
    assert_eq!(
        send(&mut s, &mut r, json!({"op":"step","ticks":48}))
            .unwrap()
            .position
            .z,
        48.
    );
    let end = replay(
        &mut s,
        &mut r,
        travel(json!({"points":[[1,-192],[-1,192]]}), 46.08062499576149),
    );
    assert_eq!(end.tick, 501);
    let end = replay(
        &mut s,
        &mut r,
        travel(json!({"points":[[0,-49],[0,48]]}), 60.),
    );
    assert_eq!((end.tick, end.position.z), (97, 48.));
    let end = replay(
        &mut s,
        &mut r,
        travel(json!({"points":[[96.01,30.77],[96.,31.]]}), 1.),
    );
    assert!(matches!(end.status, MotionStatus::Arrived));
}

#[test]
fn a_baked_deck_carries_streamed_walkers_like_the_resident_deck() {
    use glam::Vec3Swizzles;
    let pkg = Package::with(include_str!("../../../../scenes/river.jsonl"), |_| {});
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    let field = r.world.relief.as_ref().unwrap();
    let deck = &field.decks[0];
    let (a, b) = (deck.a, deck.b);
    let half = deck.half;
    let mid = (a + b) * 0.5;
    let water = r.world.water(mid).surface_elevation.unwrap();
    let side = i32::from(field.plan.side);
    // One deck, two regions: each draws and answers for its own part.
    assert_ne!(owner(side, a), owner(side, b), "{a}..{b}");
    // Split a leg above water: even there both walks must keep their feet
    // on the boards, not return to the bed between segments.
    let walk = json!({"points":[a,mid,b]});
    let end = replay(&mut s, &mut r, travel(walk, 2.));
    assert!(matches!(end.status, MotionStatus::Arrived));
    let over = end.points.iter().filter(|p| p.xz().distance(mid) < 0.5);
    assert!(over.clone().count() > 0 && over.clone().all(|p| p.y > water + 0.9));
    let offset = (b - a).normalize().perp() * (half + 0.6);
    let beside = json!({"points":[a+offset,b+offset]});
    send(&mut s, &mut r, travel(beside, 2.)).unwrap_err();
}

#[test]
fn blocked_and_stalled_bodies_keep_the_raw_contact() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    for (z, tick) in [(-102., 45), (-99., 0)] {
        let mut cmd = order(json!({"points":[[-96.5,z],[-96.5,-98]]}));
        cmd["op"] = json!("travel");
        let end = replay(&mut s, &mut r, cmd);
        let MotionStatus::Blocked { hit } = &end.status else {
            panic!()
        };
        assert_eq!(hit.site, "tree108");
        assert_eq!(end.tick, tick);
    }
}

#[test]
fn one_tick_can_consume_the_whole_profile_without_allocating_or_reading() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let points = (0..4096)
        .map(|i| [1. + f64::from(i) / 8192., 2.])
        .collect::<Vec<_>>();
    s.execute(serde_json::from_value(travel(json!({"points":points}), 120.)).unwrap())
        .unwrap();
    let before = s.cache.worker.stats.loads;
    LEG_CHECKS.set(0);
    ALLOCATIONS.set(0);
    let Reply::Motion(m) = s.execute(Action::Step { ticks: 1 }).unwrap() else {
        panic!()
    };
    assert_eq!(ALLOCATIONS.get(), 0);
    assert_eq!(LEG_CHECKS.get(), 4095);
    assert_eq!(size_of_val(m.points.as_slice()), 98_304);
    assert_eq!(size_of::<Owners>(), 512);
    assert_eq!(m.tick, 1);
    assert!(matches!(m.status, MotionStatus::Arrived));
    assert_eq!(s.cache.worker.stats.loads, before);
    assert_eq!(s.cache.worker.requests, 0);
}

#[test]
fn view_traces_do_not_notice_a_walk_or_change_its_ticks() {
    let pkg = Package::new(RANGE);
    for mode in ["never", "parked", "following", "oscillating", "jump"] {
        let run = |walking: bool| {
            let mut s = pkg.stream();
            let mut r = pkg.resident();
            let mut trace = Vec::new();
            for tick in 0_i32..=300 {
                if tick % 25 == 0 {
                    let mut view = |action| {
                        let bytes = serde_json::to_vec(&s.execute(action).unwrap()).unwrap();
                        trace.push((
                            bytes,
                            s.cache.worker.requests,
                            s.cache.worker.pending,
                            serde_json::to_vec(&s.cache.window.upload).unwrap(),
                        ));
                    };
                    let at = match mode {
                        "parked" => Some([180., 180.]),
                        "following" => Some([1., 150. - 2. * f64::from((tick - 150_i32).abs())]),
                        "oscillating" => Some([if tick % 50 == 0 { -0.001 } else { 0.001 }, 0.]),
                        "jump" => Some(if tick % 50 == 0 {
                            [0., 0.]
                        } else {
                            [-180., -180.]
                        }),
                        _ => None,
                    };
                    if let Some(at) = at {
                        view(Action::Focus { at, pins: vec![] });
                        view(Action::Settle {});
                    }
                    view(Action::Inspect {});
                }
                if walking {
                    let cmd = if tick == 0 {
                        travel(json!({"points":[[1,-150],[1,150],[1,-150]]}), 120.)
                    } else {
                        json!({"op":"step","ticks":1})
                    };
                    let m = send(&mut s, &mut r, cmd).unwrap();
                    assert_eq!(m.moving(), tick < 300);
                    let stats = s.cache.worker.stats;
                    assert_eq!(
                        (
                            stats.peak_pages,
                            stats.loads,
                            stats.peak_bytes,
                            stats.forecast.visits
                        ),
                        // #86: 6 + 9 cached models at peak; 64568 + 16 × 15 = 64808 bytes.
                        // #88: level and support add 32 bytes per site; 64808 + 32 × 15 = 65288.
                        // Rotors add 24 bytes per model; 65288 + 24 × 15 = 65648.
                        // Part placements: + 24 × 15 + 88 × 8 = 66712.
                        // A tower top adds 8 bytes per site; 66712 + 8 × 15 = 66832.
                        // A wing slot adds 16 bytes per model; 66832 + 16 × 15 = 67072.
                        // Room for three wings: + 32 × 15 = 67552.
                        // Each lattice keeps an 8-byte stamp; 67552 + 8 × 2 = 67568.
                        // Broken parts and part names: + 24 × 15 + 16 × 20 = 68248.
                        (2, 32, 68_248, 619)
                    );
                }
            }
            if mode == "jump" {
                assert!(s.cache.evicted > 0);
            }
            trace
        };
        assert_eq!(run(true), run(false), "{mode}");
    }
}

#[test]
fn active_owners_reject_the_whole_save_even_after_eviction() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    let cmd = travel(json!({"between":{"from":"plot1","to":"plot2"}}), 2.);
    send(&mut s, &mut r, cmd).unwrap();
    send(&mut s, &mut r, json!({"op":"step","ticks":270})).unwrap();
    // A separate forecast evicts the door pages but must not replace the walk's guard.
    let mut tree = order(json!({"points":[[-96.5,-102],[-96.5,-99]]}));
    predict(&mut s, &mut r, tree.clone()).unwrap();
    let door = || Change::Door {
        id: "plot2".into(),
        angle: 0.,
    };
    let remove = || Change::Prop {
        id: "tree108".into(),
        removed: true,
    };
    const REFUSED: &str = "cannot save a region used by the active walk";
    assert_eq!(
        s.execute(Action::Save {
            changes: vec![remove(), door()]
        })
        .unwrap_err(),
        REFUSED
    );
    assert_eq!(s.cache.revision, 0);
    assert!(matches!(
        predict(&mut s, &mut r, tree.clone()).unwrap().status,
        MotionStatus::Blocked { .. }
    ));
    // Disjoint saves may commit. The untouched resident remains the control.
    s.execute(Action::Save {
        changes: vec![remove()],
    })
    .unwrap();
    assert_eq!(s.cache.revision, 1);
    let m = send(&mut s, &mut r, json!({"op":"step","ticks":3600})).unwrap();
    assert_eq!(m.tick, 540);
    assert!(matches!(m.status, MotionStatus::Arrived));
    // A duplicate change fails after the first write, before the save commits.
    assert_eq!(
        s.execute(Action::Save {
            changes: vec![door(), door()],
        })
        .unwrap_err(),
        "duplicate change for plot2"
    );
    assert_eq!(s.cache.revision, 1);
    // The failed save must leave the entire terminal reply intact.
    send(&mut s, &mut r, json!({"op":"step","ticks":0})).unwrap();
    s.execute(Action::Save {
        changes: vec![door()],
    })
    .unwrap();
    assert_eq!(s.cache.revision, 2);
    assert_eq!(
        s.execute(Action::Step { ticks: 0 }).unwrap_err(),
        "start a travel or traffic trial first"
    );
    // A removed overhanging owner still matters: restoring it would block the walk.
    tree["op"] = json!("travel");
    s.execute(serde_json::from_value(tree).unwrap()).unwrap();
    let restore = Change::Prop {
        id: "tree108".into(),
        removed: false,
    };
    assert_eq!(
        s.execute(Action::Save {
            changes: vec![restore]
        })
        .unwrap_err(),
        REFUSED
    );
    assert_eq!(s.cache.revision, 2);
}

#[test]
fn budget_and_revision_refusals_never_replace_a_live_walk() {
    use crate::Route;

    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    let cmd = travel(json!({"between":{"from":"plot1","to":"plot2"}}), 2.);
    send(&mut s, &mut r, cmd).unwrap();
    send(&mut s, &mut r, json!({"op":"step","ticks":270})).unwrap();

    // Advance the store revision off the route. Only the test can resubmit
    // the old revision; the resident control continues the original walk.
    s.execute(Action::Save {
        changes: vec![Change::Prop {
            id: "tree108".into(),
            removed: true,
        }],
    })
    .unwrap();
    assert_eq!(s.cache.revision, 1);

    // Direct requests bypass the stdin limits. The path is valid, but its
    // reserved storage exceeds the 1 MiB left after profile and probe costs.
    let mut large = String::with_capacity((1 << 20) + 1);
    large.push_str("plot1");
    let pass = (0..50)
        .map(|i| [1., if i % 2 == 0 { 190. } else { -190. }])
        .collect();
    for (route, revision, reason, visits) in [
        (Route::Path("plot1".into()), 0, "stale physical read", 0),
        (Route::Path(large), 1, "forecast exceeds work budget", 0),
        (
            Route::Points(pass),
            1,
            "forecast exceeds page budget",
            16_384,
        ),
    ] {
        s.cache.revision = revision;
        let error = s
            .execute(Action::Travel(Forecast {
                route,
                speed: 3.,
                width: 0.3,
                height: 3.,
            }))
            .unwrap_err();
        s.cache.revision = 1;
        assert_eq!(error, reason);
        assert_eq!(s.cache.worker.stats.forecast.visits, visits);
        let now = send(&mut s, &mut r, json!({"op":"step","ticks":0})).unwrap();
        assert_eq!(now.tick, 270);
        assert!(now.moving());
    }
    let end = send(&mut s, &mut r, json!({"op":"step","ticks":270})).unwrap();
    assert_eq!(end.tick, 540);
    assert!(matches!(end.status, MotionStatus::Arrived));
}

#[test]
fn missing_or_corrupt_pages_never_replace_a_live_walk() {
    for (sql, reason) in [
        (
            "PRAGMA foreign_keys=OFF; DELETE FROM terrain WHERE x=4 AND z=5",
            "missing terrain region [4, 5]",
        ),
        (
            "UPDATE terrain SET samples=x'00' WHERE x=4 AND z=5",
            "wrong region sample count",
        ),
    ] {
        let pkg = Package::new(RANGE);
        rusqlite::Connection::open(&pkg.0)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
        let mut r = pkg.resident();
        let mut s = pkg.stream();
        send(&mut s, &mut r, json!({"op":"step","ticks":1})).unwrap_err();
        send(&mut s, &mut r, travel(json!({"points":[[1,2],[1,20]]}), 2.)).unwrap();
        send(&mut s, &mut r, json!({"op":"step","ticks":1})).unwrap();
        send(&mut s, &mut r, json!({"op":"step","ticks":3601})).unwrap_err();
        send(&mut s, &mut r, travel(json!({"points":[[1,2],[1,2]]}), 2.)).unwrap_err();
        let through = travel(json!({"points":[[1,2],[1,121]]}), 2.);
        assert_eq!(
            s.execute(serde_json::from_value(through.clone()).unwrap())
                .unwrap_err(),
            reason
        );
        assert_eq!(
            send(&mut s, &mut r, json!({"op":"step","ticks":0}))
                .unwrap()
                .tick,
            1
        );
        assert_eq!(
            send(&mut s, &mut r, json!({"op":"step","ticks":600}))
                .unwrap()
                .tick,
            540
        );
        drop(s);
        let mut plain = Stream::open(&pkg.0, false).unwrap();
        assert_eq!(
            plain
                .execute(serde_json::from_value(through).unwrap())
                .unwrap_err(),
            "travel requires --regions --navigation"
        );
        assert_eq!(
            plain.execute(Action::Step { ticks: 1 }).unwrap_err(),
            "step requires --regions --navigation"
        );
    }
}
