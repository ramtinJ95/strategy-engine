//! What the viewer reads of a trial: who holds whom up, who is short of
//! what, how far a crew has to go. Projections only; nothing here changes
//! the simulation.
use super::custody::Stage;
use super::haul::{Loss, Now};
use super::strike::Wait;
use super::supply::needs::{Cause, Eater, MissRow};
use super::walk::LOST;
use super::*;
use crate::harm::Target;
use crate::people::Job;
use crate::routes::Ribbon;

/// A selected crew's current wait, not a local obstacle or a new grant.
pub(crate) struct Passage<'a> {
    pub waiting: usize,
    pub passing: usize,
    pub from: &'a str,
    pub to: &'a str,
    pub shared_road: bool,
    pub stopped: bool,
    pub on: Option<Ribbon>,
    pub apart: f64,
}

impl Traffic {
    pub(crate) fn passage(&self, id: usize) -> Option<Passage<'_>> {
        let a = self.agents.get(id)?;
        if a.walk.is_some()
            || a.withdrawn()
            || a.fallen.is_some()
            || a.off && a.state == State::Idle
        {
            return None;
        }
        let lane = &self.lanes[a.lane?];
        if lane.held || lane.yield_walker.is_some() {
            return None;
        }
        let other = lane.yield_to?;
        let waiting = self.first_of(a.lane?)?;
        let passing = self.first_of(other)?;
        let (a, b) = (&self.agents[waiting], &self.agents[passing]);
        let (leg, next) = (lane.leg_for(a), self.lanes[other].leg_for(b));
        let (from, to, _) = next.endpoints();
        let at = |a: &Agent, leg: &Leg| a.position.unwrap_or(leg.forecast.points[0]);
        Some(Passage {
            waiting,
            passing,
            from,
            to,
            // Reuse the arbiter's geometry, but never call an open-ground
            // detour a road, nor name a gate from an unrelated old closure.
            shared_road: !leg.course.open && !next.course.open && leg.shares_road(next),
            stopped: self.lanes[other].stops(b) || b.state == State::Blocked,
            on: b.position.map(|_| next.forecast.ribbon_at(b.next.max(1))),
            apart: at(a, leg).xz().distance(at(b, next).xz()),
        })
    }

    pub(crate) fn single_trip_progress(&self) -> Option<Resident<'_>> {
        if self.lanes.len() == 1 && self.lanes[0].flow.trips > 1 {
            Some(self.resident(0).expect("nonempty lane"))
        } else {
            None
        }
    }

    pub(crate) fn actor_pins(&self) -> Vec<[f64; 2]> {
        // Keep the doorway while queued or waiting for the rest of the crew.
        // Ask for the next metre before a seam, not after the actor crosses.
        let mut pins = Vec::new();
        pins.extend(self.walkers().map(|(_, _, at)| at.xz().to_array()));
        for a in &self.agents {
            let Some(lane) = a.lane.filter(|_| a.state != State::Idle) else {
                continue;
            };
            let leg = self.lanes[lane].leg_for(a);
            let trip = &leg.forecast;
            let at = match a.state {
                State::Arrived => trip.position,
                _ => a.position.unwrap_or(trip.points[0]),
            };
            pins.push(at.xz().to_array());
            if a.state == State::Walking {
                let ahead = (trip.goal(a.elapsed) + 1.).min(trip.distance);
                pins.push(leg.point(ahead).0.xz().to_array());
            }
        }
        pins
    }

    /// Everyone out on the land as they are drawn: who, the middle of their
    /// body, and the far end of a vehicle they pull. Nobody behind a door.
    pub(crate) fn figures(&self) -> impl Iterator<Item = (usize, DVec3, Option<DVec3>)> {
        self.members().filter_map(|(id, i, a)| {
            let stand = self.stands(a, i)?;
            Some((id, stand.at, stand.rear()))
        })
    }

    /// Whether any goods came for an order.
    pub(crate) fn came_for(&self, order: &str) -> bool {
        self.supply.as_ref().is_some_and(|board| {
            let b = board.works.iter().find(|b| b.id == order);
            b.is_some_and(|b| board.came_for(b) > 0)
        })
    }

    pub(crate) fn flows(&self) -> impl ExactSizeIterator<Item = &super::Flow> {
        self.lanes.iter().map(|l| &l.flow)
    }

    pub(crate) fn convoy(&self, index: usize) -> Option<Convoy<'_>> {
        let lane = self.lanes.get(index)?;
        Some(Convoy {
            request: lane.delivery.as_ref().map(|d| d.request),
            yield_to: lane.yield_to,
            returning: lane.returning,
            held: lane.held,
            arrived: lane.arrived == lane.active,
            current: &lane.leg.forecast,
            detour: lane
                .detour
                .as_ref()
                .map(|d| (d.avoid.as_str(), &d.original.forecast)),
        })
    }

    pub(crate) fn reservations(&self) -> impl Iterator<Item = (usize, usize)> + Clone {
        self.custody
            .iter()
            .flat_map(|c| c.active.iter().flatten())
            .filter(|e| e.stage == Stage::Reserved)
            .map(|e| (e.resident, e.ticket.request))
    }

    /// How many carriers a site is short of.
    pub(crate) fn carriers_short(&self, site: &str) -> usize {
        let here = |a: &Agent| {
            a.lane
                .is_some_and(|lane| self.lanes[lane].flow.from == site)
        };
        (self.agents.iter().enumerate())
            .filter(|(seat, a)| here(a) && self.works_on(*seat).is_none() && self.free(*seat))
            .count()
    }

    /// Who left which work in this delivery, the latest first. Nobody is in
    /// it twice, nor whoever has that work again.
    pub(crate) fn left_jobs(&self) -> Vec<(u64, PersonId, Job)> {
        let mut left: Vec<(u64, PersonId, Job)> = Vec::new();
        for h in self.handed.kept.iter().rev() {
            let job = self.job(h.seat).expect("a place at a job");
            let again = (self.seat(&h.who)).is_some_and(|now| self.job(now).as_ref() == Some(&job));
            if !again && !left.iter().any(|(_, who, _)| *who == h.who) {
                left.push((h.tick, h.who.clone(), job));
            }
        }
        left
    }

    /// The work somebody takes up once they are home.
    pub(crate) fn next_job(&self, seat: usize) -> Option<Job> {
        self.job(self.agents[seat].moves?)
    }

    /// Who comes for the load beside somebody who fell.
    pub(crate) fn awaited_by(&self, seat: usize) -> Option<&PersonId> {
        let load = self.agents[seat].lies_with()?;
        let its = |l: &&Loss| l.out() && l.by.as_ref() == Some(load);
        self.losses().iter().find(its)?.now.taker()
    }

    /// The nearest load that somebody could be told to take up: its name, the
    /// good, and how far off it lies.
    pub(crate) fn nearest_load(&self, seat: usize) -> Option<(PersonId, String, f64)> {
        let a = &self.agents[seat];
        if !a.kind.carries() || self.hauls(seat).is_some() {
            return None;
        }
        // Indoors it is as far as from the door.
        let from = (self.body(seat)).or_else(|| Some(a.walk.as_deref()?.door()));
        let from = from.unwrap_or_default();
        (self.losses().iter())
            .filter(|l| l.now == Now::Lies)
            .filter_map(|l| Some((l.by.clone()?, l.good.clone(), l.at.distance(from))))
            .min_by(|a, b| a.2.total_cmp(&b.2))
    }

    /// The load somebody set down where they stand still.
    pub(crate) fn has_set_down(&self, seat: usize) -> Option<&Loss> {
        let at = self.agents[seat].at()?;
        let lies = |l: &&Loss| l.now == Now::Lies && l.at == at;
        self.losses().iter().find(lies)
    }

    /// The units on the way, of one good or of all.
    pub(crate) fn carried(&self, good: Option<&str>) -> u32 {
        let Some(board) = &self.supply else {
            return 0;
        };
        let of = |l: &&super::Lane| {
            let load = l.delivery.as_ref().map(|d| &board.requests[d.request]);
            good.is_none_or(|good| load.is_some_and(|r| r.demand.good == good))
        };
        let loads = self.lanes.iter().filter(of).flat_map(|l| &l.manifest);
        loads.map(|m| m.carried).sum()
    }

    /// Whether an order's goods lie ready and nobody at work takes from there.
    pub(crate) fn nobody_takes(&self, request: usize) -> bool {
        (self.unstaffed_orders().iter()).any(|(id, ..)| *id == request)
    }

    /// Where the blows on a part of this land, if somebody strikes it.
    pub(crate) fn struck_at(&self, id: &str) -> Option<DVec3> {
        let strikes = self.agents.iter().filter_map(|a| a.strike.as_ref());
        let mut on =
            strikes.filter(|s| matches!(&s.target, Target::Part { site, .. } if site == id));
        on.find_map(|s| self.aim(s))
    }

    /// How far along with it somebody who strikes is.
    pub(crate) fn closing(&self, id: usize) -> Closing {
        let a = &self.agents[id];
        let strike = a.strike.as_deref().expect("whoever strikes");
        let at = self.aim(strike);
        let reach = a.kind.strike().map_or(0., |s| s.reach);
        match (at, strike.waits) {
            _ if strike.now().is_none() => Closing::Looks,
            (None, _) => Closing::Indoors,
            (Some(p), _) if a.at().is_some_and(|q| p.distance(q) <= reach) => Closing::Strikes,
            (_, Some(waits)) => Closing::Waits(waits),
            _ => Closing::Goes,
        }
    }

    /// What somebody uses up, each with where it comes from.
    pub(crate) fn needs_of(&self, person: &PersonId) -> impl Iterator<Item = &Eater> {
        let eaters = self.supply.iter().flat_map(|board| &board.eaters);
        eaters.filter(move |e| e.person.as_ref() == Some(person) && e.schedule.is_some())
    }

    /// Who stands in someone's way for good, or until the player acts: when
    /// nobody can move, or when they are shut in by somebody who has arrived.
    pub(crate) fn held_up_by(&self, id: usize) -> Option<usize> {
        let stalled = self.status == TrafficStatus::Stalled;
        (stalled || self.lost(id))
            .then(|| self.before(id))?
            .filter(|&who| stalled || self.stays(who))
    }

    /// Someone off the job whom others hold up like that.
    pub(crate) fn holds_up(&self) -> Option<usize> {
        let stalled = self.status == TrafficStatus::Stalled;
        (0..self.agents.len())
            .find(|&id| self.lost(id) && (stalled || self.held_up_by(id).is_some()))
    }

    fn lost(&self, id: usize) -> bool {
        (self.agents[id].walk.as_ref()).is_some_and(|w| w.stuck == LOST)
    }
}

