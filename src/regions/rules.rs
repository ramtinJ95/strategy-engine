//! A delivery under a rule in Luau: its ticks, and the orders that the rule
//! gives between them. The region worker lets the rule hear the news and
//! takes its orders on the delivery by the handlers that take the player's;
//! they go into the same log here with the name of who gave them. A replay
//! takes them from there and must not run a handler for them again.
use super::{Action, Cache, worker};
use crate::{
    Trial,
    script::{News, Tick},
    traffic::custody::{Ordered, Trace},
};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

/// The answer, if it comes in time. Without a limit it is waited for.
fn within<T>(
    answer: &Receiver<Result<T, String>>,
    patience: Option<Duration>,
) -> Option<Result<T, String>> {
    let answer = match patience {
        None => (answer.recv()).map_err(|_| RecvTimeoutError::Disconnected),
        Some(wait) => answer.recv_timeout(wait),
    };
    match answer {
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => Some(Err("the region worker stopped".into())),
        Ok(answer) => Some(answer),
    }
}

/// What the delivery stands still for at its tick.
pub(super) struct Awaited {
    since: Instant,
    what: What,
}

enum What {
    /// The rule hears the news.
    Heard(Receiver<worker::Heard>),
    /// A piece of work that is done is put up. The edit that does it.
    Stood(Action, Receiver<worker::LiveResult>),
}

impl Cache {
    /// Play a delivery. After each tick, what is built through stands, and
    /// then a rule hears the news: what it orders holds from the next tick
    /// on. A window does not wait long for either: the delivery then stands
    /// at that tick until `hear_out`.
    pub(super) fn play(&mut self, ticks: u32) -> Result<(), String> {
        let began = self.trial_tick().unwrap_or(0);
        let goal = began + u64::from(ticks);
        loop {
            if !self.hear_out(self.patience)? {
                return Ok(());
            }
            let Some(Trial::Traffic(t)) = self.prepared.as_mut().map(|p| &mut p.trial) else {
                return Ok(());
            };
            if t.tick >= goal {
                return Ok(());
            }
            self.slot.advance(t, goal)?;
            if self.slot.listens() {
                // The clock moves on with the ticks, once they are played.
                let mut clock = self.environment;
                clock.advance((t.tick - began) as u32);
                self.unheard = Some(clock.minute());
            }
        }
    }

    /// Whatever has to be over before the delivery goes on from its tick, or
    /// takes an order. The order is the same in a replay, which has what a
    /// rule ordered in its log.
    fn next_awaited(&mut self) -> Result<Option<Awaited>, String> {
        let Some(Trial::Traffic(t)) = self.prepared.as_ref().map(|p| &p.trial) else {
            self.unheard = None;
            return Ok(None);
        };
        let what = if let Some(build) = t.due_build() {
            let edit = Action::from(t.builds()[build].work.clone());
            self.await_look()?;
            let prepared = self.prepared.as_ref().expect("a delivery");
            What::Stood(edit, self.worker.stand(self.revision, build, prepared)?)
        } else if let Some(minute) = self.unheard.take() {
            let tick = News::Tick(Tick {
                tick: t.tick,
                minute,
            });
            let mut news: Vec<_> = t.news().chain([tick]).collect();
            if !news.iter().any(|news| self.slot.hears(news)) {
                return Ok(None);
            }
            // Only a rule that hears of this tick is told of it.
            if !news.last().is_some_and(|tick| self.slot.hears(tick)) {
                news.pop();
            }
            What::Heard(self.worker.hear(worker::Hearing {
                news,
                slot: self.slot.again()?,
                prepared: self.prepared.clone().expect("a delivery"),
                people: self.people.clone(),
                navigation:
                    (self.worker.navigation.clone()).ok_or("package has no navigation section")?,
                revision: self.revision,
            })?)
        } else {
            return Ok(None);
        };
        Ok(Some(Awaited {
            since: Instant::now(),
            what,
        }))
    }

