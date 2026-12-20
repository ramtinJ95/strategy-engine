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

fn lakes(r: &River, land: &crate::terrain::Field) -> Vec<(u32, f32, f32)> {
    let mut pools = BTreeMap::<i32, (u32, f32, f32)>::new();
    for (s, &pool) in r.path.iter().zip(&r.lakes) {
        if pool {
            pools.entry((s.head * 1000.).round() as i32).or_default();
        }
    }
    for (&(z, x), &(bed, w)) in &r.corridor {
        if w.depth <= 0. {
            continue;
        }
        let stage = f64::from(bed) + f64::from(w.depth);
        if let Some((area, depth, natural)) = pools.get_mut(&((stage * 1000.).round() as i32)) {
            let delta = stage - land.height(DVec2::new(x.into(), z.into()));
            if delta > 0. {
                *area += 1;
                *depth = depth.max(w.depth);
                *natural = natural.max(delta as f32);
            }
        }
    }
    pools
        .into_values()
        .filter(|(area, _, _)| *area > 0)
        .collect()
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

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "384 m repeated spills, including slow attempts from the paired sweep"]
fn benchmark_spills() {
    for (seed, at) in [
        (73, [48, -40]),
        (36, [116, 128]),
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
        for seed in 0..64 {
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
                    let result = graph.river(h, seed, |p| land.height(p));
                    let micros = time.elapsed().as_micros();
                    let mut data = serde_json::json!({"key":[side,seed,j,test],"at":at.to_array(),"path":path,"us":micros});
                    match result {
                        Err(e) => data["error"] = e.into(),
                        Ok(r) => {
                            data["lakes"] = serde_json::json!(lakes(&r, &land));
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
