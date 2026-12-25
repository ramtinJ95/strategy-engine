use glam::DVec3;
use strategy_engine::{Command, Part, Session, Side, Site};

fn workshop() -> Session {
    let plan = serde_json::from_str(include_str!("../../scenes/workshop.json")).unwrap();
    let mut s = Session::default();
    s.execute(Command::Map { plan }).unwrap();
    s
}

#[test]
fn a_gap_can_admit_driven_rain_before_it_admits_a_body() {
    for door in [Side::North, Side::East, Side::South, Side::West] {
        let mut s = Session::default();
        for (angle, blocked, covered) in [(0., true, true), (70., true, false), (90., false, false)]
        {
            let mut site = Site::new([-4., 7.], [6., 6.], Some(door));
            site.door_angle = Some(angle);
            s.execute(Command::Site {
                id: "hut".into(),
                site,
            })
            .unwrap();
            let entry = s.world.doorway("hut", 0.6, 1.8).unwrap();
            assert_eq!(
                entry.hit.as_ref().map(|h| h.part),
                blocked.then_some(Part::Door)
            );
            assert_eq!(entry.vertical.unwrap().part, Part::Roof);
            assert_eq!(entry.driven.map(|h| h.part), covered.then_some(Part::Door));
            let hit = s
                .world
                .sweep(entry.from.into(), entry.to.into(), entry.size.into())
                .unwrap();
            assert_eq!(hit.map(|h| h.distance), entry.hit.map(|h| h.distance));
        }
        let tall = s.world.doorway("hut", 0.6, 2.2).unwrap();
        assert_eq!(tall.hit.unwrap().part, Part::Wall);
        assert!(s.world.doorway("hut", 1.2, 1.8).unwrap().hit.is_some());
    }
}

#[test]
fn cover_follows_the_sloped_panel_and_its_overhang_without_seam_holes() {
    let world = workshop().world;
    for i in -317..=317 {
        let z = f64::from(i) / 100.;
        assert!(
            world.shelter([-2., 1., z], [0., 0.]).unwrap().is_some(),
            "hole at z={z}"
        );
    }
    for z in [0.8, 1.5, 2.0, 3.15] {
        let h = world.shelter([-2., 1., z], [0., 0.]).unwrap().unwrap();
        let roof = 5.3 - z * (2.45 / 3.25);
        assert_eq!(h.part, Part::Roof);
        assert!((h.position.y - roof).abs() < 1e-5);
        assert!((h.distance - (roof - 1.)).abs() < 1e-5);
    }
    assert!(world.shelter([-2., 1., 3.4], [0., 0.]).unwrap().is_none());
    assert!(world.shelter([-2., 6., 0.], [0., 0.]).unwrap().is_none());

    // A falling box touches the high side of its footprint first, not its centre.
    let hit = world
        .sweep([0., 8., 1.5], [0., 0., 1.5], [0.2; 3])
        .unwrap()
        .unwrap();
    assert_eq!(hit.part, Part::Roof);
    assert!((hit.position.y - (5.3 - 1.4 * 2.45 / 3.25 + 0.1)).abs() < 1e-5);
}

#[test]
fn sweeps_report_first_contact_in_either_direction_and_initial_overlap() {
    let mut s = Session::default();
    for (id, x) in [("a", 10.), ("z", -10.)] {
        s.execute(Command::Site {
            id: id.into(),
            site: Site::new([x, 0.], [2., 2.], None),
        })
        .unwrap();
    }
    for (sign, id) in [(1., "z"), (-1., "a")] {
        let from = [-10000. * sign, 0.4, 0.];
        let to = [10000. * sign, 0.4, 0.];
        let hit = s.world.sweep(from, to, [0.4; 3]).unwrap().unwrap();
        assert_eq!(hit.part, Part::Basin);
        assert_eq!(hit.site, id);
        assert!(hit.position.distance(DVec3::new(-11.2 * sign, 0.4, 0.)) < 1e-6);
        assert!((hit.distance - 9988.8).abs() < 1e-6);
    }
    let inside = [-10., 0.4, 0.];
    let hit = s.world.sweep(inside, inside, [0.01; 3]).unwrap().unwrap();
    assert_eq!(hit.distance, 0.);
    assert!(
        s.world
            .sweep([-9., 3., 0.], [9., 3., 0.], [0.1; 3])
            .unwrap()
            .is_none()
    );
}

