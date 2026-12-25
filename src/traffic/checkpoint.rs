//! Resident traffic and supply crews. The ordered initializer is the
//! route table: recompile each lane once, never copy a route per resident.
use super::MAX_BINS;
use super::{
    Leg, MAX_AGENTS, MAX_FLOWS, State, Traffic, TrafficStatus, Work, World, control::Detour,
    supply::checkpoint::Freight,
};
use crate::state::bounded_named;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de};

const FORMAT: u32 = 3;

// Compact JSON: 104 bytes of keys, punctuation, longest state and a row
// separator; six 20-digit integers; three finite f64s (24 bytes each);
// one unescaped ASCII level ID. The envelope includes three cursor integers.
const ROW_BYTES: usize = 104 + 6 * 20 + 3 * 24 + crate::MAX_ID_LEN;
const HEADER_BYTES: usize = 93 + 3 * 20 + r#","freight":null,"legs":[]"#.len();
// Include the avoided road and both endpoints on every leg, even with
// a full shuttle clock. Each array omits its final separator.
const LEG_BYTES: usize = 114 + 3 * crate::MAX_ID_LEN;
const TRAFFIC_BYTES: usize = HEADER_BYTES + MAX_AGENTS * ROW_BYTES + MAX_FLOWS * LEG_BYTES - 2;
// Round the optional freight extension separately; it replaces null.
const FREIGHT_BYTES: usize = Freight::MAX_BYTES - "null".len();
pub(crate) const MAX_CHECKPOINT: usize =
    TRAFFIC_BYTES.next_multiple_of(1 << 20) + FREIGHT_BYTES.next_multiple_of(1 << 20);
const _: () = assert!(MAX_CHECKPOINT <= crate::slot_store::MAX_CHECKPOINT_BYTES);

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub epoch: u64,
    pub tick: u64,
    pub last_applied_seq: usize,
}

crate::fingerprint::record!(Cursor: epoch, tick, last_applied_seq);

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Folds {
    #[serde(deserialize_with = "requests")]
    pub(crate) reordered: Vec<u32>,
    #[serde(deserialize_with = "bins")]
    pub(crate) restocked: Vec<u128>,
}

fn requests<'de, D: de::Deserializer<'de>>(d: D) -> Result<Vec<u32>, D::Error> {
    bounded_named::<_, _, MAX_FLOWS>(d, "reordered requests")
}

fn bins<'de, D: de::Deserializer<'de>>(d: D) -> Result<Vec<u128>, D::Error> {
    bounded_named::<_, _, MAX_BINS>(d, "restocked bins")
}

impl Folds {
    pub(crate) fn new(t: &Traffic) -> Self {
        t.supply.as_ref().map_or_else(Self::default, |b| Self {
            reordered: vec![0; b.requests.len()],
            restocked: vec![0; b.stock.len()],
        })
    }

    pub(crate) fn validate(&self, seq: usize) -> Result<(), String> {
        // Each external input consumes a distinct sequence number and
        // supplies at most u32::MAX units. This also bounds signed balances.
        let mut left = seq as u128;
        for units in self
            .reordered
            .iter()
            .map(|&n| u128::from(n))
            .chain(self.restocked.iter().copied())
        {
            left = left
                .checked_sub(units.div_ceil(u128::from(u32::MAX)))
                .ok_or("checkpoint folds exceed order count")?;
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Checkpoint {
    format: u32,
    cursor: Cursor,
    status: TrafficStatus,
    freight: Option<Freight>,
    #[serde(default, deserialize_with = "legs")]
    legs: Vec<LegState>,
    #[serde(deserialize_with = "walkers")]
    walkers: Vec<Walker>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LegState {
    held: bool,
    detour: Option<(CheckpointId, [CheckpointId; 2])>, // avoided road, original endpoints
    shuttle: Option<(u16, bool, u64)>,                 // trip, returning, start
    ready_at: u64,
}

#[derive(Clone, Serialize)]
struct CheckpointId(String);

impl<'de> Deserialize<'de> for CheckpointId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Id;
        impl serde::de::Visitor<'_> for Id {
            type Value = CheckpointId;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a string")
            }

            fn visit_str<E: serde::de::Error>(self, id: &str) -> Result<CheckpointId, E> {
                crate::validate_id(id).map_err(E::custom)?;
                Ok(CheckpointId(id.to_owned()))
            }
        }
        d.deserialize_str(Id)
    }
}

fn legs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<LegState>, D::Error> {
    bounded_named::<_, _, MAX_FLOWS>(d, "legs")
}

fn walkers<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Walker>, D::Error> {
    bounded_named::<_, _, MAX_AGENTS>(d, "walkers")
}

