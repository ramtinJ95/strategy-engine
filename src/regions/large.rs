//! Offline bake for maps that do not fit the editable scene. The peak
//! reduction needs no lattice. The second pass holds one row of terrain and
//! the neighbouring plots needed to resolve cross-border clearance.
use super::{Key, SIDE, start};
use crate::{
    PlacedSite, Recipe, Relief, Site, World,
    generate::Stream,
    terrain::{Lattice, River},
};
use glam::DVec2;
use rayon::prelude::*;
use rusqlite::{Transaction, params};
use std::collections::BTreeMap;

// Four pixels per region axis. A single 8-bit elevation overview for the
// largest survey costs 64 KiB, independent of geometry residency.
pub(super) const STEP: usize = 12;

pub(super) struct Land {
    relief: Relief,
    max: f32,
    halo: i32,
    river: Option<River>,
}

impl Land {
    fn height(&self, p: DVec2) -> f32 {
        if p.abs().max_element() >= f64::from(self.relief.half()) {
            0.
        } else {
            (self.relief.sample(p) / self.max) * self.relief.peak
        }
    }

    fn window(&self, origin: DVec2) -> Lattice {
        // Include neighbouring facets under plots straddling a seam.
        // The extra 4 m each side keep complete 8 m tiles for collision.
        // Write only the recipe's halo (4 m for crowns, 1 m otherwise).
        let pad = if self.river.is_some() { 4 } else { self.halo };
        let stride = (SIDE + 1 + pad * 2) as usize;
        let mut heights = Vec::with_capacity(stride * stride);
        for z in -pad..=SIDE + pad {
            for x in -pad..=SIDE + pad {
                heights.push(self.height(origin + DVec2::new(x.into(), z.into())));
            }
        }
        if let Some(river) = &self.river {
            let first = origin - DVec2::splat(pad.into());
            let water = river.carve(first, stride, &mut heights);
            Lattice::with_water(first, stride - 1, 0, heights, Some(water))
        } else {
            Lattice::new(origin, SIDE as usize, self.halo as usize, heights)
        }
    }
}

pub(super) fn prepare(recipe: Recipe) -> super::storage::Result<Land> {
    let terrain = recipe.highland_relief();
    let halo = super::storage::halo(recipe);
    let pool = crate::workers::pool()?;
    let half = terrain.half();
    let rows = (1 - half)..half;
    let peak = |z: i32| {
        ((1 - half)..half)
            .map(|x| terrain.sample(DVec2::new(x.into(), z.into())))
            .fold(0., f32::max)
    };
    let max = match pool {
        Some(pool) => pool.install(|| rows.into_par_iter().map(peak).reduce(|| 0., f32::max)),
        None => rows.map(peak).fold(0., f32::max),
    };
    if max <= 0. {
        return Err("highlands bake has no terrain".into());
    }
    let mut land = Land {
        relief: terrain,
        max,
        halo,
        river: None,
    };
    if let Some(plan) = recipe.hydrology {
        let height = |p| land.height(p);
        let drainage = terrain.drainage(height);
        land.river =
            Some(drainage.river(plan, recipe.seed, |p| Lattice::interpolate(half, p, height))?);
    }
    Ok(land)
}

