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

impl crate::Road {
    pub(crate) fn supports_gate(&self) -> bool {
        self.level() == crate::terrain::GROUND && !matches!(self, Self::Native { .. })
    }
}

impl Site {
    pub(crate) fn defence(&self) -> bool {
        matches!(
            self.prop,
            Some(Prop::Curtain | Prop::Watchtower | Prop::Gatehouse)
        )
    }

    pub(crate) fn gate(&self) -> bool {
        self.prop == Some(Prop::Gatehouse)
    }

    // Exactly one straight segment must cross the whole reservation.
    // No bend, junction or second road can enter the swing of the leaves.
    pub(crate) fn admits(&self, road: &crate::Road) -> bool {
        if !self.gate() || !road.supports_gate() {
            return false;
        }
        let axis = usize::from(self.size.x < self.size.y);
        let across = 1 - axis;
        let bounds = self.parcel(crate::routes::ROAD_RADIUS);
        let mut cuts = road.windows(2).filter(|p| bounds.cuts(p[0], p[1]));
        let Some(p) = cuts.next() else { return false };
        p[0][axis] == self.center[axis]
            && p[1][axis] == self.center[axis]
            && p[0][across].min(p[1][across]) <= bounds.min[across]
            && p[0][across].max(p[1][across]) >= bounds.max[across]
            && cuts.next().is_none()
    }

    pub(crate) fn validate_defence(&self) -> Result<(), String> {
        if self.asset_seed.is_some() {
            return Err("masonry uses the dimensions of its plot, not an asset seed".into());
        }
        let fits = if self.gate() {
            self.size.min_element() == 3. && self.size.max_element() == 4.
        } else if self.prop == Some(Prop::Watchtower) {
            self.size == DVec2::splat(TOWER)
        } else {
            self.size.min_element() == THICKNESS && (2.0..=5.).contains(&self.size.max_element())
        };
        if !fits {
            return Err(
                "expected a 4×3 m gate, a 4 m tower or a 1.5 m thick, 2–5 m curtain panel".into(),
            );
        }
        Ok(())
    }
}

impl World {
    pub(crate) fn wall(
        &mut self,
        id: String,
        points: [[i32; 2]; 3],
        gate: Option<&str>,
    ) -> Result<(), String> {
        crate::validate_id(&id)?;
        let [start, tower, end] = points;
        let corner = glam::IVec2::from(tower).as_dvec2();
        let arms = [('a', arm(start, tower)?), ('b', arm(end, tower)?)];
        let mut crossing = gate
            .map(|name| {
                self.roads
                    .get(name)
                    .filter(|road| road.supports_gate())
                    .ok_or("a gate requires an authored, non-native ground road")
            })
            .transpose()?;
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
            let size = |width, depth| axis.abs() * width + axis.perp().abs() * depth;
            let mut start = TOWER * 0.5;
            let mut panel = 0;
            let gate_at = crossing.and_then(|road| {
                road.windows(2).find_map(|p| {
                    let d = (p[0] - corner).dot(axis);
                    let mid = corner + axis * d;
                    ((4.0..=length - 2.).contains(&d)
                        && d.fract() == 0.
                        && (p[1] - p[0]).dot(axis) == 0.
                        && (mid - p[0]).dot(mid - p[1]) < 0.)
                        .then_some(d)
                })
            });
            for stop in gate_at.map(|d| d - 2.).into_iter().chain([length]) {
                let span = (stop - start) as usize;
                if span == 1 {
                    return Err("leave at least 2 m of curtain or meet the gate flush".into());
                }
                let count = span.div_ceil(5);
                for i in 0..count {
                    let lo = start + (span * i / count) as f64;
                    let hi = start + (span * (i + 1) / count) as f64;
                    panel += 1;
                    add(
                        format!("{id}-{arm}{panel}"),
                        corner + axis * ((lo + hi) * 0.5),
                        size(hi - lo, THICKNESS),
                        Prop::Curtain,
                    )?;
                }
                if stop < length {
                    add(
                        format!("{id}-gate"),
                        corner + axis * (stop + 2.),
                        size(4., 3.),
                        Prop::Gatehouse,
                    )?;
                    crossing = None;
                    start = stop + 4.;
                }
            }
        }
        if crossing.is_some() {
            return Err("gate requires a straight, perpendicular crossing on a whole metre".into());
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
                        "would cut {id} off from its road; leave an opening or fit a road gate"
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
                return Err(format!(
                    "{id} needs a road approach; leave an opening or fit a road gate"
                ));
            }
        }
        Ok(())
    }
}

