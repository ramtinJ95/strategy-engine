//! Where somebody has to stand to reach what they strike, on the land as it
//! is, and where nobody should stand while a part comes down.
use super::{super::super::ground::CELL, Map};
use crate::{
    Site,
    geometry::{Bulk, Upright},
    harm::Target,
    kit::villagers::Kind,
    motion::End,
    spatial::Rect,
    traffic::{
        Denied, Leg, Traffic,
        strike::{Hit, Order, Wait},
        walk::{Claims, Outcome, PAST, Phase, Place, STATION, Way, Ways},
    },
};
use glam::{DVec2, DVec3, Vec3Swizzles};
use std::{num::NonZeroU32, sync::Arc};

/// How far off a plot a part of it may come down on somebody: what lies
/// there too high to walk over, and half a body.
const FALLS: f64 = 0.4 + crate::routes::PATH_RADIUS + 0.05;
const NOTHING: &str = "There is nothing of it to hit";
/// How far short of their reach somebody stops: the way there ends on a
/// place a little off the one that was looked for.
const SHORT: f64 = 0.1;
/// How many places are tried for a way there, and how far apart they are. One
/// may be shut in.
const TRIES: usize = 4;
const APART: f64 = 2.;
/// How near the middle of somebody who is struck another can stand and still
/// have a way there, on the grid it is looked for on.
const BESIDE: f64 = PAST + CELL * 0.5;
/// How far to either side of whoever stands the places are taken first, and
/// how far apart along a part: so as many as can be fit round it, on the grid
/// that people stand on.
const CORNER: f64 = 1.5;
const FILE: f64 = 2.5;
/// How far behind the place in reach somebody waits who has to, and how near
/// to it they are close enough.
const BEHIND: f64 = 4.;
const CLOSE: f64 = 8.;

#[derive(Default)]
struct Tried {
    places: Vec<DVec2>,
    taken: bool,
    held: Vec<DVec2>,
    open: bool,
    asks: Option<DVec2>,
    first: bool,
    refined: bool,
}

impl Tried {
    /// Only after the usual places found no open way: narrow standing space
    /// can lie between samples. Try the intervening half-steps once, with
    /// the same clearance and route checks and the same number of attempts.
    fn refine(&mut self) -> bool {
        if self.refined || self.open {
            return false;
        }
        self.refined = true;
        self.places.clear();
        true
    }
}

enum Within {
    Reach {
        bulk: Bulk,
        reach: f64,
        from: DVec2,
        off: Option<Rect>,
        idle: Vec<DVec2>,
    },
    Off(Rect),
}

struct ScopedWays<'m, 'a> {
    map: &'m mut Map<'a>,
    within: Option<Within>,
    tried: Option<&'m mut Tried>,
}

impl Ways for ScopedWays<'_, '_> {
    fn way(&mut self, kind: Kind, from: &End, to: &End, others: &Claims) -> Result<Way, String> {
        let way = self.map.way(kind, from, to, others)?;
        if let Some(tried) = &mut self.tried {
            tried.open |= others.spots.is_empty();
        }
        Ok(way)
    }

    fn still(&mut self, kind: Kind, ends: [&End; 2], old: &Way, part: (f64, f64)) -> bool {
        self.map.still(kind, ends, old, part)
    }

    fn again(&mut self, kind: Kind, ends: [&End; 2], old: &Way) -> Option<Way> {
        self.map.again(kind, ends, old)
    }

    fn anew(&mut self) {
        self.map.anew();
    }

    fn stop(&mut self, kind: Kind, place: &Place, others: &Claims) -> Result<End, String> {
        if let (Some(within), Place::Ground(at)) = (self.within.take(), place) {
            return self
                .map
                .within(kind, *at, &within, others, self.tried.as_deref_mut());
        }
        self.map.stop(kind, place, others)
    }

    fn holds(&mut self, kind: Kind, road: DVec2, side: DVec2) -> bool {
        self.map.holds(kind, road, side)
    }

