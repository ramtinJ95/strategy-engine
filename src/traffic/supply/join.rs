//! A delivery follows the layout while it runs. An edit makes the plan anew by
//! the rule that work starts by, and what differs from the plan before it is
//! ordered, or no longer: what somebody has claimed stays as it is.
use super::{
    super::{
        Agent, Lane, MAX_AGENTS, MAX_FLOWS, Traffic, TrafficStatus, priority, space::Districts,
    },
    Demand, Request, Station, Stock, Supply, SupplyMap, SupplyPlan, bin,
};
use crate::Role;
use std::collections::{BTreeMap, BTreeSet};

/// The work that a layout has.
pub(crate) struct Layout {
    pub plan: SupplyPlan,
    pub roles: BTreeMap<String, Role>,
    /// Pairs of buildings with no way between them that a load can take.
    pub cut: BTreeSet<[String; 2]>,
}

/// What an edit does to the building it is about.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Joins<'a> {
    pub id: &'a str,
    /// The delivery gets back what it had of it before.
    pub returns: bool,
}

/// Why the delivery cannot follow.
pub(crate) enum Unjoined {
    NoWay([String; 2], String),
    Full,
}

impl std::fmt::Display for Unjoined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoWay(_, why) => f.write_str(why),
            Self::Full => f.write_str("this delivery has no room for more work · End it first"),
        }
    }
}

/// Orders of a good that make up for each other: whoever keeps it takes what
/// one place makes, and whoever needs it takes from any that has it.
type Group = (bool, String, String);
type Orders = BTreeMap<Group, BTreeMap<[String; 2], u32>>;

impl Layout {
    fn group(&self, d: &Demand) -> Group {
        let keeps = |role: &Role| role.entry().keeps.contains(&d.good);
        let kept = self.roles.get(&d.to).is_some_and(keeps);
        let at = if kept { &d.from } else { &d.to };
        (kept, at.clone(), d.good.clone())
    }

    fn orders(&self) -> Orders {
        let mut all = Orders::new();
        for d in &self.plan.requests {
            let pairs = all.entry(self.group(d)).or_default();
            *pairs.entry([d.from.clone(), d.to.clone()]).or_default() += d.units;
        }
        all
    }
}

impl Supply {
    fn order_of(&self, [from, to]: &[String; 2], good: &str) -> Option<usize> {
        let same = |d: &Demand| (&d.from, &d.to, d.good.as_str()) == (from, to, good);
        self.requests.iter().position(|r| same(&r.demand))
    }

    /// Order so much more. An order that closed opens again.
    fn order(
        &mut self,
        pair: &[String; 2],
        good: &str,
        units: u32,
        map: &mut impl SupplyMap,
    ) -> Result<(), Unjoined> {
        let at = self.order_of(pair, good);
        let open = at.filter(|&i| !self.requests[i].closed);
        let i = if let Some(i) = open {
            i
        } else {
            let [from, to] = pair.clone();
            let good = good.to_owned();
            let demand = Demand {
                from,
                to,
                good,
                units: 0,
            };
            let new = Request::compile(demand, &mut self.stock, map)
                .map_err(|why| Unjoined::NoWay(pair.clone(), why))?;
            if let Some(i) = at {
                let r = &mut self.requests[i];
                (r.route, r.closed) = (new.route, false);
                i
            } else if self.requests.len() == MAX_FLOWS {
                return Err(Unjoined::Full);
            } else {
                self.requests.push(new);
                self.requests.len() - 1
            }
        };
        let r = &mut self.requests[i];
        r.demand.units = r.demand.units.checked_add(units).ok_or(Unjoined::Full)?;
        r.unclaimed += units;
        Ok(())
    }

    /// Order so much less, as far as nobody has claimed it. How much that is.
    fn unorder(&mut self, pair: &[String; 2], good: &str, units: u32) -> u32 {
        let Some(i) = self.order_of(pair, good) else {
            return 0;
        };
        let r = &mut self.requests[i];
        let less = units.min(r.unclaimed);
        r.unclaimed -= less;
        r.demand.units -= less;
        r.closed |= r.demand.units == 0;
        less
    }

    /// Which orders each crew of carriers can take.
    pub(in crate::traffic) fn choose(&mut self, lanes: &[Lane]) {
        let ids = |lane: &Lane| {
            let theirs = |r: &Request| !r.closed && r.demand.from == lane.flow.from;
            let all = self.requests.iter().enumerate();
            all.filter(|(_, r)| !lane.stays() && theirs(r))
                .map(|(id, _)| id)
                .collect()
        };
        self.choices = lanes.iter().map(ids).collect();
    }

