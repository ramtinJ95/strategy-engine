//! Migrate a private traffic clone, then publish it with the admission policy.
//! Never splice the roster: lane priority, work, tickets and release clocks
//! belong to the same residents before and after the fork.
use super::{Agent, Lane, Leg, MotionStatus, State, Traffic, priority};
use crate::{
    RoadClosure, Snapshot,
    closure::{Carriers, Stranded},
};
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
}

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
        Self::between(map, from, to, width)
    }
}

type Resolve<'a> = dyn FnMut(&Leg, Option<&str>) -> Result<Arc<Leg>, String> + 'a;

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
    fn replan(&mut self, resolve: &mut Resolve<'_>) -> Result<Arc<Leg>, (bool, String)> {
        let mut solve = |leg: &Leg, avoid: Option<&str>, returning| {
            let next = resolve(leg, avoid).map_err(|error| (returning, error))?;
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

    fn migrate_group(
        &mut self,
        old: Arc<Leg>,
        people: &mut [Agent],
        first: usize,
        traversal: Option<usize>,
        reply: &mut RoadClosure,
    ) {
        let fork = old.divergence(&self.leg.forecast, true);
        let mut retained = Tail {
            leg: None,
            remaining: 0,
            count: 0,
            distance_um: old.prefix_um(old.forecast.tick),
            traversal,
        };
        let group = || Carriers {
            lane: people[0].lane,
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
        if retained.count != 0 {
            retained.leg = (retained.remaining != 0).then_some(old);
            self.tails.push(retained);
        }
        if !rerouted.ids.is_empty() {
            reply.rerouted.push(rerouted);
        }
        if !past.ids.is_empty() {
            reply.past_fork.push(past);
        }
    }
}

impl Traffic {
    // Migration recompiles the current routes, but a carrier past the fork
    // can still be walking a door approach no longer in the road graph.
    fn retained_carrier(&self, meets: impl Fn(glam::DVec2, glam::DVec2) -> bool) -> Option<usize> {
        use glam::Vec3Swizzles;
        for (i, a) in self.agents.iter().enumerate() {
            let (Some(_), Some(at)) = (a.tail, a.position) else {
                continue;
            };
            let leg = self.lanes[a.lane].leg_for(a);
            let mut start = at.xz();
            for end in &leg.forecast.points[a.next..] {
                if meets(start, end.xz()) {
                    return Some(i);
                }
                start = end.xz();
            }
        }
        None
    }

    pub(crate) fn check_retained_paths(
        &self,
        bounds: crate::spatial::Bounds,
    ) -> Result<(), String> {
        let keep_clear = bounds.expanded(crate::routes::PATH_RADIUS);
        if self
            .retained_carrier(|a, b| keep_clear.cuts(a, b))
            .is_some()
        {
            return Err("building would block a carrier still on the old route".into());
        }
        Ok(())
    }

    /// Refuse a deck laid or taken up under a carrier still on its old route.
    pub(crate) fn check_decks<'d>(
        &self,
        decks: impl Iterator<Item = &'d crate::terrain::Deck>,
    ) -> Result<(), String> {
        for deck in decks {
            let meets = |a, b| deck.meets(a, b, crate::routes::PATH_RADIUS);
            if let Some(i) = self.retained_carrier(meets) {
                return Err(format!("wait for carrier {i} to clear the crossing"));
            }
        }
        Ok(())
    }

    pub(crate) fn check_gate(&self, gate: &crate::Site, reply: &mut RoadClosure) {
        if reply.stranded.is_empty()
            && let keep_clear = gate.padded(0.).expanded(crate::routes::PATH_RADIUS)
            && let Some(i) = self.retained_carrier(|a, b| keep_clear.cuts(a, b))
        {
            let index = self.agents[i].lane;
            let lane = &self.lanes[index];
            reply.stranded.push(Stranded {
                lane: Some(index),
                request: lane.delivery.as_ref().map(|d| d.request),
                returning: lane.returning,
                error: format!("wait for carrier {i} to clear the gate"),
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
        mut resolve: impl FnMut(&Leg, Option<&str>) -> Result<Arc<Leg>, String>,
    ) {
        let before = self
            .distance
            .as_ref()
            .map(|_| self.surface_distance().expect("tracked"));
        let mut first = 0;
        for (index, lane) in self.lanes.iter_mut().enumerate() {
            let end = first + usize::from(lane.flow.count);
            let people = &mut self.agents[first..end];
            let traversal = self.distance.as_ref().map(|l| l.current(index, lane));
            let result = if people.iter().any(|a| a.state == State::Blocked) {
                Err((
                    lane.returning,
                    "cannot migrate a physically blocked crew".into(),
                ))
            } else {
                lane.replan(&mut resolve)
            };
            match result {
                Ok(old) => lane.migrate_group(old, people, first, traversal, reply),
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
            first = end;
        }
        if !reply.stranded.is_empty() {
            return;
        }
        if let Some(board) = &mut self.supply {
            for (id, request) in board.requests.iter_mut().enumerate() {
                if let Err((returning, error)) = request.route.replan(&mut resolve) {
                    reply.stranded.push(Stranded {
                        lane: None,
                        request: Some(id),
                        returning,
                        error,
                        tickets: Vec::new(),
                    });
                }
            }
            if board.right_of_way {
                // Pending grants can be arbitrated again. Nobody already on
                // the street may be demoted to the queue to resolve a conflict.
                let mut first = 0;
                for (i, lane) in self.lanes.iter().enumerate() {
                    let end = first + usize::from(lane.flow.count);
                    if lane.active > lane.arrived
                        && lane.yield_to.is_none()
                        && let Some((j, _)) = self.lanes.iter().enumerate().find(|(j, other)| {
                            i != *j
                                && other.active > other.arrived
                                && other.yield_to.is_none()
                                && lane.conflicts(other)
                        })
                    {
                        reply.stranded.push(Stranded {
                            lane: Some(i),
                            request: lane.delivery.as_ref().map(|d| d.request),
                            returning: lane.returning,
                            error: format!("road closure conflicts with lane {j} right of way"),
                            tickets: self.custody.as_ref().expect("supply").tickets(first..end),
                        });
                    }
                    first = end;
                }
                priority::admit(&mut self.lanes, None);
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
                    error,
                    tickets: Vec::new(),
                });
            }
        }
        self.reserve_names();
        self.districts.partition(&self.lanes);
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
                priority::admit(&mut self.lanes, None);
            }
        }
    }
}
