//! Headless, immutable scenario revisions with separate, private play saves.
mod authored;
mod slots;
use crate::{
    Command, Recipe, Session,
    fingerprint::{Canonical, Section, VERSION},
    regions::{
        Stream,
        identity::{self, Bake},
    },
    validate_id,
};
pub use authored::{AuthoredBounds, AuthoredDescription, AuthoredIdentity, AuthoredSource};
use serde::{Deserialize, Serialize};
#[cfg(all(test, feature = "viewer"))]
pub(crate) use slots::tests::{common::TempDir, fixture};
pub use slots::{Play, recovery};
pub(crate) use slots::{fetch, store};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

const FORMAT: u32 = 1;
const BAKED: u32 = 2;

pub enum Candidate {
    Resident(Box<Session>),
    Playing(Box<Play>),
    Survey(Box<Stream>),
}

pub struct Scenario {
    root: PathBuf,
    build: String,
}

// Reserve scripts (module content + API identity) for a later format.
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
}

fn present_bake<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Bake>, D::Error> {
    Bake::deserialize(d)
        .map(Some)
        .map_err(|e| serde::de::Error::custom(format!("invalid bake identity: {e}")))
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
        let (_, manifest) = self.prepare(revision, &self.directory(revision)?, bake, None)?;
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
        let manifest: Manifest = serde_json::from_str(&read(&dir, "manifest.json", 4096)?)
            .map_err(|e| format!("invalid manifest: {e}"))?;
        let baked = manifest.bake.is_some();
        if manifest.format != (if baked { BAKED } else { FORMAT })
            || manifest.fingerprint_version != VERSION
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
        let (command, source) = load(dir, expected.map(|m| m.source.as_str()))?;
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
            },
        ))
    }
}

fn read(dir: &Path, name: &str, limit: u64) -> Result<String, String> {
    read_regular(&dir.join(name), name, limit)
}

pub(crate) fn read_regular(path: &Path, name: &str, limit: u64) -> Result<String, String> {
    let error = |e| format!("{name}: {e}");
    let info = fs::symlink_metadata(path).map_err(error)?;
    if !info.is_file() || info.len() > limit {
        return Err(format!("{name}: expected regular file up to {limit} bytes"));
    }
    read_checked(File::open(path).map_err(error)?, info.len(), limit).map_err(error)
}

fn read_checked(input: impl Read, expected: u64, limit: u64) -> io::Result<String> {
    let mut text = String::new();
    input.take(limit + 1).read_to_string(&mut text)?;
    if text.len() as u64 != expected {
        return Err(io::Error::other("size changed during read"));
    }
    Ok(text)
}

#[test]
fn growth_after_stat_reads_only_one_extra_byte() {
    let mut growing = &b"12345678"[..];
    let error = read_checked(&mut growing, 4, 4).unwrap_err();
    assert_eq!(error.to_string(), "size changed during read");
    assert_eq!(growing, b"678");
}

fn load(dir: &Path, expected: Option<&str>) -> Result<(Command, String), String> {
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
    let command = serde_json::from_str(&text).map_err(|e| format!("invalid plan: {e}"))?;
    Ok((command, source))
}
