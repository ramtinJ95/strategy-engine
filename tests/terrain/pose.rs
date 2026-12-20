use super::{reject, ridge, send, trip};
use glam::DVec3;
use serde_json::json;
use strategy_engine::{Command, Pose, Reply, Session, traffic::State};

fn pose(s: &mut Session, id: usize) -> Pose {
    let Reply::Pose(p) = s.execute(Command::Pose { id }).unwrap() else {
        unreachable!()
    };
    p
}

fn step(s: &mut Session, ticks: u32) {
    s.execute(Command::Step { ticks }).unwrap();
}

#[test]
fn pose_uses_the_walkers_level_and_distance_even_during_a_hold() {
    let mut s = ridge();
    let mut solo = ridge();
    send(
        &mut solo,
        trip(json!({"between":{"from":"north","to":"south"}}), 0.6),
    );
    step(&mut s, 363);
    step(&mut solo, 363);
    assert_eq!(pose(&mut s, 0).left.position.y, 5.);
    let read = |s: &mut Session, id| send(s, json!({"op":"pose","id":id}));
    let before = read(&mut s, 1);
    assert_eq!(before, read(&mut solo, 0));
    // 12.1 m travelled: left anchored 12.12 m from the start, right in swing.
    let p = pose(&mut s, 1);
    assert!(p.left.planted && !p.right.planted);
    assert!(p.left.position.distance(DVec3::new(0.096, 0., 0.12)) < 1e-12);
    assert!((p.right.position.z - 0.08).abs() < 1e-12);
    send(&mut s, json!({"op":"convoy","lane":1,"action":"hold"}));
    assert_eq!(
        s.traffic().unwrap().resident(1).unwrap().agent.state,
        State::Waiting
    );
    let held = read(&mut s, 1);
    assert_eq!(held["left"], before["left"]);
    assert_eq!(held["right"]["planted"], true);
    assert_eq!(held["right"]["position"][1], 0.);
    assert_eq!(held["right"]["position"][2], before["right"]["position"][2]);
    for _ in 0..60 {
        step(&mut s, 1);
        assert_eq!(read(&mut s, 1), held);
    }
    send(&mut s, json!({"op":"convoy","lane":1,"action":"release"}));
    step(&mut s, 1);
    step(&mut solo, 1);
    assert_eq!(read(&mut s, 1), read(&mut solo, 0));
    step(&mut s, 356);
    let p = pose(&mut s, 1);
    assert!(p.position.is_none() && p.left.planted && p.right.planted);
}

#[test]
fn pose_counts_only_accepted_ticks_after_a_hold() {
    let mut s = ridge();
    step(&mut s, 107);
    send(&mut s, json!({"op":"convoy","lane":1,"action":"hold"}));
    step(&mut s, 1);
    send(&mut s, json!({"op":"convoy","lane":1,"action":"release"}));
    step(&mut s, 1);
    // Trial tick 109, but the southbound walker has taken only 108 ticks.
    let p = pose(&mut s, 1);
    assert!(p.left.planted && p.right.planted);
    assert_eq!([p.left.position.y, p.right.position.y], [0., 0.]);
    step(&mut s, 1);
    assert!(!pose(&mut s, 1).left.planted);
}

