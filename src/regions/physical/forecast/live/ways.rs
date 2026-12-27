//! Where someone alone can walk in the streamed valley, and stand without
//! being in anyone's way.
use super::{
    super::{SearchMap, Zones},
    Map, Navigation,
};
use crate::{
    Motion, Road,
    kit::villagers::{Gait, Kind},
    motion::{Between, End, Route},
    network::{EPS, Routing},
    regions::physical::{
        forecast::open::{Lost, Spot, Turn},
        ground::CELL,
    },
    routes::{self, Ribbon},
    terrain::GROUND,
    traffic::{
        self, Leg,
        recall::{self, SIDESTEP},
        walk::{Claims, PAST, Place, STATION, Way, Ways},
    },
};
use glam::{DVec2, DVec3, Vec3Swizzles};
use std::sync::Arc;

/// How far along its road from a place someone may stand and be there.
const NEAR: f64 = 16.;
/// How far from a point of open ground, if others stand on it: room for some
/// sixty people.
pub(super) const AROUND: f64 = 12.;
/// How far off a point nobody can stand on they still mean the ground by it.
const MEANT: f64 = 1.;
/// How far off a road's edge or anything else that has to stay free the
/// middle of someone's body stands.
pub(super) const CLEAR: f64 = 0.65;
/// How far off the plot of a gate it is, once it stands in nobody's way
/// there: the plot has the leaves, whichever way they swing. It is what a gate
/// needs free to shut, and a little more. Whoever steps aside from a road
/// keeps farther off, for the file that goes through.
pub(super) const BY_GATE: f64 = routes::PATH_RADIUS + EPS;

/// How far apart two people stand: a third gets through between them, on the
/// grid a way is looked for on. So no crowd shuts anyone in.
pub(super) const APART: f64 = 2. * PAST + CELL;

impl Navigation {
    /// The road someone who points here means, and the point on it.
    pub(super) fn road_at(&self, p: DVec2, reach: f64) -> Option<(&Road, DVec2)> {
        (self.roads())
            .map(|(_, road)| (road, routes::closest(p, road)))
            .filter(|(road, at)| at.distance(p) <= road.width() * 0.5 + reach)
            .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)))
    }

    /// How wide the road is that this point is on the middle of, if any.
    pub(in crate::regions::physical::forecast) fn road_under(&self, p: DVec2) -> Option<f64> {
        (self.road_at(p, EPS))
            .filter(|(on, _)| routes::closest(p, on).distance(p) <= 1e-6)
            .map(|(on, _)| on.width())
    }

    /// Where whoever comes out of a door here goes on: along the road, or
    /// over the ground of a closed one.
    pub(in crate::regions::physical::forecast) fn joins(&self, at: DVec2) -> Spot {
        let on = (self.roads())
            .filter(|(id, _)| self.closed.as_deref() != Some(*id))
            .any(|(_, road)| routes::closest(at, road).distance(at) <= EPS);
        Spot {
            road: on.then_some(at),
            open: (!on).then_some(at),
        }
    }

    /// Whether someone here is off every road and door path, with this much
    /// room to spare, and this far off every gate.
    pub(super) fn keeps_free(&self, p: DVec2, gates: f64, spare: f64) -> bool {
        let off = |line: &[DVec2], width: f64| {
            routes::closest(p, line).distance(p)
                >= (width * 0.5 + CLEAR).max(SIDESTEP) + spare - EPS
        };
        self.roads().all(|(_, road)| off(road, road.width()))
            && (self.paths.values())
                .filter_map(|e| e.road.as_ref())
                .all(|path| off(path, 2. * routes::PATH_RADIUS))
            && !(self.passages.values())
                .any(|gate| gate.gate() && gate.padded(0.).expanded(gates).contains(p))
    }

    /// What leads from an end to the road, and where the search takes over.
    fn sets_out(&self, end: &End) -> Result<(Vec<crate::RoutePoint<'static>>, Spot), String> {
        let spot = |road, open| Spot { road, open };
        Ok(match end {
            End::Door(id) => {
                let point = |&at| crate::RoutePoint { at, level: GROUND };
                let path: Vec<_> = self.path(id)?.iter().map(point).collect();
                let landing = path.last().ok_or("a door needs a path")?.at;
                (path, self.joins(landing))
            }
            End::Beside { road, side } => (vec![], spot(Some(*road), Some(*side))),
            End::At(at) => (vec![], spot(None, Some(*at))),
            End::Here(at) => (vec![], spot(Some(*at), Some(*at))),
        })
    }
}

