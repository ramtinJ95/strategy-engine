//! Resolve a line to the same small rectangular sites used by the
//! route solver, map editor and streamed site pages. The kit decides the
//! plot of every piece; the layout itself knows no kit by name.
use crate::{
    Site, World,
    barrier::{Barrier, Kit, KitName, Piece, Top},
    basis::GROUND,
};
use glam::DVec2;
use std::collections::BTreeMap;

pub(crate) use crate::basis::JOINT;

pub(crate) fn arm(end: [i32; 2], tower: [i32; 2]) -> Result<DVec2, String> {
    let delta = glam::IVec2::from(end).as_dvec2() - glam::IVec2::from(tower).as_dvec2();
    if delta.abs().min_element() != 0. || !(4.0..=82.).contains(&delta.abs().max_element()) {
        return Err("wall arms must be cardinal and 4–82 m from the tower centre".into());
    }
    Ok(delta)
}

impl crate::Road {
    /// Whether the passage of a gate takes this road, which it does by the
    /// paved width and not by what fitted the road to the land.
    pub(crate) fn supports_gate(&self) -> bool {
        self.level() == GROUND && self.width() <= 2. * crate::basis::ROAD_RADIUS
    }
}

impl Site {
    pub(crate) fn defence(&self) -> bool {
        self.barrier.is_some()
    }

    /// A road over this plot that no opening of it admits.
    pub(crate) fn crosses(&self, road: &crate::Road) -> bool {
        self.obstructs(road, road.radius()) && !self.admits(road)
    }

    /// The axis (0 for x, 1 for z) a barrier piece's line runs along: the
    /// long side of its plot, which every kit the loader accepts keeps
    /// longer than the short side.
    pub(crate) fn line_axis(&self) -> usize {
        usize::from(self.size.x < self.size.y)
    }

    /// Whether what broke of a wall piece lets a body straight through the
    /// line it stood in. An open gate that still closes is no breach.
    #[cfg(feature = "viewer")]
    pub(crate) fn breached(&self) -> bool {
        let Some(left) = self.wreckage().filter(|_| !self.can_close()) else {
            return false;
        };
        let axis = self.line_axis();
        let mut bars: Vec<[f64; 2]> = (left.iter()).map(|b| [b.min[axis], b.max[axis]]).collect();
        bars.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let half = 0.5 * self.size[axis];
        let mut free = self.center[axis] - half;
        for [from, to] in bars {
            if from - free >= crate::basis::WIDTH {
                return true;
            }
            free = free.max(to);
        }
        self.center[axis] + half - free >= crate::basis::WIDTH
    }

    /// A piece of a kit that can stand on ground nobody levelled, within
    /// the limits its seat is checked against.
    pub(crate) fn takes_slopes(&self) -> bool {
        (self.barrier.as_ref()).is_some_and(|b| b.kit.kit().seating.is_some())
    }

    pub(crate) fn gate(&self) -> bool {
        self.piece() == Some(Piece::Opening)
    }

    pub(crate) fn tower(&self) -> bool {
        self.piece() == Some(Piece::Tower)
    }

    pub(crate) fn piece(&self) -> Option<Piece> {
        self.barrier.as_ref().map(|b| b.piece)
    }

    pub(crate) fn gate_closed(&self) -> bool {
        self.barrier.as_ref().is_some_and(|b| b.closed)
    }

    pub(crate) fn set_gate_closed(&mut self, closed: bool) {
        if let Some(barrier) = &mut self.barrier {
            barrier.closed = closed;
        }
    }

    /// The ground of this piece where nobody gets through its passage: its
    /// closed leaves, from their geometry, or what its damage left standing
    /// and lying there.
    pub(crate) fn shut_ground(&self) -> Vec<crate::spatial::Bounds> {
        let mut shut = self.wreckage().unwrap_or_default();
        if self.gate_closed() {
            let model = crate::geometry::Model::build("", self, 0., 0.);
            let leaves = crate::geometry::Model::extent(model.leaves());
            shut.push(crate::spatial::projection(leaves));
        }
        shut
    }

    // One straight stretch must cross the whole reservation, so no bend can
    // enter the swing of the leaves; it may pass points of the road on the
    // way. Roads that share a street here share that line. What carries the
    // road and how level it is are the seat's rules.
    pub(crate) fn admits(&self, road: &crate::Road) -> bool {
        if !self.gate() || !road.supports_gate() {
            return false;
        }
        let axis = self.line_axis();
        let across = 1 - axis;
        let bounds = self.parcel(road.radius()).local;
        let legs = road.array_windows().enumerate();
        let mut cuts = legs.filter(|(_, [a, b])| bounds.cuts(*a, *b));
        let Some((first, &[start, mut end])) = cuts.next() else {
            return false;
        };
        let mut last = first;
        for (i, &[_, b]) in cuts {
            if i != last + 1 || (b - end).dot(end - start) <= 0. {
                return false;
            }
            (last, end) = (i, b);
        }
        let straight = road[first..=last + 1]
            .iter()
            .all(|p| p[axis] == self.center[axis]);
        straight
            && start[across].min(end[across]) <= bounds.min[across]
            && start[across].max(end[across]) >= bounds.max[across]
    }