#[test]
fn plan_replacement_and_physical_geometry_change_together() {
    let mut s = workshop();
    let original = s.world.clone();
    let probe = |world: &strategy_engine::World| world.doorway("hall", 0.6, 1.8).unwrap().hit;
    let replace = |angle| {
        let mut site = Site::new([0., 0.], [7., 6.], Some(Side::West));
        site.door_angle = Some(angle);
        Command::Site {
            id: "hall".into(),
            site,
        }
    };
    assert!(s.execute(replace(100.)).is_err());
    assert!(probe(&s.world).is_none());
    s.execute(replace(0.)).unwrap();
    assert_eq!(probe(&s.world).unwrap().part, Part::Door);
    assert!(probe(&original).is_none());
    let saved = serde_json::to_value(&s.world).unwrap();
    assert_eq!(saved["sites"]["hall"]["door_angle"], 0.);
    assert!(saved["sites"]["hall"].get("model").is_none());
    s.execute(Command::Remove { id: "hall".into() }).unwrap();
    assert!(s.world.shelter([0., 1.5, 0.], [0., 0.]).unwrap().is_none());
}

#[test]
fn furniture_is_a_real_obstruction_beyond_the_open_door() {
    let world = workshop().world;
    let cast = |end| {
        world
            .sweep([-5., 0.85, 0.], [end, 0.85, 0.], [0.2; 3])
            .unwrap()
    };
    assert!(cast(-3.).is_none());
    assert_eq!(cast(5.).unwrap().part, Part::Interior);
    let at = [-3., 0.55, 0.];
    assert!(world.shelter(at, [1., 0.]).unwrap().is_none());
    assert_eq!(
        world.shelter(at, [-1., 0.]).unwrap().unwrap().part,
        Part::Roof
    );
}

#[test]
fn a_cutaway_only_hides_the_roof_and_a_break_lets_the_rain_and_a_body_in() {
    let mut s = Session::default();
    let mut send = |line: &str| {
        let reply = s.execute(serde_json::from_str(line).unwrap()).unwrap();
        serde_json::to_value(reply).unwrap()
    };
    send(
        r#"{"op":"site","id":"b","center":[0,0],"size":[7,6],"door":"south",
        "wall_height":3,"roof_rise":2.5,"construction":{"roof":"gable","front_bay":"window",
        "side_bay":"window","plaster":"lime","tile":"tile"}}"#,
    );
    let rain = r#"{"op":"shelter","at":[-2,2.4,-1.5]}"#;
    let front = r#"{"op":"shelter","at":[-2,2.4,1.5]}"#;
    let through = r#"{"op":"sweep","from":[-2,2.2,-5],"to":[-2,2.2,-1],"size":[0.5,0.5,0.5]}"#;
    let pick = |cut: &str| {
        format!(
            r#"{{"op":"pick","camera":{{"tilt":76,"yaw":0,"span":16,"size":[640,448]}},"pixel":[240,150],"cutaway":{cut}}}"#
        )
    };
    assert_eq!(send(&pick("null"))["part"], "roof");
    assert_ne!(send(&pick(r#""b""#))["part"], "roof");
    assert_eq!(send(rain)["cover"]["part"], "roof");
    assert_eq!(send(through)["hit"]["part"], "wall");

    let broken = send(r#"{"op":"break","id":"b","part":"wall_back"}"#);
    assert_eq!(broken["dropped"], serde_json::json!(["roof_back"]));
    assert_ne!(send(&pick("null"))["part"], "roof");
    assert!(send(rain)["cover"].is_null());
    assert_eq!(send(front)["cover"]["part"], "roof");
    assert!(send(through)["hit"].is_null());
    // The house's flower tub is broken the same way, by its own name.
    let tub = r#"{"op":"break","id":"b/flowers","part":"tub"}"#;
    assert_eq!(send(tub)["dropped"], serde_json::json!([]));
    // The damage is part of the plan, so a map brings it back.
    let plan = serde_json::to_string(&s.world).unwrap();
    let mut copy = Session::default();
    let map = serde_json::from_str(&plan).unwrap();
    copy.execute(Command::Map { plan: map }).unwrap();
    assert_eq!(serde_json::to_string(&copy.world).unwrap(), plan);
    for again in [r#"{"op":"break","id":"b","part":"wall_back"}"#, tub] {
        let again = serde_json::from_str(again).unwrap();
        assert!(copy.execute(again).is_err());
    }
}
