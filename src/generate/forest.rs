use super::*;
use crate::geometry::Standing;
use crate::{Motion, MotionStatus, Part, Route};
use glam::{DVec2, DVec3};

fn forest() -> Recipe {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../scenes/forest.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe
}

fn overlap([lo, hi]: [DVec3; 2], [a, b]: [DVec3; 2]) -> bool {
    hi.cmpge(a).all() && b.cmpge(lo).all()
}

// Reconstruct the old saves without storing 100 full maps. Only the scatter
// saw single-door buildings in 9b4bf2b; the exported sites were already kit.
fn previous_plan(recipe: Recipe) -> World {
    let mut session = Session::default();
    recipe.town(&mut session).unwrap();
    let mut world = session.world;
    let plots = std::mem::take(&mut world.sites);
    for (id, kit) in &plots {
        assert!(kit.construction.is_some());
        let mut original = Site::new(kit.center.to_array(), kit.size.to_array(), kit.door);
        original.door_angle = Some(90.);
        original.landmark = kit.landmark;
        original.vary_building(kit.asset_seed.unwrap()).unwrap();
        world.place(id.clone(), original).unwrap();
        let old = &world.sites[id];
        // The fit may change only these three building fields.
        let mut expected = old.plan.clone();
        expected.construction = kit.construction;
        expected.wall_height = kit.wall_height;
        expected.roof_rise = kit.roof_rise;
        assert_eq!(
            serde_json::to_value(expected).unwrap(),
            serde_json::to_value(&kit.plan).unwrap(),
            "{id}"
        );
        assert_eq!(old.entrance(), kit.entrance());
        let bounds = crate::routes::projection(old.model.bounds);
        let roof = crate::routes::projection(kit.model.bounds);
        assert!(
            bounds.min.cmple(roof.min).all() && bounds.max.cmpge(roof.max).all(),
            "{id}"
        );
    }
    recipe.scatter(&mut world).unwrap();
    world.sites.extend(plots);
    world
}

fn reload_plan(world: &World) -> Session {
    let bytes = serde_json::to_vec(world).unwrap();
    let mut reload = Session::default();
    reload
        .execute(Command::Map {
            plan: serde_json::from_slice(&bytes).unwrap(),
        })
        .unwrap();
    assert!(
        serde_json::to_vec(&world.snapshot()).unwrap()
            == serde_json::to_vec(&reload.world.snapshot()).unwrap()
    );
    for (id, site) in &world.sites {
        assert_eq!(site.model, reload.world.sites[id].model, "{id}");
    }
    reload
}

#[test]
fn planting_changes_only_prop_positions_and_never_rescatters_a_save() {
    let base = forest();
    let cases = (0..100)
        .map(|seed| Recipe { seed, ..base })
        .chain((0..base.homes).map(|homes| Recipe { homes, ..base }));
    for recipe in cases {
        let previous = previous_plan(recipe);
        let world = recipe.build().unwrap();
        if recipe.seed == base.seed && recipe.homes == base.homes {
            // The oak east of the northern approach moved to the south market.
            // A reintroduced refit would otherwise pass the unchanged-route checks.
            assert_eq!(
                previous.sites["tree20"].center.to_array(),
                [1.6484375, -39.]
            );
            assert_eq!(world.sites["tree20"].center.to_array(), [28., 47.]);
        }
        let map = world.snapshot();
        let entrances = 16 * usize::from(recipe.homes + 3);
        assert_eq!(map.paths.len(), entrances);
        assert_eq!(world.sites.len(), entrances + 240 + 36);
        assert_eq!(world.sites.values().filter(|s| s.high_crown).count(), 240);
        assert_eq!(
            world
                .sites
                .values()
                .filter(|s| s.prop == Some(Prop::Boulder))
                .count(),
            36
        );
        let mut before = serde_json::to_value(previous.snapshot()).unwrap();
        for (id, site) in &world.sites {
            if site.prop.is_some() {
                before["sites"][id]["center"] = serde_json::to_value(site.center).unwrap();
            }
        }
        // Includes authored and generated roads, all paths and every building field.
        assert!(before == serde_json::to_value(&map).unwrap(), "{recipe:?}");
        for (&id, path) in &map.paths {
            let path = path.as_ref().unwrap();
            assert!(path.len() >= 2, "{recipe:?} {id}");
            let bounds = crate::routes::projection(world.sites[id].model.bounds);
            for tree in world.sites.values().filter(|s| s.high_crown) {
                assert!(!tree.obstructs(path, 3.5), "{recipe:?} {id}");
                assert!(!tree.crown_envelope().overlaps(bounds), "{recipe:?} {id}");
            }
        }
        reload_plan(&previous);
        reload_plan(&world);
    }
}