    pub(crate) fn validate_defence(&self) -> Result<(), String> {
        let Some(barrier) = &self.barrier else {
            return Ok(());
        };
        let kit = barrier.kit.kit();
        if self.asset_seed.is_some() {
            return Err("a barrier uses the dimensions of its plot, not an asset seed".into());
        }
        if barrier.closed && barrier.piece != Piece::Opening {
            return Err("only an opening has leaves to close".into());
        }
        if barrier.top.is_some() && barrier.piece != Piece::Tower {
            return Err("only a tower has a top".into());
        }
        let (short, long) = (self.size.min_element(), self.size.max_element());
        let [shortest, longest] = kit.panel.length.map(f64::from);
        let fits = match barrier.piece {
            Piece::Opening => {
                let (w, d) = (kit.opening.width, kit.opening.depth);
                short == w.min(d) && long == w.max(d)
            }
            Piece::Tower => self.size == DVec2::splat(kit.tower.size),
            Piece::Panel => short == kit.panel.thickness && (shortest..=longest).contains(&long),
        };
        if !fits {
            return Err(format!(
                "{} kit: expected a {}×{} m opening, a {} m tower or a {} m thick, {}–{} m panel",
                barrier.kit.name(),
                kit.opening.width,
                kit.opening.depth,
                kit.tower.size,
                kit.panel.thickness,
                shortest,
                longest
            ));
        }
        Ok(())
    }
}

/// A laid line: its kit and tower top, the points it was laid along and
/// its pieces by id.
pub struct Line {
    pub kit: String,
    pub top: Option<Top>,
    pub points: [[i32; 2]; 3],
    pub ids: Vec<String>,
}

