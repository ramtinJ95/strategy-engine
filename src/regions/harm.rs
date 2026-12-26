//! What the blows of a delivery do. They land between two ticks: a part that
//! can take no more breaks by the player's own command, and a body falls. The
//! record of orders has the order to strike and nothing of what follows from
//! it.
use super::{
    Action, Cache, Reply,
    physical::{self, FollowUp},
    storage::PartState,
    worker::{FollowResult, LiveResult},
};
use crate::{
    Trial,
    harm::{Blow, Condition, Outcome, Target},
    people::PersonId,
    state::state,
    traffic::{Traffic, strike::Swing},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::mpsc::Receiver,
    time::Duration,
};

const LOG: usize = 64;
const RETRY: [u64; 2] = [30, 600];

pub(super) type Part = (String, String);

#[derive(Clone, Default)]
pub(super) struct Harm {
    pub(super) parts: BTreeMap<Part, (Condition, PersonId)>,
    giving: BTreeMap<Part, Giving>,
    log: VecDeque<Blow>,
    pub(super) lost: super::losses::Record,
    /// Damage taken away by edits, keyed by edit index for undo.
    taken: BTreeMap<usize, BTreeMap<Part, (Condition, PersonId)>>,
    #[cfg(feature = "viewer")]
    marks: std::cell::RefCell<BTreeMap<Part, (u32, Marks)>>,
}

#[cfg(feature = "viewer")]
type Marks = Vec<[glam::DVec3; 2]>;

#[cfg(feature = "viewer")]
const MARKS: f32 = 12.;

#[derive(Clone, Default)]
struct Giving {
    next: u64,
    tries: u32,
    why: String,
}

state!(Harm {
    kept: parts, giving, log, lost = Default::default(), taken = Default::default();
    made: #[cfg(feature = "viewer")] marks = Default::default();
});
state!(Giving { kept: next, tries, why; });

#[cfg(feature = "viewer")]
#[derive(Clone, Copy)]
pub(crate) struct Harmed<'a> {
    pub site: &'a str,
    pub part: &'a str,
    pub left: Condition,
    pub struck_by: &'a PersonId,
    pub waits: Option<&'a str>,
}

impl Harm {
    pub fn restart(&mut self) {
        self.log.clear();
        self.giving = (self.parts.iter())
            .filter(|(_, (left, _))| left.spent())
            .map(|(part, _)| (part.clone(), Giving::default()))
            .collect();
    }

    pub fn next(&self, tick: u64) -> Option<u64> {
        (self.giving.values().map(|g| g.next.max(tick + 1))).min()
    }

    fn forget(&mut self, gone: impl Fn(&str, &str) -> bool) {
        self.parts.retain(|(site, part), _| !gone(site, part));
        self.giving.retain(|(site, part), _| !gone(site, part));
        #[cfg(feature = "viewer")]
        (self.marks.get_mut()).retain(|(site, part), _| !gone(site, part));
    }

    #[cfg(feature = "viewer")]
    pub fn list(&self) -> impl Iterator<Item = Harmed<'_>> {
        self.parts.iter().map(|(at, (left, by))| Harmed {
            site: &at.0,
            part: &at.1,
            left: *left,
            struck_by: by,
            waits: self.giving.get(at).map(|g| g.why.as_str()),
        })
    }

    pub fn blows(&self) -> &VecDeque<Blow> {
        &self.log
    }

    pub fn left(&self) -> BTreeMap<Part, Condition> {
        let left = self.parts.iter().map(|(at, (left, _))| (at.clone(), *left));
        left.collect()
    }
}

pub(super) struct Following {
    found: Receiver<FollowResult>,
}

impl Cache {
    #[cfg(feature = "viewer")]
    pub(crate) fn sound_blows(&self) -> impl Iterator<Item = &Blow> {
        self.harm.blows().iter()
    }

    pub(super) fn harm(&self) -> &Harm {
        &self.harm
    }

    fn parts_struck(&self) -> Vec<Part> {
        let agents = self.walked().into_iter().flat_map(|t| &t.agents);
        let aims = agents.filter_map(|a| match &a.strike.as_ref()?.target {
            Target::Part { site, part } => Some((site.clone(), part.clone())),
            Target::Person(_) | Target::Kinds(_) => None,
        });
        self.harm.parts.keys().cloned().chain(aims).collect()
    }

