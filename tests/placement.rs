use glam::DVec2;
use strategy_engine::{Command, Session, Side, Site};

fn road() -> Command {
    Command::Road {
        id: "main".into(),
        level: None,
        points: vec![[-10.0, 10.0], [10.0, 10.0]],
        earthwork: None,
        deck: None,
    }
}

fn house(side: Side) -> Command {
    Command::Site {
        id: "house".into(),
        site: Site::new([0., 0.], [4., 4.], Some(side)),
    }
}

fn obstacle(center: [f64; 2]) -> Command {
    Command::Site {
        id: "well".into(),
        site: Site::new(center, [2., 2.], None),
    }
}

#[test]
fn nearest_point_is_inside_the_road_segment_and_not_a_vertex() {
    let mut session = Session::default();
    session.execute(house(Side::South)).unwrap();
    assert!(session.world.snapshot().paths["house"].is_none());
    session.execute(road()).unwrap();
    assert_eq!(
        session.world.snapshot().paths["house"].as_deref().unwrap(),
        [
            DVec2::new(0.0, 2.0),
            DVec2::new(0.0, 2.75),
            DVec2::new(0.0, 10.0)
        ]
    );
}

#[test]
fn no_overlap_even_when_the_road_is_placed_first() {
    let mut session = Session::default();
    session.execute(road()).unwrap();
    session.execute(house(Side::South)).unwrap();
    session.execute(obstacle([0.0, 5.0])).unwrap();
    let before = serde_json::to_value(session.world.snapshot()).unwrap();
    for invalid in [
        obstacle([0.0, 4.4]),
        obstacle([0.0, 8.1]),
        obstacle([0.0, 0.0]),
    ] {
        assert!(session.execute(invalid).is_err());
        assert_eq!(
            serde_json::to_value(session.world.snapshot()).unwrap(),
            before
        );
    }
}

#[test]
fn all_door_sides_detour_without_cutting_through_either_footprint() {
    let mut session = Session::default();
    session.execute(road()).unwrap();
    for (side, door) in [
        (Side::North, [0., -2.]),
        (Side::West, [-2., 0.]),
        (Side::South, [0., 2.]),
        (Side::East, [2., 0.]),
    ] {
        session.execute(house(side)).unwrap();
        for x in -12..=12 {
            let well = DVec2::new(x as f64 * 0.5, 5.0);
            session.execute(obstacle(well.into())).unwrap();
            let snapshot = session.world.snapshot();
            let path = snapshot.paths["house"].as_ref().unwrap();
            assert_eq!(path[0], DVec2::from(door));
            let end = path.last().unwrap();
            assert_eq!(end.y, 10.0);
            assert!(end.x.abs() <= 10.0);
            // Independent sampling check, not the segment clipper used by routing.
            for pair in path.windows(2) {
                for step in 0..=100 {
                    let p = pair[0].lerp(pair[1], step as f64 / 100.0);
                    assert!(p.abs().max_element() >= 2.0 - 1e-9);
                    assert!((p - well).abs().max_element() >= 1.75 - 1e-9);
                }
            }
        }
    }
}
