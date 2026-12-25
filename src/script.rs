//! The rule in force: the built-in one, or a Luau script that decides how
//! many units a crew loads, or hears what happened and gives orders, or both.
//! A script is admitted first, on any thread: it is compiled, held to the
//! types of the API by a program of its own, and tried on the delivery it is
//! for within the VM's budgets. Only an admitted rule reaches a session,
//! which switches to it between two ticks. A script that fails later gives
//! the decision or the news to the rule before it, and says so. An order
//! that the engine refuses is no failure: it is reported, as a player's is.
use crate::Kind;
use crate::harm::{Blow, Condition, Outcome, Target};
use crate::people::{At, People, Person, PersonId};
use crate::sightings::{Around, Book, Moment, Sighted, Sighting};
use crate::state::Saved;
use crate::traffic::{
    Denied, Dispatcher, Doing, Reason, Schedule, Serves, Traffic, Tryout, build,
    employ::Opening,
    group::{GroupOrder, NEXT_REASON},
    walk::Place,
};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The orders a script may issue. Each matches its counterpart in
/// `regions::Action` on the wire so saved refusals keep the same JSON format.
#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScriptOrder {
    RoadClosure {
        id: String,
        action: crate::ClosureAction,
    },
    GateClosure {
        id: String,
        action: crate::ClosureAction,
    },
    Reorder {
        request: usize,
        units: u32,
    },
    OrderGood {
        site: String,
        good: String,
        units: u32,
    },
    SetNeed {
        site: String,
        good: String,
        schedule: Option<Schedule>,
    },
    Duty {
        resident: PersonId,
        on: bool,
    },
    Employ {
        resident: PersonId,
        site: String,
        makes: Option<String>,
        instead_of: Option<PersonId>,
    },
    Send {
        resident: PersonId,
        to: Place,
    },
    OrderWork {
        work: build::Job,
        worker: Option<PersonId>,
        takes: Option<crate::barrier::Takes>,
        from: Option<Vec<String>>,
    },
    CancelWork {
        order: String,
    },
    Strike {
        resident: PersonId,
        target: Option<Target>,
    },
    Group {
        people: Vec<PersonId>,
        order: GroupOrder,
    },
}

crate::state::state!(plain ScriptOrder);

/// For whom a part of a rule speaks.
#[derive(Clone)]
#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) struct Voice {
    kinds: Vec<Kind>,
    /// Whether people hand in to it what they saw.
    pub(crate) told: bool,
}

#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
impl Voice {
    /// The valley's own: of every kind that tells it what they saw.
    pub fn valley() -> Self {
        Self {
            kinds: Kind::all().filter(|kind| kind.tells()).collect(),
            told: true,
        }
    }

    /// One for kinds that do not tell the valley. Nobody brings it news yet.
    pub fn of(names: &[&str]) -> Result<Self, String> {
        let mut kinds = Vec::new();
        for name in names {
            let kind: Kind = name.parse()?;
            if kind.tells() {
                return Err(format!(
                    "a {kind} tells the valley what they see, and the handlers outside of voices speak for them"
                ));
            }
            kinds.push(kind);
        }
        if kinds.is_empty() {
            return Err("a voice names the kinds it speaks for".into());
        }
        Ok(Self { kinds, told: false })
    }

    pub fn speaks_for(&self, kind: Kind) -> bool {
        self.kinds.contains(&kind)
    }

    /// Whom it speaks for, unless it is the valley's.
    pub fn others(&self) -> &[Kind] {
        if self.told { &[] } else { &self.kinds }
    }
}

/// Somebody a voice knows.
#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) enum Known<'a> {
    /// One of its own, as they are now.
    Own(&'a Person),
    /// Somebody it was told of, as they were seen.
    Told(Kind, &'a Sighted),
}

#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) struct Found {
    pub at: At,
    /// Where that is on the map.
    pub point: DVec2,
    pub doing: Doing,
    /// Whether they were taken off the job.
    pub off: bool,
    /// The building they were sent to.
    pub to: Option<String>,
    pub fallen: bool,
    /// Who gave them their last order, if anyone did.
    pub told_by: Option<String>,
}