pub(crate) struct Convoy<'a> {
    pub request: Option<usize>,
    pub yield_to: Option<usize>,
    pub returning: bool,
    pub held: bool,
    pub arrived: bool,
    pub current: &'a crate::Motion,
    pub detour: Option<(&'a str, &'a crate::Motion)>,
}

/// The rest of the way of somebody out with their crew.
pub(crate) struct Ahead {
    /// Along the ground.
    pub line: Vec<glam::DVec3>,
    /// It leaves the roads still.
    pub open: bool,
    /// One end of it is where goods for work lie, off the roads.
    pub work: bool,
    /// The edit that took them off the roads, by what that was made to.
    pub cause: Option<String>,
    /// Their crew sets out by road the next time.
    pub once: bool,
    /// They stay where they are: there is none.
    pub stopped: bool,
}

impl Traffic {
    pub(crate) fn crew_ahead(&self, id: usize) -> Option<Ahead> {
        let a = self.agents.get(id)?;
        a.position.filter(|_| a.follows())?;
        let lane = &self.lanes[a.lane?];
        let leg = lane.leg_for(a);
        let trip = &leg.forecast;
        let walked = trip.goal(a.elapsed).min(trip.distance);
        let (from, to, _) = leg.endpoints();
        let to_come = trip.points.len().min(a.next.max(1))..trip.points.len();
        Some(Ahead {
            line: leg.on_ground(walked, trip.distance),
            open: to_come
                .into_iter()
                .any(|i| trip.ribbon_at(i) == Ribbon::Open),
            work: [from, to].iter().any(|id| super::build::is_order(id)),
            cause: leg.cause.clone(),
            once: !lane.leg.course.open,
            stopped: lane.stops(a),
        })
    }

