//! A delivery under a rule in Luau: the news of its ticks, and the orders that
//! the rule gives between them. The region worker lets the rule hear the news and
//! takes its orders on the delivery by the handlers that take the player's;
//! they go into the same log here with the name of who gave them. A replay
//! takes them from there and must not run a handler for them again.
use super::{Action, Cache, worker};
use crate::{
    Trial,
    script::{News, Report, Struck, Tellers, Tick},
    traffic::custody::{Ordered, Trace},
};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

pub(super) struct Hearing {
    since: Instant,
    heard: Receiver<worker::Heard>,
}

impl Cache {
    /// Let the rule hear what this tick brought and what was told on it. What
    /// it orders holds from the next tick on. A window does not wait long for
    /// that: the delivery then stands at this tick until `hear_out`.
    pub(super) fn spread(&mut self, told: Vec<Report>) -> Result<(), String> {
        let Some(Trial::Traffic(t)) = self.prepared.as_ref().map(|p| &p.trial) else {
            return Ok(());
        };
        if !self.slot.listens() {
            return Ok(());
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
            return Ok(());
        }
        // Only a rule that hears of this tick is told of it.
        if !news.last().is_some_and(|tick| self.slot.hears(tick)) {
            news.pop();
        }
        let hearing = worker::Hearing {
            news,
            slot: self.slot.again()?,
            prepared: self.prepared.clone().expect("a delivery"),
            people: self.people.clone(),
            now,
            book: self.sightings.book.clone(),
            tellers: self.tellers(),
            harm: self.harm.left(),
            asked: self.asked()?,
        };
        self.hearing = Some(Hearing {
            since: Instant::now(),
            heard: self.worker.hear(hearing)?,
        });
        Ok(())
    }

    /// Go on from the way found for whoever follows somebody, and from what
    /// the rule ordered, if it is through. Whether nothing is still being
    /// looked for or heard. It waits this long at most, or until it is there.
    pub(crate) fn hear_out(&mut self, patience: Option<Duration>) -> Result<bool, String> {
        if !self.follow_out(patience)? {
            return Ok(false);
        }
        if std::mem::take(&mut self.untold) {
            let told = self.tell()?;
            self.spread(told)?;
        }
        let Some(hearing) = &self.hearing else {
            self.look()?;
            return Ok(true);
        };
        let heard = match patience {
            None => (hearing.heard.recv()).map_err(|_| RecvTimeoutError::Disconnected),
            Some(wait) => hearing.heard.recv_timeout(wait),
        };
        let heard = match heard {
            Err(RecvTimeoutError::Timeout) => return Ok(false),
            Err(RecvTimeoutError::Disconnected) => Err("the region worker stopped".into()),
            Ok(heard) => heard,
        };
        self.hearing = None;
        let heard = heard?;
        let before = self.group_numbers();
        (self.prepared, self.slot) = (Some(heard.prepared), heard.slot);
        for (order, by) in heard.orders {
            self.giver = Some(by);
            self.ordered(&order);
            if let Action::Group { people, .. } = &order {
                self.regrouped(&before, people);
            }
        }
        self.giver = None;
        self.look()?;
        Ok(true)
    }

    /// How long the rule has been hearing the news of this tick.
    pub(crate) fn hearing_for(&self) -> Option<Duration> {
        self.hearing.as_ref().map(|h| h.since.elapsed())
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
                    | Action::Group { .. }
                    | Action::PutPerson { .. }
                    | Action::RemovePerson { .. }
                    | Action::Strike { .. }
            )
        })
    }

    /// Who gave everyone the last order they had, as their card says it.
    fn tellers(&self) -> Tellers {
        let mut tellers = Tellers::new();
        for o in self.orders().rev() {
            let by = o.by.map_or("player", |by| &by.script);
            for who in o.order.told() {
                tellers.entry(who.clone()).or_insert_with(|| by.into());
            }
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
