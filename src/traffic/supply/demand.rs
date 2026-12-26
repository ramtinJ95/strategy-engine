//! Work follows demand. A place asks for a good while what is ordered from
//! it, the next inputs of its process and what those it feeds keep come to more
//! than it has and is sent. Whoever makes that good there works for as long;
//! where nobody does, the orders that bring it grow by what is short, and
//! whoever they come from asks in turn.
use super::{
    Candidate, Demand, Lane, MAX_BINS, MAX_FLOWS, Request, Supply, SupplyMap, needs::Cause,
};
use crate::traffic::{Traffic, TrafficStatus};
use arrayvec::ArrayVec;
use std::collections::BTreeMap;

const LOTS: u32 = 1024;

fn deal_orders(
    orders: &[usize],
    units: u32,
    lot: u32,
    mut has: BTreeMap<usize, u32>,
) -> Vec<(usize, u32)> {
    if orders.is_empty() || units == 0 {
        return Vec::new();
    }
    let lot = lot.saturating_mul(units / lot.saturating_mul(LOTS) + 1);
    crate::roles::deal(units, lot, orders, &mut has)
}

impl Candidate {
    /// Shift unclaimed units whose source cannot cover them onto other orders
    /// for the same target whose source has spare stock.
    pub(super) fn follow_stock(&mut self, board: &Supply) {
        let mut spare: ArrayVec<i64, MAX_BINS> = self.free.iter().map(|&n| n.into()).collect();
        for (r, &n) in board.requests.iter().zip(&self.unclaimed) {
            spare[r.source] -= i64::from(n);
        }
        let mut to_bring: Option<ArrayVec<u64, MAX_BINS>> = None;
        for from in 0..board.requests.len() {
            let Request { source, target, .. } = board.requests[from];
            let lacks = (-spare[source]).clamp(0, self.unclaimed[from].into()) as u32;
            if lacks == 0 || !board.takes_more(from) {
                continue;
            }
            let has = board.bring(target).filter_map(|id| {
                let r = &board.requests[id];
                let n = u32::try_from(spare[r.source]).unwrap_or(u32::MAX);
                let n = n.min(u32::MAX - self.units[id]);
                (spare[r.source] > 0 && n != 0 && !r.route.barred).then_some((id, n))
            });
            let has: BTreeMap<usize, u32> = has.collect();
            let all = has.values().fold(0, |all: u32, &n| all.saturating_add(n));
            let units = lacks.min(all);
            let totals = to_bring.get_or_insert_with(|| self.to_bring(board));
            let to = self.least_first(board, has.keys().copied(), totals);
            for (to, n) in deal_orders(&to, units, 1, has) {
                self.moves.push((from, to, n));
                self.units[from] -= n;
                self.unclaimed[from] -= n;
                self.units[to] += n;
                self.unclaimed[to] += n;
                if !board.requests[from].closed {
                    totals[source] -= u64::from(n);
                }
                if !board.requests[to].closed {
                    totals[board.requests[to].source] += u64::from(n);
                }
                spare[source] += i64::from(n);
                spare[board.requests[to].source] -= i64::from(n);
            }
        }
    }

    /// Work out what every process is asked for, and order what is short all
    /// the way up. Done again with nothing changed, it changes nothing.
    pub(super) fn ask(&mut self, board: &Supply) {
        self.ask_up(board);
        let jobs = board.production.iter().zip(&self.asked).zip(&self.batches);
        self.pending_output = jobs.fold(0, |sum: u32, ((job, &asked), (_, batch))| {
            let batches = asked.saturating_add(batch.is_some().into());
            sum.saturating_add(batches.saturating_mul(job.process.output.units))
        });
    }

    fn ask_up(&mut self, board: &Supply) {
        self.asked.iter_mut().for_each(|n| *n = 0);
        let mut to_bring: Option<ArrayVec<u64, MAX_BINS>> = None;
        // A pass goes one link up the chain. Rings of processes are bounded
        // by the batches each keeps inputs for, and rings of orders are cut.
        for _ in 0..=board.requests.len() + board.production.len() {
            let short = self.short(board);
            let mut more = false;
            for (job, asked) in board.production.iter().zip(&mut self.asked) {
                let n = short[job.output].max(0) as u64;
                let n = n.div_ceil(job.process.output.units.into());
                let n = u32::try_from(n).unwrap_or(u32::MAX);
                more |= *asked != n;
                *asked = n;
            }
            for (bin, &units) in short.iter().enumerate().filter(|(_, n)| **n > 0) {
                if !board.production.iter().any(|job| job.output == bin) {
                    let totals = to_bring.get_or_insert_with(|| self.to_bring(board));
                    more |= self.top_up(board, bin, units, &short, totals);
                }
            }
            if !more {
                return;
            }
        }
    }

