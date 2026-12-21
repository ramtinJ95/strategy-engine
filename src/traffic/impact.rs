//! Compare each live leg with the same trip on a scratch layout. This is
//! geometry and custody information, not permission to change anyone's leg.
use super::{Leg, Motion, MotionStatus, Route, State, Traffic};
use crate::{CandidateEdit, Hit, Session, Snapshot, network::EPS};
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CandidateImpact {
    Evaluated { tick: u64, lanes: Vec<LaneImpact> },
    InvalidEdit { error: String },
}

#[derive(Debug, Serialize)]
pub struct LaneImpact {
    pub lane: usize,
    pub affected: bool,
    pub carried: usize,
    pub queued_units: usize,
    #[serde(flatten)]
    pub route: Comparison,
}

#[derive(Debug, Serialize)]
#[serde(tag = "route", rename_all = "snake_case")]
pub enum Comparison {
    Unchanged,
    Alternative {
        extra_m: f64,
        #[serde(flatten)]
        groups: Groups,
    },
    Blocked {
        hit: Hit,
        on_road: Residents,
    },
    NoConnection {
        error: String,
        on_road: Residents,
    },
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Groups {
    Fork {
        fork_m: f64,
        before_or_at: Residents,
        past: Residents,
    },
    Unsplit {
        on_road: Residents,
    },
}

#[derive(Debug, Default, Serialize)]
pub struct Residents {
    pub count: usize,
    pub ids: Vec<usize>,
}

impl Residents {
    fn add(&mut self, id: usize) {
        self.count += 1;
        if self.ids.len() < 256 {
            self.ids.push(id);
        }
    }
}

impl Traffic {
    pub(crate) fn candidate_impact(
        &self,
        session: &Session,
        edit: CandidateEdit,
    ) -> Result<CandidateImpact, String> {
        session.with_candidate(
            edit,
            |error| CandidateImpact::InvalidEdit { error },
            |scratch, closed| self.impact(scratch.snapshot_with(closed)),
        )
    }

    fn impact<'a>(&'a self, mut map: Snapshot<'a>) -> CandidateImpact {
        // Keep the original resident ranges, including gaps left by finished lanes.
        let mut work = arrayvec::ArrayVec::<_, { super::MAX_FLOWS }>::new();
        let mut offset = 0;
        for (index, lane) in self.lanes.iter().enumerate() {
            let first = offset;
            offset += usize::from(lane.flow.count);
            if lane.arrived != lane.active {
                let avoid = lane.detour.as_ref().map(|d| d.avoid.as_str());
                work.push((avoid, index, first..offset));
            }
        }

        // The closure is shared by the whole query. Only the avoided road
        // varies, so finish each filter before dropping its scratch graph.
        let reorder = !work.is_sorted_by_key(|w| w.0);
        if reorder {
            work.sort_unstable_by_key(|w| w.0);
        }
        let mut lanes = Vec::with_capacity(work.len());
        for (avoid, index, ids) in work {
            let lane = &self.lanes[index];
            if map.avoid_road != avoid {
                map.network.take();
                map.avoid_road = avoid;
            }
            // Endpoints and body are the same across a split. Solve once
            // and index the comparison rows by cohort, not by resident.
            let next = lane.leg.preview(&map);
            let mut add = |leg: &Leg| {
                let route = leg.compare(next.as_ref());
                let row = lanes.len();
                lanes.push(LaneImpact {
                    lane: index,
                    affected: !matches!(route, Comparison::Unchanged),
                    carried: 0,
                    queued_units: 0,
                    route,
                });
                row
            };
            let current = lane.has_current_group().then(|| add(&lane.leg));
            let tails: Vec<_> = lane
                .tails
                .iter()
                .map(|t| t.leg.as_deref().map(&mut add))
                .collect();
            for id in ids {
                let agent = &self.agents[id];
                if agent.state == State::Queued && !lane.returning && lane.flow.cargo.is_some() {
                    // Manifest.at_source can include future shuttle trips.
                    lanes[current.expect("queued group")].queued_units += 1;
                }
                if agent.position.is_some() {
                    let group = agent
                        .tail
                        .map_or(current, |i| tails[i])
                        .expect("on-road group");
                    let row = &mut lanes[group];
                    row.carried += usize::from(lane.carrying(agent));
                    let motion = &lane.leg_for(agent).forecast;
                    row.route
                        .on_road(id, motion.goal(agent.elapsed).min(motion.distance));
                }
            }
        }
        if reorder {
            // Stable: a split lane reports its current group before its retained legs.
            lanes.sort_by_key(|row| row.lane);
        }
        CandidateImpact::Evaluated {
            tick: self.tick,
            lanes,
        }
    }
}

