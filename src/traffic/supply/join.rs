//! A delivery follows the layout while it runs. An edit makes the plan anew by
//! the rule that work starts by. Where it differs from the plan before, what
//! nobody has claimed yet is ordered again by the same rule. No goods come
//! with a building: it has what it had.
use super::{
    super::{
        Agent, Lane, MAX_AGENTS, MAX_FLOWS, Traffic, TrafficStatus, priority, space::Districts,
    },
    Demand, Request, Station, Supply, SupplyMap, SupplyPlan, needs,
};
use crate::{
    Role,
    roles::{Left, Share},
};
use std::collections::{BTreeMap, BTreeSet};

/// The work that a layout has.
pub(crate) struct Layout {
    pub plan: SupplyPlan,
    pub roles: BTreeMap<String, Role>,
}

/// What an edit does to the building it is about.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Joins<'a> {
    pub id: &'a str,
    /// How many people move in, if it is a house.
    pub people: u16,
    /// The edit that took it out before, if this gives it back.
    pub returns: Option<usize>,
}

/// Why the delivery cannot follow.
pub(crate) enum Unjoined {
    NoWay([String; 2]),
    No(&'static str),
}

const FULL: Unjoined = Unjoined::No("this delivery has no room for more work · End it first");
const NOWHERE: Unjoined = Unjoined::No("a crew would have nowhere left to go");

impl std::fmt::Display for Unjoined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoWay([from, to]) => write!(f, "no way for a load from {from} to {to}"),
            Self::No(why) => f.write_str(why),
        }
    }
}

type Orders = BTreeMap<Share, BTreeMap<[String; 2], u32>>;

impl Layout {
    fn share(&self, d: &Demand) -> Share {
        let keeps = |role: &Role| role.entry().keeps.contains(&d.good);
        match self.roles.get(&d.to).is_some_and(keeps) {
            true => Share::Made(d.from.clone(), d.good.clone()),
            false => Share::Needed(d.to.clone(), d.good.clone()),
        }
    }

    fn orders(&self) -> Orders {
        let mut all = Orders::new();
        for d in &self.plan.requests {
            let pairs = all.entry(self.share(d)).or_default();
            *pairs.entry([d.from.clone(), d.to.clone()]).or_default() += d.units;
        }
        all
    }
}

impl Supply {
    /// Every open order but those for work, by its place.
    fn trade(&self) -> impl Iterator<Item = (usize, &Request)> {
        let all = self.requests.iter().enumerate();
        all.filter(|(i, r)| !r.closed && !self.for_work(*i))
    }

