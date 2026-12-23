//! People who are out on the ground and on no crew. They come after every
//! crew in the list, and walk by the same rules as someone off the job.
use super::{
    ALONE, Agent, State, Traffic, TrafficStatus, priority,
    stand::{Member, Stand},
    walk::{Claims, Phase, Place, Walk, Ways},
};
use crate::{
    Kind,
    motion::End,
    people::{Out, PersonId},
};
use glam::{DVec3, Vec3Swizzles};

impl Agent {
    fn loose(kind: Kind, walk: Walk) -> Self {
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
            walk: Some(Box::new(walk)),
            person: None,
        }
    }

    /// What their clothes are picked by: a crew's by the seat, and whoever is
    /// on their own keeps theirs whatever seat they have.
    pub(super) fn look(&self, seat: usize) -> usize {
        let own = self.person.as_ref().filter(|_| self.lane.is_none());
        own.map_or(seat, |id| id.number().into())
    }
}

/// The very spot someone stood on, if they still can.
fn same(kind: Kind, at: &End, others: &Claims, ways: &mut impl Ways) -> Option<End> {
    match at {
        End::Beside { road, side } => {
            ways.beside(kind, *road, (side - road).normalize_or_zero(), others)
        }
        End::At(p) => ways.stands(kind, *p).then(|| at.clone()),
        End::Here(_) | End::Door(_) => None,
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
            return Err("there are too many people here already".into());
        }
        let spot = Out {
            at: end.clone(),
            to: None,
        };
        let at = ways.ground(spot.point())?;
        let walk = Walk::standing(at, end, self.tick);
        self.agents.push(Agent::loose(kind, walk));
        self.recount();
        Ok(())
    }

    /// Somebody who was out before this trial, where they were, and on their
    /// way again to where they were sent. Whoever has no way there any more
    /// stands and goes once one opens, as after an edit of the layout.
    pub(crate) fn bring(
        &mut self,
        person: PersonId,
        kind: Kind,
        out: Out,
        ways: &mut impl Ways,
    ) -> Result<(), String> {
        let id = self.agents.len();
        // In the middle of a way they do not stand, they go on.
        if let (End::Here(_), Some(to)) = (&out.at, &out.to) {
            self.seat_at(kind, out.at.clone(), ways)?;
            if self.send(id, to.clone(), ways).is_ok() {
                self.introduce(person);
                return Ok(());
            }
            self.agents.pop();
        }
        let others = self.claims(id);
        let end = match same(kind, &out.at, &others, ways) {
            Some(end) => end,
            None => ways.stop(kind, &Place::Ground(out.point().to_array()), &others)?,
        };
        self.seat_at(kind, end, ways)?;
        self.introduce(person);
        if let Some(to) = out.to
            && self.send(id, to.clone(), ways).is_err()
        {
            let walk = self.agents[id].walk.as_mut().expect("on the ground");
            (walk.to, walk.barred) = (Some(to), true);
        }
        Ok(())
    }

    /// Where someone on no crew is by now, for the trial after this one.
    pub(crate) fn out(&self, person: &PersonId) -> Option<Out> {
        let a = &self.agents[self.seat(person)?];
        let walk = a.walk.as_deref().filter(|_| a.lane.is_none())?;
        let stands = walk.phase == Phase::Stands;
        let at = match walk.phase {
            Phase::Stands => walk.goal.clone(),
            Phase::Waits if walk.aside.is_none() => walk.from.clone(),
            _ => End::Here(walk.position.expect("out on the ground").xz()),
        };
        let to = (walk.to.clone()).filter(|_| !stands || walk.barred);
        Some(Out { at, to })
    }

    /// Take someone on no crew off the ground. Whoever waited for them looks
    /// again who is in their way.
    pub(crate) fn take_away(&mut self, id: usize) {
        debug_assert!(self.agents[id].lane.is_none());
        self.agents.remove(id);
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
    }

    /// The list of people has changed its length.
    fn recount(&mut self) {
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
