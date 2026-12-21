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

    /// A road over this plot that no opening of it admits.
    pub(crate) fn crosses(&self, road: &crate::Road) -> bool {
        self.blocks(road) && !self.admits(road)
    }

    pub(crate) fn gate(&self) -> bool {
        self.prop == Some(Prop::Gatehouse)
    }

    /// Ground where closed leaves physically stand, from the leaf geometry.
    pub(crate) fn closed_leaves(&self) -> Option<crate::spatial::Bounds> {
        if !self.gate_closed {
            return None;
        }
        let model = crate::geometry::Model::build("", self, 0., 0.);
        let (_, leaves) = model.parts().find(|(part, _)| *part == crate::Part::Door)?;
        let leaves = crate::geometry::Model::footprint(leaves.map(|(shape, _)| shape));
        Some(crate::routes::projection(leaves))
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
        openings: &[[i32; 2]],
    ) -> Result<(), String> {
        crate::validate_id(&id)?;
        let [start, tower, end] = points;
        let corner = glam::IVec2::from(tower).as_dvec2();
        let arms = [('a', arm(start, tower)?), ('b', arm(end, tower)?)];
        // Each opening is a distance along exactly one arm.
        let mut stops = [Vec::new(), Vec::new()];
        for &at in openings {
            let offset = glam::IVec2::from(at).as_dvec2() - corner;
            let arm = arms.iter().position(|&(_, delta)| {
                let length = delta.abs().max_element();
                let d = offset.dot(delta / length);
                offset.perp_dot(delta) == 0. && (4.0..=length - 2.).contains(&d)
            });
            let Some(arm) = arm else {
                return Err(
                    "an opening must lie on an arm, 4 m from the tower and 2 m from its end".into(),
                );
            };
            stops[arm].push(offset.length());
        }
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
        let mut gate = 0;
        for ((arm, delta), mut gates) in arms.into_iter().zip(stops) {
            let length = delta.abs().max_element();
            let axis = delta / length;
            let size = |width, depth| axis.abs() * width + axis.perp().abs() * depth;
            let mut start = TOWER * 0.5;
            let mut panel = 0;
            gates.sort_by(f64::total_cmp);
            for stop in gates.iter().map(|d| d - 2.).chain([length]) {
                if stop < start {
                    return Err("openings on one arm must be at least 4 m apart".into());
                }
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
                    gate += 1;
                    add(
                        format!("{id}-gate{gate}"),
                        corner + axis * (stop + 2.),
                        size(4., 3.),
                        Prop::Gatehouse,
                    )?;
                    start = stop + 4.;
                }
            }
        }
        self.commit(next)
    }

    /// Where straight, perpendicular authored roads cross a proposed line on
    /// a whole metre, so an editor can offer a gate at each crossing.
    pub fn wall_crossings(&self, points: [[i32; 2]; 3]) -> Vec<[i32; 2]> {
        let [start, tower, end] = points;
        let corner = glam::IVec2::from(tower).as_dvec2();
        let mut found = Vec::new();
        for delta in [start, end].into_iter().filter_map(|p| arm(p, tower).ok()) {
            let length = delta.abs().max_element();
            let axis = delta / length;
            for road in self.roads.values().filter(|r| r.supports_gate()) {
                for p in road.windows(2) {
                    let d = (p[0] - corner).dot(axis);
                    let mid = corner + axis * d;
                    if (4.0..=length - 2.).contains(&d)
                        && d.fract() == 0.
                        && (p[1] - p[0]).dot(axis) == 0.
                        && (mid - p[0]).dot(mid - p[1]) < 0.
                    {
                        found.push(mid.as_ivec2().to_array());
                    }
                }
            }
        }
        found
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
{"op":"wall","id":"watch","points":[[-14,0],[4,0],[8,0]],"openings":[[0,0],[-10,0]]}
{"op":"traffic","flows":[{"from":"plot1","to":"plot2","count":1,"interval_ticks":24,"cargo":"crate"}]}"#.lines() {
        run(&mut scene, serde_json::from_str(line).unwrap()).unwrap();
    }
    let close = |s: &mut Session| s.gate_closure("watch-gate1".into(), Close).unwrap();
    let pass = |s: &Session| {
        s.forecast(Route::Points(vec![[0., -3.], [0., 3.]]), 2., 0.8, 1.8)
            .unwrap()
            .status
    };
    let shut = close(&mut scene);
    assert!(shut.closed && shut.rerouted[0].ids == [0]);
    assert!(
        matches!(pass(&scene), MotionStatus::Blocked {hit} if hit.part == Part::Door && hit.site == "watch-gate1")
    );

    scene.gate_closure("watch-gate1".into(), Open).unwrap();
    scene.execute(Command::Step { ticks: 360 }).unwrap();
    let p = scene.traffic().unwrap().agents[0].position.unwrap();
    assert!(p.x.abs() < 0.1 && p.z.abs() < 0.1);
    let refused = close(&mut scene);
    assert!(!refused.closed && !refused.stranded.is_empty());
    assert_eq!(pass(&scene), MotionStatus::Arrived);
    scene.execute(Command::Step { ticks: 360 }).unwrap();
    assert_eq!(scene.traffic().unwrap().arrived, 1);
    assert!(close(&mut scene).closed);
    // Any number of openings. A live lane needs one of them open, and
    // the detour's own leaves cut only the detour.
    let detour = |s: &Session| {
        s.forecast(Route::Points(vec![[-10., -3.], [-10., 3.]]), 2., 0.8, 1.8)
            .unwrap()
            .status
    };
    let both = scene.gate_closure("watch-gate2".into(), Close).unwrap();
    assert!(!both.closed && !both.stranded.is_empty());
    assert_eq!(detour(&scene), MotionStatus::Arrived);
    scene.gate_closure("watch-gate1".into(), Open).unwrap();
    assert!(
        scene
            .gate_closure("watch-gate2".into(), Close)
            .unwrap()
            .closed
    );
    assert!(matches!(detour(&scene), MotionStatus::Blocked {hit} if hit.site == "watch-gate2"));
    assert_eq!(pass(&scene), MotionStatus::Arrived);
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
        .wall("w1".into(), [[20, 0], [0, 0], [0, 20]], &[])
        .unwrap();
    let approach = world.snapshot().paths["house"].clone().unwrap();
    assert!(
        world
            .wall("w2".into(), [[1, 20], [20, 20], [20, 1]], &[])
            .is_err()
    );
    assert_eq!(world.snapshot().paths["house"].as_ref(), Some(&approach));
    let mut ring = world.clone();
    let house = world.sites["house"].plan.clone();
    let mut outside = house.clone();
    outside.center.y = 31.;
    ring.place("house".into(), outside.clone()).unwrap();
    ring.wall("w2".into(), [[1, 20], [20, 20], [20, 1]], &[])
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
        .wall("w2".into(), [[1, 20], [20, 20], [20, 5]], &[])
        .unwrap();
    scene.execute(place("house", house)).unwrap();
    let mut plug = Site::new([20., 3.], [1.5, 4.], None);
    plug.prop = Some(Prop::Curtain);
    assert!(scene.execute(place("plug", plug)).is_err());
    assert!(scene.world.snapshot().paths["house"].is_some());
    world
        .wall("w2".into(), [[20, 0], [26, 0], [26, 12]], &[])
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
            .wall("watch".into(), [[-9, 0], [0, 0], [0, 8]], &[])
            .is_err()
    );
    world
        .wall("watch".into(), [[-9, 0], [0, 0], [0, 6]], &[])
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

