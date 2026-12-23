//! Independent manual and opt-in recovery writers. The immutable scenario is
//! never attached to the writable database.
use super::{Candidate, Manifest, Scenario};
use crate::{
    Command, Plan, Reply, Session,
    fingerprint::{Canonical, Section},
    journal::{Comparison, Cursor, SlotTrace},
    traffic::checkpoint::{Checkpoint, MAX_CHECKPOINT},
    validate_id,
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, limits::Limit, params};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub mod recovery;
#[cfg(test)]
pub(super) mod tests;

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

// Even a connection pragma can encounter another writer's lock.
fn open_error(kind: &str, error: Error) -> String {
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
const OLD_GENERATION: &str = "CREATE TABLE generation(id INTEGER PRIMARY KEY CHECK(id=1), slot TEXT NOT NULL, revision INTEGER NOT NULL, manifest TEXT NOT NULL, seal TEXT NOT NULL) STRICT";
const OLD_JOURNAL: &str =
    "CREATE TABLE journal(id INTEGER PRIMARY KEY CHECK(id=1), trace BLOB NOT NULL) STRICT";
const GENERATION: &str = "CREATE TABLE generation(id INTEGER PRIMARY KEY CHECK(id=1), slot TEXT NOT NULL, revision INTEGER NOT NULL, manifest TEXT NOT NULL, seal TEXT NOT NULL, direct INTEGER NOT NULL CHECK(direct IN(0,1))) STRICT";
const JOURNAL: &str = "CREATE TABLE journal(id INTEGER PRIMARY KEY CHECK(id=1), trace BLOB NOT NULL, checkpoint BLOB) STRICT";
const MAX_TRACE: usize = 2 << 20;
// Both blobs share one record. Allow 4 KiB for record framing. SQLite
// can allocate the replacement before freeing the old overflow pages;
// budget two full payloads plus 2 MiB for schema, generation and paging.
const MAX_RECORD: usize = MAX_TRACE + MAX_CHECKPOINT + 4096;
const MAX_FILE: u64 = (2 * (MAX_TRACE + MAX_CHECKPOINT) + (2 << 20)) as u64;

pub struct Play {
    session: Box<Session>,
    plan: Plan,
    manifest: Manifest,
    directory: PathBuf,
    writer: Option<Slot>,
    recovery: Option<recovery::Recovery>,
}

struct Snapshot {
    manifest: String,
    head: String,
    bytes: Vec<u8>,
    checkpoint: Option<Vec<u8>>,
    target: Cursor,
}

impl Snapshot {
    fn write(&self, slot: &mut Slot, expected: u64, new: Option<&Path>) -> Result<u64> {
        slot.write(
            expected,
            new,
            &self.manifest,
            &self.head,
            &self.bytes,
            self.checkpoint.as_deref(),
        )
    }
}

impl Scenario {
    /// Opt in before starting the trial. Unrecorded sessions retain their
    /// existing command limits and do not acquire a slot.
    pub fn play(&self, revision: &str) -> std::result::Result<Play, String> {
        let (Candidate::Resident(mut session), manifest) = self.candidate(revision)? else {
            return Err("save slots require a resident scenario".into());
        };
        // Keep the resolved input, not a later edited layout or time of day.
        let plan: Plan = serde_json::to_value(&session.world)
            .and_then(serde_json::from_value)
            .map_err(|e| e.to_string())?;
        if Section::resolved_plan(&plan).finish() != manifest.layout {
            return Err("resolved save plan does not match the scenario".into());
        }
        session.record(manifest.build.clone(), Some(manifest.layout.clone()));
        Ok(Play {
            session,
            plan,
            manifest,
            directory: self
                .directory(revision)?
                .canonicalize()
                .map_err(|e| e.to_string())?
                .join("saves"),
            writer: None,
            recovery: None,
        })
    }
}

impl Play {
    /// A viewer explores a private fork. Release the writer and discard
    /// recording history; playback must neither save nor grow a journal.
    #[cfg(feature = "viewer")]
    pub(crate) fn into_view(mut self) -> Session {
        self.session.recorder = None;
        *self.session
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn execute(&mut self, command: Command) -> std::result::Result<Reply<'_>, String> {
        if let Some(recovery) = &self.recovery {
            return recovery.execute(&mut self.session, command);
        }
        self.session.execute(command)
    }

    pub fn save_slot(
        &mut self,
        slot: &str,
        expected: u64,
    ) -> std::result::Result<(u64, Cursor), String> {
        self.save(slot, expected, false)
            .map_err(|e| format!("cannot save slot: {e}"))
    }

    /// Require direct resume. Never substitute a replay-only save.
    pub fn save_checkpoint(
        &mut self,
        slot: &str,
        expected: u64,
    ) -> std::result::Result<(u64, Cursor), String> {
        self.save(slot, expected, true)
            .map_err(|e| format!("cannot save slot: {e}"))
    }

    fn snapshot(&mut self, direct: bool) -> Result<Snapshot> {
        let trace = self
            .session
            .save_trace(&self.manifest.build, &self.manifest.layout, direct)?;
        if trace.bytes.len() > MAX_TRACE {
            return Err("journal exceeds 2 MiB".into());
        }
        let checkpoint = trace
            .checkpoint
            .as_ref()
            .map(serde_json::to_vec)
            .transpose()?;
        if checkpoint
            .as_ref()
            .is_some_and(|b| b.len() > MAX_CHECKPOINT)
        {
            return Err(format!("checkpoint exceeds {MAX_CHECKPOINT} bytes").into());
        }
        Ok(Snapshot {
            manifest: serde_json::to_string(&self.manifest)?,
            head: trace.head,
            bytes: trace.bytes,
            checkpoint,
            target: trace.target,
        })
    }

    fn save(&mut self, name: &str, expected: u64, direct: bool) -> Result<(u64, Cursor)> {
        validate_id(name)?;
        let snapshot = self.snapshot(direct)?;
        let revision = if let Some(slot) = self.writer.as_mut().filter(|s| s.name == name) {
            snapshot.write(slot, expected, None)?
        } else {
            if expected != 0 {
                return Err("open the slot before updating its revision".into());
            }
            let (slot, revision) = Slot::create(&self.directory, name, |slot, path| {
                snapshot.write(slot, expected, Some(path))
            })?;
            self.writer = Some(slot);
            revision
        };
        Ok((revision, snapshot.target))
    }

    pub fn open_slot(&mut self, slot: &str) -> std::result::Result<(u64, Comparison), String> {
        self.open(slot).map_err(|e| open_error("slot", e))
    }

    fn open(&mut self, name: &str) -> Result<(u64, Comparison)> {
        validate_id(name)?;
        if self.recovery.is_some() {
            return Err("manual load requires a session without recovery".into());
        }
        let path = path(&self.directory, name, false)?;
        // Reopening our own slot must use its pinned connection. Keep both
        // old owners (world and writer) until all checks on the new one pass.
        let next = if self.writer.as_ref().is_some_and(|s| s.name == name) {
            None
        } else {
            Some(Slot::connect(&path, name)?)
        };
        let slot = next
            .as_ref()
            .or(self.writer.as_ref())
            .expect("selected writer");
        let legacy = slot.check(&path)?;
        let (revision, trace, checkpoint) = slot.read(&self.manifest, legacy)?;
        let report = self
            .session
            .prepare_delivery(self.plan.clone(), trace, checkpoint)?
            .publish();
        if let Some(slot) = next {
            self.writer = Some(slot);
        }
        Ok((revision, report))
    }
}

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

fn path(dir: &Path, name: &str, create: bool) -> Result<PathBuf> {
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

fn regular(path: &Path, limit: u64) -> Result<()> {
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

struct Slot {
    name: String,
    db: Connection,
}

/// The one row of each table, as stored and not yet judged.
struct Record {
    slot: String,
    revision: u64,
    manifest: String,
    seal: String,
    direct: bool,
    trace: Vec<u8>,
    checkpoint: Option<Vec<u8>>,
}

impl Record {
    fn sealed(&self, head: &str) -> String {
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
    fn create(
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

    fn connect(path: &Path, name: &str) -> Result<Self> {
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

    fn lock(&self) -> Result<()> {
        // SQLite rolls back any hot journal before we inspect the generation.
        self.db.execute_batch("BEGIN EXCLUSIVE; COMMIT;")?;
        Ok(())
    }

    fn check(&self, path: &Path) -> Result<bool> {
        self.lock()?;
        let db = &self.db;
        let pragma = |sql| db.query_one(sql, [], |r| r.get::<_, i64>(0));
        if pragma("PRAGMA application_id")? != i64::from(APP) {
            if self.name == recovery::SLOT && Self::empty(db, path)? {
                return Err("no committed recovery".into());
            }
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

    fn record(&self, legacy: bool) -> Result<Record> {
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

    fn read(
        &self,
        current: &Manifest,
        legacy: bool,
    ) -> Result<(u64, SlotTrace, Option<Checkpoint>)> {
        let row = self.record(legacy)?;
        let (text, direct) = (&row.manifest, row.direct);
        if row.slot != self.name || row.revision == 0 || text.len() > 4096 {
            return Err("wrong slot identity or revision".into());
        }
        let saved: Manifest = serde_json::from_str(text)?;
        if saved.build != current.build {
            return Err("slot build mismatch".into());
        }
        if saved.revision != current.revision {
            return Err("slot plan revision mismatch".into());
        }
        if saved.fingerprint_version != current.fingerprint_version {
            return Err("slot fingerprint version mismatch".into());
        }
        if *text != serde_json::to_string(current)? {
            return Err("slot scenario source, layout or bake mismatch".into());
        }
        let (bytes, checkpoint) = (row.trace.as_slice(), row.checkpoint.as_deref());
        if checkpoint.is_some_and(|b| b.len() > MAX_CHECKPOINT) {
            return Err(format!("checkpoint exceeds {MAX_CHECKPOINT} bytes").into());
        }
        if bytes.len() > MAX_TRACE {
            return Err("journal exceeds 2 MiB".into());
        }
        let trace = SlotTrace::decode(bytes)?;
        if direct != checkpoint.is_some() {
            return Err("missing or unexpected checkpoint".into());
        }
        if row.sealed(trace.head()) != row.seal {
            return Err("slot generation mismatch".into());
        }
        if direct {
            trace.require_checkpoint()?;
        }
        Ok((
            row.revision,
            trace,
            checkpoint.map(serde_json::from_slice).transpose()?,
        ))
    }

    fn empty(db: &Connection, path: &Path) -> Result<bool> {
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

    fn write(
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
            #[cfg(test)]
            tests::interrupt("empty", &tx)?;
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
        #[cfg(test)]
        tests::interrupt("journal", &tx)?;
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
        #[cfg(test)]
        tests::interrupt("generation", &tx)?;
        #[cfg(test)]
        tests::interrupt("before-commit", &tx)?;
        tx.commit()?;
        #[cfg(test)]
        tests::interrupt("after-commit", &self.db)?;
        Ok(revision)
    }
}