    /// Whom the crew of somebody lets through before it sets out, if either
    /// leaves the roads: the first one of those.
    pub(crate) fn lets_through(&self, lane: usize) -> Option<usize> {
        let other = self.lanes[lane].yield_to?;
        let open = |l: usize| self.lanes[l].active_legs().any(|leg| leg.course.open);
        (open(lane) || open(other)).then(|| self.first_of(other))?
    }

    /// The first one of a crew who is on its trip.
    pub(crate) fn first_of(&self, lane: usize) -> Option<usize> {
        (self.agents.iter()).position(|a| a.lane == Some(lane) && a.follows())
    }

    /// The first one of each crew that waits at its door for one of another.
    pub(crate) fn let_through(&self) -> impl Iterator<Item = (usize, usize)> {
        (0..self.lanes.len()).filter_map(|l| Some((self.first_of(l)?, self.lets_through(l)?)))
    }
}

/// How far along somebody is who strikes, the furthest first.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Closing {
    Strikes,
    /// They see nobody of the kinds they are to strike.
    Looks,
    Goes,
    /// They are to go on once their target comes out.
    Indoors,
    Waits(Wait),
}

impl Traffic {
    /// A lack as it is once whoever brings the goods has no way on with them.
    pub(crate) fn stopped<'a>(&'a self, mut row: MissRow<'a>) -> MissRow<'a> {
        let Some((order, board)) = row.stopped.zip(self.supply.as_deref()) else {
            return row;
        };
        if row.tick == self.tick && row.cause == Cause::NoCarrier {
            // A split supply chain may have another way to feed this lack.
            // Do not turn the traced branch into a claim about all of them.
            let single = |id: usize| {
                let target = board.requests[id].target;
                !board
                    .requests
                    .iter()
                    .enumerate()
                    .any(|(i, r)| i != id && r.target == target && !r.closed && r.coming() != 0)
            };
            row.shut_by = (row.order.into_iter().chain(row.stopped).all(single))
                .then(|| self.carriers_shut_by(order))
                .flatten();
        }
        let stops = |a: &Agent| {
            let lane = a.lane.map(|lane| &self.lanes[lane]);
            lane.is_some_and(|l| {
                let brings = l.delivery.as_ref().is_some_and(|d| d.request == order);
                brings && !l.returning && l.stops(a)
            })
        };
        if row.cause == Cause::OnTheWay && self.agents.iter().any(stops) {
            row.cause = Cause::NoWay;
            row.cause_site = Some(&board.requests[order].demand.from);
        }
        row
    }