    /// Refuse a part that was hit or is struck and that its site does not
    /// have. Where nothing stands there is nothing to refuse: saves from
    /// before edits took their hits along have such parts, and they go.
    pub(super) fn settle_harm(&mut self) -> Result<(), String> {
        let gone = self.worker.gone(self.parts_struck())?;
        if !gone.is_empty() {
            self.mend(|site, part| gone.iter().any(|(s, p)| s == site && p == part));
        }
        Ok(())
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn harmed(&self) -> impl Iterator<Item = Harmed<'_>> {
        self.harm.list()
    }

    #[cfg(feature = "viewer")]
    pub(super) fn show_harm(&self, frame: &mut crate::render::Frame) {
        let mut marks = self.harm.marks.borrow_mut();
        for (at, (left, _)) in &self.harm.parts {
            let Some(site) = self.loaded_site(&at.0) else {
                continue;
            };
            if marks.get(at).is_none_or(|(then, _)| *then != left.left) {
                let Some(ground) = self.rest(site.center) else {
                    continue;
                };
                let count = (left.worn() * MARKS).ceil() as usize;
                let faces = site.bulk(&at.1, ground).faces(count);
                let places = faces.into_iter().map(|(p, out)| [p, out]).collect();
                marks.insert(at.clone(), (left.left, places));
            }
            for [p, out] in &marks[at].1 {
                frame.push_gash(*p, *out);
            }
        }
    }

    fn struck_in(&mut self) -> Option<&mut Traffic> {
        match self.prepared.as_mut().map(|p| &mut p.trial) {
            Some(Trial::Traffic(t)) => Some(t),
            _ => None,
        }
    }

