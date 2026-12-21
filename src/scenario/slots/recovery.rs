//! An opt-in, single-delivery recovery slot. Its internal name cannot be a
//! manual ID. No Drop writes: hosts must flush explicitly on clean shutdown.
use super::{MAX_FILE, Play, Scenario, Slot, path, regular};
use crate::{
    Command, Reply, Session,
    journal::{self, Comparison, Cursor, Effect, SlotTrace},
};
use std::{fs, time::Duration};

pub const SLOT: &str = "@recovery";
pub const MAX_REQUEST_BYTES: usize = 1024;
pub const COMMIT_TICKS: u64 = 120;
pub const COMMIT_ORDERS: usize = 128;
pub const MAX_PENDING_TICKS: u64 = 240;
pub const MAX_PENDING_ORDERS: usize = 256;
// Provisional policy pins for the future background writer, not runtime
// controls. Today flush blocks the caller and replaces one generation.
pub const SLOW_WRITE: Duration = Duration::from_secs(1);
pub const WRITERS: usize = 1;
pub const GENERATIONS: usize = 1;
const BACKPRESSURE: &str = "recovery limit reached: flush recovery or request a smaller step";

pub enum Open {
    /// Zero reserves an empty slot. Replacing an existing save requires
    /// its exact revision and leaves it intact until the first commit.
    Create {
        expected_revision: u64,
    },
    Resume,
}

#[derive(serde::Serialize)]
pub struct Status {
    pub slot: &'static str,
    pub revision: u64,
    pub target: Option<Cursor>,
    pub current: Option<Cursor>,
    pub dirty: bool,
    pub due: bool,
}

pub(super) struct Recovery {
    writer: Slot,
    revision: u64,
    // Only a durable base of THIS trial counts towards the loss window.
    target: Option<Cursor>,
}

impl Scenario {
    pub fn play_recovery(
        &self,
        revision: &str,
        mode: Open,
    ) -> Result<(Play, Option<Comparison>), String> {
        let mut play = self.play(revision)?;
        let report = play
            .claim(mode)
            .map_err(|e| super::open_error("recovery", e))?;
        Ok((play, report))
    }
}

impl Play {
    fn claim(&mut self, mode: Open) -> super::Result<Option<Comparison>> {
        let fresh = matches!(
            mode,
            Open::Create {
                expected_revision: 0
            }
        );
        let file = path(&self.directory, SLOT, fresh)?;
        if fresh {
            if let Err(e) = fs::File::create_new(&file)
                && e.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
            regular(&file, MAX_FILE)?;
        } else if file.symlink_metadata()?.len() == 0 {
            return Err("no committed recovery".into());
        }
        let writer = Slot::connect(&file, SLOT)?;
        let (revision, report) = if fresh {
            writer.lock()?;
            // A creator may have crashed after reserving the name, or won
            // the lock and committed before we acquired it. Never unlink.
            if !Slot::empty(&writer.db, &file)? {
                return Err("recovery exists; resume or supply its expected_revision".into());
            }
            (0, None)
        } else {
            let legacy = writer.check(&file)?;
            let (revision, trace, checkpoint) = writer.read(&self.manifest, legacy)?;
            if !matches!(trace, SlotTrace::Base(_)) || checkpoint.is_none() {
                return Err("recovery requires a compact checkpoint".into());
            }
            let candidate = self
                .session
                .prepare_delivery(self.plan.clone(), trace, checkpoint)?;
            match mode {
                Open::Resume => (revision, Some(candidate.publish())),
                Open::Create { expected_revision } => {
                    if expected_revision != revision {
                        return Err(format!("slot revision mismatch: expected {expected_revision}, actual {revision}").into());
                    }
                    (revision, None)
                }
            }
        };
        self.recovery = Some(Recovery {
            writer,
            revision,
            target: report.as_ref().map(|r| r.target),
        });
        Ok(report)
    }

    pub fn recovery_status(&self) -> Option<Status> {
        let recovery = self.recovery.as_ref()?;
        let current = self.session.delivery_cursor();
        let due = current.is_some_and(|cursor| {
            let (ticks, orders) = recovery.pending(cursor);
            recovery.target.is_none() || ticks >= COMMIT_TICKS || orders >= COMMIT_ORDERS
        });
        Some(Status {
            slot: SLOT,
            revision: recovery.revision,
            target: recovery.target,
            current,
            dirty: current != recovery.target,
            due,
        })
    }

    /// Synchronous command barrier. A clean or unstarted session writes
    /// nothing. Advance the watermark only after SQLite acknowledges COMMIT.
    pub fn flush_recovery(&mut self) -> Result<Status, String> {
        let status = self.recovery_status().ok_or("recovery is not enabled")?;
        if !status.dirty {
            return Ok(status);
        }
        self.commit_recovery()
            .map_err(|e| format!("cannot flush recovery: {e}"))?;
        Ok(self.recovery_status().unwrap())
    }

    fn commit_recovery(&mut self) -> super::Result<()> {
        let snapshot = self.snapshot(true)?;
        let recovery = self.recovery.as_mut().unwrap();
        let file = path(&self.directory, SLOT, false)?;
        let first = (recovery.revision == 0).then_some(file.as_path());
        recovery.revision = snapshot.write(&mut recovery.writer, recovery.revision, first)?;
        recovery.target = Some(snapshot.target);
        Ok(())
    }
}

impl Recovery {
    fn pending(&self, cursor: Cursor) -> (u64, usize) {
        let mut ticks = cursor.tick;
        let mut orders = cursor.last_applied_seq;
        if let Some(base) = self.target {
            ticks -= base.tick;
            orders -= base.last_applied_seq;
        }
        (ticks, orders)
    }

    pub(super) fn execute<'a>(
        &self,
        session: &'a mut Session,
        command: Command,
    ) -> Result<Reply<'a>, String> {
        let current = session.delivery_cursor();
        let step = match journal::effect(&command) {
            Effect::PassThrough | Effect::Step(0) => return session.execute(command),
            Effect::Start if current.is_none() => return session.start_recovery(command),
            Effect::Start | Effect::Replace => {
                return Err("recovery requires one delivery on the original plan".into());
            }
            Effect::Order => {
                match command {
                    Command::SetTime { .. } => {
                        return Err("checkpoint does not support set_time".into());
                    }
                    Command::TrackDistance {} => {
                        return Err("checkpoint does not support track_distance".into());
                    }
                    _ => {}
                }
                0
            }
            Effect::Step(ticks) => u64::from(ticks),
        };
        if let Some(cursor) = current {
            let (ticks, orders) = self.pending(cursor);
            // Never clamp a request or journal a prefix of a refused step.
            if ticks >= MAX_PENDING_TICKS
                || orders >= MAX_PENDING_ORDERS
                || step > MAX_PENDING_TICKS - ticks
            {
                return Err(BACKPRESSURE.into());
            }
        }
        session.execute(command)
    }
}
