//! Building and repairing as work. What was ordered stands nowhere yet: it is
//! a site of work on the delivery's board, which asks for goods as any other
//! site does and runs only while its worker is there, as a staffed process.
//! Once it is through, whoever keeps the layout makes the edit.
use super::{
    Agent, Demand, Denied, Stock, SupplyMap, Traffic, TrafficStatus,
    supply::Request,
    walk::{Phase as Going, Place, Ways},
};
use crate::state::state;
use crate::{
    barrier::Takes,
    fingerprint::{Canonical, Section},
    motion::End,
    people::PersonId,
};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How long a finished part waits before it tries again to stand where
/// somebody is, work before it looks again for a free worker, and somebody
/// with no way to their place before they do for one.
pub(super) const AGAIN: u64 = 120;
/// Orders that one delivery takes, finished ones too.
const MOST: usize = 64;
/// What the id of every order starts with. No site can be called so.
pub(crate) const ORDER: &str = "build#";

/// What there is to build. The layout edit it ends in.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Job {
    /// Put a broken part of a site up again, whatever broke it.
    Repair { id: String, part: String },
    /// Lay a wall line, with its tower and the gates drawn into it.
    Wall {
        id: String,
        points: [[i32; 2]; 3],
        #[serde(default)]
        openings: Vec<[i32; 2]>,
        kit: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top: Option<crate::barrier::Top>,
    },
    /// Fit one more gate into a standing line.
    FitOpening { wall: String, at: [i32; 2] },
    /// Put up a new building. The order settles where exactly.
    Building {
        id: String,
        role: crate::Role,
        center: [f64; 2],
        #[serde(default)]
        door: Option<crate::Side>,
        #[serde(default)]
        turn: Option<f64>,
    },
}

impl Job {
    /// The name that what is built will have, if it is new.
    pub fn names(&self) -> Option<&str> {
        match self {
            Self::Wall { id, .. } | Self::Building { id, .. } => Some(id),
            Self::Repair { .. } | Self::FitOpening { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Phase {
    /// Not all goods are there yet.
    Gathers,
    Runs {
        due: u64,
    },
    /// The goods are used up, and the worker is not there.
    Waits {
        ticks_left: u64,
    },
    /// All work is done. It cannot stand yet, and tries again.
    Held {
        again: u64,
        why: String,
    },
    Stands {
        tick: u64,
    },
    Cancelled {
        tick: u64,
    },
}

impl Phase {
    #[cfg(any(feature = "viewer", feature = "luau-dispatch"))]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Gathers => "gathers",
            Self::Runs { .. } => "runs",
            Self::Waits { .. } => "waits",
            Self::Held { .. } => "held",
            Self::Stands { .. } => "stands",
            Self::Cancelled { .. } => "cancelled",
        }
    }
}

/// Where goods lie: on open ground beside the work.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Drop {
    pub side: DVec2,
    /// Only from an older save: the place is beside this point of a road, and
    /// they go on to one by the work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub road: Option<DVec2>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Build {
    /// The name of its site in orders and stock. No building can have it.
    pub id: String,
    pub work: Job,
    pub takes: Takes,
    /// Where each of the goods comes from.
    pub from: Vec<String>,
    pub drop: Drop,
    /// Where the worker stands.
    pub spot: DVec2,
    /// Null while nobody is free for it.
    pub worker: Option<PersonId>,
    pub ordered: u64,
    #[serde(flatten)]
    pub phase: Phase,
    /// The worker was taken off it, and is under an order of their own. Once
    /// the work is over that keeps them from going home.
    pub resting: bool,
    /// When it looks again for a worker while it has none, or for where its
    /// goods can lie.
    #[serde(skip)]
    look: u64,
    /// Its orders for goods, in the order of `takes`.
    #[serde(skip)]
    pub(crate) requests: Vec<usize>,
    /// Something came to lie where its goods were to, and there is no room
    /// for them elsewhere yet.
    pub crowded: bool,
}

state!(plain Job, Phase, Drop);
state!(Build {
    kept: id, work, takes, from, drop, spot, worker, ordered, phase, resting, look, requests,
        crowded = false;
    gone: house;
});

impl Build {
    pub fn open(&self) -> bool {
        !matches!(self.phase, Phase::Stands { .. } | Phase::Cancelled { .. })
    }

    pub(super) fn look_now(&mut self, tick: u64) {
        self.look = tick;
    }

