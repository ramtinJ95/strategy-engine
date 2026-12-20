//! A closure changes admission, not pavement, access paths or saved geometry.
use crate::{Session, Snapshot, validate_id};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosureAction {
    Close,
    Open,
}

/// No live trial can be migrated yet, so all three lists are empty.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"road_closure"}}}]))]
pub struct RoadClosure {
    pub id: String,
    pub closed: bool,
    pub rerouted: [(); 0],
    pub past_fork: [(); 0],
    pub stranded: [(); 0],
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
        if self.trial.is_some() {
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
            (ClosureAction::Close, None) => self.closed_road = Some(id.clone()),
            (ClosureAction::Open, _) => self.closed_road = None,
        }
        Ok(RoadClosure {
            id,
            closed: self.closed_road.is_some(),
            rerouted: [],
            past_fork: [],
            stranded: [],
        })
    }
}