/// Where somebody is, as far as a voice knows.
#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) enum Whereabouts {
    Now(Found),
    Told {
        at: [f64; 2],
        /// Civil minutes since they were seen there, and since that place was
        /// seen with nobody there.
        age: u64,
        gone: Option<u64>,
    },
}

/// A part that is broken and can go up again now.
#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) struct Broken {
    pub site: String,
    pub part: String,
    /// The work that is ordered for it, if any is.
    pub order: Option<String>,
}

/// Read-only view of the valley as one voice knows it.
#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) trait Ask {
    fn traffic(&self) -> &Traffic;
    fn of_the_valley(&self, what: &str) -> Result<(), String>;
    fn own(&self, id: &PersonId) -> bool;
    fn everyone(&self) -> Vec<(&PersonId, Known<'_>)>;
    fn whereabouts(&self, id: &PersonId) -> Result<Whereabouts, String>;
    fn places(&self) -> Result<Vec<Opening>, String>;
    fn way(&self, from: &str, to: &Place) -> Result<Result<f64, String>, String>;
    fn sightings(&self) -> Result<Vec<Sighting>, String>;
    fn around(&self, at: DVec2, metres: f64) -> Result<Around, String>;
    fn sight(&self, viewer: &str, at: DVec2) -> Result<Option<crate::sight::Sighting>, String>;
    fn part(&self, site: &str, part: &str) -> Result<Option<Condition>, String>;
    fn broken(&self) -> Vec<Broken>;
    fn works(&self) -> Vec<(&build::Build, Option<&PersonId>, Option<&String>)>;
    fn shut(&self) -> Vec<(&String, Option<String>)>;
    fn passage(&self, id: &str) -> Option<(bool, Turned)>;
    fn hears(&self, news: &News) -> bool;
    fn may_give(&self, order: &ScriptOrder) -> Result<(), String>;
    fn told(&self, why: Denied) -> String;
}

/// The valley state against which a script hears news and tries orders.
#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) trait Host {
    type Tried: Clone;
    type Ask<'v>: Ask + 'v
    where
        Self: 'v;
    fn traffic_mut(&mut self) -> &mut Traffic;
    fn ask<'v>(&'v self, voice: &'v Voice) -> Self::Ask<'v>;
    fn copy(&self) -> Self::Tried;
    fn take(
        &self,
        voice: &Voice,
        copy: &mut Self::Tried,
        order: &mut ScriptOrder,
    ) -> Result<Vec<(PersonId, Denied)>, Denied>;
    fn accept(&mut self, taken: Self::Tried);
}

/// The scripts that come with the game, by name: every file of
/// `assets/scripts`, as build.rs finds them. `stand-to.luau` is `stand_to`.
pub(crate) const LIBRARY: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/scripts.rs"));

/// The longest script, in bytes.
pub(crate) const MAX_SOURCE: usize = 16 << 10;
/// Why a build without the VM takes no script.
pub(crate) const NO_SCRIPTS: &str = "this build runs only the built-in rule";

/// The digest of a script's text that names it.
pub(crate) fn identity(source: &str) -> String {
    use crate::fingerprint::{Canonical, Section};
    let mut identity = Section::new("rules");
    source.feed(&mut identity);
    identity.finish()
}

/// The version of the API that scripts are written for, where they run.
pub(crate) fn api_version() -> Option<u32> {
    #[cfg(feature = "luau-dispatch")]
    return Some(crate::dispatch::API);
    #[cfg(not(feature = "luau-dispatch"))]
    None
}

/// A rule to apply.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Script {
    /// The rule compiled into the engine. It needs no checker.
    BuiltIn,
    /// A script that comes with the game, by its file in `assets/scripts`:
    /// `stand_to` for `stand-to.luau`.
    Named(String),
    /// The text of a script.
    Source(String),
}