    /// The site it is about, which may not stand yet.
    #[cfg(any(feature = "viewer", feature = "luau-dispatch"))]
    pub fn on_site(&self) -> &str {
        match &self.work {
            Job::Repair { id, .. } | Job::Wall { id, .. } | Job::Building { id, .. } => id,
            Job::FitOpening { wall, .. } => wall,
        }
    }

    /// Whether its goods are in the work.
    pub(super) fn used_goods(&self) -> bool {
        !matches!(self.phase, Phase::Gathers | Phase::Cancelled { .. })
    }

    pub(super) fn feed(&self, out: &mut Section) {
        let Self {
            id,
            work,
            takes,
            from,
            drop,
            spot,
            worker,
            ordered,
            phase,
            resting,
            look,
            requests,
            crowded,
        } = self;
        id.feed(out);
        out.blob(&serde_json::to_vec(&(work, takes, worker)).expect("plain data"));
        from.feed(out);
        [drop.side, *spot].feed(out);
        drop.road.is_some().feed(out);
        ordered.feed(out);
        // Not in what words it was held up.
        let (tag, tick) = match phase {
            Phase::Gathers => (0u8, 0),
            Phase::Runs { due } => (1, *due),
            Phase::Waits { ticks_left } => (2, *ticks_left),
            Phase::Held { again, .. } => (3, *again),
            Phase::Stands { tick } => (4, *tick),
            Phase::Cancelled { tick } => (5, *tick),
        };
        tag.feed(out);
        tick.feed(out);
        resting.feed(out);
        look.feed(out);
        requests.feed(out);
        crowded.feed(out);
    }
}

/// An order for work with everything about it settled.
pub(crate) struct Ordered {
    pub work: Job,
    pub takes: Takes,
    pub from: Vec<String>,
    pub drop: Drop,
    pub spot: End,
}

/// What became of an order for work.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Taken {
    pub order: String,
    /// As it was settled.
    pub work: Job,
    pub takes: Takes,
    pub from: Vec<String>,
    pub worker: Option<PersonId>,
}

impl Traffic {
    pub(crate) fn builds(&self) -> &[Build] {
        self.supply.as_ref().map_or(&[], |board| &board.works)
    }

    /// Where the goods for each piece of work lie.
    pub(crate) fn drops(&self) -> BTreeMap<String, Drop> {
        (self.builds().iter())
            .map(|b| (b.id.clone(), b.drop))
            .collect()
    }

    /// Whether any goods came for an order.
    #[cfg(feature = "viewer")]
    pub(crate) fn came_for(&self, order: &str) -> bool {
        self.supply.as_ref().is_some_and(|board| {
            let b = board.works.iter().find(|b| b.id == order);
            b.is_some_and(|b| board.came_for(b) > 0)
        })
    }

    pub(crate) fn next_build(&self) -> Result<String, String> {
        let n = self.builds().len();
        if n == MOST {
            return Err(format!("at most {MOST} orders for work in one delivery"));
        }
        Ok(format!("{ORDER}{}", n + 1))
    }

    /// How much of a good is here that no order is still to take, if a crew
    /// carries goods out of here.
    pub(crate) fn spares(&self, site: &str, good: &str) -> Option<u32> {
        let board = self.supply.as_ref()?;
        let carriers = &self.lanes[..board.choices.len()];
        carriers.iter().find(|lane| lane.flow.from == site)?;
        let bin = (board.stock.iter()).find(|s| s.site == site && s.good == good);
        let theirs = |r: &&Request| r.demand.from == site && r.demand.good == good;
        let taken = board.requests.iter().filter(theirs).map(|r| r.unclaimed);
        Some(bin.map_or(0, |s| s.units).saturating_sub(taken.sum()))
    }