    pub(super) fn strikes(&mut self) -> Result<(), String> {
        let Some(t) = self.struck_in() else {
            return Ok(());
        };
        let (tick, swings, seeks) = (t.tick, t.swings(), t.seeks());
        for swing in swings {
            self.land(tick, swing)?;
        }
        let due: Vec<Part> = (self.harm.giving.iter())
            .filter(|(_, g)| g.next <= tick)
            .map(|(part, _)| part.clone())
            .collect();
        for part in due {
            // Another one may have taken it along.
            if self.harm.giving.contains_key(&part) {
                self.bring_down(tick, part)?;
            }
        }
        if self.struck_in().is_some_and(|t| t.looks_again()) {
            self.send_strays()?;
        }
        // All of that ends orders, and maybe theirs.
        let trial = self.struck_in();
        let seeks = seeks.filter(|&seat| {
            trial.is_some_and(|t| t.agents[seat].strikes() || t.hauls(seat).is_some())
        });
        if let Some(seat) = seeks {
            let found = self.ask_follow(FollowUp::Seek { seat })?;
            self.following = Some(Following { found });
        }
        Ok(())
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn follows(&self) -> bool {
        self.following.is_some()
    }

    pub(super) fn follow_out(&mut self, patience: Option<Duration>) -> Result<bool, String> {
        let Some(following) = &self.following else {
            return Ok(true);
        };
        let Some(found) = super::rules::within(&following.found, patience) else {
            return Ok(false);
        };
        self.following = None;
        self.followed(found)?;
        Ok(true)
    }

    fn land(&mut self, tick: u64, swing: Swing) -> Result<(), String> {
        let t = self.struck_in().expect("a delivery with blows");
        let a = &t.agents[swing.by];
        let Some(by) = a.person.clone() else {
            return Ok(());
        };
        // A blow before it on this tick may have ended their order: it took
        // the target, or them. The first seat goes first.
        if a.strike.as_ref().and_then(|s| s.now()) != Some(&swing.target) {
            return Ok(());
        }
        let (condition, outcome) = match &swing.target {
            Target::Kinds(_) => return Ok(()),
            Target::Person(who) => match self.hurt(who, swing.force, &by) {
                Some(left) => left,
                None => return Ok(()),
            },
            Target::Part { site, part } => {
                let takes = swing.takes.expect("a part takes so much");
                let key = (site.clone(), part.clone());
                let (left, last) = (self.harm.parts.entry(key.clone()))
                    .or_insert_with(|| (Condition::after(0, takes), by.clone()));
                if left.spent() {
                    return Ok(());
                }
                last.clone_from(&by);
                left.left = left.left.saturating_sub(swing.force);
                let left = *left;
                let outcome = if !left.spent() {
                    Outcome::Holds
                } else if self.bring_down(tick, key)? {
                    Outcome::Breaks
                } else {
                    Outcome::Gives
                };
                (left, outcome)
            }
        };
        // A rule still hears of all that landed on this tick.
        while self.harm.log.len() >= LOG && self.harm.log[0].tick < tick {
            self.harm.log.pop_front();
        }
        self.harm.log.push_back(Blow {
            tick,
            by,
            target: swing.target,
            harm: swing.force,
            condition,
            outcome,
        });
        Ok(())
    }

    pub(super) fn next_harm(&self, tick: u64) -> Option<u64> {
        let heals = self.people.mending().map(|(_, heals)| heals.next(tick));
        heals.chain(self.harm.next(tick)).min()
    }

    pub(super) fn heal(&mut self, tick: u64) {
        let t = self.walked();
        let better: Vec<_> = (self.people.mending())
            .map(|(id, heals)| {
                let seat = t.and_then(|t| Some((t, t.seat(id)?)));
                let at_ease = seat.is_none_or(|(t, seat)| t.at_ease(seat));
                (id.clone(), heals.on(tick, at_ease))
            })
            .filter(|(_, harm)| *harm > 0)
            .collect();
        for (id, harm) in better {
            self.people.heal(&id, harm);
        }
    }

    fn hurt(&mut self, who: &PersonId, force: u32, by: &PersonId) -> Option<(Condition, Outcome)> {
        // A part that broke on this tick may have sent them indoors.
        let t = self.struck_in()?;
        let seat = t.seat(who).filter(|&seat| t.agents[seat].at().is_some())?;
        let left = self.people.hurt(who, force, by.clone());
        if !left.spent() {
            return Some((left, Outcome::Holds));
        }
        let t = self.struck_in().expect("a delivery with blows");
        // They never came to the job they were about to take up.
        let had = (t.agents[seat].moves).and_then(|_| t.job(seat));
        t.fall(seat);
        t.hold_all(|target| matches!(target, Target::Person(p) if p == who));
        let a = &t.agents[seat];
        let fallen = a.fallen.as_deref().expect("they fell").clone();
        let called = a.called.as_deref().cloned();
        if let Some(job) = had {
            self.people.employ(who, job);
        }
        self.people.lay(who, &fallen, called);
        self.harm.lost.fell(self.now(), who);
        self.silence(who);
        Some((left, Outcome::Falls))
    }

    fn bring_down(&mut self, tick: u64, at: Part) -> Result<bool, String> {
        let (id, part) = at.clone();
        match self.derive(Action::Break { id, part })? {
            Ok(()) => return Ok(true),
            Err(why) => {
                let giving = self.harm.giving.entry(at.clone()).or_default();
                giving.next = tick + (RETRY[0] << giving.tries.min(8)).min(RETRY[1]);
                giving.tries += 1;
                giving.why = why;
            }
        }
        let _ = self.derive_follow(FollowUp::StandClear { id: at.0 })?;
        Ok(false)
    }

    /// Returns `Err` on transport/worker/revision/page-budget failure, and
    /// `Ok(Err(why))` on a domain refusal of the derived action.
    fn derive(&mut self, action: Action) -> Result<Result<(), String>, String> {
        self.await_look()?;
        let answer = self.ask(action)?;
        let outcome = super::rules::recv(&answer);
        match outcome {
            Ok(ans) => {
                self.follow_from(Ok(ans))?;
                Ok(Ok(()))
            }
            Err(why) if super::is_system_error(&why) => Err(why),
            Err(why) => Ok(Err(why)),
        }
    }

    /// Returns `Err` on transport/worker/revision/page-budget failure, and
    /// `Ok(Err(why))` on a domain refusal of the follow-up.
    fn derive_follow(&mut self, follow: FollowUp) -> Result<Result<(), String>, String> {
        self.await_look()?;
        let found = self.ask_follow(follow)?;
        match super::rules::recv(&found) {
            Ok(followed) => {
                self.followed(Ok(followed))?;
                Ok(Ok(()))
            }
            Err(why) if super::is_system_error(&why) => Err(why),
            Err(why) => Ok(Err(why)),
        }
    }

    pub(super) fn send_strays(&mut self) -> Result<(), String> {
        let Some(nav) = self.worker.navigation.clone() else {
            return Ok(());
        };
        if (self.struck_in()).is_some_and(|t| t.adrift(|site| nav.stands(site))) {
            let _ = self.derive_follow(FollowUp::Disperse)?;
        }
        Ok(())
    }

    fn ask(&self, action: Action) -> Result<Receiver<LiveResult>, String> {
        let mut prepared = self.prepared.clone();
        if let (Some(p), Action::Break { .. }) = (&mut prepared, &action) {
            p.must = true;
        }
        (self.worker).follow_up(self.revision, action, prepared.as_ref())
    }

    pub(super) fn ask_follow(&self, follow: FollowUp) -> Result<Receiver<FollowResult>, String> {
        (self.worker).derive(self.revision, follow, self.prepared.as_ref())
    }

    pub(super) fn follow_from(
        &mut self,
        answer: LiveResult,
    ) -> Result<Option<Reply<'static>>, String> {
        let derives = std::mem::replace(&mut self.derives, true);
        let reply = self.apply(answer);
        self.derives = derives;
        reply
    }