    /// An order may have a way while everyone who could take it is stranded
    /// on another trip. Cite a gate only if all its working hands are stopped
    /// and their current orders agree on that obstruction. A queue, an idle
    /// alternative, absent staff or an unnamed obstruction proves no such cause.
    fn carriers_shut_by(&self, order: usize) -> Option<&str> {
        let board = self.supply.as_deref()?;
        let mut gate = None;
        for (seat, a) in self.agents.iter().enumerate() {
            let Some(crew) = a.lane else { continue };
            if !board
                .choices
                .get(crew)
                .is_some_and(|ids| ids.contains(&order))
                || a.away()
                || self.free(seat)
            {
                continue;
            }
            let lane = &self.lanes[crew];
            if !a.follows() || !lane.stops(a) {
                return None;
            }
            let request = &board.requests[lane.delivery.as_ref()?.request];
            let shut = request
                .shut_by
                .as_deref()
                .filter(|_| request.route.barred)?;
            if gate.is_some_and(|gate| gate != shut) {
                return None;
            }
            gate = Some(shut);
        }
        gate
    }
}

#[test]
fn waiting_goods_only_cite_a_gate_that_strands_all_their_working_carriers() {
    use crate::{Command, Session};
    let ready = |count| {
        let mut lines = include_str!("../../scenes/supply.jsonl").lines();
        let mut s = Session::default();
        s.execute(serde_json::from_str(lines.next().unwrap()).unwrap())
            .unwrap();
        let Command::Supply { mut plan } = serde_json::from_str(lines.next().unwrap()).unwrap()
        else {
            unreachable!()
        };
        plan.crews[0].count = count;
        let mut t = Traffic::supply(&mut s, plan).unwrap();
        for (i, a) in t.agents.iter_mut().enumerate() {
            a.person = Some(format!("mill.{}", i + 1).parse().unwrap());
        }
        t.rebuild_seats();
        t.advance(300).unwrap();
        t.lanes[0].barred = true;
        let r = &mut t.supply.as_mut().unwrap().requests[0];
        r.route.barred = true;
        r.shut_by = Some("gate".into());
        t
    };
    let waiting = |t: &Traffic| {
        let board = t.supply.as_deref().unwrap();
        t.stopped(board.waits_for(t, 1).unwrap())
            .shut_by
            .map(str::to_owned)
    };
    let mut t = ready(1);
    // Grain can leave; its only hand is stopped on the timber delivery.
    assert_eq!(waiting(&t).as_deref(), Some("gate"));
    let board = t.supply.as_deref().unwrap();
    let row = board.waits_for(&t, 1).unwrap();
    assert_eq!((row.good, row.cause), ("grain", Cause::NoCarrier));
    let old = MissRow {
        tick: t.tick - 1,
        ..row
    };
    assert!(t.stopped(old).shut_by.is_none());
    // Another pending order makes the shared shortage ambiguous.
    let mut split = t.clone();
    let board = split.supply.as_mut().unwrap();
    let other = board.requests[1].clone();
    board.requests.push(other);
    assert!(waiting(&split).is_none());
    // An unused hand is not stranded, even when its crewmate is.
    assert!(waiting(&ready(2)).is_none());
    // A mere queue, no staff, and a reopened way cannot explain this lack.
    t.lanes[0].barred = false;
    assert!(waiting(&t).is_none());
    t.lanes[0].barred = true;
    t.agents[0].off = true;
    assert!(waiting(&t).is_none());
    t.agents[0].off = false;
    let r = &mut t.supply.as_mut().unwrap().requests[0];
    r.route.barred = false;
    r.shut_by = None;
    assert!(waiting(&t).is_none());
}