    /// What each bin is asked for beyond what it has and is sent. Less than
    /// nothing is to spare.
    fn short(&self, board: &Supply) -> ArrayVec<i64, MAX_BINS> {
        let mut short: ArrayVec<i64, MAX_BINS> = self.free.iter().map(|&n| -i64::from(n)).collect();
        for (id, r) in board.requests.iter().enumerate().filter(|(_, r)| !r.closed) {
            short[r.source] += i64::from(self.unclaimed[id]);
            short[r.target] -= i64::from(self.units[id] - r.delivered);
        }
        for ((job, &asked), (_, batch)) in
            (board.production.iter().zip(&self.asked)).zip(&self.batches)
        {
            let next = i64::from(asked.min(job.process.batches));
            for (a, &bin) in job.process.inputs.iter().zip(&job.inputs) {
                short[bin] += next * i64::from(a.units);
            }
            if batch.is_some() {
                short[job.output] -= i64::from(job.process.output.units);
            }
        }
        for (eater, bin) in board.eating() {
            if let Some(bin) = bin {
                short[bin] += i64::from(eater.keeps);
            }
        }
        short
    }

    fn to_bring(&self, board: &Supply) -> ArrayVec<u64, MAX_BINS> {
        let mut totals: ArrayVec<u64, MAX_BINS> = (0..board.stock.len()).map(|_| 0).collect();
        for (r, &units) in board.requests.iter().zip(&self.units) {
            if !r.closed {
                totals[r.source] += u64::from(units - r.delivered);
            }
        }
        totals
    }

    /// These orders, those first whose way is open and whose source has the
    /// least still to bring to anyone, and of equals the one that was asked for
    /// the least. Else each unit that is short would go to the same one.
    fn least_first(
        &self,
        board: &Supply,
        orders: impl Iterator<Item = usize>,
        to_bring: &[u64],
    ) -> ArrayVec<usize, MAX_FLOWS> {
        let mut orders: ArrayVec<_, MAX_FLOWS> = orders.collect();
        if orders.len() > 1 {
            orders.sort_by_key(|&id| {
                let r = &board.requests[id];
                (r.route.barred, to_bring[r.source], self.units[id])
            });
        }
        orders
    }

    /// Add what a bin is short of to the orders that bring it, in lots, by
    /// the rule that dealt them out when work started.
    fn top_up(
        &mut self,
        board: &Supply,
        bin: usize,
        units: i64,
        short: &[i64],
        to_bring: &mut [u64],
    ) -> bool {
        let from = self.least_first(board, board.bring(bin), to_bring);
        if from.is_empty() {
            return false;
        }
        let units = u32::try_from(units).unwrap_or(u32::MAX);
        let made = board.production.iter().flat_map(|job| {
            let out = from
                .iter()
                .any(|&id| board.requests[id].source == job.output);
            let inputs = job.process.inputs.iter().zip(&job.inputs);
            let taken = inputs.filter(|(_, at)| **at == bin).map(|(a, _)| a.units);
            taken.chain(out.then_some(job.process.output.units))
        });
        let lot = made.max().unwrap_or(1);
        let has: BTreeMap<usize, u32> = (from.iter())
            .map(|&id| (id, short[board.requests[id].source]))
            .filter(|&(id, n)| n < 0 && !board.requests[id].route.barred)
            .map(|(id, n)| (id, u32::try_from(-n).unwrap_or(u32::MAX)))
            .collect();
        let mut more = false;
        for (id, n) in deal_orders(&from, units, lot, has) {
            let n = n.min(u32::MAX - self.units[id]);
            self.more[id] += n;
            self.units[id] += n;
            self.unclaimed[id] += n;
            if !board.requests[id].closed {
                to_bring[board.requests[id].source] += u64::from(n);
            }
            more |= n != 0;
        }
        more
    }
}

impl Traffic {
    /// A delivery out of a save goes on. The save does not hold what is asked
    /// for, and one from before work followed it goes by it from now on.
    pub(crate) fn taken_up(&mut self) {
        if let Some(board) = &mut self.supply {
            let now = board.look_asked();
            board.wake |= now.pending_output != board.pending_output
                || !now.moves.is_empty()
                || now.more.iter().any(|&n| n != 0);
        }
    }

    /// Whether orders bring a good to a site and take more, and if so whether
    /// one of them can from a place where some lies to spare.
    pub(crate) fn brings(&self, site: &str, good: &str) -> Option<bool> {
        let board = self.supply.as_ref()?;
        let spare = |id: usize| {
            let r = &board.requests[id];
            board.spare(r.source) != 0 && !r.route.barred
        };
        (board.bring(board.bin(site, good)?).map(spare)).reduce(|any, one| any || one)
    }

    /// Order more of a good for a site from those who bring it, first from
    /// where some lies to spare.
    pub(crate) fn order_more(&mut self, site: &str, good: &str, units: u32) -> Result<(), String> {
        let board = self.supply.as_mut().ok_or("start a supply trial first")?;
        let bin = board.bin(site, good).ok_or("no order brings it")?;
        if units == 0 {
            return Err("an order needs positive units".into());
        }
        let mut then = Candidate::new(board);
        let bins = 0..board.stock.len();
        let short: ArrayVec<i64, MAX_BINS> = bins.map(|at| -i64::from(board.spare(at))).collect();
        let mut to_bring = then.to_bring(board);
        then.top_up(board, bin, units.into(), &short, &mut to_bring);
        if then.more.iter().map(|&n| u64::from(n)).sum::<u64>() != u64::from(units) {
            return Err("too many units requested".into());
        }
        then.publish_orders(board);
        self.status = TrafficStatus::Running;
        Ok(())
    }