#[test]
fn pose_stays_at_home_while_queued_for_right_of_way() {
    let mut s = Session::default();
    for line in include_str!("../../scenes/crossing.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    step(&mut s, 610);
    let home = pose(&mut s, 3);
    assert!(home.left.planted && home.right.planted);
    let bytes = serde_json::to_vec(&home).unwrap();
    for _ in 0..60 {
        step(&mut s, 1);
        let resident = s.traffic().unwrap().resident(3).unwrap();
        assert_eq!(resident.yield_to, Some(0));
        assert_eq!(resident.agent.state, State::Queued);
        assert_eq!(serde_json::to_vec(&pose(&mut s, 3)).unwrap(), bytes);
    }
}

#[test]
fn pose_plants_both_feet_at_planar_step_boundaries() {
    let mut s = Session::default();
    send(&mut s, trip(json!({"points":[[0,0],[8,0]]}), 0.6));
    // At 2 m/s, 36 and 108 ticks cover 5 and 15 steps. One tick
    // either side gives lift 0.28 × (5/36) × (31/36) metres.
    let lift = 0.03348765432098765;
    let mut previous = 0;
    for (tick, left, right) in [
        (35, (1.08, 0.), (1.2533333333333334, lift)),
        (36, (1.08, 0.), (1.32, 0.)),
        (37, (1.1466666666666667, lift), (1.32, 0.)),
        (107, (3.48, 0.), (3.6533333333333333, lift)),
        (108, (3.48, 0.), (3.72, 0.)),
        (109, (3.546666666666667, lift), (3.72, 0.)),
    ] {
        step(&mut s, tick - previous);
        previous = tick;
        let p = pose(&mut s, 0);
        for (foot, (x, y), z) in [(p.left, left, -0.096), (p.right, right, 0.096)] {
            assert_eq!(foot.planted, y == 0., "tick {tick}: {foot:?}");
            assert!(foot.position.distance(DVec3::new(x, y, z)) < 1e-14);
            if foot.planted {
                assert_eq!(foot.position.y, 0., "tick {tick}");
            }
        }
    }
}

#[test]
fn pose_distinguishes_a_rounded_boundary_from_a_real_swing() {
    let mut s = Session::default();
    let mut walk = trip(json!({"points":[[0,0],[8,0]]}), 0.6);
    // 1.2 m/s × 12/60 s is one step, but the quotient rounds below 1.
    walk["speed"] = json!(1.2);
    send(&mut s, walk.clone());
    step(&mut s, 12);
    let p = pose(&mut s, 0);
    assert!(p.left.planted && p.right.planted);
    assert_eq!([p.left.position.y, p.right.position.y], [0., 0.]);
    // The right foot lands half a step ahead: 0.24 + 0.12 m.
    assert!((p.right.position.x - 0.36).abs() < 1e-14);

    // Even the next representable speed above 2 m/s has started step 16.
    walk["speed"] = json!(2_f64.next_up());
    send(&mut s, walk);
    step(&mut s, 108);
    let p = pose(&mut s, 0);
    assert!(!p.left.planted && p.right.planted);
    assert!(p.left.position.y > 0.);
}

#[test]
fn pose_caps_the_stride_of_a_crate_carrier() {
    let mut s = ridge();
    send(
        &mut s,
        json!({"op":"traffic","flows":[{"from":"north","to":"south",
            "cargo":"crate","count":1,"interval_ticks":24}]}),
    );
    // Width 0.8 m sets the lateral offset (0.16 × 0.8), not the step
    // length. At 2 m/s, tick 18 covers 0.60 m = 2.5 steps of 0.24 m.
    step(&mut s, 18);
    let p = pose(&mut s, 0);
    assert!(p.left.planted && !p.right.planted);
    assert_eq!(p.right.position.x, -0.128);
    assert_eq!(p.right.position.y, 0.07); // Peak lift at half swing.

    // Tick 108 covers 3.60 m = 15 capped steps, not 11.25 steps of 0.32 m.
    step(&mut s, 90);
    let carrier = s.traffic().unwrap().resident(0).unwrap();
    assert!(carrier.carrying && carrier.agent.state == State::Walking);
    let p = pose(&mut s, 0);
    assert!(p.left.planted && p.right.planted);
    assert_eq!([p.left.position.y, p.right.position.y], [0., 0.]);
}

#[test]
fn pose_scales_the_stride_of_a_narrow_walker() {
    let mut s = Session::default();
    send(&mut s, trip(json!({"points":[[0,0],[1,0]]}), 0.3));
    step(&mut s, 4); // 4/30 m: into the second 0.12 m step.
    let p = pose(&mut s, 0);
    assert!(p.right.planted && !p.left.planted);
    assert_eq!(p.right.position.x, 0.18);

    // At 0.14 m wide, 25 steps of 0.056 m take exactly 42 ticks.
    send(&mut s, trip(json!({"points":[[0,0],[2,0]]}), 0.14));
    step(&mut s, 42);
    let p = pose(&mut s, 0);
    assert!(p.left.planted && p.right.planted);
    assert_eq!([p.left.position.y, p.right.position.y], [0., 0.]);
}

#[test]
fn pose_stops_at_a_mid_leg_collision() {
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"map","plan":{"sites":{"stone":{"center":[0,0],"size":[2,2]}}}}),
    );
    send(&mut s, trip(json!({"points":[[-3,0],[3,0]]}), 0.6));
    step(&mut s, 50); // Centre has travelled 5/3 m, just short of contact at 1.70 m.
    let moving = pose(&mut s, 0);
    assert!(!moving.right.planted);
    assert!((moving.position.unwrap().x + 4. / 3.).abs() < 1e-8);
    assert!((moving.right.position.x + 1.3).abs() < 1e-8);
    let stop = send(&mut s, json!({"op":"step","ticks":10}));
    assert_eq!(stop["status"], "blocked");
    let p = pose(&mut s, 0);
    assert!(p.left.planted && p.right.planted);
    assert!((p.right.position.x + 1.3).abs() < 1e-8);
    assert_eq!(p.right.position.x, p.position.unwrap().x);
    assert!((p.left.position.x + 1.4).abs() < 1e-8);
    step(&mut s, 60);
    assert_eq!(
        serde_json::to_vec(&pose(&mut s, 0)).unwrap(),
        serde_json::to_vec(&p).unwrap()
    );
}

