//! Manual recording keeps the replayable journal until it would overflow.
//! Recovery and loaded bases skip the prefix. Only save barriers snapshot.
use super::*;
use crate::{
    Traffic, World,
    traffic::{MAX_BINS, MAX_FLOWS},
};

const COMPACT: u32 = 2;
pub(super) const NEEDS: &str = "checkpoint does not support needs";
// Leave room for the longest worker finish time, which also dominates
// preparation, release spacing and the maximum station duration.
pub(super) const LAST_TICK: u64 = u64::MAX - u32::MAX as u64 * u16::MAX as u64;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Folds {
    #[serde(deserialize_with = "requests")]
    pub(crate) reordered: Vec<u32>,
    #[serde(deserialize_with = "bins")]
    pub(crate) restocked: Vec<u128>,
}

fn requests<'de, D: de::Deserializer<'de>>(d: D) -> Result<Vec<u32>, D::Error> {
    bounded_named::<_, _, MAX_FLOWS>(d, "reordered requests")
}

fn bins<'de, D: de::Deserializer<'de>>(d: D) -> Result<Vec<u128>, D::Error> {
    bounded_named::<_, _, MAX_BINS>(d, "restocked bins")
}

impl Folds {
    pub(crate) fn new(t: &Traffic) -> Self {
        t.supply.as_ref().map_or_else(Self::default, |b| Self {
            reordered: vec![0; b.requests.len()],
            restocked: vec![0; b.stock.len()],
        })
    }

    fn validate(&self, seq: usize) -> Result<(), String> {
        // Each external input consumes a distinct sequence number and
        // supplies at most u32::MAX units. This also bounds signed balances.
        let mut left = seq as u128;
        for units in self
            .reordered
            .iter()
            .map(|&n| u128::from(n))
            .chain(self.restocked.iter().copied())
        {
            left = left
                .checked_sub(units.div_ceil(u128::from(u32::MAX)))
                .ok_or("checkpoint folds exceed order count")?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct History {
    // A trial can start after a layout or daylight edit. Its initial
    // fingerprint must still match the immutable scenario manifest.
    layout: String,
    pub(super) folds: Folds,
    pub(super) retired: bool,
    unsupported: Option<&'static str>,
}

impl History {
    pub(super) fn new(layout: String) -> Self {
        Self {
            layout,
            ..Self::default()
        }
    }

    pub(super) fn start(&mut self, t: &Traffic, plan: &str) {
        self.folds = Folds::new(t);
        self.retired = false;
        let needs = t.supply.as_ref().is_some_and(|b| !b.needs.is_empty());
        self.unsupported = (self.layout != plan)
            .then_some("journal plan mismatch")
            .or(needs.then_some(NEEDS));
    }

    pub(super) fn restore(
        t: &Traffic,
        trace: &Trace,
        folded: Option<Folds>,
    ) -> Result<Self, String> {
        if let Some(folds) = folded {
            return Ok(Self {
                layout: trace.plan.clone(),
                folds,
                retired: true,
                unsupported: None,
            });
        }
        // Only legacy saves carry orders. Resolve against the immutable
        // compiler order, never against remaining inventory.
        let mut history = Self::new(trace.plan.clone());
        history.folds = Folds::new(t);
        history.unsupported = trace.require_checkpoint().err();
        for event in &trace.events {
            match &event.command {
                Command::Reorder { request, units } => {
                    let sum = history
                        .folds
                        .reordered
                        .get_mut(*request)
                        .ok_or("unknown request")?;
                    if *units == 0 {
                        return Err("reorder needs positive units".into());
                    }
                    *sum = sum.checked_add(*units).ok_or("too many units requested")?;
                }
                Command::Restock { stock } => {
                    if stock.units == 0 {
                        return Err("unsupported supply checkpoint order".into());
                    }
                    let bin = t
                        .supply
                        .as_ref()
                        .and_then(|b| {
                            b.stock
                                .iter()
                                .position(|s| s.site == stock.site && s.good == stock.good)
                        })
                        .ok_or("unknown checkpoint bin")?;
                    history.folds.restocked[bin] += u128::from(stock.units);
                }
                _ => {}
            }
        }
        Ok(history)
    }

    // A snapshot restores traffic, not the environment's advancing phase.
    pub(super) fn supports_checkpoint(&self, world: &World) -> Result<(), &'static str> {
        if world.environment.progresses() {
            return Err("checkpoint does not support progression");
        }
        self.unsupported.map_or(Ok(()), Err)
    }

    // Only called after acceptance. A refused order never retires history.
    pub(super) fn advance(
        &mut self,
        trace: &mut Trace,
        pending: &Pending,
        cmd: &Command,
        tick: u64,
    ) -> bool {
        if self.unsupported.is_none() && matches!(pending, Pending::Order(_)) {
            self.unsupported = trace.checkpoint_order(cmd).err();
        }
        if !self.retired {
            let exceeds = match pending {
                Pending::Order(n) => {
                    trace.count == MAX_EVENTS || *n > MAX_BYTES - trace.command_bytes
                }
                Pending::Clock => tick > MAX_TICK || trace.checks.len() - trace.count > MAX_STOPS,
                Pending::Start(_) => unreachable!(),
            };
            if !exceeds {
                return false;
            }
            self.retired = true;
            trace.events.clear();
            trace.checks.truncate(1);
        }
        trace.target.tick = tick;
        trace.target.last_applied_seq += usize::from(matches!(pending, Pending::Order(_)));
        true
    }
}

pub(crate) struct Save {
    pub bytes: Vec<u8>,
    pub head: String,
    pub target: Cursor,
    pub checkpoint: Option<Checkpoint>,
}

impl Recorder {
    // Successful reorders already fit the demand's u32; even usize::MAX
    // restocks of u32::MAX each fit a u128.
    pub(crate) fn folds_mut(&mut self) -> Option<&mut Folds> {
        self.slot.as_mut().map(|s| &mut s.folds)
    }

    pub(super) fn checkpoint(
        &self,
        t: &Traffic,
        world: &World,
        build: &str,
        plan: &str,
    ) -> Result<Save, String> {
        let trace = self.trace.as_ref().ok_or("no recorded delivery")?;
        let history = self.slot.as_ref().expect("recorded slot");
        history.supports_checkpoint(world)?;
        if trace.build != build {
            return Err("journal build mismatch".into());
        }
        if trace.plan != plan {
            return Err("journal plan mismatch".into());
        }
        let fp = t.fingerprint(world);
        if fp.tick != trace.target.tick || fp.sections["plan"] != plan {
            return Err("checkpoint target mismatch".into());
        }
        let mut journal = Compact {
            format: COMPACT,
            fingerprint_version: VERSION,
            build: trace.build.clone(),
            plan: trace.plan.clone(),
            initializer: trace.initializer.clone(),
            initial: trace.checks[0].clone(),
            folds: history.folds.clone(),
            base: Check::new(trace.target, fp),
            target: trace.target,
            head: String::new(),
        };
        journal.head = journal.digest();
        Ok(Save {
            bytes: serde_json::to_vec(&journal).map_err(|e| e.to_string())?,
            head: journal.head,
            target: trace.target,
            checkpoint: Some(Checkpoint::capture(t, trace.target)),
        })
    }
}

// No tail in this version of the reader. Even a null or empty tail is
// an unknown field, not permission to silently ignore later commands.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Compact {
    format: u32,
    fingerprint_version: u32,
    build: String,
    plan: String,
    initializer: Command,
    initial: Check,
    folds: Folds,
    base: Check,
    target: Cursor,
    head: String,
}

impl Compact {
    // Hash the canonical typed record with its head cleared. The slot seal
    // separately binds every stored byte of both blobs, including the head.
    fn digest(&self) -> String {
        debug_assert!(self.head.is_empty());
        let mut h = Section::new("journal-base");
        h.blob(&serde_json::to_vec(self).unwrap());
        h.finish()
    }

