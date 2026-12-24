//! Where somebody has to stand to reach what they strike, on the land as it
//! is, and where nobody should stand while a part comes down.
use super::Map;
use crate::{
    Site,
    geometry::Bulk,
    harm::Target,
    kit::villagers::Kind,
    motion::End,
    spatial::Rect,
    traffic::{
        Traffic,
        strike::{Hit, Order},
        walk::{Claims, Outcome, PAST, Phase, Place, STATION, Ways},
    },
};
use glam::{DVec2, Vec3Swizzles};

/// How far off a plot a part of it may come down on somebody: what lies
/// there too high to walk over, and half a body.
const FALLS: f64 = 0.4 + crate::routes::PATH_RADIUS + 0.05;
/// How far short of their reach somebody stops: the way there ends on a
/// place a little off the one that was looked for.
const SHORT: f64 = 0.1;
/// How many places are tried for a way there, and how far apart they are. One
/// may be shut in.
const TRIES: usize = 4;
const APART: f64 = 2.;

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
                let at = bulk.nearest(at).ok_or("There is nothing of it to hit")?;
                Some(Hit { at, takes })
            }
        };
        let old = t.agents[seat].strike.clone();
        t.strike(seat, target.clone(), hit);
        match self.reach_for(t, seat) {
            Ok(sets_out) => Ok(Order {
                tick: t.tick,
                target: Some(target),
                sets_out,
            }),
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

    /// Send somebody to where they reach what they strike. None if they do
    /// from where they stand.
    pub(super) fn reach_for(
        &mut self,
        t: &mut Traffic,
        seat: usize,
    ) -> Result<Option<Outcome>, String> {
        let a = &t.agents[seat];
        let kind = a.kind;
        let strike = a.strike.as_deref().expect("whoever strikes");
        let from = a.at().ok_or("They are indoors")?;
        let target = strike.target.clone();
        let reach = kind.strike().expect("whoever can").reach;
        // What they walk to, for want of a free place there.
        let to;
        let (bulk, off) = match &target {
            Target::Person(who) => {
                let at = (t.seat(who)).and_then(|id| t.agents[id].at());
                let at = at.ok_or("They are indoors")?;
                let line = t.meet(seat, who).ok_or("They are indoors")?;
                if t.in_reach(seat, at) && line[..] == [at.xz()] {
                    return Ok(None);
                }
                to = line[0];
                let line = line.into_iter().map(|p| self.ground(p));
                (Bulk::points(line.collect::<Result<Vec<_>, _>>()?), None)
            }
            Target::Part { site, part } => {
                let plan = self.target(site)?;
                let off = plan.parcel(0.);
                let bulk = self.bulk(&plan, part)?;
                let near = bulk.nearest(from).ok_or("There is nothing of it to hit")?;
                if t.in_reach(seat, near) && !off.contains(from.xz()) {
                    return Ok(None);
                }
                to = near.xz();
                (bulk, Some(off))
            }
        };
        self.tried.clear();
        let mut lost = None;
        let sent = loop {
            self.within = Some(Within::Reach {
                bulk: bulk.clone(),
                reach: reach - SHORT,
                from: from.xz(),
                off,
            });
            let before = self.tried.len();
            let sent = t.send(seat, Place::Ground(to.into()), &mut *self);
            self.within = None;
            match sent {
                Ok(sent) => break sent,
                // Say what was wrong with the best place.
                Err(why) => {
                    let why = lost.get_or_insert(why);
                    if self.tried.len() == before || before + 1 == TRIES {
                        return Err(std::mem::take(why));
                    }
                }
            }
            self.cost.visits = 0;
        };
        // Blows land on what is nearest to where they will stand.
        let stop = t.stops_at(seat);
        if let (Some(stop), Target::Part { site, part }) = (stop, &target) {
            let stop = self.ground(stop)?;
            let plan = self.target(site)?;
            let bulk = self.bulk(&plan, part)?;
            t.hit(seat, bulk.nearest(stop).expect("some of it"));
        }
        Ok(Some(sent.outcome))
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
        let over = bulk.over().ok_or("There is nothing of it to hit")?;
        let [lo, hi] = [(over.min - reach) / STATION, (over.max + reach) / STATION];
        let [lo, hi] = [lo.ceil().as_ivec2(), hi.floor().as_ivec2()];
        let mut places: Vec<_> = (lo.y..=hi.y)
            .flat_map(|z| (lo.x..=hi.x).map(move |x| DVec2::new(x.into(), z.into()) * STATION))
            .collect();
        // The least way there, but as near as can be to who comes by: they
        // are in reach the longest then.
        let far = |p: &DVec2| match off {
            Some(_) => p.distance(from),
            None => p.distance(at) + p.distance(from) * 1e-3,
        };
        let falls = off.map(|plot| plot.expanded(FALLS));
        let under = |p: &DVec2| falls.is_some_and(|area| area.contains(*p));
        places.sort_by(|a, b| (under(a).cmp(&under(b))).then(far(a).total_cmp(&far(b))));
        // Whoever is struck does not hold the ground round them.
        let struck = |p: DVec2| off.is_none() && p.distance(at) < PAST;
        for p in places {
            let near = (p - at).abs().max_element() < PAST + SHORT;
            let tried = self.tried.iter().any(|q| q.distance(p) < APART);
            if tried || off.is_some_and(|o| o.contains(p)) || off.is_none() && near {
                continue;
            }
            let apart = (others.spots.iter())
                .filter(|q| !struck(**q))
                .all(|q| (p - *q).abs().max_element() >= super::ways::APART);
            if !apart || !others.leave(p, 0.) || !self.stands(kind, p) {
                continue;
            }
            let body = self.ground(p)?;
            if bulk
                .nearest(body)
                .is_some_and(|q| q.distance(body) <= reach)
            {
                self.tried.push(p);
                return Ok(End::At(p));
            }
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
