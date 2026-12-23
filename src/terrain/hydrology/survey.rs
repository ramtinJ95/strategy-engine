//! Keep the selection paired across solver revisions.
use super::tests::lattice_height;
use super::*;
use std::collections::{HashSet, VecDeque};

fn plan(at: [i32; 2], release_lps: u32, runoff_mm_day: u16) -> Hydrology {
    Hydrology {
        spillway: Spillway {
            id: 1,
            at,
            release_lps,
        },
        water: super::WaterInput::Runoff(runoff_mm_day),
        paint: Default::default(),
    }
}

#[test]
fn outlet_disk_includes_the_frame_and_stops_at_five_metres() {
    let relief = crate::Relief {
        age: 0.,
        side: 96,
        seed: 12,
        half_pass: 10,
        peak: 14.,
    };
    let land = relief.bake().unwrap();
    let height = lattice_height(&land);
    // A straight final reach ending at (44,0). At the frame x=48,
    // 4² + 3² = 5²: the disk includes exactly z=-3..3, not +/-4.
    let course = [32., 36., 40., 44.].map(|x| Station {
        at: DVec2::new(x, 0.),
        head: 0.,
        q: 1450.,
    });
    let frame = std::cell::RefCell::new(HashSet::new());
    let probe = |p: DVec2| {
        if p.x == 48. {
            frame.borrow_mut().insert(p.y as i32);
        }
        height(p)
    };
    River::fit(
        course.to_vec(),
        12,
        probe,
        1.8,
        false,
        Outlet::Channel(2.5),
        &mut Work::new(48),
    )
    .unwrap();
    assert_eq!(frame.into_inner(), HashSet::from([-3, -2, -1, 0, 1, 2, 3]));
}

#[test]
fn outer_stations_leave_room_for_the_entire_rim_stencil() {
    let relief = crate::Relief {
        age: 0.,
        side: 96,
        seed: 12,
        half_pass: 10,
        peak: 14.,
    };
    let land = relief.bake().unwrap();
    let height = lattice_height(&land);
    let graph = relief.drainage(|p| height(p) as f32);
    let spring = plan([24, -16], 1450, 20);
    let course = graph.course(spring, &height).unwrap();
    assert_eq!(course.last().unwrap().at, DVec2::new(44., 0.));
    let mut river = graph.river(spring, 12, height).unwrap();
    // The rim search reads the square, not the outlet disk. Force it
    // even when a successful profile doesn't need to move the stations.
    let mut corners = HashSet::new();
    for station in &river.path {
        let p = station.at.round();
        assert!(
            p.abs().max_element() <= 48. - 4.,
            "station at {}",
            station.at
        );
        for dx in [-4, 4] {
            for dz in [-4, 4] {
                corners.insert(p.as_ivec2() + IVec2::new(dx, dz));
            }
        }
    }
    assert!(corners.contains(&IVec2::new(48, 4)));
    let missing = std::cell::RefCell::new(corners);
    River::avoid_rims(&mut river.path, &|p| {
        missing.borrow_mut().remove(&p.as_ivec2());
        height(p)
    });
    assert!(missing.borrow().is_empty(), "{missing:?}");
}

#[test]
fn outer_flank_fits_only_sample_the_dry_lattice() {
    // Previously out-of-bounds courses from the 0..200 seed sweep.
    for (side, at, seeds) in [
        (
            96,
            [24, -16],
            &[
                2, 5, 6, 7, 9, 12, 14, 19, 20, 22, 24, 27, 30, 33, 34, 35, 38, 40, 42, 53, 63, 70,
                72, 73,
            ][..],
        ),
        (192, [48, -32], &[64, 75, 84, 100, 162, 177]),
        (384, [28, 132], &[156]),
    ] {
        for &seed in seeds {
            let relief = crate::Relief {
                age: 0.,
                side,
                seed,
                half_pass: 10,
                peak: 14.,
            };
            let land = relief.bake().unwrap();
            let height = lattice_height(&land);
            let graph = relief.drainage(|p| height(p) as f32);
            match graph.river(plan(at, 1450, 20), seed, height) {
                Ok(river) => {
                    for station in &river.path {
                        assert!(
                            station.at.round().abs().max_element() <= f64::from(side) / 2. - 4.,
                            "{relief:?}: rim stencil at {}",
                            station.at
                        );
                    }
                    assert_eq!(
                        river.path.last().unwrap().at.abs().max_element(),
                        f64::from(side) / 2. - 4.
                    );
                    super::tests::Coverage::default().check(&river, &land);
                }
                Err(e) => assert!(
                    e.ends_with("no low terminal basin fits on the outer flank"),
                    "{relief:?}: {e}"
                ),
            }
        }
    }
}

#[test]
fn final_throat_refits_share_one_profile_and_leave_room_for_the_edit() {
    // The eighth profile hits the positive-capacity bound on 102 and
    // the starting-speed bound on 38. Both keep every receiver.
    for (seed, at, expected) in [
        (102, [-72, 20], [8, 32383, 3917, 77733, 12820, 24398]),
        (38, [72, 40], [8, 42470, 6434, 98236, 17094, 44854]),
    ] {
        let land = highlands(192, seed);
        let height = lattice_height(&land);
        let graph = land.plan.drainage(|p| height(p) as f32);
        let course = graph.course(plan(at, 1450, 20), &height).unwrap();
        let end = course.last().unwrap().at;
        let mut work = Work::new(graph.half);
        let river = graph
            .fit_course(course.clone(), 1450, seed, height, &mut work)
            .unwrap();
        assert_eq!(charges(&work), expected);
        assert_eq!(river.path.last().unwrap().at, end);
        assert!(measured_lake(&river, &land).is_empty());
        super::tests::Coverage::default().check(&river, &land);
        assert!(check_flux(&river, &land).0 > 200);

        // One visit short inside the refit: don't hide exhaustion behind
        // the first throat refusal or grant a fresh profile allowance.
        let mut short = Work::new(graph.half);
        short.total_visits = 6912 * 192 - expected[3] + 1;
        assert_eq!(
            graph
                .fit_course(course, 1450, seed, height, &mut short)
                .err()
                .as_deref(),
            Some(EXHAUSTED)
        );
        assert_eq!(short.attempts, 8);
        if seed == 38 {
            let high = graph.river(plan(at, 8000, 20), seed, height).unwrap();
            assert!(measured_lake(&high, &land).is_empty());
            super::tests::Coverage::default().check(&high, &land);
            assert_eq!(check_flux(&high, &land).0, 253);
        }
    }
}