/// Execute a command and require that any world it accepts reopens from
/// its own exported plan.
#[cfg(test)]
pub(crate) fn run(scene: &mut crate::Session, command: crate::Command) -> Result<(), String> {
    scene.execute(command).map(drop)?;
    let plan = serde_json::from_value(serde_json::to_value(&scene.world).unwrap()).unwrap();
    crate::Session::default()
        .execute(crate::Command::Map { plan })
        .map(drop)
        .map_err(|e| format!("accepted world does not reopen: {e}"))
        .unwrap();
    Ok(())
}

#[test]
fn defended_layouts_are_admitted_by_state_not_edit_order() {
    use crate::{ClosureAction::Close, Command, Session};
    let lines = |scene: &mut Session, text: &str| {
        for line in text.lines() {
            run(scene, serde_json::from_str(line).unwrap())?;
        }
        Ok::<_, String>(())
    };
    let mut terrace = Session::default();
    lines(&mut terrace, include_str!("../scenes/terrace.jsonl")).unwrap();
    // Removing the only road would strand the buildings behind the wall.
    let remove = Command::Remove {
        id: "market".into(),
    };
    assert!(run(&mut terrace, remove).is_err());
    let close = Command::GateClosure {
        id: "watch-gate1".into(),
        action: Close,
    };
    run(&mut terrace, close).unwrap();
    assert!(terrace.world.sites["watch-gate1"].gate_closed);

    // A gate spans one straight road, whichever was built first.
    let gate = r#"{"op":"wall","id":"watch","points":[[-14,0],[4,0],[8,0]],"openings":[[0,0]]}"#;
    let roads = r#"{"op":"road","id":"pass","points":[[0,-12],[0,12]]}
{"op":"road","id":"pass2","points":[[0,-11],[0,11]]}"#;
    let mut wall_first = Session::default();
    lines(&mut wall_first, gate).unwrap();
    assert!(lines(&mut wall_first, roads).is_err());
    assert!(wall_first.world.roads.contains_key("pass"));
    let mut roads_first = Session::default();
    lines(&mut roads_first, roads).unwrap();
    assert!(lines(&mut roads_first, gate).is_err());

    // Terrain edits judge the world they would leave behind.
    let mut stairs = Session::default();
    lines(
        &mut stairs,
        r#"{"op":"map","plan":{"terrace":{"edge_z":0,"stair_x":50,"steps":8},"sites":{}}}
{"op":"road","id":"r","points":[[-15,-26],[-15,-10]]}
{"op":"site","id":"a","center":[0,-18],"size":[5,5],"door":"west"}
{"op":"site","id":"b","center":[-22,-18],"size":[5,5],"door":"east"}
{"op":"wall","id":"w","points":[[-8,-4],[-8,-18],[-8,-40]]}"#,
    )
    .unwrap();
    assert!(lines(&mut stairs, r#"{"op":"move_stairs","x":0}"#).is_err());
    let mut relief = Session::default();
    lines(
        &mut relief,
        r#"{"op":"road","id":"r1","points":[[60,-30],[60,30]]}
{"op":"road","id":"r2","points":[[-7,89],[-6,89]]}
{"op":"site","id":"a","center":[0,-10],"size":[5,5],"door":"east"}
{"op":"wall","id":"w","points":[[-8,0],[4,0],[8,0]],"openings":[[0,0]]}"#,
    )
    .unwrap();
    let raise = r#"{"op":"relief","plan":{"seed":125,"half_pass":10,"peak":14}}"#;
    assert!(lines(&mut relief, raise).is_err());

    // A deck road over a gate is judged as the deck road it resolves to.
    let ridge = r#"{"op":"map","plan":{"sites":{},"spans":{"ridge":{"center":[0,0],"size":[36,12],"height":5,"clear_height":3.25,"opening_width":5,"stair_x":-7}}}}"#;
    let arch = r#"{"op":"site","id":"g","center":[10,0],"size":[4,3],"prop":"gatehouse"}"#;
    let deck = r#"{"op":"road","id":"deck","level":"ridge","points":[[10,-4],[10,4]]}"#;
    for [first, second] in [[arch, deck], [deck, arch]] {
        let mut scene = Session::default();
        lines(&mut scene, &format!("{ridge}\n{first}")).unwrap();
        assert!(lines(&mut scene, second).is_err());
    }
}