    fn ground(&mut self, at: DVec2) -> Result<DVec3, String> {
        self.map.ground(at)
    }

    fn stands(&mut self, kind: Kind, at: DVec2) -> bool {
        self.map.stands(kind, at)
    }

    fn leaves(&mut self, kind: Kind, at: DVec2) -> bool {
        self.map.leaves(kind, at)
    }

    fn within_walls(&mut self, kind: Kind, at: DVec2) -> bool {
        self.map.within_walls(kind, at)
    }

    fn off(&mut self, kind: Kind, at: DVec2, to: Option<&End>, others: &Claims) -> Option<End> {
        self.map.off(kind, at, to, others)
    }

    fn crew(&mut self, kind: Kind, leg: &Arc<Leg>) -> Option<Way> {
        self.map.crew(kind, leg)
    }

    fn roadside(&mut self, road: DVec3, side: DVec2) -> Option<DVec3> {
        self.map.roadside(road, side)
    }
}

impl Map<'_> {
    /// A site or a prop as it is now.
    fn target(&mut self, id: &str) -> Result<Site, String> {
        self.find(id)?.ok_or_else(|| format!("there is no {id}"))
    }

    fn find(&mut self, id: &str) -> Result<Option<Site>, String> {
        if crate::dressing::is_prop(id) {
            self.prop(id)
        } else {
            self.site(id)
        }
    }

    /// How much harm a part takes when whole. None if it does not stand.
    #[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
    pub(super) fn takes(&mut self, id: &str, part: &str) -> Result<Option<NonZeroU32>, String> {
        let Some(site) = self.find(id)? else {
            return Ok(None);
        };
        // Only what its kit names can ever have stood.
        if !site.parts().iter().any(|(_, name, _)| *name == part) {
            return Err(format!("{id} has no part {part}"));
        }
        Ok(site.takes(part))
    }

    /// Each part of a site that stands, with what it rests on and how much
    /// harm it takes when whole. None of a site that is gone.
    #[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
    pub(super) fn parts_of(&mut self, id: &str) -> Result<Vec<Upright>, String> {
        Ok(self.find(id)?.map_or_else(Vec::new, |site| site.standing()))
    }

    /// Order somebody to strike a target, or to stop.
    pub(super) fn strike(
        &mut self,
        t: &mut Traffic,
        seat: usize,
        target: Option<Target>,
    ) -> Result<Order, Denied> {
        let Some(target) = target else {
            if !t.hold(seat) {
                return Err("They strike nothing".into());
            }
            return Ok(Order {
                tick: t.tick,
                target: None,
                sets_out: None,
                waits: None,
            });
        };
        t.may_strike(seat, &target)?;
        let hit = match &target {
            Target::Person(_) | Target::Kinds(_) => None,
            Target::Part { site, part } => {
                let plan = self.target(site)?;
                let takes = (plan.takes(part))
                    .ok_or_else(|| format!("{site} has no standing part {part}"))?;
                let at = t.agents[seat].at().ok_or("They are indoors")?;
                let bulk = self.bulk(&plan, part)?;
                let at = bulk.nearest(at).ok_or(NOTHING)?;
                Some(Hit { at, takes })
            }
        };
        let old = t.agents[seat].strike.clone();
        // Told the same again they keep whom they see. And whoever strikes at
        // sight goes on as they were until they see one.
        if let Target::Kinds(kinds) = &target {
            if t.agents[seat].seeks() != kinds {
                t.strike(seat, target.clone(), hit);
            }
            return Ok(Order {
                tick: t.tick,
                target: Some(target),
                sets_out: None,
                waits: None,
            });
        }
        t.strike(seat, target.clone(), hit);
        match self.reach_for(t, seat, true) {
            Ok((sets_out, waits)) => {
                t.sought(seat, sets_out.is_some(), waits);
                Ok(Order {
                    tick: t.tick,
                    target: Some(target),
                    sets_out,
                    waits,
                })
            }
            Err(why) => {
                t.agents[seat].strike = old;
                Err(why)
            }
        }
    }

    fn bulk(&mut self, plan: &Site, part: &str) -> Result<Bulk, String> {
        let ground = self.height(plan.center)?;
        Ok(plan.bulk(part, ground as f32))
    }

    pub(super) fn reach_for(
        &mut self,
        t: &mut Traffic,
        seat: usize,
        first: bool,
    ) -> Result<(Option<Outcome>, Option<Wait>), Denied> {
        let a = &t.agents[seat];
        let kind = a.kind;
        let strike = a.strike.as_deref().ok_or("They strike nothing")?;
        let from = a.at().ok_or("They are indoors")?;
        let last = strike.prey.last;
        // Who is not seen any more was last seen there.
        let target = (strike.now().or(last.map(|_| &strike.target)))
            .ok_or("They see nobody to strike")?
            .clone();
        let reach = kind.strike().expect("whoever can").reach;
        // What they walk to, and whether it is not there for long.
        let (to, passes);
        let (bulk, off) = match &target {
            Target::Kinds(_) => {
                to = last.expect("a place").into();
                let at = self.ground(to)?;
                if t.in_reach(seat, at) {
                    return Ok((None, None));
                }
                passes = true;
                (Bulk::points(vec![at]), None)
            }
            Target::Person(who) => {
                let at = (t.seat(who)).and_then(|id| t.agents[id].at());
                let at = at.ok_or("They are indoors")?;
                let line = t.meet(seat, who).ok_or("They are indoors")?;
                passes = line[..] != [at.xz()];
                if t.in_reach(seat, at) && !passes {
                    return Ok((None, None));
                }
                to = line[0];
                let line = line.into_iter().map(|p| self.ground(p));
                (Bulk::points(line.collect::<Result<Vec<_>, _>>()?), None)
            }
            Target::Part { site, part } => {
                let plan = self.target(site)?;
                let off = plan.parcel(0.);
                let bulk = self.bulk(&plan, part)?;
                let near = bulk.nearest(from).ok_or(NOTHING)?;
                if t.in_reach(seat, near) && !off.contains(from.xz()) {
                    t.hit(seat, near);
                    return Ok((None, None));
                }
                (to, passes) = (near.xz(), false);
                (bulk, Some(off))
            }
        };
        // Whoever only stands close by a target that stays makes room, and
        // those who wait do so where they take up no place in reach.
        let zone = Rect::from(bulk.over().ok_or(NOTHING)?).expanded(reach + super::ways::APART);
        let idle = if passes {
            Vec::new()
        } else {
            t.idle_in(zone, seat, &target)
        };
        let mut tried = Tried {
            first,
            ..Tried::default()
        };
        let mut lost = None;
        let sent = loop {
            let before = tried.places.len();
            let mut scoped = ScopedWays {
                map: &mut *self,
                within: Some(Within::Reach {
                    bulk: bulk.clone(),
                    reach: reach - SHORT,
                    from: from.xz(),
                    off,
                    idle: idle.iter().map(|i| i.1).collect(),
                }),
                tried: Some(&mut tried),
            };
            let sent = t.send(seat, Place::Ground(to.into()), &mut scoped);
            self.cost.visits = 0;
            match sent {
                Ok(sent) => break sent,
                Err(why) if tried.places.len() > before => lost = Some(why),
                Err(_) => {
                    let Some(place) = tried.asks.take() else {
                        if (lost.is_some() || !tried.taken) && tried.refine() {
                            continue;
                        }
                        return self.wait_for(
                            t,
                            seat,
                            to,
                            (!passes).then_some(zone),
                            lost,
                            &mut tried,
                        );
                    };
                    let near = |at: DVec2| (at - place).abs().max_element() < super::ways::APART;
                    let mut gone = true;
                    for &(who, at) in idle.iter().filter(|i| near(i.1)) {
                        gone &= self.sends_off(t, who, at, zone);
                    }
                    if gone {
                        tried.taken = true;
                        return self.wait_for(t, seat, to, Some(zone), lost, &mut tried);
                    }
                    tried.places.push(place);
                }
            }
            if tried.places.len() == TRIES {
                if (lost.is_some() || !tried.taken) && tried.refine() {
                    continue;
                }
                return self.wait_for(t, seat, to, (!passes).then_some(zone), lost, &mut tried);
            }
        };
        // Blows land on what is nearest to where they will stand.
        if let (Some(stop), Some(_)) = (t.stops_at(seat), off) {
            let stop = self.ground(stop)?;
            t.hit(seat, bulk.nearest(stop).expect("some of it"));
        }
        Ok((Some(sent.outcome), None))
    }

    pub(super) fn sends_off(&mut self, t: &mut Traffic, who: usize, at: DVec2, area: Rect) -> bool {
        self.cost.visits = 0;
        let free = t.agents[who].free;
        let mut scoped = ScopedWays {
            map: &mut *self,
            within: Some(Within::Off(area)),
            tried: None,
        };
        let sent = t.send(who, Place::Ground(at.into()), &mut scoped);
        t.agents[who].free = free;
        self.cost.visits = 0;
        sent.is_ok()
    }

    fn wait_for(
        &mut self,
        t: &mut Traffic,
        seat: usize,
        to: DVec2,
        zone: Option<Rect>,
        lost: Option<Denied>,
        tried: &mut Tried,
    ) -> Result<(Option<Outcome>, Option<Wait>), Denied> {
        if lost.is_some()
            && zone.is_some()
            && let Some(from) = t.sets_out_from(seat)
        {
            let kind = t.agents[seat].kind;
            for at in std::mem::take(&mut tried.held) {
                if tried.open {
                    break;
                }
                self.cost.visits = 0;
                tried.open = (self.way(kind, &from, &End::At(at), &Claims::default())).is_ok();
            }
            self.cost.visits = 0;
        }
        let waits = match lost {
            Some(why) if !tried.open => {
                if zone.is_some() {
                    return Err(why);
                }
                Wait::Way
            }
            None if !tried.taken && zone.is_some() => {
                return Err("There is no place to reach it from".into());
            }
            _ => Wait::Room,
        };
        let a = &t.agents[seat];
        let from = a.at().ok_or("They are indoors")?.xz();
        let stop = t.stops_at(seat).unwrap_or(from);
        let clear = zone.is_none_or(|zone| !zone.contains(stop));
        if clear && stop.distance(to) <= CLOSE && a.walk.as_ref().is_some_and(|w| !w.barred) {
            return Ok((None, Some(waits)));
        }
        // Those who have one set out before those who wait.
        if tried.first {
            return Ok((None, Some(waits)));
        }
        let near = to + (from - to).clamp_length_max(BEHIND);
        let mut scoped = ScopedWays {
            map: &mut *self,
            within: zone.map(Within::Off),
            tried: None,
        };
        let sent = t.send(seat, Place::Ground(near.into()), &mut scoped);
        self.cost.visits = 0;
        Ok((sent.ok().map(|sent| sent.outcome), Some(waits)))
    }

    fn within(
        &mut self,
        kind: Kind,
        at: [f64; 2],
        within: &Within,
        others: &Claims,
        tried: Option<&mut Tried>,
    ) -> Result<End, String> {
        let at = DVec2::from(at);
        let (bulk, reach, from, off, idle) = match within {
            Within::Off(area) => {
                let clear = |p: &DVec2| !area.contains(*p) && others.leave(*p, super::ways::APART);
                let place = (super::ways::around(at, super::ways::AROUND).filter(clear))
                    .find(|&p| self.stands(kind, p));
                return (place.map(End::At)).ok_or_else(|| "There is no room to go clear".into());
            }
            Within::Reach {
                bulk,
                reach,
                from,
                off,
                idle,
            } => (bulk, *reach, *from, off, idle),
        };
        let tried = tried.expect("tried state for Within::Reach");
        let step = if tried.refined {
            STATION * 0.5
        } else {
            STATION
        };
        let over = bulk.over().ok_or(NOTHING)?;
        let [lo, hi] = [(over.min - reach) / step, (over.max + reach) / step];
        let [lo, hi] = [lo.ceil().as_ivec2(), hi.floor().as_ivec2()];
        // The least way there, but as near as can be to who comes by: they
        // are in reach the longest then.
        let far = |p: DVec2| match off {
            Some(_) => p.distance(from),
            None => p.distance(at) + p.distance(from) * 1e-3,
        };
        let falls = off.map(|plot| plot.expanded(FALLS));
        // Places that leave the most room for others.
        let middle = ((over.min + over.max) * 0.5 / STATION).round() * STATION;
        let stands = over.max.distance(over.min) < STATION;
        let along = usize::from(over.max.y - over.min.y > over.max.x - over.min.x);
        let files = |p: DVec2| {
            let d = (p - middle).abs();
            match off {
                Some(_) => d[along] % FILE == 0.,
                None => stands && d == DVec2::splat(CORNER),
            }
        };
        // Whoever is struck does not hold the ground round them.
        let struck = |p: DVec2| off.is_none() && p.distance(at) < PAST;
        let goes = |q: DVec2| idle.iter().any(|p| p.distance(q) < STATION);
        let holds = |p: DVec2, goes_first: bool| {
            (others.spots.iter())
                .filter(|q| !struck(**q) && goes(**q) == goes_first)
                .any(|q| (p - *q).abs().max_element() < super::ways::APART)
        };
        // No way round to the other side while there is room on this one.
        let side = |p: DVec2| (p - middle)[1 - along].is_sign_positive();
        let mut places: Vec<_> = (lo.y..=hi.y)
            .flat_map(|z| (lo.x..=hi.x).map(move |x| (x, z)))
            .filter(|&(x, z)| !tried.refined || x % 2 != 0 || z % 2 != 0)
            .map(|(x, z)| DVec2::new(x.into(), z.into()) * step)
            .map(|p| {
                let under = falls.is_some_and(|area| area.contains(p));
                let round = off.is_some() && side(p) != side(from);
                let asks = holds(p, true);
                ([under, round, asks, !files(p)], far(p), p)
            })
            .collect();
        places.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        for ([_, _, asks, _], _, p) in places {
            let near = (p - at).abs().max_element() < BESIDE;
            if off.is_some_and(|o| o.contains(p)) || off.is_none() && near {
                continue;
            }
            if tried.places.iter().any(|q| q.distance(p) < APART) {
                continue;
            }
            let free = !holds(p, false) && others.leave(p, 0.);
            let near = |q: &DVec2| q.distance(p) < APART;
            if !free && tried.held.iter().any(near) || !self.stands(kind, p) {
                continue;
            }
            let body = self.ground(p)?;
            let reaches = (bulk.nearest(body)).is_some_and(|q| q.distance(body) <= reach);
            if !reaches {
                continue;
            }
            if free && asks {
                tried.asks = Some(p);
                break;
            }
            if free {
                tried.places.push(p);
                return Ok(End::At(p));
            }
            tried.taken = true;
            tried.held.push(p);
        }
        Err("There is no free place to reach it from".into())
    }

    /// Everybody who only stands where a part of this comes down goes clear.
    pub(super) fn stand_clear(&mut self, t: &mut Traffic, id: &str) -> Result<(), String> {
        let area = self.target(id)?.parcel(0.).expanded(FALLS);
        for (seat, at) in t.stand_under(area) {
            debug_assert!(matches!(
                t.agents[seat].walk.as_ref().map(|w| w.phase),
                Some(Phase::Stands)
            ));
            // Whoever has no way off is asked again with the next try.
            self.sends_off(t, seat, at, area);
        }
        Ok(())
    }
}
