//! Sealed slots: one SQLite file per name, holding one generation of a
//! journal blob and an optional checkpoint blob under a manifest. A seal
//! binds the generation, the manifest and the journal head together.
use crate::{
    fingerprint::{Canonical, Section},
    validate_id,
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, limits::Limit, params};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) type Error = Box<dyn std::error::Error + Send + Sync>;
pub(crate) type Result<T> = std::result::Result<T, Error>;

// Even a connection pragma can encounter another writer's lock.
pub(crate) fn open_error(kind: &str, error: Error) -> String {
    match error
        .downcast_ref::<rusqlite::Error>()
        .and_then(|e| e.sqlite_error_code())
    {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            format!("cannot open {kind}: slot busy: another writer")
        }
        _ => format!("cannot open {kind}: {error}"),
    }
}

const APP: i32 = i32::from_be_bytes(*b"STPL");
const VERSION: i32 = 2;
pub(crate) const OLD_GENERATION: &str = "CREATE TABLE generation(id INTEGER PRIMARY KEY CHECK(id=1), slot TEXT NOT NULL, revision INTEGER NOT NULL, manifest TEXT NOT NULL, seal TEXT NOT NULL) STRICT";
pub(crate) const OLD_JOURNAL: &str =
    "CREATE TABLE journal(id INTEGER PRIMARY KEY CHECK(id=1), trace BLOB NOT NULL) STRICT";
const GENERATION: &str = "CREATE TABLE generation(id INTEGER PRIMARY KEY CHECK(id=1), slot TEXT NOT NULL, revision INTEGER NOT NULL, manifest TEXT NOT NULL, seal TEXT NOT NULL, direct INTEGER NOT NULL CHECK(direct IN(0,1))) STRICT";
const JOURNAL: &str = "CREATE TABLE journal(id INTEGER PRIMARY KEY CHECK(id=1), trace BLOB NOT NULL, checkpoint BLOB) STRICT";
pub(crate) const MAX_TRACE: usize = 2 << 20;
/// Upper bound on a checkpoint blob stored beside a trace. Verified against
/// `traffic::checkpoint::MAX_CHECKPOINT` at compile time.
pub(crate) const MAX_CHECKPOINT_BYTES: usize = 10 << 20;
// Both blobs share one record. Allow 4 KiB for record framing. SQLite
// can allocate the replacement before freeing the old overflow pages;
// budget two full payloads plus 2 MiB for schema, generation and paging.
const MAX_RECORD: usize = MAX_TRACE + MAX_CHECKPOINT_BYTES + 4096;
pub(crate) const MAX_FILE: u64 = (2 * (MAX_TRACE + MAX_CHECKPOINT_BYTES) + (2 << 20)) as u64;

/// Replace what a named slot holds with one payload under its manifest, in
/// the same file and the same transaction as a scenario's save. Returns how
/// many times the slot has been written.
pub(crate) fn store(
    dir: &Path,
    name: &str,
    manifest: &str,
    payload: &[u8],
) -> std::result::Result<u64, String> {
    let write = || -> Result<u64> {
        validate_id(name)?;
        if payload.len() > MAX_TRACE {
            return Err("save exceeds 2 MiB".into());
        }
        let head = payload_head(payload);
        fs::create_dir_all(dir)?;
        if !dir.join(format!("{name}.sqlite")).try_exists()? {
            let (_, revision) = Slot::create(dir, name, |slot, path| {
                slot.write(0, Some(path), manifest, &head, payload, None)
            })?;
            return Ok(revision);
        }
        let path = path(dir, name, false)?;
        let mut slot = Slot::connect(&path, name)?;
        let legacy = slot.check(&path)?;
        let expected = slot.record(legacy)?.revision;
        slot.write(expected, None, manifest, &head, payload, None)
    };
    write().map_err(|e| format!("cannot save slot {name}: {e}"))
}

/// The revision, manifest and payload of a slot that `store` wrote.
pub(crate) fn fetch(dir: &Path, name: &str) -> std::result::Result<(u64, String, Vec<u8>), String> {
    validate_id(name)?;
    if !dir.join(format!("{name}.sqlite")).exists() {
        return Err(format!("Nothing is saved in {name}"));
    }
    let read = || -> Result<_> {
        let path = path(dir, name, false)?;
        let slot = Slot::connect(&path, name)?;
        let legacy = slot.check(&path)?;
        let row = slot.record(legacy)?;
        if row.slot != name || row.sealed(&payload_head(&row.trace)) != row.seal {
            return Err("slot generation mismatch".into());
        }
        Ok((row.revision, row.manifest, row.trace))
    };
    read().map_err(|e| open_error(&format!("slot {name}"), e))
}

fn payload_head(payload: &[u8]) -> String {
    let mut section = Section::new("slot/payload");
    section.blob(payload);
    section.finish()
}

