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

pub(super) struct Hearing {
    since: Instant,
    heard: Receiver<worker::Heard>,
}

impl Cache {
    /// Play a delivery. After a tick with news the rule hears it, and what
    /// it orders holds from the next tick on. A window does not wait long for
    /// that: the delivery then stands at that tick until `hear_out`.
    pub(super) fn play(&mut self, ticks: u32) -> Result<(), String> {
        let began = self.trial_tick().unwrap_or(0);
        let goal = began + u64::from(ticks);
        loop {
            if !self.hear_from(began, self.patience)? {
                return Ok(());
            }
            let Some(Trial::Traffic(t)) = self.prepared.as_mut().map(|p| &mut p.trial) else {
                return Ok(());
            };
            if t.tick >= goal {
                return Ok(());
            }
            // A part that can take no more is tried again on its own tick.
            let until = self.harm.next(t.tick).map_or(goal, |next| next.min(goal));
            self.slot.advance(t, until)?;
            // Blows land before the rule hears of the tick.
            self.strikes()?;
            self.untold = self.slot.listens();
        }
    }

    /// Let the rule hear what the last tick brought, if it wants to.
    fn tell(&mut self, began: u64) -> Result<(), String> {
        let Some(t) = self.walked() else {
            unreachable!("a blow does not end a delivery")
        };
        // The clock moves on with the ticks, once they are played.
        let mut clock = self.environment;
        clock.advance((t.tick - began) as u32);
        let tick = News::Tick(Tick {
            tick: t.tick,
            minute: clock.minute(),
        });
        let mut news: Vec<_> = t.news().chain([tick]).collect();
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
            navigation: (self.worker.navigation.clone())
                .ok_or("package has no navigation section")?,
            revision: self.revision,
        };
        self.hearing = Some(Hearing {
            since: Instant::now(),
            heard: self.worker.hear(hearing)?,
        });
        Ok(())
    }

    /// Go on from what the rule ordered, if it is through, and from the way
    /// found for whoever follows somebody. Whether nothing is still being
    /// looked for or heard. It waits this long at most, or until it is there.
    pub(crate) fn hear_out(&mut self, patience: Option<Duration>) -> Result<bool, String> {
        self.hear_from(self.trial_tick().unwrap_or(0), patience)
    }

    /// The same where the clock last moved on this tick.
    fn hear_from(&mut self, began: u64, patience: Option<Duration>) -> Result<bool, String> {
        if !self.follow_out(patience)? {
            return Ok(false);
        }
        if std::mem::take(&mut self.untold) {
            self.tell(began)?;
        }
        let Some(hearing) = &self.hearing else {
            self.notice()?;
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
        (self.prepared, self.slot) = (Some(heard.prepared), heard.slot);
        for (order, by) in heard.orders {
            self.giver = Some(by);
            self.ordered(&order);
        }
        self.giver = None;
        self.notice()?;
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