impl Map<'_> {
    fn spot(
        &mut self,
        kind: Kind,
        road: DVec2,
        out: DVec2,
        zones: Zones<'_>,
    ) -> Option<(DVec2, DVec3)> {
        let side = if let Some(width) = self.nav.road_under(road) {
            road + out * (width * 0.5 + CLEAR).max(SIDESTEP)
        } else {
            // People keep apart along the map's axes. So whoever leaves a
            // slanted line square to it gets in the way of the next one on
            // it. Along the axis that lies most across it they do not, and
            // they go on until the line passes them by.
            let across = out.abs();
            let far = SIDESTEP * (1. + across.min_element() / across.max_element());
            road + if across.x >= across.y {
                DVec2::new(far.copysign(out.x), 0.)
            } else {
                DVec2::new(0., far.copysign(out.y))
            }
        };
        Some((side, self.aside(kind, road, side, zones)?))
    }

    fn aside(&mut self, kind: Kind, road: DVec2, side: DVec2, zones: Zones<'_>) -> Option<DVec3> {
        let (_, lift) =
            Motion::body(traffic::SPEED, traffic::LOADED_WIDTH, traffic::HEIGHT).ok()?;
        if self.nav.road_under(road).is_none() {
            let clear = self.fits_with(kind.gait(), side, zones)
                && (self.ask_with_works(kind.gait(), zones.works, |land, sim| {
                    land.sees(sim, road, side)
                }))
                .ok()?;
            let [from, to] = [road, side].map(|p| clear.then(|| self.height(p).ok()).flatten());
            let to = to.filter(|to| from.is_some_and(|from| (to - from).abs() <= recall::STEP))?;
            return Some(DVec3::new(side.x, to + lift, side.y));
        }
        if !self.nav.keeps_free(side, SIDESTEP + CLEAR, 0.) {
            return None;
        }
        let at = DVec3::new(road.x, self.height(road).ok()? + lift, road.y);
        self.roadside(at, side)
    }

    fn beside(
        &mut self,
        kind: Kind,
        road: DVec2,
        out: DVec2,
        others: &Claims,
        zones: Zones<'_>,
    ) -> Option<End> {
        let (side, _) = self.spot(kind, road, out, zones)?;
        (others.leave(side, APART)).then_some(End::Beside { road, side })
    }

    pub(super) fn off_works(keep_off: &[crate::spatial::Rect], at: DVec2) -> bool {
        !keep_off.iter().any(|area| area.contains(at))
    }

    pub(super) fn fits(&mut self, gait: &Gait, at: DVec2) -> bool {
        self.fits_with(gait, at, Zones::default())
    }

    pub(super) fn fits_with(&mut self, gait: &Gait, at: DVec2, zones: Zones<'_>) -> bool {
        Self::off_works(zones.keep_off, at)
            && self.nav.keeps_free(at, BY_GATE, 0.)
            && (self.ask_with_works(gait, zones.works, |land, sim| land.round(sim, at)))
                .is_ok_and(|r| r.is_some())
    }

    pub(super) fn clearing(
        &mut self,
        gait: &Gait,
        at: DVec2,
        others: &Claims,
        zones: Zones<'_>,
        rank: impl Fn(DVec2) -> Option<u8>,
    ) -> Result<DVec2, String> {
        let Some(meant) = around(at, MEANT).find(|&p| self.fits_with(gait, p, zones)) else {
            let bar = self.bar_reason(gait, at, zones.works, false)?;
            return Err(bar.unwrap_or_else(|| "There is no room to wait here".into()));
        };
        let mut best: Option<(u8, DVec2)> = None;
        for p in around(meant, AROUND) {
            let Some(rank) = rank(p).filter(|r| best.is_none_or(|b| *r < b.0)) else {
                continue;
            };
            // Never round a corner or behind a wall.
            if others.leave(p, APART)
                && self.fits_with(gait, p, zones)
                && (p == meant
                    || self
                        .ask_with_works(gait, zones.works, |land, sim| land.sees(sim, meant, p))?)
            {
                best = Some((rank, p));
                if rank == 0 {
                    break;
                }
            }
        }
        best.map(|b| b.1)
            .ok_or_else(|| "Too many people stand here".into())
    }

    /// Laying a way reads the pages along it again and again, and those of
    /// whatever stands astride a seam beside it: as many are held meanwhile as
    /// while an edit finds ways, and let go after.
    fn holding<T>(&mut self, lay: impl FnOnce(&mut Self) -> T) -> T {
        let room = self.sim.room;
        self.sim.hold(room.max(crate::regions::physical::WAY));
        let laid = lay(self);
        self.sim.hold(room);
        laid
    }

    fn way_with(
        &mut self,
        kind: Kind,
        from: &End,
        to: &End,
        others: &Claims,
        zones: Zones<'_>,
    ) -> Result<Way, String> {
        self.holding(|map| {
            let [(out, start), (into, goal)] = [map.nav.sets_out(from)?, map.nav.sets_out(to)?];
            let way = (map.seek_with(start, goal, kind.gait(), &others.spots, &[], zones.works)?)
                .map_err(|lost| match lost {
                Lost::NoWay => "There is no open way there",
                Lost::TooFar => "The way there is too long to find",
            })?;
            map.along(kind, [from, to], [&out, &into], &way, &others.spots, zones)
        })
    }

    fn still_with(
        &mut self,
        kind: Kind,
        [from, to]: [&End; 2],
        old: &Way,
        part: (f64, f64),
        zones: Zones<'_>,
    ) -> bool {
        let turns = old.part(part);
        self.holding(|map| {
            map.open(kind, &turns, zones.works)
                && map.lay_again(kind, [from, to], &turns, &[], zones).is_ok()
        })
    }

    fn again_with(
        &mut self,
        kind: Kind,
        [from, to]: [&End; 2],
        old: &Way,
        zones: Zones<'_>,
    ) -> Option<Way> {
        let turns: Vec<_> = old.turns().collect();
        self.holding(|map| {
            (map.open(kind, &turns, zones.works)).then(|| {
                map.lay_again(kind, [from, to], &turns, old.past(), zones)
                    .ok()
            })?
        })
    }

    fn stop_with(
        &mut self,
        kind: Kind,
        place: &Place,
        others: &Claims,
        zones: Zones<'_>,
    ) -> Result<End, String> {
        let nav = self.nav;
        let (road, at) = match place {
            Place::Site(id) => {
                let landing = *nav.path(id)?.last().expect("connected path");
                nav.road_at(landing, EPS).ok_or("There is no road here")?
            }
            Place::Ground(at) => match nav.road_at((*at).into(), CLEAR) {
                Some(found) => found,
                None => {
                    let spot = self.clearing(kind.gait(), (*at).into(), others, zones, |_| Some(0));
                    return spot.map(End::At);
                }
            },
        };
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
                if let Some(end) = [out, -out]
                    .iter()
                    .find_map(|&o| self.beside(kind, p, o, others, zones))
                {
                    return Ok(end);
                }
            }
        }
        Err("There is no room to wait here".into())
    }

    fn leaves_with(&mut self, kind: Kind, at: DVec2, works: &[crate::spatial::Rect]) -> bool {
        self.nav.road_under(at).is_some()
            || (self.ask_with_works(kind.gait(), works, |land, sim| {
                land.pass(&[], at);
                land.leaves(sim, at)
            }))
            .is_ok_and(|cells| !cells.is_empty())
    }

    fn within_walls_with(&mut self, kind: Kind, at: DVec2, works: &[crate::spatial::Rect]) -> bool {
        self.ask_with_works(kind.gait(), works, |land, sim| land.within_walls(sim, at)) == Ok(true)
    }

    fn off_with(
        &mut self,
        kind: Kind,
        at: DVec2,
        to: Option<&End>,
        others: &Claims,
        zones: Zones<'_>,
    ) -> Option<End> {
        const TRIES: usize = 6;
        let mut shut: Vec<DVec2> = Vec::new();
        for p in around(at, AROUND) {
            if !others.leave(p, APART)
                || others.bumps(at, p)
                || self.within_walls_with(kind, p, zones.works)
                || !self.fits_with(kind.gait(), p, zones)
                || !self.leaves_with(kind, p, zones.works)
            {
                continue;
            }
            let mut sees = |q: DVec2| {
                self.ask_with_works(kind.gait(), zones.works, |land, sim| land.sees(sim, q, p))
            };
            if shut.iter().any(|&q| sees(q) == Ok(true)) {
                continue;
            }
            let Some(to) = to else {
                return Some(End::At(p));
            };
            self.anew();
            if self.way_with(kind, &End::At(p), to, others, zones).is_ok() {
                return Some(End::At(p));
            }
            shut.push(p);
            if shut.len() == TRIES {
                break;
            }
        }
        shut.first().copied().map(End::At)
    }

    fn crew_with(&mut self, kind: Kind, leg: &Arc<Leg>, zones: Zones<'_>) -> Option<Way> {
        let (from, to, _) = leg.endpoints();
        let landing = |id: &str| leg.passes(*self.nav.path(id).ok()?.last()?);
        let line = leg.between_places(landing(from)?, landing(to)?);
        let mut turns: Vec<(DVec2, bool)> = Vec::new();
        for p in line.into_iter().map(|p| p.xz()) {
            let last = turns.last().map(|t| t.0);
            if last.is_none_or(|q| q.distance(p) > 1e-3) {
                let middle = last.map(|q| q.midpoint(p));
                turns.push((p, middle.is_some_and(|m| self.nav.road_under(m).is_none())));
            }
        }
        Way::new(leg.clone(), turns.into_iter(), &[], |road, out| {
            self.spot(kind, road, out, zones).map(|s| s.1)
        })
        .ok()
    }
}

