//! A closure changes admission, not pavement, access paths or saved geometry.
use crate::{
    Session, Snapshot, Trial,
    traffic::{Denied, custody::Ticket},
    validate_id,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosureAction {
    Close,
    Open,
}

/// One active leg; resident IDs retain their input order.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Carriers {
    pub lane: usize,
    pub returning: bool,
    pub ids: Vec<usize>,
}

/// A failed preflight. There may be no resident yet on a future request.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Stranded {
    pub lane: Option<usize>,
    pub request: Option<usize>,
    pub returning: bool,
    #[serde(serialize_with = "Denied::reply")]
    #[schemars(with = "String")]
    pub(crate) error: Denied,
    pub tickets: Vec<Ticket>,
}

/// A nonempty stranded list means nothing was committed, including closed.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","enum":["road","road_closure","gate_closure"]}}}]))]
pub struct RoadClosure {
    pub id: String,
    pub closed: bool,
    pub rerouted: Vec<Carriers>,
    pub past_fork: Vec<Carriers>,
    pub stranded: Vec<Stranded>,
}

impl Session {
    pub(super) fn snapshot(&self) -> Snapshot<'_> {
        self.world.snapshot_with(self.closed_road.as_deref())
    }

    pub(super) fn check_road_edit(&self, id: &str) -> Result<(), String> {
        if self.closed_road.as_deref() == Some(id) {
            return Err(format!("reopen road {id} before replacing or removing it"));
        }
        Ok(())
    }

    pub(super) fn road_closure(
        &mut self,
        id: String,
        action: ClosureAction,
    ) -> Result<RoadClosure, String> {
        let mut reply = RoadClosure::plan(
            self.trial.as_ref(),
            self.closed_road.as_deref(),
            self.world.roads.contains_key(&id),
            id,
            action,
        )?;
        let next = reply.closed.then(|| reply.id.clone());
        Self::migrate_layout(
            &self.world,
            &mut self.trial,
            next.as_deref(),
            None,
            &mut reply,
        );
        let previous = self.closed_road.as_ref() == Some(&reply.id);
        if reply.accepted(previous) {
            self.closed_road = next;
        }
        Ok(reply)
    }

    pub(super) fn gate_closure(
        &mut self,
        id: String,
        action: ClosureAction,
    ) -> Result<RoadClosure, String> {
        let gate = self
            .world
            .sites
            .get(&id)
            .filter(|s| s.gate())
            .ok_or_else(|| format!("unknown gate {id}"))?;
        let mut reply = RoadClosure::gate(self.trial.as_ref(), id, action, gate)?;
        let mut world = self.world.clone();
        let mut plan = gate.plan.clone();
        plan.set_gate_closed(reply.closed);
        let placed = world.assemble(&reply.id, plan);
        world.sites.insert(reply.id.clone(), placed);
        world.admit()?;
        let site = &world.sites[&reply.id];
        Self::migrate_layout(
            &world,
            &mut self.trial,
            self.closed_road.as_deref(),
            Some(site),
            &mut reply,
        );
        if reply.accepted(gate.gate_closed()) {
            self.world = world;
        }
        Ok(reply)
    }

    fn migrate_layout(
        world: &crate::World,
        trial: &mut Option<Trial>,
        closed: Option<&str>,
        gate: Option<&crate::Site>,
        reply: &mut RoadClosure,
    ) {
        let Some(Trial::Traffic(live)) = trial else {
            return;
        };
        let mut staged = live.clone();
        let map = world.snapshot_with(closed);
        let policy = world.route_policy(closed);
        staged.migrate(
            policy.as_deref(),
            reply,
            false,
            |leg: &crate::traffic::Leg, avoid: Option<&str>| {
                if let Some(id) = avoid {
                    let mut avoided = world.snapshot_with(closed);
                    avoided.avoid_road = Some(id);
                    leg.replan(&avoided)
                } else {
                    leg.replan(&map)
                }
            },
        );
        if let Some(gate) = gate.filter(|s| s.gate_closed()) {
            staged.check_gate(gate, reply);
        }
        if reply.stranded.is_empty() {
            *live = staged;
        }
    }
}

impl crate::World {
    // Surface accounting must distinguish routes through different gates
    // even when the road-closure overlay itself hasn't changed.
    pub(super) fn route_policy(&self, road: Option<&str>) -> Option<String> {
        let mut key = road.map(str::to_owned);
        for (id, _) in self.sites.iter().filter(|(_, s)| s.gate_closed()) {
            let text = key.get_or_insert_default();
            text.push('/');
            text.push_str(id);
        }
        key
    }
}

impl RoadClosure {
    pub(crate) fn gate(
        trial: Option<&Trial>,
        id: String,
        action: ClosureAction,
        gate: &crate::Site,
    ) -> Result<Self, String> {
        if matches!(trial, Some(Trial::Solo(_))) {
            return Err("clear the solo walk before changing a gate".into());
        }
        let closed = matches!(action, ClosureAction::Close);
        if gate.gate_closed() == closed {
            return Err(format!("gate {id} is already in that position"));
        }
        if closed && !gate.can_close() {
            return Err(format!("the leaves of gate {id} are off their hinges"));
        }
        Ok(Self::new(id, closed))
    }

    pub(crate) fn plan(
        trial: Option<&Trial>,
        closed: Option<&str>,
        known: bool,
        id: String,
        action: ClosureAction,
    ) -> Result<Self, String> {
        if matches!(trial, Some(Trial::Solo(_))) {
            return Err("cannot change road closure while a trial is present".into());
        }
        validate_id(&id)?;
        if !known {
            return Err(format!("unknown authored road {id}"));
        }
        match (action, closed) {
            (ClosureAction::Close, Some(current)) => {
                return Err(format!("road {current} is already closed"));
            }
            (ClosureAction::Open, current) if current != Some(&id) => {
                return Err(format!("road {id} is not closed"));
            }
            _ => {}
        }
        Ok(Self::new(id, matches!(action, ClosureAction::Close)))
    }

    pub(crate) fn new(id: String, closed: bool) -> Self {
        Self {
            id,
            closed,
            rerouted: Vec::new(),
            past_fork: Vec::new(),
            stranded: Vec::new(),
        }
    }

    // Only report movements that will actually commit.
    pub(crate) fn accepted(&mut self, previous: bool) -> bool {
        if self.stranded.is_empty() {
            return true;
        }
        self.closed = previous;
        self.rerouted.clear();
        self.past_fork.clear();
        false
    }
}
