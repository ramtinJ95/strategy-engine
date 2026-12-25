//! Whether a delivery fits together, before a save of it and after a load:
//! every index points at something, and what was ordered and what lies about
//! add up.
use super::{Agent, Lane, MAX_AGENTS, MAX_FLOWS, State, Supply, Traffic, walk::Walk};
use std::collections::BTreeMap;

fn check(holds: bool, what: impl FnOnce() -> String) -> Result<(), String> {
    holds.then_some(()).ok_or_else(what)
}

impl Traffic {
    pub(crate) fn sound(&self) -> Result<(), String> {
        let all = self.agents.len();
        check(self.lanes.len() <= MAX_FLOWS && all <= MAX_AGENTS, || {
            "there are more crews or people than one delivery has".into()
        })?;
        let mut people = self.agents.as_slice();
        for (i, lane) in self.lanes.iter().enumerate() {
            let crew = people
                .split_off(..usize::from(lane.flow.count))
                .filter(|crew| crew.iter().all(|a| a.lane == Some(i)))
                .ok_or_else(|| format!("crew {i} is not all there"))?;
            check(lane.fits(crew, self.lanes.len(), all), || {
                format!("crew {i} is on no road of its own")
            })?;
        }
        for (i, a) in self.agents.iter().enumerate() {
            let walks = (a.walk.as_ref()).map_or(a.lane.is_some() || a.fallen.is_some(), |walk| {
                walk.fits(all)
            });
            check(walks, || format!("person {i} is on no way of their own"))?;
        }
        check(people.iter().all(|a| a.lane.is_none()), || {
            "someone is on a crew that is not there".into()
        })?;
        check(self.changes_fit(), || {
            "someone is to have a job that is not free".into()
        })?;
        match (&self.supply, &self.custody) {
            (Some(board), Some(custody)) => {
                board.sound(&self.lanes)?;
                let mut held = vec![0; board.requests.len()];
                for lane in &self.lanes {
                    if let Some(delivery) = &lane.delivery {
                        held[delivery.request] += lane.under_way();
                    }
                }
                check(custody.fits(all, &held), || {
                    "its loads are in the wrong hands".into()
                })
            }
            (None, None) => Ok(()),
            _ => Err("its stock and its loads are not both there".into()),
        }
    }
}

impl Lane {
    pub(super) fn under_way(&self) -> u32 {
        self.manifest
            .as_ref()
            .map_or(0, |m| m.at_source + m.carried)
    }

    fn fits(&self, crew: &[Agent], lanes: usize, people: usize) -> bool {
        self.active <= self.flow.count
            && self.yield_to.is_none_or(|lane| lane < lanes)
            && self.yield_walker.is_none_or(|person| person < people)
            && crew.iter().all(|a| {
                let leg = match a.tail.map(|slot| self.tails.get(slot)) {
                    Some(None) => return false,
                    // Whoever is in needs the road they came by no more.
                    Some(Some(tail)) if a.state != State::Arrived => tail.leg.as_deref(),
                    _ => Some(&*self.leg),
                };
                // How far along it they are says nothing once they are off it.
                leg.is_some_and(|leg| a.position.is_none() || a.next <= leg.forecast.points.len())
                    && (a.task.as_ref()).is_none_or(|task| task.order < self.flow.orders.len())
            })
    }
}

impl Walk {
    fn fits(&self, people: usize) -> bool {
        self.next <= self.way.leg.forecast.points.len()
            && self.waits_for.is_none_or(|person| person < people)
    }
}