/// The part of a piece's id after its tower's: `a1`, `b2`, `gate1`. Ids
/// may hold hyphens of their own.
fn piece_suffix(suffix: &str) -> bool {
    let digits = suffix
        .strip_prefix("gate")
        .or_else(|| suffix.strip_prefix(['a', 'b']))
        .unwrap_or("");
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// The line a piece belongs to, by the id of its tower, and which piece of
/// it: None for the tower itself.
pub(crate) fn line_of(id: &str) -> (&str, Option<&str>) {
    match id.rsplit_once('-') {
        Some((line, suffix)) if piece_suffix(suffix) => (line, Some(suffix)),
        _ => (id, None),
    }
}

fn plot(kit: KitName, piece: Piece, top: Option<Top>, center: DVec2, size: DVec2) -> Site {
    let mut site = Site::new(center.to_array(), size.to_array(), None);
    site.barrier = Some(Barrier {
        kit,
        piece,
        top: top.filter(|_| piece == Piece::Tower),
        closed: false,
    });
    site
}

/// The plot a line's end stands on: a panel as long as it is thick.
pub(crate) fn post(kit_name: &str, at: [i32; 2]) -> Result<Site, String> {
    let kit = KitName::named(kit_name)?;
    let size = DVec2::splat(kit.kit().panel.thickness);
    let at = glam::IVec2::from(at).as_dvec2();
    Ok(plot(kit, Piece::Panel, None, at, size))
}

/// An opening of the kit at a whole metre of a line along `axis`.
#[cfg(feature = "viewer")]
pub(crate) fn opening(kit: KitName, at: [i32; 2], axis: usize) -> Site {
    let opening = &kit.kit().opening;
    let mut size = DVec2::splat(opening.depth);
    size[axis] = opening.width;
    let at = glam::IVec2::from(at).as_dvec2();
    plot(kit, Piece::Opening, None, at, size)
}

/// The pieces of one line in placement order: tower, then each arm's
/// panels and openings outward from the tower. The points are an end, the
/// tower and, once the line is whole, the other end.
pub(crate) fn lay(
    kit_name: &str,
    top: Option<Top>,
    id: &str,
    points: &[[i32; 2]],
    openings: &[[i32; 2]],
) -> Result<Vec<(String, Site)>, String> {
    let name = KitName::named(kit_name)?;
    let kit: &Kit = name.kit();
    let &[start, tower, ref rest @ ..] = points else {
        return Err("a wall needs an end and a tower".into());
    };
    let corner = glam::IVec2::from(tower).as_dvec2();
    let arms = ['a', 'b']
        .into_iter()
        .zip(std::iter::once(&start).chain(rest))
        .map(|(name, &end)| Ok((name, arm(end, tower)?)))
        .collect::<Result<Vec<_>, String>>()?;
    let half_tower = kit.tower.size * 0.5;
    let half = kit.opening.width * 0.5;
    // Each opening is a distance along exactly one arm.
    let mut stops = [Vec::new(), Vec::new()];
    for &at in openings {
        let offset = glam::IVec2::from(at).as_dvec2() - corner;
        let arm = arms.iter().position(|&(_, delta)| {
            let length = delta.abs().max_element();
            let d = offset.dot(delta / length);
            offset.perp_dot(delta) == 0. && (half_tower + half..=length - half).contains(&d)
        });
        let Some(arm) = arm else {
            return Err(format!(
                "an opening must lie on an arm, {} m from the tower and {half} m from its end",
                half_tower + half
            ));
        };
        stops[arm].push(offset.length());
    }
    let piece = |center, size, piece| plot(name, piece, top, center, size);
    let [shortest, longest] = kit.panel.length.map(f64::from);
    let mut pieces = vec![(
        id.to_owned(),
        piece(corner, DVec2::splat(kit.tower.size), Piece::Tower),
    )];
    let mut gate = 0;
    for ((arm, delta), mut gates) in arms.into_iter().zip(stops) {
        let length = delta.abs().max_element();
        let axis = delta / length;
        let size = |width, depth| axis.abs() * width + axis.perp().abs() * depth;
        if length <= half_tower {
            return Err(format!(
                "wall arm {arm} ends inside the {} m tower and lays no piece",
                kit.tower.size
            ));
        }
        let mut start = half_tower;
        let mut panel = 0;
        gates.sort_by(f64::total_cmp);
        // Ends are whole metres and gates need not be: an end less than a
        // metre past the last gate meets it.
        let length = match gates.last().map(|d| d + half) {
            Some(edge) if length - edge < 1. => edge,
            _ => length,
        };
        for stop in gates.iter().map(|d| d - half).chain([length]) {
            if stop < start {
                return Err(format!(
                    "openings on one arm must be at least {} m apart",
                    kit.opening.width
                ));
            }
            let span = stop - start;
            if span > 0. && span < shortest {
                return Err(format!(
                    "leave at least {shortest} m of panel or meet the opening flush"
                ));
            }
            // The fewest panels no longer than the kit allows fill the span
            // exactly. Joints fall on whole metres when the span is whole,
            // else on the joint grid; either way each panel's length is a
            // whole number of steps between the kit's whole-metre bounds.
            let count = (span / longest).ceil() as usize;
            let unit = if span.fract() == 0. { 1. } else { JOINT };
            let steps = (span / unit) as usize;
            let mark = |i: usize| (steps * i / count) as f64 * unit;
            for i in 0..count {
                let lo = start + mark(i);
                let hi = start + mark(i + 1);
                panel += 1;
                pieces.push((
                    format!("{id}-{arm}{panel}"),
                    piece(
                        corner + axis * ((lo + hi) * 0.5),
                        size(hi - lo, kit.panel.thickness),
                        Piece::Panel,
                    ),
                ));
            }
            if stop < length {
                gate += 1;
                pieces.push((
                    format!("{id}-gate{gate}"),
                    piece(
                        corner + axis * (stop + half),
                        size(kit.opening.width, kit.opening.depth),
                        Piece::Opening,
                    ),
                ));
                start = stop + kit.opening.width;
            }
        }
    }
    Ok(pieces)
}

impl World {
    pub(crate) fn wall(
        &mut self,
        kit: &str,
        top: Option<Top>,
        id: String,
        points: impl AsRef<[[i32; 2]]>,
        openings: &[[i32; 2]],
    ) -> Result<(), String> {
        crate::validate_id(&id)?;
        let pieces = lay(kit, top, &id, points.as_ref(), openings)?;
        self.relay(&[], pieces)
    }

    // A failed far panel must not leave the tower or near arm behind.
    fn relay(&mut self, old: &[String], pieces: Vec<(String, Site)>) -> Result<(), String> {
        let mut next = self.clone();
        for id in old {
            next.sites.remove(id);
        }
        for (name, site) in pieces {
            if next.sites.contains_key(&name) {
                return Err(format!("occupied wall site {name}"));
            }
            let placed = next.replacement(&name, site)?;
            next.sites.insert(name, placed);
        }
        self.commit(next)
    }

    /// The line a tower stands for: the points and openings that lay its
    /// pieces again exactly, found from where the pieces stand. A line
    /// edited piece by piece has none.
    pub fn wall_line(&self, wall: &str) -> Result<Line, String> {
        let not_a_line = || format!("{wall} is not the tower of a laid line");
        let tower = self.sites.get(wall).ok_or_else(not_a_line)?;
        let (kit, top) = match &tower.barrier {
            Some(b) if b.piece == Piece::Tower => (b.kit.name().to_owned(), b.top),
            _ => return Err(not_a_line()),
        };
        let prefix = format!("{wall}-");
        let mut ids: Vec<String> = self
            .sites
            .range(prefix.clone()..)
            .take_while(|(id, _)| id.starts_with(&prefix))
            .filter(|(id, site)| site.defence() && piece_suffix(&id[prefix.len()..]))
            .map(|(id, _)| id.clone())
            .collect();
        // Each arm runs from the tower to the far edge of its last piece.
        let corner = tower.center;
        let mut ends: BTreeMap<[i32; 2], f64> = BTreeMap::new();
        for site in ids.iter().map(|id| &self.sites[id].plan) {
            let offset = site.center - corner;
            let axis = direction(offset);
            let reach = offset.abs().max_element() + site.size.dot(axis.abs()) * 0.5;
            let end = ends.entry(axis.as_ivec2().to_array()).or_default();
            *end = end.max(reach);
        }
        // A gate that ends an arm was drawn to the next whole metre.
        let point = |(axis, reach): (&[i32; 2], &f64)| {
            (corner + glam::IVec2::from(*axis).as_dvec2() * reach.ceil())
                .as_ivec2()
                .to_array()
        };
        let [a, b] = <[_; 2]>::try_from(ends.iter().map(point).collect::<Vec<_>>())
            .map_err(|_| not_a_line())?;
        let gates: BTreeMap<[i64; 2], &String> = ids
            .iter()
            .filter(|id| self.sites[*id].gate())
            .map(|id| (key(self.sites[id].center), id))
            .collect();
        let openings: Vec<[i32; 2]> = gates.keys().map(|&[x, z]| [x as i32, z as i32]).collect();
        // Either arm can be the first: take the order that lays every
        // panel under its own id and every opening where it stands.
        let tower_at = corner.as_ivec2().to_array();
        let points = [[a, tower_at, b], [b, tower_at, a]]
            .into_iter()
            .find(|&points| {
                lay(&kit, top, wall, &points, &openings).is_ok_and(|laid| {
                    laid.len() == ids.len() + 1
                        && laid.iter().all(|(name, site)| {
                            let id = if site.gate() {
                                gates.get(&key(site.center)).copied()
                            } else {
                                Some(name)
                            };
                            id.and_then(|id| self.sites.get(id)).is_some_and(|old| {
                                old.center == site.center
                                    && old.size == site.size
                                    && old.piece() == site.piece()
                            })
                        })
                })
            })
            .ok_or_else(|| {
                format!(
                    "{wall} was edited piece by piece; lay the line again with the wall command"
                )
            })?;
        ids.push(wall.to_owned());
        Ok(Line {
            kit,
            top,
            points,
            ids,
        })
    }

    /// Fit one more opening into a laid line at a whole metre on an arm.
    /// The panels are laid again; every existing opening keeps its id and
    /// pose, closed or open, and the new one takes the next free `id-gateN`.
    pub(crate) fn fit_opening(&mut self, wall: &str, at: [i32; 2]) -> Result<String, String> {
        let Line {
            kit,
            top,
            points,
            ids,
        } = self.wall_line(wall)?;
        let gates: BTreeMap<[i64; 2], &String> = ids
            .iter()
            .filter(|id| self.sites[*id].gate())
            .map(|id| (key(self.sites[id].center), id))
            .collect();
        if gates.contains_key(&key(glam::IVec2::from(at).as_dvec2())) {
            return Err(format!("{wall} already has an opening at {at:?}"));
        }
        let mut openings: Vec<[i32; 2]> =
            gates.keys().map(|&[x, z]| [x as i32, z as i32]).collect();
        openings.push(at);
        let mut free = (1..).map(|n| format!("{wall}-gate{n}"));
        let mut fitted = None;
        let mut pieces = lay(&kit, top, wall, &points, &openings)?;
        // Damage stays with the plot it was done to.
        let mut damaged: Vec<&Site> = (ids.iter())
            .map(|id| &self.sites[id].plan)
            .filter(|old| !old.broken.is_empty())
            .collect();
        for (_, site) in &mut pieces {
            damaged.retain(|old| {
                let same = (old.center, old.size) == (site.center, site.size);
                if same {
                    site.broken.clone_from(&old.broken);
                }
                !same
            });
        }
        if !damaged.is_empty() {
            return Err(format!(
                "a piece of {wall} is broken and cannot be laid again: take it down first"
            ));
        }
        for (name, site) in &mut pieces {
            if !site.gate() {
                continue;
            }
            if let Some(old) = gates.get(&key(site.center)) {
                site.set_gate_closed(self.sites[*old].gate_closed());
                name.clone_from(old);
            } else {
                // Ids are shared by sites, roads and spans.
                *name = free
                    .find(|id| {
                        !self.sites.contains_key(id)
                            && !self.roads.contains_key(id)
                            && !self.spans.contains_key(id)
                    })
                    .expect("unbounded ids");
                fitted = Some(name.clone());
            }
        }
        self.relay(&ids, pieces)?;
        Ok(fitted.expect("the new opening was laid"))
    }
}

// The cardinal unit vector of an offset along one axis.
fn direction(offset: DVec2) -> DVec2 {
    offset.signum() * DVec2::from(offset.abs().cmpgt(DVec2::ZERO))
}

fn key(center: DVec2) -> [i64; 2] {
    center.round().as_i64vec2().to_array()
}

impl World {
    /// Where straight, perpendicular authored roads cross a proposed line on
    /// a whole metre, so an editor can offer a gate at each crossing.
    pub fn wall_crossings(
        &self,
        kit: &str,
        points: [[i32; 2]; 3],
    ) -> Result<Vec<[i32; 2]>, String> {
        let kit = KitName::named(kit)?.kit();
        // An opening's centre clears the tower and the end of its arm.
        let half = kit.opening.width * 0.5;
        let near = kit.tower.size * 0.5 + half;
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
                    if (near..=length - half).contains(&d)
                        && d.fract() == 0.
                        && (p[1] - p[0]).dot(axis) == 0.
                        && (mid - p[0]).dot(mid - p[1]) <= 0.
                    {
                        found.push(mid.as_ivec2().to_array());
                    }
                }
            }
        }
        // Roads that share a street cross the line at one place.
        found.sort_unstable();
        found.dedup();
        Ok(found)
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
        .wall("stone", None, "w1".into(), [[20, 0], [0, 0], [0, 20]], &[])
        .unwrap();
    let approach = world.snapshot().paths["house"].clone().unwrap();
    assert!(
        world
            .wall(
                "stone",
                None,
                "w2".into(),
                [[1, 20], [20, 20], [20, 1]],
                &[]
            )
            .is_err()
    );
    assert_eq!(world.snapshot().paths["house"].as_ref(), Some(&approach));
    let mut ring = world.clone();
    let house = world.sites["house"].plan.clone();
    let mut outside = house.clone();
    outside.center.y = 31.;
    ring.place("house".into(), outside.clone()).unwrap();
    ring.wall(
        "stone",
        None,
        "w2".into(),
        [[1, 20], [20, 20], [20, 1]],
        &[],
    )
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
        .wall(
            "stone",
            None,
            "w2".into(),
            [[1, 20], [20, 20], [20, 5]],
            &[],
        )
        .unwrap();
    scene.execute(place("house", house)).unwrap();
    let mut plug = Site::new([20., 3.], [1.5, 4.], None);
    plug.barrier = Some(Barrier {
        kit: KitName::named("stone").unwrap(),
        piece: Piece::Panel,
        top: None,
        closed: false,
    });
    assert!(scene.execute(place("plug", plug)).is_err());
    assert!(scene.world.snapshot().paths["house"].is_some());
    world
        .wall(
            "stone",
            None,
            "w2".into(),
            [[20, 0], [26, 0], [26, 12]],
            &[],
        )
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
        .roll(&mut house, crate::kit::shape("house"), 73);
    house.door_angle = Some(90.);
    world.place("house".into(), house).unwrap();
    // The second arm runs into the street. Retry under the same id.
    assert!(
        world
            .wall(
                "stone",
                None,
                "watch".into(),
                [[-9, 0], [0, 0], [0, 8]],
                &[]
            )
            .is_err()
    );
    world
        .wall(
            "stone",
            None,
            "watch".into(),
            [[-9, 0], [0, 0], [0, 6]],
            &[],
        )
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
    assert!(terrace.world.sites["watch-gate1"].gate_closed());

    // A gate takes every road along its street, and a road that runs any
    // other way is refused, whichever was built first.
    let gate = r#"{"op":"wall","id":"watch","points":[[-14,0],[4,0],[8,0]],"openings":[[0,0]]}"#;
    let roads = r#"{"op":"road","id":"pass","points":[[0,-12],[0,12]]}
{"op":"road","id":"pass2","points":[[0,-11],[0,-2],[0,11]]}"#;
    let askew = r#"{"op":"road","id":"askew","points":[[-2,-12],[2,12]]}"#;
    let mut wall_first = Session::default();
    lines(&mut wall_first, gate).unwrap();
    lines(&mut wall_first, roads).unwrap();
    assert!(lines(&mut wall_first, askew).is_err());
    let mut roads_first = Session::default();
    lines(&mut roads_first, roads).unwrap();
    assert_eq!(
        roads_first
            .world
            .wall_crossings("stone", [[-14, 0], [4, 0], [8, 0]]),
        Ok(vec![[0, 0]])
    );
    lines(&mut roads_first, gate).unwrap();
    lines(&mut Session::default(), &format!("{askew}\n{gate}")).unwrap_err();
    // Its passage takes the paved width, whatever fitted the road.
    let opening = &roads_first.world.sites["watch-gate1"];
    for kind in ["width", "native_width"] {
        for (width, passes) in [(1.2, true), (2.4, false)] {
            let road = serde_json::json!({kind: width, "points": [[0, -12], [0, 12]]});
            let road: crate::Road = serde_json::from_value(road).unwrap();
            assert_eq!(opening.admits(&road), passes, "{kind} {width}");
        }
    }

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
    let arch = r#"{"op":"site","id":"g","center":[10,0],"size":[4,3],"barrier":{"kit":"stone","piece":"opening"}}"#;
    let deck = r#"{"op":"road","id":"deck","level":"ridge","points":[[10,-4],[10,4]]}"#;
    for [first, second] in [[arch, deck], [deck, arch]] {
        let mut scene = Session::default();
        lines(&mut scene, &format!("{ridge}\n{first}")).unwrap();
        assert!(lines(&mut scene, second).is_err());
    }
}

