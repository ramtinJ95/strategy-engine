//! People who are on no crew, be they out on the ground or at home. They come
//! after every crew in the list, and walk by the same rules as someone off
//! the job.
use super::{
    ALONE, Agent, State, Traffic, TrafficStatus, priority,
    stand::{Member, Stand},
    walk::{Phase, Place, Walk, Ways, holds},
};
use crate::{
    Kind,
    motion::End,
    people::{Out, PersonId},
};
use glam::{DVec3, Vec3Swizzles};

pub(super) const TOO_MANY: &str = "there are too many people here already";

impl Agent {
    pub(super) fn loose(kind: Kind, walk: Option<Walk>) -> Self {
        Self {
            kind,
            lane: None,
            release: 0,
            state: State::Idle,
            position: None,
            level: None,
            wait_ticks: 0,
            arrived_at: None,
            task: None,
            elapsed: 0,
            next: 1,
            tail: None,
            // Nobody waits for them to come back to work.
            off: true,
            recall: None,
            walk: walk.map(Box::new),
            called: None,
            person: None,
            strike: None,
            ready: 0,
            fallen: None,
            moves: None,
            home: None,
            free: false,
        }
    }

    /// What their clothes are picked by: who they are, whatever work they
    /// have. A load trial walks nobody, and has them by the seat.
    pub(super) fn look(&self, seat: usize) -> usize {
        self.person.as_ref().map_or(seat, PersonId::look)
    }
}

impl Traffic {
    /// Put somebody on the ground at a place, or as near to it as there is
    /// room for them. Where they stand. Nobody knows who they are yet, see
    /// [`Traffic::introduce`].
    pub(crate) fn put(
        &mut self,
        kind: Kind,
        at: [f64; 2],
        ways: &mut impl Ways,
    ) -> Result<End, String> {
        // Everyone counts: nobody has the seat after the last one.
        let others = self.claims(self.agents.len());
        let end = ways.stop(kind, &Place::Ground(at), &others)?;
        self.seat_at(kind, end.clone(), ways)?;
        Ok(end)
    }

    fn seat_at(&mut self, kind: Kind, end: End, ways: &mut impl Ways) -> Result<(), String> {
        let board = self.supply.as_ref().ok_or("start a supply trial first")?;
        if !board.right_of_way {
            return Err("carriers do not give way to each other in this trial".into());
        }
        if self.agents.len() == super::MAX_AGENTS {
            return Err(TOO_MANY.into());
        }
        let at = ways.ground(end.spot().ok_or("they are indoors")?)?;
        let walk = Walk::standing(at, end, self.tick);
        self.agents.push(Agent::loose(kind, Some(walk)));
        self.recount();
        Ok(())
    }

    /// Somebody as they are once this delivery is over, on no crew. An order
    /// of their own outlasts it. Whatever else held them does not, and they go
    /// to their place from where they are.
    fn after(&self, seat: usize) -> Option<Agent> {
        let mut a = self.agents[seat].clone();
        if a.fallen.is_some() {
            (a.lane, a.task, a.release) = (None, None, 0);
        } else if a.lane.is_some() {
            a.person.as_ref()?;
            let at = a.at();
            let walk = match a.walk.take().filter(|w| w.phase != Phase::Pending) {
                Some(walk) => *walk,
                None => match at {
                    Some(_) => Walk::off_crew(&a, self.lanes[a.lane?].leg_for(&a), self.tick)?,
                    None => {
                        let site = self.inside(seat).ok()?.to_owned();
                        let line = &self.lanes[a.lane?].leg.forecast.points;
                        let door = match a.state {
                            State::Arrived => line.last(),
                            _ => line.first(),
                        };
                        let door = door.expect("a way has a start").xz();
                        *Agent::indoors(a.kind, site, door, self.tick).walk?
                    }
                },
            };
            let ordered = a.called.is_none() && (walk.to.is_some() || a.strike.is_some());
            a = Agent {
                walk: Some(Box::new(walk)),
                person: a.person,
                home: a.home,
                ready: a.ready,
                strike: a.strike.filter(|_| ordered),
                free: !ordered,
                ..Agent::loose(a.kind, None)
            };
        }
        // Work somebody was to build ends with the delivery.
        a.free |= self.builds_now(&a);
        Some(a)
    }

    /// Everyone as they are, for the trial after this one, if any of them is
    /// under way, stopped on it, struck just now or indoors anywhere but at
    /// home. A walk goes on as it is: the ground they gave each other on it is what keeps them
    /// from meeting where neither gets past. Whoever is free at home has a
    /// seat again anyway.
    pub(crate) fn going_on(&self) -> Option<Vec<Agent>> {
        let rests = |a: &Agent| a.free && a.home.as_deref().is_some_and(|h| a.house() == Some(h));
        let mut loose: Vec<_> = (0..self.agents.len())
            .filter_map(|seat| self.after(seat))
            .filter(|a| !rests(a))
            .collect();
        let stopped = |a: &Agent| {
            let walk = a.walk.as_ref();
            walk.is_some_and(|w| w.phase == Phase::Stands && matches!(w.goal, End::Here(_)))
        };
        let busy = |a: &Agent| {
            let goes = a.under_way() || stopped(a) || a.strikes();
            goes || a.ready > self.tick || a.house().is_some()
        };
        if !loose.iter().any(busy) {
            return None;
        }
        loose.sort_by_key(|a| a.walk.as_ref().map(|w| w.asked));
        for a in &mut loose {
            if let Some(walk) = &mut a.walk {
                // The clock starts anew. By seat they go in the same order.
                (walk.asked, walk.waits_for) = (0, None);
            }
            a.ready = a.ready.saturating_sub(self.tick);
            if let Some(strike) = &mut a.strike {
                strike.look = 0;
            }
        }
        Some(loose)
    }