#[test]
fn idle_feet_stay_home_while_the_active_crew_turns_back() {
    let mut s = Session::default();
    for line in include_str!("../../scenes/supply.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let home = send(&mut s, json!({"op":"pose","id":2}));
    assert!(home["position"].is_null());
    assert_eq!(home["left"]["planted"], true);
    assert_eq!(home["right"]["planted"], true);
    step(&mut s, 600);
    assert_eq!(s.traffic().unwrap().census().returning, 1);
    assert_eq!(send(&mut s, json!({"op":"pose","id":2})), home);
}

#[test]
fn pose_anchors_both_boot_ends_on_ridge_treads_in_both_directions() {
    let height = |z: f64| ((20. - z) * 2.).ceil().clamp(0., 28.) * 5. / 28.;
    for (a, b) in [(21, 5), (5, 21)] {
        let mut s = ridge();
        send(&mut s, trip(json!({"points":[[-7,a],[-7,b]]}), 0.6));
        let mut last = [None; 2];
        for tick in 0..630 {
            let p = pose(&mut s, 0);
            if a == 21 && tick == 597 {
                // Swing sample at 2 * 19.9 - 19.8 = 20 m: no riser at the deck.
                assert!((p.right.position.z - 6.).abs() < 1e-12);
            }
            if a == 21 && tick == 72 {
                // 2.52 m falls on the vertical at z=19. The lower tread owns it.
                assert_eq!(p.left.position.z, 19.05);
                assert_eq!(p.left.position.y, 10. / 28.);
            }
            if a == 21 && tick == 108 {
                // The trailing foot is on tread four, the leading one
                // against the next riser, still on the same tread.
                assert_eq!(p.left.position.y, 20. / 28.);
                assert_eq!(p.right.position.y, 20. / 28.);
            }
            // 1/30 m per tick, five steps in 36 ticks.
            let k = tick * 5 / 36;
            let t = f64::from(tick * 5 % 36) / 36.;
            for (i, foot) in [p.left, p.right].iter().enumerate() {
                let v = foot.position;
                let stance = i == (k % 2) as usize;
                assert_eq!(foot.planted, stance || t == 0., "tick {tick}");
                let arc = if stance { 0. } else { 0.28 * t * (1. - t) };
                assert!((v.y - height(v.z) - arc).abs() < 1e-12, "{tick}: {v}");
                if stance {
                    for z in [v.z - 0.045, v.z + 0.045] {
                        assert!((v.y - height(z)).abs() < 1e-12, "{tick}: {v}");
                    }
                    let bits = v.to_array().map(f64::to_bits);
                    if let Some(old) = last[i] {
                        assert_eq!(old, bits);
                    }
                    last[i] = Some(bits);
                } else {
                    last[i] = None;
                }
            }
            step(&mut s, 1);
        }
    }
}

#[test]
fn pose_uses_the_walk_surface_at_exact_non_dyadic_risers() {
    // Down/up stance anchors: 6.36/2.52 m on riser 8, 3.72/5.16 m on riser 4.
    for (edge, z, down, up) in [(0.1, 4.1, 188, 74), (0.3, 2.3, 108, 153)] {
        let mut s = Session::default();
        send(
            &mut s,
            json!({"op":"map","plan":{"sites":{},"terrace":{"edge_z":edge,"stair_x":0,"steps":10}}}),
        );
        let y = send(&mut s, json!({"op":"surface","at":[0,z]}))["elevation"]
            .as_f64()
            .unwrap();
        let (a, b) = (edge - 1., edge + 6.);
        for (start, end, tick) in [(a, b, down), (b, a, up)] {
            send(&mut s, trip(json!({"points":[[0,start],[0,end]]}), 0.6));
            step(&mut s, tick);
            let p = pose(&mut s, 0);
            let foot = if z == 4.1 { p.left } else { p.right };
            assert!(foot.planted);
            assert_eq!(foot.position.y, y);
            assert!((foot.position.z - (z + 0.05)).abs() < 1e-12);
        }
    }
}

fn stair_span(depth: f64, height: f64) -> Session {
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"map","plan":{"sites":{},"spans":{"s":{
            "center":[0,0],"size":[16,depth],"height":height,
            "clear_height":3.25,"opening_width":3,"stair_x":-6
        }}}}),
    );
    s
}

fn check_support(s: &mut Session, p: DVec3) {
    let surface = send(s, json!({"op":"surface","at":[p.x,p.z]}));
    assert_eq!(
        p.y.to_bits(),
        surface["elevation"].as_f64().unwrap().to_bits(),
        "{p}"
    );
}