#[test]
fn final_throat_opposed_transport_has_no_retry_site() {
    // Use the real eighth candidate of 192/38, before deepening. Force
    // counterflow on one side of the spring, without changing its bed,
    // stations, moving mask or discharge. Transport must distinguish a
    // negative net area from too little positive-direction capacity.
    let land = highlands(192, 38);
    let height = lattice_height(&land);
    let graph = land.plan.drainage(|p| height(p) as f32);
    let course = graph.course(plan([72, 40], 1450, 20), &height).unwrap();
    let mut work = Work::new(graph.half);
    let mut river = River::fit(
        course,
        38,
        height,
        2.4,
        false,
        Outlet::Channel(2.5),
        &mut work,
    )
    .unwrap();
    let mut channel = river
        .contain(height, graph.half, graph.pass, Bed::Channel, &mut work)
        .unwrap()
        .unwrap();
    for flow in &mut channel {
        if flow.key.0 <= 40 {
            flow.axis = -flow.axis;
        }
    }
    let error = river.transport(graph.half, channel, &mut work).unwrap_err();
    assert_eq!(
        error.reason,
        "spillway cannot sustain a descending channel: opposed section near [72.00,40.00]"
    );
    assert_eq!(error.throat, None);
}

#[test]
fn final_throat_measures_the_bonus_and_its_reach_on_the_finished_bed() {
    let land = highlands(192, 102);
    let height = lattice_height(&land);
    let graph = land.plan.drainage(|p| height(p) as f32);
    let spring = plan([-72, 20], 1450, 20);
    let course = graph.course(spring, &height).unwrap();
    let mut work = Work::new(graph.half);
    let mut before = River::fit(
        course,
        102,
        height,
        2.4,
        false,
        Outlet::Channel(2.5),
        &mut work,
    )
    .unwrap();
    let error = before
        .complete(&height, graph.half, graph.pass, Bed::Channel, &mut work)
        .unwrap_err();
    assert_eq!(error.throat, Some(DVec2::new(-75., 23.)));
    let after = graph.river(spring, 102, height).unwrap();
    let extra = |x, z| f64::from(before.corridor[&(z, x)].0) - f64::from(after.corridor[&(z, x)].0);
    // These three thread vertices accept the entire target. At sqrt(8)
    // metres the cubic taper leaves 0.04142136 m; sqrt(18) is outside.
    assert!((extra(-75, 23) - 0.20).abs() < 1e-6);
    assert!((extra(-73, 21) - 0.04142136).abs() < 1e-6);
    assert_eq!(extra(-72, 20), 0.);
    // The bonus also receives the ordinary cross-channel taper here.
    assert!((extra(-73, 20) - 0.00463343).abs() < 1e-6);
}

#[test]
fn winding_cannot_cost_a_proven_lake_its_high_release() {
    // The bent reference here fits, but its wider bed spills over the bank.
    let relief = crate::Relief {
        age: 0.,
        side: 384,
        seed: 2618,
        peak: 8.,
        half_pass: 6,
    };
    let land = relief.bake().unwrap();
    let height = lattice_height(&land);
    let graph = relief.drainage(|p| height(p) as f32);
    let solve = |q| {
        graph
            .river(plan([-24, 112], q, 20), relief.seed, height)
            .unwrap()
    };
    let reference = solve(1450);
    let lake = measured_lake(&reference, &land);
    assert!(!lake.is_empty());
    let high = solve(8000);
    assert!(reference.stations().eq(high.stations()));
    assert_eq!(measured_lake(&high, &land), lake);
    check_flux(&high, &land);
}

#[test]
fn final_throat_low_flow_uses_the_width_of_the_actual_bed() {
    for (side, seed, at, reuse, sections) in [
        (192, 20, [68, -4], true, 797),
        (384, 124, [-52, 28], true, 1533),
        (384, 43, [64, 20], false, 1053),
    ] {
        let land = highlands(side, seed);
        let height = lattice_height(&land);
        let graph = land.plan.drainage(|p| height(p) as f32);
        let reference = graph.river(plan(at, 1450, 20), seed, height).unwrap();
        let low = graph.river(plan(at, 50, 20), seed, height).unwrap();
        let mut coverage = super::tests::Coverage::default();
        coverage.check(&reference, &land);
        assert_eq!(check_flux(&reference, &land).0, sections);
        assert!((50.0..51.).contains(&low.path[0].q));
        assert_eq!(check_flux(&low, &land).0, sections);
        let same_bed = reference.corridor.len() == low.corridor.len()
            && reference.corridor.iter().all(|(k, &(bed, w))| {
                low.corridor
                    .get(k)
                    .is_some_and(|&(y, v)| (y, v.depth) == (bed, w.depth))
            });
        assert_eq!(same_bed, reuse);
        if reuse {
            // Coverage independently reconstructed the reference support.
            // Repricing changes magnitudes, not that mask or its directions.
            for (key, (_, w)) in &reference.corridor {
                let v = low.corridor[key].1.current;
                assert_eq!(v == Vec2::ZERO, w.current == Vec2::ZERO, "{key:?}");
                assert!(v.length() < 5.);
                if v != Vec2::ZERO {
                    assert!(v.as_dvec2().angle_to(w.current.as_dvec2()).abs() < 1e-6);
                }
            }
        } else {
            coverage.check(&low, &land);
        }
    }
}

#[test]
fn final_throat_does_not_replace_an_earlier_success_or_retry_an_edit() {
    // At 8,000 the later release-only cuts hit the speed bound on
    // attempt eight, but the unmodified ninth attempt already works.
    let land = highlands(96, 1);
    let height = lattice_height(&land);
    let graph = land.plan.drainage(|p| height(p) as f32);
    let course = graph.course(plan([-24, -20], 8000, 20), &height).unwrap();
    let mut work = Work::new(graph.half);
    let high = graph
        .fit_course(course, 8000, 1, height, &mut work)
        .unwrap();
    assert_eq!(charges(&work), [9, 15247, 5549, 41714, 14497, 14424]);
    check_flux(&high, &land);

    // Keep an accepted near-limit solution, not a post-solve speed cap.
    let land = highlands(192, 150);
    let height = lattice_height(&land);
    let graph = land.plan.drainage(|p| height(p) as f32);
    let river = graph.river(plan([-52, 56], 1450, 20), 150, height).unwrap();
    let peak = river
        .corridor
        .values()
        .map(|(_, w)| w.current.length())
        .fold(0., f32::max);
    assert!((4.99999..5.).contains(&peak), "{peak}");
    check_flux(&river, &land);

    // 44 has tight earlier sections but no eligible final throat.
    let land = highlands(192, 44);
    let height = lattice_height(&land);
    let graph = land.plan.drainage(|p| height(p) as f32);
    assert_eq!(
        graph
            .river(plan([-40, -36], 1450, 20), 44, height)
            .err()
            .as_deref(),
        Some(
            "spillway cannot sustain a descending channel: uncontained section after bank restoration near [-41,-31]"
        )
    );
}

