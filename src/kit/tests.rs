use super::*;
use crate::{
    Camera, Command, Landmark, Landscape, Motion, MotionStatus, Part, Recipe, Reply, Route,
    Session, Side, World,
};
use serde_json::{Value, json};

fn recipe() -> Recipe {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../scenes/street.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe
}

fn street(seed: u32) -> Session {
    let mut session = Session::default();
    session
        .execute(Command::Generate {
            recipe: Recipe { seed, ..recipe() },
        })
        .unwrap();
    session
}

#[test]
fn wall_fittings_are_shared_attached_parts_not_roofs_or_stock() {
    use crate::geometry::Model;
    let kit = kit().unwrap();
    for (kind, part, size) in [
        ("bakery", "carved loaf bracket", [6.; 2]),
        ("store", "loading hood", [6.; 2]),
        ("store", "loading hood", [4.; 2]),
    ] {
        let mut site = Site::new([0.; 2], size, Some(Side::South));
        kit.roll_fitted(&mut site, shape(kind), 73);
        site.landmark = kit.building(shape(kind)).landmark;
        site.door_angle = Some(90.);
        let intact = Model::build("equipment", &site, 0., 0.);
        let limit = site.size * 0.5 + glam::DVec2::splat(0.75);
        let part = parts::parts().id(part);
        let fittings: Vec<_> = intact
            .placements
            .iter()
            .filter(|p| p.part == part)
            .collect();
        assert!(fittings.len() >= 2, "{kind} needs opposite-face cues");
        for fitting in fittings {
            let [lo, hi] = parts::parts().bounds(part, fitting.half);
            for x in [lo.x, hi.x] {
                for z in [lo.z, hi.z] {
                    let p = fitting.center + fitting.units[0] * x + fitting.units[2] * z;
                    assert!(
                        glam::DVec2::new(p.x.abs().into(), p.z.abs().into())
                            .cmple(limit)
                            .all()
                    );
                }
            }
            assert!(intact.spans.iter().any(|s| {
                WALLS.contains(&s.name)
                    && s.range.start <= fitting.pieces.start
                    && s.range.end >= fitting.pieces.end
            }));
            assert!(intact.sections.iter().any(|s| {
                s.part == Part::Wall
                    && s.range.start <= fitting.pieces.start
                    && s.range.end >= fitting.pieces.end
            }));
        }
        site.broken = WALLS.iter().map(|s| (*s).into()).collect();
        let broken = Model::build("equipment", &site, 0., 0.);
        assert!(!broken.placements.iter().any(|p| p.part == part));
        site.broken.clear();
        assert_eq!(intact, Model::build("equipment", &site, 0., 0.));
        let mut world = World::default();
        world.place("equipment".into(), site).unwrap();
        assert!(world.doorway("equipment", 0.6, 1.8).unwrap().hit.is_none());
    }
}

#[test]
fn wall_fittings_leave_joined_wing_choices_unchanged() {
    let kit = kit().unwrap();
    let mut data: Value =
        serde_json::from_str(include_str!("../../assets/buildings.json")).unwrap();
    for building in data["shapes"].as_array_mut().unwrap() {
        building.as_object_mut().unwrap().remove("wall_fittings");
    }
    let plain = BuildingKit::load(&data.to_string()).unwrap();
    let mut site = Site::new([0.; 2], [6.; 2], Some(Side::South));
    kit.roll_fitted(&mut site, shape("store"), 73);
    site.landmark = Some(Landmark::Lantern);
    let candidates = kit.grown(&site, 16., &mut Stream::new(73, 0));
    assert!(!candidates.is_empty());
    for candidate in candidates {
        let c = candidate.construction.unwrap();
        assert_eq!(
            kit.validate(&candidate, Side::South, c).is_ok(),
            plain.validate(&candidate, Side::South, c).is_ok(),
        );
    }
}

#[test]
fn roof_craft_keeps_resolved_plans_and_real_part_ownership() {
    use crate::geometry::Model;
    let kit = kit().unwrap();
    for (kind, feature, support) in [
        ("store", "turret", "wall_front"),
        ("watermill", "loft", "roof_front"),
        ("bakery", "stack_front", "roof_front"),
    ] {
        let mut site = Site::new([0.; 2], [6.; 2], Some(Side::South));
        kit.roll_fitted(&mut site, shape(kind), 73);
        site.landmark = kit.building(shape(kind)).landmark;
        let intact = Model::build("craft", &site, 0., 0.);
        let roof = intact
            .sections
            .iter()
            .find(|s| s.part == Part::Roof)
            .unwrap();
        assert!(
            roof.range.len() < 180,
            "unbounded roof detail on {kind}: {}",
            roof.range.len()
        );
        assert!(intact.spans.iter().any(|s| s.name == feature));
        // Every added roof primitive participates in physical part ownership.
        for i in roof.range.clone() {
            assert!(
                intact.spans.iter().any(|s| s.range.contains(&i)),
                "{kind} detached detail {i}"
            );
        }
        site.asset_seed = None;
        assert_eq!(intact, Model::build("craft", &site, 0., 0.));
        site.broken = vec![support.into()];
        let damaged = Model::build("craft", &site, 0., 0.);
        assert!(
            !damaged.spans.iter().any(|s| s.name == feature),
            "{kind} kept unsupported work cue"
        );
        site.broken.clear();
        assert_eq!(intact, Model::build("craft", &site, 0., 0.));
    }
}