#[test]
fn gate_reroutes_a_crate_but_cannot_shut_on_a_committed_carrier() {
    use crate::{
        ClosureAction::{Close, Open},
        Command, MotionStatus, Part, Route, Session,
    };

    let mut scene = Session::default();
    for line in r#"{"op":"road","id":"pass","points":[[0,-12],[0,12]]}
{"op":"road","id":"detour","points":[[0,-9],[-10,-9],[-10,9],[0,9]]}
{"op":"site","id":"plot1","center":[5,-9],"size":[5,5],"door":"west","door_angle":90}
{"op":"site","id":"plot2","center":[5,9],"size":[5,5],"door":"west","door_angle":90}
{"op":"wall","id":"watch","points":[[-6,0],[4,0],[8,0]],"gate":"pass"}
{"op":"traffic","flows":[{"from":"plot1","to":"plot2","count":1,"interval_ticks":24,"cargo":"crate"}]}"#.lines() {
        scene.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let close = |s: &mut Session| s.road_closure("pass".into(), Close).unwrap();
    let pass = |s: &Session| {
        s.forecast(Route::Points(vec![[0., -3.], [0., 3.]]), 2., 0.8, 1.8)
            .unwrap()
            .status
    };
    let shut = close(&mut scene);
    assert!(shut.closed && shut.rerouted[0].ids == [0]);
    assert!(
        matches!(pass(&scene), MotionStatus::Blocked {hit} if hit.part == Part::Door && hit.site == "watch-gate")
    );

    scene.road_closure("pass".into(), Open).unwrap();
    scene.execute(Command::Step { ticks: 360 }).unwrap();
    let p = scene.traffic().unwrap().agents[0].position.unwrap();
    assert!(p.x.abs() < 0.1 && p.z.abs() < 0.1);
    let refused = close(&mut scene);
    assert!(!refused.closed && !refused.stranded.is_empty());
    assert_eq!(pass(&scene), MotionStatus::Arrived);
    scene.execute(Command::Step { ticks: 360 }).unwrap();
    assert_eq!(scene.traffic().unwrap().arrived, 1);
    assert!(close(&mut scene).closed);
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
    world
        .wall("w1".into(), [[20, 0], [0, 0], [0, 20]], None)
        .unwrap();
    let approach = world.snapshot().paths["house"].clone().unwrap();
    assert!(
        world
            .wall("w2".into(), [[1, 20], [20, 20], [20, 1]], None)
            .is_err()
    );
    assert_eq!(world.snapshot().paths["house"].as_ref(), Some(&approach));
    let mut ring = world.clone();
    let house = world.sites["house"].plan.clone();
    let mut outside = house.clone();
    outside.center.y = 31.;
    ring.place("house".into(), outside.clone()).unwrap();
    ring.wall("w2".into(), [[1, 20], [20, 20], [20, 1]], None)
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
        .wall("w2".into(), [[1, 20], [20, 20], [20, 5]], None)
        .unwrap();
    scene.execute(place("house", house)).unwrap();
    let mut plug = Site::new([20., 3.], [1.5, 4.], None);
    plug.prop = Some(Prop::Curtain);
    assert!(scene.execute(place("plug", plug)).is_err());
    assert!(scene.world.snapshot().paths["house"].is_some());
    world
        .wall("w2".into(), [[20, 0], [26, 0], [26, 12]], None)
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
            .wall("watch".into(), [[-9, 0], [0, 0], [0, 8]], None)
            .is_err()
    );
    world
        .wall("watch".into(), [[-9, 0], [0, 0], [0, 6]], None)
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