impl Supply {
    fn sound(&self, lanes: &[Lane]) -> Result<(), String> {
        let bins = self.stock.len();
        let bin = |at: usize| at < bins;
        let order = |at: usize| at < self.requests.len();
        let fits = bins <= super::MAX_BINS
            && self.requests.len() <= MAX_FLOWS
            && self.choices.len() <= lanes.len()
            && self.choices.iter().flatten().all(|&id| order(id))
            && lanes
                .iter()
                .flat_map(|l| &l.delivery)
                .all(|d| order(d.request))
            && self.requests.iter().all(|r| bin(r.source) && bin(r.target))
            && self.needs.iter().all(|n| bin(n.bin))
            && (self.eaters.iter().filter_map(|e| e.at)).all(|at| at < self.needs.len())
            && (self.restocked.keys().chain(self.discarded.keys())).all(|&at| bin(at))
            && self.arrived.iter().all(|&(id, _)| order(id))
            && (self.lost.iter())
                .flat_map(|l| {
                    l.counts_for()
                        .into_iter()
                        .chain(l.ticket.map(|t| t.request))
                })
                .all(order)
            && self.works.iter().all(|build| {
                build.requests.len() == build.takes.goods.len()
                    && build.requests.iter().all(|&id| order(id))
            })
            && self.production.iter().all(|job| {
                job.crew.is_none_or(|crew| crew < lanes.len())
                    && job.inputs.len() == job.process.inputs.len()
                    && job.inputs.iter().all(|&at| bin(at))
                    && bin(job.output)
            })
            && self.released.iter().all(|gone| {
                gone.orders.iter().all(|&(id, ..)| order(id))
                    && gone.needs.iter().all(|&(id, _)| id < self.needs.len())
                    && gone.stock.iter().all(|&(id, _)| bin(id))
            })
            && self.misses.iter().all(|m| {
                ([m.bin, m.at].into_iter().flatten()).all(bin)
                    && [m.order, m.stopped].into_iter().flatten().all(order)
                    && m.by.map_or(m.bin.is_some(), |id| id < self.eaters.len())
            });
        check(fits, || {
            "its ledger names something that is not there".into()
        })?;

        let under_way = |id: usize| -> u64 {
            (lanes.iter())
                .filter(|l| l.delivery.as_ref().is_some_and(|d| d.request == id))
                .map(|l| u64::from(l.under_way()))
                .sum()
        };
        for (id, r) in self.requests.iter().enumerate() {
            let taken_up = self.lost.iter().filter(|l| l.counts_for() == Some(id));
            let parts = u64::from(r.unclaimed)
                + u64::from(r.delivered)
                + under_way(id)
                + taken_up.count() as u64;
            check(parts == u64::from(r.demand.units), || {
                let crate::traffic::Demand {
                    good, to, units, ..
                } = &r.demand;
                format!("{units} {good} are ordered for {to}, and {parts} accounted for")
            })?;
        }
        let there = (self.stock.iter().map(|b| u64::from(b.units)).sum::<u64>())
            + (0..self.requests.len()).map(under_way).sum::<u64>()
            + self.lost.iter().filter(|l| l.carried()).count() as u64;
        check(there == u64::from(self.total), || {
            format!("there are {there} units, and {} on the books", self.total)
        })?;

        // What there is of each good, less what came in and was not used up.
        let mut goods = BTreeMap::<&str, i128>::new();
        let mut count = |good, units: i128| *goods.entry(good).or_default() += units;
        for bin in &self.stock {
            count(&bin.good, bin.units.into());
        }
        for (id, r) in self.requests.iter().enumerate() {
            count(&r.demand.good, under_way(id).into());
        }
        for item in &self.initial_stock {
            count(&item.good, -i128::from(item.units));
        }
        for (&at, &units) in &self.restocked {
            count(&self.stock[at].good, -i128::from(units));
        }
        for job in &self.production {
            let made = i128::from(job.finished);
            let begun = made + i128::from(job.batch.is_some());
            let output = &job.process.output;
            count(&output.good, -made * i128::from(output.units));
            for input in &job.process.inputs {
                count(&input.good, begun * i128::from(input.units));
            }
        }
        for need in &self.needs {
            count(&need.good, need.used.into());
        }
        for build in &self.works {
            for (&id, takes) in build.requests.iter().zip(&build.takes.goods) {
                let gone = match (build.open(), build.used_goods()) {
                    (true, true) => takes.units,
                    (true, false) => 0,
                    // All that came for it, used or not.
                    (false, _) => self.requests[id].delivered,
                };
                count(&takes.good, gone.into());
            }
        }
        // One from an earlier delivery is none of these until it is brought.
        for loss in (self.lost.iter()).filter(|l| l.out() && l.ticket.is_some()) {
            count(&loss.good, 1);
        }
        for &(at, units) in self.released.iter().flat_map(|gone| &gone.stock) {
            count(&self.stock[at].good, units.into());
        }
        for (&at, &units) in &self.discarded {
            count(&self.stock[at].good, units.into());
        }
        let off = goods.iter().find(|&(_, &units)| units != 0);
        off.map_or(Ok(()), |(good, units)| {
            let how = if *units < 0 { "missing" } else { "too many" };
            let units = units.unsigned_abs();
            Err(format!("its {good} does not add up, {units} {how}"))
        })
    }
}