// Vector index is the stable slot. Cross-check the lane and release against
// the initializer, and position and waypoint against actual movement time.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Walker {
    lane: usize,
    release: u64,
    state: State,
    position: Option<glam::DVec3>,
    next: usize,
    elapsed: u64,
    wait: u64,
    arrived: Option<u64>,
    level: Option<CheckpointId>,
}

impl Checkpoint {
    pub(crate) fn capture(traffic: &Traffic, cursor: Cursor) -> Self {
        Self {
            format: FORMAT,
            cursor,
            status: traffic.status,
            freight: traffic
                .supply
                .as_ref()
                .map(|b| Freight::capture(traffic, b)),
            legs: traffic
                .lanes
                .iter()
                .map(|l| LegState {
                    held: l.held,
                    detour: l.detour.as_ref().map(|d| {
                        let route = &d.original.forecast.between;
                        (
                            CheckpointId(d.avoid.clone()),
                            route.clone().unwrap().map(CheckpointId),
                        )
                    }),
                    shuttle: (l.flow.trips > 1).then_some((l.trip, l.returning, l.started_at)),
                    ready_at: l.ready_at,
                })
                .collect(),
            walkers: traffic
                .agents
                .iter()
                .map(|a| Walker {
                    lane: a.lane.expect("a crew"),
                    release: a.release,
                    state: a.state,
                    position: a.position,
                    next: a.next,
                    elapsed: a.elapsed,
                    wait: a.wait_ticks,
                    arrived: a.arrived_at,
                    level: a.level.clone().map(CheckpointId),
                })
                .collect(),
        }
    }

    // Formats 1 and 2 predate holds, diversions, work and shuttle clocks.
    // Only a full legacy journal can prove the missing fields are defaults.
    pub(crate) fn validate_legacy(
        &mut self,
        initializer: &crate::Command,
        convoy: bool,
    ) -> Result<(), String> {
        if self.format == FORMAT {
            return Ok(());
        }
        let n = match (self.format, initializer) {
            (1 | 2, crate::Command::Traffic { flows })
                if self.cursor.tick > 0
                    && flows
                        .iter()
                        .all(|f| f.trips == 1 && f.cargo.is_none() && f.orders.is_empty()) =>
            {
                flows.len()
            }
            (2, crate::Command::Supply { plan }) => plan.crews.len(),
            _ => return Err(format!("unsupported checkpoint version {}", self.format)),
        };
        if convoy || !self.legs.is_empty() {
            return Err("invalid legacy checkpoint legs".into());
        }
        self.legs.resize_with(n, || LegState {
            held: false,
            detour: None,
            shuttle: None,
            ready_at: 0,
        });
        self.format = FORMAT;
        Ok(())
    }

