use super::*;
use crate::{Command, Recipe, World};

fn recipe() -> Recipe {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../../scenes/river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe
}

#[test]
fn no_cycles_and_each_confluence_and_outlet_conserves_runoff() {
    let relief = recipe().highland_relief();
    let dry = relief.bake().unwrap();
    let graph = relief.drainage(|p| dry.height(p) as f32);
    let mut incoming = vec![0u32; graph.nodes.len()];
    let mut total = 0;
    let mut outflow = 0;
    let mut branches = vec![0; graph.nodes.len()];
    for (i, n) in graph.nodes.iter().enumerate() {
        let j = n.receiver as usize;
        if n.receiver == ABSENT {
            continue;
        }
        total += 16;
        if i == j {
            assert_eq!(
                graph.point(i as u32).abs().max_element(),
                f64::from(graph.half)
            );
            outflow += n.area;
        } else {
            // Strict area increase rules out a cycle even on a flat.
            assert!(graph.nodes[j].area > n.area);
            assert!(graph.nodes[j].spill_mm <= n.spill_mm);
            incoming[j] += n.area;
            branches[j] += 1;
        }
    }
    assert!(branches.into_iter().any(|b| b > 1));
    for (i, n) in graph.nodes.iter().enumerate() {
        if n.receiver != ABSENT {
            assert_eq!(n.area, 16 + incoming[i]);
        }
    }
    assert_eq!(total, outflow);
}

#[test]
fn fitted_profile_conserves_release_and_water_stays_above_the_cut() {
    let recipe = recipe();
    let relief = recipe.highland_relief();
    let h = recipe.hydrology.unwrap();
    let dry = relief.bake().unwrap();
    let graph = relief.drainage(|p| dry.height(p) as f32);
    let river = graph.river(h, recipe.seed, |p| dry.height(p)).unwrap();
    let mut changed = h;
    changed.spillway.release_lps += 1000;
    let high = graph
        .river(changed, recipe.seed, |p| dry.height(p))
        .unwrap();
    assert!(river.path.len() > 100);
    for pair in river.path.windows(2) {
        assert!(pair[0].head >= pair[1].head);
        assert!(pair[0].q <= pair[1].q);
    }
    for (a, b) in river.path.iter().zip(&high.path) {
        assert_eq!(a.at, b.at);
        assert!((b.q - a.q - 1000.).abs() < 1e-8);
    }
    let world = recipe.build().unwrap();
    let field = world.relief.as_ref().unwrap();
    let mut wet = 0;
    for i in 0..field.grid.sample_count() {
        let p = field.grid.vertex(i);
        assert!(p.y <= dry.grid.vertex(i).y);
        let sample = world.water(DVec2::new(p.x.into(), p.z.into()));
        assert!((0.0..=1.).contains(&sample.wetness));
        if let Some(y) = sample.surface_elevation {
            assert!(p.x.abs() > f32::from(relief.half_pass));
            assert!(y > sample.bed_elevation);
            wet += 1;
        }
    }
    assert!(wet > 400);
    let mut previous = f64::INFINITY;
    for s in &river.path {
        let water = world.water(s.at);
        let y = water
            .surface_elevation
            .unwrap_or_else(|| panic!("gap at {:?}", s.at));
        assert!(y <= previous + 1e-5, "{:?}: {previous} -> {y}", s.at);
        previous = y;
    }
}

