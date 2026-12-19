//! A bounded traffic trial on an immutable layout. Sweep each route
//! against static geometry once. Walkers then share that route, not a
//! copy of its waypoints or a scan of every building on every tick.
use crate::{
    Motion, MotionStatus, Route, TICK_HZ, World,
    render::{MAX_WALKERS, Poses, Walker},
};
use glam::DVec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const SPEED: f64 = 2.;
const WIDTH: f64 = 0.6;
const HEIGHT: f64 = 1.8;
// Keep one tick of travel per body in reserve, including at a corner.
// Neither body can cross that margin between consecutive samples.
const RESERVE: f64 = 2. * SPEED / TICK_HZ as f64;

fn gap(width: f64) -> DVec3 {
    DVec3::new(width + RESERVE, HEIGHT + RESERVE, width + RESERVE)
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cargo {
    Crate,
}

/// One item per assigned carrier. Queued items stay at the origin and
/// stalled carriers keep their load. Only arrival credits a delivery.
#[derive(Clone, Debug, Serialize)]
pub struct Manifest {
    pub at_source: u16,
    pub carried: u16,
    pub delivered: u16,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Flow {
    pub from: String,
    pub to: String,
    pub count: u16,
    pub interval_ticks: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo: Option<Cargo>,
}

#[derive(Clone, Debug, Serialize)]
struct Lane {
    #[serde(flatten)]
    flow: Flow,
    forecast: Motion,
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest: Option<Manifest>,
    #[serde(skip)]
    offsets: Vec<f64>,
}

impl Lane {
    fn new(world: &World, flow: Flow) -> Result<Self, String> {
        let route = Route::Between {
            from: flow.from.clone(),
            to: flow.to.clone(),
        };
        // A rigid pack needs a wider turning envelope even at an open door.
        let width = match flow.cargo {
            Some(Cargo::Crate) => 0.8,
            None => WIDTH,
        };
        let forecast = Motion::forecast(world, route, SPEED, width, HEIGHT)?;
        let manifest = flow.cargo.map(|_| Manifest {
            at_source: flow.count,
            carried: 0,
            delivered: 0,
        });
        let mut offsets = vec![0.];
        for pair in forecast.points.windows(2) {
            offsets.push(offsets.last().unwrap() + pair[0].distance(pair[1]));
        }
        Ok(Self {
            manifest,
            flow,
            forecast,
            offsets,
        })
    }

    fn sample(&self, elapsed: u64) -> (DVec3, usize, State) {
        let distance = self.forecast.goal(elapsed).min(self.forecast.distance);
        let end = self
            .offsets
            .partition_point(|&d| d <= distance)
            .min(self.offsets.len() - 1);
        if elapsed >= self.forecast.tick {
            let state = match self.forecast.status {
                MotionStatus::Blocked { .. } => State::Blocked,
                MotionStatus::Arrived => State::Arrived,
                MotionStatus::Moving => unreachable!("terminal forecast"),
            };
            return (self.forecast.position, end, state);
        }
        let t = (distance - self.offsets[end - 1]) / (self.offsets[end] - self.offsets[end - 1]);
        let points = &self.forecast.points;
        (points[end - 1].lerp(points[end], t), end, State::Walking)
    }

    // At a tight turn the leader can briefly double back in X or Z.
    // Don't let its follower fill the space it needs to finish turning.
    // Reserve the swept bounds of the next second on this lane only.
    fn turn_space(&self, a: &Agent) -> Option<(DVec3, DVec3)> {
        let mut start = a.position?;
        let (mut lo, mut hi) = (start, start);
        let mut remaining =
            (self.forecast.distance - self.forecast.goal(a.elapsed)).clamp(0., SPEED);
        for &end in &self.forecast.points[a.next..] {
            if remaining <= 0. {
                break;
            }
            let length = start.distance(end);
            let tip = if length > remaining {
                start.lerp(end, remaining / length)
            } else {
                end
            };
            lo = lo.min(tip);
            hi = hi.max(tip);
            remaining -= length;
            start = end;
        }
        let clearance = gap(self.forecast.size.x);
        Some((lo - clearance, hi + clearance))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Queued,
    Walking,
    Waiting,
    Blocked,
    Arrived,
}

#[derive(Clone, Debug, Serialize)]
pub struct Agent {
    pub lane: usize,
    pub release: u64,
    pub state: State,
    pub position: Option<DVec3>,
    pub wait_ticks: u64,
    pub arrived_at: Option<u64>,
    #[serde(skip)]
    elapsed: u64,
    #[serde(skip)]
    next: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrafficStatus {
    Running,
    Complete,
    Stalled,
}

#[derive(Clone, Debug, Serialize)]
pub struct Traffic {
    pub tick: u64,
    pub status: TrafficStatus,
    pub arrived: usize,
    pub agents: Vec<Agent>,
    lanes: Vec<Lane>,
}

impl Traffic {
    pub(crate) fn start(world: &World, flows: Vec<Flow>) -> Result<Self, String> {
        if !(1..=16).contains(&flows.len())
            || flows
                .iter()
                .any(|f| f.count == 0 || !(1..=3600).contains(&f.interval_ticks))
            || flows.iter().map(|f| usize::from(f.count)).sum::<usize>() > MAX_WALKERS
        {
            return Err(format!(
                "traffic requires 1..16 flows, 1..{MAX_WALKERS} walkers total and intervals of 1..3600 ticks"
            ));
        }
        let mut lanes = Vec::new();
        let mut agents = Vec::new();
        for (lane, flow) in flows.into_iter().enumerate() {
            for i in 0..flow.count {
                agents.push(Agent {
                    lane,
                    release: u64::from(i) * u64::from(flow.interval_ticks),
                    state: State::Queued,
                    position: None,
                    wait_ticks: 0,
                    arrived_at: None,
                    elapsed: 0,
                    next: 1,
                });
            }
            lanes.push(Lane::new(world, flow)?);
        }
        let mut traffic = Self {
            tick: 0,
            status: TrafficStatus::Running,
            arrived: 0,
            lanes,
            agents,
        };
        traffic.update();
        Ok(traffic)
    }

    pub fn moving(&self) -> bool {
        self.status == TrafficStatus::Running
    }

    pub fn shipments(&self) -> impl Iterator<Item = (&Flow, &Manifest)> {
        self.lanes
            .iter()
            .filter_map(|l| Some((&l.flow, l.manifest.as_ref()?)))
    }

    pub(crate) fn advance(&mut self, ticks: u32) {
        for _ in 0..ticks {
            if !self.moving() {
                break;
            }
            self.tick += 1;
            self.update();
        }
    }

    fn update(&mut self) {
        let mut progress = false;
        // Array index is the stable tie breaker. Earlier bodies reserve
        // their new positions, later bodies still hold the previous ones.
        let mut occupied = [None; MAX_WALKERS];
        for (slot, a) in occupied.iter_mut().zip(&self.agents) {
            *slot = a.position.map(|p| (p, self.lanes[a.lane].forecast.size.x));
        }
        let occupied = &mut occupied[..self.agents.len()];
        let mut ahead: Option<(usize, DVec3, DVec3)> = None;
        let mut queued_lane = None;
        for (i, a) in self.agents.iter_mut().enumerate() {
            if matches!(a.state, State::Arrived | State::Blocked) {
                continue;
            }
            if queued_lane == Some(a.lane) {
                a.wait_ticks = self.tick.saturating_sub(a.release);
                continue;
            }
            if a.release > self.tick {
                progress = true; // a future release can still change this trial
                continue;
            }
            let elapsed = a.elapsed + u64::from(a.position.is_some());
            let lane = &mut self.lanes[a.lane];
            let width = lane.forecast.size.x;
            let (point, next, state) = lane.sample(elapsed);
            occupied[i] = None;
            let turn = ahead.is_some_and(|(lane, lo, hi)| {
                lane == a.lane && point.cmpgt(lo).all() && point.cmplt(hi).all()
            });
            if turn
                || occupied
                    .iter()
                    .flatten()
                    .any(|&(other, w)| (other - point).abs().cmplt(gap((width + w) * 0.5)).all())
            {
                if a.position.is_some() {
                    a.state = State::Waiting;
                } else {
                    // This entrance remains occupied; later departures
                    // cannot skip the person at the front of the queue.
                    queued_lane = Some(a.lane);
                }
            } else {
                progress = true;
                if let Some(load) = &mut lane.manifest {
                    if a.position.is_none() {
                        load.at_source -= 1;
                        load.carried += 1;
                    }
                    if state == State::Arrived {
                        load.carried -= 1;
                        load.delivered += 1;
                    }
                }
                a.elapsed = elapsed;
                a.next = next;
                a.state = state;
                if state == State::Arrived {
                    self.arrived += 1;
                    a.arrived_at = Some(self.tick);
                    a.position = None;
                } else {
                    a.position = Some(point);
                }
            }
            a.wait_ticks = self.tick - a.release - a.elapsed;
            occupied[i] = a.position.map(|p| (p, width));
            ahead = lane.turn_space(a).map(|(lo, hi)| (a.lane, lo, hi));
        }
        if self.arrived == self.agents.len() {
            self.status = TrafficStatus::Complete;
        } else if !progress {
            self.status = TrafficStatus::Stalled;
        }
    }

    pub fn first_blocker(&self) -> Option<&crate::Hit> {
        self.agents
            .iter()
            .find_map(|agent| match &self.lanes[agent.lane].forecast.status {
                MotionStatus::Blocked { hit } if agent.state == State::Blocked => Some(hit),
                _ => None,
            })
    }

    pub(crate) fn poses(&self, output: &mut Poses) {
        for a in &self.agents {
            let Some(p) = a.position else { continue };
            let lane = &self.lanes[a.lane];
            let trip = &lane.forecast;
            let pose = Walker::pose(
                p,
                DVec3::new(WIDTH, HEIGHT, WIDTH),
                trip.heading_at(a.next),
                trip.goal(a.elapsed),
                a.state == State::Walking,
            );
            output.push(pose, lane.flow.cargo.is_some());
        }
    }
}