    /// What is left of the work between two layouts, for a plan to share out:
    /// all that differs, and whatever was never ordered.
    fn left(&self, before: &Layout, after: &Layout, back: Option<&str>) -> Left {
        let (was, now) = (before.orders(), after.orders());
        let mut open = BTreeMap::<Share, Vec<&Request>>::new();
        for (_, r) in self.trade() {
            open.entry(after.share(&r.demand)).or_default().push(r);
        }
        let mut left = Left::default();
        for d in &after.plan.requests {
            left.gives
                .insert([d.from.clone(), d.to.clone(), d.good.clone()]);
        }
        let mut other = BTreeMap::<(&str, &str), u32>::new();
        for (share, rows) in open {
            let site = match &share {
                Share::Made(site, _) | Share::Needed(site, _) => site.as_str(),
            };
            // What came back is as it was, but not what it did meanwhile.
            let same = was.get(&share) == now.get(&share)
                || back == Some(site) && now.contains_key(&share);
            let stand = rows
                .iter()
                .all(|r| after.roles.contains_key(&r.demand.from));
            if rows.iter().all(|r| r.demand.units == 0) {
                continue;
            }
            if !same || !stand {
                let units = rows.iter().map(|r| r.unclaimed).sum();
                left.units.insert(share, units);
                continue;
            }
            // Orders that no role asks for take their goods all the same.
            if !now.contains_key(&share) {
                for r in &rows {
                    *other.entry((&r.demand.from, &r.demand.good)).or_default() += r.unclaimed;
                }
            }
            let end = |r: &&Request| match &share {
                Share::Made(..) => (r.demand.to.clone(), r.unclaimed),
                Share::Needed(..) => (r.demand.from.clone(), r.unclaimed),
            };
            let ends = rows.iter().map(end).collect();
            left.stays.insert(share, ends);
        }
        for r in self.works.iter().flat_map(|b| &b.requests) {
            let r = &self.requests[*r];
            *other.entry((&r.demand.from, &r.demand.good)).or_default() += r.unclaimed;
        }
        let other = |site: &str, good: &str| other.get(&(site, good)).copied().unwrap_or(0);
        for (i, bin) in self.stock.iter().enumerate() {
            let coming = (self.requests.iter().filter(|r| !r.closed && r.target == i))
                .map(|r| r.demand.units - r.unclaimed - r.delivered);
            let has = bin.units + coming.sum::<u32>();
            let at = (bin.site.clone(), bin.good.clone());
            let has = has.saturating_sub(other(&bin.site, &bin.good));
            left.has.insert(at, has);
        }
        // A process works for as long as it is asked to. What it gives where
        // nobody keeps its good is what lies there and the batches of its role.
        for job in &self.production {
            let (site, good) = (&job.process.site, &job.process.output.good);
            let share = Share::Made(site.clone(), good.clone());
            let role = after.roles.get(site);
            if role.is_some_and(|role| !role.entry().keeps.contains(good)) {
                let lies = self.stock[job.output].units;
                let made = (job.process.batches * job.process.output.units).saturating_add(lies);
                let made = made.saturating_sub(other(site, good));
                left.units.entry(share).or_insert(made);
            }
        }
        left
    }

    /// Order what is left by the plan made of it.
    fn order_again(
        &mut self,
        lanes: &[Lane],
        after: &Layout,
        left: &Left,
        plan: &[Demand],
        map: &mut impl SupplyMap,
    ) -> Result<(), Unjoined> {
        let again = |(i, r): (usize, &Request)| {
            (!left.stays.contains_key(&after.share(&r.demand))).then_some(i)
        };
        let again: Vec<_> = self.trade().filter_map(again).collect();
        for i in again {
            let r = &mut self.requests[i];
            r.demand.units -= std::mem::take(&mut r.unclaimed);
        }
        // Every order of the plan is open, also with nothing to bring by it
        // yet: units go over to it once its source has some.
        let mut open = |d: &Demand, units| {
            let full = self.requests.len() == MAX_FLOWS;
            let d = Demand { units, ..d.clone() };
            let way = [d.from.clone(), d.to.clone()];
            let no = |_| if full { FULL } else { Unjoined::NoWay(way) };
            self.order(lanes, d, map).map_err(no)
        };
        for d in plan {
            open(d, d.units)?;
        }
        for d in &after.plan.requests {
            if !left.stays.contains_key(&after.share(d)) {
                open(d, 0)?;
            }
        }
        for i in 0..self.requests.len() {
            let works = self.for_work(i);
            let r = &mut self.requests[i];
            let d = &r.demand;
            let pair = [&d.from, &d.to, &d.good].map(String::clone);
            r.closed |= d.units == 0 && !works && !left.gives.contains(&pair);
        }
        Ok(())
    }

    /// A building does what it did no more. Nobody has claimed anything to it
    /// or from it, and if it goes nothing lies there. Returns what was still
    /// to come to it.
    fn drop_site(&mut self, id: &str, tick: u64, people: &[Agent]) -> Vec<Demand> {
        let mut to_come = Vec::new();
        for r in (self.requests.iter_mut()).filter(|r| r.demand.to == id) {
            let units = std::mem::take(&mut r.unclaimed);
            r.demand.units -= units;
            r.closed = true;
            to_come.push(Demand {
                units,
                ..r.demand.clone()
            });
        }
        self.production.retain(|p| p.process.site != id);
        self.end_needs(id, tick, people);
        to_come
    }
}

