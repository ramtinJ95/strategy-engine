//! A bounded traffic trial on an immutable layout. Sweep each route
//! against static geometry once. Walkers then share that route, not a
//! copy of its waypoints or a scan of every building on every tick.
#[cfg(test)]
pub(crate) mod allocations;
pub(crate) mod build;
pub(crate) mod checkpoint;
mod control;
mod denied;
#[cfg(feature = "viewer")]
mod survey;
pub use control::Control;
pub mod custody;
mod distance;
pub use distance::{CellDistance, SurfaceDistance};
pub(crate) mod employ;
mod fingerprint;
pub mod group;
pub mod haul;
pub mod impact;
mod loose;
mod migration;
mod place;
mod priority;
pub(crate) mod recall;
pub(crate) mod round;
mod sound;
mod space;
mod stand;
pub mod still;
pub mod strike;
use stand::Member;
mod supply;
pub mod walk;
pub(crate) use crate::script::Dispatcher;
pub(crate) use denied::Denied;
#[cfg(feature = "luau-dispatch")]
pub(crate) use supply::Job;
pub use supply::{
    Amount, Batch, Crew, Demand, Need, Process, Schedule, Serves, Station, Stock, Supply,
    SupplyPlan, SupplyTotals, Use,
};
pub(crate) use supply::{Bound, MAX_BINS, Reason, Refusal, SupplyMap};
pub(crate) use supply::{join, needs, plan};
pub use walk::Doing;
#[cfg(feature = "viewer")]
pub(crate) use {supply::Does, survey::Uses};
mod work;
use crate::{
    Kind, Motion, MotionStatus, Route, TICK_HZ, World,
    kit::vehicles::VEHICLES,
    people::{At, PersonId},
    render::{Frame, Load, Rigid, Walker},
    state::state,
};
use glam::{DVec2, DVec3, Vec3Swizzles};
pub(crate) use migration::Kept;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use space::Districts;
use std::sync::Arc;
pub use work::{Assignment, Order, Phase, Resident, Work};

pub const MAX_AGENTS: usize = 16_384;
pub const MAX_FLOWS: usize = 256;
pub(crate) const SPEED: f64 = 2.;
pub(crate) use crate::basis::{BODY, HEIGHT, LOADED_WIDTH, WIDTH};
/// The room someone who is on no crew takes: as much as one with a load.
pub(crate) const ALONE: DVec3 = DVec3::new(LOADED_WIDTH, HEIGHT, LOADED_WIDTH);
// Keep one tick of travel per body in reserve, including at a corner.
// Neither body can cross that margin between consecutive samples.
const RESERVE: f64 = 2. * SPEED / TICK_HZ as f64;
/// How far from the middle of whoever fell their load lies.
const DROPPED: f64 = 0.75;
/// The road a walker covers in the next second. Whoever follows keeps out of
/// it at a turn, so round one a crew is at least this far apart.
const TURN_ROOM: f64 = SPEED;

/// Every body width traffic sends along a leg of this ribbon: a carrier
/// and a loaded carrier wherever carriers walk, and the vehicle the ribbon
/// admits. Admission probes every leg with each of them: whether a deck
/// carries a footprint is not monotone in its width, so no one body
/// stands in for the others.
pub(crate) use crate::kit::vehicles::bodies;

fn gap(size: DVec3) -> DVec3 {
    size + RESERVE
}

/// How far back along a road the rest of a crew can matter to its front.
const LOOK: f64 = 16.;

