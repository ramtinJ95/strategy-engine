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
