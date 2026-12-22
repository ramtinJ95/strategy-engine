//! Move the stretch of an unpinned road that a new plot would stand on, and
//! only the door paths that stretch served. Ends, junctions and gates stay.
use super::{Footing, Map, routes};
use crate::{
    Road, World,
    network::EPS,
    regions::{check_point, navigation::Entrance, storage::Header},
};
use glam::DVec2;
use std::collections::{BTreeMap, BTreeSet};

/// Road each side of the plot that turns with it, in metres.
const EASE: f64 = 2.;
/// The turn's room beyond the pavement, as a generated road takes.
const TURN: f64 = 0.45;
/// How far round a plot a bend may go. Neighbours are read to 28 m.
const REACH: f64 = 24.;

pub(super) struct Bend {
    pub road: Road,
    /// The new stretch, from where it leaves the old line to where it rejoins.
    stretch: Vec<DVec2>,
}

/// The line before a station, between two stations, and after the second.
/// Both cuts belong to the middle.
fn split(line: &[DVec2], from: f64, to: f64) -> [Vec<DVec2>; 3] {
    let mut parts = [vec![], vec![], vec![]];
    let mut at = 0.;
    for p in line.windows(2) {
        let length = p[0].distance(p[1]);
        let part = usize::from(at >= from) + usize::from(at > to);
        parts[part].push(p[0]);
        for (station, part) in [(from, 1), (to, 1)] {
            if (at..at + length).contains(&station) && station > at {
                parts[part].push(p[0].lerp(p[1], (station - at) / length));
            }
        }
        at += length;
    }
    parts[2].extend(line.last());
    parts
}

fn meet(a: &[DVec2], b: &[DVec2]) -> bool {
    let on = |p: DVec2, line: &[DVec2]| routes::closest(p, line).distance(p) <= EPS;
    a.windows(2).any(|p| {
        b.windows(2).any(|q| {
            let apart = |s: &[DVec2], t: &[DVec2]| {
                let d = s[1] - s[0];
                d.perp_dot(t[0] - s[0]) * d.perp_dot(t[1] - s[0]) < 0.
            };
            (apart(p, q) && apart(q, p)) || on(p[0], q) || on(p[1], q) || on(q[0], p) || on(q[1], p)
        })
    })
}

impl Map<'_> {
    /// Every road the plot of `id` in this world would stand on and may move.
    /// Pinned roads and roads fitted to the land are left for admission to refuse.
    pub(super) fn bends(
        &mut self,
        header: &Header,
        world: &World,
        id: &str,
    ) -> Result<BTreeMap<String, Bend>, String> {
        let plan = &world.sites[id].plan;
        let nav = self.nav;
        let mut bends = BTreeMap::new();
        for (name, road) in nav.roads() {
            if !plan.crosses(road) || !nav.movable(name, road) {
                continue;
            }
            let radius = road.radius();
            let plot = plan.padded(radius);
            let (mut length, mut from, mut to) = (0., f64::INFINITY, f64::NEG_INFINITY);
            for p in road.windows(2) {
                let step = p[0].distance(p[1]);
                let leg = [p[0], p[1]].map(|v| plot.frame.local(v));
                for (a, b) in crate::network::inside(&[plot.local], &leg) {
                    from = from.min(length + a * step);
                    to = to.max(length + b * step);
                }
                length += step;
            }
            let (from, to) = (from - EASE, to + EASE);
            if from < TURN || to > length - TURN {
                return Err(format!("building would cover the end of road {name}"));
            }
            let [before, old, after] = split(road, from, to);
            if nav
                .roads()
                .any(|(other, line)| other != name && meet(&old, line))
            {
                return Err(format!("building would cover a junction of road {name}"));
            }
            if (nav.gates.values()).any(|gate| gate.obstructs(&old, radius)) {
                return Err(format!("building would move road {name} out of its gate"));
            }
            let blocked = || format!("no way round the building for road {name}");
            let stretch = routes::detour(world, radius, TURN, old[0], old[old.len() - 1])
                .filter(|line| line.iter().all(|p| p.distance(plan.center) <= REACH))
                .ok_or_else(blocked)?;
            let mut points = before;
            points.extend(&stretch);
            points.extend(after);
            points.dedup_by(|b, a| a.distance(*b) < 0.01);
            if points.len() > routes::MAX_CART_POINTS {
                return Err(format!("road {name} has no room for another bend"));
            }
            let end = from + stretch.windows(2).map(|p| p[0].distance(p[1])).sum::<f64>();
            if !crate::traffic::passes_crew(&points, [from, end]) {
                return Err(blocked());
            }
            let road = Road::level_ground(points, road.width());
            for &p in &stretch {
                check_point(self.sim.side, p)?;
            }
            if world.sites.values().any(|site| site.bars(&road)) {
                return Err(blocked());
            }
            let moved = Road::level_ground(stretch, road.width());
            self.road_bed(header, name, &moved)?;
            let stretch = moved.to_vec();
            bends.insert(name.to_owned(), Bend { road, stretch });
        }
        Ok(bends)
    }

    /// Every door path after the bends: refit where its road moved away from
    /// it or across it, untouched elsewhere.
    pub(super) fn reconnect(
        &mut self,
        header: &Header,
        world: &World,
        bends: &BTreeMap<String, Bend>,
        id: &str,
    ) -> Result<BTreeMap<String, Entrance>, String> {
        let mut paths = self.nav.paths.clone();
        if bends.is_empty() {
            return Ok(paths);
        }
        let cut_off = |name: &str| format!("new approach would disconnect {name} from its road");
        let mut world = world.clone();
        world.graded = Some((header.relief(), self.nav.bench));
        let mut moved = BTreeSet::new();
        for (name, entry) in &self.nav.paths {
            let Some(path) = entry.road.as_ref().filter(|_| name != id) else {
                continue;
            };
            let end = path[path.len() - 1];
            let served =
                (world.roads.values()).any(|road| routes::closest(end, road).distance(end) <= EPS);
            if served && !bends.values().any(|b| meet(&b.stretch, path)) {
                continue;
            }
            // Fitted steps and their graded path stay where they were built.
            if entry.approach.is_some() {
                return Err(cut_off(name));
            }
            if !world.sites.contains_key(name) {
                let page = self.page(entry.owner)?;
                let site = page.sites.iter().find(|(n, _)| n == name);
                let (_, site) = site.ok_or("missing building")?;
                world.sites.insert(name.clone(), site.clone());
            }
            moved.insert(name.as_str());
        }
        for (name, path) in routes::connect_where(&world, &[], |name| moved.contains(name)) {
            let center = world.sites[name].center;
            let path = path
                .filter(|path| path.iter().all(|p| p.distance(center) <= super::APPROACH))
                .ok_or_else(|| cut_off(name))?;
            let what = format!("the road approach to {name}");
            self.on_dug(header, &what, Footing::path(&path))?;
            paths.get_mut(name).expect("known entrance").road = Some(path);
        }
        Ok(paths)
    }
}
