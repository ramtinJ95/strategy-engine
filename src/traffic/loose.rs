//! People who are out on the ground and on no crew. They come after every
//! crew in the list, and walk by the same rules as someone off the job.
use super::{
    ALONE, Agent, State, Traffic, TrafficStatus,
    stand::{Member, Stand},
    walk::{Place, Walk, Ways},
};
use crate::{Kind, people::PersonId};
use glam::DVec3;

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
    ) -> Result<DVec3, String> {
        let board = self.supply.as_ref().ok_or("start a supply trial first")?;
        if !board.right_of_way {
            return Err("carriers do not give way to each other in this trial".into());
        }
        if self.agents.len() == super::MAX_AGENTS {
            return Err("there are too many people here already".into());
        }
        // Everyone counts: nobody has the seat after the last one.
        let end = ways.stop(kind, &Place::Ground(at), &self.claims(self.agents.len()))?;
        let spot = end.spot().ok_or("there is no ground to stand on here")?;
        let at = ways.ground(spot)?;
        let walk = Walk::standing(at, end, self.tick);
        self.agents.push(Agent::loose(kind, walk));
        self.recount();
        Ok(at)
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
