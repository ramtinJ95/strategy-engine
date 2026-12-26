//! Migrate a private traffic clone, then publish it with the admission policy.
//! Never splice the roster: lane priority, work, tickets and release clocks
//! belong to the same residents before and after the fork.
use super::{
    Agent, Denied, Lane, Leg, MotionStatus, State, Traffic, TrafficStatus, priority, round::Relay,
};
use crate::{
    RoadClosure, Snapshot,
    closure::{Carriers, Stranded},
};
use glam::DVec3;
use std::sync::Arc;

// At least one resident per cohort. Reopening while another cohort is
// draining must not redirect someone already committed to the old leg.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(super) struct Tail {
    pub leg: Option<Arc<Leg>>,
    pub remaining: u16,
    // After the last arrival only distance accounting needs the cohort.
    pub count: u16,
    pub distance_um: u64,
    pub traversal: Option<usize>,
    /// Their way is cut and there is none round: they stay where they are.
    pub barred: bool,
}

crate::state::state!(Tail { kept: leg, remaining, count, distance_um, traversal, barred = false; });

impl Agent {
    // Take only the path fields: movement mutates the manifest and level
    // buffers while using this leg's samples.
    pub(super) fn path<'a>(&self, current: &'a Leg, tails: &'a [Tail]) -> &'a Leg {
        match self.tail {
            Some(i) if self.state != State::Arrived => tails[i].leg.as_deref().expect("draining"),
            _ => current,
        }
    }
}

impl Leg {
    pub(crate) fn endpoints(&self) -> (&str, &str, f64) {
        let [from, to] = self.forecast.between.as_ref().expect("building route");
        (from, to, self.forecast.size.x)
    }

    pub(crate) fn replan(&self, map: &Snapshot<'_>) -> Result<Arc<Self>, String> {
        let (from, to, width) = self.endpoints();
        if from == to {
            return Self::doorstep(map.world, from);
        }
        Self::between(map, from, to, width)
    }

    /// The leg from one distance along it to another.
    pub(crate) fn between_places(&self, from: f64, to: f64) -> Vec<DVec3> {
        let inner = (self.offsets.iter().zip(&self.forecast.points))
            .filter(|(at, _)| from < **at && **at < to)
            .map(|(_, &p)| p);
        (std::iter::once(self.point(from).0).chain(inner))
            .chain([self.point(to).0])
            .collect()
    }

    /// The same as it lies on the ground.
    pub(crate) fn on_ground(&self, from: f64, to: f64) -> Vec<DVec3> {
        let lift = self.forecast.size.y * 0.5 + crate::geometry::BODY_CLEARANCE;
        let mut line = self.between_places(from, to);
        line.iter_mut().for_each(|p| p.y -= lift);
        line
    }
}

/// Ground a carrier still needs from before an edit.
pub(crate) enum Kept {
    /// Between the road and where they stand beside it.
    Aside { road: DVec3, side: DVec3 },
    /// Along a leg, by the middle of a body of this size.
    Leg { line: Vec<DVec3>, size: DVec3 },
}

impl Lane {
    pub(super) fn has_current_group(&self) -> bool {
        self.active - self.arrived > self.tails.iter().map(|t| t.remaining).sum::<u16>()
    }

    // Future directions belong in the broad phase, not in today's grants.
    pub(super) fn active_legs(&self) -> impl Iterator<Item = &Arc<Leg>> {
        self.has_current_group()
            .then_some(&self.leg)
            .into_iter()
            .chain(self.tails.iter().filter_map(|t| t.leg.as_ref()))
    }

    pub(super) fn leg_for(&self, a: &Agent) -> &Leg {
        a.path(&self.leg, &self.tails)
    }

    pub(super) fn prefix_um(&self, a: &Agent) -> u64 {
        if let Some(i) = a.tail
            && a.state == State::Arrived
        {
            return self.tails[i].distance_um;
        }
        self.leg_for(a).prefix_um(a.elapsed)
    }