pub(super) fn write(
    tx: &Transaction<'_>,
    recipe: Recipe,
    land: Land,
    pass: &World,
    paths: &[&crate::Road],
    navigation: bool,
) -> super::storage::Result<[f32; 2]> {
    let pool = crate::workers::pool()?;
    let side = i32::from(recipe.side);
    let count = side / SIDE;
    let mut water = BTreeMap::<Key, usize>::new();
    if let Some(river) = &land.river {
        for p in river.wet_points() {
            *water.entry(super::owner(side, p)).or_default() += 1;
        }
    }
    let mut floor = 0f32;
    let mut ceiling = pass.ceiling().max(land.relief.peak + 4.);
    let width = side as usize / STEP;
    let mut overview = vec![0u8; width * width];
    // The pass owns all buildings. Among neighbouring props only the
    // ground setbacks matter; don't retain two rows of assemblies.
    let mut recent = BTreeMap::<Key, Vec<crate::spatial::Bounds>>::new();
    let mut insert_site = tx.prepare("INSERT INTO sites VALUES(?,?,?,?)")?;
    for z in 0..count {
        recent.retain(|[_, row], _| *row >= z - 1);
        let sample = |x| land.window(start(side, [x, z]));
        let row: Vec<_> = match pool {
            Some(pool) => pool.install(|| (0..count).into_par_iter().map(sample).collect()),
            None => (0..count).map(sample).collect(),
        };
        // Always resolve plots in the same order, independent of how
        // samples were scheduled. There is no 48 m or 384 m exclusion strip.
        for (x, grid) in (0..count).zip(row) {
            super::storage::write_grid(tx, recipe, [x, z], &grid)?;
            floor = floor.min(grid.floor());
            let origin = start(side, [x, z]);
            let block = SIDE as usize / STEP;
            for j in 0..block {
                for i in 0..block {
                    let at =
                        origin + (DVec2::new(i as f64, j as f64) + DVec2::splat(0.5)) * STEP as f64;
                    let pixel = (z as usize * block + j) * width + x as usize * block + i;
                    overview[pixel] =
                        (grid.height(at) * 255. / f64::from(land.relief.peak)).round() as u8;
                }
            }
            let mut here = Vec::new();
            for (id, mut site, mut roll) in candidates(recipe, [x, z], &water) {
                let prop = site.prop.unwrap();
                let mut offset = || f64::from(roll.pick(SIDE as u32 * 4)) / 4.;
                let found = (0..256).any(|_| {
                    site.center = origin + DVec2::new(offset(), offset());
                    if !site.on_slope(prop, &grid, |p| grid.height(p)) {
                        return false;
                    }
                    let setback = site.setback();
                    !grid.wet_footprint(site.center, site.center, site.size)
                        && pass.check_plot(&id, &site).is_ok()
                        && !paths.iter().any(|path| site.blocks(path))
                        && !here.iter().any(|&other| setback.crowds(other))
                        && ![[x - 1, z], [x - 1, z - 1], [x, z - 1], [x + 1, z - 1]]
                            .iter()
                            .filter_map(|k| recent.get(k))
                            .flatten()
                            .any(|&other| setback.crowds(other))
                });
                if !found {
                    return Err(format!("no clear plot for {id} in region [{x},{z}]").into());
                }
                let elevation = grid.height(site.center) as f32;
                let site = PlacedSite::assemble(&id, site, elevation, Some(&grid));
                ceiling = ceiling.max(site.model.bounds[1].y as f32);
                insert_site.execute(params![id, x, z, serde_json::to_string(&site)?])?;
                if navigation {
                    super::navigation::cover(tx, side, &id, &site)?;
                }
                here.push(site.setback());
            }
            recent.insert([x, z], here);
        }
    }
    tx.execute_batch("CREATE TABLE overview(heights BLOB NOT NULL)")?;
    tx.execute("INSERT INTO overview VALUES(?)", [overview])?;
    Ok([floor, ceiling])
}

// One 384 m sector owns one recipe's scenery budget. A slot chooses
// its region before searching for a plot; adding rocks cannot reseed trees.
fn candidates(
    recipe: Recipe,
    [x, z]: Key,
    water: &BTreeMap<Key, usize>,
) -> impl Iterator<Item = (String, Site, Stream)> {
    const EDGE: i32 = 384 / SIDE;
    let sector = (z / EDGE * (i32::from(recipe.side) / 384) + x / EDGE) as u32;
    let local = (z % EDGE * EDGE + x % EDGE) as u32;
    // A lake can occupy a whole region. Only redirect slots whose
    // preferred region is mostly water, still within the same sector.
    // The usual slope, shoreline and spacing checks remain mandatory.
    let available: Vec<_> = (0..EDGE * EDGE)
        .filter(|i| {
            let key = [x / EDGE * EDGE + i % EDGE, z / EDGE * EDGE + i / EDGE];
            water.get(&key).copied().unwrap_or_default() <= (SIDE * SIDE / 2) as usize
        })
        .map(|i| i as u32)
        .collect();
    [("tree", recipe.trees, 0), ("rock", recipe.rocks, 256)]
        .into_iter()
        .flat_map(move |(kind, n, base)| {
            let available = available.clone();
            (0..u32::from(n)).filter_map(move |i| {
                let slot = 1000 + sector * 512 + base + i;
                let mut roll = Stream::new(recipe.seed, slot);
                let preferred = roll.pick((EDGE * EDGE) as u32);
                let region = if available.is_empty() || available.binary_search(&preferred).is_ok()
                {
                    preferred
                } else {
                    available[roll.pick(available.len() as u32) as usize]
                };
                if region != local {
                    return None;
                }
                let site = roll.scenery(kind == "rock", recipe.forest);
                Some((format!("{kind}{}_{}", sector + 1, i + 1), site, roll))
            })
        })
}

