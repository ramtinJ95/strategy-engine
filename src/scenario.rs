//! Headless, immutable scenario revisions with separate, private play saves.
mod authored;
mod host;
mod slots;
#[cfg(any(test, feature = "viewer"))]
mod start;
use crate::{
    Command, Recipe, Script, Session,
    fingerprint::{Canonical, Section, VERSION},
    regions::{
        Action, Stream,
        identity::{self, Bake},
    },
    script,
    slot_store::read_regular,
    validate_id,
};
pub use authored::{AuthoredBounds, AuthoredDescription, AuthoredIdentity, AuthoredSource};
pub use host::{Host, ScenarioCommand};
use serde::{Deserialize, Serialize};
#[cfg(all(test, feature = "viewer"))]
pub(crate) use slots::tests::{common::TempDir, fixture};
pub use slots::{Play, recovery};
#[cfg(any(test, feature = "viewer"))]
pub(crate) use start::Start;
use std::{
    io,
    path::{Path, PathBuf},
};

const FORMAT: u32 = 1;
const BAKED: u32 = 2;
/// A valley that is baked from its recipe where it is played, and the script
/// a new game there starts on. What it holds is checked by content, so
/// another build of the engine opens it too.
const VALLEY: u32 = 3;
/// The script beside a valley's plan.
const RULES: &str = "rules.luau";

pub enum Candidate {
    Resident(Box<Session>),
    Playing(Box<Play>),
    Survey(Box<Stream>),
}

pub struct Scenario {
    root: PathBuf,
    build: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    format: u32,
    revision: String,
    build: String,
    fingerprint_version: u32,
    source: String,
    layout: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_bake"
    )]
    bake: Option<Bake>,
    /// The script a new game starts on. Without one it is the built-in rule.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_script"
    )]
    script: Option<Rules>,
}

/// What `rules.luau` was when its revision was published.
#[derive(Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    /// The digest that `Rule` gives as its identity.
    digest: String,
    /// The version of the API it is written for.
    api: u32,
}

fn present_bake<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Bake>, D::Error> {
    Bake::deserialize(d)
        .map(Some)
        .map_err(|e| serde::de::Error::custom(format!("invalid bake identity: {e}")))
}

fn present_script<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Rules>, D::Error> {
    Rules::deserialize(d)
        .map(Some)
        .map_err(|e| serde::de::Error::custom(format!("invalid script identity: {e}")))
}

/// What a new game does once, in this order, before its first tick: orders and
/// layout edits of the player, by the commands they have for them, and the
/// clock.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(try_from = "Vec<Action>")]
pub(crate) struct Opening(Vec<Action>);

impl TryFrom<Vec<Action>> for Opening {
    type Error = String;

    /// The land is its recipe's, the rule its script's, and what is held to be
    /// looked at is no part of a game.
    fn try_from(orders: Vec<Action>) -> Result<Self, String> {
        let clock = |a: &Action| matches!(a, Action::SetTime { .. } | Action::SetDayLength { .. });
        match (orders.iter()).find(|&a| !a.logged() && !a.edits() && !clock(a)) {
            None => Ok(Self(orders)),
            Some(other) => Err(format!("an opening cannot have {}", written(other))),
        }
    }
}

/// A command as it is written in a plan.
fn written(action: &Action) -> String {
    serde_json::to_string(action).unwrap_or_else(|_| format!("{action:?}"))
}

/// A valley's recipe, from the text of its plan.
fn valley(command: &Command) -> Option<Recipe> {
    match command {
        Command::Generate { recipe } if !Recipe::bake_only(recipe.side) => Some(*recipe),
        _ => None,
    }
}

/// The text of a revision's script, if it has one.
fn rules(dir: &Path) -> Result<Option<String>, String> {
    match dir.join(RULES).symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => read(dir, RULES, script::MAX_SOURCE as u64).map(Some),
    }
}

