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
        Traffic,
        strike::{Hit, Order, Wait},
        walk::{Claims, Outcome, PAST, Phase, Place, STATION, Ways},
    },
};
use glam::{DVec2, Vec3Swizzles};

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
    /// A way led to one, were it not for others.
    pub(super) open: bool,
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
    },
    Off(Rect),
}

impl Map<'_> {
    /// A site or a prop as it is now.
    fn target(&mut self, id: &str) -> Result<Site, String> {
        let found = if crate::dressing::is_prop(id) {
            self.prop(id)?
        } else {
            self.site(id)?
        };
        found.ok_or_else(|| format!("there is no {id}"))
    }

    /// Order somebody to strike a target, or to stop.
    pub(super) fn strike(
        &mut self,
        t: &mut Traffic,
        seat: usize,
        target: Option<Target>,
    ) -> Result<Order, String> {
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
            Target::Person(_) => None,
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
        t.strike(seat, target.clone(), hit);
        match self.reach_for(t, seat) {
            Ok((sets_out, waits)) => {
                t.sought(seat, waits);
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
    ) -> Result<(Option<Outcome>, Option<Wait>), String> {
        let a = &t.agents[seat];
        let kind = a.kind;
        let strike = a.strike.as_deref().expect("whoever strikes");
        let from = a.at().ok_or("They are indoors")?;
        let target = strike.target.clone();
        let reach = kind.strike().expect("whoever can").reach;
        // What they walk to, and whether it is not there for long.
        let (to, passes);
        let (bulk, off) = match &target {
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
        self.tried = Tried::default();
        let mut lost = None;
        let sent = loop {
            self.within = Some(Within::Reach {
                bulk: bulk.clone(),
                reach: reach - SHORT,
                from: from.xz(),
                off,
            });
            let before = self.tried.places.len();
            let sent = t.send(seat, Place::Ground(to.into()), &mut *self);
            self.within = None;
            self.cost.visits = 0;
            match sent {
                Ok(sent) => break sent,
                Err(why) if self.tried.places.len() > before => lost = Some(why),
                Err(_) => {
                    return self.wait_for(t, seat, to, passes, lost);
                }
            }
            if self.tried.places.len() == TRIES {
                return self.wait_for(t, seat, to, passes, lost);
            }
        };
        // Blows land on what is nearest to where they will stand.
        if let (Some(stop), Some(_)) = (t.stops_at(seat), off) {
            let stop = self.ground(stop)?;
            t.hit(seat, bulk.nearest(stop).expect("some of it"));
        }
        Ok((Some(sent.outcome), None))
    }

    /// Somebody finds no place in reach. If one can come free they go near it
    /// and wait; `lost` is why no way led to one.
    fn wait_for(
        &mut self,
        t: &mut Traffic,
        seat: usize,
        to: DVec2,
        passes: bool,
        lost: Option<String>,
    ) -> Result<(Option<Outcome>, Option<Wait>), String> {
        let waits = match lost {
            // The land keeps them from it, as long as it is there.
            Some(why) if !self.tried.open => {
                if !passes {
                    return Err(why);
                }
                Wait::Way
            }
            None if !self.tried.taken && !passes => {
                return Err("There is no place to reach it from".into());
            }
            _ => Wait::Room,
        };
        let a = &t.agents[seat];
        let from = a.at().expect("out of doors").xz();
        let stop = t.stops_at(seat).unwrap_or(from);
        if stop.distance(to) <= CLOSE && a.walk.as_ref().is_some_and(|w| !w.barred) {
            return Ok((None, Some(waits)));
        }
        // Whoever cannot even go there waits where they are.
        let near = to + (from - to).clamp_length_max(BEHIND);
        let sent = t.send(seat, Place::Ground(near.into()), &mut *self);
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
        let (bulk, reach, from, off) = match within {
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
            } => (bulk, *reach, *from, off),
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
        let mut places: Vec<_> = (lo.y..=hi.y)
            .flat_map(|z| (lo.x..=hi.x).map(move |x| DVec2::new(x.into(), z.into()) * STATION))
            .map(|p| {
                let under = falls.is_some_and(|area| area.contains(p));
                (under, !files(p), far(p), p)
            })
            .collect();
        places.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
        // Whoever is struck does not hold the ground round them.
        let struck = |p: DVec2| off.is_none() && p.distance(at) < PAST;
        for (.., p) in places {
            let near = (p - at).abs().max_element() < BESIDE;
            if off.is_some_and(|o| o.contains(p)) || off.is_none() && near {
                continue;
            }
            if self.tried.places.iter().any(|q| q.distance(p) < APART) {
                continue;
            }
            let apart = (others.spots.iter())
                .filter(|q| !struck(**q))
                .all(|q| (p - *q).abs().max_element() >= super::ways::APART);
            let free = apart && others.leave(p, 0.);
            // One that is taken is only of interest until there is another.
            if !free && self.tried.taken || !self.stands(kind, p) {
                continue;
            }
            let body = self.ground(p)?;
            let reaches = (bulk.nearest(body)).is_some_and(|q| q.distance(body) <= reach);
            if !reaches {
                continue;
            }
            if free {
                self.tried.places.push(p);
                return Ok(End::At(p));
            }
            self.tried.taken = true;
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
            self.cost.visits = 0;
            self.within = Some(Within::Off(area));
            // Whoever has no way off is asked again with the next try.
            let _stays = t.send(seat, at, &mut *self);
            self.within = None;
        }
        Ok(())
    }
}
