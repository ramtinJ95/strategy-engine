//! Resolve a line to the same small rectangular sites used by the
//! route solver, map editor and streamed site pages.
use crate::{Prop, Site, World};
use glam::DVec2;

const TOWER: f64 = 4.;
const THICKNESS: f64 = 1.5;

pub(crate) fn arm(end: [i32; 2], tower: [i32; 2]) -> Result<DVec2, String> {
    let delta = glam::IVec2::from(end).as_dvec2() - glam::IVec2::from(tower).as_dvec2();
    if delta.abs().min_element() != 0. || !(4.0..=82.).contains(&delta.abs().max_element()) {
        return Err("wall arms must be cardinal and 4–82 m from the tower centre".into());
    }
    Ok(delta)
}

impl Site {
    pub(crate) fn defence(&self) -> bool {
        matches!(self.prop, Some(Prop::Curtain | Prop::Watchtower))
    }

    pub(crate) fn validate_defence(&self) -> Result<(), String> {
        if self.asset_seed.is_some() {
            return Err("masonry uses the dimensions of its plot, not an asset seed".into());
        }
        let fits = if self.prop == Some(Prop::Watchtower) {
            self.size == DVec2::splat(TOWER)
        } else {
            self.size.min_element() == THICKNESS && (2.0..=5.).contains(&self.size.max_element())
        };
        if !fits {
            return Err("expected a 4 m tower or a 1.5 m thick, 2–5 m curtain panel".into());
        }
        Ok(())
    }
}

impl World {
    pub(crate) fn wall(&mut self, id: String, points: [[i32; 2]; 3]) -> Result<(), String> {
        crate::validate_id(&id)?;
        let [start, tower, end] = points;
        let corner = glam::IVec2::from(tower).as_dvec2();
        let arms = [('a', arm(start, tower)?), ('b', arm(end, tower)?)];
        // A failed far panel must not leave the tower or near arm behind.
        let mut next = self.clone();
        let mut add = |name: String, center: DVec2, size: DVec2, kind| {
            if next.sites.contains_key(&name) {
                return Err(format!("occupied wall site {name}"));
            }
            let mut site = Site::new(center.to_array(), size.to_array(), None);
            site.prop = Some(kind);
            let placed = next.replacement(&name, site)?;
            next.sites.insert(name, placed);
            Ok(())
        };
        add(id.clone(), corner, DVec2::splat(TOWER), Prop::Watchtower)?;
        for (arm, delta) in arms {
            let length = delta.abs().max_element();
            let axis = delta / length;
            let span = (length - TOWER * 0.5) as usize;
            let count = span.div_ceil(5);
            // Whole-metre joints keep both abutting faces identical,
            // without a sliver of leftover wall at the end of a run.
            for i in 0..count {
                let lo = (span * i / count) as f64;
                let hi = (span * (i + 1) / count) as f64;
                let mid = corner + axis * ((TOWER + lo + hi) * 0.5);
                let size = axis.abs() * (hi - lo) + axis.perp().abs() * THICKNESS;
                add(format!("{id}-{arm}{}", i + 1), mid, size, Prop::Curtain)?;
            }
        }
        self.commit_sites(next)
    }

    pub(super) fn check_wall_access(&self, next: &Self) -> Result<(), String> {
        use crate::network::Routing;
        // Joints may seal a circuit even when no individual panel
        // overlaps anything. A new landing on an isolated road is not
        // a substitute for access to the original network.
        let before = self.snapshot();
        let after = next.snapshot();
        fn landing(path: &crate::Road) -> crate::RoutePoint<'_> {
            crate::RoutePoint {
                at: *path.last().expect("connected path"),
                level: path.level(),
            }
        }
        for (&id, path) in &after.paths {
            let old = before.connection(id).map(landing);
            if let Some(new) = path.as_ref().map(landing) {
                if let Some(old) = old
                    && (old.level != new.level || old.at != new.at)
                    && after.graph()?.shortest(old, new).is_none()
                {
                    return Err(format!(
                        "would cut {id} off from its road; leave an opening"
                    ));
                }
                continue;
            }
            let site = &next.sites[id];
            // Unedited buildings share their immutable model with the old
            // world. An already missing path is not a new loss of access.
            let unchanged = self
                .sites
                .get(id)
                .is_some_and(|s| std::sync::Arc::ptr_eq(&s.model, &site.model));
            if old.is_some() || (!site.disconnected && !unchanged) {
                return Err(format!("{id} needs a road approach; leave an opening"));
            }
        }
        Ok(())
    }
}