#[test]
fn street_replays_and_reloads_without_a_random_stream() {
    let mut s = street(recipe().seed);
    let bytes = |world: &World| serde_json::to_vec(world).unwrap();
    assert_eq!(bytes(&s.world), bytes(&street(recipe().seed).world));
    let old = Recipe {
        landscape: Landscape::Meadow,
        ..recipe()
    }
    .build()
    .unwrap();
    for world in [&old, &s.world] {
        let pieces: usize = world
            .sites
            .values()
            .map(|site| site.model.pieces.len())
            .sum();
        eprintln!(
            "{} street: {pieces} pieces",
            if world.sites["mill"].construction.is_some() {
                "kit"
            } else {
                "original"
            }
        );
    }
    assert_eq!(old.snapshot().paths, s.world.snapshot().paths);
    assert_eq!(old.roads, s.world.roads);

    s.execute(Command::Vary {
        id: "mill".into(),
        seed: 98,
    })
    .unwrap();
    let mut restored = Session::default();
    restored
        .execute(Command::Map {
            plan: serde_json::from_slice(&bytes(&s.world)).unwrap(),
        })
        .unwrap();
    let inspect =
        |s: &mut Session| serde_json::to_vec(&s.execute(Command::Inspect {}).unwrap()).unwrap();
    assert_eq!(inspect(&mut s), inspect(&mut restored));
    for (id, site) in &s.world.sites {
        assert_eq!(site.model, restored.world.sites[id].model);
        let mut edited = site.plan.clone();
        edited.asset_seed = None;
        restored
            .execute(Command::Site {
                id: id.clone(),
                site: edited,
            })
            .unwrap();
        assert_eq!(
            site.model, restored.world.sites[id].model,
            "{id} still needs a seed"
        );
    }
}

#[test]
fn each_resolved_choice_edits_geometry_without_rerolling_the_street() {
    let mut s = street(recipe().seed);
    let initial = s.world.clone();
    let snapshot = initial.snapshot();
    let home = &initial.sites["home2"];
    for (field, value) in [
        ("/wall_height", json!(3.0)),
        ("/roof_rise", json!(1.5)),
        ("/construction/front_bay", json!("slit")),
        ("/construction/side_bay", json!("solid")),
        ("/construction/roof", json!("gable")),
        ("/construction/plaster", json!("sage")),
        ("/construction/tile", json!("slate")),
    ] {
        let mut edit = serde_json::to_value(home).unwrap();
        *edit.pointer_mut(field).unwrap() = value;
        edit["op"] = json!("site");
        edit["id"] = json!("home2");
        s.execute(serde_json::from_value(edit).unwrap()).unwrap();
        let site = &s.world.sites["home2"];
        assert_ne!(
            home.model.pieces, site.model.pieces,
            "unused choice {field}"
        );
        assert_eq!(site.asset_seed, home.asset_seed);
        assert_eq!(site.entrance(), home.entrance());
        assert_eq!(s.world.roads, initial.roads);
        assert_eq!(s.world.snapshot().paths, snapshot.paths);
        inside_setback(&s.world, "home2");
    }
}

#[test]
fn open_hall_omits_only_the_roof_section_at_each_orientation() {
    let Command::Map { plan } =
        serde_json::from_str(include_str!("../../scenes/open-hall.jsonl")).unwrap()
    else {
        unreachable!()
    };
    let mut site = plan.sites["hall"].clone();
    site.center = [87., -35.].into();
    for side in [Side::North, Side::East, Side::South, Side::West] {
        site.door = Some(side);
        assert_eq!(site.rise(), 0.);
        let mut closed = site.clone();
        closed.construction.as_mut().unwrap().roof = Roof::Gable;
        closed.roof_rise = Some(2.);
        let mut w = World::default();
        w.place("hall".into(), closed).unwrap();
        let full = w.sites["hall"].model.clone();
        let (roof, rooms) = full.sections.split_last().unwrap();
        assert_eq!(roof.part, Part::Roof);
        w.place("hall".into(), site.clone()).unwrap();
        let open = &w.sites["hall"].model;
        assert_eq!(open.sections, rooms);
        assert_eq!(open.pieces, full.pieces[..roof.range.start]);
        // The 16 cm plate tops out at 3 m. Bounds add its f32 centre
        // and half-height in f64 rather than rounding their sum.
        assert_eq!(open.bounds[1].y, f64::from(2.92_f32) + f64::from(0.08_f32));
    }
}

#[test]
fn walker_reaches_home_past_the_waterwheel() {
    let mut world = World::default();
    let mut mill = Site::new([9., -4.], [6., 7.], Some(Side::West));
    kit().unwrap().roll(&mut mill, shape("watermill"), 73);
    world.place("mill".into(), mill).unwrap();
    world
        .place_road(
            "lane".into(),
            None,
            vec![[0., -16.].into(), [0., 2.].into()],
            None,
        )
        .unwrap();
    // The straight path just grazes the north wall's 75 cm setback,
    // putting a walker's shoulder in the wheel unless the path detours.
    let mut home = Site::new([18., -8.25], [5., 5.], Some(Side::West));
    home.door_angle = Some(90.);
    world.place("home".into(), home).unwrap();
    let trip = Motion::forecast(&world, Route::Path("home".into()), 3., 0.6, 1.8).unwrap();
    assert_eq!(trip.status, MotionStatus::Arrived);
}

#[test]
fn loaded_walker_reaches_the_watermill_across_its_landing() {
    let mut world = World::default();
    let mut mill = Site::new([0., 0.], [5., 5.], Some(Side::East));
    kit().unwrap().roll(&mut mill, shape("watermill"), 73);
    mill.door_angle = Some(90.);
    world.place("mill".into(), mill).unwrap();
    world
        .place_road(
            "lane".into(),
            None,
            vec![[5., -4.].into(), [5., 4.].into()],
            None,
        )
        .unwrap();
    // Beyond the original narrow sill, the walkable deck is also
    // real geometry for inspection and sweeps.
    let deck = world
        .sweep([3.1, 1., 0.], [3.1, 0.1, 0.], [0.02; 3])
        .unwrap()
        .unwrap();
    assert_eq!(deck.part, Part::Floor);
    let trip = Motion::forecast(&world, Route::Path("mill".into()), 2., 0.8, 1.8).unwrap();
    assert_eq!(trip.status, MotionStatus::Arrived);
}

