//! Independent manual and opt-in recovery writers. The immutable scenario is
//! never attached to the writable database.
use super::{Candidate, Manifest, Scenario};
#[cfg(test)]
use crate::slot_store::probe::FAIL_WRITE;
#[cfg(test)]
use crate::slot_store::{OLD_GENERATION, OLD_JOURNAL};
pub(crate) use crate::slot_store::{fetch, store};
use crate::{
    Command, Plan, Reply, Session,
    fingerprint::Section,
    journal::{Comparison, Cursor, SlotTrace},
    slot_store::{MAX_TRACE, Result, Slot, open_error, path},
    traffic::checkpoint::{Checkpoint, MAX_CHECKPOINT},
    validate_id,
};
#[cfg(test)]
use rusqlite::{Connection, OpenFlags, params};
use std::path::{Path, PathBuf};

pub mod recovery;
#[cfg(test)]
pub(super) mod tests;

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
        let (revision, trace, checkpoint) = read(slot, &self.manifest, legacy)?;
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

/// The generation a slot holds for this scenario, judged against it.
fn read(
    slot: &Slot,
    current: &Manifest,
    legacy: bool,
) -> Result<(u64, SlotTrace, Option<Checkpoint>)> {
    let row = slot.record(legacy)?;
    let (text, direct) = (&row.manifest, row.direct);
    if row.slot != slot.name || row.revision == 0 || text.len() > 4096 {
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