    /// How much of a good a place will have beyond what is still to be taken
    /// from there.
    fn over(&self, site: &str, good: &str) -> i64 {
        let here = |s: &str, g: &str| s == site && g == good;
        let lies = self.stock.iter().filter(|b| here(&b.site, &b.good));
        let made = (self.production.iter())
            .filter(|p| here(&p.process.site, &p.process.output.good))
            .map(|p| i64::from(p.remaining_output().unwrap_or(u32::MAX)));
        let orders = self.requests.iter().map(|r| {
            let d = &r.demand;
            if here(&d.to, &d.good) {
                i64::from(d.units - r.delivered)
            } else if here(&d.from, &d.good) {
                -i64::from(r.unclaimed)
            } else {
                0
            }
        });
        lies.map(|b| i64::from(b.units)).sum::<i64>() + made.sum::<i64>() + orders.sum::<i64>()
    }

    fn reorder_for(
        &mut self,
        before: &Layout,
        after: &Layout,
        joins: Joins<'_>,
        gone: &BTreeSet<&str>,
        map: &mut impl SupplyMap,
    ) -> Result<(), Unjoined> {
        let (mut old, mut new) = (before.orders(), after.orders());
        let open: BTreeSet<Group> = (self.requests.iter().enumerate())
            .filter(|(i, r)| !r.closed && !self.for_work(*i))
            .map(|(_, r)| match before.roles.contains_key(&r.demand.to) {
                true => before.group(&r.demand),
                false => after.group(&r.demand),
            })
            .collect();
        // What the places that keep a good are sent says what they have to
        // give, so theirs come first.
        let mut groups: Vec<Group> = old.keys().chain(new.keys()).cloned().collect();
        groups.sort_by(|a, b| (!a.0, a).cmp(&(!b.0, b)));
        groups.dedup();
        for group in groups {
            let good = group.2.as_str();
            let mut was = old.remove(&group).unwrap_or_default();
            let mut now = new.remove(&group).unwrap_or_default();
            if !open.contains(&group) {
                // Nothing of it was ever ordered, or all that was is closed.
                was.clear();
            } else if was.is_empty() {
                continue;
            }
            let sum =
                |orders: &BTreeMap<_, u32>| orders.values().map(|&n| i64::from(n)).sum::<i64>();
            let mut left = sum(&now) - sum(&was);
            now.retain(|[_, to], _| !(joins.returns && to == joins.id));
            for (pair, &units) in &was {
                let less = match pair.iter().any(|at| gone.contains(at.as_str())) {
                    true => u32::MAX,
                    false => units.saturating_sub(now.get(pair).copied().unwrap_or(0)),
                };
                left += i64::from(self.unorder(pair, good, less));
            }
            for (pair, &units) in &now {
                let more = units.saturating_sub(was.get(pair).copied().unwrap_or(0));
                let more = i64::from(more).min(left).max(0);
                if more != 0 {
                    self.order(pair, good, more as u32, map)?;
                    left -= more;
                }
            }
            if let Some((pair, _)) = now.first_key_value().filter(|_| left > 0) {
                self.order(pair, good, left as u32, map)?;
            }
        }
        Ok(())
    }

    /// Nobody waits for goods from a place that will not have them while
    /// another has some over: part of them may have gone there already.
    fn share_out(&mut self, after: &Layout, map: &mut impl SupplyMap) -> Result<(), Unjoined> {
        for i in (0..self.requests.len()).rev() {
            let Demand { from, to, good, .. } = self.requests[i].demand.clone();
            if self.for_work(i) || after.group(&self.requests[i].demand).0 {
                continue;
            }
            loop {
                let short = -self.over(&from, &good);
                let units = i64::from(self.requests[i].unclaimed).min(short);
                if units <= 0 {
                    break;
                }
                let gives = (after.plan.requests.iter()).filter(|d| d.good == good);
                let other = gives
                    .map(|d| &d.from)
                    .filter(|at| **at != to && !after.cut.contains(&[(*at).clone(), to.clone()]))
                    .map(|at| (self.over(at, &good), at))
                    .max_by_key(|(over, _)| *over);
                let Some((over, at)) = other.filter(|(over, _)| *over > 0) else {
                    break;
                };
                let units =
                    self.unorder(&[from.clone(), to.clone()], &good, units.min(over) as u32);
                self.order(&[at.clone(), to.clone()], &good, units, map)?;
            }
        }
        Ok(())
    }