pub(crate) fn path(dir: &Path, name: &str, create: bool) -> Result<PathBuf> {
    if create
        && let Err(e) = fs::create_dir(dir)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    if !dir.symlink_metadata()?.is_dir() {
        return Err("expected saves directory".into());
    }
    let path = dir.join(format!("{name}.sqlite"));
    if !create {
        regular(&path, MAX_FILE)?;
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let side = dir.join(format!("{name}.sqlite{suffix}"));
        match side.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(_) if !create && suffix == "-journal" => regular(&side, 2 * MAX_FILE)?,
            Ok(_)
                if suffix == "-journal"
                    && regular(&path, MAX_FILE).is_ok()
                    && regular(&side, 2 * MAX_FILE).is_ok() => {}
            Ok(_) => return Err("unexpected slot sidecar".into()),
        }
    }
    Ok(path)
}

pub(crate) fn regular(path: &Path, limit: u64) -> Result<()> {
    let m = path.symlink_metadata()?;
    if !m.is_file() || m.len() > limit {
        return Err("invalid slot file type or size".into());
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&m) != 1 {
        return Err("linked slot file".into());
    }
    Ok(())
}

pub(crate) struct Slot {
    pub(crate) name: String,
    pub(crate) db: Connection,
}

/// The one row of each table, as stored and not yet judged.
pub(crate) struct Record {
    pub(crate) slot: String,
    pub(crate) revision: u64,
    pub(crate) manifest: String,
    pub(crate) seal: String,
    pub(crate) direct: bool,
    pub(crate) trace: Vec<u8>,
    pub(crate) checkpoint: Option<Vec<u8>>,
}

impl Record {
    pub(crate) fn sealed(&self, head: &str) -> String {
        let checkpoint = self.checkpoint.as_deref();
        seal(
            &self.slot,
            self.revision,
            &self.manifest,
            head,
            &self.trace,
            checkpoint,
        )
    }
}

// The journal head already binds the initializer, orders, checks and target.
// Bind the generation and exact scenario to it, too.
fn seal(
    slot: &str,
    revision: u64,
    manifest: &str,
    head: &str,
    trace: &[u8],
    checkpoint: Option<&[u8]>,
) -> String {
    let mut section = Section::new("slot");
    slot.feed(&mut section);
    revision.feed(&mut section);
    manifest.feed(&mut section);
    head.feed(&mut section);
    if let Some(bytes) = checkpoint {
        // The journal head binds combined digests. Also bind individual
        // sections at intermediate stops we won't simulate on this open.
        section.blob(trace);
        section.blob(bytes);
    }
    section.finish()
}