#[test]
fn loaded_walker_reaches_the_store_under_the_canopy_but_roads_clear_its_posts() {
    let mut world = World::default();
    let mut store = Site::new([0., 0.], [5., 5.], Some(Side::South));
    kit().unwrap().roll_fitted(&mut store, shape("store"), 73);
    store.door_angle = Some(90.);
    world.place("store".into(), store).unwrap();
    let lane = |z| vec![[1., z].into(), [5., z].into()];
    assert!(
        world
            .place_road("lane".into(), None, lane(4.), None)
            .is_err()
    );
    world
        .place_road("lane".into(), None, lane(5.), None)
        .unwrap();
    let cover = world.shelter([0., 2.02, 3.5], [0.; 2]).unwrap().unwrap();
    assert_eq!(cover.part, Part::Wall);
    assert!(world.doorway("store", 0.8, 1.8).unwrap().hit.is_none());
    let trip = Motion::forecast(&world, Route::Path("store".into()), 2., 0.8, 1.8).unwrap();
    assert_eq!(trip.status, MotionStatus::Arrived);
}

#[test]
fn invalid_kit_and_site_edits_are_rejected_without_disturbing_session() {
    let mut s = street(5);
    s.execute(Command::Travel {
        route: Route::Doorway("mill".into()),
        speed: 2.,
        width: 0.8,
        height: 1.8,
    })
    .unwrap();
    s.execute(Command::Step { ticks: 10 }).unwrap();
    let active = s.motion().unwrap().clone();
    let original = serde_json::to_value(&s.world).unwrap();
    // Invalid kit parameters (out-of-range dimensions, missing finish/bay references).
    for (path, replacement) in [
        ("/door/width", json!(1.7)),
        ("/shapes/0/wall_cm", json!([490, 300])),
        ("/shapes/1/front_bays", json!(["absent"])),
        ("/frame", json!("unknown")),
    ] {
        let mut data: Value =
            serde_json::from_str(include_str!("../../assets/buildings.json")).unwrap();
        *data.pointer_mut(path).unwrap() = replacement;
        assert!(BuildingKit::load(&data.to_string()).is_err(), "{path}");
    }
    // Invalid site edits leave both the world and an active walk unchanged.
    for (path, replacement) in [
        ("/wall_height", json!(2.)),
        ("/construction/roof", json!("unknown_roof")),
        ("/size", json!([3.9, 5.])),
    ] {
        let mut site = original["sites"]["mill"].clone();
        *site.pointer_mut(path).unwrap() = replacement;
        site["op"] = json!("site");
        site["id"] = json!("mill");
        let res = serde_json::from_value(site)
            .map_err(|e| e.to_string())
            .and_then(|cmd| s.execute(cmd));
        assert!(res.is_err(), "{path}");
    }
    let mut obstacle = Site::new([0.; 2], [4.; 2], None);
    obstacle.construction = s.world.sites["mill"].construction;
    assert!(
        s.execute(Command::Site {
            id: "mill".into(),
            site: obstacle,
        })
        .is_err()
    );
    assert_eq!(serde_json::to_value(&s.world).unwrap(), original);
    assert_eq!(s.motion(), Some(&active));
}

#[test]
fn roll_filters_are_not_save_constraints() {
    let s = street(recipe().seed);
    let bytes = serde_json::to_vec(&s.world).unwrap();
    let mut data: Value =
        serde_json::from_str(include_str!("../../assets/buildings.json")).unwrap();
    data["shapes"][1]["tiles"] = json!(["tile"]);
    data["shapes"][1]["wall_cm"] = json!([510, 520]);
    let narrowed = BuildingKit::load(&data.to_string()).unwrap();
    let plan: crate::Plan = serde_json::from_slice(&bytes).unwrap();
    for site in plan.sites.values() {
        narrowed
            .validate(site, site.door.unwrap(), site.construction.unwrap())
            .unwrap();
    }
    let mut edited = plan.sites["mill"].clone();
    assert_eq!(edited.construction.unwrap().tile, Finish::Slate);
    assert!(edited.wall_height.unwrap() < 5.1);
    let mut restored = Session::default();
    restored.execute(Command::Map { plan }).unwrap();
    assert_eq!(bytes, serde_json::to_vec(&restored.world).unwrap());

    // These are outside the mill roll lists, but all physically fit.
    edited.wall_height = Some(3.6);
    let c = edited.construction.as_mut().unwrap();
    c.roof = Roof::Hip;
    c.front_bay = Bay::Solid;
    c.side_bay = Bay::Solid;
    c.plaster = Finish::Slate;
    c.tile = Finish::Brass;
    restored
        .execute(Command::Site {
            id: "mill".into(),
            site: edited.clone(),
        })
        .unwrap();
    for seed in 0..100 {
        narrowed.roll(&mut edited, shape("mill"), seed);
        let c = edited.construction.unwrap();
        assert!((5.1..=5.2).contains(&edited.wall_height.unwrap()));
        assert_eq!(c.tile, Finish::Tile);
        assert_eq!(c.roof, Roof::Gable);
        assert_ne!(c.front_bay, Bay::Solid);
        assert_ne!(c.side_bay, Bay::Solid);
        assert_ne!(c.plaster, Finish::Slate);
    }
}

#[test]
fn landmarks_never_select_an_archetype() {
    let mut s = street(recipe().seed);
    for (id, kind) in [
        ("mill", shape("mill")),
        ("home1", shape("house")),
        ("store", shape("store")),
    ] {
        let mut original = s.world.sites[id].plan.clone();
        assert_eq!(original.construction.unwrap().archetype, kind);
        let mut reroll = original.clone();
        reroll.vary_building(19).unwrap();
        for mark in [
            None,
            Some(Landmark::Sails),
            Some(Landmark::Lantern),
            Some(Landmark::TwinStacks),
        ] {
            original.landmark = mark;
            s.execute(Command::Site {
                id: id.into(),
                site: original.clone(),
            })
            .unwrap();
            s.execute(Command::Vary {
                id: id.into(),
                seed: 19,
            })
            .unwrap();
            let site = &s.world.sites[id];
            assert_eq!(site.landmark, mark);
            assert_eq!(site.construction, reroll.construction);
            assert_eq!(site.wall_height, reroll.wall_height);
            assert_eq!(site.roof_rise, reroll.roof_rise);
        }
    }
}

