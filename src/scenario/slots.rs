//! One writer for the current manual save. The immutable scenario is
//! never attached to the writable database.
use super::{Candidate, Manifest, Scenario};
use crate::{
    Command, Plan, Reply, Session,
    fingerprint::{Canonical, Section},
    journal::{Comparison, Cursor, Trace},
    validate_id,
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, limits::Limit, params};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const APP: i32 = i32::from_be_bytes(*b"STPL");
const VERSION: i32 = 1;
const GENERATION: &str = "CREATE TABLE generation(id INTEGER PRIMARY KEY CHECK(id=1), slot TEXT NOT NULL, revision INTEGER NOT NULL, manifest TEXT NOT NULL, seal TEXT NOT NULL) STRICT";
const JOURNAL: &str =
    "CREATE TABLE journal(id INTEGER PRIMARY KEY CHECK(id=1), trace BLOB NOT NULL) STRICT";
const MAX_TRACE: usize = 2 << 20;
const MAX_FILE: u64 = 8 << 20;

pub struct Play {
    session: Box<Session>,
    plan: Plan,
    manifest: Manifest,
    directory: PathBuf,
    writer: Option<Slot>,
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
        session.record(manifest.build.clone());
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
        })
    }
}

impl Play {
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn execute(&mut self, command: Command) -> std::result::Result<Reply<'_>, String> {
        self.session.execute(command)
    }

    pub fn save_slot(
        &mut self,
        slot: &str,
        expected: u64,
    ) -> std::result::Result<(u64, Cursor), String> {
        self.save(slot, expected)
            .map_err(|e| format!("cannot save slot: {e}"))
    }

    fn save(&mut self, name: &str, expected: u64) -> Result<(u64, Cursor)> {
        validate_id(name)?;
        let trace = self
            .session
            .save_trace(&self.manifest.build, &self.manifest.layout)?;
        let bytes = serde_json::to_vec(trace)?;
        if bytes.len() > MAX_TRACE {
            return Err("journal exceeds 2 MiB".into());
        }
        let manifest = serde_json::to_string(&self.manifest)?;
        let write =
            |slot: &mut Slot, new| slot.write(expected, new, &manifest, &trace.head, &bytes);
        let revision = if let Some(slot) = self.writer.as_mut().filter(|s| s.name == name) {
            write(slot, None)?
        } else {
            if expected != 0 {
                return Err("open the slot before updating its revision".into());
            }
            let path = path(&self.directory, name, true)?;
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
                let mut slot = Slot::connect(&path, name)?;
                let revision = write(&mut slot, Some(&path))?;
                Ok((slot, revision))
            };
            // Never unlink on failure: another creator may have won the lock.
            let (slot, revision) = create().map_err(|e| conflict.map_or(e, Into::into))?;
            self.writer = Some(slot);
            revision
        };
        Ok((revision, trace.target))
    }

    pub fn open_slot(&mut self, slot: &str) -> std::result::Result<(u64, Comparison), String> {
        // Even a connection pragma can encounter another writer's lock.
        self.open(slot).map_err(|e| {
            match e
                .downcast_ref::<rusqlite::Error>()
                .and_then(|e| e.sqlite_error_code())
            {
                Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                    "cannot open slot: slot busy: another writer".into()
                }
                _ => format!("cannot open slot: {e}"),
            }
        })
    }

    fn open(&mut self, name: &str) -> Result<(u64, Comparison)> {
        validate_id(name)?;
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
        slot.check(&path)?;
        let (revision, trace) = slot.read(&self.manifest)?;
        let report = self
            .session
            .prepare_restore(self.plan.clone(), trace)?
            .publish();
        if let Some(slot) = next {
            self.writer = Some(slot);
        }
        Ok((revision, report))
    }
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

// The journal head already binds the initializer, orders, checks and target.
// Bind the generation and exact scenario to it, too.
fn seal(slot: &str, revision: u64, manifest: &str, head: &str) -> String {
    let mut section = Section::new("slot");
    slot.feed(&mut section);
    revision.feed(&mut section);
    manifest.feed(&mut section);
    head.feed(&mut section);
    section.finish()
}

