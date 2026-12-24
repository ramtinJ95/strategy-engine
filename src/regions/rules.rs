//! A delivery under a rule in Luau: its ticks, and the orders that the rule
//! gives between them. They go through `execute`, where the player's go, and
//! into the same log with the name of who gave them. A replay takes them
//! from there and must not run a handler for them again.
use super::{Action, Cache};
use crate::{
    Trial,
    script::{Giver, Refused},
    traffic::custody::{Ordered, Trace},
};

impl Cache {
    /// Play a delivery. After a tick with news the rule hears it, and what
    /// it orders holds from the next tick on.
    pub(super) fn play(&mut self, ticks: u32) -> Result<(), String> {
        let goal = self.trial_tick().unwrap_or(0) + u64::from(ticks);
        let mut news = Vec::new();
        loop {
            let Some(Trial::Traffic(t)) = self.prepared.as_mut().map(|p| &mut p.trial) else {
                return Ok(());
            };
            if t.tick >= goal {
                return Ok(());
            }
            // A part that can take no more is tried again on its own tick.
            let until = self.harm.next(t.tick).map_or(goal, |next| next.min(goal));
            self.slot.advance(t, until)?;
            if self.slot.listens() {
                news.extend(t.news());
            }
            self.strikes();
            for (n, news) in news.drain(..).enumerate() {
                let Some(Trial::Traffic(t)) = self.prepared.as_mut().map(|p| &mut p.trial) else {
                    unreachable!("an order does not end a delivery")
                };
                let nav = self.worker.navigation()?;
                let stands = |id: &str| nav.stands(id);
                if let Some((orders, by)) = self.slot.hear(t, &news, n == 0, &stands)? {
                    self.take(orders, by);
                }
            }
        }
    }

    /// Take orders that were tried together, so none should be refused now.
    /// One that is all the same is reported like the rest.
    fn take(&mut self, orders: Vec<Action>, by: Giver) {
        for order in orders {
            self.giver = Some(by.clone());
            let taken = self.execute(order, None).map(drop);
            self.giver = None;
            if let Err(reason) = taken {
                if let Some(Trial::Traffic(t)) = self.prepared.as_mut().map(|p| &mut p.trial) {
                    self.slot.refuse(t, Refused { by, reason });
                }
                return;
            }
        }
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