    /// Goods that come with a building.
    fn bring(&mut self, item: &Stock) -> Result<(), Unjoined> {
        self.total = (self.total.checked_add(item.units))
            .filter(|n| n.checked_add(self.pending_output).is_some())
            .ok_or(Unjoined::Full)?;
        let bin = bin(&mut self.stock, &item.site, &item.good);
        self.stock[bin].units += item.units;
        *self.restocked.entry(bin).or_default() += u64::from(item.units);
        Ok(())
    }

    fn ever_had(&self, item: &Stock) -> bool {
        let same = |s: &Stock| s.site == item.site && s.good == item.good;
        self.initial_stock.iter().any(same)
            || (self.restocked.keys()).any(|&bin| same(&self.stock[bin]))
    }

    fn drop_site(&mut self, id: &str) {
        for job in self.production.iter().filter(|p| p.process.site == id) {
            self.pending_output -= job.remaining_output().expect("counted at its start");
        }
        self.production.retain(|p| p.process.site != id);
        self.end_needs(id);
        for (i, bin) in (self.stock.iter_mut().enumerate()).filter(|(_, bin)| bin.site == id) {
            let units = std::mem::take(&mut bin.units);
            self.total -= units;
            if units != 0 {
                *self.discarded.entry(i).or_default() += u64::from(units);
            }
        }
    }
}

impl Traffic {
    /// Take the delivery from one layout to the next. After an error it is
    /// not to be used any more.
    pub(crate) fn follow_layout(
        &mut self,
        before: &Layout,
        after: &Layout,
        joins: Joins<'_>,
        map: &mut impl SupplyMap,
    ) -> Result<(), Unjoined> {
        let tick = self.tick;
        let changed = |(id, role): &(&String, &Role)| after.roles.get(*id) != Some(*role);
        let gone = before.roles.iter().filter(changed);
        let gone: BTreeSet<&str> = gone.map(|(id, _)| id.as_str()).collect();
        let board = self.supply.as_mut().expect("a delivery");
        board.reorder_for(before, after, joins, &gone, map)?;
        for id in &gone {
            board.drop_site(id);
        }
        board.choose(&self.lanes);
        self.drop_crews(&gone)?;

        let board = self.supply.as_mut().expect("a delivery");
        let full = |_| Unjoined::Full;
        let mut stations = Vec::new();
        for process in &after.plan.production {
            let same = |p: &Station| {
                p.process.site == process.site && p.process.output.good == process.output.good
            };
            if board.production.iter().any(same) {
                continue;
            }
            if board.production.len() == MAX_FLOWS {
                return Err(Unjoined::Full);
            }
            let job = Station::compile(map, &mut board.stock, process.clone()).map_err(full)?;
            board.pending_output = (job.remaining_output())
                .and_then(|n| board.pending_output.checked_add(n))
                .ok_or(Unjoined::Full)?;
            if process.workers > 0 {
                let doorstep = map.doorstep(&process.site).map_err(full)?;
                stations.push((
                    board.production.len(),
                    Lane::staying(doorstep, process.workers),
                ));
            }
            board.production.push(job);
        }
        for item in after.plan.stock.iter().chain(&after.plan.kept) {
            let new = item.site == joins.id;
            if new && !joins.returns || !new && !board.ever_had(item) {
                board.bring(item)?;
            }
        }
        board.share_out(after, map)?;
        for need in &after.plan.needs {
            // One that a card or a script ended stays so.
            let known = (board.needs.iter()).any(|n| n.site == need.site && n.good == need.good);
            let new = need.site == joins.id;
            if new && !joins.returns || !new && !known {
                let schedule = Some(need.schedule);
                (board.set_need(tick, &need.site, &need.good, schedule, &|_| true))
                    .map_err(full)?;
            }
        }
        let mut crews = Vec::new();
        for crew in after.plan.crews.iter().filter(|c| c.count > 0) {
            let theirs = |r: &&Request| !r.closed && r.demand.from == crew.home;
            let mut carriers = self.lanes.iter().filter(|l| !l.stays());
            if carriers.all(|l| l.flow.from != crew.home)
                && let Some(first) = board.requests.iter().find(theirs)
            {
                let mut lane = first.route.clone();
                lane.flow.count = crew.count;
                crews.push(lane);
            }
        }
        for lane in crews {
            self.add_crew(lane)?;
        }
        for (job, lane) in stations {
            let crew = self.add_crew(lane)?;
            self.supply.as_mut().expect("a delivery").production[job].crew = Some(crew);
        }
        self.crews_changed();
        Ok(())
    }