    // Always replace the next trip too. A diversion lasts only until turn;
    // its original is the new base route, not the pre-closure road.
    fn replan(&mut self, relay: &mut impl Relay) -> Result<Arc<Leg>, (bool, String)> {
        let mut solve = |leg: &Leg, avoid: Option<&str>, returning| {
            let next = relay.leg(leg, avoid).map_err(|error| (returning, error))?;
            if matches!(next.forecast.status, MotionStatus::Blocked { .. }) {
                return Err((returning, "road closure route is blocked".to_owned()));
            }
            Ok(next)
        };
        let mut next = solve(&self.leg, None, self.returning)?;
        if let Some(reverse) = &mut self.reverse {
            *reverse = solve(reverse, None, !self.returning)?;
        }
        if let Some(detour) = &mut self.detour {
            detour.original = next;
            next = solve(&self.leg, Some(&detour.avoid), self.returning)?;
        }
        Ok(std::mem::replace(&mut self.leg, next))
    }

    /// Everyone out on the road waits for someone of the same crew. Only a
    /// road that turns back on itself does this, and no waiting ends it.
    fn jammed(&self, old: &Leg, people: &[Agent]) -> bool {
        let out: Vec<_> = (people.iter())
            .filter(|a| !a.withdrawn())
            .filter_map(|a| Some((a, a.position?)))
            .collect();
        out.len() > 1
            && out.iter().enumerate().all(|(i, (a, _))| {
                let leg = a.path(old, &self.tails);
                let next = leg.sample(a.elapsed + 1).0;
                let room = super::gap(leg.forecast.size);
                let turning = i > 0 && {
                    let (ahead, _) = out[i - 1];
                    (ahead.path(old, &self.tails).turn_space(ahead))
                        .is_some_and(|space| space.keeps_off(a, leg, next))
                };
                turning
                    || (out.iter().enumerate())
                        .any(|(j, (_, at))| j != i && (*at - next).abs().cmplt(room).all())
            })
    }

    /// Take a jammed crew back, in file, to where its old way and the new one
    /// part, so that all of it can take the new one. Whoever finds no room
    /// there waits at the door it set out from, with its load.
    fn step_back(&mut self, old: &Leg, people: &mut [Agent], others: &[DVec3]) {
        let room = super::gap(old.forecast.size);
        let filed = |a: &Agent| a.position.is_some() && !a.withdrawn();
        let mut limit = (people.iter().filter(|a| filed(a)))
            .filter_map(|a| {
                let leg = a.path(old, &self.tails);
                leg.divergence(&self.leg.forecast, true)
            })
            .fold(f64::INFINITY, f64::min);
        if limit.is_infinite() {
            return;
        }
        for a in people.iter_mut().filter(|a| filed(a)) {
            let leg = a.path(old, &self.tails);
            let mut place = leg.forecast.goal(a.elapsed).min(limit);
            let taken = |place: f64| {
                let at = self.leg.point(place).0;
                (others.iter()).any(|p| (*p - at).abs().cmplt(room).all())
            };
            while place >= 0. && taken(place) {
                place -= room.x;
            }
            // Bodies keep apart on each axis, also round a corner.
            limit = place - 2. * room.x;
            if let Some(i) = a.tail.take() {
                self.tails[i].remaining -= 1;
                self.tails[i].count -= 1;
            }
            if place < 0. {
                a.elapsed = 0;
                a.next = 1;
                a.position = None;
                a.state = State::Queued;
                if !self.returning
                    && let Some(load) = &mut self.manifest
                {
                    load.carried -= 1;
                    load.at_source += 1;
                }
                continue;
            }
            a.elapsed = (place / self.leg.forecast.goal(1)) as u64;
            let (at, next, _) = self.leg.sample(a.elapsed);
            (a.position, a.next) = (Some(at), next);
            if let Some(level) = self.leg.forecast.level_at(next, at) {
                a.level = Some(level.to_owned());
            }
        }
    }