#[test]
fn wet_footprint_is_connected_level_and_contained_to_the_last_bank() {
    // Include the steep spring, isolated cliff sheet and shelf cutoff
    // regressions. None of these cases may pass by rejecting the plan.
    for (side, seed, half_pass, at) in [
        (96, 1, 8, [20, 28]),
        (96, 3, 10, [24, -16]),
        (96, 12, 10, [24, -16]),
        (192, 7, 10, [56, 32]),
        (384, 1, 10, [80, -40]),
        (384, 73, 10, [48, -40]),
        (384, 74, 10, [48, -40]),
    ] {
        let relief = crate::Relief {
            side,
            seed,
            half_pass,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let graph = relief.drainage(|p| land.height(p) as f32);
        for (release_lps, runoff_mm_day) in [(50, 0), (50, 100), (8000, 0), (8000, 100), (1450, 20)]
        {
            let plan = Hydrology {
                spillway: Spillway {
                    id: 1,
                    at,
                    release_lps,
                },
                runoff_mm_day,
            };
            let river = graph
                .river(plan, seed, |p| land.height(p))
                .unwrap_or_else(|e| panic!("{relief:?}, {plan:?}: {e}"));
            check_footprint(&river, &land);
            if side == 96 && seed == 12 && release_lps == 1450 {
                assert!(river.corridor[&(-3, 38)].1.depth > 0.);
                assert!(river.corridor[&(-3, 41)].1.depth <= 0.);
            }
        }
    }
}

#[test]
fn carve_support_fades_on_varied_shores() {
    let mut accepted = 0;
    for seed in 0..64 {
        let relief = crate::Relief {
            side: 96,
            seed,
            half_pass: 10,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let mut plan = recipe().hydrology.unwrap();
        plan.spillway.at = [24, -16];
        let graph = relief.drainage(|p| land.height(p) as f32);
        match graph.river(plan, seed, |p| land.height(p)) {
            Ok(river) => {
                check_footprint(&river, &land);
                accepted += 1;
            }
            Err(error) => assert!(
                error.contains("descending channel") || error.contains("outlet setback"),
                "{seed}: {error}"
            ),
        }
    }
    assert!(accepted >= 20, "only {accepted} accepted seeds");
}

fn check_footprint(river: &River, land: &crate::terrain::Field) {
    use std::collections::HashSet;
    let source = river.path[0];
    let mut wet = HashSet::new();
    for (&(z, x), &(bed, sample)) in &river.corridor {
        let p = IVec2::new(x, z);
        let cut = land.height(p.as_dvec2()) - f64::from(bed);
        assert!(cut >= 0.);
        assert!(p.abs().max_element() < land.plan.half());
        if sample.depth <= 0. {
            // A neighbour outside support is uncut. For each axial
            // step the last metre of the envelope cuts at most 11 cm.
            for q in neighbours(p) {
                if !river.corridor.contains_key(&(q.y, q.x)) {
                    let bound = if (p - q).length_squared() == 1 {
                        0.11
                    } else {
                        0.23
                    };
                    assert!(cut <= bound + TOLERANCE, "cut {cut} at {p:?}");
                }
            }
            continue;
        }
        wet.insert(p);
        let surface = f64::from(bed) + f64::from(sample.depth);
        // Independently project onto the closest section. Elevation
        // depends only on distance along the reach, not lateral offset.
        let (_, head, upstream) = river
            .path
            .windows(2)
            .map(|w| {
                let delta = w[1].at - w[0].at;
                let t =
                    ((p.as_dvec2() - w[0].at).dot(delta) / delta.length_squared()).clamp(0., 1.);
                let s = w[0].between(w[1], t);
                (s.at.distance(p.as_dvec2()), s.head, w[0].head)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        assert!(
            (surface - head).abs() <= TOLERANCE,
            "tilted section at {p:?}"
        );
        assert!(surface <= upstream + TOLERANCE && surface <= source.head + TOLERANCE);
        for q in neighbours(p) {
            let (y, s) = river.corridor[&(q.y, q.x)];
            assert!(
                s.depth > 0. || f64::from(y) + TOLERANCE >= surface,
                "open bank at {p:?} -> {q:?}"
            );
        }
    }
    assert!(wet.contains(&source.at.as_ivec2()));
    let mut queue = vec![source.at.as_ivec2()];
    while let Some(p) = queue.pop() {
        if wet.remove(&p) {
            queue.extend([p + IVec2::X, p - IVec2::X, p + IVec2::Y, p - IVec2::Y]);
        }
    }
    assert!(wet.is_empty(), "isolated water: {wet:?}");
}

#[test]
fn reject_a_spring_that_would_have_to_run_uphill() {
    let mut recipe = recipe();
    recipe.side = 96;
    recipe.trees = 0;
    recipe.rocks = 0;
    recipe.seed = 0;
    recipe.hydrology.as_mut().unwrap().spillway.at = [28, 0];
    assert!(recipe.build().unwrap_err().contains("descending channel"));
}

#[test]
fn tree_edits_share_the_exact_grid_and_preserve_the_pass() {
    let mut session = crate::Session {
        world: recipe().build().unwrap(),
        ..Default::default()
    };
    let before = session.world.clone();
    let mut site = session.world.sites["tree1"].plan.clone();
    site.center = DVec2::new(-203., -20.);
    let id = String::from("tree1");
    for edit in [
        Command::Site {
            id: id.clone(),
            site,
        },
        Command::Vary {
            id: id.clone(),
            seed: 511,
        },
        Command::Remove { id },
    ] {
        session.execute(edit).unwrap();
        assert_eq!(before.roads, session.world.roads);
        let grid = |w: &World| w.relief.as_ref().unwrap().grid.clone();
        assert!(std::sync::Arc::ptr_eq(
            &grid(&before),
            &grid(&session.world)
        ));
    }
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "384 m resident field timing"]
fn benchmark_hydrology() {
    use std::{hint::black_box, time::Instant};
    let recipe = recipe();
    let relief = recipe.highland_relief();
    let mut measurements = [vec![], vec![], vec![]];
    for run in 0..25 {
        let now = Instant::now();
        let base = relief.bake().unwrap();
        let built = now.elapsed();
        let graph = relief.drainage(|p| base.height(p) as f32);
        let solved = now.elapsed();
        let river = graph
            .river(recipe.hydrology.unwrap(), recipe.seed, |p| base.height(p))
            .unwrap();
        let mut heights: Vec<_> = (0..base.grid.sample_count())
            .map(|i| base.grid.vertex(i).y)
            .collect();
        let water = river.carve(DVec2::splat(-192.), 385, &mut heights);
        black_box(crate::terrain::Lattice::with_water(
            DVec2::splat(-192.),
            384,
            0,
            heights,
            Some(water),
        ));
        let carved = now.elapsed();
        if run >= 5 {
            for (bucket, time) in
                measurements
                    .iter_mut()
                    .zip([built, solved - built, carved - solved])
            {
                bucket.push(time);
            }
        }
    }
    for (name, mut m) in ["landform", "solve", "profile, carve, bounds"]
        .into_iter()
        .zip(measurements)
    {
        m.sort_unstable();
        eprintln!("{name}: p50 {:?}, p95 {:?}", m[9], m[18]);
    }
}