fn check(seed: u32) {
    let recipe = Recipe { seed, ..forest() };
    let world = recipe
        .build()
        .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
    let map = world.snapshot();
    assert_eq!(map.paths.len(), 112);
    for (id, path) in &map.paths {
        assert!(path.is_some(), "seed {seed}: {id}");
        let entry = world.doorway(id, 0.6, 1.8).unwrap();
        assert!(entry.hit.is_none(), "seed {seed}: {id}: {:?}", entry.hit);
        if *id != "bakery" {
            let trip = Motion::forecast_on(
                &world,
                Route::Between {
                    from: "bakery".into(),
                    to: id.to_string(),
                },
                2.,
                0.6,
                1.8,
                crate::motion::Between::Map(&map),
            )
            .unwrap();
            assert_eq!(trip.status, MotionStatus::Arrived, "seed {seed}: {id}");
        }
    }

    let buildings: Vec<_> = world.sites.values().filter(|s| s.door.is_some()).collect();
    let mut crowns = Vec::new();
    let mut interlocks = 0;
    for tree in world.sites.values().filter(|s| s.high_crown) {
        let crown = tree.model.tree.as_ref().unwrap().crown;
        assert!(buildings.iter().all(|s| !overlap(crown, s.model.bounds)));
        assert!(
            map.roads()
                .chain(map.paths.values().flatten())
                .all(|p| !tree.blocks(p))
        );
        interlocks += crowns
            .iter()
            .filter(|&&other| overlap(crown, other))
            .count();
        crowns.push(crown);
    }
    assert_eq!(crowns.len(), 240);
    assert!(
        interlocks > 100,
        "seed {seed}: {interlocks} overlapping pairs"
    );
    let standing = world.standing();
    check_verges(&world, &standing, recipe.roadside);

    // Sample the verge of a real market street under the first tree.
    let DVec2 { x, y: z } = world.sites["tree1"].center;
    let lane = world.roads["market-1"][0].y;
    let verge = lane + (z - lane).signum() * 0.6;
    let rain = standing.shelter([x, 1., verge], [0.; 2]).unwrap().unwrap();
    assert_eq!(rain.site, "tree1");
    assert!(matches!(rain.part, Part::Foliage | Part::Trunk));
    let size = [0.8, 3., 0.8];
    let sweep = |a, b| standing.sweep(a, b, size).unwrap();
    assert!(sweep([x - 1., 1.72, verge], [x + 1., 1.72, verge]).is_none());
    let hit = sweep([x, 1.72, lane], [x, 1.72, z]).unwrap();
    assert_eq!((hit.site.as_str(), hit.part), ("tree1", Part::Trunk));
}

fn check_verges(world: &World, standing: &Standing, count: u8) {
    let map = world.snapshot();
    for i in 1..=count {
        let tree = &world.sites[&format!("tree{i}")];
        assert!(
            map.paths
                .values()
                .flatten()
                .all(|p| !tree.obstructs(p, 3.5))
        );
    }
    // Both verge tracks and the centre, on every pinned segment.
    for road in map.roads() {
        for pair in road.windows(2) {
            let normal = (pair[1] - pair[0]).normalize().perp();
            for offset in [-0.6, 0., 0.6] {
                let at = |p: DVec2| {
                    let p = p + normal * offset;
                    [p.x, 1.72, p.y]
                };
                let hit = standing
                    .sweep(at(pair[0]), at(pair[1]), [0.8, 3., 0.8])
                    .unwrap();
                assert!(hit.is_none(), "{pair:?}: {hit:?}");
            }
        }
    }
}

