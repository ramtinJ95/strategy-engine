//! Dynamic freight state only. The supply compiler owns crews, request
//! routes, bins and station recipes, including their stable index order.
use super::*;
use crate::{state::bounded, traffic::checkpoint::Folds, traffic::custody};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::traffic) struct Freight {
    #[serde(deserialize_with = "bounded::<_, _, MAX_BINS>")]
    free: Vec<u32>,
    #[serde(deserialize_with = "bounded::<_, _, MAX_FLOWS>")]
    requests: Vec<(u32, u32)>, // unclaimed, delivered
    #[serde(deserialize_with = "bounded::<_, _, MAX_FLOWS>")]
    jobs: Vec<(u32, Option<u64>)>, // finished, due
    #[serde(deserialize_with = "bounded::<_, _, MAX_FLOWS>")]
    crews: Vec<Trip>,
    total: u32,
    wake: bool,
    custody: custody::Snapshot,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trip {
    route: usize,
    active: u16,
    credited: u16,
    returning: bool,
    started: u64,
    yield_to: Option<usize>,
}

impl Freight {
    // 89 bytes outside custody and the four arrays' contents. Count a
    // comma per bin, request, job and crew, then remove the four final ones.
    pub(in crate::traffic) const MAX_BYTES: usize =
        89 + custody::Snapshot::MAX_BYTES + MAX_BINS * 11 + MAX_FLOWS * (24 + 34 + 144) - 4;

    #[cfg(test)]
    pub(in crate::traffic) fn widest() -> Self {
        Self {
            free: vec![u32::MAX; MAX_BINS],
            requests: vec![(u32::MAX, u32::MAX); MAX_FLOWS],
            jobs: vec![(u32::MAX, Some(u64::MAX)); MAX_FLOWS],
            crews: (0..MAX_FLOWS)
                .map(|_| Trip {
                    route: usize::MAX,
                    active: u16::MAX,
                    credited: u16::MAX,
                    returning: false,
                    started: u64::MAX,
                    yield_to: Some(usize::MAX),
                })
                .collect(),
            total: u32::MAX,
            wake: false,
            custody: custody::Snapshot::widest(),
        }
    }

    pub(in crate::traffic) fn capture(t: &Traffic, b: &Supply) -> Self {
        let route = |i: usize, l: &Lane| match &l.delivery {
            Some(d) => d.request,
            // Idle crews retain the last destination, not necessarily the first.
            None => *b.choices[i]
                .iter()
                .find(|&&id| b.requests[id].demand.to == l.flow.to)
                .unwrap(),
        };
        Self {
            free: b.stock.iter().map(|s| s.units).collect(),
            requests: b
                .requests
                .iter()
                .map(|r| (r.unclaimed, r.delivered))
                .collect(),
            jobs: b
                .production
                .iter()
                .map(|p| {
                    let due = p.batch.map(|batch| match batch {
                        Batch::Runs { due } => due,
                        Batch::Waits { .. } => {
                            unreachable!("nobody leaves their work in a resident session")
                        }
                    });
                    (p.finished, due)
                })
                .collect(),
            crews: t
                .lanes
                .iter()
                .take(b.choices.len())
                .enumerate()
                .map(|(i, l)| Trip {
                    route: route(i, l),
                    active: l.active,
                    credited: l.delivery.as_ref().map_or(0, |d| d.credited),
                    returning: l.returning,
                    started: l.started_at,
                    yield_to: l.yield_to,
                })
                .collect(),
            total: b.total,
            wake: b.wake,
            custody: t.custody.as_ref().unwrap().snapshot(),
        }
    }

    pub(in crate::traffic) fn apply(
        self,
        t: &mut Traffic,
        tick: u64,
        folds: &Folds,
    ) -> Result<(), String> {
        // Demand only grows. Stock can also be spent between restocks, so
        // reconcile that separately rather than restocking the fresh trial.
        let b = t.supply.as_ref().unwrap();
        if folds.reordered.len() != b.requests.len() || folds.restocked.len() != b.stock.len() {
            return Err("checkpoint fold count mismatch".into());
        }
        for (request, &units) in folds.reordered.iter().enumerate() {
            if units != 0 {
                t.reorder(request, units)?;
            }
        }
        let b = t.supply.as_mut().unwrap();
        let n = b.choices.len();
        if self.crews.len() != n
            || self.free.len() != b.stock.len()
            || self.jobs.len() != b.production.len()
            || self.requests.len() != b.requests.len()
        {
            return Err("supply checkpoint count mismatch".into());
        }

        // Reconcile each bin, not just the global total. Wide signed
        // intermediates permit debits before their corresponding credits.
        let mut balance: Vec<i128> = folds.restocked.iter().map(|&units| units as i128).collect();
        for item in &b.initial_stock {
            let i = b
                .stock
                .iter()
                .position(|s| s.site == item.site && s.good == item.good)
                .ok_or("unknown checkpoint bin")?;
            balance[i] += i128::from(item.units);
        }
        b.restocked = (folds.restocked.iter().enumerate())
            .filter(|&(_, &units)| units != 0)
            .map(|(bin, &units)| Ok((bin, units.try_into().map_err(|_| "too much restocked")?)))
            .collect::<Result<_, &str>>()?;
        b.next_due = None;
        for (p, (finished, due)) in b.production.iter_mut().zip(self.jobs) {
            if due.is_some_and(|d| d <= tick || d - tick > u64::from(p.process.ticks)) {
                return Err("invalid checkpoint station timer".into());
            }
            p.finished = finished;
            p.batch = due.map(|due| Batch::Runs { due });
            if let Some(d) = due {
                b.next_due = Some(b.next_due.map_or(d, |old| old.min(d)));
            }
            balance[p.output] += i128::from(finished) * i128::from(p.process.output.units);
            for (&bin, a) in p.inputs.iter().zip(&p.process.inputs) {
                balance[bin] -=
                    (i128::from(finished) + i128::from(due.is_some())) * i128::from(a.units);
            }
        }

        let mut outstanding = vec![0u32; b.requests.len()];
        let mut people = t.agents.as_mut_slice();
        for (i, (l, c)) in t.lanes.iter_mut().zip(self.crews).enumerate() {
            if !b.choices[i].contains(&c.route)
                || c.active > l.flow.count
                || c.credited > c.active
                || c.started > tick
                || c.yield_to.is_some_and(|j| j >= n || j == i)
                || (c.returning && (c.active == 0 || c.credited != c.active))
            {
                return Err("invalid checkpoint crew claim".into());
            }
            let r = &b.requests[c.route];
            outstanding[c.route] += u32::from(c.active - c.credited);
            l.flow.to.clone_from(&r.demand.to);
            l.leg.clone_from(&r.route.leg);
            l.reverse.clone_from(&r.route.reverse);
            if c.returning {
                std::mem::swap(&mut l.leg, l.reverse.as_mut().unwrap());
            }
            l.returning = c.returning;
            l.active = c.active;
            l.delivery = (c.active != 0).then_some(Delivery {
                request: c.route,
                credited: c.credited,
            });
            let crew = people.split_off_mut(..usize::from(l.flow.count)).unwrap();
            l.restart(crew, c.started);
            l.yield_to = c.yield_to;
        }

        // An order grows by what its place is short of, and hands units on to
        // another for the same place. Together they never come to less.
        let ordered = |b: &Supply| {
            let mut all = vec![0u64; b.stock.len()];
            for r in &b.requests {
                all[r.target] += u64::from(r.demand.units);
            }
            all
        };
        let planned = ordered(b);
        let mut total = 0u64;
        for ((r, (unclaimed, delivered)), held) in
            b.requests.iter_mut().zip(self.requests).zip(outstanding)
        {
            let demand = u64::from(delivered) + u64::from(held) + u64::from(unclaimed);
            r.demand.units =
                u32::try_from(demand).map_err(|_| "checkpoint demand balance mismatch")?;
            r.unclaimed = unclaimed;
            r.delivered = delivered;
            total += u64::from(held);
            balance[r.source] -= i128::from(r.demand.units - unclaimed);
            balance[r.target] += i128::from(delivered);
        }
        if ordered(b)
            .iter()
            .zip(&planned)
            .any(|(now, then)| now < then)
        {
            return Err("checkpoint demand balance mismatch".into());
        }
        for ((bin, free), expected) in b.stock.iter_mut().zip(self.free).zip(balance) {
            if i128::from(free) != expected {
                return Err("checkpoint bin balance mismatch".into());
            }
            bin.units = free;
            total += u64::from(free);
        }
        if total != u64::from(self.total) {
            return Err("checkpoint stock total mismatch".into());
        }
        b.total = self.total;
        b.wake = self.wake;
        b.pending_output = b.look_asked().pending_output;
        t.custody.as_mut().unwrap().restore(self.custody, b, tick)
    }
}

impl Lane {
    pub(in crate::traffic) fn restore_manifest(&mut self, carried: u32) -> Result<(), String> {
        self.manifest = None;
        if let Some(d) = &self.delivery {
            if !self.returning && d.credited != self.arrived {
                return Err("checkpoint credit mismatch".into());
            }
            let delivered = u32::from(d.credited);
            let at_source = u32::from(self.active) - delivered - carried;
            self.manifest = Some(Manifest {
                at_source,
                carried,
                delivered,
            });
        }
        Ok(())
    }
}
