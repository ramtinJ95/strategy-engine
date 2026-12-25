//! The ways of crews after an edit: from door to door for the next trip, and
//! round what now cuts the way of those who are out.
use super::{super::SearchMap, Profiles, SupplyMap};
use crate::{
    Motion, MotionStatus, Route,
    geometry::Cast,
    motion::{Between, End, Reads},
    regions::physical::forecast::open::Spot,
    traffic::{HEIGHT, Leg, SPEED, round::Relay},
};
use glam::{DVec2, Vec3Swizzles};
use std::sync::Arc;

const TURNS: f64 = 1.5;
const PAST: f64 = 1e-3;

pub(super) struct Relayer<'p, 'm, 'a> {
    profiles: Profiles<'p, SearchMap<'m, 'a>>,
    edit: String,
}

impl<'p, 'm, 'a> Relayer<'p, 'm, 'a> {
    pub(super) fn new(search: &'p mut SearchMap<'m, 'a>, edit: &str) -> Self {
        Self {
            profiles: Profiles::new(search),
            edit: edit.to_owned(),
        }
    }
}

impl SupplyMap for Relayer<'_, '_, '_> {
    fn leg(&mut self, from: &str, to: &str, width: f64) -> Result<Arc<Leg>, String> {
        self.profiles.leg(from, to, width)
    }

    fn doorstep(&mut self, id: &str) -> Result<Arc<Leg>, String> {
        self.profiles.doorstep(id)
    }

    fn building(&mut self, id: &str) -> Result<bool, String> {
        self.profiles.building(id)
    }
}

impl Relay for Relayer<'_, '_, '_> {
    fn leg(&mut self, leg: &Leg, avoid: Option<&str>) -> Result<Arc<Leg>, String> {
        self.profiles.map.shut = false;
        if avoid.is_some() {
            return Err("per-crew road avoidance is unavailable".into());
        }
        let (from, to, width) = leg.endpoints();
        if from == to {
            return self.doorstep(from);
        }
        let next = self.profiles.leg(from, to, width)?;
        // Something lies in a doorway, which nobody goes round.
        self.profiles.map.shut = matches!(next.trip().status, MotionStatus::Blocked { .. });
        let cause = next.cause_after(leg, &self.edit);
        let next = next.caused(cause);
        let key = (from.to_owned(), to.to_owned(), width.to_bits());
        self.profiles.legs.insert(key, next.clone());
        Ok(next)
    }

    fn shut(&self) -> bool {
        self.profiles.map.shut
    }

    fn gate(&mut self, leg: &Leg) -> Option<String> {
        let search = &mut *self.profiles.map;
        search.map.cost.visits = 0;
        let (from, to, width) = leg.endpoints();
        let drops = Some(&search.ctx.drops);
        let [start, goal] = [
            search.map.lead_with(from, drops).ok()?.1,
            search.map.lead_with(to, drops).ok()?.1,
        ];
        // Something in a doorway is no gate.
        let none = search
            .map
            .crew_way_with(
                start,
                goal,
                width,
                &search.ctx.stand,
                &[],
                &search.ctx.works,
            )
            .ok()?
            .is_none();
        none.then(|| search.map.shuts_off(goal, &search.ctx.works).ok()?)
            .flatten()
    }

    fn past(&mut self, stand: Vec<DVec2>) {
        self.profiles.map.ctx.stand = stand;
    }

    fn cut(&mut self, leg: &Leg, from: f64) -> Result<Option<f64>, String> {
        let mut map = &mut *self.profiles.map.map;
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
        let search = &mut *self.profiles.map;
        (search.shut, search.map.cost.visits) = (false, 0);
        let (from, to, width) = leg.endpoints();
        let drops = Some(&search.ctx.drops);
        let [(out, _), (into, goal)] = [
            search.map.lead_with(from, drops)?,
            search.map.lead_with(to, drops)?,
        ];
        let along = |path: &[crate::RoutePoint]| leg.passes(path.last()?.at);
        // On the way from a door there is no turning yet, and none any more
        // on the way to one.
        let mut at = at;
        if !out.is_empty() {
            at = at.max(along(&out).ok_or("the way misses its road")? + PAST);
        }
        let no_way = || format!("no open way from {from} to {to}");
        if along(&into).is_some_and(|last| at >= last) {
            search.shut = true;
            return Err(no_way());
        }
        let here = leg.point(at).0.xz();
        let start = Spot {
            road: search.map.nav.road_under(here).map(|_| here),
            open: Some(here),
        };
        let file = leg.file(rear.max(0.), at - TURNS);
        let way = search.map.crew_way_with(
            start,
            goal,
            width,
            &search.ctx.stand,
            &file,
            &search.ctx.works,
        )?;
        let Some(way) = way else {
            // Only their own people may be in the way.
            if !file.is_empty()
                && search
                    .map
                    .crew_way_with(
                        start,
                        goal,
                        width,
                        &search.ctx.stand,
                        &[],
                        &search.ctx.works,
                    )?
                    .is_some()
            {
                return Ok(None);
            }
            search.shut = true;
            return Err(no_way());
        };
        let path = search.map.lay(&[], &way, &into);
        let walk = Route::Walk {
            from: End::Here(here),
            to: End::Door(to.into()),
        };
        let next = Between::Solved(path);
        let next = Motion::forecast_on(&mut *search, walk, SPEED, width, HEIGHT, next)
            .map_err(|e| search.map.cost.too_long(e))?;
        if let MotionStatus::Blocked { hit } = &next.status {
            search.shut = true;
            return Err(format!("the way round is blocked by {}", hit.site));
        }
        Ok(Some(
            leg.turned_off(at, &next).caused(Some(self.edit.clone())),
        ))
    }
}