    /// Put a new order for a good on the board. It is refused, and what lacks
    /// is named, if nothing would come of it.
    pub(crate) fn order_good(
        &mut self,
        demand: Demand,
        map: &mut impl SupplyMap,
    ) -> Result<(), String> {
        if demand.units == 0 {
            return Err("an order needs positive units".into());
        }
        // Tried on a copy: a refusal leaves nothing behind.
        let mut board = self.supply.clone().ok_or("start a supply trial first")?;
        let units = demand.units;
        let id = board.order(&self.lanes, demand, map)?;
        let mut then = Candidate::new(&board);
        then.ask(&board);
        then.publish_orders(&mut board);
        let r = &board.requests[id];
        // Whoever is off can be put back. Goods that are nowhere cannot.
        let lack = board.trace(self.tick, r.target, units, &[]);
        if let (Cause::NothingComing, Some(at)) = (lack.cause, lack.at) {
            let bin = &board.stock[at];
            return Err(format!(
                "There is no {} at {}, and none is coming",
                bin.good, bin.site
            ));
        }
        (self.custody.as_mut().expect("supply trial")).more_requests(board.requests.len());
        self.supply = Some(board);
        self.status = TrafficStatus::Running;
        Ok(())
    }
}

impl Supply {
    /// Order units of a good from one place for another: more of the order
    /// between them, opened again if it closed, or else a new one. With no
    /// units it is only open. What is ordered for work stays as it is.
    pub(super) fn order(
        &mut self,
        lanes: &[Lane],
        demand: Demand,
        map: &mut impl SupplyMap,
    ) -> Result<usize, String> {
        let units = demand.units;
        let pair =
            |d: &Demand| (&d.from, &d.to, &d.good) == (&demand.from, &demand.to, &demand.good);
        let at = (0..self.requests.len())
            .find(|&id| pair(&self.requests[id].demand) && !self.for_work(id));
        if at.is_none_or(|id| self.requests[id].closed) {
            if at.is_none() && self.requests.len() == MAX_FLOWS {
                return Err("this delivery has no room for more orders".into());
            }
            let new = Request::compile(demand, &mut self.stock, map)?;
            let Some(id) = at else {
                self.wake = true;
                return Ok(self.add_request(lanes, new));
            };
            let old = &mut self.requests[id];
            (old.route, old.shut_by, old.closed) = (new.route, None, false);
            self.choose(lanes);
        }
        let id = at.expect("found above");
        if units != 0 {
            self.reorder(id, units)?;
        }
        Ok(id)
    }

    /// Put an order on the board, for the crews at the place it comes from.
    pub(in crate::traffic) fn add_request(&mut self, lanes: &[Lane], request: Request) -> usize {
        let id = self.requests.len();
        let crews = lanes.iter().zip(&mut self.choices);
        let theirs = |lane: &Lane| !lane.stays() && lane.flow.from == request.demand.from;
        for (_, ids) in crews.filter(|(lane, _)| theirs(lane)) {
            ids.push(id);
        }
        self.requests.push(request);
        id
    }

    /// Work out again what every process is asked for, without an order.
    pub(super) fn look_asked(&mut self) -> Candidate {
        let mut now = Candidate::new(self);
        now.follow_stock(self);
        now.ask(self);
        for (job, &asked) in self.production.iter_mut().zip(&now.asked) {
            job.asked = asked;
        }
        now
    }

    pub(in crate::traffic) fn bin(&self, site: &str, good: &str) -> Option<usize> {
        (self.stock.iter()).position(|b| b.site == site && b.good == good)
    }

    /// How much lies in a bin that no order is still to take.
    pub(in crate::traffic) fn spare(&self, bin: usize) -> u32 {
        let theirs = self.requests.iter().filter(|r| r.source == bin);
        let taken = theirs.map(|r| r.unclaimed).sum();
        self.stock[bin].units.saturating_sub(taken)
    }

    /// The orders that bring goods to a bin and take more, but for those that
    /// would only bring its own goods round to it.
    fn bring(&self, bin: usize) -> impl Iterator<Item = usize> {
        (0..self.requests.len()).filter(move |&id| {
            self.requests[id].target == bin
                && self.takes_more(id)
                && !self.comes_from(self.requests[id].source, bin)
        })
    }

    /// Whether orders bring the goods of one bin on from another.
    fn comes_from(&self, bin: usize, other: usize) -> bool {
        let mut seen = ArrayVec::<usize, MAX_BINS>::new();
        seen.push(bin);
        let mut next = 0;
        while let Some(&at) = seen.get(next) {
            if at == other {
                return true;
            }
            next += 1;
            for r in self.requests.iter().filter(|r| r.target == at && !r.closed) {
                if !seen.contains(&r.source) {
                    seen.push(r.source);
                }
            }
        }
        false
    }
}
