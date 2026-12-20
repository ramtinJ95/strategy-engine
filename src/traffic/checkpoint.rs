//! Fixed, single-trip walking flows only. The ordered initializer is the
//! route table: recompile each lane once, never copy a route per resident.
use super::{MAX_AGENTS, State, Traffic, TrafficStatus};
use crate::journal::{Cursor, bounded_named};
use serde::{Deserialize, Serialize};

const FORMAT: u32 = 1;

// Compact JSON: 104 bytes of keys, punctuation, longest state and a row
// separator; six 20-digit integers; three finite f64s (24 bytes each);
// one unescaped ASCII level ID. The envelope includes three cursor integers.
const ROW_BYTES: usize = 104 + 6 * 20 + 3 * 24 + crate::MAX_ID_LEN;
const HEADER_BYTES: usize = 93 + 3 * 20;
pub(crate) const MAX_CHECKPOINT: usize =
    (HEADER_BYTES + MAX_AGENTS * ROW_BYTES).next_multiple_of(1 << 20);

#[cfg(test)]
mod tests;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Checkpoint {
    format: u32,
    cursor: Cursor,
    status: TrafficStatus,
    #[serde(deserialize_with = "walkers")]
    walkers: Vec<Walker>,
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
    level: Option<String>,
}

impl Checkpoint {
    pub(crate) fn capture(traffic: &Traffic, cursor: Cursor) -> Self {
        Self {
            format: FORMAT,
            cursor,
            status: traffic.status,
            walkers: traffic
                .agents
                .iter()
                .map(|a| Walker {
                    lane: a.lane,
                    release: a.release,
                    state: a.state,
                    position: a.position,
                    next: a.next,
                    elapsed: a.elapsed,
                    wait: a.wait_ticks,
                    arrived: a.arrived_at,
                    level: a.level.clone(),
                })
                .collect(),
        }
    }

    // Only the freshly initialized candidate may be partially overlaid.
    pub(crate) fn apply(self, t: &mut Traffic, target: Cursor) -> Result<(), String> {
        if self.format != FORMAT || self.cursor != target {
            return Err("wrong walking checkpoint format or cursor".into());
        }
        if self.walkers.len() != t.agents.len() {
            return Err("walking checkpoint resident count mismatch".into());
        }
        t.arrived = 0;
        let mut people = t.agents.iter_mut().zip(self.walkers).enumerate();
        for lane in &mut t.lanes {
            lane.arrived = 0;
            for (local, (id, (a, w))) in people
                .by_ref()
                .take(usize::from(lane.flow.count))
                .enumerate()
            {
                let invalid = || format!("invalid walking checkpoint at resident {id}");
                if w.lane != a.lane
                    || w.release != a.release
                    || w.elapsed > lane.leg.forecast.tick
                    || w.wait > target.tick
                    || w.arrived.is_some() != (w.state == State::Arrived)
                {
                    return Err(invalid());
                }
                let at = w.arrived.unwrap_or(target.tick);
                let motion = at.saturating_sub(a.release);
                if at > target.tick
                    || w.elapsed > motion
                    || (w.state != State::Blocked && w.wait != motion - w.elapsed)
                {
                    return Err(invalid());
                }
                let (position, next) = if w.state == State::Queued {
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
                        lane.arrived += 1;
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
                    } else {
                        (Some(point), next)
                    }
                };
                let level = position.and_then(|p| lane.leg.forecast.level_at(next, p));
                if w.position.is_some_and(|p| !p.is_finite())
                    || w.position != position
                    || w.next != next
                    || w.level.as_deref() != level
                {
                    return Err(invalid());
                }
                a.state = w.state;
                a.elapsed = w.elapsed;
                a.wait_ticks = w.wait;
                a.arrived_at = w.arrived;
                a.position = w.position;
                a.next = w.next;
                a.level = w.level;
            }
        }
        if self.status == TrafficStatus::Shortage
            || (self.status == TrafficStatus::Complete) != (t.arrived == t.agents.len())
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
