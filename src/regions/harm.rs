//! What the blows of a delivery do. They land between two ticks: a part that
//! can take no more breaks by the player's own command, and a body falls. A
//! save holds the order to strike and nothing of what follows from it, for a
//! replay makes the same of it.
use super::{Action, Cache, physical};
use crate::{
    Trial,
    harm::{Blow, Condition, Outcome, Target},
    people::PersonId,
    traffic::{Traffic, strike::Swing},
};
use std::collections::{BTreeMap, VecDeque};

/// How many blows stay on record.
const LOG: usize = 64;
/// How long after a part would not come down it is tried again, at first and
/// at most.
const RETRY: [u64; 2] = [30, 600];

/// A part of a site by their names.
type Part = (String, String);

#[derive(Clone, Default)]
pub(super) struct Harm {
    /// Every part that was hit and stands.
    parts: BTreeMap<Part, Condition>,
    /// Those of them that can take no more, and why they have not come down.
    giving: BTreeMap<Part, Giving>,
    log: VecDeque<Blow>,
    /// Where each of them shows it, for what was left when that was looked up.
    #[cfg(feature = "viewer")]
    marks: std::cell::RefCell<BTreeMap<Part, (u32, Marks)>>,
}

/// Places on a part, and the way out of it there.
#[cfg(feature = "viewer")]
type Marks = Vec<[glam::DVec3; 2]>;

/// The most fresh breaks a part shows before it comes down.
#[cfg(feature = "viewer")]
const MARKS: f32 = 12.;

#[derive(Clone, Default)]
struct Giving {
    next: u64,
    tries: u32,
    why: String,
}

impl Harm {
    /// As a save holds it: every part hit so far, and what is left of it.
    pub fn saved(&self) -> Vec<(String, String, Condition)> {
        (self.parts.iter())
            .map(|((site, part), left)| (site.clone(), part.clone(), *left))
            .collect()
    }

    pub fn restored(saved: Vec<(String, String, Condition)>) -> Self {
        let mut harm = Self {
            parts: (saved.into_iter())
                .map(|(site, part, left)| ((site, part), left))
                .collect(),
            ..Self::default()
        };
        harm.restart();
        harm
    }

    /// The ticks of another delivery begin.
    pub fn restart(&mut self) {
        self.log.clear();
        self.giving = (self.parts.iter())
            .filter(|(_, left)| left.spent())
            .map(|(part, _)| (part.clone(), Giving::default()))
            .collect();
    }

    /// The next tick after this one that a part is tried again on.
    pub fn next(&self, tick: u64) -> Option<u64> {
        (self.giving.values().map(|g| g.next.max(tick + 1))).min()
    }

    /// Whether anything of it went.
    fn forget(&mut self, gone: impl Fn(&str, &str) -> bool) {
        self.parts.retain(|(site, part), _| !gone(site, part));
        self.giving.retain(|(site, part), _| !gone(site, part));
        #[cfg(feature = "viewer")]
        (self.marks.get_mut()).retain(|(site, part), _| !gone(site, part));
    }

    pub fn list(&self) -> impl Iterator<Item = (&str, &str, Condition, Option<&str>)> {
        self.parts.iter().map(|(at, left)| {
            let why = self.giving.get(at).map(|g| g.why.as_str());
            (at.0.as_str(), at.1.as_str(), *left, why)
        })
    }

    pub fn blows(&self) -> &VecDeque<Blow> {
        &self.log
    }
}

impl Cache {
    pub(super) fn harm(&self) -> &Harm {
        &self.harm
    }

    /// The last blow that landed on somebody or something in this delivery.
    #[cfg(feature = "viewer")]
    pub(crate) fn last_blow(&self, on: impl Fn(&Target) -> bool) -> Option<&Blow> {
        self.harm.log.iter().rev().find(|b| on(&b.target))
    }

    /// Every part that was hit and stands, with what is left of it and why it
    /// has not come down if that is nothing.
    #[cfg(feature = "viewer")]
    pub(crate) fn harmed(&self) -> impl Iterator<Item = (&str, &str, Condition, Option<&str>)> {
        self.harm.list()
    }