#[test]
fn near_limit_flanks_keep_their_full_work_and_diagnosis() {
    for (seed, peak, half_pass, at, runoff, expected, reason) in [
        (
            5271,
            8.,
            7,
            [-148, 172],
            100,
            [9, 333272, 39423, 2296409, 215492, 1524539],
            "release flux did not converge at [-147.50,171.50]",
        ),
        (
            7022,
            6.,
            11,
            [56, -124],
            20,
            [9, 318714, 66262, 1200877, 488480, 214532],
            "invalid spillway stage near [52,-124]",
        ),
    ] {
        let land = crate::Relief {
            age: 0.,
            side: 384,
            seed,
            peak,
            half_pass,
        }
        .bake()
        .unwrap();
        let height = lattice_height(&land);
        let graph = land.plan.drainage(|p| height(p) as f32);
        let route = graph.course(plan(at, 8000, runoff), &height).unwrap();
        let mut work = Work::new(graph.half);
        let result = graph.fit_course(route, 8000, seed, height, &mut work);
        assert_eq!(
            result.err().unwrap(),
            format!("spillway cannot sustain a descending channel: {reason}")
        );
        assert_eq!(charges(&work), expected);
    }
}

#[test]
fn complete_reaches_and_actual_basin_floors() {
    for (side, seed, at, half_pass, peak, release, runoff) in [
        (384, 101, [108, 112], 10, 14., 1450, 20),
        (384, 103, [88, 20], 10, 14., 1450, 20),
        (96, 3, [24, -16], 10, 14., 1450, 20),
        (192, 22, [-48, 24], 10, 14., 1450, 20),
        (192, 22, [-48, 24], 10, 14., 1500, 20),
        (96, 124, [20, 16], 6, 16., 8000, 100),
        (96, 7, [24, -24], 10, 14., 8000, 100),
        (192, 7, [56, 32], 10, 14., 8000, 100),
        (192, 36, [24, -8], 10, 14., 8000, 0),
        (384, 120, [72, 12], 6, 12., 50, 0),
    ] {
        let relief = crate::Relief {
            age: 0.,
            side,
            seed,
            half_pass,
            peak,
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let graph = relief.drainage(|p| height(p) as f32);
        let h = plan(at, release, runoff);
        let route = graph.course(h, &height).unwrap();
        let r = graph
            .river(h, seed, height)
            .unwrap_or_else(|e| panic!("{relief:?}: {e}"));
        let end = r.path.last().unwrap();
        assert_eq!(end.at, route.last().unwrap().at);
        assert!(end.at.abs().max_element() >= f64::from(relief.half() - 12));
        assert_eq!(end.q, route.last().unwrap().q);
        assert!(
            r.path
                .windows(2)
                .all(|p| p[1].head <= p[0].head && p[1].q >= p[0].q)
        );
        let (length, area) = describe(&r);
        let pools = lakes(&r, &land);
        println!("{side}/{seed} {release}: {length} m, {area} wet vertices, {pools:?}");
        if matches!(seed, 101 | 103 | 36) {
            assert!(
                pools
                    .iter()
                    .any(|&(area, depth, _)| area >= 50 && depth > 0.5)
            );
        }
        let min = match seed {
            101 => 400,
            103 => 240,
            3 => 35,
            22 => 65,
            _ => 0,
        };
        assert!(length >= min);
        super::tests::Coverage::default().check(&r, &land);
    }
}

#[test]
fn release_change_cannot_drain_a_lake() {
    let relief = crate::Relief {
        age: 0.,
        side: 384,
        seed: 63,
        half_pass: 10,
        peak: 14.,
    };
    let land = relief.bake().unwrap();
    let height = lattice_height(&land);
    let graph = relief.drainage(|p| height(p) as f32);
    let pair = [1450, 1500].map(|release| {
        let r = graph
            .river(plan([28, 132], release, 20), 63, height)
            .unwrap();
        assert!(lakes(&r, &land).iter().any(|&(area, _, _)| area > 1000));
        let sample = r.corridor[&(132, 28)].1;
        assert!(sample.discharge_lps >= release as f32);
        assert!(sample.current.length_squared() > 0.);
        describe(&r)
    });
    assert!(pair[0].0.abs_diff(pair[1].0) < 10);
    assert!(pair[0].1.abs_diff(pair[1].1) < 50);
}

#[test]
fn level_bays_and_low_outfalls_or_a_specific_rejection() {
    for (side, seed, at, rejection) in [
        (384, 44, [132, 4], ""),
        (384, 44, [160, 44], ""),
        (384, 44, [88, 88], ""),
        (96, 10, [28, -8], "overlapping channel sections"),
        (192, 7, [68, 48], "overlapping channel sections"),
        (192, 131, [-40, 36], ""),
        (384, 33, [64, -20], "overlapping channel sections"),
        (384, 123, [-80, 60], ""),
        (384, 128, [64, -48], ""),
        (384, 145, [76, -56], ""),
        (96, 117, [-24, 4], "no low terminal basin"),
        (96, 0, [-28, 8], "bank too steep at the edge near [-46,-3]"),
        (
            96,
            138,
            [-24, -16],
            "bank too steep for corridor taper near [-34,-17]",
        ),
        (384, 2, [-172, -172], ""),
        (384, 27, [164, 12], ""),
        (192, 136, [-64, 44], ""),
    ] {
        let relief = crate::Relief {
            age: 0.,
            side,
            seed,
            half_pass: 10,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let graph = relief.drainage(|p| height(p) as f32);
        let result = graph.river(plan(at, 1450, 20), seed, height);
        if !rejection.is_empty() {
            let error = result.err().expect("unsafe course accepted");
            assert!(error.contains(rejection), "{error}");
            continue;
        }
        let river = result.unwrap();
        super::tests::Coverage::default().check(&river, &land);
        if seed == 131 {
            // Replay every formerly rejected channel in isolation.
            let route = graph.course(plan(at, 1450, 20), &height).unwrap();
            for (bend, cap, d, wander) in [
                (0., 1.8, 2.5, true),
                (0., 1.8, 2., true),
                (0.35, 1.8, 1.8, false),
                (0.65, 1.3, 2.3, false),
                (0., 1.75, 3.1, false),
                (0., 2.4, 2.5, false),
            ] {
                let mut raw = route.clone();
                for j in 1..route.len() - 1 {
                    raw[j].at = route[j]
                        .at
                        .lerp((route[j - 1].at + route[j + 1].at) / 2., bend);
                }
                let mut work = Work::new(graph.half);
                let mut river = River::fit(
                    raw,
                    seed,
                    height,
                    cap,
                    wander,
                    Outlet::Channel(d),
                    &mut work,
                )
                .unwrap();
                let error = river
                    .complete(&height, graph.half, graph.pass, Bed::Channel, &mut work)
                    .unwrap_err()
                    .reason;
                assert!(error.contains("overlapping channel sections"), "{error}");
            }
            // The previously overlapping drainage-only candidate must
            // not win. The shallow sill now passes all section checks.
            let pools = lakes(&river, &land);
            assert!(pools.iter().any(|&(n, _, _)| n >= 400));
        }
        if seed == 44 {
            for z in 134..=142 {
                let (bed, w) = river.corridor[&(z, 155)];
                assert!(w.depth > 0.);
                assert!((f64::from(bed) + f64::from(w.depth) - 0.911).abs() < TOLERANCE);
            }
        }
    }
}

// Independent quadrature: query the published lattice every 1 cm,
// from one clipped bank to the other, including any still lake water.
// Do not use the solver's weights, fitted areas, or speed estimates.
fn check_flux(r: &River, land: &crate::terrain::Field) -> (usize, usize, f64) {
    let side = usize::from(land.plan.side);
    let stride = side + 1;
    let origin = DVec2::splat(-f64::from(land.plan.half()));
    let mut bed = (0..stride * stride)
        .map(|i| land.grid.vertex(i).y)
        .collect::<Vec<_>>();
    let water = r.carve(origin, stride, &mut bed);
    let grid = crate::terrain::Lattice::with_water(origin, side, 0, bed, Some(water));
    let axis = |k: usize| {
        (r.path[(k + 1).min(r.path.len() - 1)].at - r.path[k.saturating_sub(1)].at).normalize()
    };
    let mut n = 0;
    let mut lake = 0;
    let mut hist = std::env::var_os("FLUX_HISTOGRAM").map(|_| [0usize; 10]);
    let mut worst: f64 = 0.;
    for (i, pair) in r.path.windows(2).enumerate() {
        for j in 0..8 {
            let t = f64::from(j) / 8.;
            let s = pair[0].between(pair[1], t);
            if s.at.distance(r.path.last().unwrap().at) < 6. {
                continue;
            }
            let tangent = axis(i).lerp(axis(i + 1), t).normalize();
            let mut flux = 0.;
            for sign in [-1., 1.] {
                // A midpoint can skip even a 5 mm wide dry spit.
                // Independently stop at the first dry grid crossing.
                let ray = tangent.perp() * sign;
                let mut bank = 9.;
                for (start, dir) in [
                    (s.at.x, ray.x),
                    (s.at.y, ray.y),
                    (s.at.x - s.at.y, ray.x - ray.y),
                ] {
                    if dir == 0. {
                        continue;
                    }
                    let mut line = if dir > 0. {
                        start.floor() + 1.
                    } else {
                        start.ceil() - 1.
                    };
                    while (line - start) / dir < bank {
                        let distance = (line - start) / dir;
                        if grid.water_at(s.at + ray * distance).depth <= 0. {
                            bank = distance;
                            break;
                        }
                        line += dir.signum();
                    }
                }
                for k in 0..900 {
                    if (f64::from(k) + 0.5) * 0.01 >= bank {
                        break;
                    }
                    let p = s.at + tangent.perp() * (sign * (f64::from(k) + 0.5) * 0.01);
                    let w = grid.water_at(p);
                    if w.depth <= 0. {
                        break;
                    }
                    flux += w.depth * w.current.dot(tangent) * 0.01;
                }
            }
            let error = (1000. * flux / s.q - 1.).abs();
            assert!(
                error <= 0.10,
                "{:?} at {:?}: flux {flux}, q {} L/s, error {error}",
                land.plan,
                s.at,
                s.q
            );
            n += 1;
            lake += usize::from(r.lakes[i] && pair[0].head == pair[1].head);
            worst = worst.max(error);
            if let Some(histogram) = hist.as_mut() {
                histogram[(error * 100.).floor().min(9.) as usize] += 1;
            }
        }
    }
    if let Some(hist) = hist {
        println!("FLUX {hist:?}");
    }
    (n, lake, worst)
}

fn measured_lake(r: &River, land: &crate::terrain::Field) -> BTreeMap<(i32, i32), u64> {
    let height = lattice_height(land);
    let mut points = BTreeMap::new();
    for (p, stage) in level_components(r) {
        if height(p.as_dvec2()) < stage {
            points.insert((p.y, p.x), stage.to_bits());
        }
    }
    let declared: BTreeMap<_, _> = r.footprint(&height).into_iter().collect();
    assert_eq!(points, declared, "{:?} {:?}", land.plan, r.path[0].at);
    let levels: HashSet<_> = points.values().copied().collect();
    for (s, &pool) in r.path.iter().zip(&r.lakes) {
        assert_eq!(
            pool,
            levels.contains(&s.head.to_bits()),
            "{:?} at {:?}",
            land.plan,
            s.at
        );
    }
    points
}

#[test]
fn discharge_sizes_channels_not_lake_levels() {
    for (seed, at) in [(101, [108, 112]), (63, [28, 132])] {
        let relief = crate::Relief {
            age: 0.,
            side: 384,
            seed,
            half_pass: 10,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let graph = relief.drainage(|p| height(p) as f32);
        let runs = [50, 1450, 8000].map(|release| {
            let river = graph.river(plan(at, release, 20), seed, height).unwrap();
            super::tests::Coverage::default().check(&river, &land);
            let pools = lakes(&river, &land);
            assert!(!pools.is_empty());
            let (n, lake, worst) = check_flux(&river, &land);
            assert!(lake > 0 && n > lake);
            println!("{seed} {release}: {n} sections ({lake} lake), max relative error {worst:.5}");
            let mut wet = 0;
            let mut current = 0f32;
            for (_, w) in river.corridor.values() {
                if w.depth > 0. {
                    wet += 1;
                    current = current.max(w.current.length());
                }
            }
            println!("{seed} {release}: {wet} wet, peak {current} m/s, {pools:?}");
            (river, wet)
        });
        for pair in runs.windows(2) {
            let [(a, n), (b, m)] = pair else {
                unreachable!()
            };
            assert!(m > n);
            assert_eq!(a.path.len(), b.path.len());
            assert!(a.path.iter().zip(&b.path).all(|(p, q)| p.head == q.head));
            assert!(a.path.iter().zip(&a.lakes).any(|(s, lake)| {
                let p = s.at.round().as_ivec2();
                let key = (p.y, p.x);
                !lake && b.corridor[&key].0 < a.corridor[&key].0 - 0.01
            }));
        }
    }
}

#[test]
fn nearby_springs_feed_the_same_basin() {
    for (side, seed, at) in [(192, 19, [-72, -52]), (384, 32, [-72, -56])] {
        let relief = crate::Relief {
            age: 0.,
            side,
            seed,
            half_pass: 10,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let graph = relief.drainage(|p| height(p) as f32);
        let pair = [at, [at[0] + 4, at[1]]].map(|p| {
            let r = graph.river(plan(p, 1450, 20), seed, height).unwrap();
            let pools = lakes(&r, &land);
            assert!(
                pools.iter().any(|p| p.0 > 1000),
                "{relief:?}, {p:?}: {pools:?}"
            );
            describe(&r)
        });
        assert!(pair[0].0.abs_diff(pair[1].0) < 30);
        assert!(pair[0].1.abs_diff(pair[1].1) < 100);
    }
}

// Count one square metre per submerged native lattice point on a
// level reach. Do not count the excavated channel as a natural basin.

// Independent of the native-ground flood and the profile's lake bits.
// Seed every level reach at the closest published wet vertices. A
// shoal can separate bodies: only shared edges on the same water
// plane carry a level away from the thread.
pub(super) fn level_components(r: &River) -> HashMap<IVec2, f64> {
    let mut levels = HashMap::new();
    let mut queue = VecDeque::new();
    for pair in r.path.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        if a.head != b.head {
            continue;
        }
        let lo = a.at.min(b.at).floor().as_ivec2();
        let hi = a.at.max(b.at).ceil().as_ivec2();
        for z in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let p = IVec2::new(x, z);
                let d = b.at - a.at;
                let t = ((p.as_dvec2() - a.at).dot(d) / d.length_squared()).clamp(0., 1.);
                if p.as_dvec2().distance(a.at + t * d) <= bank::CORE {
                    queue.push_back((p, a.head));
                }
            }
        }
    }
    while let Some((p, head)) = queue.pop_front() {
        if !levels.contains_key(&p)
            && let Some(&(bed, w)) = r.corridor.get(&(p.y, p.x))
            && w.depth > 0.
            && (f64::from(bed) + f64::from(w.depth) - head).abs() <= TOLERANCE
        {
            levels.insert(p, head);
            for d in [IVec2::X, IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y] {
                queue.push_back((p + d, head));
            }
        }
    }
    // At a bend a nearest-point projection can land exactly on
    // the end of a slope. Attribute the published head to that
    // station even when there is no horizontal segment to seed.
    for (&(z, x), &(bed, w)) in &r.corridor {
        if w.depth <= 0. {
            continue;
        }
        let y = f64::from(bed) + f64::from(w.depth);
        if let Some(s) = r.path.iter().find(|s| (s.head - y).abs() <= TOLERANCE) {
            levels.entry(IVec2::new(x, z)).or_insert(s.head);
        }
    }
    levels
}

fn lakes(r: &River, land: &crate::terrain::Field) -> Vec<(u32, f32, f32)> {
    let height = lattice_height(land);
    let mut pools = BTreeMap::<u64, (u32, f32, f32)>::new();
    for (p, stage) in level_components(r) {
        let delta = stage - height(p.as_dvec2());
        if delta > 0. {
            let (area, depth, natural) = pools.entry(stage.to_bits()).or_default();
            *area += 1;
            *depth = depth.max(r.corridor[&(p.y, p.x)].1.depth);
            *natural = natural.max(delta as f32);
        }
    }
    pools.into_values().collect()
}

// Shared-edge wet geodesic from source; crossing a lake may bypass
// bends or reach a more distant shore than the receiver course.
fn describe(r: &River) -> (u32, usize) {
    let mut wet: HashSet<_> = r
        .corridor
        .iter()
        .filter(|(_, (_, w))| w.depth > 0.)
        .map(|(&(z, x), _)| IVec2::new(x, z))
        .collect();
    let area = wet.len();
    let mut queue = VecDeque::from([(r.path[0].at.as_ivec2(), 0)]);
    let mut farthest = 0;
    while let Some((at, d)) = queue.pop_front() {
        if wet.remove(&at) {
            farthest = d;
            queue.extend(neighbours(at).take(4).map(|p| (p, d + 1)));
        }
    }
    assert!(wet.is_empty());
    (farthest, area)
}

const STRESS: &[(u16, u32, [i32; 2])] = &[
    (96, 126, [-28, -12]),
    (96, 12, [-28, -4]),
    (192, 135, [72, -4]),
    (192, 160, [-44, -36]),
    (192, 25, [76, -8]),
    (192, 57, [56, 16]),
    (384, 19, [116, 128]),
    (384, 36, [116, 128]),
    (384, 36, [-52, -132]),
    (384, 107, [164, -140]),
    (384, 110, [140, 20]),
    (384, 123, [-80, 60]),
    (384, 101, [136, 132]),
    (384, 103, [104, 100]),
];

// Pin the ceilings independently of Work's admission checks. Include
// rejected profiles and charge the initial route to the first one.
fn check_work(work: &Work) {
    assert!(work.attempts <= 9);
    assert!(work.floods < 2048 * work.side, "{work:?}");
    assert!(work.relaxations < 768 * work.side, "{work:?}");
    assert!(work.total_visits < 6912 * work.side, "{work:?}");
    assert!(work.total_cones < 1408 * work.side, "{work:?}");
}

#[test]
fn bound_profile_peaks_and_whole_solve_including_rejected_spills() {
    for &(side, seed, at) in STRESS {
        let relief = crate::Relief {
            age: 0.,
            side,
            seed,
            peak: 14.,
            half_pass: 10,
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let graph = relief.drainage(|p| height(p) as f32);
        let route = graph.course(plan(at, 1450, 20), &height).unwrap();
        let mut work = Work::new(graph.half);
        let result = graph.fit_course(route, 1450, seed, height, &mut work);
        println!("{seed} {at:?} {work:?}");
        assert_ne!(result.err().as_deref(), Some(EXHAUSTED));
        assert!(work.attempts > 0);
        check_work(&work);
    }
}

// Check the totals recorded before the solve guards (3d728fa), including
// the last failed attempts needed to return the actual diagnosis.
#[test]
fn long_flank_profiles_keep_their_water_or_diagnosis() {
    let flank = (1083, 12., 4, [148, -128]);
    let bend = (1017, 12., 4, [-144, 40]);
    let near = (1017, 12., 4, [-136, 32]);
    let bank = (811, 14., 10, [-60, -168]);
    let fall = (1152, 10., 4, [-128, -36]);
    let gap = (2490, 12., 6, [132, -100]);
    let flux = Some("release flux did not converge at [-152.50,48.50]");
    let lip = Some("uncontained section after bank restoration near [-64,-172]");
    let slope = Some("excessive cross-channel fall near [-145,-36]");
    let split = Some("unconnected channel sections near [133,-118]");
    for ((seed, peak, half_pass, at), q, runoff, visits, relaxations, reason) in [
        (flank, 50, 20, 2_048_679, 143_477, None),
        (flank, 1450, 20, 1_654_038, 122_768, None),
        (flank, 8000, 20, 2_117_344, 182_276, None),
        (flank, 8000, 100, 2_117_470, 182_340, None),
        (bend, 1450, 20, 1_638_237, 188_078, flux),
        (bend, 8000, 100, 1_639_485, 188_022, flux),
        (near, 8000, 100, 1_557_194, 175_460, None),
        (bank, 8000, 100, 1_279_336, 334_075, lip),
        (fall, 8000, 100, 796_671, 378_105, slope),
        (gap, 8000, 100, 1_037_189, 424_762, split),
    ] {
        let relief = crate::Relief {
            age: 0.,
            side: 384,
            seed,
            peak,
            half_pass,
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let graph = relief.drainage(|p| height(p) as f32);
        let route = graph.course(plan(at, q, runoff), &height).unwrap();
        let mut work = Work::new(graph.half);
        let fit = graph.fit_course(route, q, seed, height, &mut work);
        if let Some(reason) = reason {
            assert_eq!(
                fit.err().unwrap(),
                format!("spillway cannot sustain a descending channel: {reason}")
            );
        } else {
            let river = fit.unwrap();
            super::tests::Coverage::default().check(&river, &land);
            check_flux(&river, &land);
            if seed == 1083 && q == 1450 {
                assert_eq!(describe(&river).0, 409);
            }
        }
        check_work(&work);
        assert_eq!(
            (work.total_visits, work.total_cones),
            (visits, relaxations),
            "{seed}/{q}/{runoff}"
        );
    }
}

#[test]
fn profile_reset_does_not_replenish_the_solve_budget() {
    let mut budget = Work::new(48);
    for _ in 0..9 {
        budget.attempt().unwrap();
    }
    assert_eq!(budget.attempt().unwrap_err(), EXHAUSTED);
    for _ in 0..2048 * 96 {
        budget.flood().unwrap();
    }
    assert_eq!(budget.flood().unwrap_err(), EXHAUSTED);
    for _ in 0..768 * 96 {
        budget.relax().unwrap();
    }
    assert_eq!(budget.relax().unwrap_err(), EXHAUSTED);

    let mut budget = Work::new(48);
    for _ in 0..4 {
        budget.attempt().unwrap();
        budget.walk(1728 * 96).unwrap();
        for _ in 0..352 * 96 {
            budget.relax().unwrap();
        }
    }
    budget.attempt().unwrap();
    assert_eq!(budget.flood().unwrap_err(), EXHAUSTED);
    assert_eq!(budget.relax().unwrap_err(), EXHAUSTED);
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "384 m repeated spills, including slow attempts from the paired sweep"]
fn benchmark_spills() {
    for (seed, at) in [
        (73, [48, -40]),
        (36, [116, 128]),
        (19, [116, 128]),
        (107, [164, -140]),
        (110, [140, 20]),
        (123, [-80, 60]),
        (101, [136, 132]),
        (103, [104, 100]),
        (13, [-160, -44]),
        (36, [-52, -132]),
        (53, [132, 92]),
        (23, [156, 48]),
    ] {
        let relief = crate::Relief {
            side: 384,
            seed,
            half_pass: 10,
            peak: 14.,
            age: 0.,
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let now = std::time::Instant::now();
        let graph = relief.drainage(|p| height(p) as f32);
        let solve = now.elapsed();
        let mut times = Vec::new();
        let mut accepted = false;
        for _ in 0..21 {
            let begin = std::time::Instant::now();
            let r = std::hint::black_box(graph.river(plan(at, 1450, 20), seed, height));
            times.push(begin.elapsed());
            accepted = r.is_ok();
        }
        let cold = solve + times.remove(0);
        times.sort();
        println!(
            "{seed} {at:?} accepted={accepted} cold={cold:?} warm median={:?} p95={:?} max={:?}",
            times[9], times[18], times[19]
        );
    }
}

pub(super) fn sites(
    graph: &Drainage,
    land: &crate::terrain::Field,
) -> impl Iterator<Item = IVec2> + use<> {
    let height = lattice_height(land);
    let candidates: Vec<_> = (0..graph.nodes.len())
        .map(|i| graph.point(i as u32))
        .filter(|p| {
            p.abs().max_element() <= f64::from(land.plan.half() - 20)
                && p.x.abs() >= 24.
                && height(*p) >= 4.
        })
        .collect();
    let n = candidates.len().min(8);
    let seed = land.plan.seed as usize;
    (0..n).map(move |j| candidates[(j * candidates.len() + seed % candidates.len()) / n].as_ivec2())
}

fn charges(work: &Work) -> [usize; 6] {
    check_work(work);
    [
        work.attempts,
        work.floods,
        work.relaxations,
        work.total_visits,
        work.total_cones,
        work.samples,
    ]
}

#[test]
#[ignore = "paired length, discharge, timing and divide survey"]
fn river_lengths() {
    let moves = std::env::var_os("MOVES").is_some();
    for side in [96, 192, 384] {
        for seed in (0..64).chain(100..164) {
            let relief = crate::Relief {
                age: 0.,
                side,
                seed,
                half_pass: 10,
                peak: 14.,
            };
            let land = relief.bake().unwrap();
            let height = lattice_height(&land);
            let graph = relief.drainage(|p| height(p) as f32);
            for (j, p) in sites(&graph, &land).enumerate() {
                for (test, delta) in [
                    IVec2::ZERO,
                    IVec2::ZERO,
                    IVec2::ZERO,
                    IVec2::X,
                    IVec2::Y,
                    IVec2::NEG_X,
                    IVec2::NEG_Y,
                ]
                .into_iter()
                .enumerate()
                {
                    if test > 0 && !moves {
                        break;
                    }
                    let at = p + delta * 4;
                    if at.x.abs() < 22 {
                        continue;
                    }
                    let h = plan(
                        at.to_array(),
                        if test == 1 { 1500 } else { 1450 },
                        if test == 2 { 21 } else { 20 },
                    );
                    let path: Vec<_> = graph
                        .course(h, &height)
                        .into_iter()
                        .flatten()
                        .map(|s| {
                            (s.at.y as i32 + graph.half) / STEP * graph.stride
                                + (s.at.x as i32 + graph.half) / STEP
                        })
                        .collect();
                    let time = std::time::Instant::now();
                    let mut work = Work::new(graph.half);
                    let result = graph.course(h, &height).and_then(|path| {
                        graph.fit_course(path, h.spillway.release_lps, seed, height, &mut work)
                    });
                    let micros = time.elapsed().as_micros();
                    let mut data = serde_json::json!({"key":[side,seed,j,test],"at":at.to_array(),"path":path,"us":micros});
                    data["work"] = serde_json::json!(charges(&work));
                    assert_ne!(result.as_ref().err().map(String::as_str), Some(EXHAUSTED));
                    match result {
                        Err(e) => data["error"] = e.into(),
                        Ok(r) => {
                            data["lakes"] = serde_json::json!(lakes(&r, &land));
                            let footprint = measured_lake(&r, &land);
                            if test == 0 && !footprint.is_empty() {
                                for release in [50, 8000] {
                                    let edit = plan(at.to_array(), release, 20);
                                    let result = graph.river(edit, seed, height);
                                    let error = match result {
                                        Ok(edited) => {
                                            assert_eq!(
                                                footprint,
                                                measured_lake(&edited, &land),
                                                "{relief:?}, {edit:?}"
                                            );
                                            None
                                        }
                                        Err(e) => {
                                            assert!(e.contains("release"), "{e}");
                                            Some(e)
                                        }
                                    };
                                    data[release.to_string()] = serde_json::json!(error);
                                }
                            }
                            if test == 0 {
                                data["flux"] = serde_json::json!(check_flux(&r, &land));
                            }
                            data["course"] = serde_json::json!(
                                r.path
                                    .windows(2)
                                    .map(|p| p[0].at.distance(p[1].at))
                                    .sum::<f64>()
                            );
                            let (length, area) = describe(&r);
                            let end = r.path.last().unwrap().at;
                            assert_eq!(graph.point(*path.last().unwrap() as u32), end);
                            let covered = path.len();
                            data["wet"] = serde_json::json!([length, area, covered]);
                        }
                    }
                    println!("ROW {data}");
                }
            }
        }
    }
}

// Exercise every accepted source, not only those with a flat reach.
// On the edit path the previous field and cached drainage really exist.
// Direct authoring starts again from the bare terrain.
#[test]
#[ignore = "paired direct and release edits across all accepted sources"]
fn release_matrix() {
    for side in [96, 192, 384] {
        for seed in (0..64).chain(100..164) {
            let relief = crate::Relief {
                age: 0.,
                side,
                seed,
                half_pass: 10,
                peak: 14.,
            };
            let land = relief.bake().unwrap();
            let height = lattice_height(&land);
            let graph = relief.drainage(|p| height(p) as f32);
            for (j, p) in sites(&graph, &land).enumerate() {
                let at = p.to_array();
                let mut world = crate::World::default();
                if world.set_terrain(relief, Some(plan(at, 1450, 20))).is_err() {
                    continue;
                }
                let base = graph.river(plan(at, 1450, 20), seed, height).unwrap();
                let native = measured_lake(&base, &land);
                for q in [50, 200, 800, 8000] {
                    let h = plan(at, q, 20);
                    let mut work = Work::new(graph.half);
                    let path = graph.course(h, &height).unwrap();
                    let fit = graph.fit_course(path, q, seed, height, &mut work);
                    let mut edit = world.clone();
                    let edited = edit.set_terrain(relief, Some(h));
                    let mut direct = crate::World::default();
                    let authored = direct.set_terrain(relief, Some(h));
                    assert_eq!(edited, authored, "{relief:?}, {h:?}");
                    assert_ne!(edited.as_ref().err().map(String::as_str), Some(EXHAUSTED));
                    if q < 1450 {
                        assert!(edited.is_ok(), "{relief:?}, {h:?}: {edited:?}");
                    }
                    assert_eq!(fit.as_ref().err(), edited.as_ref().err());
                    let flux = fit
                        .map(|river| {
                            assert_eq!(measured_lake(&river, &land), native);
                            check_flux(&river, &land)
                        })
                        .ok();
                    if edited.is_ok() {
                        let a = &edit.relief.as_ref().unwrap().grid;
                        let b = &direct.relief.as_ref().unwrap().grid;
                        assert!(
                            a.water == b.water
                                && (0..a.sample_count()).all(|i| a.vertex(i).y == b.vertex(i).y),
                            "{relief:?}, {h:?}"
                        );
                    }
                    println!(
                        "EDIT {}",
                        serde_json::json!({"key":[side,seed,j,q],"at":at,"error":edited.err(),"work":charges(&work),"flux":flux})
                    );
                }
            }
        }
    }
}

fn highlands(side: u16, seed: u32) -> crate::terrain::Field {
    crate::Relief {
        age: 0.,
        side,
        seed,
        half_pass: 10,
        peak: 14.,
    }
    .bake()
    .unwrap()
}

#[test]
fn keep_the_chute_not_the_tilted_hollow() {
    let land = highlands(96, 59);
    let height = lattice_height(&land);
    let g = land.plan.drainage(|p| height(p) as f32);
    let Err(e) = g.river(plan([-28, 4], 1450, 20), 59, height) else {
        panic!("uncontrolled native hollow at [-24,0]")
    };
    assert!(e.contains("uncontained section"), "{e}");
    let land = highlands(96, 120);
    let height = lattice_height(&land);
    let g = land.plan.drainage(|p| height(p) as f32);
    let r = g.river(plan([28, -24], 1450, 20), 120, height).unwrap();
    for key in [(-30, 29), (-31, 30)] {
        assert!(r.corridor[&key].1.current.length() > 0.);
    }
    super::tests::Coverage::default().check(&r, &land);
}

#[test]
fn passing_a_bend_never_reverses_or_clamps_the_current() {
    for (side, seed, at) in [
        (384, 8, [60, -88]),
        (192, 42, [32, 8]),
        (96, 133, [24, -12]),
    ] {
        let land = highlands(side, seed);
        let height = lattice_height(&land);
        let g = land.plan.drainage(|p| height(p) as f32);
        let r = g.river(plan(at, 1450, 20), seed, height).unwrap();
        super::tests::Coverage::default().check(&r, &land);
        check_flux(&r, &land);
    }
}

#[test]
fn lower_releases_can_reuse_a_proven_section() {
    for (side, seed, at) in [
        (192, 11, [60, -32]),
        (192, 153, [48, 12]),
        (384, 1, [-104, -24]),
    ] {
        let land = highlands(side, seed);
        let height = lattice_height(&land);
        let g = land.plan.drainage(|p| height(p) as f32);
        let solve = |q| g.river(plan(at, q, 20), seed, height).unwrap();
        let base = measured_lake(&solve(1450), &land);
        assert!(!base.is_empty());
        for q in [50, 100, 200, 400, 800, 1100, 1300] {
            let r = solve(q);
            assert_eq!(measured_lake(&r, &land), base);
            check_flux(&r, &land);
        }
    }
}

#[test]
fn an_endpoint_pool_is_not_a_free_release_edit() {
    let land = highlands(96, 19);
    let height = lattice_height(&land);
    let g = land.plan.drainage(|p| height(p) as f32);
    let solve = |q| g.river(plan([28, -28], q, 20), 19, height);
    let native = measured_lake(&solve(1450).unwrap(), &land);
    assert_eq!(native.len(), 5);
    match solve(8000) {
        Ok(r) => assert_eq!(native, measured_lake(&r, &land)),
        Err(e) => assert!(
            e.contains("release does not fit the reference course"),
            "{e}"
        ),
    }
}

#[test]
fn widening_a_short_spring_reports_capacity_not_work_exhaustion() {
    for (side, seed, at) in [
        (96, 21, [24, -20]),
        (96, 158, [24, 28]),
        (96, 162, [-24, 28]),
        (384, 4, [68, 24]),
    ] {
        let land = highlands(side, seed);
        let height = lattice_height(&land);
        let g = land.plan.drainage(|p| height(p) as f32);
        for q in [7500, 8000] {
            match g.river(plan(at, q, 20), seed, height) {
                Ok(r) => {
                    check_flux(&r, &land);
                }
                Err(e) => assert!(
                    e.contains("cannot carry release") || e.contains("cross-channel fall"),
                    "{e}"
                ),
            }
        }
    }
}

// Rank actual receiver courses, not straight-line distance from the
// frame. Include the alternate flank drainage. A first-metre ascent
// over 14 cm is rejected before the first profile and cannot stress it.
fn longest_on_each_flank(
    graph: &Drainage,
    land: &crate::terrain::Field,
) -> impl Iterator<Item = [i32; 2]> {
    let mut best = [None; 2];
    let height = lattice_height(land);
    for i in 0..graph.nodes.len() {
        let start = graph.point(i as u32);
        let at = start.as_ivec2().to_array();
        let Ok(route) = graph.course(plan(at, 1450, 20), &height) else {
            continue;
        };
        let first = start + (route[1].at - start).normalize();
        if height(first) > height(start) + 0.14 {
            continue;
        }
        let length: f64 = route.windows(2).map(|p| p[0].at.distance(p[1].at)).sum();
        let flank = &mut best[usize::from(start.x > 0.)];
        if flank.is_none_or(|(old, _)| length > old) {
            *flank = Some((length, at));
        }
    }
    best.into_iter().flatten().map(|(_, at)| at)
}

const LONG_REGRESSIONS: &[(u32, u8, u8, [i32; 2])] = &[
    (1083, 12, 4, [148, -128]),
    (1017, 12, 4, [-144, 40]),
    (1017, 12, 4, [-136, 32]),
    (811, 14, 10, [-60, -168]),
    (1152, 10, 4, [-128, -36]),
];

fn survey_flank(relief: crate::Relief, fixed: Option<[i32; 2]>) {
    let crate::Relief {
        side,
        seed,
        peak,
        half_pass,
        ..
    } = relief;
    let land = relief.bake().unwrap();
    let height = lattice_height(&land);
    let g = relief.drainage(|p| height(p) as f32);
    let points = match fixed {
        Some(at) => vec![at],
        None => longest_on_each_flank(&g, &land).collect(),
    };
    for at in points {
        for q in [50, 1450, 8000] {
            for runoff in [0, 20, 100] {
                let mut work = Work::new(g.half);
                let route = g.course(plan(at, q, runoff), &height).unwrap();
                let fit = g.fit_course(route, q, seed, height, &mut work);
                let error = fit.err();
                println!(
                    "WIDE {}",
                    serde_json::json!({
                        "key": [side,seed,peak as u8,half_pass,at[0],at[1],q,runoff],
                        "work": charges(&work), "error": error, "bent": work.bent
                    })
                );
                assert_ne!(
                    error.as_deref(),
                    Some(EXHAUSTED),
                    "{relief:?}, {at:?}, {q}, {runoff}"
                );
            }
        }
    }
}

#[test]
#[ignore = "work census: longest courses on both flanks, including narrow passes"]
fn long_course_work() {
    let mut maps = vec![];
    for side in [96, 192, 384] {
        for peak in 1..=16 {
            for pass in 4..=18 {
                let seed = 2000 + (peak - 1) * 15 + pass - 4;
                maps.push((side, seed, peak as u8, pass as u8, None));
            }
        }
    }
    // A second, disjoint search concentrates on the expensive terrain.
    for i in 0..768 {
        maps.push((
            384,
            2400 + i,
            8 + (i / 4 % 9) as u8,
            4 + (i % 4) as u8,
            None,
        ));
    }
    for &(seed, peak, pass, at) in LONG_REGRESSIONS {
        maps.push((384, seed, peak, pass, Some(at)));
    }

    // Only independent maps run in parallel. No elapsed-time measurement.
    // Keep the map jobs outside Rayon: baking can enter the engine pool.
    std::thread::scope(|scope| {
        for batch in maps.chunks(maps.len().div_ceil(8)) {
            scope.spawn(move || {
                for &(side, seed, peak, half_pass, fixed) in batch {
                    let relief = crate::Relief {
                        age: 0.,
                        side,
                        seed,
                        half_pass,
                        peak: f32::from(peak),
                    };
                    survey_flank(relief, fixed);
                }
            });
        }
    });
}

#[test]
#[ignore = "1620 cold solves including rejected courses"]
fn stress_spills() {
    for side in [96, 192, 384] {
        for seed in 200..260 {
            let half_pass = [4, 8, 10, 18][seed as usize % 4];
            let peak = [1., 7., 14., 16.][seed as usize / 4 % 4];
            let relief = crate::Relief {
                age: 0.,
                side,
                seed,
                half_pass,
                peak,
            };
            let land = relief.bake().unwrap();
            let height = lattice_height(&land);
            let x = (i32::from(half_pass) + 15) / 4 * 4;
            let at = [
                if seed % 3 == 0 { -x } else { x },
                (seed as i32 % 11 - 5) * 4,
            ];
            for q in [50, 1450, 8000] {
                for runoff in [0, 20, 100] {
                    let h = plan(at, q, runoff);
                    let begin = std::time::Instant::now();
                    let graph = relief.drainage(|p| height(p) as f32);
                    let mut work = Work::new(graph.half);
                    let result = graph
                        .course(h, &height)
                        .and_then(|path| graph.fit_course(path, q, seed, height, &mut work));
                    let us = begin.elapsed().as_micros();
                    let reason = result.err();
                    println!(
                        "STRESS {}",
                        serde_json::json!({"key":[side,seed,q,runoff],"at":at,"us":us,"work":charges(&work),"error":reason,"bent":work.bent})
                    );
                    assert_ne!(reason.as_deref(), Some(EXHAUSTED), "{relief:?}, {h:?}");
                }
            }
        }
    }
}