    fn validate(mut self, build: &str, plan: &str) -> Result<(Trace, Option<Folds>), String> {
        if self.format != COMPACT || self.fingerprint_version != VERSION {
            return Err("unsupported journal or fingerprint version".into());
        }
        if self.build != build {
            return Err("journal build mismatch".into());
        }
        if self.plan != plan {
            return Err("journal plan mismatch".into());
        }
        if !start(&self.initializer) || size(&self.initializer) > MAX_BYTES {
            return Err("expected a traffic or supply initializer up to 256 KiB".into());
        }
        let start = Cursor {
            epoch: self.target.epoch,
            tick: 0,
            last_applied_seq: 0,
        };
        if start.epoch == 0
            || self.initial.cursor != start
            || self.base.cursor != self.target
            || self.target.tick > LAST_TICK
        {
            return Err("invalid compact journal cursor".into());
        }
        self.folds.validate(self.target.last_applied_seq)?;
        let expected = std::mem::take(&mut self.head);
        let actual = self.digest();
        if expected != actual {
            return Err(format!(
                "journal head mismatch: expected {expected}, actual {actual}"
            ));
        }
        Ok((
            Trace {
                format: self.format,
                fingerprint_version: self.fingerprint_version,
                build: self.build,
                plan: self.plan,
                initializer: self.initializer,
                count: 0,
                command_bytes: 0,
                events: Vec::new(),
                checks: vec![self.initial, self.base],
                target: self.target,
                head: expected,
            },
            Some(self.folds),
        ))
    }
}

pub(crate) enum SlotTrace {
    Full(Trace),
    Base(Compact),
}

impl From<Trace> for SlotTrace {
    fn from(trace: Trace) -> Self {
        Self::Full(trace)
    }
}

impl SlotTrace {
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Header {
            format: u32,
        }
        guard::check(bytes)?;
        let header: Header = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if header.format == COMPACT {
            serde_json::from_slice(bytes)
                .map(Self::Base)
                .map_err(|e| e.to_string())
        } else {
            serde_json::from_slice(bytes)
                .map(Self::Full)
                .map_err(|e| e.to_string())
        }
    }

    pub(crate) fn head(&self) -> &str {
        match self {
            Self::Full(t) => &t.head,
            Self::Base(t) => &t.head,
        }
    }

    pub(crate) fn require_checkpoint(&self) -> Result<(), &'static str> {
        match self {
            Self::Full(t) => t.require_checkpoint(),
            Self::Base(_) => Ok(()),
        }
    }

    pub(super) fn validated(
        self,
        build: &str,
        plan: &str,
    ) -> Result<(Trace, Option<Folds>), String> {
        match self {
            Self::Full(t) => {
                t.validate(build, plan)?;
                Ok((t, None))
            }
            Self::Base(t) => t.validate(build, plan),
        }
    }
}

mod guard;
#[cfg(test)]
mod tests;