/// Whether a crew can walk this ground line in file, as far as the part of
/// it between two stations goes. Where a line turns back on itself the front
/// comes up against those still on the way in, and none of them can move.
pub(crate) fn passes_crew(line: &[DVec2], [from, to]: [f64; 2]) -> bool {
    const STEP: f64 = 0.1;
    let body = bodies(crate::routes::Ribbon::Graded).fold(0., f64::max);
    let mut at = Vec::new();
    let mut start = 0.;
    for p in line.windows(2) {
        let length = p[0].distance(p[1]);
        while at.len() as f64 * STEP < start + length {
            let along = at.len() as f64 * STEP - start;
            at.push(p[0].lerp(p[1], along / length));
        }
        start += length;
    }
    let station = |s: f64| (s.max(0.) / STEP) as usize;
    (station(from)..at.len().min(station(to + LOOK) + 1)).all(|front| {
        let Some(nearest) = front.checked_sub(station(TURN_ROOM)) else {
            return true;
        };
        (front.saturating_sub(station(LOOK))..=nearest.min(station(to)))
            .all(|back| (at[front] - at[back]).abs().max_element() >= body)
    })
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cargo {
    Crate,
}

/// One item per assigned carrier per trip. Queued items stay at the origin and
/// stalled carriers keep their load. Only arrival credits a delivery.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Default, Serialize)]
pub struct Manifest {
    pub at_source: u32,
    pub carried: u32,
    pub delivered: u32,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Flow {
    pub from: String,
    pub to: String,
    pub count: u16,
    pub interval_ticks: u32,
    /// Number of outbound trips per person. Return empty between trips.
    #[serde(default = "one_trip")]
    #[schemars(range(min = 1, max = 256))]
    pub trips: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo: Option<Cargo>,
    /// Repeat this pattern in departure order; omit for travel only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orders: Vec<Order>,
}

fn one_trip() -> u16 {
    1
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
struct Lane {
    #[serde(flatten)]
    flow: Flow,
    #[serde(flatten, serialize_with = "Leg::serialize")]
    leg: Arc<Leg>,
    #[serde(skip)]
    reverse: Option<Arc<Leg>>,
    // One entry per retained cohort, never an extra public lane or agent.
    #[serde(skip)]
    tails: Vec<migration::Tail>,
    // On layered maps each resident lends its buffer to Agent::level
    // from departure until arrival, including stair transitions.
    #[serde(skip)]
    level_names: Vec<String>,
    // A depot can send a partial crew. The unused slots keep their IDs.
    active: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<supply::Delivery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    yield_to: Option<usize>,
    /// Someone walking alone whom they let through first.
    #[serde(skip_serializing_if = "Option::is_none")]
    yield_walker: Option<usize>,
    held: bool,
    /// An edit left no way from their door. Nobody sets out until one opens.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    barred: bool,
    /// While it has places that nobody had yet: when it looks again for
    /// somebody free.
    #[serde(skip)]
    hires: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detour: Option<Box<control::Detour>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest: Option<Manifest>,
    trip: u16,
    returning: bool,
    started_at: u64,
    arrived: u16,
    #[serde(skip)]
    ready_at: u64,
}

state!(plain Cargo, Flow, State, TrafficStatus);
state!(Manifest { kept: at_source, carried, delivered; });
state!(Lane {
    kept: flow, leg, reverse, tails, active, delivery, yield_to, yield_walker, held, detour,
        manifest, trip, returning, started_at, arrived, ready_at, barred = false,
        hires = None;
    made: level_names = Vec::new();
});

pub(crate) fn loaded_approach<'a>(
    read: impl crate::motion::Reads<'a>,
    id: &str,
) -> Result<Motion, String> {
    Motion::forecast_on(
        read,
        Route::Path(id.into()),
        SPEED,
        LOADED_WIDTH,
        HEIGHT,
        crate::motion::Between::Read,
    )
}

impl Lane {
    fn carrying(&self, agent: &Agent) -> bool {
        self.flow.cargo.is_some() && !self.returning && agent.position.is_some()
    }

    fn compile(
        flow: Flow,
        mut between: impl FnMut(&str, &str, f64) -> Result<Arc<Leg>, String>,
    ) -> Result<Self, String> {
        let width = if flow.cargo.is_some() {
            LOADED_WIDTH
        } else {
            WIDTH
        };
        let leg = between(&flow.from, &flow.to, width)?;
        let reverse = (flow.trips > 1)
            .then(|| between(&flow.to, &flow.from, WIDTH))
            .transpose()?;
        Ok(Self::on(flow, leg, reverse))
    }

    fn on(flow: Flow, leg: Arc<Leg>, reverse: Option<Arc<Leg>>) -> Self {
        let manifest = flow.cargo.map(|_| Manifest {
            at_source: u32::from(flow.count) * u32::from(flow.trips),
            carried: 0,
            delivered: 0,
        });
        Self {
            active: flow.count,
            delivery: None,
            yield_to: None,
            yield_walker: None,
            flow,
            level_names: Vec::new(),
            leg,
            reverse,
            tails: Vec::new(),
            held: false,
            barred: false,
            hires: None,
            detour: None,
            manifest,
            trip: 1,
            returning: false,
            started_at: 0,
            arrived: 0,
            ready_at: 0,
        }
    }

    /// People whose work is at a building, and who carry nothing from it.
    fn staying(doorstep: Arc<Leg>, count: u16) -> Self {
        let (site, ..) = doorstep.endpoints();
        let flow = Flow {
            from: site.into(),
            to: site.into(),
            count,
            interval_ticks: 30,
            trips: 1,
            cargo: None,
            orders: Vec::new(),
        };
        Self {
            active: 0,
            ..Self::on(flow, doorstep, None)
        }
    }

    /// Whether its people work at a building and never leave with a load.
    pub(crate) fn stays(&self) -> bool {
        self.flow.from == self.flow.to
    }

    fn agent(&self, lane: usize, i: usize) -> Agent {
        let task =
            (!self.flow.orders.is_empty()).then(|| Assignment::new(i % self.flow.orders.len()));
        let preparation = if self.returning {
            0
        } else {
            task.as_ref()
                .map_or(0, |t| u64::from(self.flow.orders[t.order].prepare_ticks))
        };
        Agent {
            kind: Kind::default(),
            lane: Some(lane),
            release: self.started_at
                + preparation.max(i as u64 * u64::from(self.flow.interval_ticks)),
            task,
            state: if i < usize::from(self.active) {
                State::Queued
            } else {
                State::Idle
            },
            position: None,
            level: None,
            wait_ticks: 0,
            arrived_at: None,
            elapsed: 0,
            next: 1,
            tail: None,
            off: false,
            recall: None,
            walk: None,
            called: None,
            person: None,
            strike: None,
            ready: 0,
            fallen: None,
            moves: None,
            home: None,
            free: false,
        }
    }

    fn needs_turn(&self) -> bool {
        self.trip < self.flow.trips
    }

    // One single-file road cannot safely reverse while the tail is still
    // outbound. Only this flow waits for its last worker, not the town.
    fn turn(&mut self, agents: &mut [Agent], tick: u64, distance: &mut Option<distance::Ledger>) {
        // Supply may already have cleared active. Arrived still belongs to
        // the route we actually walked, including any diversion.
        if let Some(ledger) = distance {
            ledger.retire(agents[0].lane.expect("a crew"), self);
        }
        self.tails.clear();
        if let Some(detour) = self.detour.take() {
            self.leg = detour.original;
        }
        let other = self
            .reverse
            .as_mut()
            .expect("repeated flow has a return route");
        std::mem::swap(&mut self.leg, other);
        if self.returning && self.delivery.is_none() {
            self.trip += 1;
        }
        self.returning = !self.returning;
        // A pre-pickup release can leave a hole in the outbound roster.
        // Only the residents who reached the destination walk back.
        self.start_leg(agents, tick, self.returning && self.delivery.is_some());
    }

    fn restart(&mut self, agents: &mut [Agent], tick: u64) {
        self.start_leg(agents, tick, false);
    }

    fn start_leg(&mut self, agents: &mut [Agent], tick: u64, keep_roster: bool) {
        (self.yield_to, self.yield_walker) = (None, None);
        self.started_at = tick;
        self.arrived = 0;
        self.ready_at = 0;
        let mut set_off = 0;
        for (i, a) in agents.iter_mut().enumerate() {
            // Whoever is off the job or away holds nobody up.
            let place = if keep_roster {
                i
            } else if a.away() {
                usize::from(self.active)
            } else {
                set_off += 1;
                set_off - 1
            };
            let template = self.agent(a.lane.expect("a crew"), place);
            let state = if keep_roster {
                if a.state == State::Arrived {
                    State::Queued
                } else {
                    State::Idle
                }
            } else {
                template.state
            };
            a.reset_for_leg(template.release, template.task, state);
        }
    }

    /// Remove an agent from an active trip mid-way (recall arrival or fall).
    /// Returns whether disbanding an empty lane rerouted it.
    fn leave_slot(&mut self, slot: usize, a: &mut Agent, drop_carried: bool, tick: u64) -> bool {
        (a.state, a.wait_ticks) = (State::Idle, 0);
        if let Some(name) = a.level.take() {
            self.level_names[slot] = name;
        }
        if let Some(tail) = a.tail.take() {
            self.tails[tail].remaining -= 1;
            self.tails[tail].count -= 1;
        }
        self.active -= 1;
        if drop_carried {
            self.manifest.as_mut().expect("load").carried -= 1;
            if self.active == 0 {
                self.tails.clear();
                return self.disband(tick);
            }
        }
        false
    }

    fn arrive(&mut self, a: &Agent, tick: u64) {
        self.arrived += 1;
        if let Some(slot) = a.tail {
            self.tails[slot].remaining -= 1;
        }
        if !self.returning
            && let Some(task) = &a.task
        {
            let order = &self.flow.orders[task.order];
            let finish = tick + u64::from(order.unit_ticks) * u64::from(order.units);
            self.ready_at = self.ready_at.max(finish);
        }
    }
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Leg {
    forecast: Motion,
    #[serde(skip)]
    bounds: (DVec3, DVec3),
    #[serde(skip)]
    corridor: space::Corridor,
    #[serde(skip)]
    offsets: Vec<f64>,
    #[serde(skip)]
    trails: Vec<Trail>,
    #[serde(skip)]
    course: round::Course,
    /// The edit that took it off the roads, by what that was made to.
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
}

// An older layout's leg is not on any road of this one, so its line is kept.
state!(Leg {
    kept: forecast, cause = None;
    made: bounds, corridor, offsets, trails, course
        by Leg::along(forecast).map(|leg| Leg { cause, ..leg });
});

// A towed axle is pulled by a rigid bar: each step it moves straight
// toward the grip until it is the hitch away again, so it cuts corners
// and never closes on the puller. It is hitched where its road starts,
// straight behind the puller, and its path is a function of the route
// alone, integrated by `tow_along`.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
struct Trail {
    vehicle: usize,
    hitch: f64,
    reach: f32,
    // How far along the route behind its puller the next of a crew walks
    // clear of the body, and how many of a crew its bed carries for.
    clear: f64,
    most: usize,
    // The puller distances where this vehicle's road starts and ends, and
    // where the trip does.
    span: (f64, f64),
    arrive: f64,
    // The puller's path on this stretch, and the distance walked to each
    // of its points.
    path: Vec<DVec3>,
    starts: Vec<f64>,
    // Puller distance and where the integration stood there.
    samples: Vec<(f64, Pull)>,
}

// Where the integration of a towed axle stands: the step last taken on a
// leg of the puller's path, the axle and the distance it rolled so far.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pull {
    leg: u32,
    step: u32,
    axle: DVec3,
    rolled: f64,
}

// The rigid bar: the axle moves straight toward the grip until it is the
// hitch away again. Rolling is signed along the body: backing up turns the
// wheels back. Returns the new axle and the distance rolled.
fn tow(grip: DVec3, axle: DVec3, hitch: f64) -> (DVec3, f64) {
    let next = grip - (grip - axle).normalize() * hitch;
    let forward = (grip - next) / hitch;
    (next, (next - axle).dot(forward))
}

/// How far the puller walks between two steps of a towed axle.
const TOW_STEP: f64 = 0.05;
/// How far apart a trail keeps where its integration stood: every quarter
/// metre of the puller's distance and every knot.
const TRAIL_SAMPLE: f64 = 0.25;

/// The one integration of a towed axle. From `at`, the puller walks on
/// along `path` (`starts` are the distances to its points) in steps of at
/// most `TOW_STEP` with fixed boundaries on each leg, while the next step
/// ends no farther than `until`. `visit(distance, knot, at)` sees every
/// step and whether it ends on a knot. Returns where it stopped.
fn tow_along(
    path: &[DVec3],
    starts: &[f64],
    hitch: f64,
    mut at: Pull,
    until: f64,
    mut visit: impl FnMut(f64, bool, Pull),
) -> Pull {
    while (at.leg as usize) + 1 < path.len() {
        let j = at.leg as usize;
        let (a, b) = (path[j], path[j + 1]);
        let length = a.distance(b);
        let steps = (length / TOW_STEP).ceil().max(1.);
        if f64::from(at.step) >= steps {
            at = Pull {
                leg: at.leg + 1,
                step: 0,
                ..at
            };
            continue;
        }
        let t = f64::from(at.step + 1) / steps;
        let distance = starts[j] + length * t;
        if distance > until {
            break;
        }
        let (axle, roll) = tow(a.lerp(b, t), at.axle, hitch);
        at = Pull {
            step: at.step + 1,
            axle,
            rolled: at.rolled + roll,
            ..at
        };
        visit(distance, f64::from(at.step) >= steps, at);
    }
    at
}

impl Trail {
    // Returns the axle's signed rolled distance and its position: the same
    // integration resumed from the last kept step, then the partial pull
    // to the puller's actual grip.
    fn at(&self, travelled: f64, grip: DVec3) -> (f64, DVec3) {
        let k = self.samples.partition_point(|s| s.0 <= travelled).max(1) - 1;
        let until = travelled - self.span.0;
        let at = tow_along(
            &self.path,
            &self.starts,
            self.hitch,
            self.samples[k].1,
            until,
            |_, _, _| {},
        );
        let (axle, roll) = tow(grip, at.axle, self.hitch);
        (at.rolled + roll, axle)
    }

    fn covers(&self, at: f64) -> bool {
        (self.span.0..=self.span.1).contains(&at)
    }

    // How far the `member`th of a crew, counted in departure order, walks
    // behind its own place when drawn at `at`. Each bed fills before the
    // next vehicle forms: its first member pulls, the rest walk in line
    // behind it, since a road this narrow has no room beside a vehicle.
    // The simulation keeps members at least `spacing` apart, so behind each
    // puller the crew drops back by what this road's clearance needs beyond
    // that. Nobody ever walks backwards, no two members close in on each
    // other, and the shift is gone by the end of the trip.
    fn shift(&self, member: usize, spacing: f64, at: f64) -> f64 {
        let step = (self.clear - spacing).max(0.);
        let back = |i| self.back(i, spacing);
        if back(member) == 0. {
            return 0.;
        }
        // The whole shift eases in before the road, each member a spacing
        // earlier than the one ahead, and is whole a clearance before it.
        let whole = self.span.0 - self.clear - member as f64 * spacing;
        let ease = back(member) * (1. + (at - whole) / (2. * back(member))).clamp(0., 1.);
        // It eases out one vehicle at a time from the front: what keeps a
        // member clear of a vehicle goes once, in the crew's formation, that
        // vehicle's puller has left the road. Each takes as long as the
        // formation's step from puller to puller, and all have gone by the
        // destination.
        let pitch = self.clear + (self.most - 1) as f64 * spacing;
        let out: f64 = (0..member)
            .step_by(self.most)
            .map(|puller| {
                let behind = back(member) - back(puller) + (member - puller) as f64 * spacing;
                let from = self.span.1 - behind;
                let to = (from + pitch).min(self.arrive);
                step * ((to - at) / (to - from)).clamp(0., 1.)
            })
            .sum();
        ease.min(out)
    }

    // The most a member ever drops back: a step behind every puller ahead.
    fn back(&self, member: usize, spacing: f64) -> f64 {
        member.div_ceil(self.most) as f64 * (self.clear - spacing).max(0.)
    }
}

impl Leg {
    /// How far it is, on foot.
    pub(crate) fn length(&self) -> f64 {
        self.offsets.last().copied().unwrap_or(0.)
    }

    fn between(
        map: &crate::Snapshot<'_>,
        from: &str,
        to: &str,
        width: f64,
    ) -> Result<Arc<Self>, String> {
        Self::between_on(map.world, Some(map), from, to, width)
    }

    pub(crate) fn between_on<'a>(
        read: impl crate::motion::Reads<'a>,
        map: Option<&crate::Snapshot<'a>>,
        from: &str,
        to: &str,
        width: f64,
    ) -> Result<Arc<Self>, String> {
        let route = Route::Between {
            from: from.into(),
            to: to.into(),
        };
        let source = map.map_or(crate::motion::Between::Read, crate::motion::Between::Map);
        let forecast = Motion::forecast_on(read, route, SPEED, width, HEIGHT, source)?;
        // A tight turn at a tunnel door can catch an open leaf even on
        // a connected path. Refuse dispatch before publishing a stuck crew.
        if let MotionStatus::Blocked { hit } = &forecast.status
            && let Some(map) = map
            && [from, to]
                .iter()
                .any(|id| map.world.sites[*id].level.is_some())
        {
            return Err(format!(
                "route from {from} to {to} blocked by {} / {:?}",
                hit.site, hit.part
            ));
        }
        Ok(Self::compiled(forecast))
    }

    /// The way out of a building's own door.
    pub(crate) fn doorstep<'a>(
        read: impl crate::motion::Reads<'a>,
        id: &str,
    ) -> Result<Arc<Self>, String> {
        let route = Route::Path(id.into());
        let mut forecast = Motion::forecast_on(
            read,
            route,
            SPEED,
            WIDTH,
            HEIGHT,
            crate::motion::Between::Read,
        )?;
        forecast.between = Some([id.into(), id.into()]);
        Ok(Self::compiled(forecast))
    }

    /// A way for someone alone, with nothing to carry.
    pub(crate) fn walk<'a>(
        read: impl crate::motion::Reads<'a>,
        route: Route,
        source: crate::motion::Between<'_, 'a>,
    ) -> Result<Arc<Self>, String> {
        let forecast = Motion::forecast_on(read, route, SPEED, WIDTH, HEIGHT, source)?;
        if let MotionStatus::Blocked { hit } = &forecast.status {
            return Err(format!("the way there is blocked by {}", hit.site));
        }
        Ok(Self::compiled(forecast))
    }

    fn compiled(forecast: Motion) -> Arc<Self> {
        Arc::new(Self::along(forecast).expect("a way has a start"))
    }

    fn along(forecast: Motion) -> Result<Self, String> {
        let mut offsets = vec![0.];
        let start = *forecast.points.first().ok_or("is no way")?;
        let mut bounds = (start, start);
        for pair in forecast.points.windows(2) {
            bounds.0 = bounds.0.min(pair[1]);
            bounds.1 = bounds.1.max(pair[1]);
            offsets.push(offsets.last().unwrap() + pair[0].distance(pair[1]));
        }
        let mut leg = Self {
            corridor: space::Corridor::new(&forecast, bounds),
            course: round::Course::new(&forecast),
            forecast,
            offsets,
            bounds,
            trails: Vec::new(),
            cause: None,
        };
        leg.trails = leg.trails();
        Ok(leg)
    }

    // One trail per stretch of a vehicle's road kind.
    fn trails(&self) -> Vec<Trail> {
        let trip = &self.forecast;
        let vehicle = |k: usize| VEHICLES.on(trip.ribbon_at(k));
        let mut trails = Vec::new();
        let mut first = 1;
        while first < trip.points.len() {
            let Some((index, v)) = vehicle(first) else {
                first += 1;
                continue;
            };
            let mut last = first;
            while last + 1 < trip.points.len() && vehicle(last + 1).is_some_and(|(i, _)| i == index)
            {
                last += 1;
            }
            let (a, b) = (trip.points[first - 1], trip.points[first]);
            let back = (a - b).try_normalize().unwrap_or(-trip.heading_at(first));
            let start = self.offsets[first - 1];
            let hitched = Pull {
                leg: 0,
                step: 0,
                axle: a + back * v.hitch,
                rolled: 0.,
            };
            let mut trail = Trail {
                vehicle: index,
                hitch: v.hitch,
                reach: v.reach,
                clear: 0.,
                most: usize::from(v.bed.most),
                span: (start, self.offsets[last]),
                arrive: self.offsets[self.offsets.len() - 1],
                path: trip.points[first - 1..=last].to_vec(),
                starts: self.offsets[first - 1..=last]
                    .iter()
                    .map(|o| o - start)
                    .collect(),
                samples: vec![(start, hitched)],
            };
            let mut kept = 0.;
            let mut samples = std::mem::take(&mut trail.samples);
            tow_along(
                &trail.path,
                &trail.starts,
                v.hitch,
                hitched,
                f64::INFINITY,
                |walked, knot, at| {
                    if knot || walked - kept >= TRAIL_SAMPLE - 1e-9 {
                        samples.push((start + walked, at));
                        kept = walked;
                    }
                },
            );
            trail.samples = samples;
            trail.clear = self.clearance(trail.span, v.radius);
            trails.push(trail);
            first = last + 1;
        }
        trails
    }

    // How far back along this leg the next of a crew walks behind any
    // puller on a stretch so that it is clear of everything within `radius`
    // of the puller, with a body to spare. That is farther round a bend
    // than on a straight; a road that folds back within `LOOK` of itself
    // spaces its crews that much farther apart.
    fn clearance(&self, span: (f64, f64), radius: f64) -> f64 {
        let room = radius + BODY.x;
        let mut clear = room;
        let mut at = span.0;
        while at <= span.1 {
            let puller = self.point(at).0;
            // Nobody is drawn behind the door the trip starts from.
            let mut back = LOOK.min(at);
            while back > clear {
                let behind = self.point(at - back).0;
                let off = (behind - puller).xz().length() - room;
                if off < 0. {
                    clear = back;
                    break;
                }
                // Nothing nearer along the route than `off` can be inside.
                back -= off.max(0.1);
            }
            at += 0.25;
        }
        clear
    }

    // Where a hauling crew's `member`th is drawn once it has come
    // `travelled` along this leg: the place that its shift there puts at
    // its own travel. Off every vehicle's road that is its own place.
    fn drawn(&self, member: Member<'_>, travelled: f64) -> f64 {
        if self.trails.is_empty() {
            return travelled;
        }
        let spacing = gap(self.forecast.size).x;
        let mut seats: arrayvec::ArrayVec<usize, 16> = arrayvec::ArrayVec::new();
        for t in &self.trails {
            if seats.try_push(member.shafts(t.most).seat).is_err() {
                break;
            }
        }
        let seat_of = |i: usize, t: &Trail| {
            seats
                .get(i)
                .copied()
                .unwrap_or_else(|| member.shafts(t.most).seat)
        };
        let shift = |at| {
            (self.trails.iter().enumerate())
                .map(|(i, t)| t.shift(seat_of(i, t), spacing, at))
                .fold(0., f64::max)
        };
        if shift(travelled) == 0. {
            return travelled;
        }
        // A place plus its shift only ever grows, so halving the interval
        // finds it.
        let deepest = (self.trails.iter().enumerate())
            .map(|(i, t)| t.back(seat_of(i, t), spacing))
            .fold(0., f64::max);
        let (mut low, mut high) = (travelled - deepest, travelled);
        for _ in 0..48 {
            let mid = 0.5 * (low + high);
            if mid + shift(mid) < travelled {
                low = mid;
            } else {
                high = mid;
            }
        }
        high
    }

    fn pose(&self, ground: &impl crate::motion::Footing, a: &Agent) -> crate::Pose {
        let trip = &self.forecast;
        trip.foot_pose(
            ground,
            a.position,
            trip.goal(a.elapsed).min(trip.distance),
            (a.state == State::Walking).then_some(a.elapsed),
            |d| self.point(d),
            |next| self.forecast.heading_at(next),
        )
    }

    fn sample(&self, elapsed: u64) -> (DVec3, usize, State) {
        let distance = self.forecast.goal(elapsed).min(self.forecast.distance);
        let (point, end) = self.point(distance);
        if elapsed >= self.forecast.tick {
            let state = match self.forecast.status {
                MotionStatus::Blocked { .. } => State::Blocked,
                MotionStatus::Arrived => State::Arrived,
                MotionStatus::Moving => unreachable!("terminal forecast"),
            };
            return (self.forecast.position, end, state);
        }
        (point, end, State::Walking)
    }

    pub(crate) fn point(&self, distance: f64) -> (DVec3, usize) {
        let end = self
            .offsets
            .partition_point(|&d| d <= distance)
            .min(self.offsets.len() - 1);
        (
            self.forecast
                .sample_leg(end, distance, self.offsets[end - 1], self.offsets[end]),
            end,
        )
    }

    // At a tight turn the leader can briefly double back in X or Z.
    // Don't let its follower fill the space it needs to finish turning.
    // Reserve the swept bounds of the next second on this lane only.
    fn turn_space(&self, a: &Agent) -> Option<TurnSpace> {
        let mut start = a.position?;
        let (mut lo, mut hi) = (start, start);
        let mut remaining = self.to_come(a).clamp(0., TURN_ROOM);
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
        let clearance = gap(self.forecast.size);
        Some(TurnSpace {
            lo: lo - clearance,
            hi: hi + clearance,
            to_come: self.to_come(a) - clearance.x,
        })
    }

    fn to_come(&self, a: &Agent) -> f64 {
        self.forecast.distance - self.forecast.goal(a.elapsed)
    }
}