/// The rule in force.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Rule {
    /// `built_in`, the name of a script that comes with the game, or
    /// `edited` for any other text.
    pub name: String,
    /// The exact text applied. The built-in rule has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// A digest of that text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// The delivery's tick when it took over: every later tick is its.
    /// None when it was in force before the delivery began.
    pub tick: Option<u64>,
}

/// A load that came in and was credited to its site.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Arrival {
    pub tick: u64,
    /// The request it was for, by its index in the delivery's plan.
    pub request: usize,
    pub site: String,
    pub good: String,
    pub units: u32,
    /// `stock` also in a save from before a script was told of it.
    #[serde(default)]
    pub serves: Serves,
}

/// Units that somebody was to use up and did not get.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UnmetNeed {
    pub tick: u64,
    /// Who lacked them. None for a site's own use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<PersonId>,
    /// Where they were to come from: where whoever lacks them lives. None
    /// without a home.
    pub site: Option<String>,
    pub good: String,
    /// How many lacked.
    pub units: u32,
    /// How many are ordered to the site and not yet there.
    pub coming: u32,
    /// The request that brings the good there, if any does.
    pub request: Option<usize>,
}

/// Time that has passed: a tick that the script in force asked to hear of.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tick {
    /// The delivery's own, counted from 0 where it began, or that of whoever
    /// is out on the ground without one. With nobody out nothing is heard.
    pub tick: u64,
    /// The time of day, 0 to 1439.
    pub minute: u16,
    /// The valley's own time, in the civil minutes it has lived. It goes on
    /// across deliveries, and setting the clock does not change it. 0 in a
    /// save from before a script was told of it.
    #[serde(default)]
    pub time: f64,
}

/// What somebody told the valley when they came to where reports are handed
/// in: everyone they had seen later than the valley knew of.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// As in `Tick`, when it was told.
    pub tick: u64,
    pub minute: u16,
    pub time: f64,
    /// Who told it, and in which building.
    pub by: PersonId,
    pub site: String,
    /// Newest first.
    pub people: Vec<Sighting>,
}

#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
impl Report {
    /// One to try a script on: somebody here tells of everyone in the book.
    /// None if nobody lives here.
    pub(crate) fn imagined(people: &People, book: &Book) -> Option<Self> {
        let (by, site) = people.iter().find_map(|(id, p)| {
            let tells = p.kind.sees() && p.kind.tells();
            Some((id, p.home.as_ref().filter(|_| tells)?))
        })?;
        let told = (book.known).list(Moment::default(), |id| people.called(id));
        Some(Self {
            tick: 0,
            minute: 0,
            time: 0.,
            by: by.clone(),
            site: site.clone(),
            people: told.ok()?,
        })
    }
}

/// A blow that landed, and when. A script hears of it once all blows of that
/// tick have landed.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Struck {
    /// As in `Tick`.
    pub minute: u16,
    pub time: f64,
    pub blow: Blow,
}

#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
impl Struck {
    /// Two to try a script on: somebody here fells another, and breaks a part
    /// of something.
    pub(crate) fn imagined(people: &People) -> Vec<Self> {
        let mut ids = people.iter().map(|(id, _)| id.clone());
        let Some(by) = ids.next() else {
            return Vec::new();
        };
        let who = ids.next().unwrap_or_else(|| by.clone());
        let (site, part) = ("wall1".into(), "stakes".into());
        [
            (Target::Person(who), Outcome::Falls),
            (Target::Part { site, part }, Outcome::Breaks),
        ]
        .map(|(target, outcome)| Self {
            minute: 0,
            time: 0.,
            blow: Blow {
                tick: 0,
                by: by.clone(),
                target,
                harm: 1,
                condition: Condition { left: 0, of: 1 },
                outcome,
            },
        })
        .into()
    }
}

/// What happened on a tick that a script can hear.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum News {
    Arrival(Arrival),
    UnmetNeed(UnmetNeed),
    Sighting(Report),
    Strike(Struck),
    Tick(Tick),
}

impl News {
    pub fn tick(&self) -> u64 {
        match self {
            Self::Arrival(on) => on.tick,
            Self::UnmetNeed(on) => on.tick,
            Self::Sighting(on) => on.tick,
            Self::Strike(on) => on.blow.tick,
            Self::Tick(on) => on.tick,
        }
    }
}

