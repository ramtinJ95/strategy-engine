//! A load that lies on the ground, and whoever is told to take it up. Its
//! name is that of whom it fell from first: nobody falls twice, so it is the
//! same load for as long as it lies, whichever delivery runs. What becomes
//! of it is settled as it is taken up: it goes where its order still wants
//! one, else back to where it came from.
use super::{
    Agent, Denied, Traffic, TrafficStatus,
    custody::Ticket,
    strike::Fallen,
    supply::Supply,
    walk::{Outcome, Phase, Place, Ways},
};
use crate::{people::PersonId, state::state};
use glam::{DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// As near to a load somebody has to stand to take it up.
const BESIDE: f64 = 4.;
/// How long after a search that found no way with it the next one is made.
const RETRY: u64 = 60;

/// Where a load came from, and where it was to go.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Bound {
    pub from: String,
    pub to: String,
}

/// What there is to know of a load wherever it lies, in any delivery.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Known {
    /// Whom it fell from first, which is its name.
    pub load: PersonId,
    pub bound: Option<Bound>,
    /// Where somebody set it down. None if it lies beside this body.
    pub at: Option<DVec3>,
}

/// A load on its way that ended where its carrier fell.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, JsonSchema, Serialize)]
pub struct Loss {
    pub tick: u64,
    /// None if it fell in an earlier delivery.
    pub ticket: Option<Ticket>,
    pub good: String,
    /// Where it lies, or was brought from last.
    #[schemars(with = "[f64; 3]")]
    pub at: DVec3,
    /// Whom it fell from first. `take_load` calls it by them.
    pub by: Option<PersonId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) bound: Option<Bound>,
    #[serde(flatten)]
    pub now: Now,
    /// When a way with it may be looked for next.
    #[serde(skip)]
    pub(super) look: u64,
    /// Whether nothing else held whoever takes it, and nothing does again
    /// once it is brought.
    #[serde(skip)]
    pub(super) frees: bool,
}

/// What has become of a load that fell.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "now", rename_all = "snake_case")]
pub enum Now {
    #[default]
    Lies,
    /// It lies there, and somebody comes for it.
    Awaits {
        taker: PersonId,
    },
    Carried {
        taker: PersonId,
        to: String,
        /// The order it counts for. None on the way back.
        request: Option<usize>,
    },
    Brought {
        to: String,
        on: u64,
    },
}

state!(plain Now, Bound);
state!(Loss {
    kept: tick, ticket, good, at, by, bound = None, now = Now::Lies, look = 0, frees = false;
});

impl Now {
    fn taker(&self) -> Option<&PersonId> {
        match self {
            Self::Awaits { taker } | Self::Carried { taker, .. } => Some(taker),
            Self::Lies | Self::Brought { .. } => None,
        }
    }
}

impl Loss {
    /// Whether it is in no stock yet.
    pub(super) fn out(&self) -> bool {
        !matches!(self.now, Now::Brought { .. })
    }

    /// Whether somebody has it in hand.
    pub(super) fn carried(&self) -> bool {
        matches!(self.now, Now::Carried { .. })
    }

    /// The order somebody brings it for.
    pub(super) fn counts_for(&self) -> Option<usize> {
        match self.now {
            Now::Carried { request, .. } => request,
            _ => None,
        }
    }

    /// Where whoever has it in hand brings it.
    #[cfg(feature = "viewer")]
    pub(crate) fn goes_to(&self) -> Option<&str> {
        match &self.now {
            Now::Carried { to, .. } => Some(to),
            _ => None,
        }
    }

    fn known(&self, at: Option<DVec3>) -> Option<Known> {
        Some(Known {
            load: self.by.clone()?,
            bound: self.bound.clone(),
            at,
        })
    }
}

/// What somebody has in hand, however they came by it.
pub(crate) enum InHand<'a> {
    /// Of their crew's trip. None if that is on no order.
    Crews(Option<&'a str>),
    /// It lay on the ground.
    Found(&'a Loss),
}

impl<'a> InHand<'a> {
    pub(crate) fn good(&self) -> Option<&'a str> {
        match *self {
            Self::Crews(good) => good,
            Self::Found(loss) => Some(&loss.good),
        }
    }
}