/// The ground somebody needs to finish a turn, and how far someone clear
/// ahead of them has to go at most.
struct TurnSpace {
    lo: DVec3,
    hi: DVec3,
    to_come: f64,
}

impl TurnSpace {
    /// Whether whoever comes next in the crew, on this leg, may not step
    /// there. On a shorter way they may have come past: whoever stands on
    /// that ground with less to go has to leave it first.
    fn keeps_off(&self, a: &Agent, leg: &Leg, step: DVec3) -> bool {
        let within = |p: DVec3| p.cmpgt(self.lo).all() && p.cmplt(self.hi).all();
        within(step) && !(a.position.is_some_and(within) && leg.to_come(a) < self.to_come)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Idle,
    Queued,
    Walking,
    Waiting,
    Blocked,
    Arrived,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Agent {
    /// What they are, as their record says.
    #[serde(skip_serializing_if = "Kind::is_first")]
    pub kind: Kind,
    /// Their crew. None for whoever is out on the ground with none: they come
    /// after every crew in the list, and their walk says all there is to know.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lane: Option<usize>,
    pub release: u64,
    pub state: State,
    pub position: Option<DVec3>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    pub wait_ticks: u64,
    pub arrived_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<Assignment>,
    #[serde(skip)]
    elapsed: u64,
    #[serde(skip)]
    next: usize,
    #[serde(skip)]
    tail: Option<usize>,
    /// Taken off the job: they load nothing until put back to work.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// On the way back with their load.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recall: Option<Box<recall::Recall>>,
    /// Out alone, or about to be. The crew sees them idle at home.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub walk: Option<Box<walk::Walk>>,
    /// Whom they are off the job with, by one order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) called: Option<Box<group::Called>>,
    /// Who they are. A load trial walks nobody in particular.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<PersonId>,
    /// Whom or what they strike, until told otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strike: Option<Box<strike::Strike>>,
    /// No blow of theirs lands before this tick, whatever they are told.
    #[serde(skip_serializing_if = "crate::traffic::strike::never")]
    pub ready: u64,
    /// They fell, and lie there. Then they are off the job and walk nowhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallen: Option<Box<strike::Fallen>>,
    /// The seat of the work they take up once they are home from their trip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) moves: Option<usize>,
    /// Where they live, as the register says.
    #[serde(skip)]
    pub(crate) home: Option<String>,
    /// On no crew, and nothing else holds them: they are at their place or on
    /// their way to it, see [`Traffic::set_free`].
    #[serde(skip)]
    pub(crate) free: bool,
}

state!(Agent {
    kept: kind, lane, release, state, position, level, wait_ticks, arrived_at, task, elapsed,
        next, tail, off, recall, walk, called, person, strike, ready, fallen, moves = None,
        home = None, free = false;
});

impl Agent {
    fn reset_for_leg(&mut self, release: u64, task: Option<Assignment>, state: State) {
        self.release = release;
        self.task = task;
        self.state = state;
        self.position = None;
        self.level = None;
        self.wait_ticks = 0;
        self.arrived_at = None;
        self.elapsed = 0;
        self.next = 1;
        self.tail = None;
        self.recall = None;
        self.free = false;
    }

    pub(super) fn vacate(&mut self) -> Self {
        debug_assert!(self.lane.is_none() || self.state == State::Idle);
        let gone = Self {
            walk: self.walk.take(),
            person: self.person.take(),
            ready: std::mem::take(&mut self.ready),
            fallen: self.fallen.take(),
            called: self.called.take(),
            home: self.home.take(),
            ..Self::loose(std::mem::take(&mut self.kind), None)
        };
        (self.off, self.moves, self.strike) = (true, None, None);
        gone
    }

    pub(super) fn occupy(&mut self, comes: Self) {
        debug_assert!(self.person.is_none() && self.state == State::Idle);
        (self.person, self.kind, self.walk) = (comes.person, comes.kind, comes.walk);
        (self.ready, self.home, self.off) = (comes.ready, comes.home, false);
    }

    pub(super) fn into_loose(self, walk: walk::Walk, ordered: bool) -> Self {
        Self {
            walk: Some(Box::new(walk)),
            person: self.person,
            home: self.home,
            ready: self.ready,
            strike: self.strike.filter(|_| ordered),
            free: !ordered,
            ..Self::loose(self.kind, None)
        }
    }

    pub(super) fn clear_crew_slot(&mut self) {
        (self.lane, self.task, self.release) = (None, None, 0);
    }

    pub(super) fn mark_fallen(&mut self, fallen: strike::Fallen) {
        self.fallen = Some(Box::new(fallen));
        (self.off, self.strike, self.walk, self.moves, self.recall) =
            (true, None, None, None, None);
    }
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrafficStatus {
    Running,
    Complete,
    Shortage,
    Stalled,
}

/// Cumulative route distance in integer micrometres, indexed by lane.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"lane_distance"}}}]))]
pub struct LaneDistance {
    pub tick: u64,
    #[schemars(length(min = 1, max = 256))]
    pub lanes_um: Vec<u64>,
    pub total_um: u64,
}

/// Execution telemetry is deliberately excluded from replay state.
#[derive(Clone, Debug, Serialize)]
pub struct Census {
    pub tick: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supply: Option<SupplyTotals>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo: Option<Manifest>,
    pub returning: usize,
    pub held_lanes: usize,
    pub status: TrafficStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    pub total: usize,
    pub on_road: usize,
    pub queued: usize,
    pub arrived: usize,
    pub waiting: usize,
    pub blocked: usize,
    pub districts: usize,
    pub worker_limit: usize,
    pub workers_last_tick: u32,
    pub task_workers_last_tick: u32,
}

#[derive(Clone, Default)]
struct SeatIndex(std::collections::HashMap<PersonId, usize>);

impl std::fmt::Debug for SeatIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeatIndex")
            .field("len", &self.0.len())
            .finish()
    }
}

#[derive(Debug, Serialize)]
pub struct Traffic {
    pub tick: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supply: Option<Box<Supply>>,
    #[serde(skip)]
    custody: Option<Box<custody::Custody>>,
    #[serde(skip)]
    distance: Option<distance::Ledger>,
    pub status: TrafficStatus,
    pub arrived: usize,
    pub agents: Vec<Agent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    lanes: Vec<Lane>,
    #[serde(skip)]
    districts: Districts,
    #[serde(skip)]
    pool: Option<&'static rayon::ThreadPool>,
    #[serde(skip)]
    workers_last_tick: u32,
    #[serde(skip)]
    task_workers_last_tick: u32,
    #[serde(skip)]
    strikes: strike::Strikes,
    #[serde(skip)]
    handed: employ::Handovers,
    /// The building by whose door those without a home stay.
    #[serde(skip)]
    gathers: Option<String>,
    /// O(1) lookup from `PersonId` to first seat index in `agents`.
    #[serde(skip)]
    seats: SeatIndex,
}

state!(Traffic {
    kept: tick, supply, custody, distance, status, arrived, agents, work, lanes, strikes,
        handed = Default::default(), gathers = None;
    made: districts = Districts::again(&lanes, agents.len())?,
        pool = space::pool(agents.len(), work.is_some() || supply.is_some())?,
        workers_last_tick = 0,
        task_workers_last_tick = 0,
        seats = Default::default();
    then: Traffic::settled;
});

// A viewer reset resumes a cloned trial. String::clone does not preserve
// the spare capacity needed at the next leg change.
impl Clone for Traffic {
    fn clone(&self) -> Self {
        let mut copy = Self {
            tick: self.tick,
            supply: self.supply.clone(),
            custody: self.custody.clone(),
            distance: self.distance.clone(),
            status: self.status,
            arrived: self.arrived,
            agents: self.agents.clone(),
            work: self.work,
            lanes: self.lanes.clone(),
            districts: self.districts.clone(),
            pool: self.pool,
            workers_last_tick: self.workers_last_tick,
            task_workers_last_tick: self.task_workers_last_tick,
            strikes: self.strikes.clone(),
            handed: self.handed.clone(),
            gathers: self.gathers.clone(),
            seats: self.seats.clone(),
        };
        copy.reserve_names();
        copy
    }
}

impl Traffic {
    /// What follows from everyone's place, for a delivery that was put back.
    fn settled(&mut self) -> Result<(), String> {
        self.sound()?;
        self.reserve_names();
        self.settle_roads();
        self.rebuild_seats();
        Ok(())
    }