/// The script that gave an order, and the news it gave it on. The player's
/// orders have none.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Giver {
    /// The script's name and identity, as in `Rule`.
    pub script: String,
    pub identity: String,
    /// The kinds that the voice which gave it speaks for, if it is not the
    /// valley's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voice: Vec<Kind>,
    pub on: News,
}

/// Who gave the orders of this delivery, by its log: `player`, or a script by
/// its name.
#[derive(Default)]
pub(crate) struct Tellers {
    /// Who last told each person what to do.
    pub people: BTreeMap<PersonId, String>,
    /// Who ordered each piece of work, the oldest first.
    pub works: Vec<String>,
    /// Every gate and road that was closed or opened.
    pub turned: BTreeMap<String, Turned>,
}

#[derive(Clone, Default)]
#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) struct Turned {
    /// Who last did, of the orders that no Undo took back.
    pub told_by: Option<String>,
    /// The valley's time since when it is as it is, if a save kept that.
    pub since: Option<f64>,
}

impl Tellers {
    /// The next order, and who gave it.
    pub fn note<'a>(
        &mut self,
        told: impl IntoIterator<Item = &'a PersonId>,
        is_work: bool,
        by: &str,
    ) {
        for who in told {
            self.people.insert(who.clone(), by.into());
        }
        if is_work {
            self.works.push(by.into());
        }
    }
}

/// What a script did on one piece of news.
pub(crate) struct Answered<T> {
    /// Of each voice that heard it, in turn.
    pub orders: Vec<Orders>,
    /// The delivery and the layout after all that the engine takes of them.
    pub after: Option<T>,
}

impl<T> Default for Answered<T> {
    fn default() -> Self {
        Self {
            orders: Vec::new(),
            after: None,
        }
    }
}

/// What one voice of a script did on one piece of news.
pub(crate) struct Orders {
    /// As in `Giver`.
    pub voice: Vec<Kind>,
    /// What the engine takes of it.
    pub taken: Vec<ScriptOrder>,
    /// What it does not take.
    pub refused: Vec<Untaken>,
}

/// An order that the engine refused, and why.
#[derive(Clone, Debug, JsonSchema, Serialize)]
pub struct Untaken {
    /// None if what the script asked for is no order at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<ScriptOrder>,
    pub reason: String,
}

crate::state::state!(Untaken { kept: order, reason; });

#[cfg(test)]
impl PartialEq for Untaken {
    fn eq(&self, other: &Self) -> bool {
        format!("{self:?}") == format!("{other:?}")
    }
}

/// Orders of a script that the engine refused. It took none that the same
/// voice gave on that news, but for a group order: only that one is dropped.
/// The script stays in force.
#[derive(Clone, Debug, JsonSchema, Serialize)]
#[cfg_attr(test, derive(PartialEq))]
pub struct Refused {
    #[serde(flatten)]
    pub by: Giver,
    /// Every reason below in one text.
    pub reason: String,
    pub tried: Vec<Untaken>,
}

// A save from before `tried` has the reasons alone.
crate::state::state!(Refused {
    kept: by, reason, tried = vec![Untaken { order: None, reason: reason.clone() }];
});

/// A script that failed. The rule before it took over what it failed at.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Failure {
    /// The script's name, as in `Rule`.
    pub name: String,
    /// What it failed at.
    pub at: Task,
    /// The delivery's tick of that.
    pub tick: u64,
    pub reason: String,
}

crate::state::state!(Failure { kept: name, at, tick, reason; });
crate::state::state!(plain Giver, Task);

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    /// The load of the crew with this index.
    Load(usize),
    /// Hearing this.
    News(News),
}

/// The refusals a delivery keeps.
const REFUSALS: usize = 16;

/// A script as a save holds it. The built-in rule has none.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Text {
    /// These as in `Rule`.
    pub name: String,
    pub identity: String,
    /// The version of the API it is written for.
    pub api: u32,
    pub source: String,
    /// Whether it had shown that it works.
    pub decided: bool,
}

