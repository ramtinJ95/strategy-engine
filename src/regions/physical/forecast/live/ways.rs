//! Where someone alone can walk in the streamed valley, and stand without
//! being in anyone's way.
use super::{Map, Navigation};
use crate::{
    Motion, Road,
    motion::{Between, End, Route},
    network::{EPS, Routing},
    routes::{self, Ribbon},
    terrain::GROUND,
    traffic::{
        self,
        recall::{self, SIDESTEP},
        walk::{Place, STATION, Way, Ways},
    },
};
use glam::{DVec2, DVec3};

/// How far along its road from a place someone may stand and be there.
const NEAR: f64 = 16.;
/// How far off a road's edge or anything else that has to stay free the
/// middle of someone's body stands.
const CLEAR: f64 = 0.65;

impl Navigation {
    /// The road someone who points here means, and the point on it.
    fn road_at(&self, p: DVec2, reach: f64) -> Option<(&Road, DVec2)> {
        (self.roads())
            .map(|(_, road)| (road, routes::closest(p, road)))
            .filter(|(road, at)| at.distance(p) <= road.width() * 0.5 + reach)
            .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)))
    }

    /// Whether someone here is off every road, door path and gate.
    fn keeps_free(&self, p: DVec2) -> bool {
        let off = |line: &[DVec2], width: f64| {
            routes::closest(p, line).distance(p) >= (width * 0.5 + CLEAR).max(SIDESTEP) - EPS
        };
        self.roads().all(|(_, road)| off(road, road.width()))
            && (self.paths.values())
                .filter_map(|e| e.road.as_ref())
                .all(|path| off(path, 2. * routes::PATH_RADIUS))
            && !(self.passages.values())
                .any(|gate| gate.padded(0.).expanded(SIDESTEP + CLEAR).contains(p))
    }

    /// From an end to the road.
    fn onto_road(&self, end: &End) -> Result<Vec<crate::RoutePoint<'static>>, String> {
        let point = |at| crate::RoutePoint { at, level: GROUND };
        Ok(match end {
            End::Door(id) => self.path(id)?.iter().map(|&p| point(p)).collect(),
            End::Beside { road, .. } | End::Here(road) => vec![point(*road)],
        })
    }
}

impl Map<'_> {
    /// Where someone in the middle of a road can stand on this side of it,
    /// off everything that has to stay free.
    fn spot(&mut self, road: DVec2, out: DVec2) -> Option<(DVec2, DVec3)> {
        let (on, _) = self.nav.road_at(road, EPS)?;
        let on_line = routes::closest(road, on).distance(road) <= 1e-6;
        let side = road + out * (on.width() * 0.5 + CLEAR).max(SIDESTEP);
        if !on_line || !self.nav.keeps_free(side) {
            return None;
        }
        let (_, lift) =
            Motion::body(traffic::SPEED, traffic::LOADED_WIDTH, traffic::HEIGHT).ok()?;
        let at = DVec3::new(road.x, self.height(road).ok()? + lift, road.y);
        Some((side, self.roadside(at, side)?))
    }
}

impl Ways for Map<'_> {
    fn way(&mut self, from: &End, to: &End) -> Result<Way, String> {
        let [start, end] = [from, to].map(|end| self.nav.onto_road(end));
        let (start, end) = (start?, end?);
        let mut path = (self.nav)
            .join(&start, &end, ["here", "there"], traffic::WIDTH, |p, r| {
                (p, r)
            })
            .map_err(|_| "There is no open way there")?;
        if matches!(from, End::Beside { .. }) {
            path[0].1 = Ribbon::Native;
        }
        let ends = [&start, &end].map(|path| path.last().expect("a road point").at);
        let route = Route::Walk {
            from: from.clone(),
            to: to.clone(),
        };
        let leg = traffic::Leg::walk(&mut *self, route, Between::Solved(path))?;
        Way::new(leg, ends, |road, out| self.spot(road, out).map(|s| s.1))
    }

    fn stop(&mut self, place: &Place, taken: &[DVec2]) -> Result<End, String> {
        let nav = self.nav;
        let (road, at) = match place {
            Place::Site(id) => {
                let landing = *nav.path(id)?.last().expect("connected path");
                nav.road_at(landing, EPS)
            }
            Place::Road(at) => nav.road_at((*at).into(), CLEAR),
        }
        .ok_or("There is no road here")?;
        // The stations of that road by how far they are from the place.
        let mut line = Vec::new();
        let (mut start, mut middle) = (0., 0.);
        for p in road.windows(2) {
            let length = p[0].distance(p[1]);
            let along = (at - p[0]).dot(p[1] - p[0]) / length;
            if (0. ..=length).contains(&along)
                && p[0].lerp(p[1], along / length).distance(at) < 1e-6
            {
                middle = start + along;
            }
            line.push((start, length, p[0], p[1]));
            start += length;
        }
        for i in 0..=(NEAR / STATION) as i32 {
            for s in [
                middle + f64::from(i) * STATION,
                middle - f64::from(i) * STATION,
            ] {
                let Some((first, length, a, b)) =
                    line.iter().find(|l| (l.0..=l.0 + l.1).contains(&s))
                else {
                    continue;
                };
                let out = (b - a).normalize().perp();
                let p = a.lerp(*b, (s - first) / length);
                if let Some(end) = [out, -out].iter().find_map(|&o| self.beside(p, o, taken)) {
                    return Ok(end);
                }
            }
        }
        Err("There is no room to wait here".into())
    }

    fn beside(&mut self, road: DVec2, out: DVec2, taken: &[DVec2]) -> Option<End> {
        let (side, _) = self.spot(road, out)?;
        let apart = |p: &DVec2| (*p - side).abs().max_element() >= 2. * CLEAR;
        (taken.iter().all(apart)).then_some(End::Beside { road, side })
    }

    fn roadside(&mut self, road: DVec3, side: DVec2) -> Option<DVec3> {
        recall::roadside(&mut *self, road, side)
    }
}