    fn reserve_names(&mut self) {
        let mut people = self.agents.as_mut_slice();
        for lane in &mut self.lanes {
            let group = people
                .split_off_mut(..usize::from(lane.flow.count))
                .unwrap();
            if self.supply.is_some() {
                lane.flow.to.reserve(crate::MAX_ID_LEN - lane.flow.to.len());
            }
            if lane.leg.forecast.level.is_some() {
                lane.level_names.resize_with(group.len(), String::new);
                for (slot, a) in lane.level_names.iter_mut().zip(group) {
                    let name = a.level.as_mut().unwrap_or(slot);
                    name.reserve(crate::MAX_ID_LEN - name.len());
                }
            }
        }
    }

    pub(crate) fn start(session: &crate::Session, flows: Vec<Flow>) -> Result<Self, String> {
        let mut map = None;
        Self::start_on(flows, |from, to, width| {
            Leg::between(
                map.get_or_insert_with(|| session.snapshot()),
                from,
                to,
                width,
            )
        })
    }

    pub(crate) fn start_on(
        flows: Vec<Flow>,
        mut between: impl FnMut(&str, &str, f64) -> Result<Arc<Leg>, String>,
    ) -> Result<Self, String> {
        if !(1..=MAX_FLOWS).contains(&flows.len())
            || flows
                .iter()
                .any(|f| f.count == 0 || !(1..=3600).contains(&f.interval_ticks))
            || flows.iter().map(|f| usize::from(f.count)).sum::<usize>() > MAX_AGENTS
        {
            return Err(format!(
                "traffic requires 1..{MAX_FLOWS} flows, 1..{MAX_AGENTS} walkers total and intervals of 1..3600 ticks"
            ));
        }
        let has_orders = flows.iter().any(|f| !f.orders.is_empty());
        for flow in &flows {
            if !(1..=256).contains(&flow.trips) {
                return Err("trips must be 1..256".into());
            }
            if flow.orders.len() > usize::from(flow.count) {
                return Err("more orders in pattern than people in flow".into());
            }
            for order in &flow.orders {
                order.validate()?;
            }
        }
        let mut lanes = Vec::with_capacity(flows.len());
        for flow in flows {
            lanes.push(Lane::compile(flow, &mut between)?);
        }
        let mut traffic = Self::with_lanes(lanes, has_orders, None)?;
        traffic.open(&mut Dispatcher::Native)?;
        Ok(traffic)
    }