crate::state::state!(Text { kept: name, identity, api, source, decided; then: Text::whole; });

/// Whether a script written for this version of the API is one here.
pub(crate) fn same_api(written: u32) -> Result<(), String> {
    let here = api_version().ok_or(NO_SCRIPTS)?;
    (written == here).then_some(()).ok_or_else(|| {
        format!("written for version {written} of the rules, and this is version {here}")
    })
}

impl Text {
    fn whole(&mut self) -> Result<(), String> {
        let same = identity(&self.source) == self.identity;
        (same.then_some(())).ok_or_else(|| "is not the text it was saved with".into())
    }

    /// The rule it is here, without the strict checker's pass.
    fn prepare(&self) -> Result<Dispatcher, String> {
        same_api(self.api)?;
        #[cfg(feature = "luau-dispatch")]
        return crate::dispatch::Draft::saved(self.name.clone(), self.source.clone(), self.decided)
            .map(|draft| Dispatcher::Luau(Box::new(draft)));
        #[cfg(not(feature = "luau-dispatch"))]
        Err(NO_SCRIPTS.into())
    }
}

/// The last script that failed in play. It is not in force any more, so its
/// text is kept here for whoever wants to put it right.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Failed {
    #[serde(flatten)]
    pub failure: Failure,
    pub text: Text,
}

crate::state::state!(Failed { kept: failure, text; });

/// A script that a load found in a save and this engine refused. It is not in
/// force, and only applying it puts it back. Until another rule is applied it
/// stays, also in the next saves, so that its text is not lost.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Unfit {
    #[serde(flatten)]
    pub text: Text,
    /// Whether it was the rule in force, which the built-in one then took over
    /// from. If not, it was the one before that.
    pub in_force: bool,
    /// Why, as the last load found it. None if it would run here now.
    pub reason: Option<String>,
}

crate::state::state!(Unfit { kept: text, in_force, reason; });

/// The rule in force on a session, and the one it falls back to. A save has
/// the `Text` of both.
#[derive(Default)]
pub(crate) struct Slot<R = Dispatcher> {
    rule: R,
    /// The last rule before it that made a decision or heard news.
    before: R,
    /// The delivery's tick when `rule` took over.
    since: Option<u64>,
    /// Until another rule is applied or a delivery starts.
    failed: Option<Failed>,
    /// The last orders of this script that were refused.
    refused: Option<Refused>,
    /// What loads refused: the rule in force, the one before it, or both.
    unfit: Vec<Unfit>,
    /// Whether the last of them was the rule that the save had in force. A
    /// load sees to it in `check_again`.
    lost: bool,
}

crate::state::state!(Slot<Option<Text>> {
    kept: rule, before, since, failed, refused, unfit = Vec::new();
    passing: lost;
});

impl Saved for Slot {
    fn write(&self) -> Result<Value, String> {
        Slot {
            rule: self.rule.text(),
            before: self.before.text(),
            since: self.since,
            failed: self.failed.clone(),
            refused: self.refused.clone(),
            unfit: self.unfit.clone(),
            lost: self.lost,
        }
        .write()
    }

    /// A script that is none here is no damage: see `unfit`. `check_again`
    /// comes before any of them runs.
    fn read(from: Value) -> Result<Self, String> {
        let kept = Slot::<Option<Text>>::read(from)?;
        let mut slot = Self {
            since: kept.since,
            failed: kept.failed,
            refused: kept.refused,
            unfit: kept.unfit,
            ..Self::default()
        };
        for (text, in_force) in [(kept.rule, true), (kept.before, false)] {
            let Some(text) = text else { continue };
            match text.prepare() {
                Err(why) => slot.leave_out(text, in_force, why),
                Ok(rule) if in_force => slot.rule = rule,
                Ok(rule) => slot.before = rule,
            }
        }
        Ok(slot)
    }
}