impl Comparison {
    fn on_road(&mut self, id: usize, walked: f64) {
        match self {
            Self::Unchanged => {}
            Self::Alternative {
                groups:
                    Groups::Fork {
                        fork_m,
                        before_or_at,
                        past,
                    },
                ..
            } => {
                if walked <= *fork_m {
                    before_or_at.add(id);
                } else {
                    past.add(id);
                }
            }
            Self::Alternative {
                groups: Groups::Unsplit { on_road },
                ..
            }
            | Self::Blocked { on_road, .. }
            | Self::NoConnection { on_road, .. } => on_road.add(id),
        }
    }
}

impl Leg {
    fn preview(&self, map: &Snapshot<'_>) -> Result<Motion, String> {
        let current = &self.forecast;
        let [from, to] = current.between.clone().expect("building route");
        let route = Route::Between { from, to };
        Motion::forecast_on(
            map.world,
            route,
            current.speed,
            current.size.x,
            current.size.y,
            crate::motion::Between::Map(map),
        )
    }

    fn compare(&self, next: Result<&Motion, &String>) -> Comparison {
        let current = &self.forecast;
        let next = match next {
            Ok(next) => next,
            Err(error) => {
                return Comparison::NoConnection {
                    error: error.clone(),
                    on_road: Residents::default(),
                };
            }
        };
        let fork = self.divergence(next, false);
        let extra_m = next.distance - current.distance;
        let same_end = match (&current.status, &next.status) {
            (MotionStatus::Arrived, MotionStatus::Arrived) => true,
            (MotionStatus::Blocked { hit: a }, MotionStatus::Blocked { hit: b }) => {
                a.site == b.site && a.part == b.part && a.level == b.level
            }
            _ => false,
        };
        if same_end && fork.is_none() && extra_m.abs() <= EPS {
            return Comparison::Unchanged;
        }
        if let MotionStatus::Blocked { hit } = &next.status {
            return Comparison::Blocked {
                hit: hit.clone(),
                on_road: Residents::default(),
            };
        }
        let groups = match fork {
            Some(fork_m) if fork_m > 0. => Groups::Fork {
                fork_m,
                before_or_at: Residents::default(),
                past: Residents::default(),
            },
            _ => Groups::Unsplit {
                on_road: Residents::default(),
            },
        };
        Comparison::Alternative { extra_m, groups }
    }
}

impl Leg {
    // As in shares_prefix, compare at both sets of breakpoints in 3D arc
    // length. Merge them once per leg; a collinear cut is not a turn.
    // None means one path follows the other all the way to its endpoint.
    pub(super) fn divergence(&self, next: &Motion, include_levels: bool) -> Option<f64> {
        if self.forecast.points[0].distance(next.points[0]) > EPS {
            return Some(0.);
        }
        let limit = self.forecast.distance.min(next.distance);
        let mut old = 1;
        let mut previous = 0.;
        let mut start = 0.;
        for (i, pair) in next.points.windows(2).enumerate() {
            let end = start + pair[0].distance(pair[1]);
            while previous < end.min(limit) {
                let d = self.offsets[old].min(end).min(limit);
                let a = self
                    .forecast
                    .sample_leg(old, d, self.offsets[old - 1], self.offsets[old]);
                let b = next.sample_leg(i + 1, d, start, end);
                if a.distance(b) > EPS
                    || (include_levels && self.forecast.level_at(old, a) != next.level_at(i + 1, b))
                {
                    return Some(previous);
                }
                previous = d;
                if d == self.offsets[old] {
                    old += 1;
                }
            }
            start = end;
        }
        None
    }
}