impl Loss {
    pub(crate) fn goes_to(&self) -> Option<&str> {
        match &self.now {
            Now::Carried { to, .. } => Some(to),
            _ => None,
        }
    }
}

impl Agent {
    pub(crate) fn strikes_at(&self) -> Option<&Target> {
        self.strike.as_ref()?.now()
    }
}

pub(crate) struct Uses<'a> {
    pub need: &'a Use,
    pub people: Option<usize>,
    pub each: Option<Schedule>,
    pub asks: u32,
    pub units: u32,
    pub short: bool,
}

impl Supply {
    pub(crate) fn bins(&self, request: usize) -> (&Stock, &Stock) {
        let r = &self.requests[request];
        (&self.stock[r.source], &self.stock[r.target])
    }

    pub(crate) fn runs_out_of<'a>(&self, tick: u64, job: &'a Station) -> Option<&'a Amount> {
        job.missing(&self.stock)?;
        let inputs = job.process.inputs.iter().zip(&job.inputs);
        let mut short = inputs.filter(|(item, bin)| self.stock[**bin].units < item.units);
        let dry = |bin, units| self.trace(tick, bin, units, &[]).cause == Cause::NothingComing;
        short
            .find(|(item, bin)| dry(**bin, item.units))
            .map(|(item, _)| item)
    }

    fn at_once(&self, need: &Use) -> u32 {
        let takes = self.eats(need).filter_map(|e| e.schedule);
        takes.map(|s| s.units).max().unwrap_or(0)
    }

    pub(crate) fn lack(&self, t: &Traffic, need: &Use) -> (MissRow<'_>, u32) {
        let units = (self.at_once(need)).saturating_sub(self.stock[need.bin].units);
        let now = self.trace(t.tick, need.bin, units, &t.agents);
        (self.cited(&now), self.coming_to(need.bin))
    }

    pub(crate) fn unhoused(&self) -> impl Iterator<Item = &Eater> {
        let short = |(e, from): &(&Eater, Option<usize>)| from.is_none() && e.short.is_some();
        self.eating().filter(short).map(|(e, _)| e)
    }

    pub(crate) fn unserved(&self) -> impl Iterator<Item = &Use> {
        let mut on = (self.needs.iter()).filter(|n| self.eats(n).next().is_some());
        std::iter::from_fn(move || on.find(|n| self.bringing(n.bin).is_none()))
    }

    pub(crate) fn waits(&self, t: &Traffic) -> Option<MissRow<'_>> {
        let open = (self.requests.iter()).filter(|r| !r.closed && r.coming() != 0);
        let r = open.min_by_key(|r| !self.used_up(r.target))?;
        Some(self.cited(&self.trace(t.tick, r.target, r.coming(), &t.agents)))
    }

    pub(crate) fn waits_for(&self, t: &Traffic, order: usize) -> Option<MissRow<'_>> {
        let r = &self.requests[order];
        (r.coming() != 0).then(|| self.cited(&self.trace(t.tick, r.target, r.coming(), &t.agents)))
    }

    pub(crate) fn uses(&self, site: &str) -> impl Iterator<Item = Uses<'_>> {
        (self.needs.iter().filter(move |n| n.site == site)).filter_map(|need| {
            let first = self.eats(need).next()?.schedule;
            let units = self.stock[need.bin].units;
            Some(Uses {
                need,
                people: need.homes.then(|| self.eats(need).count()),
                each: first.filter(|_| self.eats(need).all(|e| e.schedule == first)),
                asks: self.eats(need).map(|e| e.keeps).sum(),
                units,
                short: need.lacked && units < self.at_once(need),
            })
        })
    }
}