impl Slot {
    /// Hold the scripts of a save to the strict checker, on any thread, as
    /// when they were applied, and try again what an earlier load refused.
    /// Whether the rule that was in force is refused only now: the built-in
    /// one takes over at this tick.
    pub fn check_again(&mut self, now: Option<u64>) -> bool {
        for unfit in &mut self.unfit {
            let rule = unfit.text.prepare();
            unfit.reason = rule.and_then(|rule| rule.check_again()).err();
        }
        if let Err(why) = self.rule.check_again() {
            let text = self.rule.text().expect("a script");
            self.leave_out(text, true, why);
        }
        if let Err(why) = self.before.check_again() {
            let text = self.before.text().expect("a script");
            self.leave_out(text, false, why);
        }
        let lost = std::mem::take(&mut self.lost);
        if lost {
            (self.since, self.refused) = (now, None);
        }
        lost
    }

    fn leave_out(&mut self, text: Text, in_force: bool, reason: String) {
        if in_force {
            self.rule = Dispatcher::Native;
            self.lost = true;
        } else {
            self.before = Dispatcher::Native;
        }
        self.unfit.push(Unfit {
            text,
            in_force,
            reason: Some(reason),
        });
    }

    pub fn unfit(&self) -> &[Unfit] {
        &self.unfit
    }

    /// Whether the rule wants to hear any news.
    pub fn listens(&self) -> bool {
        self.rule.listens()
    }

    /// Whether the rule wants to hear this news.
    pub fn hears(&self, news: &News) -> bool {
        self.rule.hears(news)
    }

    pub fn rule(&self) -> Rule {
        self.rule.rule(self.since)
    }

    #[cfg(any(test, feature = "viewer"))]
    pub fn failed(&self) -> Option<&Failed> {
        self.failed.as_ref()
    }

    #[cfg(any(test, feature = "viewer"))]
    pub fn refused(&self) -> Option<&Refused> {
        self.refused.as_ref()
    }

    /// Put a rule in force. Whether it is another than the one that was.
    pub fn apply(&mut self, rule: Dispatcher, now: Option<u64>) -> bool {
        self.failed = None;
        self.unfit.clear();
        if rule.source() == self.rule.source() {
            return false;
        }
        let old = std::mem::replace(&mut self.rule, rule);
        if old.decided() {
            self.before = old;
        }
        self.since = now;
        self.refused = None;
        true
    }

    /// The same rules for another thread or session.
    pub fn again(&self) -> Result<Self, String> {
        Ok(Self {
            rule: self.rule.again()?,
            before: self.before.again()?,
            since: self.since,
            failed: self.failed.clone(),
            refused: self.refused.clone(),
            unfit: self.unfit.clone(),
            lost: self.lost,
        })
    }

    /// Play a delivery's tick zero.
    pub fn open(&mut self, t: &mut Traffic) -> Result<(), String> {
        while let Err(why) = t.open(&mut self.rule) {
            self.fall_back(t, 0, Task::Load(why.crew), why.reason)?;
        }
        Ok(())
    }

    /// Take over a delivery that a copy of this slot opened. The trouble of
    /// the one before it is over.
    pub fn opened(&mut self, t: &Traffic) {
        self.since = None;
        self.failed = None;
        self.refused = None;
        let Some(board) = &t.supply else { return };
        for failure in &board.rule_failures {
            self.put_out(failure.clone());
        }
        if board.scripted {
            self.rule.mark_decided();
        }
    }

    /// Play up to `goal`, or up to a tick with news that the rule may want to
    /// hear.
    pub fn advance(&mut self, t: &mut Traffic, goal: u64) -> Result<(), String> {
        loop {
            let next = |every| (t.tick / u64::from(every) + 1) * u64::from(every);
            let stop = self
                .rule
                .every()
                .map_or(goal, |every| goal.min(next(every)));
            let Err(why) = t.advance_using((stop - t.tick) as u32, &mut self.rule) else {
                return Ok(());
            };
            self.fall_back(t, t.tick + 1, Task::Load(why.crew), why.reason)?;
        }
    }

