//! The ways of crews after an edit: from door to door for the next trip, and
//! round what now cuts the way of those who are out.
use super::{Map, Profiles, SupplyMap};
use crate::{
    Motion, MotionStatus, Route,
    geometry::Cast,
    motion::{Between, End, Reads},
    regions::physical::forecast::open::Spot,
    traffic::{HEIGHT, Leg, SPEED, round::Relay},
};
use glam::{DVec2, Vec3Swizzles};
use std::sync::Arc;

/// How far behind somebody who turns off the next of the file may be: so
/// much of it is theirs to turn in.
const TURNS: f64 = 1.5;
/// A little past a place, so that it is behind them.
const PAST: f64 = 1e-3;

impl Relay for Profiles<'_, Map<'_>> {
    fn leg(&mut self, leg: &Leg, avoid: Option<&str>) -> Result<Arc<Leg>, String> {
        self.map.shut = false;
        if avoid.is_some() {
            return Err("per-crew road avoidance is unavailable".into());
        }
        let (from, to, width) = leg.endpoints();
        if from == to {
            return self.doorstep(from);
        }
        let next = SupplyMap::leg(self, from, to, width)?;
        // Something lies in a doorway, which nobody goes round.
        self.map.shut = matches!(next.trip().status, MotionStatus::Blocked { .. });
        let cause = next.cause_after(leg, &self.map.edit);
        let next = next.caused(cause);
        let key = (from.to_owned(), to.to_owned(), width.to_bits());
        self.legs.insert(key, next.clone());
        Ok(next)
    }

    fn shut(&self) -> bool {
        self.map.shut
    }

    fn gate(&mut self, leg: &Leg) -> Option<String> {
        let map = &mut *self.map;
        map.cost.visits = 0;
        let (from, to, width) = leg.endpoints();
        let [start, goal] = [map.lead(from).ok()?.1, map.lead(to).ok()?.1];
        // Something in a doorway is no gate.
        let none = map.crew_way(start, goal, width).ok()?.is_none();
        none.then(|| map.shuts_off(goal).ok()?).flatten()
    }

    fn past(&mut self, stand: Vec<DVec2>) {
        self.map.stand = stand;
    }

    fn cut(&mut self, leg: &Leg, from: f64) -> Result<Option<f64>, String> {
        let mut map = &mut *self.map;
        map.cost.visits = 0;
        let size = leg.trip().size;
        let line = leg.between_places(from, leg.length());
        let mut far = from;
        for p in line.windows(2) {
            let length = p[0].distance(p[1]);
            if length > 0. {
                if let Some((time, _)) = map.sweep(Cast::segment(p[0], p[1], size))? {
                    return Ok(Some(far + time * length));
                }
                if map.wet(p[0].xz(), p[1].xz(), size.xz())? {
                    return Ok(Some(far));
                }
            }
            far += length;
        }
        Ok(None)
    }

    fn round(&mut self, leg: &Leg, at: f64, rear: f64) -> Result<Option<Arc<Leg>>, String> {
        let map = &mut *self.map;
        (map.shut, map.cost.visits) = (false, 0);
        let (from, to, width) = leg.endpoints();
        let [(out, _), (into, goal)] = [map.lead(from)?, map.lead(to)?];
        let along = |path: &[crate::RoutePoint]| leg.passes(path.last()?.at);
        // On the way from a door there is no turning yet, and none any more
        // on the way to one.
        let mut at = at;
        if !out.is_empty() {
            at = at.max(along(&out).ok_or("the way misses its road")? + PAST);
        }
        let no_way = || format!("no open way from {from} to {to}");
        if along(&into).is_some_and(|last| at >= last) {
            map.shut = true;
            return Err(no_way());
        }
        let here = leg.point(at).0.xz();
        let start = Spot {
            road: map.nav.road_under(here).map(|_| here),
            open: Some(here),
        };
        map.file = leg.file(rear.max(0.), at - TURNS);
        let way = map.crew_way(start, goal, width);
        let file = std::mem::take(&mut map.file);
        let Some(way) = way? else {
            // Only their own people may be in the way.
            if !file.is_empty() && map.crew_way(start, goal, width)?.is_some() {
                return Ok(None);
            }
            map.shut = true;
            return Err(no_way());
        };
        let path = map.lay(&[], &way, &into);
        let walk = Route::Walk {
            from: End::Here(here),
            to: End::Door(to.into()),
        };
        let next = Between::Solved(path);
        let next = Motion::forecast_on(&mut *map, walk, SPEED, width, HEIGHT, next)
            .map_err(|e| map.cost.too_long(e))?;
        if let MotionStatus::Blocked { hit } = &next.status {
            map.shut = true;
            return Err(format!("the way round is blocked by {}", hit.site));
        }
        Ok(Some(
            leg.turned_off(at, &next).caused(Some(map.edit.clone())),
        ))
    }
}