    pub(super) fn followed(&mut self, found: FollowResult) -> Result<(), String> {
        let physical::Followed { prepared, hired } = found?;
        self.prepared = Some(prepared);
        if !hired.is_empty() {
            self.edits.iter_mut().for_each(|(_, m)| m.forget_work());
        }
        for (who, job) in hired {
            self.people.employ(&who, job);
        }
        Ok(())
    }

    pub(super) fn mend(&mut self, gone: impl Fn(&str, &str) -> bool) {
        self.harm.forget(&gone);
        if let Some(t) = self.struck_in() {
            t.hold_all(|target| matches!(target, Target::Part { site, part } if gone(site, part)));
        }
    }

    pub(super) fn rebuilt(
        &mut self,
        sites: &[String],
        nth: usize,
        undo: bool,
    ) -> Result<(), String> {
        let gone = |site: &str| {
            let host = crate::dressing::host(site).unwrap_or(site);
            sites.iter().any(|id| id == host)
        };
        let hit = self.harm.parts.iter().filter(|((site, _), _)| gone(site));
        let hit: BTreeMap<_, _> = hit.map(|(at, left)| (at.clone(), left.clone())).collect();
        self.mend(|site, _| gone(site));
        if undo {
            self.harm.lost.undone(nth);
            let mut back = self.harm.taken.remove(&nth).unwrap_or_default();
            if !back.is_empty() {
                // Data newer than the edit may have no such part; real worker/storage errors still fail.
                let states = self.worker.part_states(back.keys().cloned().collect())?;
                for (at, state) in states {
                    if !matches!(state, PartState::Present) {
                        back.remove(&at);
                    }
                }
            }
            let spent = back.iter().filter(|(_, (left, _))| left.spent());
            (self.harm.giving).extend(spent.map(|(at, _)| (at.clone(), Giving::default())));
            self.harm.parts.append(&mut back);
        } else {
            self.harm.lost.removed(nth, gone);
            if !hit.is_empty() {
                self.harm.taken.insert(nth, hit);
            }
            let undos = self.worker.undos;
            self.harm.taken.retain(|at, _| at + undos > nth);
        }
        Ok(())
    }

    pub(super) fn mend_broken(&mut self, id: &str, broken: &physical::Broken) {
        let mut gone = vec![(id.to_owned(), broken.part.clone())];
        gone.extend(
            broken
                .dropped
                .iter()
                .map(|name| match name.rsplit_once('/') {
                    Some((prop, part)) => (format!("{id}/{prop}"), part.to_owned()),
                    None => (id.to_owned(), name.clone()),
                }),
        );
        self.mend(|site, part| gone.iter().any(|(s, p)| s == site && p == part));
        (self.harm.lost).broke(self.now(), id, broken, self.edits.len());
    }
}