    // Only the freshly initialized candidate may be partially overlaid.
    pub(crate) fn apply(
        self,
        t: &mut Traffic,
        world: &World,
        target: Cursor,
        folds: &Folds,
    ) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!("unsupported checkpoint version {}", self.format));
        }
        if self.cursor != target {
            return Err("wrong checkpoint cursor".into());
        }
        if t.supply.is_some() != self.freight.is_some() {
            return Err("checkpoint trial kind mismatch".into());
        }
        if self.walkers.len() != t.agents.len() {
            return Err("checkpoint resident count mismatch".into());
        }
        if self.legs.len() != t.lanes.len() {
            return Err("checkpoint lane count mismatch".into());
        }
        if let Some(freight) = self.freight {
            freight.apply(t, target.tick, folds)?;
        } else if !folds.reordered.is_empty() || !folds.restocked.is_empty() {
            return Err("unexpected walking checkpoint folds".into());
        }
        t.arrived = 0;
        let mut people = t.agents.iter_mut().zip(self.walkers).enumerate();
        for (lane, leg) in t.lanes.iter_mut().zip(self.legs) {
            if leg.shuttle.is_some() != (lane.flow.trips > 1) {
                return Err("checkpoint shuttle mismatch".into());
            }
            if let Some((trip, returning, start)) = leg.shuttle {
                let last = lane.flow.trips - u16::from(returning);
                if !(1..=last).contains(&trip) || start > target.tick {
                    return Err("invalid checkpoint trip".into());
                }
                lane.trip = trip;
                lane.started_at = start;
                lane.returning = returning;
                if returning {
                    std::mem::swap(&mut lane.leg, lane.reverse.as_mut().unwrap());
                }
            }
            lane.held = leg.held;
            if let Some((CheckpointId(avoid), endpoints)) = leg.detour {
                let endpoints = endpoints.map(|id| id.0);
                if lane.leg.forecast.between.as_ref() != Some(&endpoints) {
                    return Err("checkpoint original leg mismatch".into());
                }
                if !world.roads.contains_key(&avoid) {
                    return Err(format!("unknown authored road {avoid}"));
                }
                // Recompile the recorded route, not the turn order: the
                // convoy may already have passed the fork.
                let mut map = world.snapshot();
                map.avoid_road = Some(&avoid);
                let [from, to] = &endpoints;
                let next = Leg::between(&map, from, to, lane.leg.forecast.size.x)?;
                let original = std::mem::replace(&mut lane.leg, next);
                lane.detour = Some(Box::new(Detour { avoid, original }));
            }
            lane.arrived = 0;
            lane.ready_at = 0;
            let mut carried = 0;
            for (local, (id, (a, w))) in people
                .by_ref()
                .take(usize::from(lane.flow.count))
                .enumerate()
            {
                let invalid = || format!("invalid checkpoint at resident {id}");
                if leg.shuttle.is_some() {
                    a.release = lane.agent(w.lane, local).release;
                }
                if Some(w.lane) != a.lane
                    || (w.state == State::Idle) != (local >= usize::from(lane.active))
                    || w.release != a.release
                    || w.elapsed > lane.leg.forecast.tick
                    || w.wait > target.tick
                    || w.arrived.is_some() != (w.state == State::Arrived)
                {
                    return Err(invalid());
                }
                let at = w.arrived.unwrap_or(target.tick);
                let motion = if w.state == State::Idle {
                    0
                } else {
                    at.saturating_sub(a.release)
                };
                if at > target.tick
                    || w.elapsed > motion
                    || (w.state != State::Blocked && w.wait != motion - w.elapsed)
                {
                    return Err(invalid());
                }
                let (position, next) = if matches!(w.state, State::Queued | State::Idle) {
                    if w.elapsed != 0 {
                        return Err(invalid());
                    }
                    (None, 1)
                } else {
                    let (point, next, state) = lane.leg.sample(w.elapsed);
                    if at < a.release
                        || !(state == w.state
                            || (state == State::Walking && w.state == State::Waiting))
                    {
                        return Err(invalid());
                    }
                    if state == State::Arrived {
                        lane.arrive(a, at);
                        t.arrived += 1;
                        // Arrival returns the last occupied level's buffer to
                        // this slot, not the level beyond the final step.
                        if w.elapsed > 0 && !lane.level_names.is_empty() {
                            let (p, i, _) = lane.leg.sample(w.elapsed - 1);
                            if let Some(name) = lane.leg.forecast.level_at(i, p) {
                                name.clone_into(&mut lane.level_names[local]);
                            }
                        }
                        (None, next)
                    } else if let Some(d) = &lane.detour
                        && w.position != Some(point)
                        && w.position == Some(d.original.sample(w.elapsed).0)
                    {
                        // Avoid preserves the exact pre-fork position even
                        // when new collinear cuts change interpolation.
                        (w.position, next)
                    } else {
                        (Some(point), next)
                    }
                };
                let level = position.and_then(|p| lane.leg.forecast.level_at(next, p));
                if w.position.is_some_and(|p| !p.is_finite())
                    || w.position != position
                    || w.next != next
                    || w.level.as_ref().map(|id| id.0.as_str()) != level
                {
                    return Err(invalid());
                }
                a.state = w.state;
                a.elapsed = w.elapsed;
                a.wait_ticks = w.wait;
                a.arrived_at = w.arrived;
                a.position = w.position;
                carried += u32::from(!lane.returning && position.is_some());
                a.next = w.next;
                a.level = w.level.map(|id| id.0);
            }
            if lane.ready_at != leg.ready_at {
                return Err("checkpoint ready_at mismatch".into());
            }
            if t.supply.is_some() {
                lane.restore_manifest(carried)?;
            } else if let Some(load) = &mut lane.manifest {
                let n = u32::from(lane.flow.count);
                load.carried = carried;
                let credited = if lane.returning {
                    lane.active
                } else {
                    lane.arrived
                };
                load.delivered = n * u32::from(lane.trip - 1) + u32::from(credited);
                load.at_source = n * u32::from(lane.flow.trips) - load.delivered - carried;
            }
        }
        if t.work.is_some() {
            t.work = Some(Work::step(&mut t.agents, &t.lanes, target.tick, false).0);
        }
        let complete = t.arrived == t.agents.len()
            && !t.lanes.iter().any(|l| l.needs_turn())
            && t.work.is_none_or(|w| w.finished == w.assigned);
        if t.supply.is_none()
            && (self.status == TrafficStatus::Shortage
                || (self.status == TrafficStatus::Complete) != complete)
        {
            return Err("invalid walking checkpoint status".into());
        }
        t.status = self.status;
        t.tick = target.tick;
        t.districts.partition(&t.lanes);
        // Decoded level strings don't carry the capacity for a later stair.
        t.reserve_names();
        Ok(())
    }
}
