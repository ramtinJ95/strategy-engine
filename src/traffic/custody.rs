//! Run-local observations. A ticket identifies demand, not a physical crate.
//! Its request fixes both bins and the good. The source owns the load until
//! hand-off; the resident slot identifies the carrier, not the owner.
use super::{Agent, State, Traffic};
use crate::fingerprint::{Canonical, Section, record, tags};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[cfg(test)]
mod tests;

const HISTORY: usize = 4096;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    pub request: usize,
    pub unit: u32,
    pub attempt: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"reassigned"}}}]))]
pub struct Reassignment {
    pub tick: u64,
    pub resident: usize,
    pub released: Ticket,
    /// None means the resident is idle at home for this trip.
    pub reserved: Option<Ticket>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Reserved,
    Carried,
    AtDestination,
    Delivered,
    Lost,
    Released,
    /// Back in the source it came from, with nothing delivered.
    Returned,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub tick: u64,
    pub resident: usize,
    pub ticket: Ticket,
    pub stage: Stage,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Custody {
    active: Box<[Option<Event>]>,
    issued: Box<[u32]>,
    reusable: Vec<Ticket>,
    limit: usize,
    oldest: u64,
    events: VecDeque<Event>,
}

crate::state::state!(plain Ticket, Stage);
crate::state::state!(Event { kept: tick, resident, ticket, stage; });
crate::state::state!(Custody {
    kept: active, issued, reusable, oldest, events;
    made: limit = HISTORY;
    then: Custody::make_room;
});

impl Clone for Custody {
    fn clone(&self) -> Self {
        // Cloning a queue alone can lose the spare capacity needed next tick.
        let mut copy = Self::new(self.active.len(), self.issued.len());
        copy.active.copy_from_slice(&self.active);
        copy.issued.copy_from_slice(&self.issued);
        copy.reusable.extend_from_slice(&self.reusable);
        copy.limit = self.limit;
        copy.oldest = self.oldest;
        copy.events.extend(&self.events);
        copy
    }
}

// An active ticket can predate the retained history. Preserve it separately,
// but refill the fresh trial's ring so a resumed turn cannot allocate.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    oldest: u64,
    #[serde(deserialize_with = "crate::journal::bounded::<_, _, HISTORY>")]
    events: Vec<Event>,
    #[serde(deserialize_with = "crate::journal::bounded::<_, _, { super::MAX_AGENTS }>")]
    active: Vec<Event>,
}

impl Snapshot {
    // Compact JSON: 55 bytes with empty arrays and the widest oldest cursor.
    // Each event (including ticket, "at_destination" and comma) is at most
    // 168 bytes. Neither array has a trailing comma.
    pub(super) const MAX_BYTES: usize = 55 + (HISTORY + super::MAX_AGENTS) * 168 - 2;

    #[cfg(test)]
    pub(super) fn widest() -> Self {
        let event = Event {
            tick: u64::MAX,
            resident: usize::MAX,
            ticket: Ticket {
                request: usize::MAX,
                unit: u32::MAX,
                attempt: u32::MAX,
            },
            stage: Stage::AtDestination,
        };
        Self {
            oldest: u64::MAX,
            events: vec![event; HISTORY],
            active: vec![event; super::MAX_AGENTS],
        }
    }
}

impl Custody {
    /// The next ticks allocate nothing.
    fn make_room(&mut self) -> Result<(), String> {
        *self = self.clone();
        Ok(())
    }

    /// Whether everyone here has at most a load of an order that is there, and
    /// each order as many under way as its crews do.
    pub(super) fn fits(&self, residents: usize, held: &[u32]) -> bool {
        let mut left = held.to_vec();
        let known = |t: Ticket| self.issued.get(t.request).is_some_and(|&n| t.unit < n);
        self.active.len() == residents
            && self.issued.len() == held.len()
            && (self.reusable.iter().copied())
                .chain(self.events.iter().map(|e| e.ticket))
                .all(known)
            && self.events.iter().all(|e| e.resident < residents)
            && self.active.iter().enumerate().all(|(id, load)| {
                load.is_none_or(|e| {
                    let one = known(e.ticket) && e.resident == id && left[e.ticket.request] > 0;
                    left[e.ticket.request] -= u32::from(one);
                    one
                })
            })
            && left.iter().all(|&n| n == 0)
    }