    /// Put an order on the board. All or nothing.
    pub(crate) fn order_work(
        &mut self,
        order: Ordered,
        map: &mut impl SupplyMap,
    ) -> Result<String, String> {
        let id = self.next_build()?;
        let tick = self.tick;
        let Ordered {
            work,
            takes,
            from,
            drop,
            spot,
        } = order;
        let board = self.supply.as_mut().ok_or("start a supply trial first")?;
        if board.requests.len() + takes.goods.len() > super::MAX_FLOWS {
            return Err("this delivery has no room for more orders".into());
        }
        let bins = board.stock.len();
        let mut requests = Vec::new();
        for (a, from) in takes.goods.iter().zip(&from) {
            let demand = Demand {
                from: from.clone(),
                to: id.clone(),
                good: a.good.clone(),
                units: a.units,
            };
            match Request::compile(demand, &mut board.stock, map) {
                Ok(request) => requests.push(request),
                Err(e) => {
                    board.stock.truncate(bins);
                    return Err(e);
                }
            }
        }
        let first = board.requests.len();
        for request in requests {
            let id = board.requests.len();
            let crews = self.lanes.iter().zip(&mut board.choices);
            for (_, ids) in crews.filter(|(lane, _)| lane.flow.from == request.demand.from) {
                ids.push(id);
            }
            board.requests.push(request);
        }
        board.works.push(Build {
            id: id.clone(),
            work,
            takes,
            from,
            drop,
            spot: spot.spot().expect("somewhere to stand"),
            worker: None,
            ordered: tick,
            phase: Phase::Gathers,
            resting: false,
            look: tick + AGAIN,
            requests: (first..board.requests.len()).collect(),
            crowded: false,
        });
        board.wake = true;
        (self.custody.as_mut().expect("supply trial")).more_requests(board.requests.len());
        self.status = TrafficStatus::Running;
        Ok(id)
    }

    /// Whether they have a piece of work to do, and which.
    pub(crate) fn builds_on(&self, person: &PersonId) -> Option<usize> {
        (self.builds().iter()).position(|b| b.open() && b.worker.as_ref() == Some(person))
    }

    /// Whether they are at a piece of work, or on their way to it.
    pub(super) fn builds_now(&self, a: &Agent) -> bool {
        let work = a.person.as_ref().and_then(|p| self.builds_on(p));
        work.is_some_and(|build| !self.builds()[build].resting)
    }

    /// Whether somebody was taken off their work here, and not put back since.
    /// Whoever builds has that for work, whatever else they have. Those who
    /// are only out on the ground have none to be off.
    pub(crate) fn off_work(&self, seat: usize) -> bool {
        let a = &self.agents[seat];
        match a.person.as_ref().and_then(|p| self.builds_on(p)) {
            Some(build) => self.builds()[build].resting,
            None => a.off && a.lane.is_some(),
        }
    }

    /// Somebody will build no more. Their work looks for
    /// somebody else at once.
    pub(super) fn drop_work(&mut self, person: &PersonId) {
        let tick = self.tick;
        let works = self.supply.iter_mut().flat_map(|board| &mut board.works);
        for b in works.filter(|b| b.open() && b.worker.as_ref() == Some(person)) {
            (b.worker, b.resting, b.look) = (None, false, tick);
        }
    }

    /// Whether goods that work still needs have no way to where they are to
    /// lie, or are to go elsewhere.
    pub(crate) fn cut_off(&self, b: &Build) -> bool {
        let board = self.supply.as_ref().expect("supply trial");
        let short = |&r: &usize| {
            let r = &board.requests[r];
            (r.route.barred || b.drop.road.is_some()) && r.delivered < r.demand.units
        };
        matches!(b.phase, Phase::Gathers) && b.requests.iter().any(short)
    }

    /// Where the goods for a piece of work lie from now on, or that there is
    /// no room for them.
    pub(crate) fn lay_goods(&mut self, build: usize, drop: Option<Drop>) {
        let b = &mut self.supply.as_mut().expect("supply trial").works[build];
        b.crowded = drop.is_none();
        b.drop = drop.unwrap_or(b.drop);
    }

    /// The first piece of work that looks again now: for a worker, or for where
    /// its goods can lie.
    pub(crate) fn due_worker(&self) -> Option<usize> {
        (self.builds().iter()).position(|b| {
            b.look <= self.tick && b.open() && (b.worker.is_none() || self.cut_off(b))
        })
    }

    pub(crate) fn look_later(&mut self, build: usize) {
        let look = self.tick + AGAIN;
        self.supply.as_mut().expect("supply trial").works[build].look = look;
    }

    /// Give a piece of work to somebody who is off the job, or has none.
    pub(crate) fn give_work(
        &mut self,
        build: usize,
        person: &PersonId,
        spot: End,
        ways: &mut impl Ways,
    ) -> Result<(), Denied> {
        let at = spot.spot().expect("somewhere to stand");
        let seat = self.seat(person).ok_or("they are not here")?;
        if !self.agents[seat].off {
            return Err("Take them off the job first".into());
        }
        if let Some(why) = self.changes_job(seat).or_else(|| self.hands_full(seat)) {
            let unnamed = "somebody has something else to finish first".into();
            return Err(Denied::by(person.clone(), why, unnamed));
        }
        self.head_for(seat, Some(Place::Ground(at.to_array())), spot, ways)?;
        self.hold(seat);
        self.agents[seat].free = false;
        let b = &mut self.supply.as_mut().expect("supply trial").works[build];
        (b.worker, b.spot) = (Some(person.clone()), at);
        self.status = TrafficStatus::Running;
        Ok(())
    }

