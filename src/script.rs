//! The rule that decides how many units a crew loads: the built-in one, or
//! a Luau script in its place. A script is admitted first, on any thread:
//! small grammar, strict type check by a program of its own, then a trial
//! call within the VM's budgets. Only an admitted rule reaches a session,
//! which switches to it between two ticks.
use crate::traffic::Dispatcher;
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
    /// The delivery's tick when it was applied: every later tick is its.
    /// None when no delivery was under way.
    pub tick: Option<u64>,
}

impl Script {
    /// Check the script and make its rule. Takes as long as the checker
    /// does, and touches no session.
    pub(crate) fn admit(self) -> Result<Dispatcher, String> {
        let source = match self {
            Self::BuiltIn => return Ok(Dispatcher::Native),
            Self::Named(name) => match LIBRARY.iter().find(|s| s.0 == name) {
                Some((_, text)) => (*text).to_owned(),
                None => return Err(format!("no script is named {name}")),
            },
            Self::Source(source) => source,
        };
        #[cfg(feature = "luau-dispatch")]
        return crate::dispatch::Draft::admit(source)
            .map(|draft| Dispatcher::Luau(Box::new(draft)))
            .map_err(str::to_owned);
        #[cfg(not(feature = "luau-dispatch"))]
        {
            let _ = source;
            Err("this build runs only the built-in rule".into())
        }
    }
}

/// Why no script can be applied here, whatever its text.
#[cfg(feature = "viewer")]
pub(crate) fn unavailable() -> Option<&'static str> {
    #[cfg(feature = "luau-dispatch")]
    return crate::dispatch::checker()
        .err()
        .map(|_| "The script checker is missing · Put dispatch-check beside the game");
    #[cfg(not(feature = "luau-dispatch"))]
    Some("This build runs only the built-in rule")
}

impl Dispatcher {
    pub(crate) fn built_in(&self) -> bool {
        matches!(self, Self::Native)
    }

    /// The same rule for another thread or session. Its text was checked.
    pub(crate) fn again(&self) -> Result<Self, String> {
        match self {
            Self::Native => Ok(Self::Native),
            #[cfg(feature = "luau-dispatch")]
            Self::Luau(draft) => Ok(Self::Luau(Box::new(draft.again()?))),
        }
    }

    pub(crate) fn rule(&self, tick: Option<u64>) -> Rule {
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