    fn migrate_group(
        &mut self,
        old: Arc<Leg>,
        people: &mut [Agent],
        first: usize,
        traversal: Option<usize>,
        reply: &mut RoadClosure,
    ) -> Option<usize> {
        let fork = old.divergence(&self.leg.forecast, true);
        let mut retained = Tail {
            leg: None,
            remaining: 0,
            count: 0,
            distance_um: old.prefix_um(old.forecast.tick),
            traversal,
            barred: false,
        };
        let group = || Carriers {
            lane: people[0].lane.expect("a crew"),
            returning: self.returning,
            ids: Vec::new(),
        };
        let mut past = group();
        let mut rerouted = group();
        for (i, person) in people.iter_mut().enumerate() {
            if person.state == State::Idle || person.tail.is_some() {
                continue;
            }
            // No elapsed time for a queue, hold or collision wait. Preserve
            // exact accepted coordinates; only the next waypoint may change.
            let walked = old.forecast.goal(person.elapsed).min(old.forecast.distance);
            if fork.is_some_and(|d| walked > d) {
                person.tail = Some(self.tails.len());
                retained.count += 1;
                if person.position.is_some() {
                    retained.remaining += 1;
                    past.ids.push(first + i);
                }
            } else if person.state != State::Arrived {
                if person.position.is_some() {
                    person.next = self.leg.sample(person.elapsed).1;
                }
                if fork.is_some() {
                    rerouted.ids.push(first + i);
                }
            }
        }
        let fresh = (retained.count != 0).then_some(self.tails.len());
        if fresh.is_some() {
            retained.leg = (retained.remaining != 0).then_some(old);
            self.tails.push(retained);
        }
        if !rerouted.ids.is_empty() {
            reply.rerouted.push(rerouted);
        }
        if !past.ids.is_empty() {
            reply.past_fork.push(past);
        }
        fresh
    }
}

impl Traffic {
    // Migration recompiles the current routes, but a carrier past the fork
    // can still be walking a door approach no longer in the road graph. It
    // takes up its way from where it is seen, and all it tows behind it.
    // Whoever the edit `turned` has a way that was swept on the land as it is
    // after it, so only where they stand counts.
    fn retained_carrier(
        &self,
        turned: &[Carriers],
        meets: impl Fn(glam::DVec2, glam::DVec2) -> bool,
    ) -> Option<usize> {
        use glam::Vec3Swizzles;
        // Whoever is free has made room already, or does as the edit lands.
        let walkers = &mut (self.walkers()).filter(|(id, ..)| !self.agents[*id].at_leisure());
        if let Some((id, ..)) = walkers.find(|(_, _, at)| meets(at.xz(), at.xz())) {
            return Some(id);
        }
        for (i, member, a) in self.members() {
            let Some((sim, lane)) = a.position.zip(a.lane) else {
                continue;
            };
            let lane = &self.lanes[lane];
            let leg = lane.leg_for(a);
            // Beside the road is on no route. Whoever is yet to go there
            // looks for another place: see `turn_anew`.
            if a.withdrawn()
                && let Some(side) = a.recall.as_ref().and_then(|r| r.side())
                && meets(side.xz(), leg.sample(a.elapsed).0.xz())
            {
                return Some(i);
            }
            if a.tail.is_none() {
                continue;
            }
            // Behind its door it has all of the way before it.
            let stand = lane.stands(a, member);
            let p = (stand.as_ref()).map_or(leg.forecast.points[0], |s| s.at);
            if stand.is_some() && meets(p.xz(), p.xz()) {
                return Some(i);
            }
            if let Some(rear) = stand.as_ref().and_then(|s| s.rear())
                && meets(rear.xz(), p.xz())
            {
                return Some(i);
            }
            if lane.stops(a) || turned.iter().any(|crew| crew.ids.contains(&i)) {
                continue;
            }
            if a.withdrawn() {
                let mut start = leg.sample(a.elapsed).0.xz();
                for end in leg.forecast.points[..a.next].iter().rev() {
                    if meets(start, end.xz()) {
                        return Some(i);
                    }
                    start = end.xz();
                }
                continue;
            }
            let next = if p == sim {
                a.next
            } else {
                stand.map_or(1, |s| leg.point(s.walked).1)
            };
            let mut start = p.xz();
            for end in &leg.forecast.points[next..] {
                if meets(start, end.xz()) {
                    return Some(i);
                }
                start = end.xz();
            }
        }
        None
    }

    /// What everyone on a crew walks along, by their seat.
    pub(crate) fn crew_legs(&self) -> Vec<Option<Arc<Leg>>> {
        let leg = |a: &Agent| {
            let lane = &self.lanes[a.lane?];
            Some(match a.tail {
                Some(i) if a.state != State::Arrived => lane.tails[i].leg.clone()?,
                _ => lane.leg.clone(),
            })
        };
        self.agents.iter().map(leg).collect()
    }

