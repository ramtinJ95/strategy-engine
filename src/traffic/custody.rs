//! Run-local observations. A ticket identifies demand, not a physical crate.
//! Its request fixes both bins and the good. The source owns the load until
//! hand-off; the resident slot identifies the carrier, not the owner.
use super::{Agent, State};
use crate::fingerprint::{Canonical, Section, record, tags};
use std::collections::VecDeque;

#[cfg(test)]
mod tests;

const HISTORY: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ticket {
    request: usize,
    unit: u32,
    attempt: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Reserved,
    Carried,
    AtDestination,
    Delivered,
    #[expect(dead_code, reason = "no loss policy in this trial")]
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Event {
    tick: u64,
    resident: usize,
    ticket: Ticket,
    stage: Stage,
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

impl Custody {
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
        self.active[event.resident] =
            (!matches!(event.stage, Stage::Delivered | Stage::Lost)).then_some(event);
    }

    pub(super) fn reserve(&mut self, tick: u64, request: usize, start: usize, crew: &[Agent]) {
        for (slot, agent) in crew.iter().enumerate() {
            if agent.state == State::Queued {
                let ticket = self.issue(request);
                self.record(Event {
                    tick,
                    resident: start + slot,
                    ticket,
                    stage: Stage::Reserved,
                });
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

record!(Ticket: request, unit, attempt);
tags!(Stage { Reserved = 0, Carried = 1, AtDestination = 2, Delivered = 3, Lost = 4 });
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
