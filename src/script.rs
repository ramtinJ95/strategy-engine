//! The rule that decides how many units a crew loads: the built-in one, or
//! a Luau script in its place. A script is admitted first, on any thread:
//! small grammar, strict type check by a program of its own, then trial
//! calls on the jobs on offer within the VM's budgets. Only an admitted rule reaches a session,
//! which switches to it between two ticks. A script that fails later gives
//! the decision back to the rule before it, and says so.
use crate::traffic::{Dispatcher, Refusal, Traffic, Tryout};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The scripts that come with the game, by name.
pub(crate) const LIBRARY: [(&str, &str); 2] = [
    (
        "full_loads",
        include_str!("../assets/scripts/full-loads.luau"),
    ),
    (
        "one_carrier",
        include_str!("../assets/scripts/one-carrier.luau"),
    ),
];

/// A rule to apply.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Script {
    /// The rule compiled into the engine. It needs no checker.
    BuiltIn,
    /// A script that comes with the game: `full_loads` or `one_carrier`.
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
    /// A digest of the checked module. Spacing does not change it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// The delivery's tick when it took over: every later tick is its.
    /// None when it was in force before the delivery began.
    pub tick: Option<u64>,
}

/// A script that failed at a decision. The rule before it made that one.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Failure {
    /// The script's name, as in `Rule`.
    pub name: String,
    /// The crew whose load it could not decide.
    pub crew: usize,
    /// The delivery's tick of that decision.
    pub tick: u64,
    pub reason: String,
}

/// The rule in force on a session, and the one it falls back to.
#[derive(Default)]
pub(crate) struct Slot {
    rule: Dispatcher,
    /// The last rule before it that made a decision.
    before: Dispatcher,
    /// The delivery's tick when `rule` took over.
    since: Option<u64>,
    /// The last failure, until another rule is applied.
    failed: Option<Failure>,
}

impl Slot {
    pub fn built_in(&self) -> bool {
        self.rule.built_in()
    }

    pub fn rule(&self) -> Rule {
        self.rule.rule(self.since)
    }

    #[cfg(any(test, feature = "viewer"))]
    pub fn failed(&self) -> Option<&Failure> {
        self.failed.as_ref()
    }

    /// Put a rule in force. Whether it is another than the one that was.
    pub fn apply(&mut self, rule: Dispatcher, now: Option<u64>) -> bool {
        self.failed = None;
        if rule.source() == self.rule.source() {
            return false;
        }
        let old = std::mem::replace(&mut self.rule, rule);
        if old.decided() {
            self.before = old;
        }
        self.since = now;
        true
    }

    /// The same rules for another thread or session.
    pub fn again(&self) -> Result<Self, String> {
        Ok(Self {
            rule: self.rule.again()?,
            before: self.before.again()?,
            since: self.since,
            failed: self.failed.clone(),
        })
    }

    /// Play a delivery's tick zero.
    pub fn open(&mut self, t: &mut Traffic) -> Result<(), String> {
        while let Err(why) = t.open(&mut self.rule) {
            self.fall_back(t, 0, why)?;
        }
        Ok(())
    }

    /// Take over a delivery that a copy of this slot opened.
    pub fn opened(&mut self, t: &Traffic) {
        self.since = None;
        let Some(board) = &t.supply else { return };
        for failure in &board.rule_failures {
            self.rule = std::mem::take(&mut self.before);
            self.failed = Some(failure.clone());
        }
        if board.scripted {
            self.rule.mark_decided();
        }
    }

    pub fn advance(&mut self, t: &mut Traffic, ticks: u32) -> Result<(), String> {
        let goal = t.tick + u64::from(ticks);
        while let Err(why) = t.advance_using((goal - t.tick) as u32, &mut self.rule) {
            self.fall_back(t, t.tick + 1, why)?;
        }
        Ok(())
    }

    /// A refused decision changed nothing, so the rule before makes it on
    /// the same tick. The built-in rule has none before it.
    fn fall_back(&mut self, t: &mut Traffic, tick: u64, why: Refusal) -> Result<(), String> {
        if self.rule.built_in() {
            return Err(why.into());
        }
        let failure = Failure {
            name: self.rule.rule(None).name,
            crew: why.crew,
            tick,
            reason: why.reason.into(),
        };
        self.rule = std::mem::take(&mut self.before);
        self.since = Some(t.tick);
        let board = t.supply.as_mut().expect("a crew was refused");
        board.rule_failures.push(failure.clone());
        self.failed = Some(failure);
        Ok(())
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
            Err("this build runs only the built-in rule".into())
        }
    }
}

/// Why no script can be applied here, whatever its text.
#[cfg(feature = "viewer")]
pub(crate) fn unavailable() -> Option<String> {
    #[cfg(feature = "luau-dispatch")]
    return crate::dispatch::checker().err().map(|_| {
        use crate::dispatch::NAMED;
        match std::env::var_os(NAMED) {
            Some(path) => format!(
                "{NAMED} is {path:?}, not the full path of a script checker · Correct it or unset it"
            ),
            None => "The script checker is missing · Run cargo build to make it".into(),
        }
    });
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

    /// Whether it has shown that it can decide a load.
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
                use crate::fingerprint::{Canonical, Section};
                let source = draft.source();
                let named = LIBRARY.iter().find(|s| s.1 == source);
                let mut identity = Section::new("dispatch.v1");
                draft.identity().feed(&mut identity);
                Rule {
                    name: named.map_or("edited", |s| s.0).into(),
                    source: Some(source.into()),
                    identity: Some(identity.finish()),
                    tick,
                }
            }
        }
    }
}