#[test]
fn pose_never_drops_between_fractional_treads() {
    let mut terrace = Session::default();
    send(
        &mut terrace,
        json!({"op":"map","plan":{"sites":{},"terrace":{
            "edge_z":0.001,"stair_x":0,"steps":10
        }}}),
    );
    for (mut s, x, top, bottom, riser, down) in [
        (terrace, 0., -0.999, 6.001, 4.001, 188),
        (stair_span(6.002, 5.), -6., 2.001, 18.001, 16.001, 555),
    ] {
        for (start, end, tick) in [(bottom, top, 72), (top, bottom, down)] {
            send(&mut s, trip(json!({"points":[[x,start],[x,end]]}), 0.6));
            step(&mut s, tick);
            let p = pose(&mut s, 0);
            let foot = if tick == 555 { p.right } else { p.left };
            assert!(foot.planted);
            check_support(&mut s, foot.position);
            // A shared gap in both queries would also agree, at ground height.
            assert!((foot.position.z - (riser + 0.05)).abs() < 1e-12);
            assert!(foot.position.y > 0. && foot.position.y < 0.4);
        }
    }
}

#[test]
fn pose_top_tread_matches_the_exact_deck_height() {
    let mut checked = 0;
    for cm in 350..=800 {
        let height = f64::from(cm) / 100.;
        let steps = (height / 0.18).ceil();
        if height / steps * steps == height {
            continue;
        }
        let mut s = stair_span(12., height);
        let bottom = 7. + 0.5 * steps;
        send(
            &mut s,
            trip(json!({"points":[[-6,4.92],[-6,5],[-6,bottom]]}), 0.6),
        );
        step(&mut s, 30);
        let foot = pose(&mut s, 0).left;
        assert!(foot.planted);
        assert_eq!(foot.position.z, 6.);
        assert_eq!(foot.position.y.to_bits(), height.to_bits(), "{height}");
        check_support(&mut s, foot.position);
        checked += 1;
    }
    assert_eq!(checked, 51);
}

#[test]
fn pose_samples_each_boot_on_its_own_relief_facet() {
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"relief","plan":{"seed":73,"peak":2,"half_pass":10}}),
    );
    send(&mut s, trip(json!({"points":[[14,1.3],[19,1.3]]}), 0.6));
    for tick in 0..155 {
        let p = pose(&mut s, 0);
        let t = f64::from(tick * 5 % 36) / 36.;
        for f in [p.left, p.right] {
            let v = f.position;
            let x = v.x.floor();
            let y = |dx, dz| s.world.surface([x + dx, 1. + dz].into()).0;
            let (u, w) = (v.x - x, v.z - 1.);
            let slope = if u > w {
                y(1., 0.) * (u - w)
            } else {
                y(0., 1.) * (w - u)
            };
            let plane = y(0., 0.) * (1. - u.max(w)) + slope + y(1., 1.) * u.min(w);
            let lift = if f.planted { 0. } else { 0.28 * t * (1. - t) };
            assert!((v.y - plane - lift).abs() < 1e-12, "{tick}: {v}");
        }
        step(&mut s, 1);
    }
}

#[test]
fn pose_clamps_to_the_walkable_leg_and_settles_at_rest() {
    let mut s = Session::default();
    reject(&mut s, json!({"op":"pose","id":0}), "start");
    send(&mut s, trip(json!({"points":[[0,0],[0.29,0]]}), 0.6));
    reject(&mut s, json!({"op":"pose","id":1}), "solo");
    let start = pose(&mut s, 0);
    assert_eq!(start.right.position.x, 0.);
    assert_eq!(start.left.position.x, 0.12);
    step(&mut s, 8);
    let last = pose(&mut s, 0);
    assert!(last.right.planted && !last.left.planted);
    assert_eq!(last.right.position.x, 0.29);
    step(&mut s, 1);
    let end = pose(&mut s, 0);
    assert!(end.right.planted && end.left.planted);
    assert_eq!(end.right.position, last.right.position);
    assert_eq!(end.position.unwrap().x, 0.29);
    send(
        &mut s,
        json!({"op":"relief","plan":{"seed":73,"peak":14,"half_pass":10}}),
    );
    send(&mut s, trip(json!({"points":[[14,1.3],[19,1.3]]}), 0.6));
    step(&mut s, 60);
    assert_eq!(s.motion().unwrap().distance, 0.);
    let p = pose(&mut s, 0);
    assert!(p.left.planted && p.right.planted);
    assert_eq!([p.left.position.x, p.right.position.x], [14.; 2]);
}
