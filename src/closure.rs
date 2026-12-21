//! A closure changes admission, not pavement, access paths or saved geometry.
use crate::{Session, Snapshot, Trial, traffic::custody::Ticket, validate_id};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosureAction {
    Close,
    Open,
}

/// One active leg; resident IDs retain their input order.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Carriers {
    pub lane: usize,
    pub returning: bool,
    pub ids: Vec<usize>,
}

/// A failed preflight. There may be no resident yet on a future request.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Stranded {
    pub lane: Option<usize>,
    pub request: Option<usize>,
    pub returning: bool,
    pub error: String,
    pub tickets: Vec<Ticket>,
}

/// A nonempty stranded list means nothing was committed, including closed.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"road_closure"}}}]))]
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
        if matches!(self.trial, Some(Trial::Solo(_))) {
            return Err("cannot change road closure while a trial is present".into());
        }
        validate_id(&id)?;
        if !self.world.roads.contains_key(&id) {
            return Err(format!("unknown authored road {id}"));
        }
        match (action, self.closed_road.as_deref()) {
            (ClosureAction::Close, Some(current)) => {
                return Err(format!("road {current} is already closed"));
            }
            (ClosureAction::Open, current) if current != Some(&id) => {
                return Err(format!("road {id} is not closed"));
            }
            _ => {}
        }
        let next = matches!(action, ClosureAction::Close).then(|| id.clone());
        let mut reply = RoadClosure {
            id,
            closed: next.is_some(),
            rerouted: Vec::new(),
            past_fork: Vec::new(),
            stranded: Vec::new(),
        };
        if let Some(Trial::Traffic(live)) = &mut self.trial {
            let mut staged = live.clone();
            staged.migrate(self.world.snapshot_with(next.as_deref()), &mut reply);
            if !reply.stranded.is_empty() {
                reply.closed = self.closed_road.is_some();
                reply.rerouted.clear();
                reply.past_fork.clear();
                return Ok(reply);
            }
            *live = staged;
        }
        self.closed_road = next;
        Ok(reply)
    }
}