fn ring_offsets(reach: f64) -> Vec<glam::IVec2> {
    let n = (reach / STATION) as i32;
    let mut near: Vec<_> = (-n..=n)
        .flat_map(|z| (-n..=n).map(move |x| glam::IVec2::new(x, z)))
        .filter(|d| f64::from(d.length_squared()).sqrt() * STATION <= reach)
        .collect();
    near.sort_by_key(|d| (d.length_squared(), d.y, d.x));
    near
}

pub(super) fn around(at: DVec2, reach: f64) -> impl Iterator<Item = DVec2> {
    static AROUND_OFFSETS: std::sync::LazyLock<Vec<glam::IVec2>> =
        std::sync::LazyLock::new(|| ring_offsets(AROUND));
    static MEANT_OFFSETS: std::sync::LazyLock<Vec<glam::IVec2>> =
        std::sync::LazyLock::new(|| ring_offsets(MEANT));
    let offsets: std::borrow::Cow<'static, [glam::IVec2]> = if reach == AROUND {
        std::borrow::Cow::Borrowed(&AROUND_OFFSETS)
    } else if reach == MEANT {
        std::borrow::Cow::Borrowed(&MEANT_OFFSETS)
    } else {
        std::borrow::Cow::Owned(ring_offsets(reach))
    };
    (0..offsets.len()).map(move |i| at + offsets[i].as_dvec2() * STATION)
}

