//! Where somebody has to stand to reach what they strike, on the land as it
//! is, and where nobody should stand while a part comes down.
use super::{super::super::ground::CELL, Map};
use crate::{
    Site,
    geometry::Bulk,
    harm::Target,
    kit::villagers::Kind,
    motion::End,
    spatial::Rect,
    traffic::{
        Denied, Traffic,
        strike::{Hit, Order, Wait},
        walk::{Claims, Outcome, PAST, Phase, Place, STATION, Ways},
    },
};
use glam::{DVec2, Vec3Swizzles};
use std::num::NonZeroU32;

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

/// What the last places looked at for one order came to.
#[derive(Default)]
pub(in crate::regions::physical::forecast) struct Tried {
    places: Vec<DVec2>,
    /// There are more, but others stand or walk there.
    pub(super) taken: bool,
    /// Those that were looked at, as far apart as the ones that are tried.
    held: Vec<DVec2>,
    /// A way led to one, were it not for others.
    pub(super) open: bool,
    /// The best one left, if whoever only stands there goes.
    asks: Option<DVec2>,
    /// The order was only just given.
    first: bool,
}

/// What the next place to stand has to do besides being free.
pub(in crate::regions::physical::forecast) enum Within {
    /// Be as near as this to any of it, off the plot it stands on and, if
    /// that can be, off the ground it comes down on.
    Reach {
        bulk: Bulk,
        reach: f64,
        from: DVec2,
        off: Option<Rect>,
        /// Where those stand who can be asked to go.
        idle: Vec<DVec2>,
    },
    Off(Rect),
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
        self.tried.first = true;
        match self.reach_for(t, seat) {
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

    /// Send somebody to where they reach what they strike. How they set out,
    /// unless they stay where they stand, and what they wait for if there is
    /// no place for them yet. Then they do that close by.
    pub(super) fn reach_for(
        &mut self,
        t: &mut Traffic,
        seat: usize,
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
        self.tried = Tried {
            first: std::mem::take(&mut self.tried.first),
            ..Tried::default()
        };
        let mut lost = None;
        let sent = loop {
            self.within = Some(Within::Reach {
                bulk: bulk.clone(),
                reach: reach - SHORT,
                from: from.xz(),
                off,
                idle: idle.iter().map(|i| i.1).collect(),
            });
            let before = self.tried.places.len();
            let sent = t.send(seat, Place::Ground(to.into()), &mut *self);
            self.within = None;
            self.cost.visits = 0;
            match sent {
                Ok(sent) => break sent,
                Err(why) if self.tried.places.len() > before => lost = Some(why),
                Err(_) => {
                    let Some(place) = self.tried.asks.take() else {
                        return self.wait_for(t, seat, to, (!passes).then_some(zone), lost);
                    };
                    let near = |at: DVec2| (at - place).abs().max_element() < super::ways::APART;
                    let mut gone = true;
                    for &(who, at) in idle.iter().filter(|i| near(i.1)) {
                        gone &= self.sends_off(t, who, at, zone);
                    }
                    if gone {
                        self.tried.taken = true;
                        return self.wait_for(t, seat, to, Some(zone), lost);
                    }
                    // Somebody there cannot go.
                    self.tried.places.push(place);
                }
            }
            if self.tried.places.len() == TRIES {
                return self.wait_for(t, seat, to, (!passes).then_some(zone), lost);
            }
        };
        // Blows land on what is nearest to where they will stand.
        if let (Some(stop), Some(_)) = (t.stops_at(seat), off) {
            let stop = self.ground(stop)?;
            t.hit(seat, bulk.nearest(stop).expect("some of it"));
        }
        Ok((Some(sent.outcome), None))
    }

    /// Somebody who only stands there goes off this area. Whether they can.
    pub(super) fn sends_off(&mut self, t: &mut Traffic, who: usize, at: DVec2, area: Rect) -> bool {
        self.cost.visits = 0;
        self.within = Some(Within::Off(area));
        let free = t.agents[who].free;
        let sent = t.send(who, Place::Ground(at.into()), &mut *self);
        t.agents[who].free = free;
        self.within = None;
        self.cost.visits = 0;
        sent.is_ok()
    }

    /// Somebody finds no place in reach. If one can come free they go near it
    /// and wait, off the area round a target that stays; `lost` is why no way
    /// led to one.
    fn wait_for(
        &mut self,
        t: &mut Traffic,
        seat: usize,
        to: DVec2,
        zone: Option<Rect>,
        lost: Option<Denied>,
    ) -> Result<(Option<Outcome>, Option<Wait>), Denied> {
        // A way may lead only to where others are: alone, one of those would
        // have been the place. Nobody is refused for a target on the move, and
        // they look again soon.
        if lost.is_some()
            && zone.is_some()
            && let Some(from) = t.sets_out_from(seat)
        {
            let kind = t.agents[seat].kind;
            for at in std::mem::take(&mut self.tried.held) {
                if self.tried.open {
                    break;
                }
                self.cost.visits = 0;
                self.tried.open = (self.way(kind, &from, &End::At(at), &Claims::default())).is_ok();
            }
            self.cost.visits = 0;
        }
        let waits = match lost {
            // The land keeps them from it, as long as it is there.
            Some(why) if !self.tried.open => {
                if zone.is_some() {
                    return Err(why);
                }
                Wait::Way
            }
            None if !self.tried.taken && zone.is_some() => {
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
        // Whoever cannot even go there waits where they are.
        // Those who have one set out before those who wait.
        if self.tried.first {
            return Ok((None, Some(waits)));
        }
        let near = to + (from - to).clamp_length_max(BEHIND);
        self.within = zone.map(Within::Off);
        let sent = t.send(seat, Place::Ground(near.into()), &mut *self);
        self.within = None;
        self.cost.visits = 0;
        Ok((sent.ok().map(|sent| sent.outcome), Some(waits)))
    }

    /// A place to stand by what `within` says.
    pub(super) fn within(
        &mut self,
        kind: Kind,
        at: [f64; 2],
        within: &Within,
        others: &Claims,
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
        let over = bulk.over().ok_or(NOTHING)?;
        let [lo, hi] = [(over.min - reach) / STATION, (over.max + reach) / STATION];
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
            .flat_map(|z| (lo.x..=hi.x).map(move |x| DVec2::new(x.into(), z.into()) * STATION))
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
            if self.tried.places.iter().any(|q| q.distance(p) < APART) {
                continue;
            }
            let free = !holds(p, false) && others.leave(p, 0.);
            let near = |q: &DVec2| q.distance(p) < APART;
            if !free && self.tried.held.iter().any(near) || !self.stands(kind, p) {
                continue;
            }
            let body = self.ground(p)?;
            let reaches = (bulk.nearest(body)).is_some_and(|q| q.distance(body) <= reach);
            if !reaches {
                continue;
            }
            if free && asks {
                self.tried.asks = Some(p);
                break;
            }
            if free {
                self.tried.places.push(p);
                return Ok(End::At(p));
            }
            self.tried.taken = true;
            self.tried.held.push(p);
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