/// What came of an order to take up a load.
#[derive(Clone, Debug, JsonSchema, Serialize)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"take_load"}}}]))]
pub struct Taking {
    pub tick: u64,
    pub load: PersonId,
    pub good: String,
    #[schemars(with = "[f64; 3]")]
    pub at: DVec3,
    /// Where it would go if they had it now. That is settled once they do.
    pub to: String,
    pub sets_out: Outcome,
}

impl Supply {
    /// Where a load goes: to its order while that wants one more, and back
    /// to where it came from.
    fn goals(&self, loss: &Loss) -> Vec<(String, Option<usize>)> {
        let wants = |id: usize| !self.requests[id].closed && self.requests[id].unclaimed > 0;
        let order = match (loss.ticket, &loss.bound) {
            (Some(ticket), _) => Some(ticket.request).filter(|&id| wants(id)),
            // Work is ordered anew in each delivery, under the same names.
            (None, bound) => (0..self.requests.len()).find(|&id| {
                let d = &self.requests[id].demand;
                let its = |b: &Bound| b.from == d.from && b.to == d.to;
                wants(id)
                    && d.good == loss.good
                    && !self.works.iter().any(|b| b.requests.contains(&id))
                    && bound.as_ref().is_none_or(its)
            }),
        };
        let to = order.map(|id| (self.requests[id].demand.to.clone(), Some(id)));
        let back = self
            .source(loss)
            .map(|bin| (self.stock[bin].site.clone(), None));
        to.into_iter().chain(back).collect()
    }

    /// The bin it came out of.
    fn source(&self, loss: &Loss) -> Option<usize> {
        match (loss.ticket, &loss.bound) {
            (Some(ticket), _) => Some(self.requests[ticket.request].source),
            (None, bound) => {
                let from = &bound.as_ref()?.from;
                (self.stock.iter()).position(|b| b.site == *from && b.good == loss.good)
            }
        }
    }

    /// It is in the stock of where it was brought.
    fn put_in(&mut self, row: usize, tick: u64) {
        let loss = &self.lost[row];
        let Now::Carried { to, request, .. } = loss.now.clone() else {
            unreachable!("nobody has it in hand")
        };
        let bin = match request {
            Some(id) => self.requests[id].target,
            None => self.source(loss).expect("it was to go there"),
        };
        if loss.ticket.is_none() {
            // This delivery never had it.
            *self.restocked.entry(bin).or_default() += 1;
        }
        match request {
            Some(id) => self.receive(id, 1),
            None => self.put_back(bin),
        }
        self.lost[row].now = Now::Brought { to, on: tick };
    }
}

/// Why nobody else takes a load up.
fn has_it(who: &PersonId, what: &str) -> Denied {
    Denied::by(
        who.clone(),
        format!("{who} {what}"),
        format!("somebody {what}"),
    )
}