#[test]
fn populated_short_streets_still_deliver() {
    for homes in 0..=4 {
        let mut s = Session::default();
        s.execute(Command::Generate {
            recipe: Recipe {
                homes,
                trees: 28,
                rocks: 10,
                ..recipe()
            },
        })
        .unwrap();
        assert_eq!(s.world.sites.len(), 41 + usize::from(homes));
        haul(&mut s, 12);
    }
}

fn inside_setback(world: &World, id: &str) {
    let site = &world.sites[id];
    let radius = site.size * 0.5 + glam::DVec2::splat(0.75);
    for corner in site.model.bounds {
        let offset = glam::DVec2::new(corner.x, corner.z) - site.center;
        assert!(
            offset.abs().cmple(radius).all(),
            "{id}: {offset} outside {radius}"
        );
    }
}

fn sweep(count: u32) {
    let mut changed = 0;
    for seed in 0..count {
        let mut s = street(seed);
        let original = s.world.clone();
        let before = original.snapshot();
        assert_eq!(before.paths.len(), 7);
        for (id, site) in &original.sites {
            assert!(
                before.paths[id.as_str()]
                    .as_ref()
                    .is_some_and(|p| p.len() >= 2)
            );
            inside_setback(&original, id);
            s.execute(Command::Vary {
                id: id.clone(),
                seed,
            })
            .unwrap();
            let edited = &s.world.sites[id];
            assert_eq!(site.center, edited.center);
            assert_eq!(site.size, edited.size);
            assert_eq!(site.door, edited.door);
            assert_eq!(site.entrance(), edited.entrance());
            assert_eq!(site.door_angle, edited.door_angle);
            assert_eq!(site.disconnected, edited.disconnected);
            assert_eq!(site.landmark, edited.landmark);
            assert!(edited.construction.is_some());
            if edited.model.bounds[1].y != site.model.bounds[1].y {
                changed += 1;
            }
            inside_setback(&s.world, id);
            let probe = s.world.doorway(id, 0.6, 1.8).unwrap();
            assert!(probe.hit.is_none(), "seed {seed}, {id}: {probe:?}");
            let cover = s
                .world
                .shelter(probe.sample.into(), [0.; 2])
                .unwrap()
                .unwrap();
            assert_eq!(cover.part, Part::Roof);
            assert_eq!(&cover.site, id);
            assert_eq!(Some(cover), probe.vertical);
            // A neighbour across the lane can catch the driven ray.
            assert!(probe.driven.is_none_or(|hit| hit.site != *id));
            let trip = Motion::forecast(&s.world, Route::Path(id.clone()), 2., 0.6, 1.8).unwrap();
            assert_eq!(trip.status, MotionStatus::Arrived, "seed {seed}, {id}");
            let loaded = s.world.doorway(id, 0.8, 1.8).unwrap();
            assert!(loaded.hit.is_none(), "seed {seed}, {id}: {loaded:?}");
            let from = if id == "bakery" { "mill" } else { "bakery" };
            let trip = Motion::forecast(
                &s.world,
                Route::Between {
                    from: from.into(),
                    to: id.clone(),
                },
                2.,
                0.8,
                1.8,
            )
            .unwrap();
            assert_eq!(
                trip.status,
                MotionStatus::Arrived,
                "loaded seed {seed}, {id}"
            );
        }
        let after = s.world.snapshot();
        assert_eq!(original.roads, s.world.roads);
        assert_eq!(before.generated_roads, after.generated_roads);
        assert_eq!(before.paths, after.paths);
    }
    // A repeat is legal. Check the physical silhouette, not a change of seed.
    assert!(changed > 6 * count);
}

#[test]
fn street_entrances_and_silhouettes() {
    sweep(256);
}

#[test]
#[ignore = "extended street variation and doorway sweep"]
fn street_sweep() {
    sweep(10_000);
}

#[test]
fn street_haul_delivers_every_crate() {
    let mut s = street(recipe().seed);
    haul(&mut s, 12);
}

const SIZES: [[f64; 2]; 5] = [[4., 4.], [4., 16.], [20., 4.], [6., 5.25], [20., 20.]];

#[test]
fn loaded_entrances_fit_all_roofs_and_landmarks() {
    let template = street(25).world.sites["mill"].plan.clone();
    for size in SIZES {
        for side in [Side::North, Side::East, Side::South, Side::West] {
            for form in [Roof::Hip, Roof::Gable] {
                for landmark in [
                    None,
                    Some(Landmark::TwinStacks),
                    Some(Landmark::Lantern),
                    Some(Landmark::Sails),
                ] {
                    let mut s = Session::default();
                    let mut site = template.clone();
                    site.size = size.into();
                    site.door = Some(side);
                    site.landmark = landmark;
                    site.construction.as_mut().unwrap().roof = form;
                    // Opposite doors, 4 m back from a shared centreline.
                    site.center = glam::DVec2::ZERO;
                    let normal = site.entrance().unwrap().0.normalize();
                    let road = normal.perp() * 5.;
                    s.execute(Command::Road {
                        id: "lane".into(),
                        level: None,
                        points: vec![(-road).into(), road.into()],
                        earthwork: None,
                        deck: None,
                    })
                    .unwrap();
                    site.center = -normal * (site.size * 0.5 + glam::DVec2::splat(4.));
                    for id in ["mill", "bakery"] {
                        s.execute(Command::Site {
                            id: id.into(),
                            site: site.clone(),
                        })
                        .unwrap();
                        inside_setback(&s.world, id);
                        for width in [0.8, 0.859] {
                            let probe = s.world.doorway(id, width, 1.8).unwrap();
                            assert!(probe.hit.is_none(), "{site:?} {probe:?}");
                        }
                        assert_eq!(
                            s.world.doorway(id, 0.861, 1.8).unwrap().hit.unwrap().part,
                            Part::Door
                        );
                        site.center = -site.center;
                        site.door = Some(match side {
                            Side::North => Side::South,
                            Side::South => Side::North,
                            Side::West => Side::East,
                            Side::East => Side::West,
                        });
                    }
                    haul(&mut s, 1);
                }
            }
        }
    }
}