    /// Draw what blows did to the parts that stand where the land is loaded.
    #[cfg(feature = "viewer")]
    pub(super) fn show_harm(&self, frame: &mut crate::render::Frame) {
        let mut marks = self.harm.marks.borrow_mut();
        for (at, left) in &self.harm.parts {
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

    /// All that the last tick left to do about blows.
    pub(super) fn strikes(&mut self) {
        let Some(t) = self.struck_in() else { return };
        let (tick, swings, seeks) = (t.tick, t.swings(), t.seeks());
        for swing in swings {
            self.land(tick, swing);
        }
        let due: Vec<Part> = (self.harm.giving.iter())
            .filter(|(_, g)| g.next <= tick)
            .map(|(part, _)| part.clone())
            .collect();
        for part in due {
            self.bring_down(tick, part);
        }
        if let Some(id) = seeks {
            self.derive(Action::Follow { seat: id }).ok();
        }
    }

    fn land(&mut self, tick: u64, swing: Swing) {
        let t = self.struck_in().expect("a delivery with blows");
        let Some(by) = t.agents[swing.by].person.clone() else {
            return;
        };
        // Of two who strike each other down on one tick, the first seat does.
        if t.agents[swing.by].fallen.is_some() {
            return;
        }
        let (condition, outcome) = match &swing.target {
            Target::Person(who) => match self.hurt(who, swing.force) {
                Some(left) => left,
                None => return,
            },
            Target::Part { site, part } => {
                let takes = swing.takes.expect("a part takes so much");
                let key = (site.clone(), part.clone());
                let left = (self.harm.parts.entry(key.clone()))
                    .or_insert_with(|| Condition::after(0, takes));
                if left.spent() {
                    return;
                }
                left.left = left.left.saturating_sub(swing.force);
                let left = *left;
                let outcome = if !left.spent() {
                    Outcome::Holds
                } else if self.bring_down(tick, key) {
                    Outcome::Breaks
                } else {
                    Outcome::Gives
                };
                (left, outcome)
            }
        };
        if self.harm.log.len() == LOG {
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
    }

    fn hurt(&mut self, who: &PersonId, force: u32) -> Option<(Condition, Outcome)> {
        if self.people.get(who)?.fallen() {
            return None;
        }
        let left = self.people.hurt(who, force);
        if !left.spent() {
            return Some((left, Outcome::Holds));
        }
        let t = self.struck_in().expect("a delivery with blows");
        let seat = t.seat(who).expect("whoever was hit");
        t.fall(seat);
        t.hold_all(|target| matches!(target, Target::Person(p) if p == who));
        let out = t.out(who).expect("they lie on the ground");
        self.people.note(who, out);
        Some((left, Outcome::Falls))
    }

    /// Break a part that can take no more, as the player would. If that is
    /// refused, whoever only stands there goes clear, and it is tried again.
    fn bring_down(&mut self, tick: u64, at: Part) -> bool {
        let (id, part) = at.clone();
        let Err(why) = self.derive(Action::Break { id, part }) else {
            return true;
        };
        let giving = self.harm.giving.entry(at.clone()).or_default();
        giving.next = tick + (RETRY[0] << giving.tries.min(8)).min(RETRY[1]);
        giving.tries += 1;
        giving.why = why;
        self.derive(Action::StandClear { id: at.0 }).ok();
        false
    }

    /// Do what follows from an order that is on record: a replay does it
    /// again, so this is not. It waits for whatever is being looked at.
    fn derive(&mut self, action: Action) -> Result<(), String> {
        let waiting = self.requested.replace(action.clone());
        self.derives = true;
        let done = (self.worker).follow_up(self.revision, action, self.prepared.as_ref());
        let done = done.map(|update| drop(self.apply_live(update)));
        self.derives = false;
        self.requested = waiting;
        done
    }

    /// Parts that no longer stand, or stand anew after an edit, are as good
    /// as whole once they do, and nobody strikes them.
    pub(super) fn mend(&mut self, gone: impl Fn(&str, &str) -> bool) {
        self.harm.forget(&gone);
        if let Some(t) = self.struck_in() {
            t.hold_all(|target| matches!(target, Target::Part { site, part } if gone(site, part)));
        }
    }

    /// The same for all that one break took.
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
    }
}
