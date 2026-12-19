use super::{DVec2, Side, Site, World};
use std::collections::BTreeMap;

pub(crate) const ROAD_RADIUS: f64 = 1.0;
pub(crate) const PATH_RADIUS: f64 = 0.5;
const SETBACK: f64 = PATH_RADIUS + 0.25;

struct Bounds {
    min: DVec2,
    max: DVec2,
}

impl Bounds {
    // Clip a segment to the open interior. Touching a padded edge is legal:
    // that's precisely where a detour follows the side of a building.
    fn cuts(&self, a: DVec2, b: DVec2) -> bool {
        let (mut enter, mut exit) = (0.0_f64, 1.0_f64);
        for axis in 0..2 {
            let delta = b[axis] - a[axis];
            if delta == 0.0 {
                if a[axis] <= self.min[axis] || a[axis] >= self.max[axis] {
                    return false;
                }
            } else {
                let t0 = (self.min[axis] - a[axis]) / delta;
                let t1 = (self.max[axis] - a[axis]) / delta;
                enter = enter.max(t0.min(t1));
                exit = exit.min(t0.max(t1));
            }
        }
        enter < exit
    }

    fn corners(&self) -> [DVec2; 4] {
        [
            self.min,
            DVec2::new(self.max.x, self.min.y),
            self.max,
            DVec2::new(self.min.x, self.max.y),
        ]
    }
}

impl Site {
    fn padded(&self, margin: f64) -> Bounds {
        let half = self.size * 0.5 + DVec2::splat(margin);
        Bounds {
            min: self.center - half,
            max: self.center + half,
        }
    }

    pub(super) fn crowds(&self, other: &Self) -> bool {
        let a = self.padded(SETBACK);
        let b = other.padded(SETBACK);
        a.min.cmplt(b.max).all() && b.min.cmplt(a.max).all()
    }

    pub(super) fn blocks(&self, road: &[DVec2]) -> bool {
        let bounds = self.padded(ROAD_RADIUS);
        road.windows(2).any(|p| bounds.cuts(p[0], p[1]))
    }

    // The first short segment leaves the door perpendicular to the wall.
    pub(super) fn entrance(&self) -> Option<(DVec2, DVec2)> {
        let side = self.door?;
        let point = |margin| {
            let b = self.padded(margin);
            match side {
                Side::North => DVec2::new(self.center.x, b.min.y),
                Side::East => DVec2::new(b.max.x, self.center.y),
                Side::South => DVec2::new(self.center.x, b.max.y),
                Side::West => DVec2::new(b.min.x, self.center.y),
            }
        };
        Some((point(0.0), point(SETBACK)))
    }
}

struct Link {
    distance: f64,
    next: DVec2,
    // None marks the last leg onto a road.
    corner: Option<usize>,
}

fn improve(best: &mut Option<Link>, candidate: Link) {
    if best
        .as_ref()
        .is_none_or(|old| candidate.distance < old.distance)
    {
        *best = Some(candidate);
    }
}

pub(super) fn connect(world: &World) -> BTreeMap<&str, Option<Vec<DVec2>>> {
    let bounds: Vec<_> = world.sites.values().map(|s| s.padded(SETBACK)).collect();
    let corners: Vec<_> = bounds.iter().flat_map(Bounds::corners).collect();
    let clear = |a, b| !bounds.iter().any(|bnd| bnd.cuts(a, b));

    // Project onto segments, not just road vertices. A blocked projection
    // needs a detour via one of the visible footprint corners instead.
    let direct = |from: DVec2| {
        let mut best = None;
        for road in world.roads.values() {
            for pair in road.windows(2) {
                let delta = pair[1] - pair[0];
                let t = (from - pair[0]).dot(delta) / delta.length_squared();
                let next = pair[0] + delta * t.clamp(0.0, 1.0);
                if clear(from, next) {
                    improve(
                        &mut best,
                        Link {
                            distance: from.distance(next),
                            next,
                            corner: None,
                        },
                    );
                }
            }
        }
        best
    };

    // Multi-source Dijkstra, working back from all roads. Each settled
    // corner can be shared by every doorstep. Stable ID order breaks ties.
    let mut links: Vec<_> = corners.iter().copied().map(direct).collect();
    let mut settled = vec![false; corners.len()];
    let via = |from: DVec2, i: usize, remaining: f64| Link {
        distance: from.distance(corners[i]) + remaining,
        next: corners[i],
        corner: Some(i),
    };
    while let Some((i, distance)) = links
        .iter()
        .enumerate()
        .filter(|(i, _)| !settled[*i])
        .filter_map(|(i, link)| Some((i, link.as_ref()?.distance)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
    {
        settled[i] = true;
        for (j, &point) in corners.iter().enumerate() {
            if !settled[j] && clear(point, corners[i]) {
                improve(&mut links[j], via(point, i, distance));
            }
        }
    }

    let route = |door, start| {
        let mut best = direct(start);
        for (i, link) in links.iter().enumerate() {
            if let Some(link) = link
                && clear(start, corners[i])
            {
                improve(&mut best, via(start, i, link.distance));
            }
        }
        let mut path = vec![door, start];
        let mut link = best.as_ref()?;
        loop {
            if path.last() != Some(&link.next) {
                path.push(link.next);
            }
            let Some(i) = link.corner else {
                return Some(path);
            };
            link = links[i].as_ref().expect("only settled corners are linked");
        }
    };
    world
        .sites
        .iter()
        .filter_map(|(id, site)| {
            let (door, start) = site.entrance()?;
            Some((id.as_str(), route(door, start)))
        })
        .collect()
}
