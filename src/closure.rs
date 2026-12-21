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
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","enum":["road","road_closure"]}}}]))]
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
        // The physical forecast must see the same leaf pose as admission,
        // including on reopen. Publish neither if migration fails.
        let road = &self.world.roads[&reply.id];
        let mut changed = None;
        if self.world.sites.values().any(|s| s.admits(road)) {
            let world = changed.insert(self.world.clone());
            for site in world.sites.values_mut().filter(|s| s.admits(road)) {
                let y = site.model.bounds[0].y as f32;
                site.model =
                    std::sync::Arc::new(crate::geometry::Model::gatehouse(site, y, reply.closed));
            }
        }
        if let Some(Trial::Traffic(live)) = &mut self.trial {
            let mut staged = live.clone();
            let world = changed.as_ref().unwrap_or(&self.world);
            let map = world.snapshot_with(next.as_deref());
            staged.migrate(next.as_deref(), &mut reply, |leg, avoid| {
                if let Some(id) = avoid {
                    // Keep the shared base graph intact between independently diverted lanes.
                    let mut avoided = world.snapshot_with(next.as_deref());
                    avoided.avoid_road = Some(id);
                    leg.replan(&avoided)
                } else {
                    leg.replan(&map)
                }
            });
            if reply.closed {
                for site in world.sites.values().filter(|s| s.admits(road)) {
                    staged.check_gate(site, &mut reply);
                }
            }
            if !reply.accepted(self.closed_road.as_deref()) {
                return Ok(reply);
            }
            *live = staged;
        }
        self.closed_road = next;
        if let Some(world) = changed {
            self.world = world;
        }
        Ok(reply)
    }
}

impl RoadClosure {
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
    pub(crate) fn accepted(&mut self, previous: Option<&str>) -> bool {
        if self.stranded.is_empty() {
            return true;
        }
        self.closed = previous == Some(&self.id);
        self.rerouted.clear();
        self.past_fork.clear();
        false
    }
}
