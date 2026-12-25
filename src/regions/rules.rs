//! A delivery under a rule in Luau: its ticks, and the orders that the rule
//! gives between them. The region worker lets the rule hear the news and
//! takes its orders on the delivery by the handlers that take the player's;
//! they go into the same log here with the name of who gave them. A replay
//! takes them from there and must not run a handler for them again.
use super::{Action, Cache, Reply, physical, worker};
use crate::{
    Trial,
    script::{Giver, News, Report, Struck, Tellers, Tick, Turned},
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
    /// Frames that began since.
    frames: u32,
    what: What,
}

enum What {
    /// The rule hears the news.
    Heard(Receiver<worker::Heard>),
    /// A piece of work that is done is put up, or finds its people. The edit
    /// that it ends in.
    Stood(Action, Receiver<worker::LiveResult>),
}

impl Cache {
    /// Whatever has to be over before the delivery goes on from its tick, or
    /// takes an order. The order is the same in a replay, which has what a
    /// rule ordered in its log.
    fn next_awaited(&mut self) -> Result<Option<Awaited>, String> {
        let Some(Trial::Traffic(t)) = self.prepared.as_ref().map(|p| &p.trial) else {
            // With no delivery there is still somebody to tell.
            if std::mem::take(&mut self.untold) {
                self.tell()?;
            }
            return Ok(None);
        };
        let through = t.due_build();
        let what = if let Some(build) = through.or_else(|| t.due_worker()) {
            let edit = Action::from(t.builds()[build].work.clone());
            if through.is_some() {
                self.await_look()?;
            }
            let mut prepared = self.prepared.clone().expect("a delivery");
            prepared.hired = Some(Box::new(self.everyone()));
            What::Stood(edit, self.worker.stand(self.revision, build, prepared)?)
        } else if t.due_hire().is_some() {
            let edit = Action::Staff {};
            let prepared = self.prepared.as_ref();
            let staffed = (self.worker).follow_up(self.revision, edit.clone(), prepared)?;
            What::Stood(edit, staffed)
        } else if std::mem::take(&mut self.untold) {
            let told = self.tell()?;
            let Some(hearing) = self.hearing(told)? else {
                return Ok(None);
            };
            What::Heard(self.worker.hear(hearing)?)
        } else {
            return Ok(None);
        };
        Ok(Some(Awaited {
            since: Instant::now(),
            frames: 0,
            what,
        }))
    }

    /// What the rule is to hear: what this tick brought and what was told on
    /// it. What it orders holds from the next tick on.
    fn hearing(&self, told: Vec<Report>) -> Result<Option<worker::Hearing>, String> {
        let Some(Trial::Traffic(t)) = self.prepared.as_ref().map(|p| &p.trial) else {
            return Ok(None);
        };
        if !self.slot.listens() {
            return Ok(None);
        }
        let now = self.now();
        let tick = News::Tick(Tick {
            tick: t.tick,
            minute: now.minute,
            time: now.minutes(),
        });
        let blows = self.harm.blows().iter().filter(|blow| blow.tick == t.tick);
        let struck = blows.map(|blow| {
            News::Strike(Struck {
                minute: now.minute,
                time: now.minutes(),
                blow: blow.clone(),
            })
        });
        let mut news: Vec<_> = (t.news())
            .chain(struck)
            .chain(told.into_iter().map(News::Sighting))
            .chain([tick])
            .collect();
        if !news.iter().any(|news| self.slot.hears(news)) {
            return Ok(None);
        }
        // Only a rule that hears of this tick is told of it.
        if !news.last().is_some_and(|tick| self.slot.hears(tick)) {
            news.pop();
        }
        Ok(Some(worker::Hearing {
            news,
            slot: self.slot.again()?,
            prepared: self.prepared.clone().expect("a delivery"),
            people: self.people.clone(),
            now,
            book: self.sightings.book.clone(),
            tellers: self.tellers(),
            harm: self.harm.left(),
            asked: self.asked()?,
        }))
    }