    /// What carriers at work have yet to walk of a way planned before the
    /// last edit, each just as it was swept then: nothing that stood there
    /// at the time is in it. The ways of those who walk alone are
    /// looked at again by every edit, see [`Traffic::rewalk`].
    pub(crate) fn kept_ways(&self) -> Vec<(usize, Kept)> {
        let mut kept = Vec::new();
        for (id, member, a) in self.members() {
            let Some(lane) = a
                .lane
                .filter(|_| a.position.is_some() && a.alone().is_none())
            else {
                continue;
            };
            let lane = &self.lanes[lane];
            let leg = lane.leg_for(a);
            let road = leg.sample(a.elapsed).0;
            if a.withdrawn()
                && let Some(side) = a.recall.as_ref().and_then(|r| r.side())
                && side != road
            {
                kept.push((id, Kept::Aside { road, side }));
            }
            if a.tail.is_none() {
                continue;
            }
            let trip = &leg.forecast;
            let walked = trip.goal(a.elapsed).min(trip.distance);
            let stand = lane.stands(a, member);
            // What they tow comes after them over the same ground.
            let cart = stand.as_ref().and_then(|s| s.cart.as_ref());
            let reach = cart.map_or(0., |c| f64::from(c.reach));
            let [from, to] = if a.withdrawn() {
                [0., walked + reach]
            } else {
                // Behind its door it has all of the way before it.
                let seen = stand.map_or(0., |s| s.walked.min(walked));
                let to = if lane.stops(a) { walked } else { trip.distance };
                [seen - reach, to]
            };
            let line = leg.between_places(from.max(0.), to.min(trip.distance));
            let size = trip.size;
            kept.push((id, Kept::Leg { line, size }));
        }
        kept
    }

    /// Refuse to build on ground that somebody walks over, stands or lies on.
    pub(crate) fn check_retained_paths(&self, area: crate::spatial::Rect) -> Result<(), Denied> {
        use glam::Vec3Swizzles;
        let under = area.expanded(crate::routes::PATH_RADIUS);
        let lies = |a: &Agent| (a.fallen.as_ref()).is_some_and(|f| under.contains(f.at.xz()));
        if let Some((id, a)) = (self.agents.iter().enumerate()).find(|(_, a)| lies(a)) {
            return Err(a.because(id, |who| format!("{who} lies there")));
        }
        self.check_ways(area, &[])
    }

    /// The same for what may come to lie on whoever fell. It has to come down:
    /// those it `turned` may go close by it, as through the breach it leaves.
    pub(crate) fn check_ways(
        &self,
        area: crate::spatial::Rect,
        turned: &[Carriers],
    ) -> Result<(), Denied> {
        let keep_clear = area.expanded(crate::routes::PATH_RADIUS);
        match self.retained_carrier(turned, |a, b| keep_clear.cuts(a, b)) {
            Some(id) => Err(self.needs_ground(id)),
            None => Ok(()),
        }
    }

    /// Why an edit has to wait for someone on ground it would take: they are
    /// on their way over it, or stand there until they are sent on.
    pub(crate) fn needs_ground(&self, id: usize) -> Denied {
        let a = &self.agents[id];
        let stands = (a.walk.as_ref()).is_some_and(|w| w.phase == super::walk::Phase::Stands);
        let what = if stands {
            "stands there"
        } else {
            "is still on the old route there"
        };
        a.because(id, |who| format!("{who} {what}"))
    }

    /// Refuse to bring anything down on a carrier or what it tows.
    pub(crate) fn check_fall(&self, area: crate::spatial::Bounds) -> Result<(), Denied> {
        use glam::Vec3Swizzles;
        let under = area.expanded(crate::routes::PATH_RADIUS);
        for (i, member, a) in self.members() {
            // Nobody waits for good on whoever lies there, and whoever is free
            // goes as it lands.
            if a.fallen.is_some() || a.at_leisure() {
                continue;
            }
            let Some(stand) = self.stands(a, member) else {
                continue;
            };
            let p = stand.at;
            let rear = stand.rear().unwrap_or(p);
            if under.contains(p.xz()) || under.cuts(rear.xz(), p.xz()) {
                return Err(a.because(i, |who| format!("wait for {who} to pass")));
            }
        }
        Ok(())
    }