impl Ways for Map<'_> {
    fn way(&mut self, kind: Kind, from: &End, to: &End, others: &Claims) -> Result<Way, String> {
        self.way_with(kind, from, to, others, Zones::default())
    }

    fn still(&mut self, kind: Kind, [from, to]: [&End; 2], old: &Way, part: (f64, f64)) -> bool {
        self.still_with(kind, [from, to], old, part, Zones::default())
    }

    fn again(&mut self, kind: Kind, [from, to]: [&End; 2], old: &Way) -> Option<Way> {
        self.again_with(kind, [from, to], old, Zones::default())
    }

    fn anew(&mut self) {
        self.cost.visits = 0;
    }

    fn stop(&mut self, kind: Kind, place: &Place, others: &Claims) -> Result<End, String> {
        self.stop_with(kind, place, others, Zones::default())
    }

    fn holds(&mut self, kind: Kind, road: DVec2, side: DVec2) -> bool {
        self.aside(kind, road, side, Zones::default()).is_some()
    }

    fn ground(&mut self, at: DVec2) -> Result<DVec3, String> {
        let (_, lift) = Motion::body(traffic::SPEED, traffic::WIDTH, traffic::HEIGHT)?;
        Ok(DVec3::new(at.x, self.height(at)? + lift, at.y))
    }

    fn stands(&mut self, kind: Kind, at: DVec2) -> bool {
        self.fits(kind.gait(), at)
    }

    fn leaves(&mut self, kind: Kind, at: DVec2) -> bool {
        self.leaves_with(kind, at, &[])
    }

    fn within_walls(&mut self, kind: Kind, at: DVec2) -> bool {
        self.within_walls_with(kind, at, &[])
    }

    fn off(&mut self, kind: Kind, at: DVec2, to: Option<&End>, others: &Claims) -> Option<End> {
        self.off_with(kind, at, to, others, Zones::default())
    }

    fn crew(&mut self, kind: Kind, leg: &Arc<Leg>) -> Option<Way> {
        self.crew_with(kind, leg, Zones::default())
    }

    fn roadside(&mut self, road: DVec3, side: DVec2) -> Option<DVec3> {
        recall::roadside(&mut *self, road, side)
    }
}