    fn with_lanes(
        lanes: Vec<Lane>,
        has_orders: bool,
        supply: Option<Box<Supply>>,
    ) -> Result<Self, String> {
        let mut agents = Vec::with_capacity(lanes.iter().map(|l| usize::from(l.flow.count)).sum());
        for (id, lane) in lanes.iter().enumerate() {
            agents.extend((0..usize::from(lane.flow.count)).map(|i| lane.agent(id, i)));
        }
        let districts = Districts::new(&lanes, agents.len());
        let mut traffic = Self {
            tick: 0,
            pool: space::pool(
                agents.len(),
                has_orders || districts.len() > 1 || supply.is_some(),
            )?,
            custody: supply
                .as_ref()
                .map(|board| Box::new(custody::Custody::new(agents.len(), board.requests.len()))),
            distance: None,
            supply,
            status: TrafficStatus::Running,
            arrived: 0,
            work: has_orders.then(Work::default),
            workers_last_tick: 0,
            task_workers_last_tick: 0,
            districts,
            lanes,
            agents,
            strikes: Default::default(),
            handed: Default::default(),
            gathers: None,
            seats: Default::default(),
        };
        traffic.reserve_names();
        Ok(traffic)
    }

    /// Tick zero: the first crews load and set out. A rule that is refused
    /// leaves it to be opened again.
    pub(crate) fn open(&mut self, rule: &mut Dispatcher) -> Result<(), Refusal> {
        self.update(0, false, rule)
    }

    /// The crews by their job, in the order of their seats.
    pub(crate) fn crews(&self) -> Vec<(crate::people::Job, u16)> {
        let stations = || self.supply.iter().flat_map(|board| &board.production);
        (self.lanes.iter().enumerate())
            .map(|(i, lane)| {
                let process = stations().find(|job| job.crew == Some(i));
                let job = crate::people::Job {
                    site: lane.flow.from.clone(),
                    makes: process.map(|job| job.process.output.good.clone()),
                };
                (job, lane.flow.count)
            })
            .collect()
    }

    /// Give every seat of a crew its person, before the first tick.
    pub(crate) fn staff(&mut self, people: Vec<PersonId>) {
        let crews = self.agents.iter_mut().filter(|a| a.lane.is_some());
        for (agent, person) in crews.zip(people) {
            agent.person = Some(person);
        }
        self.rebuild_seats();
    }

    pub(super) fn rebuild_seats(&mut self) {
        self.seats.0.clear();
        for (i, a) in self.agents.iter().enumerate() {
            if let Some(person) = &a.person {
                self.seats.0.entry(person.clone()).or_insert(i);
            }
        }
    }

    /// Which seat of this delivery a person has.
    pub(crate) fn seat(&self, person: &PersonId) -> Option<usize> {
        if let Some(&idx) = self.seats.0.get(person) {
            if self.agents.get(idx).and_then(|a| a.person.as_ref()) == Some(person) {
                return Some(idx);
            }
            return self
                .agents
                .iter()
                .position(|a| a.person.as_ref() == Some(person));
        }
        debug_assert_eq!(
            self.agents
                .iter()
                .position(|a| a.person.as_ref() == Some(person)),
            None,
            "seat index out of sync for {person}"
        );
        None
    }

    /// The building someone is in while nobody sees them on a road.
    pub(crate) fn inside(&self, id: usize) -> Result<&str, String> {
        let r = self.resident(id)?;
        // Someone about to walk alone may still be in their own house.
        if let Some(walk) = self.agents[id].walk.as_deref()
            && walk.phase != walk::Phase::Pending
            && let crate::motion::End::Door(house) = walk.here()
        {
            return Ok(house);
        }
        let site = match r.agent.state {
            State::Arrived => r.to,
            _ => r.from,
        };
        site.ok_or_else(|| "they are out on the ground".into())
    }

    /// Where someone is, on the ground or in a building.
    pub(crate) fn whereabouts(&self, id: usize) -> Result<At, String> {
        self.resident(id)?;
        Ok(match self.body(id) {
            Some(at) => At::ground(at),
            None => At::Site(self.inside(id)?.into()),
        })
    }

    pub fn resident(&self, id: usize) -> Result<Resident<'_>, String> {
        let agent = self
            .agents
            .get(id)
            .ok_or_else(|| format!("unknown resident {id}"))?;
        let Some(lane) = agent.lane else {
            return Ok(Resident {
                tick: self.tick,
                id,
                request: None,
                trip: 0,
                trips: 0,
                returning: false,
                held: false,
                yield_to: None,
                yield_walker: None,
                carrying: self.in_hand(agent).is_some(),
                from: None,
                to: None,
                agent,
                order: None,
            });
        };
        let lane = &self.lanes[lane];
        let flow = &lane.flow;
        let [from, to] = lane.leg.forecast.between.as_ref().expect("building route");
        let idle = agent.state == State::Idle;
        Ok(Resident {
            tick: self.tick,
            id,
            from: Some(if idle {
                &flow.from
            } else if agent.withdrawn() {
                to
            } else {
                from
            }),
            to: Some(if idle || agent.withdrawn() {
                &flow.from
            } else {
                to
            }),
            request: lane.delivery.as_ref().filter(|_| !idle).map(|d| d.request),
            trip: lane.trip,
            trips: flow.trips,
            returning: !idle && lane.returning,
            held: !idle && lane.held,
            yield_to: if idle { None } else { lane.yield_to },
            yield_walker: if idle { None } else { lane.yield_walker },
            carrying: self.in_hand(agent).is_some(),
            agent,
            order: agent.task.as_ref().map(|t| &flow.orders[t.order]),
        })
    }