impl Slot {
    /// A new slot file, holding what `write` commits to it.
    pub(crate) fn create(
        dir: &Path,
        name: &str,
        write: impl FnOnce(&mut Self, &Path) -> Result<u64>,
    ) -> Result<(Self, u64)> {
        let path = path(dir, name, true)?;
        let conflict = match fs::File::create_new(&path) {
            Ok(_) => None,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Some(if path.with_extension("sqlite-journal").try_exists()? {
                    "unexpected slot sidecar".to_owned()
                } else {
                    format!("cannot create new slot: {e}")
                })
            }
            Err(e) => return Err(format!("cannot create new slot: {e}").into()),
        };
        let create = || -> Result<_> {
            regular(&path, MAX_FILE)?;
            let mut slot = Self::connect(&path, name)?;
            let revision = write(&mut slot, &path)?;
            Ok((slot, revision))
        };
        // Never unlink on failure: another creator may have won the lock.
        create().map_err(|e| conflict.map_or(e, Into::into))
    }

    pub(crate) fn connect(path: &Path, name: &str) -> Result<Self> {
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::ZERO)?;
        db.set_limit(Limit::SQLITE_LIMIT_LENGTH, i32::try_from(MAX_RECORD)?)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA locking_mode=EXCLUSIVE;
                          PRAGMA synchronous=EXTRA; PRAGMA fullfsync=ON;",
        )?;
        Ok(Self {
            name: name.into(),
            db,
        })
    }

    pub(crate) fn lock(&self) -> Result<()> {
        // SQLite rolls back any hot journal before we inspect the generation.
        self.db.execute_batch("BEGIN EXCLUSIVE; COMMIT;")?;
        Ok(())
    }

    pub(crate) fn check(&self, path: &Path) -> Result<bool> {
        self.lock()?;
        let db = &self.db;
        let pragma = |sql| db.query_one(sql, [], |r| r.get::<_, i64>(0));
        if pragma("PRAGMA application_id")? != i64::from(APP) {
            return Err("wrong slot application id".into());
        }
        let legacy = match pragma("PRAGMA user_version")? {
            1 => true,
            v if v == i64::from(VERSION) => false,
            _ => return Err("unsupported slot schema version".into()),
        };
        if db.query_one("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))? != "delete" {
            return Err("expected rollback journal mode".into());
        }
        if pragma("PRAGMA page_size")?.checked_mul(pragma("PRAGMA page_count")?)
            != Some(path.metadata()?.len() as i64)
        {
            return Err("invalid slot length".into());
        }
        if pragma("SELECT count(*) FROM sqlite_schema")? != 2
            || db.query_one(
                "SELECT count(*) FROM sqlite_schema WHERE type='table' AND sql IN (?1,?2)",
                if legacy {
                    [OLD_GENERATION, OLD_JOURNAL]
                } else {
                    [GENERATION, JOURNAL]
                },
                |r| r.get::<_, i64>(0),
            )? != 2
        {
            return Err(if legacy {
                "unsupported slot schema version"
            } else {
                "unexpected slot schema"
            }
            .into());
        }
        if db.query_one("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0))? != "ok" {
            return Err("slot integrity check failed".into());
        }
        Ok(legacy)
    }

    pub(crate) fn record(&self, legacy: bool) -> Result<Record> {
        let mut generation = self.db.prepare(if legacy {
            "SELECT slot,revision,manifest,seal,0 FROM generation"
        } else {
            "SELECT slot,revision,manifest,seal,direct FROM generation"
        })?;
        let mut generations = generation.query([])?;
        let row = generations.next()?.ok_or("missing slot generation")?;
        let mut query = self.db.prepare(if legacy {
            "SELECT trace,NULL FROM journal"
        } else {
            "SELECT trace,checkpoint FROM journal"
        })?;
        let mut rows = query.query([])?;
        let journal = rows.next()?.ok_or("missing slot journal")?;
        Ok(Record {
            slot: row.get(0)?,
            revision: u64::try_from(row.get::<_, i64>(1)?)?,
            manifest: row.get(2)?,
            seal: row.get(3)?,
            direct: row.get(4)?,
            trace: journal.get(0)?,
            checkpoint: journal.get(1)?,
        })
    }

    pub(crate) fn empty(db: &Connection, path: &Path) -> Result<bool> {
        regular(path, MAX_FILE)?;
        // SQLite counts an unwritten first page even in a zero-byte file.
        let len = path.symlink_metadata()?.len() as i64;
        let scalar = |sql| db.query_one(sql, [], |r| r.get::<_, i64>(0));
        Ok(scalar("PRAGMA application_id")? == 0
            && scalar("PRAGMA user_version")? == 0
            && scalar("SELECT count(*) FROM sqlite_schema")? == 0
            && (len == 0
                || scalar("PRAGMA page_size")?.checked_mul(scalar("PRAGMA page_count")?)
                    == Some(len))
            && db.query_one("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))? == "delete")
    }

    pub(crate) fn write(
        &mut self,
        expected: u64,
        new: Option<&Path>,
        manifest: &str,
        head: &str,
        bytes: &[u8],
        checkpoint: Option<&[u8]>,
    ) -> Result<u64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Exclusive)?;
        let previous: u64 = if let Some(path) = new {
            // BEGIN EXCLUSIVE recovers a hot journal. Even a fresh reservation
            // must still be empty: create_new and locking are not atomic.
            if !Self::empty(&tx, path)? {
                return Err("slot is not empty".into());
            }
            tx.pragma_update(None, "application_id", APP)?;
            tx.pragma_update(None, "user_version", VERSION)?;
            tx.execute_batch(GENERATION)?;
            tx.execute_batch(JOURNAL)?;
            0
        } else {
            u64::try_from(tx.query_one("SELECT revision FROM generation", [], |r| {
                r.get::<_, i64>(0)
            })?)?
        };
        if previous != expected {
            return Err(
                format!("slot revision mismatch: expected {expected}, actual {previous}").into(),
            );
        }
        let revision = previous + 1;
        // Upgrade only at an explicit save, inside the replacement transaction.
        if new.is_none() && tx.query_one("PRAGMA user_version", [], |r| r.get::<_, i32>(0))? == 1 {
            tx.execute_batch("DROP TABLE journal; DROP TABLE generation;")?;
            tx.execute_batch(GENERATION)?;
            tx.execute_batch(JOURNAL)?;
            tx.pragma_update(None, "user_version", VERSION)?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO journal VALUES(1,?,?)",
            params![bytes, checkpoint],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO generation VALUES(1,?,?,?,?,?)",
            params![
                self.name,
                i64::try_from(revision)?,
                manifest,
                seal(&self.name, revision, manifest, head, bytes, checkpoint),
                checkpoint.is_some()
            ],
        )?;
        tx.commit()?;
        Ok(revision)
    }
}

pub(crate) fn read_regular(
    path: &Path,
    name: &str,
    limit: u64,
) -> std::result::Result<String, String> {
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