impl Ways for SearchMap<'_, '_> {
    fn way(&mut self, kind: Kind, from: &End, to: &End, others: &Claims) -> Result<Way, String> {
        self.map.way_with(kind, from, to, others, self.ctx.zones())
    }

    fn still(&mut self, kind: Kind, [from, to]: [&End; 2], old: &Way, part: (f64, f64)) -> bool {
        self.map
            .still_with(kind, [from, to], old, part, self.ctx.zones())
    }

    fn again(&mut self, kind: Kind, [from, to]: [&End; 2], old: &Way) -> Option<Way> {
        self.map.again_with(kind, [from, to], old, self.ctx.zones())
    }

    fn anew(&mut self) {
        self.map.anew();
    }

    fn stop(&mut self, kind: Kind, place: &Place, others: &Claims) -> Result<End, String> {
        self.map.stop_with(kind, place, others, self.ctx.zones())
    }

    fn holds(&mut self, kind: Kind, road: DVec2, side: DVec2) -> bool {
        self.map.aside(kind, road, side, self.ctx.zones()).is_some()
    }

    fn ground(&mut self, at: DVec2) -> Result<DVec3, String> {
        self.map.ground(at)
    }

    fn stands(&mut self, kind: Kind, at: DVec2) -> bool {
        self.map.fits_with(kind.gait(), at, self.ctx.zones())
    }

    fn leaves(&mut self, kind: Kind, at: DVec2) -> bool {
        self.map.leaves_with(kind, at, &self.ctx.works)
    }

    fn within_walls(&mut self, kind: Kind, at: DVec2) -> bool {
        self.map.within_walls_with(kind, at, &self.ctx.works)
    }