#[test]
fn street_verges_clear_kit_rerolls_and_loaded_approaches() {
    let mut session = Session::default();
    for line in include_str!("../../scenes/street-verge.jsonl").lines() {
        session
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    let original = session.world.clone();
    let before = original.snapshot();
    assert_eq!(before.paths.len(), 7);
    for (id, landmark) in [
        ("mill", Landmark::Sails),
        ("bakery", Landmark::TwinStacks),
        ("store", Landmark::Lantern),
    ] {
        assert_eq!(original.sites[id].landmark, Some(landmark));
    }
    for seed in 0..32 {
        for id in original.sites.keys() {
            session
                .execute(Command::Vary {
                    id: id.clone(),
                    seed,
                })
                .unwrap();
        }
        let world = &session.world;
        check_verges(world, &world.standing(), 2);
        let after = world.snapshot();
        assert_eq!(before.paths, after.paths);
        assert_eq!(before.generated_roads, after.generated_roads);
        for id in before.paths.keys() {
            let building = &world.sites[*id];
            assert!(building.construction.is_some());
            assert_eq!(building.landmark, original.sites[*id].landmark);
            for name in ["tree1", "tree2"] {
                let crown = world.sites[name].model.tree.as_ref().unwrap().crown;
                assert!(!overlap(crown, building.model.bounds), "{name} {id} {seed}");
            }
            let trip = Motion::forecast(world, Route::Path(id.to_string()), 2., 0.8, 1.8).unwrap();
            assert_eq!(trip.status, MotionStatus::Arrived, "{id} {seed}");
        }
    }
}

#[test]
fn planting_reserves_room_for_a_future_sail() {
    let mut session = Session::default();
    session
        .execute(serde_json::from_str(include_str!("../../scenes/street.jsonl")).unwrap())
        .unwrap();
    let mut home = session.world.sites["home1"].plan.clone();
    home.center = DVec2::ZERO;
    home.size = DVec2::splat(4.);
    home.door = Some(Side::South);
    // Outside the current eave, but 60 cm past the wall would clip
    // the axle cap if the player selected Sails.
    let mut oak = Site::new([4.6, 0.], [4.; 2], None);
    oak.prop = Some(Prop::Oak);
    oak.high_crown = true;
    let mut world = World::default();
    world.place("house".into(), home.clone()).unwrap();
    assert!(
        world
            .place("oak".into(), oak.clone())
            .unwrap_err()
            .contains("building")
    );
    let mut reverse = World::default();
    reverse.place("oak".into(), oak).unwrap();
    assert!(
        reverse
            .place("house".into(), home)
            .unwrap_err()
            .contains("building")
    );
}

#[test]
fn slopes_keep_cargo_clear_after_refitting_the_terrain() {
    let recipe = Recipe {
        landscape: Landscape::Highlands,
        seed: 73,
        forest: true,
        homes: 4,
        trees: 240,
        rocks: 64,
        ..Recipe::default()
    };
    let mut world = recipe.build().unwrap();
    for seed in [73, 74] {
        if seed != recipe.seed {
            world
                .set_terrain(
                    crate::Relief {
                        seed,
                        ..recipe.highland_relief()
                    },
                    None,
                )
                .unwrap();
        }
        check_crown_clearance(&world);
    }
}

#[test]
fn wet_forest_follows_a_release_without_moving_roots_into_water() {
    let Command::Generate { mut recipe } =
        serde_json::from_str(include_str!("../../tests/fixtures/river-pass.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe.forest = true;
    let mut session = Session::default();
    session.execute(Command::Generate { recipe }).unwrap();
    let before = session.world.clone();
    let mut plan = recipe.hydrology.unwrap();
    plan.spillway.release_lps = 2600;
    session.execute(Command::Hydrology { plan }).unwrap();
    let release = session.world.clone();
    let mut relief = recipe.highland_relief();
    relief.peak = 13.;
    session.execute(Command::Relief { plan: relief }).unwrap();
    let peak = session.world.clone();
    assert_eq!(peak.relief.as_ref().unwrap().plan, relief);
    relief.seed = 75;
    session.execute(Command::Relief { plan: relief }).unwrap();
    let reseeded = &session.world;
    assert_eq!(reseeded.relief.as_ref().unwrap().plan, relief);
    for world in [&before, &release, &peak, reseeded] {
        check_crown_clearance(world);
        let grid = &world.relief.as_ref().unwrap().grid;
        let mut trees = 0;
        for (id, site) in &world.sites {
            if site.high_crown {
                trees += 1;
                assert!(
                    !grid.wet_footprint(site.center, site.center, site.size),
                    "{id}"
                );
            }
        }
        assert_eq!(trees, 240);
    }
    for (before, after) in [(&before, &release), (&release, &peak), (&peak, reseeded)] {
        assert_eq!(after.hydrology, Some(plan));
        check_refits(before, after);
    }
}

// Generated stands are re-derived on the new land: every crown fits the
// ground it now stands on, and at least one tree moved or refit.
fn check_refits(before: &World, after: &World) {
    let mut refits = 0;
    for (id, site) in &after.sites {
        let Some(tree) = &site.model.tree else {
            continue;
        };
        let old = &before.sites[id];
        let rebuilt = after.assemble(id, site.plan.clone());
        assert_eq!(
            tree.crown,
            rebuilt.model.tree.as_ref().unwrap().crown,
            "{id}"
        );
        if site.center != old.center || tree.crown != old.model.tree.as_ref().unwrap().crown {
            refits += 1;
        }
    }
    assert!(refits > 0);
}

fn check_crown_clearance(world: &World) {
    let standing = world.standing();
    let mut uphill = 0;
    for (id, site) in &world.sites {
        let Some(tree) = &site.model.tree else {
            continue;
        };
        let root = world.surface(site.center).0;
        let envelope = site.crown_envelope();
        let lo = (envelope.min - 1.).floor().as_ivec2();
        let hi = (envelope.max + 1.).ceil().as_ivec2();
        // Independent oracle, including terrain across lattice seams.
        for z in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let y = world.surface(DVec2::new(x.into(), z.into())).0;
                assert!(
                    tree.crown[0].y > y + 3. + crate::geometry::BODY_CLEARANCE,
                    "{id}"
                );
            }
        }
        // Check actual swept bodies alongside each trunk on all four
        // sides. Slopes themselves may impede travel, never the head.
        for d in [DVec2::X, DVec2::Y, -DVec2::X, -DVec2::Y] {
            let p = site.center + d * 1.2;
            let at = |q: DVec2| [q.x, world.surface(q).0 + 1.72, q.y];
            uphill += usize::from(world.surface(p).0 > root + 0.2);
            let delta = d.perp() * 0.25;
            // Start the inner side of the cargo 1 mm off the actual
            // trunk face. Sweep radially under the whole limb, including
            // the low inner end and the shortest (3.25 m plot) oaks.
            let trunk = site.trunk();
            let radius = (trunk.max - trunk.min).x * 0.5;
            let start = (trunk.min + trunk.max) * 0.5 + d * (radius + 0.301);
            for (from, to) in [(start, p), (p - delta, p + delta)] {
                let hit = standing.sweep(at(from), at(to), [0.6, 3., 0.6]).unwrap();
                assert!(
                    !matches!(hit, Some(ref h) if h.part == Part::Foliage
                        || (h.part == Part::Trunk && h.site == *id)),
                    "{id}: {hit:?}"
                );
            }
        }
    }
    assert!(uphill > 20);
}

#[test]
fn maximum_verges_and_rocks_leave_roads_open() {
    let recipe = Recipe {
        roadside: 64,
        rocks: 64,
        ..forest()
    };
    let world = recipe.build().unwrap();
    assert_eq!(world.sites.len(), 112 + 240 + 64);
    check_verges(&world, &world.standing(), recipe.roadside);
}

#[test]
fn forest_entrances() {
    for seed in 0..200 {
        check(seed);
    }
}

#[test]
fn all_crown_variations_fit_the_same_plan() {
    let mut session = Session::default();
    session
        .execute(Command::Generate { recipe: forest() })
        .unwrap();
    let original = session.world.clone();
    let svg = original.snapshot().svg();
    assert_eq!(svg.matches("fill-opacity=\".12\"").count(), 240);
    for (id, tree) in original.sites.iter().filter(|(_, s)| s.high_crown) {
        let envelope = tree.crown_envelope();
        let trunk = tree.trunk();
        for species in [Prop::Oak, Prop::Fir] {
            let mut site = tree.plan.clone();
            site.prop = Some(species);
            session
                .execute(Command::Site {
                    id: id.clone(),
                    site,
                })
                .unwrap();
            for delta in 1..=20 {
                let seed = tree.asset_seed.unwrap().wrapping_add(delta);
                session
                    .execute(Command::Vary {
                        id: id.clone(),
                        seed,
                    })
                    .unwrap();
                let placed = &session.world.sites[id];
                let actual = placed.model.tree.as_ref().unwrap();
                let ground = crate::routes::projection(actual.trunk);
                assert_eq!((ground.min, ground.max), (trunk.min, trunk.max));
                for part in [actual.trunk, actual.crown] {
                    let b = crate::routes::projection(part);
                    assert!(
                        envelope.min.cmple(b.min).all() && envelope.max.cmpge(b.max).all(),
                        "{id}, {species:?}, {seed}"
                    );
                }
            }
        }
    }
    assert_eq!(original.snapshot().paths, session.world.snapshot().paths);
}

#[test]
fn plans_replay_without_scatter_and_adding_trees_preserves_slots() {
    let recipe = forest();
    let world = recipe.build().unwrap();
    let bytes = serde_json::to_vec(&world).unwrap();
    assert!(bytes == serde_json::to_vec(&recipe.build().unwrap()).unwrap());
    let mut session = reload_plan(&world);

    let sparse = Recipe {
        trees: 100,
        rocks: 0,
        ..recipe
    }
    .build()
    .unwrap();
    assert_eq!(sparse.roads, world.roads);
    assert_eq!(sparse.snapshot().paths, world.snapshot().paths);
    for (id, site) in sparse.sites {
        assert_eq!(
            serde_json::to_value(site).unwrap(),
            serde_json::to_value(&world.sites[&id]).unwrap(),
            "{id}"
        );
    }

    for invalid in [
        Recipe {
            roadside: 65,
            ..recipe
        },
        Recipe {
            trees: 47,
            ..recipe
        },
        Recipe {
            landscape: Landscape::Highlands,
            ..recipe
        },
        Recipe {
            landscape: Landscape::Meadow,
            forest: true,
            ..Recipe::default()
        },
    ] {
        assert!(
            session
                .execute(Command::Generate { recipe: invalid })
                .is_err()
        );
        assert!(bytes == serde_json::to_vec(&session.world).unwrap());
    }
}

#[test]
fn only_the_trunk_diverts_a_footpath() {
    let mut session = Session::default();
    let mut home = Site::new([0., 0.], [5., 5.], Some(Side::South));
    home.door_angle = Some(90.);
    session.world.place("home".into(), home.clone()).unwrap();
    session
        .execute(Command::Road {
            id: "lane".into(),
            level: None,
            points: vec![[-10., 12.], [10., 12.]],
            earthwork: None,
            deck: None,
        })
        .unwrap();
    let original = session.world.clone();
    let path = |w: &World| w.snapshot().paths["home"].clone().unwrap();
    let mut tree = Site::new([1.5, 8.], [4.; 2], None);
    tree.prop = Some(Prop::Oak);
    tree.high_crown = true;
    session.world.place("oak".into(), tree.clone()).unwrap();
    assert!(
        session
            .world
            .shelter([0., 1., 8.], [0.; 2])
            .unwrap()
            .is_some()
    );
    session
        .execute(Command::Vary {
            id: "oak".into(),
            seed: 42,
        })
        .unwrap();
    assert_eq!(path(&original), path(&session.world));
    tree.center.x = 0.;
    session
        .execute(Command::Site {
            id: "oak".into(),
            site: tree.clone(),
        })
        .unwrap();
    assert_ne!(path(&original), path(&session.world));
    let trip = Motion::forecast(&session.world, Route::Path("home".into()), 2., 0.6, 1.8).unwrap();
    assert_eq!(trip.status, MotionStatus::Arrived);
    tree.center.y = 12.;
    assert!(session.world.place("oak".into(), tree.clone()).is_err());
    session
        .execute(Command::Remove { id: "oak".into() })
        .unwrap();
    assert!(
        serde_json::to_vec(&original.snapshot()).unwrap()
            == serde_json::to_vec(&session.world.snapshot()).unwrap()
    );

    // The trunk clears the parcel and setback. Reject the crown against
    // the assembled building in either insertion order.
    tree.center = DVec2::new(5., 0.);
    tree.size = DVec2::splat(7.);
    assert!(
        session
            .world
            .place("oak".into(), tree.clone())
            .unwrap_err()
            .contains("building")
    );
    let mut reverse = World::default();
    reverse.place("oak".into(), tree).unwrap();
    assert!(
        reverse
            .place("home".into(), home)
            .unwrap_err()
            .contains("building")
    );
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "extended forest sweep"]
fn forest_sweep() {
    for seed in 200..2000 {
        check(seed);
    }
}

#[test]
fn forest_placement_work() {
    for dense in [false, true] {
        let mut recipe = forest();
        if !dense {
            recipe.forest = false;
            recipe.roadside = 0;
        }
        ATTEMPTS.set(0);
        crate::routes::PAIRS.set(0);
        let world = recipe.build().unwrap();
        let n = world
            .sites
            .values()
            .filter(|site| {
                matches!(site.prop, Some(Prop::Oak | Prop::Fir))
                    && site.center.x.abs() <= 36.
                    && (-86. ..=-60.).contains(&site.center.y)
            })
            .count();
        eprintln!(
            "forest={dense}: {n} trees in 1872 m²; {} sites, {} attempts, {} pairs",
            world.sites.len(),
            ATTEMPTS.get(),
            crate::routes::PAIRS.get()
        );
        if dense {
            assert!(n >= 150);
        }
    }
}