    /// There are this many people now. Whoever comes or goes has no load.
    pub(super) fn resize(&mut self, residents: usize) {
        let mut active = std::mem::take(&mut self.active).into_vec();
        debug_assert!(active.iter().skip(residents).all(Option::is_none));
        active.resize(residents, None);
        self.active = active.into_boxed_slice();
    }

    /// There are this many requests now.
    pub(super) fn more_requests(&mut self, requests: usize) {
        let mut issued = std::mem::take(&mut self.issued).into_vec();
        issued.resize(requests, 0);
        self.issued = issued.into_boxed_slice();
    }

    pub(super) fn tickets(&self, range: std::ops::Range<usize>) -> Vec<Ticket> {
        self.active[range]
            .iter()
            .flatten()
            .map(|e| e.ticket)
            .collect()
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        Snapshot {
            oldest: self.oldest,
            events: self.events.iter().copied().collect(),
            active: self.active.iter().flatten().copied().collect(),
        }
    }

    pub(super) fn restore(
        &mut self,
        log: Snapshot,
        board: &super::Supply,
        tick: u64,
    ) -> Result<(), String> {
        // Reassignment is replay-only: checkpoints have one ticket per claimed unit.
        for (issued, r) in self.issued.iter_mut().zip(&board.requests) {
            *issued = r.demand.units - r.unclaimed;
        }
        if log.oldest > 4 * u64::from(u32::MAX) * super::MAX_FLOWS as u64
            || log.events.iter().chain(&log.active).any(|e| {
                e.tick > tick
                    || e.resident >= self.active.len()
                    || e.ticket.attempt != 1
                    || self
                        .issued
                        .get(e.ticket.request)
                        .is_none_or(|&n| e.ticket.unit >= n)
            })
        {
            return Err("invalid checkpoint custody ticket".into());
        }
        self.active.fill(None);
        for e in log.active {
            if self.active[e.resident].replace(e).is_some() {
                return Err("duplicate checkpoint carrier".into());
            }
        }
        self.oldest = log.oldest;
        self.events.clear();
        self.events.extend(log.events);
        Ok(())
    }

    // The supply compiler bounds both counts before creating the trial.
    pub(super) fn new(residents: usize, requests: usize) -> Self {
        Self {
            active: vec![None; residents].into_boxed_slice(),
            issued: vec![0; requests].into_boxed_slice(),
            reusable: Vec::with_capacity(residents),
            limit: HISTORY,
            oldest: 0,
            events: VecDeque::with_capacity(HISTORY),
        }
    }

    fn issue(&mut self, request: usize) -> Ticket {
        if let Some(i) = self.reusable.iter().position(|t| t.request == request) {
            let mut ticket = self.reusable.remove(i);
            ticket.attempt += 1;
            return ticket;
        }
        let unit = self.issued[request];
        self.issued[request] += 1;
        Ticket {
            request,
            unit,
            attempt: 1,
        }
    }

    fn record(&mut self, event: Event) {
        if self.events.len() == self.limit {
            self.events.pop_front();
            self.oldest += 1;
        }
        self.events.push_back(event);
        self.active[event.resident] = (!matches!(
            event.stage,
            Stage::Delivered | Stage::Lost | Stage::Released | Stage::Returned
        ))
        .then_some(event);
    }

    pub(super) fn reservation(&self, resident: usize) -> Result<Ticket, String> {
        match self.active.get(resident).ok_or("unknown resident")? {
            Some(e) if e.stage == Stage::Reserved => {
                if e.ticket.attempt == u32::MAX {
                    return Err("ticket retry limit reached".into());
                }
                Ok(e.ticket)
            }
            Some(_) => Err("carrier already has cargo".into()),
            None => Err("resident has no reservation".into()),
        }
    }

    pub(super) fn release(&mut self, tick: u64, resident: usize, ticket: Ticket) {
        self.reusable.push(ticket);
        self.record(Event {
            tick,
            resident,
            ticket,
            stage: Stage::Released,
        });
    }

    /// The source has the load again that this resident had left with.
    pub(super) fn give_back(&mut self, tick: u64, resident: usize) {
        let load = self.active[resident].expect("a load");
        self.reusable.push(load.ticket);
        self.record(Event {
            tick,
            stage: Stage::Returned,
            ..load
        });
    }

    /// The load is gone for good. The next to take that unit out has another.
    pub(super) fn lose(&mut self, tick: u64, resident: usize) -> Ticket {
        let load = self.active[resident].expect("a load");
        self.reusable.push(load.ticket);
        self.record(Event {
            tick,
            stage: Stage::Lost,
            ..load
        });
        load.ticket
    }

