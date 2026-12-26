//! Repeat the street checks on the actual placed sections, not just
//! representative houses. Include attachments in contact and clearance
//! checks; only the chimney or landmark may break the tile envelope.
use super::*;
use crate::{Command, Motion, MotionStatus, Recipe, Route, spatial::projection};

fn building(id: &str, placed: &crate::PlacedSite, seed: u32) {
    let c = placed.construction.unwrap();
    let mill = id.split('-').next() == Some("mill");
    assert_eq!(c.archetype == crate::kit::shape("mill"), mill);
    assert_eq!(placed.landmark == Some(Landmark::Sails), mill);
    let store = id.split('-').next() == Some("store");
    assert_eq!(c.archetype == crate::kit::shape("store"), store);
    assert_eq!(placed.landmark == Some(Landmark::Lantern), store);
    if store {
        assert_eq!(
            (c.plaster, c.tile),
            (crate::Finish::Sage, crate::Finish::Slate)
        );
        assert_ne!(c.side_bay, Bay::Solid);
        let cap = &placed.model.pieces[placed.model.shell_end..];
        let faces: Vec<_> = cap
            .iter()
            .filter_map(|(shape, paint)| matches!(shape, Shape::Triangle(_)).then_some(*paint))
            .collect();
        assert!((4..=8).contains(&faces.len()));
        assert!(faces.iter().all(|paint| *paint == c.tile.paint()));
    }
    assert_eq!(c.eave_lip, Some(kit().unwrap().town_eave_lip));
    assert_eq!(c.crown_clearance, crate::CrownClearance::Model);
    assert_eq!(placed.door_angle, Some(90.));

    let pieces = parts(&placed.model);
    let shell = &pieces[..placed.model.shell_end];
    let tile = c.tile.paint();
    let (wall, trim) = envelope::protrusions(shell, tile);
    assert!(
        wall <= EPS && trim <= EPS,
        "{seed} {id}: protrusion {wall} {trim}"
    );
    assert!(
        envelope::closed_top(placed, shell, tile),
        "{seed} {id}: open roof"
    );

    let mut audit = Audit::default();
    let mut plan = placed.plan.clone();
    for angle in ANGLES {
        plan.door_angle = Some(angle);
        let rebuilt;
        let model = if angle == 90. {
            placed.model.as_ref()
        } else {
            rebuilt = Model::build(id, &plan, 0., 0.);
            &rebuilt
        };
        inspect(&plan, model, &mut audit, kit().unwrap(), 0.);
        if angle == 0. {
            let gaps = unsealed_strips(&plan, &parts(model));
            assert!(gaps.is_empty(), "{seed} {id}: {gaps:?}");
        }
    }
    assert_eq!(audit, Audit::default(), "{seed} {id}");
}

#[test]
#[ignore = "all poses, both loads and every joint in 100 forest towns; run in release mode"]
fn planted_wards() {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../../scenes/forest.jsonl")).unwrap()
    else {
        unreachable!()
    };
    let mut count = 0;
    let (mut towns, mut distinct, mut mills, mut south) = (0, 0, 0, 0);
    let mut bays = [[0; 3]; 4];
    for seed in 0..100 {
        let world = Recipe { seed, ..recipe }.build().unwrap();
        // Count exact dimensions within each town, not across the whole sweep.
        let mut sizes = std::collections::BTreeSet::new();
        towns += 1;
        let map = world.snapshot();
        assert_eq!(map.paths.len(), 112);
        let trees: Vec<_> = world.sites.values().filter(|s| s.high_crown).collect();
        assert_eq!(trees.len(), 240);
        for (&id, path) in &map.paths {
            let path = path.as_ref().unwrap();
            let site = &world.sites[id];
            building(id, site, seed);
            sizes.insert((
                site.size.to_array().map(f64::to_bits),
                site.wall_height.unwrap().to_bits(),
                site.roof_rise.unwrap().to_bits(),
            ));
            if site.landmark == Some(Landmark::Sails) {
                mills += 1;
                south += usize::from(site.door == Some(Side::South));
            }
            let role = match id.split('-').next().unwrap() {
                "bakery" => 1,
                "store" => 2,
                "mill" => 3,
                _ => 0,
            };
            let bay = match site.construction.unwrap().side_bay {
                Bay::Window => 0,
                Bay::Slit => 1,
                Bay::Solid => 2,
                Bay::Loading => unreachable!("loading bays fit the entrance only"),
            };
            bays[role][bay] += 1;
            let bounds = projection(site.model.bounds);
            for tree in &trees {
                assert!(
                    !tree.obstructs(path, 3.5),
                    "{seed} {id}: trunk at {}",
                    tree.center
                );
                assert!(
                    !tree.crown_envelope().overlaps(bounds),
                    "{seed} {id}: crown at {}",
                    tree.center
                );
            }
            for width in [0.6, 0.8] {
                let route = Route::Between {
                    from: if id == "bakery" { "mill" } else { "bakery" }.into(),
                    to: id.into(),
                };
                let trip = Motion::forecast_on(
                    &world,
                    route,
                    2.,
                    width,
                    1.8,
                    crate::motion::Between::Map(&map),
                )
                .unwrap();
                assert_eq!(
                    trip.status,
                    MotionStatus::Arrived,
                    "{seed} {id} width {width}"
                );
            }
            count += 1;
        }
        distinct += sizes.len();
    }
    eprintln!(
        "{count} planted ward buildings × {} poses; {} arrivals",
        ANGLES.len(),
        count * 2
    );
    assert_eq!(count, 100 * 112);
    assert_eq!(
        [towns, count, distinct, mills, south],
        [100, 11_200, 11_199, 1_600, 1_600]
    );
    eprintln!("window/slit/solid by home, bakery, store, mill: {bays:?}");
    for row in &bays[..2] {
        let fraction = row[2] as f64 / row.iter().sum::<usize>() as f64;
        assert!((0.10..0.15).contains(&fraction));
    }
}