    /// Refuse to mend at once, or to take back, the damage that somebody is
    /// to repair.
    pub(super) fn leave_to_work(&self, action: &Action) -> Result<(), String> {
        use crate::traffic::build::Job;
        let last = self.edits.last().map(|(edit, _)| edit);
        let (id, part) = match (action, last) {
            (Action::Repair { id, part }, _)
            | (Action::UndoLayout {}, Some(Action::Break { id, part })) => (id, part),
            _ => return Ok(()),
        };
        let mends =
            |work: &Job| matches!(work, Job::Repair { id: i, part: p } if i == id && p == part);
        let mut builds = self.walked().into_iter().flat_map(|t| t.builds());
        match builds.find(|b| b.open() && mends(&b.work)) {
            Some(b) => Err(format!("Its repair is ordered · Cancel {} first", b.id)),
            None => Ok(()),
        }
    }

    /// Go on from what the delivery stands still for, if that is through.
    /// Whether nothing is left of it. Each part of it is waited for this long
    /// at most, or until it is there.
    pub(crate) fn hear_out(&mut self, patience: Option<Duration>) -> Result<bool, String> {
        loop {
            if self.awaited.is_none() {
                self.awaited = self.next_awaited()?;
            }
            match &self.awaited {
                None => {
                    self.notice()?;
                    return Ok(true);
                }
                Some(Awaited {
                    what: What::Heard(heard),
                    ..
                }) => {
                    let Some(heard) = within(heard, patience) else {
                        return Ok(false);
                    };
                    self.awaited = None;
                    let heard = heard?;
                    (self.prepared, self.slot) = (Some(heard.prepared), heard.slot);
                    for (order, by) in heard.orders {
                        self.giver = Some(by);
                        self.ordered(&order);
                    }
                    self.giver = None;
                }
                Some(Awaited {
                    what: What::Stood(edit, stood),
                    ..
                }) => {
                    let Some(stood) = within(stood, patience) else {
                        return Ok(false);
                    };
                    let edit = edit.clone();
                    self.awaited = None;
                    // A look that is still being worked out keeps its place.
                    let look = self.requested.replace(edit);
                    self.by_clock = true;
                    let stood = stood.map(|update| self.apply_live(update));
                    self.by_clock = false;
                    self.requested = look;
                    self.stood.extend(stood?);
                }
            }
        }
    }

    /// Whether the delivery stands still at its tick for something.
    pub(crate) fn waits(&self) -> bool {
        self.awaited.is_some()
    }

    /// Leave nothing half done on the land: a part that is being put up
    /// stands first.
    pub(super) fn let_stand(&mut self) -> Result<(), String> {
        if matches!(&self.awaited, Some(a) if matches!(a.what, What::Stood(..))) {
            self.hear_out(None)?;
        }
        Ok(())
    }

    /// How long the rule has been hearing the news of this tick.
    pub(crate) fn hearing_for(&self) -> Option<Duration> {
        let heard = |a: &&Awaited| matches!(a.what, What::Heard(_));
        (self.awaited.as_ref().filter(heard)).map(|a| a.since.elapsed())
    }

    /// Every order this delivery took, oldest first. The log holds the
    /// layout edits made under it as well.
    pub(crate) fn orders(&self) -> impl DoubleEndedIterator<Item = Ordered<'_>> {
        let log = self.played.iter().flat_map(|played| played.orders());
        log.filter(|o| {
            matches!(
                o.order,
                Action::Restock { .. }
                    | Action::Reorder { .. }
                    | Action::SetNeed { .. }
                    | Action::Convoy { .. }
                    | Action::Duty { .. }
                    | Action::Send { .. }
                    | Action::OrderWork { .. }
                    | Action::CancelWork { .. }
                    | Action::Group { .. }
                    | Action::PutPerson { .. }
                    | Action::RemovePerson { .. }
            )
        })
    }

    pub(super) fn custody(
        &self,
        since: Option<u64>,
        limit: Option<usize>,
    ) -> Result<Trace<'_>, String> {
        let Some(Trial::Traffic(t)) = self.prepared.as_ref().map(|p| &p.trial) else {
            return Err("start a supply trial first".into());
        };
        let mut trace = t.custody_trace(since, limit)?;
        for row in trace.active.iter_mut().chain(&mut trace.events) {
            row.name = row.person.and_then(|id| self.name(id));
        }
        trace.orders = (self.orders().rev()).take(limit.unwrap_or(64)).collect();
        trace.orders.reverse();
        Ok(trace)
    }
}