    pub(crate) fn resident_pose(&self, world: &World, id: usize) -> Result<crate::Pose, String> {
        let a = self.resident(id)?.agent;
        let Some(lane) = a.lane.map(|lane| &self.lanes[lane]) else {
            return Err("they are on no crew".into());
        };
        // Inactive members never left home when their crew turned back.
        let leg = if a.state == State::Idle && lane.returning {
            lane.reverse
                .as_ref()
                .expect("returning crew has outbound leg")
        } else {
            lane.leg_for(a)
        };
        Ok(leg.pose(world, a))
    }

    pub(crate) fn lane_distance(&self) -> Result<LaneDistance, String> {
        if self.distance.is_none()
            && (self.supply.is_some() || self.lanes.iter().any(|lane| lane.flow.trips != 1))
        {
            return Err(
                "lane_distance requires single-trip traffic or track_distance at tick zero".into(),
            );
        }
        // Up to 2^14 residents contribute one u64 prefix each (sum < 2^78).
        // Flat building routes bypass the 4,096-point terrain profile cap,
        // so check even the live sum against the compact reply's u64 limit.
        let overflow = "lane_distance exceeds u64; read surface_distance instead";
        let mut lanes_um = vec![0u64; self.lanes.len()];
        for a in &self.agents {
            let Some(lane) = a.lane else { continue };
            // Only accepted moves advance elapsed. Arrival keeps it even
            // after position disappears; clamp the last step to the stop.
            lanes_um[lane] = lanes_um[lane]
                .checked_add(self.lanes[lane].prefix_um(a))
                .ok_or(overflow)?;
        }
        if let Some(ledger) = &self.distance {
            for (id, value) in lanes_um.iter_mut().enumerate() {
                *value = (u128::from(*value) + ledger.retired_um(id))
                    .try_into()
                    .map_err(|_| overflow)?;
            }
        }
        Ok(LaneDistance {
            tick: self.tick,
            total_um: lanes_um
                .iter()
                .copied()
                .try_fold(0u64, u64::checked_add)
                .ok_or(overflow)?,
            lanes_um,
        })
    }

    pub fn census(&self) -> Census {
        let mut result = Census {
            tick: self.tick,
            supply: self.supply.as_ref().map(|s| s.totals(&self.lanes)),
            cargo: None,
            returning: 0,
            held_lanes: 0,
            status: self.status,
            work: self.work,
            total: (self.agents.iter().filter(|a| !a.rests_indoors())).count(),
            on_road: 0,
            queued: 0,
            waiting: 0,
            blocked: 0,
            arrived: self.arrived,
            districts: self.districts.len(),
            worker_limit: self.pool.map_or(1, rayon::ThreadPool::current_num_threads),
            workers_last_tick: self.workers_last_tick,
            task_workers_last_tick: self.task_workers_last_tick,
        };
        for lane in &self.lanes {
            result.held_lanes += usize::from(lane.held);
            if lane.returning {
                result.returning += usize::from(lane.active);
            }
            if let Some(load) = &lane.manifest {
                let total = result.cargo.get_or_insert_default();
                total.at_source += load.at_source;
                total.carried += load.carried;
                total.delivered += load.delivered;
            }
        }
        for a in &self.agents {
            result.queued += usize::from(a.state == State::Queued);
            result.waiting += usize::from(a.state == State::Waiting);
            result.blocked += usize::from(a.state == State::Blocked);
            result.on_road += usize::from(a.position.is_some());
        }
        result
    }

    /// Whether a load is under way, there is work to do or somebody is out on
    /// the ground. It says what a save over the package may discard, never whether time runs.
    pub(crate) fn busy(&self) -> bool {
        self.status == TrafficStatus::Running
            || (self.supply.is_some() && self.lanes.iter().any(|l| l.delivery.is_some()))
            || self.unstaffed().is_some()
            || (self.agents.iter()).any(|a| a.lane.is_none() && !a.rests_indoors())
            || self.builds().iter().any(build::Build::open)
            // Its inputs are used up, also while it waits for its people.
            || (self.supply.iter().flat_map(|b| &b.production)).any(|job| job.batch.is_some())
    }

    /// Whether the delivery has anything to do with a building.
    pub(crate) fn references_site(&self, id: &str) -> bool {
        self.lanes
            .iter()
            .any(|lane| lane.flow.from == id || lane.flow.to == id)
            || self.supply.as_ref().is_some_and(|b| b.holds(id))
    }

    pub(crate) fn site_in_use(&self, id: &str) -> bool {
        self.hauled_to(id)
            || self.lanes.iter().any(|lane| {
                (lane.flow.from == id || lane.flow.to == id)
                    && (lane.active > lane.arrived
                        || lane.delivery.is_some()
                        || lane.needs_turn() && lane.active != 0)
            })
            || self.supply.as_ref().is_some_and(|board| {
                board
                    .production
                    .iter()
                    .any(|job| job.process.site == id && job.batch.is_some())
            })
    }

    pub(super) fn destination_occupied(&self, id: &str) -> bool {
        let mut people = self.agents.as_slice();
        self.lanes.iter().any(|lane| {
            let group = people.split_off(..usize::from(lane.flow.count)).unwrap();
            if lane.flow.to != id || lane.active == 0 {
                return false;
            }
            // The grant may not have a single departure yet. Conversely,
            // everyone at the far door is still away until the return ends.
            if lane.returning {
                lane.arrived < lane.active
            } else {
                group.iter().any(|a| a.position.is_some())
                    || (lane.arrived != 0 && (lane.delivery.is_some() || lane.needs_turn()))
            }
        })
    }

    pub fn shipments(&self) -> impl Iterator<Item = (&Flow, &Manifest)> {
        self.lanes
            .iter()
            .filter_map(|l| Some((&l.flow, l.manifest.as_ref()?)))
    }

    #[cfg(test)]
    pub(crate) fn advance(&mut self, ticks: u32) -> Result<(), String> {
        Ok(self.advance_using(ticks, &mut Dispatcher::Native)?)
    }

    pub(crate) fn advance_using(
        &mut self,
        ticks: u32,
        rule: &mut Dispatcher,
    ) -> Result<(), Refusal> {
        if ticks == 0 {
            return Ok(());
        }
        // A long queue is not thousands of independent decisions. Don't
        // wake a pool for one contested lane with mostly idle residents.
        let busy =
            self.districts.len() > 1 || self.work.is_some_and(|w| w.preparing + w.working >= 2048);
        if let Some(pool) = self.pool.filter(|_| busy) {
            pool.install(|| self.run_ticks_using(ticks, true, rule))
        } else {
            self.run_ticks_using(ticks, false, rule)
        }
    }

    // Compare future-affecting state, not just public telemetry. Grid contents
    // are overwritten at tick start; partition and worker choice may differ.
    #[cfg(test)]
    fn assert_same_state(&self, other: &Self) {
        let Self {
            tick,
            supply,
            custody,
            distance,
            status,
            arrived,
            agents,
            work,
            lanes,
            districts: _,
            pool: _,
            workers_last_tick: _,
            task_workers_last_tick: _,
            strikes: _,
            handed,
            gathers,
            seats: _,
        } = self;
        assert_eq!(handed, &other.handed);
        assert_eq!(gathers, &other.gathers);
        assert_eq!(*tick, other.tick);
        assert_eq!(*status, other.status);
        assert_eq!(*arrived, other.arrived);
        assert_eq!(*work, other.work);
        assert_eq!(supply, &other.supply);
        assert_eq!(custody, &other.custody);
        assert_eq!(distance, &other.distance);
        assert_eq!(lanes, &other.lanes);
        assert_eq!(agents.len(), other.agents.len());
        for (i, (a, b)) in agents.iter().zip(&other.agents).enumerate() {
            assert_eq!(a, b, "resident {i} at tick {tick}");
        }
    }

    #[cfg(test)]
    fn run_ticks(&mut self, ticks: u32, parallel: bool) -> Result<(), supply::Refusal> {
        self.run_ticks_using(ticks, parallel, &mut Dispatcher::Native)
    }

    fn run_ticks_using(
        &mut self,
        ticks: u32,
        parallel: bool,
        rule: &mut Dispatcher,
    ) -> Result<(), supply::Refusal> {
        for _ in 0..ticks {
            self.update(self.tick + 1, parallel, rule)?;
            if self.needs_attention(rule) {
                break;
            }
        }
        Ok(())
    }

    fn needs_attention(&self, rule: &Dispatcher) -> bool {
        (rule.listens() && self.supply.as_ref().is_some_and(|b| b.news(self.tick)))
            || self.struck()
            || self.due_build().is_some()
            || self.due_worker().is_some()
            || self.due_hire().is_some()
            || self.looks_again()
    }