#[test]
fn shared_setback_turns_clear_both_open_leaves() {
    use glam::DVec2;
    let template = street(25).world.sites["mill"].plan.clone();
    let sides = [
        (Side::North, -DVec2::Y),
        (Side::East, DVec2::X),
        (Side::South, DVec2::Y),
        (Side::West, -DVec2::X),
    ];
    for (side, n) in sides {
        for (toward_road, t) in sides {
            if t.dot(n) != 0. {
                continue;
            }
            let mut s = Session::default();
            let road = t * 3.05;
            s.execute(Command::Road {
                id: "lane".into(),
                level: None,
                points: vec![(road - n * 5.).into(), (road + n * 5.).into()],
                earthwork: None,
                deck: None,
            })
            .unwrap();
            // a turns immediately at the 75 cm setback. b runs along
            // that line, past both hinges, to the same point on the road.
            let turn = n * 2.75;
            for (id, center, door) in [("a", DVec2::ZERO, side), ("b", turn - t * 5.5, toward_road)]
            {
                let mut site = template.clone();
                site.center = center;
                site.size = DVec2::splat(4.);
                site.door = Some(door);
                s.execute(Command::Site {
                    id: id.into(),
                    site,
                })
                .unwrap();
            }
            let paths = s.world.snapshot().paths;
            assert_eq!(
                paths["a"],
                Some(crate::Road::Plain(vec![n * 2., turn, turn + road]))
            );
            assert_eq!(
                paths["b"],
                Some(crate::Road::Plain(vec![
                    turn - t * 3.5,
                    turn - t * 2.75,
                    turn + road
                ]))
            );
            for width in [0.6, 0.8] {
                for id in ["a", "b"] {
                    let inbound =
                        Motion::forecast(&s.world, Route::Path(id.into()), 2., width, 1.8).unwrap();
                    assert_eq!(
                        inbound.status,
                        MotionStatus::Arrived,
                        "{side:?} {toward_road:?} {id} {width}"
                    );
                    let reverse = inbound.points.iter().rev().map(|p| [p.x, p.z]).collect();
                    let outbound =
                        Motion::forecast(&s.world, Route::Points(reverse), 2., width, 1.8).unwrap();
                    assert_eq!(
                        outbound.status,
                        MotionStatus::Arrived,
                        "{side:?} {toward_road:?} {id} {width}"
                    );
                }
            }
        }
    }
}

#[test]
fn hip_ridge_carries_the_full_shaft_and_sails_clear_the_eave() {
    use crate::geometry::Shape;
    let mut site = street(25).world.sites["bakery"].plan.clone();
    site.center = glam::DVec2::ZERO;
    site.door = Some(Side::South);
    site.construction.as_mut().unwrap().roof = Roof::Hip;
    use glam::Vec3;
    for (size, axis) in [
        ([6., 5.25], Vec3::X),
        ([4.01, 4.], Vec3::X),
        ([4., 4.], Vec3::X),
        ([4., 4.01], Vec3::NEG_Z),
        ([4., 16.], Vec3::NEG_Z),
    ] {
        site.size = size.into();
        let length = site.size.max_element() as f32;
        for (mark, seat) in [
            (Landmark::TwinStacks, (length * 0.24).min(1.6) + 0.41),
            (Landmark::Lantern, 0.94),
            (Landmark::Sails, length * 0.5 - 0.8),
        ] {
            site.landmark = Some(mark);
            let model = crate::geometry::Model::build("test", &site, 0., 0.);
            let ridge = site.wall_height.unwrap() + site.rise();
            // The hip's two top corners are at the ends of the tile ridge.
            let mut ends = Vec::new();
            for &(shape, _) in &model.pieces {
                if let Shape::Triangle(points) = shape {
                    for p in points {
                        if p.y == ridge && p.dot(axis.cross(Vec3::Y)) == 0. {
                            ends.push(p.dot(axis));
                        }
                    }
                }
            }
            assert!(ends.iter().any(|&x| x >= seat));
            assert!(ends.iter().any(|&x| x <= -seat));
            if mark == Landmark::Sails {
                let rim = length * 0.5 + kit().unwrap().lip(Roof::Hip) + 0.075;
                let mut spars = 0;
                let sails = model
                    .spans
                    .iter()
                    .filter(|s| TURRETS.contains(&s.name))
                    .flat_map(|s| &model.pieces[s.range.clone()]);
                for &(shape, _) in sails {
                    if let Shape::Block { center, axes } = shape
                        && axes[0].y != 0.
                        && axes[0].dot(axis.cross(Vec3::Y)) != 0.
                    {
                        assert!(center.dot(axis) - axes[2].dot(axis).abs() > rim);
                        let extent: f32 = axes.iter().map(|a| a.z.abs()).sum();
                        assert!(center.z + extent < size[1] as f32 * 0.5);
                        spars += 1;
                    }
                }
                assert_eq!(spars, 20);
                assert!(model.bounds[1].x < size[0] * 0.5 + 0.75);
                assert!(model.bounds[0].z > -size[1] * 0.5 - 0.75);
            }
        }
    }
}

#[test]
fn both_roofs_cover_the_room_and_the_full_perimeter() {
    let mut s = Session::default();
    let mut site = street(25).world.sites["home1"].plan.clone();
    site.center = glam::DVec2::ZERO;
    site.door = Some(Side::South);
    site.door_angle = Some(0.);
    site.wall_height = Some(2.9);
    site.roof_rise = Some(3.2);
    for size in SIZES {
        site.size = size.into();
        let [x, z] = size.map(|v| v * 0.5);
        for roof in [Roof::Hip, Roof::Gable] {
            site.construction.as_mut().unwrap().roof = roof;
            s.execute(Command::Site {
                id: "roof".into(),
                site: site.clone(),
            })
            .unwrap();
            let check = |at| {
                let hit = s.world.shelter(at, [0.; 2]).unwrap();
                assert_eq!(
                    hit.map(|h| h.part),
                    Some(Part::Roof),
                    "{size:?} {roof:?} at {at:?}"
                );
            };
            if size == [4., 16.] && roof == Roof::Hip {
                check([2.05, 2.5, 0.]);
            }
            // Stay above the floor furnishings and clear of the flue.
            for i in -10..=10 {
                for j in -10..=10 {
                    check([
                        (x - 1.) * f64::from(i) / 10.,
                        2.5,
                        (z - 1.) * f64::from(j) / 10.,
                    ]);
                }
            }
            let lip = f64::from(kit().unwrap().lip(roof)) - 0.001;
            for sign in [-1., 1.] {
                for i in -100..=100 {
                    let t = f64::from(i) / 100.;
                    check([sign * (x + lip), 2., t * (z + lip)]);
                    check([t * (x + lip), 2., sign * (z + lip)]);
                }
            }
        }
    }
}