    /// A piece of work is done from this place from now on.
    pub(crate) fn work_from(
        &mut self,
        build: usize,
        spot: End,
        ways: &mut impl Ways,
    ) -> Result<(), Denied> {
        let (b, at) = (&self.builds()[build], spot.spot().expect("a place"));
        let seat = b.worker.as_ref().and_then(|p| self.seat(p));
        if let Some(seat) = seat.filter(|_| !b.resting && b.spot != at) {
            self.head_for(seat, Some(Place::Ground(at.to_array())), spot, ways)?;
        }
        self.supply.as_mut().expect("supply trial").works[build].spot = at;
        Ok(())
    }

    /// Take somebody off a piece of work, or put them back on it.
    pub(crate) fn rest(
        &mut self,
        build: usize,
        on: bool,
        ways: &mut impl Ways,
    ) -> Result<(), Denied> {
        let b = &self.builds()[build];
        let person = b.worker.clone().expect("whoever works on it");
        if b.resting != on {
            let now = if on { "at work" } else { "off the job" };
            return Err(format!("{person} is {now} already").into());
        }
        let at = b.spot;
        let seat = self.seat(&person).ok_or("they are not here")?;
        if on {
            let goal = self.agents[seat].walk.as_ref().map(|w| w.last_goal());
            if goal.and_then(End::spot) != Some(at) {
                let place = Place::Ground(at.to_array());
                let goal = ways.stop(self.agents[seat].kind, &place, &self.claims(seat))?;
                self.head_for(seat, Some(place), goal.clone(), ways)?;
                let board = self.supply.as_mut().expect("supply trial");
                board.works[build].spot = goal.spot().expect("somewhere to stand");
            }
        } else {
            let walk = self.agents[seat].walk.as_deref();
            let place = match walk.map(|w| (w.phase, w.position, w.here().clone())) {
                Some((Going::Stands, ..)) | None => None,
                Some((_, Some(p), _)) => Some(Place::Ground([p.x, p.z])),
                Some((_, None, End::Door(house))) => Some(Place::Site(house)),
                Some((_, None, _)) => None,
            };
            if let Some(place) = place {
                let _no_room = self.send(seat, place, ways);
            }
        }
        self.supply.as_mut().expect("supply trial").works[build].resting = !on;
        self.status = TrafficStatus::Running;
        Ok(())
    }

    /// One tick of every piece of work, once the goods and the people of this
    /// tick have come.
    pub(super) fn build(&mut self) {
        if !self.builds().iter().any(Build::open) {
            return;
        }
        let tick = self.tick;
        let there: Vec<bool> = (self.builds().iter())
            .map(|b| {
                let seat = b.worker.as_ref().filter(|_| !b.resting && b.open());
                let walk = seat.and_then(|p| self.agents[self.seat(p)?].walk.as_deref());
                walk.is_some_and(|w| {
                    w.phase == Going::Stands && !w.barred && w.goal.spot() == Some(b.spot)
                })
            })
            .collect();
        let board = self.supply.as_mut().expect("supply trial");
        for (b, there) in board.works.iter_mut().zip(there) {
            if matches!(b.phase, Phase::Gathers) {
                let bins = b.requests.iter().map(|&r| board.requests[r].target);
                let mut all = bins.clone().zip(&b.takes.goods);
                if all.all(|(bin, a)| board.stock[bin].units >= a.units) {
                    for (bin, a) in bins.zip(&b.takes.goods) {
                        board.stock[bin].units -= a.units;
                        board.total -= a.units;
                    }
                    let ticks_left = b.takes.ticks.into();
                    b.phase = Phase::Waits { ticks_left };
                }
            }
            b.phase = match std::mem::replace(&mut b.phase, Phase::Gathers) {
                Phase::Waits { ticks_left } if there => Phase::Runs {
                    due: tick + ticks_left,
                },
                Phase::Runs { due } if !there && due > tick => Phase::Waits {
                    ticks_left: due - tick,
                },
                as_it_is => as_it_is,
            };
        }
        if (board.works.iter()).any(|b| matches!(b.phase, Phase::Runs { .. } | Phase::Held { .. }))
        {
            self.status = TrafficStatus::Running;
        }
    }