    /// Whether nothing is under way yet of what a building does here, so that
    /// it can be taken back out: no unit to it or from it is claimed, no batch
    /// has begun, and nobody was given a place there.
    pub(crate) fn may_leave(&self, id: &str) -> bool {
        let Some(board) = self.supply.as_ref().filter(|_| !self.site_in_use(id)) else {
            return false;
        };
        let about = |r: &&Request| !r.closed && (r.demand.from == id || r.demand.to == id);
        let taken = |(seat, a): (usize, &Agent)| {
            a.lane.is_some_and(|lane| self.lanes[lane].flow.from == id)
                && (a.person.is_some() || self.comer(seat).is_some())
        };
        (board.requests.iter().filter(about)).all(|r| r.unclaimed == r.demand.units)
            && (board.production.iter().filter(|p| p.process.site == id))
                .all(|p| p.batch.is_none() && p.finished == 0)
            && !self.agents.iter().enumerate().any(taken)
    }

    /// A crew of nobody yet, whose places are given to whoever is free.
    fn add_crew(&mut self, mut lane: Lane) -> Result<usize, Unjoined> {
        let count = usize::from(lane.flow.count);
        if self.lanes.len() == MAX_FLOWS || self.agents.len() + count > MAX_AGENTS {
            return Err(Unjoined::Full);
        }
        lane.hires = Some(self.tick + 1);
        // Whoever is on no crew comes after every crew.
        let first = self.crew_seats();
        for walk in self.agents.iter_mut().filter_map(|a| a.walk.as_mut()) {
            walk.waits_for = walk
                .waits_for
                .map(|w| if w < first { w } else { w + count });
        }
        let id = self.lanes.len();
        let seats = (0..count).map(|i| Agent {
            off: true,
            ..lane.agent(id, i)
        });
        self.agents.splice(first..first, seats);
        self.lanes.push(lane);
        Ok(id)
    }

    /// Take away the crews of places that are gone, and those that were only
    /// there to serve them. Nobody is on one.
    fn drop_crews(&mut self, gone: &BTreeSet<&str>) -> Result<(), Unjoined> {
        let board = self.supply.as_mut().expect("a delivery");
        while let Some(lane) = self.lanes.last() {
            let end: usize = self.lanes.iter().map(|l| usize::from(l.flow.count)).sum();
            let first = end - usize::from(lane.flow.count);
            let empty = |a: &Agent| a.person.is_none();
            let coming = |a: &Agent| a.moves.is_some_and(|to| to >= first);
            let idle = !lane.stays() && board.choices.last().is_some_and(Vec::is_empty);
            if !(gone.contains(lane.flow.from.as_str()) || idle)
                || !self.agents[first..end].iter().all(empty)
                || self.agents.iter().any(coming)
            {
                break;
            }
            self.lanes.pop();
            board.choices.pop();
            self.agents.drain(first..end);
            self.handed.kept.retain(|h| h.seat < first);
            for walk in self.agents.iter_mut().filter_map(|a| a.walk.as_mut()) {
                walk.waits_for = match walk.waits_for {
                    Some(who) if who >= end => Some(who - (end - first)),
                    who => who.filter(|&who| who < first),
                };
            }
        }
        // Whoever would go there next goes elsewhere.
        for id in gone {
            let stays = (self.lanes.iter()).any(|l| l.flow.from == **id);
            let next = board.elsewhere(&self.lanes, id).filter(|_| !stays);
            for (crew, order) in next.ok_or(Unjoined::Full)? {
                self.lanes[crew].head_for(&board.requests[order]);
                self.lanes[crew].detour = None;
            }
        }
        Ok(())
    }

    fn crew_seats(&self) -> usize {
        self.lanes.iter().map(|l| usize::from(l.flow.count)).sum()
    }

    fn crews_changed(&mut self) {
        let board = self.supply.as_mut().expect("a delivery");
        board.choose(&self.lanes);
        board.wake = true;
        let custody = self.custody.as_mut().expect("a delivery");
        custody.more_requests(board.requests.len());
        self.districts = Districts::new(&self.lanes, self.agents.len());
        priority::admit(&mut self.lanes, &self.agents, None);
        self.recount();
        self.reserve_names();
        self.status = TrafficStatus::Running;
    }

    /// The first crew that still looks for people, once there is somebody
    /// free who could be one of them.
    pub(crate) fn due_hire(&self) -> Option<usize> {
        let due = |lane: &Lane| lane.hires.is_some_and(|look| look <= self.tick);
        self.lanes.iter().position(|lane| {
            let able = |a: &Agent| match lane.stays() {
                true => a.kind.works(),
                false => a.kind.carries(),
            };
            due(lane) && self.agents.iter().any(|a| a.free && able(a))
        })
    }

    pub(crate) fn hire_later(&mut self, crew: usize) {
        self.lanes[crew].hires = Some(self.tick + super::super::build::AGAIN);
    }
}
