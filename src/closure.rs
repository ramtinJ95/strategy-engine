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
        RoadClosure::apply(
            self.trial.as_mut(),
            &mut self.closed_road,
            self.world.roads.contains_key(&id),
            id,
            action,
            |staged, next, reply| {
                let map = self.world.snapshot_with(next);
                staged.migrate(next, reply, |leg, avoid| {
                    if let Some(id) = avoid {
                        // Keep the shared base graph intact between independently diverted lanes.
                        let mut avoided = self.world.snapshot_with(next);
                        avoided.avoid_road = Some(id);
                        leg.replan(&avoided)
                    } else {
                        leg.replan(&map)
                    }
                });
            },
        )
    }
}

impl RoadClosure {
    // Both map owners stage the entire change against one tick. Only the
    // source of directed profiles differs: resident snapshot or baked pages.
    pub(crate) fn apply(
        trial: Option<&mut Trial>,
        closed: &mut Option<String>,
        known: bool,
        id: String,
        action: ClosureAction,
        migrate: impl FnOnce(&mut crate::traffic::Traffic, Option<&str>, &mut Self),
    ) -> Result<Self, String> {
        if matches!(trial, Some(Trial::Solo(_))) {
            return Err("cannot change road closure while a trial is present".into());
        }
        validate_id(&id)?;
        if !known {
            return Err(format!("unknown authored road {id}"));
        }
        match (action, closed.as_deref()) {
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
        if let Some(Trial::Traffic(live)) = trial {
            let mut staged = live.clone();
            migrate(&mut staged, next.as_deref(), &mut reply);
            if !reply.stranded.is_empty() {
                reply.closed = closed.is_some();
                reply.rerouted.clear();
                reply.past_fork.clear();
                return Ok(reply);
            }
            *live = staged;
        }
        *closed = next;
        Ok(reply)
    }
}