impl Traffic {
    /// What somebody has in hand.
    pub(crate) fn in_hand(&self, a: &Agent) -> Option<InHand<'_>> {
        let lane = a.lane.map(|lane| &self.lanes[lane]);
        if let Some(lane) = lane.filter(|lane| lane.carrying(a)) {
            let order = lane.delivery.as_ref().zip(self.supply.as_ref());
            let good = order.map(|(d, board)| board.requests[d.request].demand.good.as_str());
            return Some(InHand::Crews(good));
        }
        let who = a.person.as_ref()?;
        let theirs = |l: &&Loss| l.carried() && l.now.taker() == Some(who);
        self.losses().iter().find(theirs).map(InHand::Found)
    }

    /// What somebody is on the way to, or has in hand.
    pub(crate) fn hauls(&self, seat: usize) -> Option<&Loss> {
        let who = self.agents[seat].person.as_ref()?;
        self.losses().iter().find(|l| l.now.taker() == Some(who))
    }

    /// Why somebody follows no other order: they have a load in hand that lay
    /// on the ground. With one of their crew's they bring it back first.
    pub(crate) fn hands_full(&self, seat: usize) -> Option<String> {
        let a = &self.agents[seat];
        let InHand::Found(loss) = self.in_hand(a)? else {
            return None;
        };
        let Now::Carried { to, .. } = &loss.now else {
            unreachable!("it is in hand")
        };
        let who = a.who(seat);
        Some(format!("{who} brings 1 {} to {to} first", loss.good))
    }

    /// Why somebody cannot be taken off the ground: a load is theirs to
    /// bring, or lies beside them.
    pub(crate) fn keeps_load(&self, seat: usize) -> Option<String> {
        let a = &self.agents[seat];
        let theirs = |l: &&Loss| l.out() && l.by.is_some() && l.by == a.person;
        let lies = (a.lies_with())
            .or_else(|| self.losses().iter().find(theirs)?.by.as_ref())
            .map(|load| format!("the load of {load} is not brought yet"));
        self.hands_full(seat).or(lies)
    }

    /// Who comes for the load beside somebody who fell.
    #[cfg(feature = "viewer")]
    pub(crate) fn awaited_by(&self, seat: usize) -> Option<&PersonId> {
        let load = self.agents[seat].lies_with()?;
        let its = |l: &&Loss| l.out() && l.by.as_ref() == Some(load);
        self.losses().iter().find(its)?.now.taker()
    }

    /// The nearest load that somebody could be told to take up: its name, the
    /// good, and how far off it lies.
    #[cfg(feature = "viewer")]
    pub(crate) fn nearest_load(&self, seat: usize) -> Option<(PersonId, String, f64)> {
        let a = &self.agents[seat];
        if !a.kind.carries() || self.hauls(seat).is_some() {
            return None;
        }
        // Indoors it is as far as from the door.
        let from = (self.body(seat)).or_else(|| Some(a.walk.as_deref()?.door()));
        let from = from.unwrap_or_default();
        (self.losses().iter())
            .filter(|l| l.now == Now::Lies)
            .filter_map(|l| Some((l.by.clone()?, l.good.clone(), l.at.distance(from))))
            .min_by(|a, b| a.2.total_cmp(&b.2))
    }

    /// Whether somebody is on the way there with such a load.
    pub(super) fn hauled_to(&self, site: &str) -> bool {
        let there = |l: &Loss| matches!(&l.now, Now::Carried { to, .. } if to == site);
        self.losses().iter().any(there)
    }

    /// The place somebody brings a load for a site to.
    fn by_door(&self, site: &str) -> Place {
        let work = self.builds().iter().find(|b| b.id == site);
        work.map_or_else(
            || Place::Site(site.into()),
            |b| Place::Ground(b.drop.road.into()),
        )
    }

    /// Tell somebody off the job to take up a load that lies somewhere.
    pub(crate) fn take_load(
        &mut self,
        seat: usize,
        load: &PersonId,
        ways: &mut impl Ways,
    ) -> Result<Taking, Denied> {
        let a = &self.agents[seat];
        let who = a.who(seat);
        if !a.kind.carries() {
            return Err(format!("{who} cannot carry").into());
        }
        if !a.off || self.builds_now(a) {
            return Err("Take them off the job first".into());
        }
        let taker = a.person.clone().ok_or("They are nobody in particular")?;
        let board = self.supply.as_ref().ok_or("start a supply trial first")?;
        let row = (board.lost.iter())
            .position(|l| l.by.as_ref() == Some(load) && l.out())
            .ok_or_else(|| format!("no load of {load} lies here"))?;
        let loss = &board.lost[row];
        match &loss.now {
            Now::Carried { taker, .. } => {
                return Err(has_it(taker, "has it in hand"));
            }
            Now::Awaits { taker: other } if *other != taker => {
                return Err(has_it(other, "is on the way to it"));
            }
            _ => {}
        }
        let (good, at) = (loss.good.clone(), loss.at);
        let to = (board.goals(loss).into_iter().next())
            .ok_or_else(|| format!("nobody here ordered 1 {good}, or takes it back"))?
            .0;
        let frees = a.free || self.hauls(seat).is_some_and(|l| l.frees);
        let sent = self.send(seat, Place::Ground(at.xz().into()), ways)?;
        if (self.stops_at(seat)).is_none_or(|stop| stop.distance(at.xz()) > BESIDE) {
            return Err("There is no room to stand by it".into());
        }
        self.let_lie(seat);
        let loss = &mut self.supply.as_mut().expect("just asked").lost[row];
        (loss.now, loss.look, loss.frees) = (Now::Awaits { taker }, 0, frees);
        Ok(Taking {
            tick: self.tick,
            load: load.clone(),
            good,
            at,
            to,
            sets_out: sent.outcome,
        })
    }

    /// Who comes for whose load, for the trial after this one, and whether
    /// nothing else holds them.
    pub(crate) fn comers(&self) -> Vec<([PersonId; 2], bool)> {
        let comes = |l: &Loss| match &l.now {
            Now::Awaits { taker } => Some(([taker.clone(), l.by.clone()?], l.frees)),
            _ => None,
        };
        self.losses().iter().filter_map(comes).collect()
    }

    /// They do so still, from the trial before. Whoever is on a crew now has
    /// their work.
    pub(crate) fn come_on(&mut self, comers: Vec<([PersonId; 2], bool)>) {
        for ([taker, load], frees) in comers {
            let out = (self.seat(&taker)).is_some_and(|seat| self.agents[seat].lane.is_none());
            let mut lost = self.supply.iter_mut().flat_map(|board| &mut board.lost);
            if out && let Some(loss) = lost.find(|l| l.by.as_ref() == Some(&load)) {
                (loss.now, loss.frees) = (Now::Awaits { taker }, frees);
            }
        }
    }

    /// Somebody comes for no load any more. Anybody else may.
    pub(super) fn let_lie(&mut self, seat: usize) {
        let Some(who) = &self.agents[seat].person else {
            return;
        };
        for loss in self.supply.iter_mut().flat_map(|board| &mut board.lost) {
            if matches!(&loss.now, Now::Awaits { taker } if taker == who) {
                loss.now = Now::Lies;
            }
        }
    }

    /// Somebody stands by a load: they take it up and set out with it, if it
    /// has somewhere to go and a way leads there. Else they try again. Whoever
    /// has it in hand and no way on goes elsewhere with it, or sets it down.
    pub(crate) fn lift(&mut self, seat: usize, ways: &mut impl Ways) {
        let taker = self.agents[seat].person.clone();
        let board = self.supply.as_mut().expect("a load is on record");
        let theirs = |l: &Loss| taker.is_some() && l.now.taker() == taker.as_ref();
        let Some(row) = board.lost.iter().position(theirs) else {
            return;
        };
        let held = board.lost[row].carried();
        if held {
            let request = board.lost[row].counts_for();
            board.lose(request);
            board.lost[row].now = Now::Lies;
        }
        let goals = board.goals(&board.lost[row]);
        let sent = goals.into_iter().find(|(to, _)| {
            ways.anew();
            let to = self.by_door(to);
            self.send(seat, to, ways).is_ok()
        });
        let board = self.supply.as_mut().expect("a load is on record");
        let loss = &mut board.lost[row];
        let Some((to, request)) = sent else {
            loss.look = self.tick + RETRY;
            if held {
                self.set_down(seat, row);
            }
            return;
        };
        let taker = taker.expect("whoever takes it is somebody");
        loss.now = Now::Carried { taker, to, request };
        let load = loss.by.clone();
        board.find(request);
        let mut agents = self.agents.iter_mut();
        let beside = agents.find(|a| a.lies_with().is_some() && a.lies_with() == load.as_ref());
        if let Some(fallen) = beside.and_then(|a| a.fallen.as_deref_mut()) {
            (fallen.load, fallen.known) = (None, None);
        }
    }

    /// Somebody leaves a load where they stand, and goes nowhere any more.
    /// Whoever it fell from first has it on record, as nobody lies there.
    fn set_down(&mut self, seat: usize, row: usize) {
        let a = &mut self.agents[seat];
        let at = a.at().expect("they stand there");
        let walk = a.walk.as_mut().expect("they stand there");
        (walk.to, walk.barred) = (None, false);
        let loss = &mut self.supply.as_mut().expect("a load is on record").lost[row];
        loss.at = at;
        let first = self.agents.iter_mut().find(|a| a.person == loss.by);
        let fallen = first.and_then(|a| a.fallen.as_deref_mut());
        let fallen = fallen.expect("nobody leaves whose load is about");
        (fallen.load, fallen.known) = (Some(loss.good.clone()), loss.known(Some(at)));
    }

    /// The load somebody set down where they stand still.
    #[cfg(feature = "viewer")]
    pub(crate) fn has_set_down(&self, seat: usize) -> Option<&Loss> {
        let at = self.agents[seat].at()?;
        let lies = |l: &&Loss| l.now == Now::Lies && l.at == at;
        self.losses().iter().find(lies)
    }

    /// After a tick: loads that are where they were to go, and whoever has
    /// come to one. Whoever was told something else no longer goes for it.
    pub(super) fn haul(&mut self) {
        let Some(board) = &self.supply else {
            return;
        };
        let mut lift = None;
        for row in 0..board.lost.len() {
            let board = self.supply.as_ref().expect("a load is on record");
            let loss = &board.lost[row];
            let Some(seat) = loss.now.taker().and_then(|who| self.seat(who)) else {
                continue;
            };
            let a = &self.agents[seat];
            let walk = a.walk.as_deref();
            let there = walk.is_some_and(|w| w.phase == Phase::Stands && !w.barred);
            let now = if matches!(loss.now, Now::Carried { .. }) {
                if there {
                    let at = a.at().expect("they stand there");
                    let board = self.supply.as_mut().expect("a load is on record");
                    board.put_in(row, self.tick);
                    board.lost[row].at = at;
                    // From here they go to their place like any who stray.
                    self.agents[seat].free |= board.lost[row].frees;
                    self.status = TrafficStatus::Running;
                } else if walk.is_some_and(|w| w.phase == Phase::Stands) {
                    // They were stopped on the way.
                    self.status = TrafficStatus::Running;
                    lift = lift.or(Some(seat));
                }
                continue;
            } else {
                walk.and_then(|w| w.to.as_ref())
            };
            if !a.off || now != Some(&Place::Ground(loss.at.xz().into())) {
                self.supply.as_mut().expect("a load is on record").lost[row].now = Now::Lies;
            } else if there {
                // The valley knows the ways, and is asked for one at a time.
                self.status = TrafficStatus::Running;
                if lift.is_none() && self.tick >= loss.look {
                    lift = Some(seat);
                }
            }
        }
        if lift.is_some() {
            self.asks_for_way(lift);
        }
    }

    /// Whoever falls lets go of what they have in hand. It lies there under
    /// the name it had.
    pub(super) fn let_fall(&mut self, seat: usize, at: DVec3) -> Option<(String, Option<Known>)> {
        let who = self.agents[seat].person.clone()?;
        let board = self.supply.as_mut()?;
        let row = (board.lost.iter()).position(|l| l.now.taker() == Some(&who))?;
        let loss = &mut board.lost[row];
        let was = std::mem::take(&mut loss.now);
        let Now::Carried { request, .. } = was else {
            return None;
        };
        loss.at = at;
        let load = (loss.good.clone(), loss.known(None));
        board.lose(request);
        Some(load)
    }

    /// The load beside somebody who fell in an earlier delivery can be taken
    /// up in this one.
    pub(super) fn recall_load(&mut self, seat: usize) {
        let a = &self.agents[seat];
        let (Some(fallen), Some(load)) = (a.fallen.as_deref(), a.lies_with()) else {
            return;
        };
        let (Some(good), Some(board)) = (&fallen.load, &mut self.supply) else {
            return;
        };
        board.lost.push(Loss {
            tick: 0,
            ticket: None,
            good: good.clone(),
            at: fallen.apart().unwrap_or(fallen.at),
            by: Some(load.clone()),
            bound: fallen.known.as_ref().and_then(|k| k.bound.clone()),
            now: Now::Lies,
            look: 0,
            frees: false,
        });
    }
}

impl Fallen {
    /// Where the load on record with them was set down, if not beside them.
    pub(crate) fn apart(&self) -> Option<DVec3> {
        self.known.as_ref()?.at
    }
}

impl Agent {
    /// The name of the load on record with them, which lies beside them or
    /// where somebody set it down.
    fn lies_with(&self) -> Option<&PersonId> {
        let Fallen { load, known, .. } = self.fallen.as_deref()?;
        load.as_ref()?;
        // One from before loads had names is their own.
        known.as_ref().map(|k| &k.load).or(self.person.as_ref())
    }
}

impl crate::fingerprint::Canonical for Now {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        match self {
            Self::Lies => "lies".feed(out),
            Self::Awaits { taker } => {
                "awaits".feed(out);
                taker.feed(out);
            }
            Self::Carried { taker, to, request } => {
                "carried".feed(out);
                taker.feed(out);
                to.feed(out);
                request.feed(out);
            }
            Self::Brought { to, on } => {
                "brought".feed(out);
                to.feed(out);
                on.feed(out);
            }
        }
    }
}