impl Traffic {
    /// Take the delivery from one layout to the next. `share` plans what is
    /// left. After an error it is not to be used any more.
    pub(crate) fn follow_layout(
        &mut self,
        before: &Layout,
        after: &Layout,
        joins: Joins<'_>,
        share: impl FnOnce(&Left) -> Vec<Demand>,
        map: &mut impl SupplyMap,
    ) -> Result<(), Unjoined> {
        let tick = self.tick;
        let changed = |(id, role): &(&String, &Role)| after.roles.get(*id) != Some(*role);
        let gone = before.roles.iter().filter(changed);
        let gone: BTreeSet<&str> = gone.map(|(id, _)| id.as_str()).collect();
        let board = self.supply.as_mut().expect("a delivery");
        // Work by the layout feeds everybody, whatever plan came before.
        board.unfed = Some(BTreeMap::new());
        board.reopened = Some(joins.id.into());
        let to_come: Vec<_> = (gone.iter())
            .flat_map(|id| board.drop_site(id, tick, &self.agents))
            .collect();
        if let Some(edit) = joins.returns {
            self.rejoin(edit).map_err(|_| FULL)?;
        }
        let board = self.supply.as_mut().expect("a delivery");
        let mut left = board.left(before, after, joins.returns.map(|_| joins.id));
        // What somebody makes for a place that is gone goes to the others.
        for d in to_come.iter().filter(|d| d.units != 0) {
            let share = before.share(d);
            if matches!(share, Share::Made(..)) && !left.stays.contains_key(&share) {
                *left.units.entry(share).or_default() += d.units;
            }
        }
        board.order_again(&self.lanes, after, &left, &share(&left), map)?;
        board.choose(&self.lanes);
        self.drop_crews(after, &gone)?;

        let board = self.supply.as_mut().expect("a delivery");
        let full = |_| FULL;
        let mut stations = Vec::new();
        for process in &after.plan.production {
            let same = |p: &Station| {
                p.process.site == process.site && p.process.output.good == process.output.good
            };
            if board.production.iter().any(same) {
                continue;
            }
            if board.production.len() == MAX_FLOWS {
                return Err(FULL);
            }
            let job = Station::compile(map, &mut board.stock, process.clone()).map_err(full)?;
            if process.workers > 0 {
                let doorstep = map.doorstep(&process.site).map_err(full)?;
                stations.push((
                    board.production.len(),
                    Lane::staying(doorstep, process.workers),
                ));
            }
            board.production.push(job);
        }
        for need in &after.plan.needs {
            // Whoever lives in a house brings what they need.
            let Some(schedule) = need.schedule else {
                continue;
            };
            let same = |n: &needs::Use| n.site == need.site && n.good == need.good;
            // One that a card or a script ended stays so.
            let joins = need.site == joins.id && joins.returns.is_none();
            let is = board.needs.iter().find(|n| same(n));
            if is.is_some_and(|n| !joins || n.schedule.is_some()) {
                continue;
            }
            let (schedule, own) = (Some(schedule), &|_: &str| Some(false));
            (board.set_need(tick, &need.site, &need.good, schedule, own, &self.agents))
                .map_err(full)?;
            let set = board.needs.iter_mut().find(|n| same(n));
            set.expect("just set").keeps = need.keeps;
        }
        let mut crews = Vec::new();
        for crew in after.plan.crews.iter().filter(|c| c.count > 0) {
            let theirs = |r: &&Request| !r.closed && r.demand.from == crew.home;
            let mut carriers = self.lanes.iter().filter(|l| !l.stays());
            if !carriers.any(|l| l.flow.from == crew.home)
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

    /// Whether work is under way that a building can join.
    pub(crate) fn has_work(&self) -> bool {
        self.supply.is_some() && !self.lanes.is_empty()
    }

    /// Why a building cannot be taken back out as if it had never come, if
    /// something was done for it or by it: a unit to it or from it is claimed,
    /// goods lie there, a batch began, somebody has work there, or somebody
    /// who came with it has work anywhere. If it `stands` with another role
    /// then, it keeps its goods and its people.
    pub(crate) fn may_leave(&self, id: &str, stands: bool) -> Result<(), String> {
        let Some(board) = self.supply.as_ref().filter(|_| self.has_work()) else {
            return Ok(());
        };
        let works = |&(seat, a): &(usize, &Agent)| {
            a.lane.is_some() && (a.person.is_some() || self.comer(seat).is_some())
        };
        let mut works = self.agents.iter().enumerate().filter(works);
        let theirs = works.clone().filter(|(_, a)| {
            let came = |p: &crate::PersonId| !stands && p.came_with(id);
            a.person.as_ref().is_some_and(came)
        });
        let names: Vec<_> = theirs.map(|(seat, a)| a.who(seat)).collect();
        if let Some((last, rest)) = names.split_last() {
            let (and, have) = if rest.is_empty() {
                ("", "has")
            } else {
                (" and ", "have")
            };
            return Err(format!(
                "{}{and}{last} from {id} {have} work now",
                rest.join(", ")
            ));
        }
        if let Some(why) = self.occupied(id) {
            return Err(why);
        }
        if let Some(bin) = self.lies_at(id).first().filter(|_| !stands) {
            return Err(format!("{id} holds {} {}", bin.units, bin.good));
        }
        let about = |r: &&Request| !r.closed && (r.demand.from == id || r.demand.to == id);
        let mut orders = board.requests.iter().filter(about);
        if orders.any(|r| r.unclaimed != r.demand.units) {
            return Err(format!("goods were already taken to or from {id}"));
        }
        let mut makes = board.production.iter().filter(|p| p.process.site == id);
        if let Some(job) = makes.find(|p| p.finished != 0) {
            let made = &job.process.output.good;
            return Err(format!("{id} has already made {made}"));
        }
        let there = |a: &Agent| a.lane.is_some_and(|lane| self.lanes[lane].flow.from == id);
        match works.find(|(_, a)| there(a)) {
            Some((seat, a)) => Err(format!("{} works at {id} now", a.who(seat))),
            None => Ok(()),
        }
    }

    /// What is under way in a building or on its way to it or from it.
    pub(crate) fn occupied(&self, id: &str) -> Option<String> {
        self.site_in_use(id).then(|| {
            let mut all = (self.supply.iter()).flat_map(|board| &board.production);
            match all.find(|p| p.process.site == id && p.batch.is_some()) {
                Some(job) => format!("{id} is making {}", job.process.output.good),
                None => format!("{id} has a delivery under way"),
            }
        })
    }

    /// A crew of nobody yet, whose places are given to whoever is free.
    fn add_crew(&mut self, mut lane: Lane) -> Result<usize, Unjoined> {
        let count = usize::from(lane.flow.count);
        if self.lanes.len() == MAX_FLOWS || self.agents.len() + count > MAX_AGENTS {
            return Err(FULL);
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
    fn drop_crews(&mut self, after: &Layout, gone: &BTreeSet<&str>) -> Result<(), Unjoined> {
        let board = self.supply.as_mut().expect("a delivery");
        while let Some(lane) = self.lanes.last() {
            let end: usize = self.lanes.iter().map(|l| usize::from(l.flow.count)).sum();
            let first = end - usize::from(lane.flow.count);
            let empty = |a: &Agent| a.person.is_none();
            let coming = |a: &Agent| a.moves.is_some_and(|to| to >= first);
            let mut crews = after.plan.crews.iter();
            let idle = !lane.stays() && !crews.any(|c| c.home == lane.flow.from);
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
            for (crew, order) in next.ok_or(NOWHERE)? {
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
        board.pending_output = board.look_asked().pending_output;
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