    /// Refuse a deck laid or taken up under a carrier still on its old route.
    pub(crate) fn check_decks<'d>(
        &self,
        decks: impl Iterator<Item = &'d crate::terrain::Deck>,
    ) -> Result<(), Denied> {
        for deck in decks {
            let meets = |a, b| deck.meets(a, b, crate::routes::PATH_RADIUS);
            if let Some(i) = self.retained_carrier(&[], meets) {
                let why = |who: &str| format!("wait for {who} to clear the crossing");
                return Err(self.agents[i].because(i, why));
            }
        }
        Ok(())
    }

    /// What an edit reports about someone out alone whom it would strand.
    pub(crate) fn left_out(&self, id: usize, error: Denied) -> Stranded {
        Stranded {
            lane: self.agents[id].lane,
            request: None,
            returning: false,
            error,
            tickets: Vec::new(),
        }
    }

    pub(crate) fn check_gate(&self, gate: &crate::Site, reply: &mut RoadClosure) {
        if reply.stranded.is_empty()
            && let keep_clear = gate.padded(0.).expanded(crate::routes::PATH_RADIUS)
            && let Some(i) = self.retained_carrier(&[], |a, b| keep_clear.cuts(a, b))
        {
            let index = self.agents[i].lane;
            let lane = index.map(|index| &self.lanes[index]);
            reply.stranded.push(Stranded {
                lane: index,
                request: lane.and_then(|l| Some(l.delivery.as_ref()?.request)),
                returning: lane.is_some_and(|l| l.returning),
                error: self.agents[i].because(i, |who| format!("wait for {who} to clear the gate")),
                tickets: self
                    .custody
                    .as_ref()
                    .map_or_else(Vec::new, |c| c.tickets(i..i + 1)),
            });
        }
    }

    pub(crate) fn migrate(
        &mut self,
        closed: Option<&str>,
        reply: &mut RoadClosure,
        must: bool,
        mut relay: impl Relay,
    ) {
        let before = self
            .distance
            .as_ref()
            .map(|_| self.surface_distance().expect("tracked"));
        let rested = priority::resting(&self.lanes, &self.agents);
        let mut first = 0;
        for (index, lane) in self.lanes.iter_mut().enumerate() {
            // What had no way before does not keep an edit from being made.
            let must = must || lane.barred;
            let end = first + usize::from(lane.flow.count);
            let (earlier, rest) = self.agents.split_at_mut(first);
            let (people, later) = rest.split_at_mut(end - first);
            let traversal = self.distance.as_ref().map(|l| l.current(index, lane));
            let result = if people.iter().any(|a| a.state == State::Blocked) {
                Err((
                    lane.returning,
                    "cannot migrate a physically blocked crew".into(),
                ))
            } else {
                match lane.replan(&mut relay) {
                    Err(_) if must && relay.shut() => Ok(Err(lane.shut(people, traversal))),
                    found => (found.map(Ok)).map_err(|(back, why)| (back, why.into())),
                }
            };
            let mut fresh = None;
            match result {
                Ok(Err(kept)) => fresh = kept,
                Ok(Ok(old)) => {
                    lane.barred = false;
                    if lane.jammed(&old, people) {
                        let others: Vec<_> = (earlier.iter().chain(&*later))
                            .filter_map(|a| a.position)
                            .collect();
                        lane.step_back(&old, people, &others);
                    }
                    fresh = lane.migrate_group(old, people, first, traversal, reply);
                }
                Err((returning, error)) => reply.stranded.push(Stranded {
                    lane: Some(index),
                    request: lane.delivery.as_ref().map(|d| d.request),
                    returning,
                    error,
                    tickets: self
                        .custody
                        .as_ref()
                        .map_or_else(Vec::new, |c| c.tickets(first..end)),
                }),
            }
            if reply.stranded.is_empty() {
                match lane.go_round((first, people), fresh, &mut relay, must) {
                    Ok(ids) if ids.is_empty() => {}
                    Ok(ids) => reply.rerouted.push(Carriers {
                        lane: index,
                        returning: lane.returning,
                        ids: ids.into_iter().map(|k| first + k).collect(),
                    }),
                    Err(error) => reply.stranded.push(Stranded {
                        lane: Some(index),
                        request: lane.delivery.as_ref().map(|d| d.request),
                        returning: lane.returning,
                        error: error.into(),
                        tickets: (self.custody.as_ref())
                            .map_or_else(Vec::new, |c| c.tickets(first..end)),
                    }),
                }
            }
            first = end;
        }
        if !reply.stranded.is_empty() {
            return;
        }
        relay.past(self.lasting().collect());
        if let Some(board) = &mut self.supply {
            let open = (board.requests.iter_mut().enumerate()).filter(|(_, r)| !r.closed);
            for (id, request) in open {
                let found = request.route.replan(&mut relay);
                let must = must || request.route.barred;
                let barred = found.is_err() && must && relay.shut();
                request.shut_by = (barred.then(|| relay.gate(&request.route.leg))).flatten();
                // It may be the first with a way that a crew can go again.
                let opens = std::mem::replace(&mut request.route.barred, barred) && !barred;
                board.wake |= opens;
                if opens {
                    let work = board.works.iter_mut().find(|b| b.requests.contains(&id));
                    work.into_iter().for_each(|b| b.crowded = false);
                }
                if barred {
                    // Something may lie where the goods were to.
                    let works = board.works.iter_mut();
                    for b in works.filter(|b| b.requests.contains(&id)) {
                        b.look_now(self.tick);
                    }
                    continue;
                }
                if let Err((returning, error)) = found {
                    reply.stranded.push(Stranded {
                        lane: None,
                        request: Some(id),
                        returning,
                        error: error.into(),
                        tickets: Vec::new(),
                    });
                }
            }
            if board.right_of_way {
                priority::ask_anew(&mut self.lanes, &self.agents, &rested);
                let rests = priority::resting(&self.lanes, &self.agents);
                // Pending grants can be arbitrated again. Nobody already on
                // the street may be demoted to the queue to resolve a conflict.
                let mut first = 0;
                for (i, lane) in self.lanes.iter().enumerate() {
                    let end = first + usize::from(lane.flow.count);
                    if lane.active > lane.arrived
                        && !lane.waits()
                        && !rests[i]
                        && let Some((j, _)) = self.lanes.iter().enumerate().find(|(j, other)| {
                            i != *j
                                && other.active > other.arrived
                                && !other.waits()
                                && !rests[*j]
                                && lane.conflicts(other)
                        })
                    {
                        reply.stranded.push(Stranded {
                            lane: Some(i),
                            request: lane.delivery.as_ref().map(|d| d.request),
                            returning: lane.returning,
                            error: format!("road closure conflicts with lane {j} right of way")
                                .into(),
                            tickets: self.custody.as_ref().expect("supply").tickets(first..end),
                        });
                    }
                    first = end;
                }
            }
        }
        if !reply.stranded.is_empty() {
            return;
        }
        if let Some(before) = before {
            // Register every future directed trip before the first tick.
            let check = self.register_routes(closed).and_then(|()| {
                if self.surface_distance()? != before {
                    return Err("road closure changes an already travelled surface".to_owned());
                }
                Ok(())
            });
            if let Err(error) = check {
                reply.stranded.push(Stranded {
                    lane: None,
                    request: None,
                    returning: false,
                    error: error.into(),
                    tickets: Vec::new(),
                });
            }
        }
        self.reserve_names();
        self.districts.partition(&self.lanes);
        // The next tick judges again whether anyone can move.
        if self.status == TrafficStatus::Stalled {
            self.status = TrafficStatus::Running;
        }
    }

    // Called after the parallel movement barrier, on the arrival tick itself.
    pub(super) fn release_drained(&mut self) {
        let mut changed = false;
        for lane in &mut self.lanes {
            for tail in &mut lane.tails {
                if tail.remaining == 0 && tail.leg.take().is_some() {
                    changed = true;
                }
            }
        }
        if changed {
            self.districts.partition(&self.lanes);
            if self.supply.as_ref().is_some_and(|b| b.right_of_way) {
                priority::admit(&mut self.lanes, &self.agents, None);
            }
        }
    }
}
