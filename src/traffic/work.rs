//! Orders are immutable lane recipes, assignments are per resident. Once
//! movement commits, personal clocks can advance independently, even when
//! the whole town shares one congested crossing.
use super::{Agent, Lane};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    /// An engine-defined identifier supplied by the scenario, not an occupation enum.
    pub job: String,
    #[serde(default)]
    pub prepare_ticks: u32,
    #[schemars(range(min = 1))]
    pub unit_ticks: u32,
    #[schemars(range(min = 1))]
    pub units: u16,
}

impl Order {
    pub(super) fn validate(&self) -> Result<(), String> {
        crate::validate_id(&self.job).map_err(|e| format!("job {e}"))?;
        if self.units == 0 || self.unit_ticks == 0 {
            return Err("work requires positive units and unit_ticks".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Preparing,
    Ready,
    Travelling,
    Working,
    AwaitingReturn,
    Returning,
    Finished,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Assignment {
    /// Index in the lane's order pattern.
    pub order: usize,
    pub phase: Phase,
    pub units_done: u32,
    /// Time left on the current preparation or production unit.
    pub ticks_left: u32,
}

crate::state::state!(plain Phase, Work);
crate::state::state!(Assignment { kept: order, phase, units_done, ticks_left; });

impl Assignment {
    pub(super) fn new(order: usize) -> Self {
        Self {
            order,
            phase: Phase::Ready,
            units_done: 0,
            ticks_left: 0,
        }
    }

    fn update(&mut self, lane: &Lane, tick: u64, arrived: Option<u64>, on_road: bool) {
        let order = &lane.flow.orders[self.order];
        let units = u32::from(order.units);
        self.units_done = u32::from(lane.trip - 1) * units;
        // Absolute ticks: finishing preparation permits departure this tick.
        // On arrival, the first whole unit still costs its full duration.
        self.ticks_left = 0;
        self.phase = if lane.returning {
            self.units_done += units;
            Phase::Returning
        } else if let Some(start) = arrived {
            let elapsed = tick - start;
            let duration = u64::from(order.unit_ticks);
            let done = (elapsed / duration).min(u64::from(units)) as u32;
            self.units_done += done;
            if done == units {
                if lane.needs_turn() {
                    Phase::AwaitingReturn
                } else {
                    Phase::Finished
                }
            } else {
                self.ticks_left = order.unit_ticks - (elapsed % duration) as u32;
                Phase::Working
            }
        } else if on_road {
            Phase::Travelling
        } else if tick - lane.started_at < u64::from(order.prepare_ticks) {
            self.ticks_left = order.prepare_ticks - (tick - lane.started_at) as u32;
            Phase::Preparing
        } else {
            Phase::Ready
        };
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Work {
    pub assigned: usize,
    pub preparing: usize,
    pub working: usize,
    pub finished: usize,
    pub units_done: u64,
}

impl Work {
    pub(super) fn step(
        agents: &mut [Agent],
        lanes: &[Lane],
        tick: u64,
        parallel: bool,
    ) -> (Self, u64) {
        let batch = |agents: &mut [Agent]| {
            let mut work = Self::default();
            for a in agents {
                let Some((task, lane)) = a.task.as_mut().zip(a.lane) else {
                    continue;
                };
                task.update(&lanes[lane], tick, a.arrived_at, a.position.is_some());
                work.assigned += 1;
                work.preparing += usize::from(task.phase == Phase::Preparing);
                work.working += usize::from(task.phase == Phase::Working);
                work.finished += usize::from(task.phase == Phase::Finished);
                work.units_done += u64::from(task.units_done);
            }
            (work, super::space::worker_bit(parallel))
        };
        if !parallel {
            return batch(agents);
        }
        agents
            .par_chunks_mut(512)
            .map(batch)
            .reduce_with(|(a, x), (b, y)| {
                (
                    Self {
                        assigned: a.assigned + b.assigned,
                        preparing: a.preparing + b.preparing,
                        working: a.working + b.working,
                        finished: a.finished + b.finished,
                        units_done: a.units_done + b.units_done,
                    },
                    x | y,
                )
            })
            .expect("nonempty traffic")
    }
}

#[derive(Debug, Serialize)]
pub struct Resident<'a> {
    pub tick: u64,
    pub id: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<usize>,
    pub trip: u16,
    pub trips: u16,
    pub returning: bool,
    pub held: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yield_to: Option<usize>,
    /// Someone walking alone whom their crew lets by first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yield_walker: Option<usize>,
    pub carrying: bool,
    /// Null for someone on no crew, who is out on the ground for good.
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
    pub agent: &'a Agent,
    pub order: Option<&'a Order>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Command, Session,
        traffic::{Flow, Traffic},
    };

    fn orders() -> Vec<Order> {
        vec![
            Order {
                job: "mill".into(),
                prepare_ticks: 30,
                unit_ticks: 120,
                units: 24,
            },
            Order {
                job: "bag".into(),
                prepare_ticks: 60,
                unit_ticks: 90,
                units: 8,
            },
        ]
    }

    fn crossing(count: u16) -> Traffic {
        let mut s = Session::default();
        s.execute(Command::Map {
            plan: serde_json::from_str(include_str!("../../scenes/hillside.json")).unwrap(),
        })
        .unwrap();
        s.execute(Command::Traffic {
            flows: vec![Flow {
                from: "bakery".into(),
                to: "mill".into(),
                count,
                interval_ticks: 1,
                trips: 1,
                cargo: None,
                orders: orders(),
            }],
        })
        .unwrap();
        s.traffic().unwrap().clone()
    }

    #[test]
    fn one_shared_flight_preserves_order_across_task_workers() {
        let mut t = crossing(2048);
        let mut serial = t.clone();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        for ticks in [30, 30, 10] {
            serial.run_ticks(ticks, false).unwrap();
            pool.install(|| t.run_ticks(ticks, true)).unwrap();
            serial.assert_same_state(&t);
        }
        assert_eq!(t.census().districts, 1);
        assert!(t.census().queued > 2000);
        assert_eq!(t.work.unwrap().assigned, 2048);
    }

    #[cfg(not(debug_assertions))]
    #[test]
    #[ignore = "release mixed work and shared crossing probe"]
    fn benchmark_shifts() {
        use std::time::Instant;
        let mut s = Session::default();
        for line in include_str!("../../scenes/avenues.jsonl").lines() {
            let mut command = serde_json::from_str(line).unwrap();
            if let Command::Traffic { flows } = &mut command {
                for (i, flow) in flows.iter_mut().enumerate() {
                    flow.orders = orders();
                    if i % 8 == 0 {
                        for order in &mut flow.orders {
                            order.prepare_ticks = 7200;
                        }
                    }
                }
            }
            s.execute(command).unwrap();
        }
        for (mut t, warm) in [(s.traffic().unwrap().clone(), 6000), (crossing(8192), 1800)] {
            let mut serial = t.clone();
            t.advance(warm).unwrap();
            let mut samples = Vec::with_capacity(480);
            for _ in 0..480 {
                let start = Instant::now();
                t.advance(1).unwrap();
                samples.push(start.elapsed());
            }
            samples.sort_unstable();
            let c = t.census();
            eprintln!(
                "{c:?} [p50,p95,p99,max] {:?}",
                [50, 95, 99, 100].map(|p| samples[(samples.len() * p).div_ceil(100) - 1])
            );
            assert_eq!(c.tick, u64::from(warm) + 480);
            assert!(c.on_road > 0 && c.queued > 0 && c.work.unwrap().working > 0);
            if c.districts == 1 {
                assert!(c.queued > 8000);
                assert_eq!(c.workers_last_tick, 1);
            } else {
                assert!(c.work.unwrap().working > 2000 && c.on_road > 2000);
            }
            serial.run_ticks(warm + 480, false).unwrap();
            serial.assert_same_state(&t);
        }
    }
}