    /// Tell the rule what the last tick brought. The delivery takes the
    /// orders it gives on that as `Orders` says. Which it took, and who gave
    /// them. The `first` news of a tick starts a new budget.
    pub fn hear<H: Host>(
        &mut self,
        valley: &mut H,
        news: &News,
        mut first: bool,
    ) -> Result<Vec<(ScriptOrder, Giver)>, String> {
        loop {
            match self.rule.hear(valley, news, first) {
                Ok(Answered { orders, after }) => {
                    // First, or it would take back what is said of refusals.
                    if let Some(after) = after {
                        valley.accept(after);
                    }
                    let mut given = Vec::new();
                    for orders in orders {
                        let rule = self.rule();
                        let by = Giver {
                            script: rule.name,
                            identity: rule.identity.expect("a script"),
                            voice: orders.voice,
                            on: news.clone(),
                        };
                        if !orders.refused.is_empty() {
                            let reasons: Vec<_> =
                                orders.refused.iter().map(|no| &*no.reason).collect();
                            let refused = Refused {
                                by: by.clone(),
                                reason: reasons.join(NEXT_REASON),
                                tried: orders.refused,
                            };
                            self.refuse(valley.traffic_mut(), refused);
                        }
                        given.extend(orders.taken.into_iter().map(|order| (order, by.clone())));
                    }
                    return Ok(given);
                }
                Err(why) => {
                    let t = valley.traffic_mut();
                    self.fall_back(t, t.tick, Task::News(news.clone()), why.into())?;
                    first = true;
                }
            }
        }
    }

    /// Keep word of refused orders. The script goes on.
    fn refuse(&mut self, t: &mut Traffic, refused: Refused) {
        if let Some(board) = &mut t.supply {
            if board.rule_refusals.len() == REFUSALS {
                board.rule_refusals.pop_front();
            }
            board.rule_refusals.push_back(refused.clone());
        }
        self.refused = Some(refused);
    }

    /// A failed decision changed nothing, and no order of a handler that
    /// failed is taken. So the rule before does the same on the same tick.
    /// The built-in rule has none before it.
    fn fall_back(
        &mut self,
        t: &mut Traffic,
        tick: u64,
        at: Task,
        reason: Reason,
    ) -> Result<(), String> {
        if self.rule.built_in() {
            return Err(match at {
                Task::Load(crew) => format!("crew {crew}: {reason}"),
                Task::News(_) => reason.into(),
            });
        }
        let failure = Failure {
            name: self.rule.rule(None).name,
            at,
            tick,
            reason: reason.into(),
        };
        self.put_out(failure.clone());
        self.since = Some(t.tick);
        self.refused = None;
        let board = t.supply.as_mut().expect("a rule only runs on a supply");
        board.rule_failures.push(failure);
        Ok(())
    }

    /// The rule before takes over from the script that failed.
    fn put_out(&mut self, failure: Failure) {
        let rule = std::mem::replace(&mut self.rule, std::mem::take(&mut self.before));
        let text = rule.text().expect("a script");
        self.failed = Some(Failed { failure, text });
    }
}

impl From<Option<String>> for Script {
    /// The rule of a text, or the built-in one where there is none.
    fn from(source: Option<String>) -> Self {
        source.map_or(Self::BuiltIn, Self::Source)
    }
}

impl Script {
    /// Check the script, try it on the jobs of the delivery it is for, and
    /// make its rule. Takes as long as the checker does, and touches no
    /// session.
    pub(crate) fn admit(self, jobs: Option<Tryout>) -> Result<Dispatcher, String> {
        let source = match self {
            Self::BuiltIn => return Ok(Dispatcher::Native),
            Self::Named(name) => match LIBRARY.iter().find(|s| s.0 == name) {
                Some((_, text)) => (*text).to_owned(),
                None => return Err(format!("no script is named {name}")),
            },
            Self::Source(source) => source,
        };
        #[cfg(feature = "luau-dispatch")]
        {
            let mut draft = crate::dispatch::Draft::admit(source)?;
            if let Some(jobs) = jobs {
                jobs.ask(&mut draft)?;
            }
            Ok(Dispatcher::Luau(Box::new(draft)))
        }
        #[cfg(not(feature = "luau-dispatch"))]
        {
            let _ = (source, jobs);
            Err(NO_SCRIPTS.into())
        }
    }
}

