//! Offline bake for maps that do not fit the editable scene. The peak
//! reduction needs no lattice. The second pass holds one row of terrain and
//! the neighbouring plots needed to resolve cross-border clearance.
use super::{Key, SIDE, start};
use crate::{PlacedSite, Recipe, Relief, Site, World, generate::Stream, terrain::Lattice};
use glam::DVec2;
use rayon::prelude::*;
use rusqlite::{Transaction, params};
use std::collections::BTreeMap;

// Four pixels per region axis. A single 8-bit elevation overview for the
// largest survey costs 64 KiB, independent of geometry residency.
pub(super) const STEP: usize = 12;

pub(super) fn write(
    tx: &Transaction<'_>,
    recipe: Recipe,
    pass: &World,
    paths: &[&crate::Road],
) -> super::storage::Result<f32> {
    let terrain = recipe.highland_relief();
    let halo = super::storage::halo(recipe);
    let pool = crate::workers::pool()?;
    let half = terrain.half();
    let side = half * 2;
    let count = side / SIDE;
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
    let mut ceiling = pass.ceiling().max(terrain.peak + 4.);
    let width = side as usize / STEP;
    let mut overview = vec![0u8; width * width];
    // The pass owns all buildings. Among neighbouring props only the
    // ground setbacks matter; don't retain two rows of assemblies.
    let mut recent = BTreeMap::<Key, Vec<crate::spatial::Bounds>>::new();
    let mut insert_grid = tx.prepare("INSERT INTO terrain VALUES(?,?,?)")?;
    let mut insert_site = tx.prepare("INSERT INTO sites VALUES(?,?,?,?)")?;
    for z in 0..count {
        recent.retain(|[_, row], _| *row >= z - 1);
        let sample = |x| samples(terrain, start(side, [x, z]), max, halo);
        let row: Vec<_> = match pool {
            Some(pool) => pool.install(|| (0..count).into_par_iter().map(sample).collect()),
            None => (0..count).map(sample).collect(),
        };
        // Always resolve plots in the same order, independent of how
        // samples were scheduled. There is no 48 m or 384 m exclusion strip.
        for (x, heights) in (0..count).zip(row) {
            let bytes: Vec<_> = heights.iter().flat_map(|v| v.to_le_bytes()).collect();
            insert_grid.execute(params![x, z, bytes])?;
            let origin = start(side, [x, z]);
            let grid = Lattice::new(origin, SIDE as usize, halo as usize, heights);
            let block = SIDE as usize / STEP;
            for j in 0..block {
                for i in 0..block {
                    let at =
                        origin + (DVec2::new(i as f64, j as f64) + DVec2::splat(0.5)) * STEP as f64;
                    let pixel = (z as usize * block + j) * width + x as usize * block + i;
                    overview[pixel] =
                        (grid.height(at) * 255. / f64::from(terrain.peak)).round() as u8;
                }
            }
            let mut here = Vec::new();
            for (id, mut site, mut roll) in candidates(recipe, [x, z]) {
                let prop = site.prop.unwrap();
                let mut offset = || f64::from(roll.pick(SIDE as u32 * 4)) / 4.;
                let found = (0..256).any(|_| {
                    site.center = origin + DVec2::new(offset(), offset());
                    if !site.on_slope(prop, &grid, |p| grid.height(p)) {
                        return false;
                    }
                    let setback = site.setback();
                    pass.check_plot(&id, &site).is_ok()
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
                here.push(site.setback());
            }
            recent.insert([x, z], here);
        }
    }
    tx.execute_batch("CREATE TABLE overview(heights BLOB NOT NULL)")?;
    tx.execute("INSERT INTO overview VALUES(?)", [overview])?;
    Ok(ceiling)
}

fn samples(terrain: Relief, origin: DVec2, max: f32, halo: i32) -> Vec<f32> {
    let mut samples = Vec::with_capacity(((SIDE + 1 + 2 * halo) as usize).pow(2));
    for z in -halo..=SIDE + halo {
        for x in -halo..=SIDE + halo {
            let p = origin + DVec2::new(x.into(), z.into());
            samples.push(if p.abs().max_element() >= f64::from(terrain.half()) {
                0.
            } else {
                (terrain.sample(p) / max) * terrain.peak
            });
        }
    }
    samples
}

// One 384 m sector owns one recipe's scenery budget. A slot chooses
// its region before searching for a plot; adding rocks cannot reseed trees.
fn candidates(recipe: Recipe, [x, z]: Key) -> impl Iterator<Item = (String, Site, Stream)> {
    const EDGE: i32 = 384 / SIDE;
    let sector = (z / EDGE * (i32::from(recipe.side) / 384) + x / EDGE) as u32;
    let local = (z % EDGE * EDGE + x % EDGE) as u32;
    [("tree", recipe.trees, 0), ("rock", recipe.rocks, 256)]
        .into_iter()
        .flat_map(move |(kind, n, base)| {
            (0..u32::from(n)).filter_map(move |i| {
                let slot = 1000 + sector * 512 + base + i;
                let mut roll = Stream::new(recipe.seed, slot);
                if roll.pick((EDGE * EDGE) as u32) != local {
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
                    .chain(&header.paths)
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
