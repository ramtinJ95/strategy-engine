//! A delivery under a rule in Luau: its ticks, and the orders that the rule
//! gives between them. The region worker lets the rule hear the news and
//! takes its orders on the delivery by the handlers that take the player's;
//! they go into the same log here with the name of who gave them. A replay
//! takes them from there and must not run a handler for them again.
use super::{Action, Cache, Ordered, Reply, physical, worker};
use crate::{
    Trial,
    script::{Giver, News, Report, Struck, Tellers, Tick, Turned},
    traffic::custody::Trace,
};
#[cfg(feature = "viewer")]
use std::time::Instant;
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::Duration,
};

/// A delivery as it stood at one tick, and whose it is. A rule can be tried
/// on it on any thread; nothing is loaded or ordered.
#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) struct Tryout {
    pub traffic: Box<crate::traffic::Traffic>,
    pub people: crate::people::People,
    /// What was told of anybody by then.
    pub book: crate::sightings::Book,
    pub navigation: std::sync::Arc<super::Navigation>,
    /// Metres across the land.
    pub side: i32,
}

impl crate::script::Tryout for Tryout {
    /// Ask a script what each crew would take now, busy or not, by the
    /// checks a decision makes. A job still waiting for its goods is offered
    /// as if they had come. Then tell it of a unit come in for each request,
    /// of someone seen, and of a tick. One of every kind that has to be told
    /// of is there for that.
    #[cfg(feature = "luau-dispatch")]
    fn ask(mut self, script: &mut crate::dispatch::Draft) -> Result<(), String> {
        for kind in crate::Kind::all().filter(|kind| !kind.tells()) {
            let who = self.people.imagine(kind);
            (self.book.known.people).insert(who, crate::sightings::Sighted::imagined());
        }
        let book = self.book;
        let (people, nav) = (&self.people, &self.navigation);
        let valley = super::Valley::imagined(*self.traffic, people, nav, self.side, &book);
        let t = &valley.traffic;
        if t.supply.is_none() {
            return Ok(());
        }
        if script.loads() {
            t.try_loads(|job| match job {
                None => {
                    script.begin_loads();
                    Ok(0)
                }
                Some(job) => script.decide(job),
            })?;
        }
        let tick = News::Tick(Tick {
            tick: 0,
            minute: 0,
            time: 0.,
        });
        let told = Report::imagined(people, &book).map(News::Sighting);
        let struck = Struck::imagined(people).into_iter().map(News::Strike);
        for news in t
            .try_news()
            .into_iter()
            .chain(struck)
            .chain(told)
            .chain([tick])
        {
            // Only whether the script fails counts here, and a refused order
            // is no failure.
            let _refused = script.hear(&valley, &news, true)?;
        }
        script.decided = false;
        Ok(())
    }
}

pub(super) fn within<T>(
    answer: &Receiver<Result<T, String>>,
    patience: Option<Duration>,
) -> Option<Result<T, String>> {
    let answer = match patience {
        None => (answer.recv()).map_err(|_| RecvTimeoutError::Disconnected),
        Some(wait) => answer.recv_timeout(wait),
    };
    match answer {
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => Some(Err(super::WORKER_STOPPED.into())),
        Ok(answer) => Some(answer),
    }
}

pub(super) fn recv<T>(answer: &Receiver<Result<T, String>>) -> Result<T, String> {
    within(answer, None).expect("blocking wait")
}

pub(super) struct Awaited {
    #[cfg(feature = "viewer")]
    since: Instant,
    frames: u32,
    what: What,
}

enum What {
    Heard(Receiver<worker::Heard>),
    /// Work that is done, and the rule that ordered it, if one did.
    Stood(Receiver<worker::LiveResult>, Option<Giver>),
    Staffed(Receiver<worker::FollowResult>),
}