impl Scenario {
    /// Pin the exact executable, including compiled rules, once per headless stream.
    pub fn new(root: &Path) -> io::Result<Self> {
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("expected scenario directory: {}", root.display()),
            ));
        }
        Ok(Self {
            root: root.into(),
            build: Section::build()?,
        })
    }

    fn directory(&self, revision: &str) -> Result<PathBuf, String> {
        validate_id(revision)?;
        let dir = self.root.join(revision);
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(format!("expected revision directory: {revision}"));
        }
        Ok(dir)
    }

    /// Authoring only. The caller publishes this manifest last, under a fresh revision.
    pub fn describe(&self, revision: &str) -> Result<Manifest, String> {
        self.describe_with_bake(revision, false)
    }

    pub fn describe_with_bake(&self, revision: &str, bake: bool) -> Result<Manifest, String> {
        let dir = self.directory(revision)?;
        let (command, _, source) = load(&dir, None)?;
        if let Some(recipe) = valley(&command).filter(|_| !bake) {
            let script = rules(&dir)?;
            let described = script.as_deref().map(Rules::of).transpose()?;
            Script::from(script).admit(None::<()>).map_err(refused)?;
            return Ok(Manifest {
                format: VALLEY,
                revision: revision.into(),
                build: self.build.clone(),
                fingerprint_version: VERSION,
                source,
                layout: identity::recipe_id(recipe)?,
                bake: None,
                script: described,
            });
        }
        let (_, manifest) = self.prepare(revision, &dir, bake, None)?;
        Ok(manifest)
    }

    pub fn open(&self, revision: &str, live: &mut Session) -> Result<Manifest, String> {
        let (Candidate::Resident(candidate), manifest) = self.candidate(revision)? else {
            return Err("bake-only scenario requires a survey".into());
        };
        *live = *candidate;
        Ok(manifest)
    }

    pub fn candidate(&self, revision: &str) -> Result<(Candidate, Manifest), String> {
        let dir = self.directory(revision)?;
        let manifest = Manifest::read(&dir)?;
        if manifest.format == VALLEY {
            return Err("a valley's revision opens as a new game in the live valley".into());
        }
        let baked = manifest.bake.is_some();
        if manifest.format != (if baked { BAKED } else { FORMAT })
            || manifest.fingerprint_version != VERSION
            || manifest.script.is_some()
        {
            return Err("unsupported scenario or fingerprint version".into());
        }
        if manifest.revision != revision {
            return Err("scenario revision mismatch".into());
        }
        if manifest.build != self.build {
            return Err("scenario build mismatch".into());
        }
        self.prepare(revision, &dir, baked, Some(&manifest))
    }

    fn prepare(
        &self,
        revision: &str,
        dir: &Path,
        baked: bool,
        expected: Option<&Manifest>,
    ) -> Result<(Candidate, Manifest), String> {
        let (command, _, source) = load(dir, expected.map(|m| m.source.as_str()))?;
        // These sessions hear no news and keep no script with their journal.
        if rules(dir)?.is_some() {
            return Err(format!("only a valley's revision can have {RULES}"));
        }
        let (session, layout) = match command {
            Command::Map { .. } => {
                let mut session = Box::<Session>::default();
                session.execute(command)?;
                let layout = Section::plan(&session.world).finish();
                (Some(session), layout)
            }
            Command::Generate { recipe } if baked && Recipe::bake_only(recipe.side) => {
                (None, identity::recipe_id(recipe)?)
            }
            _ if baked => {
                return Err("scenario requires one map command or a bake-only recipe".into());
            }
            _ => return Err("scenario requires one map command".into()),
        };
        if expected.is_some_and(|m| m.layout != layout) {
            return Err("plan layout mismatch".into());
        }
        let (candidate, bake) = if baked {
            let (id, verified) =
                identity::verify(dir, &layout, expected.and_then(|m| m.bake.as_ref()))
                    .map_err(|e| format!("invalid scenario bake: {e}"))?;
            let target = match session {
                Some(session) => Candidate::Resident(session),
                None => Candidate::Survey(Box::new(verified.survey()?)),
            };
            (target, Some(id))
        } else {
            (
                Candidate::Resident(session.ok_or("missing scenario bake")?),
                None,
            )
        };
        Ok((
            candidate,
            Manifest {
                format: if baked { BAKED } else { FORMAT },
                revision: revision.into(),
                build: self.build.clone(),
                fingerprint_version: VERSION,
                source,
                layout,
                bake,
                script: None,
            },
        ))
    }
}

impl Manifest {
    fn read(dir: &Path) -> Result<Self, String> {
        serde_json::from_str(&read(dir, "manifest.json", 4096)?)
            .map_err(|e| format!("invalid manifest: {e}"))
    }
}

impl Rules {
    fn of(source: &str) -> Result<Self, String> {
        Ok(Self {
            digest: script::identity(source),
            api: script::api_version().ok_or(script::NO_SCRIPTS)?,
        })
    }
}

fn refused(reason: String) -> String {
    format!("{RULES}: {reason}")
}

fn read(dir: &Path, name: &str, limit: u64) -> Result<String, String> {
    read_regular(&dir.join(name), name, limit)
}

/// A plan is one command. After the recipe of a valley its opening follows.
fn load(dir: &Path, expected: Option<&str>) -> Result<(Command, Opening, String), String> {
    let text = read(dir, "plan.jsonl", 1 << 20)?;
    let mut source = Section::new("source");
    text.feed(&mut source);
    let source = source.finish();
    if expected.is_some_and(|id| id != source) {
        return Err("plan source mismatch".into());
    }
    // Bound even the tagged enum decoder's intermediate collections before
    // allocating them. Counting punctuation in strings only overestimates.
    let count = |byte| text.bytes().filter(|&b| b == byte).count();
    if count(b'{') > 1024 || count(b'[') > 4096 || count(b',') > 32768 {
        return Err("plan exceeds collection limits".into());
    }
    let invalid = |e| format!("invalid plan: {e}");
    let mut json = serde_json::Deserializer::from_str(&text);
    let command = Command::deserialize(&mut json).map_err(invalid)?;
    if valley(&command).is_none() {
        json.end().map_err(invalid)?;
        return Ok((command, Opening::default(), source));
    }
    let orders: Result<Vec<_>, _> = json.into_iter().collect();
    let opening = Opening::try_from(orders.map_err(invalid)?)?;
    Ok((command, opening, source))
}
