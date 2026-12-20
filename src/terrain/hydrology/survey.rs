//! Keep the selection paired across solver revisions.
use super::*;
use std::collections::{HashSet, VecDeque};

fn plan(at: [i32; 2], release_lps: u32, runoff_mm_day: u16) -> Hydrology {
    Hydrology {
        spillway: Spillway {
            id: 1,
            at,
            release_lps,
        },
        runoff_mm_day,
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
            side,
            seed,
            half_pass,
            peak,
        };
        let land = relief.bake().unwrap();
        let graph = relief.drainage(|p| land.height(p) as f32);
        let h = plan(at, release, runoff);
        let route = graph.course(h, &|p| land.height(p)).unwrap();
        let r = graph
            .river(h, seed, |p| land.height(p))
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
        side: 384,
        seed: 63,
        half_pass: 10,
        peak: 14.,
    };
    let land = relief.bake().unwrap();
    let graph = relief.drainage(|p| land.height(p) as f32);
    let pair = [1450, 1500].map(|release| {
        let r = graph
            .river(plan([28, 132], release, 20), 63, |p| land.height(p))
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
            side,
            seed,
            half_pass: 10,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let graph = relief.drainage(|p| land.height(p) as f32);
        let result = graph.river(plan(at, 1450, 20), seed, |p| land.height(p));
        if !rejection.is_empty() {
            let error = result.err().expect("unsafe course accepted");
            assert!(error.contains(rejection), "{error}");
            continue;
        }
        let river = result.unwrap();
        super::tests::Coverage::default().check(&river, &land);
        if seed == 131 {
            // Replay every formerly rejected channel in isolation.
            let route = graph
                .course(plan(at, 1450, 20), &|p| land.height(p))
                .unwrap();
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
                    |p| land.height(p),
                    cap,
                    wander,
                    Outlet::Channel(d),
                    &mut work,
                )
                .unwrap();
                let error = river
                    .complete(
                        &|p| land.height(p),
                        graph.half,
                        graph.pass,
                        false,
                        &mut work,
                    )
                    .unwrap_err();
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
                for k in 0..900 {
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
        }
    }
    (n, lake, worst)
}

fn measured_lake(r: &River, land: &crate::terrain::Field) -> BTreeMap<(i32, i32), u64> {
    let mut points = BTreeMap::new();
    for (p, stage) in level_components(r) {
        if land.height(p.as_dvec2()) < stage {
            points.insert((p.y, p.x), stage.to_bits());
        }
    }
    let declared: BTreeMap<_, _> = r.footprint(&|p| land.height(p)).into_iter().collect();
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
            side: 384,
            seed,
            half_pass: 10,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let graph = relief.drainage(|p| land.height(p) as f32);
        let runs = [50, 1450, 8000].map(|release| {
            let river = graph
                .river(plan(at, release, 20), seed, |p| land.height(p))
                .unwrap();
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
            side,
            seed,
            half_pass: 10,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let graph = relief.drainage(|p| land.height(p) as f32);
        let pair = [at, [at[0] + 4, at[1]]].map(|p| {
            let r = graph
                .river(plan(p, 1450, 20), seed, |p| land.height(p))
                .unwrap();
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
    levels
}

fn lakes(r: &River, land: &crate::terrain::Field) -> Vec<(u32, f32, f32)> {
    let mut pools = BTreeMap::<u64, (u32, f32, f32)>::new();
    for (p, stage) in level_components(r) {
        let delta = stage - land.height(p.as_dvec2());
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

#[test]
fn bound_work_over_all_attempts_including_rejected_spills() {
    for &(side, seed, at) in STRESS {
        let relief = crate::Relief {
            side,
            seed,
            peak: 14.,
            half_pass: 10,
        };
        let land = relief.bake().unwrap();
        let graph = relief.drainage(|p| land.height(p) as f32);
        let route = graph
            .course(plan(at, 1450, 20), &|p| land.height(p))
            .unwrap();
        let mut work = Work::new(graph.half);
        let result = graph.fit_course(route, 1450, seed, |p| land.height(p), &mut work);
        println!("{seed} {at:?} {work:?}");
        assert_ne!(result.err().as_deref(), Some(EXHAUSTED));
        assert!(work.attempts <= 9 && work.attempts > 0);
        assert!(work.floods < 2048 * usize::from(side));
        assert!(work.relaxations < 768 * usize::from(side));
    }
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
        };
        let land = relief.bake().unwrap();
        let now = std::time::Instant::now();
        let graph = relief.drainage(|p| land.height(p) as f32);
        let solve = now.elapsed();
        let mut times = Vec::new();
        let mut accepted = false;
        for _ in 0..21 {
            let begin = std::time::Instant::now();
            let r = std::hint::black_box(graph.river(plan(at, 1450, 20), seed, |p| land.height(p)));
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

#[test]
#[ignore = "paired length, discharge, timing and divide survey"]
fn river_lengths() {
    let moves = std::env::var_os("MOVES").is_some();
    for side in [96, 192, 384] {
        for seed in (0..64).chain(100..164) {
            let relief = crate::Relief {
                side,
                seed,
                half_pass: 10,
                peak: 14.,
            };
            let land = relief.bake().unwrap();
            let graph = relief.drainage(|p| land.height(p) as f32);
            let candidates: Vec<_> = (0..graph.nodes.len())
                .map(|i| graph.point(i as u32))
                .filter(|p| {
                    p.abs().max_element() <= f64::from(relief.half() - 20)
                        && p.x.abs() >= 24.
                        && land.height(*p) >= 4.
                })
                .collect();
            let n = candidates.len().min(8);
            for j in 0..n {
                let p = candidates[(j * candidates.len() + seed as usize % candidates.len()) / n]
                    .as_ivec2();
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
                        .course(h, &|p| land.height(p))
                        .into_iter()
                        .flatten()
                        .map(|s| {
                            (s.at.y as i32 + graph.half) / STEP * graph.stride
                                + (s.at.x as i32 + graph.half) / STEP
                        })
                        .collect();
                    let time = std::time::Instant::now();
                    let mut work = Work::new(graph.half);
                    let result = graph.course(h, &|p| land.height(p)).and_then(|path| {
                        graph.fit_course(
                            path,
                            h.spillway.release_lps,
                            seed,
                            |p| land.height(p),
                            &mut work,
                        )
                    });
                    let micros = time.elapsed().as_micros();
                    let mut data = serde_json::json!({"key":[side,seed,j,test],"at":at.to_array(),"path":path,"us":micros});
                    data["work"] =
                        serde_json::json!([work.attempts, work.floods, work.relaxations]);
                    match result {
                        Err(e) => data["error"] = e.into(),
                        Ok(r) => {
                            data["lakes"] = serde_json::json!(lakes(&r, &land));
                            let footprint = measured_lake(&r, &land);
                            if test == 0 && !footprint.is_empty() {
                                for release in [50, 8000] {
                                    let edit = plan(at.to_array(), release, 20);
                                    let result = graph.river(edit, seed, |p| land.height(p));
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
                                            assert!(
                                                e.contains("release")
                                                    || e.contains("fit work limit"),
                                                "{e}"
                                            );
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