/// The types of what a script is told, may ask and may order.
#[cfg(feature = "viewer")]
pub(crate) fn api() -> Option<String> {
    #[cfg(feature = "luau-dispatch")]
    return Some(crate::dispatch::definitions());
    #[cfg(not(feature = "luau-dispatch"))]
    None
}

/// Why no script can be applied here, whatever its text.
#[cfg(feature = "viewer")]
pub(crate) fn unavailable() -> Option<String> {
    #[cfg(feature = "luau-dispatch")]
    return crate::dispatch::checker().err().map(|no| no.remedy());
    #[cfg(not(feature = "luau-dispatch"))]
    Some("This build runs only the built-in rule".into())
}

impl Dispatcher {
    pub(crate) fn built_in(&self) -> bool {
        matches!(self, Self::Native)
    }

    /// The text of a script; the built-in rule has none.
    fn source(&self) -> Option<&str> {
        match self {
            Self::Native => None,
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => Some(draft.source()),
        }
    }

    /// Whether there is any news it wants to hear.
    pub(crate) fn listens(&self) -> bool {
        match self {
            Self::Native => false,
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => draft.listens(),
        }
    }

    fn hears(&self, news: &News) -> bool {
        match self {
            Self::Native => {
                let _ = news;
                false
            }
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => draft.hears(news),
        }
    }

    fn every(&self) -> Option<u32> {
        match self {
            Self::Native => None,
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => draft.every(),
        }
    }

    /// What it orders on this news. The built-in rule orders nothing.
    fn hear<H: Host>(
        &mut self,
        valley: &H,
        news: &News,
        first: bool,
    ) -> Result<Answered<H::Tried>, String> {
        match self {
            Self::Native => {
                let _ = (valley, news, first);
                Ok(Answered::default())
            }
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => draft.hear(valley, news, first),
        }
    }

    /// Whether it has shown that it works.
    fn decided(&self) -> bool {
        match self {
            Self::Native => true,
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => draft.decided,
        }
    }

    fn mark_decided(&mut self) {
        match self {
            Self::Native => {}
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => draft.decided = true,
        }
    }

    /// What a save holds of it.
    fn text(&self) -> Option<Text> {
        match self {
            Self::Native => None,
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => Some(Text {
                name: draft.name.clone(),
                identity: identity(draft.source()),
                api: crate::dispatch::API,
                source: draft.source().into(),
                decided: draft.decided,
            }),
        }
    }

    fn check_again(&self) -> Result<(), String> {
        match self {
            Self::Native => Ok(()),
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => draft.check_again(),
        }
    }

    /// The same rule for another thread or session. Its text was checked.
    fn again(&self) -> Result<Self, String> {
        match self {
            Self::Native => Ok(Self::Native),
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => Ok(Self::Luau(Box::new(draft.again()?))),
        }
    }

    fn rule(&self, tick: Option<u64>) -> Rule {
        match self {
            Self::Native => Rule {
                name: "built_in".into(),
                source: None,
                identity: None,
                tick,
            },
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => {
                let source = draft.source();
                Rule {
                    name: draft.name.clone(),
                    source: Some(source.into()),
                    identity: Some(identity(source)),
                    tick,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// Every script in the folder comes with the game, under its file's name.
    #[test]
    fn every_script_in_the_folder_is_shipped() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/scripts");
        for file in std::fs::read_dir(folder).unwrap() {
            let path = file.unwrap().path();
            let name = path
                .file_stem()
                .unwrap()
                .to_str()
                .unwrap()
                .replace('-', "_");
            let text = std::fs::read_to_string(&path).unwrap();
            let shipped = super::LIBRARY.iter().find(|s| s.0 == name);
            assert_eq!(shipped.map(|s| s.1), Some(&*text), "{name}");
        }
    }
}