impl Cache {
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
            let stood = self.worker.stand(self.revision, build, prepared, edit)?;
            // The orders for work are the works, in turn.
            let mut works = (self.orders()).filter(|o| matches!(o.order, Action::OrderWork { .. }));
            let by = works.nth(build).and_then(|o| o.by.cloned());
            What::Stood(stood, by)
        } else if t.due_hire().is_some() {
            What::Staffed(self.ask_follow(physical::FollowUp::Staff)?)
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
            #[cfg(feature = "viewer")]
            since: Instant::now(),
            frames: 0,
            what,
        }))
    }

    fn hearing(&mut self, told: Vec<Report>) -> Result<Option<worker::Hearing>, String> {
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
        let prepared = self.prepared.clone().expect("a delivery");
        let people = self.people.clone();
        let book = self.sightings.book.clone();
        let tellers = self.tellers();
        let (harm, lost) = (self.harm.left(), self.harm.lost.clone());
        let asked = self.asked()?;
        let slot = self.slot.lend()?;
        let marks = self.marks.clone();
        Ok(Some(worker::Hearing {
            news,
            slot,
            prepared,
            people,
            now,
            book,
            tellers,
            harm,
            lost,
            asked,
            marks,
        }))
    }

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
                        if let Action::Mark { people, sites, .. } = &order
                            && people.is_empty()
                            && sites.is_empty()
                        {
                            continue;
                        }
                        if let Action::ShowLosses { since } = order {
                            self.harm.lost.show(since)?;
                            continue;
                        }
                        self.giver = Some(by);
                        if order.closes().is_some() {
                            let closure = closures.next().expect("what it comes to");
                            let closed = self.close(order, closure);
                            let closed = closed.inspect_err(|_| self.giver = None)?;
                            self.stood.extend(closed);
                            continue;
                        }
                        if let Action::Mark {
                            mark,
                            set,
                            people,
                            sites,
                        } = &order
                        {
                            let marked = self.mark(mark, *set, people, sites);
                            marked.inspect_err(|_| self.giver = None)?;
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
                    what: What::Stood(stood, by),
                    ..
                }) => {
                    let Some(stood) = within(stood, patience) else {
                        return Ok(false);
                    };
                    self.giver.clone_from(by);
                    self.awaited = None;
                    let stood = self.follow_from(stood);
                    self.giver = None;
                    self.stood.extend(stood?);
                }
                Some(Awaited {
                    what: What::Staffed(staffed),
                    ..
                }) => {
                    let Some(staffed) = within(staffed, patience) else {
                        return Ok(false);
                    };
                    self.awaited = None;
                    self.followed(staffed)?;
                }
            }
        }
    }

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
        self.apply(Ok(physical::Answer {
            action: order,
            update: made,
        }))
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn waits(&self) -> bool {
        self.awaited.is_some() || self.untold || self.follows()
    }

    pub(super) fn let_stand(&mut self) -> Result<(), String> {
        self.follow_out(None)?;
        let due = match (&self.awaited, self.prepared.as_ref().map(|p| &p.trial)) {
            (Some(a), _) => matches!(a.what, What::Stood(..) | What::Staffed(_)),
            (None, Some(Trial::Traffic(t))) => self.untold && t.due_build().is_some(),
            _ => false,
        };
        if due {
            self.hear_out(None)?;
        }
        Ok(())
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn frame(&mut self) {
        if let Some(awaited) = &mut self.awaited {
            awaited.frames += 1;
        }
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn hearing_for(&self) -> Option<Duration> {
        let heard = |a: &&Awaited| matches!(a.what, What::Heard(_));
        (self.awaited.as_ref().filter(heard)).map(|a| a.since.elapsed())
    }

    pub(crate) fn orders(&self) -> impl DoubleEndedIterator<Item = Ordered<'_>> {
        let log = self.played.iter().flat_map(|played| played.orders());
        log.filter(|o| o.order.logged())
    }

    /// Who last closed or opened a gate or a road (None if never turned;
    /// `Some(None)` for the player, including pre-script saves).
    pub(crate) fn turned_by(&self, id: &str) -> Option<Option<&Giver>> {
        let last = self.turned.get(id).and_then(|turned| turned.by.last());
        let edited = |(edit, _): &(Action, _)| edit.closes().is_some_and(|gate| gate == id);
        (last.map(Option::as_ref)).or_else(|| self.edits.iter().any(edited).then_some(None))
    }

    fn tellers(&self) -> Tellers {
        let named = |by: Option<&Giver>| by.map_or("player", |by| &by.script).to_owned();
        let mut tellers = Tellers::default();
        for o in self.orders() {
            tellers.note(
                o.order.told(),
                matches!(o.order, Action::OrderWork { .. }),
                &named(o.by),
                None,
            );
        }
        for (who, told) in &mut tellers.people {
            told.since = self.played.as_ref().and_then(|p| p.told_at(who));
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
    ) -> Result<Trace<'_, Action>, String> {
        let Some(Trial::Traffic(t)) = self.prepared.as_ref().map(|p| &p.trial) else {
            return Err("start a supply trial first".into());
        };
        let mut trace = t.custody_trace_for(since, limit)?;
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