impl Slot {
    fn connect(path: &Path, name: &str) -> Result<Self> {
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::ZERO)?;
        db.set_limit(Limit::SQLITE_LIMIT_LENGTH, (MAX_TRACE + 4096) as i32)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA locking_mode=EXCLUSIVE;
                          PRAGMA synchronous=EXTRA; PRAGMA fullfsync=ON;",
        )?;
        Ok(Self {
            name: name.into(),
            db,
        })
    }

    fn check(&self, path: &Path) -> Result<()> {
        let db = &self.db;
        // SQLite rolls back any hot journal before we inspect the generation.
        db.execute_batch("BEGIN EXCLUSIVE; COMMIT;")?;
        let pragma = |sql| db.query_one(sql, [], |r| r.get::<_, i64>(0));
        if pragma("PRAGMA application_id")? != i64::from(APP) {
            return Err("wrong slot application id".into());
        }
        if pragma("PRAGMA user_version")? != i64::from(VERSION) {
            return Err("unsupported slot schema version".into());
        }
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
                [GENERATION, JOURNAL],
                |r| r.get::<_, i64>(0),
            )? != 2
        {
            return Err("unexpected slot schema".into());
        }
        if db.query_one("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0))? != "ok" {
            return Err("slot integrity check failed".into());
        }
        Ok(())
    }

    fn read(&self, current: &Manifest) -> Result<(u64, Trace)> {
        let (slot, revision, text, expected): (String, i64, String, String) = self.db.query_one(
            "SELECT slot,revision,manifest,seal FROM generation",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let revision = u64::try_from(revision)?;
        if slot != self.name || revision == 0 || text.len() > 4096 {
            return Err("wrong slot identity or revision".into());
        }
        let saved: Manifest = serde_json::from_str(&text)?;
        if saved.build != current.build {
            return Err("slot build mismatch".into());
        }
        if saved.revision != current.revision {
            return Err("slot plan revision mismatch".into());
        }
        if saved.fingerprint_version != current.fingerprint_version {
            return Err("slot fingerprint version mismatch".into());
        }
        if text != serde_json::to_string(current)? {
            return Err("slot scenario source, layout or bake mismatch".into());
        }
        let mut query = self.db.prepare("SELECT trace FROM journal")?;
        let mut rows = query.query([])?;
        let bytes = rows
            .next()?
            .ok_or("missing slot journal")?
            .get_ref(0)?
            .as_blob()?;
        if bytes.len() > MAX_TRACE {
            return Err("journal exceeds 2 MiB".into());
        }
        let trace: Trace = serde_json::from_slice(bytes)?;
        if seal(&slot, revision, &text, &trace.head) != expected {
            return Err("slot generation mismatch".into());
        }
        Ok((revision, trace))
    }

    fn write(
        &mut self,
        expected: u64,
        new: Option<&Path>,
        manifest: &str,
        head: &str,
        bytes: &[u8],
    ) -> Result<u64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Exclusive)?;
        let previous: u64 = if let Some(path) = new {
            // BEGIN EXCLUSIVE recovers a hot journal. Even a fresh reservation
            // must still be empty: create_new and locking are not atomic.
            regular(path, MAX_FILE)?;
            // SQLite counts an unwritten first page even in a zero-byte file.
            let len = path.symlink_metadata()?.len() as i64;
            let scalar = |sql| tx.query_one(sql, [], |r| r.get::<_, i64>(0));
            if scalar("PRAGMA application_id")? != 0
                || scalar("PRAGMA user_version")? != 0
                || scalar("SELECT count(*) FROM sqlite_schema")? != 0
                || (len != 0
                    && scalar("PRAGMA page_size")?.checked_mul(scalar("PRAGMA page_count")?)
                        != Some(len))
                || tx.query_one("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))? != "delete"
            {
                return Err("slot is not empty".into());
            }
            #[cfg(test)]
            tests::interrupt("empty", &tx);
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
        tx.execute("INSERT OR REPLACE INTO journal VALUES(1,?)", [bytes])?;
        #[cfg(test)]
        tests::interrupt("journal", &tx);
        tx.execute(
            "INSERT OR REPLACE INTO generation VALUES(1,?,?,?,?)",
            params![
                self.name,
                i64::try_from(revision)?,
                manifest,
                seal(&self.name, revision, manifest, head)
            ],
        )?;
        #[cfg(test)]
        tests::interrupt("generation", &tx);
        #[cfg(test)]
        tests::interrupt("before-commit", &tx);
        tx.commit()?;
        #[cfg(test)]
        tests::interrupt("after-commit", &self.db);
        Ok(revision)
    }
}
