//! Dynamic freight state only. The supply compiler owns crews, request
//! routes, bins and station recipes, including their stable index order.
use super::*;
use crate::{Command, journal::bounded, traffic::custody};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::traffic) struct Freight {
    #[serde(deserialize_with = "bounded::<_, _, MAX_BINS>")]
    free: Vec<u32>,
    #[serde(deserialize_with = "bounded::<_, _, MAX_FLOWS>")]
    requests: Vec<(u32, u32)>, // unclaimed, delivered
    #[serde(deserialize_with = "bounded::<_, _, MAX_FLOWS>")]
    jobs: Vec<(u32, Option<u64>)>,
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
            jobs: b.production.iter().map(|p| (p.finished, p.due)).collect(),
            crews: t
                .lanes
                .iter()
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

    pub(in crate::traffic) fn apply<'a>(
        self,
        t: &mut Traffic,
        tick: u64,
        orders: impl Iterator<Item = &'a Command>,
    ) -> Result<(), String> {
        let b = t.supply.as_mut().unwrap();
        let n = t.lanes.len();
        if self.crews.len() != n
            || self.free.len() != b.stock.len()
            || self.jobs.len() != b.production.len()
            || self.requests.len() != b.requests.len()
        {
            return Err("supply checkpoint count mismatch".into());
        }

        // Reconcile each bin, not just the global total. Wide signed
        // intermediates permit debits before their corresponding credits.
        let mut balance = vec![0i128; b.stock.len()];
        let mut add = |item: &Stock| -> Result<(), String> {
            let i = b
                .stock
                .iter()
                .position(|s| s.site == item.site && s.good == item.good)
                .ok_or("unknown checkpoint bin")?;
            balance[i] += i128::from(item.units);
            Ok(())
        };
        for s in &b.initial_stock {
            add(s)?;
        }
        for order in orders {
            match order {
                Command::Restock { stock } => add(stock)?,
                Command::Reorder { request, units } => {
                    let r = b
                        .requests
                        .get_mut(*request)
                        .ok_or("unknown checkpoint request")?;
                    r.demand.units = r
                        .demand
                        .units
                        .checked_add(*units)
                        .ok_or("checkpoint demand overflow")?;
                }
                _ => return Err("unsupported supply checkpoint order".into()),
            }
        }
        b.next_due = None;
        b.pending_output = 0;
        for (p, (finished, due)) in b.production.iter_mut().zip(self.jobs) {
            if finished > p.process.batches
                || due.is_some_and(|d| {
                    finished == p.process.batches
                        || d <= tick
                        || d - tick > u64::from(p.process.ticks)
                })
            {
                return Err("invalid checkpoint station timer".into());
            }
            p.finished = finished;
            p.due = due;
            if let Some(d) = due {
                b.next_due = Some(b.next_due.map_or(d, |old| old.min(d)));
            }
            b.pending_output += p.remaining_output().unwrap();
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
            l.restart(
                people.split_off_mut(..usize::from(l.flow.count)).unwrap(),
                c.started,
            );
            l.yield_to = c.yield_to;
        }

        let mut total = 0u64;
        for ((r, (unclaimed, delivered)), held) in
            b.requests.iter_mut().zip(self.requests).zip(outstanding)
        {
            if delivered
                .checked_add(held)
                .and_then(|v| v.checked_add(unclaimed))
                != Some(r.demand.units)
            {
                return Err("checkpoint demand balance mismatch".into());
            }
            r.unclaimed = unclaimed;
            r.delivered = delivered;
            total += u64::from(held);
            balance[r.source] -= i128::from(r.demand.units - unclaimed);
            balance[r.target] += i128::from(delivered);
        }
        for ((bin, free), expected) in b.stock.iter_mut().zip(self.free).zip(balance) {
            if i128::from(free) != expected {
                return Err("checkpoint bin balance mismatch".into());
            }
            bin.units = free;
            total += u64::from(free);
        }
        if total != u64::from(self.total) || self.total.checked_add(b.pending_output).is_none() {
            return Err("checkpoint stock total mismatch".into());
        }
        b.total = self.total;
        b.wake = self.wake;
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