    /// The first piece of work that is through and is to stand now.
    pub(crate) fn due_build(&self) -> Option<usize> {
        (self.builds().iter()).position(|b| match b.phase {
            Phase::Runs { due } => due <= self.tick,
            Phase::Held { again, .. } => again <= self.tick,
            _ => false,
        })
    }

    pub(crate) fn hold_build(&mut self, build: usize, why: String) {
        let again = self.tick + AGAIN;
        let board = self.supply.as_mut().expect("supply trial");
        board.works[build].phase = Phase::Held { again, why };
    }

    pub(crate) fn finish_build(&mut self, build: usize, ways: &mut impl Ways) {
        let tick = self.tick;
        let board = self.supply.as_mut().expect("supply trial");
        board.works[build].phase = Phase::Stands { tick };
        self.close_build(build, ways);
    }

    /// Whether somebody has goods for it in hand.
    pub(crate) fn goods_come(&self, b: &Build) -> bool {
        let on_it = |l: &super::Lane| {
            let request = l.delivery.as_ref().map(|d| d.request);
            !l.returning && request.is_some_and(|r| b.requests.contains(&r))
        };
        self.lanes.iter().any(on_it) || self.hauled_to(&b.id)
    }

    /// End an order that is not through. What came for it is lost with it.
    pub(crate) fn cancel_build(&mut self, order: &str, ways: &mut impl Ways) -> Result<(), String> {
        let build = (self.builds().iter())
            .position(|b| b.id == order)
            .ok_or_else(|| format!("no order {order}"))?;
        let b = &self.builds()[build];
        if !b.open() {
            return Err(format!("{order} is over already"));
        }
        if self.goods_come(b) {
            return Err("Goods are on the way there · Cancel once they have come".into());
        }
        let tick = self.tick;
        let board = self.supply.as_mut().expect("supply trial");
        board.works[build].phase = Phase::Cancelled { tick };
        self.close_build(build, ways);
        Ok(())
    }

    fn close_build(&mut self, build: usize, ways: &mut impl Ways) {
        let on_it = |r: usize| self.builds()[build].requests.contains(&r);
        debug_assert!(
            !(self.lanes.iter()).any(
                |l| l.under_way() != 0 && l.delivery.as_ref().is_some_and(|d| on_it(d.request))
            ),
            "a load is on the way to work that ends"
        );
        let board = self.supply.as_mut().expect("supply trial");
        let b = &board.works[build];
        let id = b.id.clone();
        for &r in &b.requests {
            let r = &mut board.requests[r];
            (r.demand.units, r.unclaimed, r.closed) = (r.delivered, 0, true);
        }
        for ids in &mut board.choices {
            ids.retain(|&r| !board.requests[r].closed);
        }
        for bin in board.stock.iter_mut().filter(|bin| bin.site == id) {
            board.total -= std::mem::take(&mut bin.units);
        }
        board.wake = true;
        // A crew at home no longer looks that way.
        let next = board.elsewhere(&self.lanes, &id).unwrap_or_default();
        let mut turned = false;
        for (crew, order) in next {
            if self.lanes[crew].delivery.is_none() {
                self.lanes[crew].head_for(&board.requests[order]);
                turned = true;
            }
        }
        if turned {
            self.districts.partition(&self.lanes);
        }
        self.status = TrafficStatus::Running;
        // Whoever has a job stays off it where they are, and whoever has an
        // order of their own by now stays under that.
        let b = &self.builds()[build];
        let worker = b.worker.as_ref().filter(|_| !b.resting);
        let seat = worker.and_then(|person| self.seat(person));
        if let Some(seat) = seat.filter(|&seat| self.agents[seat].lane.is_none()) {
            self.set_free(seat, ways);
        }
    }

    /// Goods that no order has a use for yet.
    pub(super) fn spare(&self) -> Vec<Stock> {
        let Some(board) = &self.supply else {
            return Vec::new();
        };
        (board.stock.iter().enumerate())
            .filter(|&(i, bin)| bin.units != 0 && !board.works(i) && !board.used_up(i))
            .filter(|(_, bin)| !bin.site.contains('#'))
            .map(|(_, bin)| bin.clone())
            .collect()
    }
}