    fn update(
        &mut self,
        tick: u64,
        parallel: bool,
        rule: &mut Dispatcher,
    ) -> Result<(), supply::Refusal> {
        // Production completes only on its exact due tick. A refused dispatch
        // must leave that tick next, even partway through a multi-tick step.
        if self.supply.is_some() {
            self.dispatch(tick, rule)?;
        }
        self.tick = tick;
        if self.supply.is_none() {
            self.turn_shuttles();
        } else {
            self.take_places();
            self.set_out();
        }
        let (arrived, progress, mask) = if self.arrived == self.agents.len() {
            (0, false, 0)
        } else {
            self.districts
                .step(&mut self.lanes, &mut self.agents, self.tick, parallel)
        };
        self.arrived += arrived;
        if arrived != 0 {
            self.release_drained();
        }
        if self.supply.is_some() {
            self.take_back();
            self.walked();
            // By their seats, so after the last one leaves.
            self.swing();
        }
        if let Some(board) = &mut self.supply {
            self.workers_last_tick = mask.count_ones();
            self.status = board.settle(&mut self.lanes, arrived, progress);
            // Nobody moves, yet someone has not got where they were sent.
            if self.status != TrafficStatus::Running && self.agents.iter().any(Agent::under_way) {
                self.status = if self.agents.iter().any(|a| a.hesitates() || a.strikes()) {
                    TrafficStatus::Running
                } else {
                    TrafficStatus::Stalled
                };
            }
            self.haul();
            self.build();
            self.custody
                .as_mut()
                .expect("supply trial")
                .commit(self.tick, &self.agents);
            return Ok(());
        }
        let mut work_mask = 0;
        if let Some(work) = &mut self.work {
            (*work, work_mask) = Work::step(&mut self.agents, &self.lanes, self.tick, parallel);
        }
        self.task_workers_last_tick = work_mask.count_ones();
        self.workers_last_tick = (mask | work_mask).count_ones();
        let turning = self
            .lanes
            .iter()
            .any(|l| l.needs_turn() && l.arrived == l.flow.count);
        if turning {
            return Ok(());
        }
        if self.arrived == self.agents.len() && self.work.is_none_or(|w| w.finished == w.assigned) {
            self.status = TrafficStatus::Complete;
        } else if !progress && self.work.is_none_or(|w| w.preparing == 0 && w.working == 0) {
            self.status = TrafficStatus::Stalled;
        }
        Ok(())
    }

    fn turn_shuttles(&mut self) {
        let mut offset = 0;
        for lane in &mut self.lanes {
            let n = usize::from(lane.flow.count);
            if lane.needs_turn() && lane.arrived == lane.flow.count && self.tick > lane.ready_at {
                lane.turn(
                    &mut self.agents[offset..offset + n],
                    self.tick,
                    &mut self.distance,
                );
                self.arrived -= n;
            }
            offset += n;
        }
    }

    pub fn first_blocker(&self) -> Option<&crate::Hit> {
        self.agents.iter().find_map(|agent| {
            match &self.lanes[agent.lane?].leg_for(agent).forecast.status {
                MotionStatus::Blocked { hit } if agent.state == State::Blocked => Some(hit),
                _ => None,
            }
        })
    }

    /// Every agent with its index and its place in its crew: whoever stands
    /// next to each other in the list with the same lane. A crew counts in
    /// departure order: a release only ever removes members yet to set off,
    /// and whoever turned back keeps their number until the crew's next trip.
    fn members(&self) -> impl Iterator<Item = (usize, Member<'_>, &Agent)> {
        (self.agents.chunk_by(|a, b| a.lane == b.lane))
            .flat_map(|crew| {
                let mut next = Member::first(crew);
                let stays = (crew[0].lane).is_some_and(|lane| self.lanes[lane].stays());
                crew.iter().map(move |a| {
                    let member = next;
                    next.number += usize::from(stays || Member::counts(a));
                    (member, a)
                })
            })
            .enumerate()
            .map(|(id, (member, a))| (id, member, a))
    }

    /// How many vehicles a crew is drawn with.
    #[cfg(test)]
    pub(crate) fn carts(&self, crew: usize) -> usize {
        (self.members())
            .filter(|(_, _, a)| a.lane == Some(crew))
            .filter_map(|(_, m, a)| self.stands(a, m)?.cart)
            .count()
    }

    pub(crate) fn poses(
        &self,
        world: &World,
        output: &mut Frame,
        camera: crate::Camera,
        floor: f32,
    ) {
        self.poses_on(|_| Some(world), |_| false, output, camera, floor);
    }

    pub(crate) fn poses_on<'a, G: crate::motion::Footing + 'a>(
        &self,
        footing: impl Fn(DVec3) -> Option<&'a G>,
        hurt: impl Fn(&PersonId) -> bool,
        output: &mut Frame,
        camera: crate::Camera,
        floor: f32,
    ) {
        let visible = camera.reaching_view(floor, output.shadow_direction());
        for (id, i, a) in self.members() {
            if let Some(fallen) = &a.fallen {
                let under = |at: DVec3| at - DVec3::Y * (HEIGHT * 0.5);
                if visible(fallen.at, 0.) {
                    output.push_fallen(a.kind, fallen.look, under(fallen.at), fallen.facing);
                }
                let by = fallen.apart().unwrap_or(fallen.at);
                if let Some(good) = fallen.load.as_ref().filter(|_| visible(by, 0.)) {
                    let side = DVec3::new(-fallen.facing.z, 0., fallen.facing.x) * DROPPED;
                    output.push_dropped(under(by) + side, fallen.facing, Load::for_good(good));
                }
                continue;
            }
            // Else still behind the door it walks out of.
            let Some(stand) = self.stands(a, i) else {
                continue;
            };
            let load = self.in_hand(a).map_or(Load::EMPTY, |load| {
                load.good().map_or(Load::UNKNOWN, Load::for_good)
            });
            let p = stand.at;
            let mut held = load;
            if let Some(cart) = &stand.cart {
                // The body points from its axle to the shafts, and the
                // wheels roll as far as the axle went.
                if visible(p, cart.reach) {
                    let under = cart.axle - DVec3::Y * (HEIGHT * 0.5);
                    let outfit = a.kind.roll_outfit(id);
                    let rigid = Rigid::pose(under, cart.grip - cart.axle, cart.rolled, outfit);
                    output.push_towed(rigid, cart.vehicle, load);
                }
                held = if stand.pulls {
                    Load::hauling(cart.vehicle)
                } else {
                    Load::EMPTY
                };
            } else if stand.follows {
                // A walker behind a vehicle: its load rides in the bed.
                held = Load::EMPTY;
            }
            if !visible(p, 0.) {
                continue;
            }
            let Some(ground) = footing(p) else { continue };
            let (leg, next) = match a.alone() {
                Some(walk) => (&*walk.way.leg, walk.next),
                None => (self.lanes[a.lane.expect("a crew")].leg_for(a), a.next),
            };
            let pose = stand.pose(leg, ground, next);
            let body = Walker::pose(a.kind, a.look(id), p, BODY, stand.facing, pose);
            let hurt = a.person.as_ref().is_some_and(&hurt);
            output.push(if hurt { body.hurt() } else { body }, a.kind, held);
        }
    }
}