#[test]
fn fit_opening_relays_a_laid_line_and_keeps_its_gates() {
    use crate::{ClosureAction::Close, Command, Reply, Session};
    let mut terrace = Session::default();
    for line in include_str!("../scenes/terrace.jsonl").lines() {
        run(&mut terrace, serde_json::from_str(line).unwrap()).unwrap();
    }
    let close = Command::GateClosure {
        id: "watch-gate1".into(),
        action: Close,
    };
    run(&mut terrace, close).unwrap();
    let fit = |wall: &str, at| Command::FitOpening {
        wall: wall.into(),
        at,
    };
    let Reply::Opening { id } = terrace.execute(fit("watch", [18, -3])).unwrap() else {
        unreachable!()
    };
    assert_eq!(id, "watch-gate2");
    run(&mut terrace, fit("watch", [18, -3])).unwrap_err();
    // The same line laid in one command, with the first gate still shut.
    let mut fresh = Session::default();
    let scene = include_str!("../scenes/terrace.jsonl").lines();
    for line in scene.take_while(|l| !l.contains(r#""op":"wall""#)) {
        run(&mut fresh, serde_json::from_str(line).unwrap()).unwrap();
    }
    let wall =
        r#"{"op":"wall","id":"watch","points":[[6,4],[18,4],[18,-8]],"openings":[[14,4],[18,-3]]}"#;
    run(&mut fresh, serde_json::from_str(wall).unwrap()).unwrap();
    let plans = |s: &Session| {
        let mut plan = serde_json::to_value(&s.world).unwrap()["sites"].take();
        plan["watch-gate1"]["barrier"]["closed"] = true.into();
        plan
    };
    assert_eq!(plans(&terrace), plans(&fresh));
    assert!(terrace.world.sites["watch-gate1"].gate_closed());
    // A line edited piece by piece has to be laid again.
    run(
        &mut fresh,
        Command::Remove {
            id: "watch-b1".into(),
        },
    )
    .unwrap();
    assert!(fresh.execute(fit("watch", [18, -1])).is_err());

    // Three fits on a cornered line, one of which leaves an arm all
    // openings, give the line that one wall command lays; its asked-for
    // crenellated top survives them and leaves no roof to lift.
    for kit in ["palisade", "stone"] {
        let corner = r#"{"op":"wall","id":"w","points":[[-6,0],[0,0],[0,20]],"openings":[[0,4]],"top":"crenellated"}"#;
        let in_kit = |line: &str, kit: &str| {
            let mut line: serde_json::Value = serde_json::from_str(line).unwrap();
            line["kit"] = kit.into();
            serde_json::from_value(line).unwrap()
        };
        // The narrower palisade gate stops short of the metre the line ends at.
        let mut fitted = Session::default();
        run(&mut fitted, in_kit(corner, kit)).unwrap();
        for at in [[-4, 0], [0, 12], [0, 18]] {
            run(&mut fitted, fit("w", at)).unwrap();
        }
        let mut laid = Session::default();
        let all = r#"{"op":"wall","id":"w","points":[[-6,0],[0,0],[0,20]],"openings":[[0,4],[-4,0],[0,12],[0,18]],"top":"crenellated"}"#;
        run(&mut laid, in_kit(all, kit)).unwrap();
        let pieces = |s: &Session| {
            let mut pieces: Vec<_> = s
                .world
                .sites
                .values()
                .map(|p| (key(p.center), key(p.size * 10.), format!("{:?}", p.piece())))
                .collect();
            pieces.sort();
            pieces
        };
        assert_eq!(pieces(&fitted), pieces(&laid));
        let roofs = |site: &Site| {
            let model = crate::geometry::Model::build("", site, 0., 0.);
            let roof = model.parts().filter(|(part, _)| *part == crate::Part::Roof);
            roof.count()
        };
        let tower = &fitted.world.sites["w"];
        assert_eq!(tower.barrier.as_ref().unwrap().top, Some(Top::Crenellated));
        assert_eq!(roofs(tower), 0);
        assert!(roofs(&terrace.world.sites["watch"]) > 0);
        assert!(crate::check_roof_lift("w", Some(tower)).is_err());
        assert!(crate::check_roof_lift("watch", Some(&terrace.world.sites["watch"])).is_ok());
    }

    // A plan saved before kits were data opens as the same stone line.
    let mut old = serde_json::to_value(&terrace.world).unwrap();
    for site in old["sites"].as_object_mut().unwrap().values_mut() {
        let Some(barrier) = site.as_object_mut().unwrap().remove("barrier") else {
            continue;
        };
        let prop = match barrier["piece"].as_str().unwrap() {
            "panel" => "curtain",
            "tower" => "watchtower",
            _ => "gatehouse",
        };
        site["prop"] = prop.into();
        if barrier["closed"] == true {
            site["gate_closed"] = true.into();
        }
    }
    let mut reopened = Session::default();
    let plan = serde_json::from_value(old).unwrap();
    reopened.execute(Command::Map { plan }).unwrap();
    assert_eq!(
        serde_json::to_value(&reopened.world).unwrap(),
        serde_json::to_value(&terrace.world).unwrap()
    );
}

#[test]
fn the_palisade_kit_lays_closes_and_fits_from_its_own_data() {
    use crate::{ClosureAction::Close, Command, Session};
    let mut terrace = Session::default();
    for line in include_str!("../scenes/terrace.jsonl").lines() {
        let line = line.replace(
            r#""openings":[[14,4]]"#,
            r#""openings":[[14,4]],"kit":"palisade""#,
        );
        run(&mut terrace, serde_json::from_str(&line).unwrap()).unwrap();
    }
    let gate = &terrace.world.sites["watch-gate1"];
    assert_eq!(gate.barrier.as_ref().unwrap().kit.name(), "palisade");
    // Its 4.5 m tower leaves quarter-metre spans; each arm is still covered
    // from the tower face to its end, piece to piece.
    let tower = terrace.world.sites["watch"].center;
    for axis in [DVec2::NEG_X, DVec2::NEG_Y] {
        let mut spans: Vec<_> = (terrace.world.sites.iter())
            .filter(|(id, site)| id.starts_with("watch-") && site.defence())
            .map(|(_, site)| (site.center - tower, site.size.dot(axis.abs()) * 0.5))
            .filter(|&(offset, _)| direction(offset) == axis)
            .map(|(offset, reach)| [offset.dot(axis) - reach, offset.dot(axis) + reach])
            .collect();
        spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_eq!(spans[0][0], 2.25);
        assert!(spans.windows(2).all(|w| w[0][1] == w[1][0]), "{spans:?}");
        assert_eq!(spans.last().unwrap()[1], 12.);
    }
    let close = Command::GateClosure {
        id: "watch-gate1".into(),
        action: Close,
    };
    run(&mut terrace, close).unwrap();
    // Closed leaves fill the 2.8 m between the gate posts, not the 2.5 m
    // of the stone arch: blocking follows the kit.
    let leaves = terrace.world.sites["watch-gate1"].shut_ground()[0];
    assert!((2.5..2.8).contains(&(leaves.max.x - leaves.min.x)));
    let fit = Command::FitOpening {
        wall: "watch".into(),
        at: [18, -3],
    };
    run(&mut terrace, fit).unwrap();
    assert!(terrace.world.sites["watch-gate1"].gate_closed());
    // Every arm length the wall command takes lays, reopens and, split
    // off the whole metre, takes a fitted opening: neighbours share each
    // joint exactly, so admission never reads a rounding as an overlap.
    for length in 5..=82 {
        let mut open = Session::default();
        let wall = serde_json::json!({
            "op": "wall", "id": "w", "kit": "palisade",
            "points": [[length, 0], [0, 0], [0, 8]],
        });
        run(&mut open, serde_json::from_value(wall).unwrap()).unwrap();
        if length >= 13 {
            run(
                &mut open,
                Command::FitOpening {
                    wall: "w".into(),
                    at: [7, 0],
                },
            )
            .unwrap();
        }
    }
    // A recipe line names its kit only when it is not stone, so stone
    // recipes keep the identity of their existing bakes.
    let recipe = |wall: serde_json::Value| {
        let mut recipe = crate::Recipe {
            landscape: crate::Landscape::Highlands,
            ..Default::default()
        };
        recipe.walls = [serde_json::from_value(wall).unwrap()][..]
            .try_into()
            .unwrap();
        recipe
    };
    let points = serde_json::json!([[-20, -20], [0, -20], [0, -40]]);
    let stone = recipe(serde_json::json!({ "points": points }));
    let named = recipe(serde_json::json!({ "kit": "stone", "points": points }));
    let palisade = recipe(serde_json::json!({ "kit": "palisade", "points": points }));
    assert!(!serde_json::to_string(&named).unwrap().contains("kit"));
    let id = crate::regions::identity::recipe_id;
    assert_eq!(id(named).unwrap(), id(stone).unwrap());
    assert_ne!(id(palisade).unwrap(), id(stone).unwrap());
}

#[test]
fn the_kit_check_refuses_what_a_wall_command_could_not_lay() {
    let fall = r#"{ "name": "part", "falls": "bits" }"#;
    let kit = |panel: &str, tower: f64, opening: &str| {
        format!(
            r#"{{"test": {{
                "palette": {{ "footing": [1,1,1,"stone"], "body": [1,1,1,"stone"], "trim": [1,1,1,"stone"],
                  "cap": [1,1,1,"stone"], "timber": [1,1,1,"timber"], "roof": [1,1,1,"tile"],
                  "leaf": [1,1,1,"oak"], "leaf_shade": [1,1,1,"oak"] }},
                "panel": {panel},
                "tower": {{ "size": {tower}, "top": "roofed", "form": {{ "frame": {{ "post": 0.4, "deck": 3, "eave": 2, "roof": 1, "breastwork": [] }} }},
                  "parts": {{ "frame": {fall}, "breastwork": {{ "name": "part", "on": ["frame"], "falls": "bits" }}, "roof": {{ "name": "part", "on": ["frame"], "falls": "bits" }} }} }},
                "opening": {opening},
                "rubble": {{ "bits": {{ "takes": 1, "chunk": [0.5, 0.2, 0.2], "bulk": 1, "most": 9, "height": 0.2, "way": 9, "spread": 0, "costs": {{ "goods": [], "ticks": 1 }} }} }},
                "section": []
            }}}}"#
        )
    };
    let panel = r#"{ "thickness": 1.2, "length": [2, 5], "parts": {} }"#;
    let frame = |width: f64, depth: f64, post: f64, walk: f64| {
        format!(
            r#"{{ "width": {width}, "depth": {depth}, "form": {{ "frame": {{ "post": {post}, "height": 4, "walk": {walk},
                "top": [{{ "course": {{ "y": 0, "height": 0.24, "depth": 1.4, "paint": "timber" }} }}] }} }},
                "parts": {{ "post_a": {fall}, "post_b": {fall}, "walk": {{ "name": "part", "on": ["post_a", "post_b"], "needs": 2, "falls": "bits" }},
                  "hinge_a": {fall}, "hinge_b": {fall}, "leaf_a": {fall}, "leaf_b": {{ "name": "part", "on": ["hinge_b"], "falls": "bits" }} }} }}"#
        )
    };
    let gate = frame(3.5, 3., 0.35, 3.);
    let load = |panel: &str, tower, opening: &str| {
        let kits = crate::barrier::load(&kit(panel, tower, opening))?;
        kits.iter()
            .try_for_each(|(_, kit)| crate::geometry::check_drawn(kit))
    };
    load(panel, 5., &gate).unwrap();
    for (panel, tower, opening) in [
        // Thinner than any site may be.
        (
            r#"{ "thickness": 0.8, "length": [2, 5], "parts": {} }"#,
            5.,
            gate.clone(),
        ),
        // A 5.5 m span fits neither one panel nor two.
        (
            r#"{ "thickness": 1.2, "length": [3, 5], "parts": {} }"#,
            5.,
            gate.clone(),
        ),
        // A 5.5 m panel is longer than a streamed region reads back.
        (
            r#"{ "thickness": 1.2, "length": [3, 6], "parts": {} }"#,
            5.,
            gate.clone(),
        ),
        // So is an 8 m tower, which would also swallow a 4 m arm whole.
        (panel, 8., gate.clone()),
        // A tower thinner than its panels lets the arms cross at the corner.
        (
            r#"{ "thickness": 1.8, "length": [2, 5], "parts": {} }"#,
            1.5,
            gate.clone(),
        ),
        // Half a 4.9 m tower is off the joint grid.
        (panel, 4.9, gate.clone()),
        // A square plot cannot say which way the road runs.
        (panel, 5., frame(3., 3., 0.4, 3.)),
        // Open leaves would swing past the reserved depth.
        (panel, 5., frame(5., 2., 0.3, 3.)),
        // Open leaves' handles reach into the road between 0.4 m posts.
        (panel, 5., frame(3., 2.5, 0.4, 3.)),
        // A walk at 2 m puts its beam in a carrier's way.
        (panel, 5., frame(3.5, 3., 0.35, 2.)),
        // At 2.14 m the beam clears it at the origin by a rounding, which
        // moving the gate onto a terrace shelf can take back.
        (panel, 5., frame(3.5, 3., 0.35, 2.14)),
        // A leaf hangs on a part the kit does not have.
        (panel, 5., gate.replace(r#"["hinge_b"]"#, r#"["hinge_c"]"#)),
    ] {
        assert!(
            load(panel, tower, &opening).is_err(),
            "{panel} {tower} {opening}"
        );
    }
}