#[test]
fn wide_forest_assemblies_clear_the_pass_and_share_seams() {
    let recipe = Recipe {
        landscape: crate::Landscape::Highlands,
        side: 768,
        forest: true,
        trees: 240,
        rocks: 64,
        homes: 4,
        seed: 1,
        ..Recipe::default()
    };
    let path = std::env::temp_dir().join(format!("forest-wide-{}.sqlite", std::process::id()));
    super::bake(recipe, &path).unwrap();
    let (store, header) = super::storage::Store::open(&path).unwrap();
    let mut sites = Vec::new();
    for z in 0..16 {
        for x in 0..16 {
            let key = [x, z];
            let chunk = store.load(key).unwrap();
            sites.extend(chunk.sites.into_values().map(|s| (key, s)));
        }
    }
    drop(store);
    std::fs::remove_file(path).unwrap();
    assert_eq!(sites.len(), 4 + 4 * (240 + 64));
    let plots: Vec<_> = sites.iter().filter(|(_, s)| s.door.is_some()).collect();
    assert_eq!(
        (plots.len(), header.roads.len(), header.paths.len()),
        (4, 1, 4)
    );
    let sector = |[x, z]: Key| [x / 8, z / 8];
    let mut region_pairs = 0;
    let mut sector_pairs = 0;
    let mut trees = 0;
    for (i, (key, site)) in sites.iter().enumerate() {
        for (_, other) in &sites[..i] {
            assert!(!site.setback().crowds(other.setback()));
        }
        if site.prop.is_some() {
            assert!(
                header
                    .roads
                    .iter()
                    .map(|r| &r[..])
                    .chain(header.paths.iter().map(Vec::as_slice))
                    .all(|p| !site.blocks(p))
            );
        }
        let Some(tree) = &site.model.tree else {
            continue;
        };
        trees += 1;
        let crown = crate::routes::projection(tree.crown);
        for (_, plot) in &plots {
            let building = crate::routes::projection(plot.model.bounds);
            assert!(!building.overlaps(crown));
            assert!(!building.overlaps(site.crown_envelope()));
        }
        for (k, other) in &sites[..i] {
            if k != key
                && let Some(neighbour) = &other.model.tree
                && crown.overlaps(crate::routes::projection(neighbour.crown))
            {
                region_pairs += 1;
                sector_pairs += usize::from(sector(*key) != sector(*k));
            }
        }
    }
    assert_eq!(trees, 4 * 240);
    assert!(region_pairs > sector_pairs && sector_pairs > 0);
}