#[test]
fn curtain_may_join_another_but_not_seal_off_a_house() {
    let mut world = World::default();
    world
        .place_road(
            "street".into(),
            None,
            vec![[-10., 25.].into(), [30., 25.].into()],
            None,
        )
        .unwrap();
    world
        .place(
            "house".into(),
            Site::new([10., 10.], [5.; 2], Some(crate::Side::South)),
        )
        .unwrap();
    world.wall("w1".into(), [[20, 0], [0, 0], [0, 20]]).unwrap();
    let approach = world.snapshot().paths["house"].clone().unwrap();
    assert!(
        world
            .wall("w2".into(), [[1, 20], [20, 20], [20, 1]])
            .is_err()
    );
    assert_eq!(world.snapshot().paths["house"].as_ref(), Some(&approach));
    let mut ring = world.clone();
    let house = world.sites["house"].plan.clone();
    let mut outside = house.clone();
    outside.center.y = 31.;
    ring.place("house".into(), outside.clone()).unwrap();
    ring.wall("w2".into(), [[1, 20], [20, 20], [20, 1]])
        .unwrap();
    let mut scene = crate::Session {
        world: ring,
        ..Default::default()
    };
    let place = |id: &str, site| crate::Command::Site {
        id: id.into(),
        site,
    };
    assert!(scene.execute(place("house", house.clone())).is_err());
    assert_eq!(scene.world.sites["house"].center, outside.center);
    assert!(scene.world.snapshot().paths["house"].is_some());

    scene.world = world.clone();
    scene.world.remove("house").unwrap();
    scene
        .world
        .wall("w2".into(), [[1, 20], [20, 20], [20, 5]])
        .unwrap();
    scene.execute(place("house", house)).unwrap();
    let mut plug = Site::new([20., 3.], [1.5, 4.], None);
    plug.prop = Some(Prop::Curtain);
    assert!(scene.execute(place("plug", plug)).is_err());
    assert!(scene.world.snapshot().paths["house"].is_some());
    world
        .wall("w2".into(), [[20, 0], [26, 0], [26, 12]])
        .unwrap();
}

#[test]
fn curtain_blocks_crossings_and_turns_the_loaded_walk_around_its_end() {
    use crate::{Motion, MotionStatus, Route, Side};

    let mut world = World::default();
    let street = vec![[-16., 7.].into(), [12., 7.].into()];
    world
        .place_road("street".into(), None, street, None)
        .unwrap();
    let mut house = Site::new([-4., -7.], [5., 5.], Some(Side::South));
    crate::kit::kit()
        .unwrap()
        .roll(&mut house, crate::Archetype::House, 73);
    house.door_angle = Some(90.);
    world.place("house".into(), house).unwrap();
    // The second arm runs into the street. Retry under the same id.
    assert!(
        world
            .wall("watch".into(), [[-9, 0], [0, 0], [0, 8]])
            .is_err()
    );
    world
        .wall("watch".into(), [[-9, 0], [0, 0], [0, 6]])
        .unwrap();
    let across = vec![[-4., -3.].into(), [-4., 3.].into()];
    assert!(
        world
            .place_road("cross".into(), None, across, None)
            .is_err()
    );
    assert!(
        world
            .place("plot".into(), Site::new([0., 4.], [2.; 2], None))
            .is_err()
    );
    for (from, to, id) in [
        ([-4., -3.], [-4., 3.], "watch-a1"),
        ([3., 0.], [-3., 0.], "watch"),
        ([3., 4.], [-3., 4.], "watch-b1"),
    ] {
        let walk = Motion::forecast(&world, Route::Points(vec![from, to]), 2., 0.8, 1.8).unwrap();
        assert!(matches!(walk.status, MotionStatus::Blocked {hit} if hit.site == id));
    }
    let detour = Motion::forecast(&world, Route::Path("house".into()), 2., 0.8, 1.8).unwrap();
    assert!(detour.points.iter().any(|p| p.x < -9.));
    assert_eq!(detour.status, MotionStatus::Arrived);
}