fn haul(s: &mut Session, count: u16) {
    let trial = json!({"op":"traffic","flows":[{
        "from":"bakery","to":"mill","count":count,"interval_ticks":24,"cargo":"crate"
    }]});
    s.execute(serde_json::from_value(trial).unwrap()).unwrap();
    s.execute(Command::Step { ticks: 3600 }).unwrap();
    let census = s.traffic().unwrap().census();
    assert_eq!(census.blocked, 0);
    assert_eq!(census.arrived, usize::from(count));
    assert_eq!(census.cargo.unwrap().delivered, u32::from(count));
}

#[test]
fn cutaway_and_physical_edit_on_both_roofs() {
    let mut s = street(recipe().seed);
    for (id, form) in [("home2", Roof::Hip), ("home4", Roof::Gable)] {
        let mut site = s.world.sites[id].plan.clone();
        assert_eq!(site.construction.unwrap().roof, form);
        let camera = Camera {
            target: site.center.as_vec2().to_array(),
            tilt: Some(80.),
            yaw: 0.,
            ..Camera::default()
        };
        let pick = |s: &mut Session, cutaway| {
            let Reply::Pick { part, .. } = s
                .execute(Command::Pick {
                    camera: camera.into(),
                    pixel: [480., 300.],
                    cutaway,
                })
                .unwrap()
            else {
                unreachable!()
            };
            part.unwrap()
        };
        let cover = |s: &Session| s.world.doorway(id, 0.6, 1.8).unwrap().vertical.unwrap();
        let before = cover(&s);
        assert_eq!(pick(&mut s, None), Part::Roof);
        assert_ne!(pick(&mut s, Some(id.into())), Part::Roof);
        assert_eq!(cover(&s), before);
        assert_eq!(pick(&mut s, None), Part::Roof);
        site.roof_rise = Some(3.2);
        site.wall_height = Some(4.1);
        s.execute(Command::Site {
            id: id.into(),
            site,
        })
        .unwrap();
        assert!(cover(&s).position.y > before.position.y);
    }
}

#[test]
fn minimum_plot_preserves_the_hinge_and_opt_out() {
    let mut s = street(3);
    for side in [Side::North, Side::East, Side::South, Side::West] {
        for angle in [0., 45., 90.] {
            let mut site = s.world.sites["home1"].plan.clone();
            site.size = glam::DVec2::splat(4.);
            site.door = Some(side);
            site.door_angle = Some(angle);
            site.disconnected = true;
            site.wall_height = Some(2.9);
            site.roof_rise = Some(3.2);
            site.construction.as_mut().unwrap().roof = Roof::Hip;
            let place = |site| Command::Site {
                id: "home1".into(),
                site,
            };
            s.execute(place(site)).unwrap();
            for vary in [false, true] {
                if vary {
                    s.execute(Command::Vary {
                        id: "home1".into(),
                        seed: 43,
                    })
                    .unwrap();
                }
                let edited = &s.world.sites["home1"];
                assert_eq!(edited.door_angle, Some(angle));
                assert!(edited.disconnected);
                inside_setback(&s.world, "home1");
                let probe = s.world.doorway("home1", 0.6, 1.8).unwrap();
                assert_eq!(
                    probe.hit.map(|h| h.part),
                    (angle < 90.).then_some(Part::Door)
                );
                assert_eq!(
                    probe.driven.map(|h| h.part),
                    (angle == 0.).then_some(Part::Door)
                );
            }
        }
    }
}

#[test]
fn separate_building_copies() {
    for line in [
        include_str!("../../scenes/town.jsonl"),
        include_str!("../../scenes/forest.jsonl"),
    ] {
        let Command::Generate { recipe } =
            serde_json::from_str(line.lines().next().unwrap()).unwrap()
        else {
            unreachable!()
        };
        let world = recipe.build().unwrap();
        let buildings: Vec<_> = world.sites.values().filter(|s| s.door.is_some()).collect();
        assert_eq!(buildings.len(), 112);
        assert!(buildings.iter().all(|s| {
            s.construction.is_some_and(|c| {
                c.eave_lip == Some(kit().unwrap().town_eave_lip)
                    && c.crown_clearance == CrownClearance::Model
            })
        }));
        let pieces: usize = buildings.iter().map(|b| b.model.pieces.len()).sum();
        eprintln!("town forest={}: {pieces} building pieces", recipe.forest);
    }
}

#[test]
fn model_clearance_rechecks_eaves_and_new_attachments_against_existing_crowns() {
    // The oak clears the close eaves by 5 cm, but not a new axle.
    let mut home = Site::new([0.; 2], [4.; 2], Some(Side::South));
    kit().unwrap().roll(&mut home, shape("house"), 25);
    home.construction.as_mut().unwrap().eave_lip = Some(kit().unwrap().town_eave_lip);
    let mut oak = Site::new([4.3, 0.], [4.; 2], None);
    oak.prop = Some(crate::Prop::Oak);
    oak.high_crown = true;
    let mut world = World::default();
    world.place("oak".into(), oak.clone()).unwrap();
    // The lip alone never opts out of the attachment reservation.
    assert!(
        world
            .place("b".into(), home.clone())
            .unwrap_err()
            .contains("setback")
    );
    home.construction.as_mut().unwrap().crown_clearance = CrownClearance::Model;
    for seed in 0..16 {
        home.vary_building(seed).unwrap();
        let c = home.construction.unwrap();
        assert_eq!(c.eave_lip, Some(kit().unwrap().town_eave_lip));
        assert_eq!(c.crown_clearance, CrownClearance::Model);
        world.place("b".into(), home.clone()).unwrap();
    }
    let before = serde_json::to_vec(&world).unwrap();
    let mut wider = home.clone();
    wider.construction.as_mut().unwrap().eave_lip = Some(0.35);
    assert!(world.place("b".into(), wider).unwrap_err().contains("tree"));
    assert_eq!(before, serde_json::to_vec(&world).unwrap());
    home.landmark = Some(Landmark::Sails);
    assert!(
        world
            .place("b".into(), home.clone())
            .unwrap_err()
            .contains("tree")
    );
    assert_eq!(before, serde_json::to_vec(&world).unwrap());
    let mut reverse = World::default();
    reverse.place("b".into(), home).unwrap();
    assert!(
        reverse
            .place("oak".into(), oak)
            .unwrap_err()
            .contains("building")
    );
}