#[test]
fn strip_carving_matches_every_resident_sample_and_halo() {
    let crate::Command::Generate { mut recipe } =
        serde_json::from_str(include_str!("../../tests/fixtures/river-pass.jsonl")).unwrap()
    else {
        unreachable!()
    };
    let dry = recipe.highland_relief().bake().unwrap();
    for release in [1450, 2600] {
        recipe.hydrology.as_mut().unwrap().spillway.release_lps = release;
        let field = recipe.build().unwrap().relief.unwrap();
        let land = prepare(recipe).unwrap();
        let side = i32::from(recipe.side);
        let river = land.river.as_ref().unwrap();
        assert!(river.stations().any(|at| at != at.round()));
        for z in 0..side / SIDE {
            for x in 0..side / SIDE {
                let origin = start(side, [x, z]);
                let grid = land.window(origin);
                for at in river
                    .stations()
                    .filter(|&p| super::owner(side, p) == [x, z])
                {
                    // The profile takes heights on normalized dry facets, not
                    // analytic noise. Check the resulting wet facets too.
                    assert_eq!(
                        dry.height(at),
                        Lattice::interpolate(side / 2, at, |p| land.height(p)),
                        "{at:?}"
                    );
                    let resident = field.grid.water_at(at).surface_elevation.unwrap();
                    assert_eq!(
                        grid.water_at(at).surface_elevation,
                        Some(resident),
                        "{at:?}"
                    );
                }
                for j in -1..=SIDE + 1 {
                    for i in -1..=SIDE + 1 {
                        let at = origin + DVec2::new(i.into(), j.into());
                        assert_eq!(field.grid.sample(at), grid.sample(at), "{at:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn inundated_seam_matches_resident_and_reopened_lake() {
    let crate::Command::Generate { mut recipe } =
        serde_json::from_str(include_str!("../../tests/fixtures/river-pass.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe.seed = 36;
    recipe.side = 192;
    recipe.trees = 0;
    recipe.rocks = 0;
    recipe.homes = 0;
    let h = recipe.hydrology.as_mut().unwrap();
    h.spillway.at = [24, -8];
    h.spillway.release_lps = 8000;
    h.water = crate::WaterInput::Runoff(0);
    let resident = recipe.build().unwrap().relief.unwrap();
    let land = prepare(recipe).unwrap();
    let river = land.river.as_ref().unwrap();
    let path = std::env::temp_dir().join(format!("lake-{}.sqlite", std::process::id()));
    super::bake(recipe, &path).unwrap();
    let (store, _) = super::storage::Store::open(&path).unwrap();
    let mut checks = 0;
    let mut submerged = 0;
    for z in 0..4 {
        for x in 0..4 {
            let key = [x, z];
            let loaded = store.load(key).unwrap();
            let strip = land.window(start(192, key));
            let compare = |at| {
                let expected = serde_json::to_value(resident.grid.water_at(at)).unwrap();
                for grid in [&strip, &loaded.grid] {
                    assert_eq!(
                        serde_json::to_value(grid.water_at(at)).unwrap(),
                        expected,
                        "{at:?}"
                    );
                }
            };
            for at in river.stations().filter(|&p| super::owner(192, p) == key) {
                compare(at);
                checks += 1;
            }
            if x == 2 || x == 3 {
                for j in 0..SIDE {
                    let p = DVec2::new(48., f64::from(z * SIDE + j - 96));
                    if resident.grid.water_at(p).depth > 1. {
                        for dx in [-0.25, 0., 0.25] {
                            compare(p + DVec2::X * dx);
                        }
                        submerged += 1;
                    }
                }
            }
        }
    }
    drop(store);
    std::fs::remove_file(path).unwrap();
    assert_eq!(checks, river.stations().count());
    assert!(
        submerged >= 20,
        "only {submerged} deep points across both halos"
    );
    println!("{checks} stations, {submerged} deep seam samples including both owners");
}

#[test]
#[ignore = "measure full course and sector budget of the 3072 m survey"]
fn long_basin_course() {
    let crate::Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../scenes/long-river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    // The former seed's two springs need more than 5 m/s on a wet
    // section. Keep the cross-channel failure on that outlet covered too.
    let mut previous = recipe;
    previous.seed = 73;
    for (at, reason) in [
        (
            [96, 60],
            "section at [228.00,-84.00] cannot carry release at 5 m/s",
        ),
        (
            [100, 60],
            "section at [275.00,-183.00] cannot carry release at 5 m/s",
        ),
        ([104, 60], "excessive cross-channel fall near [1009,-616]"),
    ] {
        previous.hydrology.as_mut().unwrap().spillway.at = at;
        let failure = prepare(previous).err().expect("unsafe bank accepted");
        assert!(failure.to_string().contains(reason), "{at:?}: {failure}");
    }

    let land = prepare(recipe).unwrap();
    let river = land.river.as_ref().unwrap();
    let stations: Vec<_> = river.stations().collect();
    let end = *stations.last().unwrap();
    let length = stations
        .windows(2)
        .map(|p| p[0].distance(p[1]))
        .sum::<f64>();
    let mut wet = BTreeMap::<Key, usize>::new();
    for p in river.wet_points() {
        *wet.entry(super::owner(3072, p)).or_default() += 1;
    }
    let flooded: Vec<_> = wet.iter().filter(|(_, count)| **count > 1152).collect();
    println!(
        "{} stations, {length:.2} m from {:?} to {end:?}, {} wet points, {} wet regions, mostly flooded: {flooded:?}",
        stations.len(),
        stations[0],
        river.wet_points().count(),
        wet.len()
    );
    assert!(end.abs().max_element() >= 1524.);
    assert!(length > 1500.);
    assert!(!flooded.is_empty());
    for z in (0..64).step_by(8) {
        for x in (0..64).step_by(8) {
            let mut ids = std::collections::BTreeSet::new();
            for row in z..z + 8 {
                for col in x..x + 8 {
                    for (id, _, _) in candidates(recipe, [col, row], &wet) {
                        assert!(ids.insert(id));
                        assert!(wet.get(&[col, row]).copied().unwrap_or_default() <= 1152);
                    }
                }
            }
            assert_eq!(
                ids.len(),
                usize::from(recipe.trees) + usize::from(recipe.rocks)
            );
        }
    }
}

#[test]
fn wide_package_round_trips_halos_and_keeps_plots_off_the_channel() {
    let crate::Command::Generate { mut recipe } =
        serde_json::from_str(include_str!("../../tests/fixtures/river-pass.jsonl")).unwrap()
    else {
        unreachable!()
    };
    // A bake-only side grows no wings.
    (recipe.side, recipe.wings) = (768, 0);
    for forest in [false, true] {
        recipe.forest = forest;
        check_wet_package(recipe);
    }
}

#[cfg(test)]
fn check_wet_package(recipe: Recipe) {
    let halo = if recipe.forest { 4 } else { 1 };
    let side = i32::from(recipe.side);
    let path = std::env::temp_dir().join(format!("wide-river-{}.sqlite", std::process::id()));
    super::bake(recipe, &path).unwrap();
    let (store, _) = super::storage::Store::open(&path).unwrap();
    let land = prepare(recipe).unwrap();
    let mut wet = 0;
    let mut crowns = 0;
    for z in 0..side / SIDE {
        for x in 0..side / SIDE {
            let chunk = store.load([x, z]).unwrap();
            let origin = start(side, [x, z]);
            let grid = land.window(origin);
            for placed in chunk.sites.values() {
                let site = &placed.plan;
                assert!(!grid.wet_footprint(site.center, site.center, site.size));
                if let Some(tree) = &placed.model.tree {
                    let envelope = site.crown_envelope();
                    let lo = (envelope.min - 1.).floor().as_ivec2();
                    let hi = (envelope.max + 1.).ceil().as_ivec2();
                    for j in lo.y..=hi.y {
                        for i in lo.x..=hi.x {
                            let p = DVec2::new(i.into(), j.into());
                            let y = f64::from(grid.sample(p).0);
                            assert!(
                                tree.crown[0].y > y + 3. + crate::geometry::BODY_CLEARANCE,
                                "{p:?}"
                            );
                        }
                    }
                    crowns += 1;
                }
            }
            for j in -halo..=SIDE + halo {
                for i in -halo..=SIDE + halo {
                    let p = origin + DVec2::new(i.into(), j.into());
                    let sample = chunk.grid.sample(p);
                    assert_eq!(sample, grid.sample(p), "{p:?}");
                    wet += usize::from(sample.1.unwrap().depth > 0.);
                }
            }
        }
    }
    assert!(wet > 400);
    assert_eq!(
        crowns,
        if recipe.forest {
            4 * usize::from(recipe.trees)
        } else {
            0
        }
    );
    drop(store);
    std::fs::remove_file(path).unwrap();
}