    /// Go on from what the delivery stands still for, if that is through: a
    /// way for whoever follows somebody first.
    /// Whether nothing is left of it. Each part of it is waited for this long
    /// at most, or until it is there.
    pub(crate) fn hear_out(&mut self, patience: Option<Duration>) -> Result<bool, String> {
        // A hold that is counted in frames is as long on any machine: what a
        // rule says is left alone until they are over, and all else is waited
        // for.
        let counts = patience.is_some() && self.held_frames > 0;
        let patience = patience.filter(|_| !counts);
        if !self.follow_out(patience)? {
            return Ok(false);
        }
        loop {
            if self.awaited.is_none() {
                self.awaited = self.next_awaited()?;
            }
            match &self.awaited {
                None => {
                    self.look()?;
                    return Ok(true);
                }
                Some(Awaited {
                    what: What::Heard(heard),
                    frames,
                    ..
                }) => {
                    if counts && *frames < self.held_frames {
                        return Ok(false);
                    }
                    let Some(heard) = within(heard, patience) else {
                        return Ok(false);
                    };
                    self.awaited = None;
                    let heard = heard?;
                    let before = self.group_numbers();
                    (self.prepared, self.slot) = (Some(heard.prepared), heard.slot);
                    let mut closures = heard.closures.into_iter();
                    for (order, by) in heard.orders {
                        self.giver = Some(by);
                        if order.closes().is_some() {
                            let closure = closures.next().expect("what it comes to");
                            let closed = self.close(order, closure);
                            let closed = closed.inspect_err(|_| self.giver = None)?;
                            self.stood.extend(closed);
                            continue;
                        }
                        self.ordered(&order);
                        self.job_given(&order);
                        if let Action::Group { people, .. } = &order {
                            self.regrouped(&before, people);
                        }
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
                    let stood = self.follow_from(edit, stood)?;
                    self.stood.extend(stood);
                }
            }
        }
    }

    /// Take a road or a gate that a rule closed or opened, as the player's.
    /// The delivery has gone round it already.
    fn close(
        &mut self,
        order: Action,
        closure: physical::Closure,
    ) -> Result<Option<Reply<'static>>, String> {
        let physical::Closure {
            navigation,
            report,
            dirty,
            ..
        } = &closure;
        let made = physical::Update::Edit {
            navigation: navigation.clone(),
            prepared: self.prepared.take(),
            report: report.clone(),
            change: physical::RoadChange::Closure,
            dirty: dirty.clone(),
        };
        self.worker.publish(closure)?;
        self.apply_as(order, Ok(made))
    }

    /// Whether the delivery stands still at its tick for something.
    pub(crate) fn waits(&self) -> bool {
        self.awaited.is_some() || self.untold || self.follows()
    }

    /// Leave nothing half done on the land: a part that is being put up
    /// stands first.
    pub(super) fn let_stand(&mut self) -> Result<(), String> {
        self.follow_out(None)?;
        let due = match (&self.awaited, self.prepared.as_ref().map(|p| &p.trial)) {
            (Some(a), _) => matches!(a.what, What::Stood(..)),
            (None, Some(Trial::Traffic(t))) => self.untold && t.due_build().is_some(),
            _ => false,
        };
        if due {
            self.hear_out(None)?;
        }
        Ok(())
    }

    /// A frame begins, for a hold that is counted in frames.
    #[cfg(feature = "viewer")]
    pub(crate) fn frame(&mut self) {
        if let Some(awaited) = &mut self.awaited {
            awaited.frames += 1;
        }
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
                    | Action::OrderGood { .. }
                    | Action::SetNeed { .. }
                    | Action::Convoy { .. }
                    | Action::Duty { .. }
                    | Action::Employ { .. }
                    | Action::Send { .. }
                    | Action::OrderWork { .. }
                    | Action::CancelWork { .. }
                    | Action::Group { .. }
                    | Action::GateClosure { .. }
                    | Action::RoadClosure { .. }
                    | Action::PutPerson { .. }
                    | Action::RemovePerson { .. }
                    | Action::Strike { .. }
                    | Action::TakeLoad { .. }
            )
        })
    }

    /// Who last closed or opened a gate or a road, of the orders that no Undo
    /// took back, or None if nobody did. In a save from before that was kept
    /// it was the player, as no script could.
    pub(crate) fn turned_by(&self, id: &str) -> Option<Option<&Giver>> {
        let last = self.turned.get(id).and_then(|turned| turned.by.last());
        let edited = |(edit, _): &(Action, _)| edit.closes().is_some_and(|gate| gate == id);
        (last.map(Option::as_ref)).or_else(|| self.edits.iter().any(edited).then_some(None))
    }

    /// Who gave everyone the last order they had, as their card says it, and
    /// every order for work or for a gate or a road.
    fn tellers(&self) -> Tellers {
        let named = |by: Option<&Giver>| by.map_or("player", |by| &by.script).to_owned();
        let mut tellers = Tellers::default();
        for o in self.orders() {
            tellers.note(o.order, &named(o.by));
        }
        let edited = self.edits.iter().filter_map(|(edit, _)| edit.closes());
        for id in edited.chain(self.turned.keys()) {
            let turned = Turned {
                told_by: self.turned_by(id).map(named),
                since: self.turned.get(id).map(|turned| turned.since),
            };
            tellers.turned.insert(id.clone(), turned);
        }
        tellers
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
        let blows = self.harm().blows();
        trace.blows = (blows.iter().rev()).take(limit.unwrap_or(64)).collect();
        trace.blows.reverse();
        Ok(trace)
    }
}