    pub(super) fn reserve_one(&mut self, tick: u64, resident: usize, request: usize) -> Ticket {
        let ticket = self.issue(request);
        self.record(Event {
            tick,
            resident,
            ticket,
            stage: Stage::Reserved,
        });
        ticket
    }

    pub(super) fn reserve(&mut self, tick: u64, request: usize, start: usize, crew: &[Agent]) {
        for (slot, agent) in crew.iter().enumerate() {
            if agent.state == State::Queued {
                self.reserve_one(tick, start + slot, request);
            }
        }
    }

    // Districts have joined and settle has credited every arrival. Publish
    // transitions in roster order, including a possible zero-length trip.
    pub(super) fn commit(&mut self, tick: u64, agents: &[Agent]) {
        for (id, agent) in agents.iter().enumerate() {
            let Some(load) = self.active[id] else {
                continue;
            };
            let arrived = agent.arrived_at == Some(tick);
            if load.stage == Stage::Reserved && (agent.position.is_some() || arrived) {
                self.record(Event {
                    tick,
                    stage: Stage::Carried,
                    ..load
                });
            }
            if arrived {
                self.record(Event {
                    tick,
                    stage: Stage::AtDestination,
                    ..load
                });
                self.record(Event {
                    tick,
                    stage: Stage::Delivered,
                    ..load
                });
            }
        }
    }

    // Sequence of events[i] is oldest + i. Only a wrapped log loses its prefix.
    #[cfg(test)]
    fn history(&self) -> (u64, bool, &VecDeque<Event>) {
        (self.oldest, self.oldest != 0, &self.events)
    }

    #[cfg(test)]
    pub(super) fn assert_single_reservation(
        &self,
        tick: u64,
        resident: usize,
        request: usize,
        unit: u32,
    ) {
        let reservation = Event {
            tick,
            resident,
            ticket: Ticket {
                request,
                unit,
                attempt: 1,
            },
            stage: Stage::Reserved,
        };
        let mut events = self.events.iter().filter(|e| e.tick == tick);
        assert_eq!(events.next(), Some(&reservation));
        assert_eq!(events.next(), None);
        assert_eq!(self.active[resident], Some(reservation));
    }

    #[cfg(test)]
    pub(super) fn trace_bytes(&self) -> Vec<u8> {
        let (oldest, truncated, events) = self.history();
        let row = |e: &Event| {
            let Ticket {
                request,
                unit,
                attempt,
            } = e.ticket;
            (e.tick, e.resident, request, unit, attempt, e.stage as u8)
        };
        let active: Vec<_> = self.active.iter().flatten().map(row).collect();
        let log: Vec<_> = events.iter().map(row).collect();
        serde_json::to_vec(&(oldest, truncated, active, log)).unwrap()
    }
}

// Reply supplies this discriminator when serializing the session response.
fn reply_tag(schema: &mut schemars::Schema) {
    schema.get_mut("properties").unwrap()["result"] =
        serde_json::json!({"type": "string", "const": "custody_trace"});
    schema
        .get_mut("required")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push("result".into());
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = reply_tag, rename = "CustodyTrace")]
pub struct Trace<'a> {
    pub tick: u64,
    pub oldest: u64,
    /// True if the ring has dropped a prefix, independent of pagination.
    pub truncated: bool,
    pub requests: Vec<Balance>,
    pub active: Vec<Row<'a>>,
    pub events: Vec<Row<'a>>,
    /// What sites were to use up and did not have, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unmet: Vec<super::needs::MissRow<'a>>,
    /// How many before those are not listed.
    #[serde(skip_serializing_if = "is_zero")]
    pub unmet_dropped: u64,
    /// The latest orders the delivery took, oldest first. Only a streamed
    /// session keeps who gave them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub orders: Vec<Ordered<'a>>,
    /// The loads that fell with their carrier, oldest first, and what has
    /// become of each.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub lost: &'a [super::haul::Loss],
    /// The latest blows that landed, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blows: Vec<&'a crate::harm::Blow>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// An order that a delivery took, on the tick it took it.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Ordered<'a> {
    pub tick: u64,
    pub order: &'a crate::regions::Action,
    /// The script that gave it. The player's orders have none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<&'a crate::script::Giver>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Balance {
    pub units: u32,
    pub unclaimed: u32,
    pub delivered: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Holder {
    Source,
    Resident,
    Destination,
    Lost,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Row<'a> {
    #[serde(flatten)]
    pub event: Event,
    /// Who had that seat then, if it is still known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<&'a crate::people::PersonId>,
    /// What they are called. The valley that has them fills it in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<&'a str>,
    /// Null only for active tickets whose last transition predates the ring.
    pub sequence: Option<u64>,
    pub source: &'a str,
    pub source_bin: usize,
    pub destination: &'a str,
    pub destination_bin: usize,
    pub good: &'a str,
    pub quantity: u32,
    pub previous: Holder,
    pub next: Holder,
}