fn move_agents(
    grid: &mut space::Grid,
    groups: &mut [space::Group<'_>],
    loose: &mut [Agent],
    tick: u64,
) -> (usize, bool) {
    grid.reset(groups, loose);
    let mut arrived = 0;
    let mut progress = false;
    let mut offset = 0;
    for group in groups {
        let lane = &mut *group.lane;
        let size = lane.leg.forecast.size;
        let mut ahead: Option<TurnSpace> = None;
        let mut queued = false;
        let last = Agent::last_coming(group.agents);
        let mut order = Agent::next_to_leave(group.agents);
        for (local, a) in group.agents.iter_mut().enumerate() {
            let i = offset + local;
            if let Some(walk) = &mut a.walk {
                progress |= walk.step(|p| grid.occupied(i, p, size));
                if walk.position.is_some() {
                    grid.set(i, walk.position, size);
                    continue;
                }
            }
            if matches!(a.state, State::Idle | State::Arrived | State::Blocked) {
                continue;
            }
            if a.withdrawn() {
                let leg = a.path(&lane.leg, &lane.tails);
                progress |= a.withdraw(leg, last, |p| grid.occupied(i, p, size));
                grid.set(i, a.position, size);
                continue;
            }
            if lane.stops(a) {
                // They go on once another edit opens a way.
                if a.position.is_some() {
                    a.state = State::Waiting;
                }
                a.wait_ticks = tick.saturating_sub(a.release + a.elapsed);
                progress = true;
                grid.set(i, a.position, size);
                continue;
            }
            if lane.held || lane.waits() {
                if lane.waits() && a.position.is_some() {
                    a.state = State::Waiting;
                }
                a.wait_ticks = tick.saturating_sub(a.release + a.elapsed);
                // A held crew can still receive orders, even if the group it
                // yields to has hit an obstacle. Yielding alone is not progress.
                progress |= lane.held;
                continue;
            }
            // They stood where they turn round. A step further on it would
            // lie behind them, towards whoever has closed up.
            if a.step_out(order) {
                (order, progress) = (order + 1, true);
                grid.set(i, a.position, size);
                continue;
            }
            if queued {
                a.wait_ticks = tick.saturating_sub(a.release);
                continue;
            }
            if a.release > tick {
                // A shorter preparation may finish first, but must not jump
                // the line or invalidate same-lane turn reservations.
                queued = true;
                progress = true; // a future release can still change this trial
                continue;
            }
            let elapsed = a.elapsed + u64::from(a.position.is_some());
            let leg = a.path(&lane.leg, &lane.tails);
            let (point, next, state) = leg.sample(elapsed);
            let turn = (ahead.as_ref()).is_some_and(|space| space.keeps_off(a, leg, point));
            if turn || grid.occupied(i, point, size) {
                if a.position.is_some() {
                    a.state = State::Waiting;
                } else {
                    // This entrance remains occupied; later departures
                    // cannot skip the person at the front of the queue.
                    queued = true;
                }
            } else {
                progress = true;
                if !lane.returning
                    && let Some(load) = &mut lane.manifest
                {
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
                    arrived += 1;
                    lane.arrive(a, tick);
                    a.arrived_at = Some(tick);
                    a.position = None;
                    if let Some(name) = a.level.take() {
                        lane.level_names[local] = name;
                    }
                } else {
                    // A single-surface leg keeps its departure tag. Only
                    // mixed itineraries need the level history in flight.
                    let forecast = &leg.forecast;
                    if (a.position.is_none() || forecast.changes_level())
                        && let Some(id) = forecast.level_at(next, point)
                        && a.level.as_deref() != Some(id)
                    {
                        let name = a
                            .level
                            .get_or_insert_with(|| std::mem::take(&mut lane.level_names[local]));
                        id.clone_into(name);
                    }
                    a.position = Some(point);
                    order += u16::from(a.step_out(order));
                }
            }
            a.wait_ticks = tick - a.release - a.elapsed;
            grid.set(i, a.position, size);
            ahead = lane.leg_for(a).turn_space(a);
        }
        offset += group.agents.len();
    }
    for (i, a) in (offset..).zip(loose) {
        // Whoever has fallen lies there, and others step over them.
        let Some(walk) = &mut a.walk else { continue };
        progress |= walk.step(|p| grid.occupied(i, p, ALONE));
        grid.set(i, walk.position, ALONE);
    }

    (arrived, progress)
}

#[cfg(test)]
#[path = "../tests/agents/off_camera/avenues.rs"]
mod avenues;

#[cfg(test)]
mod scale {
    use super::*;
    use crate::Session;

    impl Traffic {
        // Exercise both schedules even on a single-worker test host.
        pub(crate) fn compare_schedules(&self, world: &World) {
            assert_eq!(self.districts.len(), 2);
            let mut serial = self.clone();
            let mut parallel = self.clone();
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(4)
                .build()
                .unwrap();
            for ticks in [90, 90, 1, 120] {
                serial.run_ticks(ticks, false).unwrap();
                pool.install(|| parallel.run_ticks(ticks, true)).unwrap();
                serial.assert_same_state(&parallel);
                assert_eq!(serial.fingerprint(world), parallel.fingerprint(world));
            }
            assert!(serial.arrived >= 2);
        }
    }

    fn avenues_session(scene: &str) -> Session {
        let mut s = Session::default();
        for line in scene.lines() {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        let t = s.traffic().unwrap();
        assert_eq!(t.census().total, 8192);
        assert_eq!(t.census().districts, 64);
        s
    }

    fn avenues() -> Traffic {
        avenues_session(avenues::SCENE).traffic().unwrap().clone()
    }

    #[test]
    fn fingerprint_avenues_hands_all_districts_to_the_pool() {
        // workers::pool is process-wide. Give each limit a fresh OnceLock
        // without changing the environment or the pool of any other test.
        const CHILD: &str = "AVENUES_SPLIT_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            for limit in ["1", "4"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "traffic::scale::fingerprint_avenues_hands_all_districts_to_the_pool",
                    ])
                    .env(CHILD, "1")
                    .env("STRATEGY_WORKERS", limit)
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    output.status.success() && stdout.contains("1 passed"),
                    "{limit} workers: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        }

        let limit: usize = std::env::var("STRATEGY_WORKERS").unwrap().parse().unwrap();
        for (scene, command, loaded) in [
            (
                avenues::SCENE,
                crate::Command::StepCensus { ticks: 1 },
                false,
            ),
            // Playback advances the off-camera trial with Step.
            (&avenues::loaded(), crate::Command::Step { ticks: 1 }, true),
        ] {
            let mut s = avenues_session(scene);
            let census = s.traffic().unwrap().census();
            assert_eq!(census.worker_limit, limit);
            if loaded {
                assert!(census.cargo.is_some());
                assert!(census.work.is_some());
            }
            let pool = crate::workers::pool().unwrap();
            if limit == 1 {
                assert!(pool.is_none());
            } else {
                assert_eq!(pool.unwrap().current_num_threads(), limit);
            }
            s.execute(command).unwrap();
            let t = s.traffic().unwrap();
            assert_eq!(t.tick, 1);
            assert_eq!(t.districts.len(), 64);
            if limit == 1 {
                assert_eq!(t.workers_last_tick, 1);
            } else {
                assert!((1..=limit as u32).contains(&t.workers_last_tick));
            }
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn movement_work_budget_on_busy_avenues() {
        let mut t = avenues();
        // Keep the measuring thread fixed and exercise the real movement
        // loop with a mix of queued and walking agents.
        t.run_ticks(480, false).unwrap();
        space::CANDIDATES.set(0);
        t.run_ticks(24, false).unwrap();
        let visits = space::CANDIDATES.get();
        let walkers = t.census().on_road;
        eprintln!("{walkers} walkers: {visits} bucket candidates in 24 ticks");
        assert!(walkers >= 1200);
        assert!(
            (1..=walkers * 24 * 8).contains(&visits),
            "{visits} bucket candidates for {walkers} walkers"
        );
    }

    #[test]
    fn ridge_crossing_in_one_grid_matches_parallel_districts() {
        let mut s = Session::default();
        for line in include_str!("../scenes/ridge.jsonl").lines() {
            let mut command = serde_json::from_str(line).unwrap();
            if let crate::Command::Traffic { flows } = &mut command {
                for flow in flows {
                    flow.count = 1024;
                    flow.interval_ticks = 1;
                }
            }
            s.execute(command).unwrap();
        }
        let mut split = s.traffic().unwrap().clone();
        assert_eq!(split.districts.len(), 2);
        let mut serial = split.clone();
        serial.districts = Districts::single(2, 2048);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        for ticks in [359, 1, 25, 360] {
            serial.run_ticks(ticks, false).unwrap();
            pool.install(|| split.run_ticks(ticks, true)).unwrap();
            serial.assert_same_state(&split);
        }
        for lane in split.agents.as_chunks::<1024>().0 {
            assert_eq!(lane[0].arrived_at, Some(720));
            assert!(lane[1].wait_ticks > 0);
        }
    }

    #[test]
    fn replay_includes_hidden_clocks_and_dispatch_state() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        for scene in [
            include_str!("../scenes/production.jsonl"),
            include_str!("../scenes/crossing.jsonl"),
            include_str!("../scenes/shuttle.jsonl"),
        ] {
            let mut s = Session::default();
            for line in scene.lines() {
                s.execute(serde_json::from_str(line).unwrap()).unwrap();
            }
            let mut serial = s.traffic().unwrap().clone();
            let mut batch = serial.clone();
            for n in [1, 29, 250, 900, 1420, 1000, 1076, 3000, 2500] {
                for _ in 0..n {
                    serial.run_ticks(1, false).unwrap();
                }
                pool.install(|| batch.run_ticks(n, true)).unwrap();
                serial.assert_same_state(&batch);
            }
            assert_ne!(serial.status, TrafficStatus::Running);
        }
    }

    #[test]
    fn one_cross_town_route_keeps_unrelated_wards_parallel() {
        let mut s = Session::default();
        for line in include_str!("../scenes/town.jsonl").lines() {
            let mut command = serde_json::from_str(line).unwrap();
            if let crate::Command::Traffic { flows } = &mut command {
                let mut cross = flows[0].clone();
                cross.count = 1;
                cross.to = "mill-16".into();
                cross.orders.clear();
                flows.push(cross);
            }
            s.execute(command).unwrap();
        }
        let mut split = s.traffic().unwrap().clone();
        assert!((2..16).contains(&split.districts.len()));
        // The seed-17 town has jittered streets, doorsteps and cross links.
        space::regroup::compare(&split);
        let mut serial = split.clone();
        serial.districts = Districts::single(serial.lanes.len(), serial.agents.len());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        for ticks in [60, 120, 240] {
            serial.run_ticks(ticks, false).unwrap();
            pool.install(|| split.run_ticks(ticks, true)).unwrap();
            serial.assert_same_state(&split);
        }
    }

    #[test]
    fn disjoint_updates_match_one_serial_grid() {
        let mut s = Session::default();
        // The first and last lanes overlap. All intervening lanes stay independent.
        for line in include_str!("../scenes/avenues.jsonl").lines() {
            let mut command = serde_json::from_str(line).unwrap();
            if let crate::Command::Traffic { flows } = &mut command {
                flows[63] = flows[0].clone();
            }
            s.execute(command).unwrap();
        }
        let mut split = s.traffic().unwrap().clone();
        assert_eq!(split.districts.len(), 63);
        let mut serial = split.clone();
        serial.districts = Districts::single(serial.lanes.len(), serial.agents.len());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        for ticks in [1, 25, 50] {
            serial.run_ticks(ticks, false).unwrap();
            pool.install(|| split.run_ticks(ticks, true)).unwrap();
            serial.assert_same_state(&split);
        }
        assert!(split.agents[63 * 128].wait_ticks > 0);
        assert_eq!(avenues().agents.len(), 8192);
    }
}
