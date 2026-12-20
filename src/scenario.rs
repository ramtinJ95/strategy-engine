//! Headless, read-only scenario revisions. Files live under a trusted, immutable root.
use crate::{
    Command, Session,
    fingerprint::{Canonical, Section, VERSION},
    validate_id,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

const FORMAT: u32 = 1;

pub struct Scenario {
    root: PathBuf,
    build: String,
}

// Reserve bake and scripts (module content + API identity) for later formats.
// Reject rather than ignore those dependencies in a resident-only revision.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    format: u32,
    revision: String,
    build: String,
    fingerprint_version: u32,
    source: String,
    layout: String,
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
        let exe = File::open(std::env::current_exe()?)?;
        Ok(Self {
            root: root.into(),
            build: Section::new("build").file(exe)?,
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
        let dir = self.directory(revision)?;
        let (candidate, source) = load(&dir, None)?;
        Ok(Manifest {
            format: FORMAT,
            revision: revision.into(),
            build: self.build.clone(),
            fingerprint_version: VERSION,
            source,
            layout: Section::plan(&candidate.world).finish(),
        })
    }

    pub fn open(&self, revision: &str, live: &mut Session) -> Result<Manifest, String> {
        let dir = self.directory(revision)?;
        let manifest: Manifest = serde_json::from_str(&read(&dir, "manifest.json", 4096)?)
            .map_err(|e| format!("invalid manifest: {e}"))?;
        if manifest.format != FORMAT || manifest.fingerprint_version != VERSION {
            return Err("unsupported scenario or fingerprint version".into());
        }
        if manifest.revision != revision {
            return Err("scenario revision mismatch".into());
        }
        if manifest.build != self.build {
            return Err("scenario build mismatch".into());
        }
        let (candidate, _) = load(&dir, Some(&manifest.source))?;
        if Section::plan(&candidate.world).finish() != manifest.layout {
            return Err("plan layout mismatch".into());
        }
        *live = candidate;
        Ok(manifest)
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

fn load(dir: &Path, expected: Option<&str>) -> Result<(Session, String), String> {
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
    if !matches!(command, Command::Map { .. }) {
        return Err("scenario requires one map command".into());
    }
    let mut candidate = Session::default();
    candidate.execute(command)?;
    Ok((candidate, source))
}