impl Traffic {
    #[cfg(feature = "viewer")]
    pub(crate) fn reservations(&self) -> impl Iterator<Item = (usize, usize)> + Clone {
        self.custody
            .iter()
            .flat_map(|c| c.active.iter().flatten())
            .filter(|e| e.stage == Stage::Reserved)
            .map(|e| (e.resident, e.ticket.request))
    }

    pub fn custody_trace(
        &self,
        since: Option<u64>,
        limit: Option<usize>,
    ) -> Result<Trace<'_>, String> {
        let limit = limit.unwrap_or(64);
        if !(1..=256).contains(&limit) {
            return Err("custody trace limit must be 1 to 256".into());
        }
        let board = self.supply.as_ref().ok_or("start a supply trial first")?;
        let c = self.custody.as_ref().expect("supply trial");
        let row = |event: Event, person, sequence| {
            let r = &board.requests[event.ticket.request];
            // Each stage fixes both holders even after the preceding event is evicted.
            use Holder::*;
            let (previous, next) = match event.stage {
                Stage::Reserved | Stage::Released => (Source, Source),
                Stage::Carried => (Source, Resident),
                Stage::AtDestination => (Resident, Destination),
                Stage::Delivered => (Destination, Destination),
                Stage::Lost => (Resident, Lost),
                Stage::Returned => (Resident, Source),
            };
            Row {
                event,
                person,
                name: None,
                sequence,
                source: &r.demand.from,
                source_bin: r.source,
                destination: &r.demand.to,
                destination_bin: r.target,
                good: &r.demand.good,
                quantity: 1,
                previous,
                next,
            }
        };
        let first = since.map_or_else(
            || c.events.len().saturating_sub(limit),
            |s| s.saturating_sub(c.oldest).min(c.events.len() as u64) as usize,
        );
        let (unmet_dropped, unmet) = board.miss_rows(limit);
        let mut last = vec![None; c.active.len()];
        let mut events = Vec::new();
        for (i, &e) in c.events.iter().enumerate() {
            let seq = Some(c.oldest + i as u64);
            last[e.resident] = seq;
            if (first..first + limit).contains(&i) {
                events.push(row(e, self.who_had(e.resident, e.tick), seq));
            }
        }
        Ok(Trace {
            tick: self.tick,
            oldest: c.oldest,
            truncated: c.oldest != 0,
            requests: board
                .requests
                .iter()
                .map(|r| Balance {
                    units: r.demand.units,
                    unclaimed: r.unclaimed,
                    delivered: r.delivered,
                })
                .collect(),
            active: c
                .active
                .iter()
                .flatten()
                .map(|&e| {
                    let holder = self.agents[e.resident].person.as_ref();
                    row(e, holder, last[e.resident])
                })
                .collect(),
            events,
            unmet,
            unmet_dropped,
            orders: Vec::new(),
            lost: self.losses(),
            blows: Vec::new(),
        })
    }
}

record!(Ticket: request, unit, attempt);
tags!(Stage { Reserved = 0, Carried = 1, AtDestination = 2, Delivered = 3, Lost = 4, Released = 5,
    Returned = 6 });
record!(Event: tick, resident, ticket, stage);

impl Canonical for Custody {
    fn feed(&self, out: &mut Section) {
        let Self {
            active,
            issued,
            reusable,
            limit,
            oldest,
            events,
        } = self;
        active.feed(out);
        issued.feed(out);
        reusable.feed(out);
        // Trace history is observable on restore. Hash the logical order,
        // never the physical split or spare storage of the ring.
        limit.feed(out);
        oldest.feed(out);
        events.len().feed(out);
        for event in events {
            event.feed(out);
        }
    }
}