#[test]
fn only_the_resolved_lip_controls_door_clearance() {
    let kit = kit().unwrap();
    let mut site = Site::new([0.; 2], [4.; 2], Some(Side::South));
    kit.roll(&mut site, shape("house"), 19);
    site.wall_height = Some(2.6);
    site.roof_rise = Some(2.);
    let mut c = site.construction.unwrap();
    c.roof = Roof::Hip;
    for policy in [CrownClearance::Setback, CrownClearance::Model] {
        c.crown_clearance = policy;
        c.eave_lip = None;
        assert!(
            kit.validate(&site, Side::South, c)
                .unwrap_err()
                .contains("doorway")
        );
        c.eave_lip = Some(kit.town_eave_lip);
        kit.validate(&site, Side::South, c).unwrap();
        for lip in [0.17, 0.36] {
            c.eave_lip = Some(lip);
            assert!(
                kit.validate(&site, Side::South, c)
                    .unwrap_err()
                    .contains("eave_lip")
            );
        }
    }
}

#[test]
fn joined_wings_stand_outside_the_body_under_its_eaves() {
    use crate::geometry::{Model, Shape};
    let mut terrace = Session::default();
    for line in include_str!("../../scenes/terrace.jsonl").lines() {
        terrace
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    // The north door's 8 x 5 m body stands at (1.5, -2). The back wing
    // reaches 4 m south at x 1..5; the left wing 3 m west at z -3.5..-0.5.
    let mut site = terrace.world.sites["range"].plan.clone();
    site.center = glam::DVec2::ZERO;
    let mut w = World::default();
    w.place("range".into(), site.clone()).unwrap();
    let cover = |x, z| w.shelter([x, 2., z], [0.; 2]).unwrap();
    for (x, z) in [(3., 2.5), (-4.5, -2.)] {
        assert_eq!(cover(x, z).map(|h| h.part), Some(Part::Roof));
    }
    assert_eq!(cover(-1., 2.5), None);
    // Just inside the body's back and left walls, above the wings, the
    // rain meets the body's roof: nothing of a wing reaches through.
    let wall = site.wall_height.unwrap() as f64;
    for (x, z) in [(3., 0.26), (-2.26, -2.)] {
        assert!(cover(x, z).unwrap().position[1] > wall);
    }
    // The door stands in the middle of the body's front wall, 1.5 m east
    // of the parcel's centre: a walker from the lane goes straight in.
    let mut open = World::default();
    let mut home = site.clone();
    home.door_angle = Some(90.);
    open.place("range".into(), home).unwrap();
    let lane = vec![[-8., -8.].into(), [8., -8.].into()];
    open.place_road("lane".into(), None, lane, None).unwrap();
    assert!(open.doorway("range", 0.6, 1.8).unwrap().hit.is_none());
    let trip = Motion::forecast(&open, Route::Path("range".into()), 3., 0.6, 1.8).unwrap();
    assert_eq!(trip.status, MotionStatus::Arrived);
    // A wing keeps its own gable whatever roof the body rolls: its ridge
    // runs out to the far end.
    let (eave, rise) = site.construction.unwrap().wings[0].walls(&site.body());
    for roof in [Roof::Gable, Roof::Hip] {
        site.construction.as_mut().unwrap().roof = roof;
        let model = Model::build("range", &site, 0., 0.);
        let far = model.pieces.iter().filter_map(|&(shape, _)| match shape {
            Shape::Triangle(points) => points
                .iter()
                .filter(|p| p.z > 4.4)
                .map(|p| p.y)
                .reduce(f32::max),
            Shape::Block { .. } => None,
        });
        assert_eq!(far.reduce(f32::max), Some(eave + rise), "{roof:?}");
    }
    // The back wall's five bays run x -2.5..5.5. The back wing covers or
    // cuts the eastern three (x 0.7..5.5), which stay solid wall; the two
    // clear bays keep their windows.
    let kit = kit().unwrap();
    let window = parts::parts().id(&kit.window.part);
    let model = Model::build("range", &site, 0., 0.);
    let back: Vec<_> = (model.placements.iter())
        .filter(|p| {
            p.part == window
                && model.sections.iter().any(|s| {
                    s.part == Part::Wall
                        && s.range.start <= p.pieces.start
                        && p.pieces.end <= s.range.end
                })
        })
        .filter(|p| p.units[2] == glam::Vec3::Z && (0.2..1.).contains(&p.center.z))
        .map(|p| p.center.x)
        .collect();
    assert_eq!(back.len(), 2, "{back:?}");
    assert!(back.iter().all(|&x| x < 0.7), "{back:?}");
    let mut c = site.construction.unwrap();
    c.roof = Roof::Gable;
    let wing = |side, offset, width, depth| Wing::new(Plan::Joined, side, offset, width, depth);
    let fits = |site: &Site, c: Construction, wings: &[Wing]| {
        let c = Construction {
            wings: wings.try_into().unwrap(),
            ..c
        };
        kit.validate(site, Side::North, c).is_ok()
    };
    // On an 8 x 9 m parcel: the body's pitch over a wider wing would drop
    // its walls too low, and a wing has to stand within its wall.
    let mut plain = site.clone();
    plain.size = [8., 9.].into();
    for (offset, width, ok) in [(0., 4., true), (0., 6., false), (2.5, 4., false)] {
        let back = wing(Flank::Back, offset, width, 4.);
        assert_eq!(fits(&plain, c, &[back]), ok, "{offset} {width}");
    }
    // One wing per wall, and two wings' eaves may not meet at a corner.
    plain.size = [11., 13.].into();
    let back = wing(Flank::Back, 2., 4., 4.);
    let twice = [back, wing(Flank::Back, -3., 3., 4.)];
    assert!(!fits(&plain, c, &twice));
    plain.size = [11., 9.].into();
    for (offset, ok) in [(1.25, true), (-1.25, false)] {
        let right = wing(Flank::Right, offset, 2.5, 3.);
        assert_eq!(fits(&plain, c, &[back, right]), ok, "{offset}");
    }
    // Nor may a wing stand where a watermill's wheel turns.
    let mut mill = plain.clone();
    kit.roll(&mut mill, shape("watermill"), 73);
    let m = mill.construction.unwrap();
    for (side, ok) in [(Flank::Right, false), (Flank::Left, true)] {
        assert_eq!(fits(&mill, m, &[wing(side, 0., 2.5, 3.)]), ok, "{side:?}");
    }
    // A steep body's eave falls onto a wing ridge set by the default 0.3 m
    // drop. The last two cross between any two points a fixed-step sampler
    // of the roof edges would have tried.
    let mut steep = site.clone();
    steep.size = [8., 8.].into();
    steep.wall_height = Some(6.);
    for (rise, lip) in [(4., Some(0.35)), (3.33, Some(0.208)), (2.38, None)] {
        steep.roof_rise = Some(rise);
        c.eave_lip = lip;
        assert!(
            !fits(&steep, c, &[wing(Flank::Back, 1.5, 2.5, 4.)]),
            "{rise}"
        );
    }
}

#[test]
fn round_wings_close_the_back_in_a_half_circle_under_the_body() {
    use crate::geometry::{Model, Shape};
    let mut terrace = Session::default();
    for line in include_str!("../../scenes/terrace.jsonl").lines() {
        terrace
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    // An 8 x 5 m body facing north at (0, -1.25), with a round end 4 m
    // wide on its back wall: 0.5 m of straight wall, then a half circle
    // of 2 m radius about (1.5, 1.75).
    let mut site = terrace.world.sites["range"].plan.clone();
    site.center = glam::DVec2::ZERO;
    site.size = [8., 7.5].into();
    let c = site.construction.as_mut().unwrap();
    let round = Wing {
        plan: Plan::Round,
        side: Flank::Back,
        offset: 1.5,
        width: 4.,
        depth: 2.5,
    };
    c.wings = [round][..].try_into().unwrap();
    let mut w = World::default();
    w.place("range".into(), site.clone()).unwrap();
    // Rain meets the cone over the half circle, but not on the parcel's
    // corner beyond it: the roof is round, not the strip's rectangle.
    let cover = |x, z| w.shelter([x, 2., z], [0.; 2]).unwrap().map(|h| h.part);
    assert_eq!(cover(1.5, 3.4), Some(Part::Roof));
    assert_eq!(cover(3.4, 3.7), None);
    // Its apex carries the ridge out over the circle's centre, under the
    // body's eaves beyond 1.53 m, and the stone base under the body
    // reaches the wing.
    let (eave, rise) = round.walls(&site.body());
    let model = Model::build("range", &site, 0., 0.);
    let apex = (model.pieces.iter())
        .filter_map(|&(shape, _)| match shape {
            Shape::Triangle(points) => points
                .iter()
                .filter(|p| p.z > 1.6)
                .map(|p| p.y)
                .reduce(f32::max),
            Shape::Block { .. } => None,
        })
        .reduce(f32::max);
    assert!((apex.unwrap() - (eave + rise)).abs() < 1e-3, "{apex:?}");
    assert!(eave + rise < site.wall_height.unwrap());
    let pads = model.footings(&site);
    assert!(pads.iter().any(|p| p.contains([1.5, 3.7].into())));
    // Nothing at ground level, boards, plinth or posts, shows past the
    // round wall line beyond the circle's centre by more than the plinth's
    // and posts' 7 cm lap, for the widest and the narrowest round end.
    for (width, depth) in [(4f32, 2.5f32), (2.5, 2.)] {
        let mut s = site.clone();
        s.size = [8., 5. + f64::from(depth)].into();
        let c = s.construction.as_mut().unwrap();
        let wing = Wing {
            plan: Plan::Round,
            side: Flank::Back,
            offset: 1.5,
            width,
            depth,
        };
        c.wings = [wing][..].try_into().unwrap();
        let center = glam::Vec2::new(1.5, (5. + depth - width) * 0.5);
        let model = Model::build("range", &s, 0., 0.);
        for &(shape, _) in &model.pieces {
            let Shape::Block { center: mid, axes } = shape else {
                continue;
            };
            for k in 0..8 {
                let sign = |bit: u32| if k & bit == 0 { -1. } else { 1. };
                let p = mid + axes[0] * sign(1) + axes[1] * sign(2) + axes[2] * sign(4);
                let flat = glam::Vec2::new(p.x, p.z);
                if p.y < 0.2 && p.z > center.y + 1e-3 {
                    let reach = flat.distance(center) - width * 0.5;
                    assert!(reach < 0.07, "{width} x {depth}: {p} {reach}");
                }
            }
        }
    }
    // Too shallow a strip leaves no straight wall before the half circle.
    let shallow = Wing {
        plan: Plan::Round,
        side: Flank::Back,
        offset: 1.5,
        width: 4.,
        depth: 2.2,
    };
    let c = Construction {
        wings: [shallow][..].try_into().unwrap(),
        ..site.construction.unwrap()
    };
    assert!(kit().unwrap().validate(&site, Side::North, c).is_err());
}

#[test]
fn vehicle_measures_match_the_drawn_body() {
    for (name, v) in &vehicles::VEHICLES.0 {
        let drawn = crate::render::measure_vehicle(name, v).unwrap();
        assert_eq!((v.reach, v.radius, v.half_width), drawn, "{name}");
    }
}