    /// Everyone on no crew, from the trial before.
    pub(crate) fn take_over(
        &mut self,
        walkers: Vec<Agent>,
        ways: &mut impl Ways,
    ) -> Result<(), String> {
        if self.agents.len() + walkers.len() > super::MAX_AGENTS {
            return Err(TOO_MANY.into());
        }
        let first = self.agents.len();
        self.agents.extend(walkers);
        self.finds_room(first..self.agents.len(), ways);
        for seat in first..self.agents.len() {
            self.recall_load(seat);
        }
        self.recount();
        Ok(())
    }

    /// Somebody who was out before this trial, where they were, or as near to
    /// it as there is room by now.
    pub(crate) fn seat_again(
        &mut self,
        (person, kind): (PersonId, Kind),
        was: &Out,
        ways: &mut impl Ways,
    ) -> Result<(), String> {
        let end = if holds(kind, &was.at, ways) {
            was.at.clone()
        } else if let Some(at) = was.point() {
            let others = self.claims(self.agents.len());
            match ways.stop(kind, &Place::Ground(at.to_array()), &others) {
                // Whoever is free is in the way of nothing that came there.
                Err(why) if was.free => ways.off(kind, at, None, &others).ok_or(why)?,
                end => end?,
            }
        } else {
            // Nobody holds at home from one delivery to the next but as one
            // who goes on.
            return Ok(());
        };
        self.seat_at(kind, end, ways)?;
        self.introduce(person);
        let a = self.agents.last_mut().expect("seated");
        (a.called, a.free) = (was.called.clone().map(Box::new), was.free);
        if a.free
            && let Some(walk) = &mut a.walk
        {
            walk.to.clone_from(&was.to);
        }
        Ok(())
    }

    /// On their way again to where they were sent, once everyone has their
    /// place. Whoever has no way there any more stands and goes once one
    /// opens, as after an edit of the layout.
    pub(crate) fn resume(&mut self, person: &PersonId, to: Place, ways: &mut impl Ways) {
        let id = self.seat(person).expect("seated again");
        if self.send(id, to.clone(), ways).is_err() {
            let walk = self.agents[id].walk.as_mut().expect("on the ground");
            (walk.to, walk.barred) = (Some(to), true);
        }
    }

    /// Where someone is by now, for the trial after this one. None if they are
    /// free and indoors.
    pub(crate) fn out(&self, person: &PersonId) -> Option<Out> {
        let a = &self.after(self.seat(person)?)?;
        let called = a.called.as_deref().cloned();
        if let Some(fallen) = &a.fallen {
            let at = Out::at(End::Here(fallen.at.xz()));
            return Some(Out { called, ..at });
        }
        let walk = a.walk.as_deref()?;
        if a.rests_indoors() {
            return None;
        }
        let stands = walk.phase == Phase::Stands;
        let free = a.free;
        let at = match walk.phase {
            Phase::Stands => walk.goal.clone(),
            // About to come out of a door: outside it.
            Phase::Waits if walk.aside.is_none() => match &walk.from {
                End::Door(_) => End::Here(walk.door().xz()),
                from => from.clone(),
            },
            _ => End::Here(walk.position.expect("out on the ground").xz()),
        };
        let to = (walk.to.clone()).filter(|_| !stands || walk.barred || free);
        Some(Out {
            at,
            to,
            called,
            free,
        })
    }

    /// Take someone on no crew off the ground. Whoever waited for them looks
    /// again who is in their way.
    pub(crate) fn take_away(&mut self, id: usize) {
        debug_assert!(self.agents[id].lane.is_none() && self.hands_full(id).is_none());
        self.let_lie(id);
        if let Some(who) = self.agents.remove(id).person {
            self.vanish(&who);
        }
        for walk in self.agents.iter_mut().filter_map(|a| a.walk.as_mut()) {
            walk.waits_for = match walk.waits_for {
                Some(who) if who > id => Some(who - 1),
                who => who.filter(|&who| who != id),
            };
        }
        priority::admit(&mut self.lanes, &self.agents, None);
        self.recount();
    }

    /// Say who the last one put on the ground is.
    pub(crate) fn introduce(&mut self, person: PersonId) {
        let last = self.agents.last_mut().expect("somebody was put");
        debug_assert!(last.lane.is_none() && last.person.is_none());
        last.person = Some(person);
        self.follow_needs();
    }

    /// The list of people has changed its length.
    pub(super) fn recount(&mut self) {
        let n = self.agents.len();
        self.districts.resize(n);
        if let Some(custody) = &mut self.custody {
            custody.resize(n);
        }
        self.settle_roads();
        self.status = TrafficStatus::Running;
    }

    /// Where someone is seen, with their crew or on their own.
    pub(super) fn stands(&self, a: &Agent, member: Member<'_>) -> Option<Stand> {
        if let Some(fallen) = &a.fallen {
            return Some(fallen.stand());
        }
        match a.lane {
            Some(lane) => self.lanes[lane].stands(a, member),
            None => a.alone()?.stand(),
        }
    }

    /// How much room someone takes on the road.
    pub(super) fn takes(&self, a: &Agent) -> DVec3 {
        (a.lane).map_or(ALONE, |lane| self.lanes[lane].leg.forecast.size)
    }
}