    fn off(&mut self, kind: Kind, at: DVec2, to: Option<&End>, others: &Claims) -> Option<End> {
        self.map.off_with(kind, at, to, others, self.ctx.zones())
    }

    fn crew(&mut self, kind: Kind, leg: &Arc<Leg>) -> Option<Way> {
        self.map.crew_with(kind, leg, self.ctx.zones())
    }

    fn roadside(&mut self, road: DVec3, side: DVec2) -> Option<DVec3> {
        self.map.roadside(road, side)
    }
}

impl Map<'_> {
    fn open(
        &mut self,
        kind: Kind,
        turns: &[(DVec2, bool)],
        works: &[crate::spatial::Rect],
    ) -> bool {
        turns.windows(2).all(|pair| {
            let [(a, _), (b, open)] = [pair[0], pair[1]];
            if open {
                (self.ask_with_works(kind.gait(), works, |land, sim| land.sees(sim, a, b)))
                    .is_ok_and(|sees| sees)
            } else {
                self.nav.graph().is_ok_and(|roads| roads.runs(a, b))
            }
        })
    }

    fn lay_again(
        &mut self,
        kind: Kind,
        [from, to]: [&End; 2],
        turns: &[(DVec2, bool)],
        past: &[DVec2],
        zones: Zones<'_>,
    ) -> Result<Way, String> {
        let way: Vec<_> = turns.iter().map(|&(at, open)| Turn { at, open }).collect();
        let [(out, _), (into, _)] = [self.nav.sets_out(from)?, self.nav.sets_out(to)?];
        self.along(kind, [from, to], [&out, &into], &way, past, zones)
    }

    fn along(
        &mut self,
        kind: Kind,
        [from, to]: [&End; 2],
        [out, into]: [&[crate::RoutePoint<'static>]; 2],
        way: &[Turn],
        past: &[DVec2],
        zones: Zones<'_>,
    ) -> Result<Way, String> {
        let ends = [way.first(), way.last()].map(|p| p.expect("a way has ends").at);
        let there = |end: &End| match end {
            End::Here(at) => at.distance(ends[0]) <= EPS,
            _ => end.spot().is_some_and(|p| p.distance(ends[0]) <= EPS),
        };
        if there(from) && there(to) && way.iter().all(|t| t.at.distance(ends[0]) <= EPS) {
            return Ok(Way::here(self.ground(ends[0])?));
        }
        let mut path = self.lay(out, way, into);
        let on = |end: &End, p: DVec2| end.spot().is_some_and(|q| q.distance(p) <= EPS);
        if on(to, ends[1]) {
            path.pop();
        }
        if on(from, ends[0]) && !path.is_empty() {
            path.remove(0);
        } else if let (End::Beside { .. }, Some(first)) = (from, path.first_mut()) {
            first.1 = Ribbon::Native;
        }
        let route = Route::Walk {
            from: from.clone(),
            to: to.clone(),
        };
        let leg = traffic::Leg::walk(&mut *self, route, Between::Solved(path))?;
        let turns = way.iter().map(|t| (t.at, t.open));
        Way::new(leg, turns, past, |road, out| {
            self.spot(kind, road, out, zones).map(|s| s.1)
        })
    }

    /// A way found, between what leads to it from either end.
    pub(in crate::regions::physical::forecast) fn lay(
        &self,
        start: &[crate::RoutePoint<'static>],
        way: &[Turn],
        end: &[crate::RoutePoint<'static>],
    ) -> Vec<(crate::RoutePoint<'static>, Ribbon)> {
        let mut path: Vec<_> = start.iter().map(|&p| (p, Ribbon::Graded)).collect();
        path.extend(self.ribbons(way));
        path.extend(end.iter().rev().map(|&p| (p, Ribbon::Graded)));
        path.dedup_by(|b, a| b.0.at.distance(a.0.at) <= EPS);
        path
    }
}
