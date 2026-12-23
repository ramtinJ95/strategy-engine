//! A bounded, opt-in trial journal. Orders apply after movement at their
//! tick. Advancing the clock is a check, not an order: a step may end early.
mod compact;
use crate::{
    Command, Fingerprint, Plan, Reply, Session, Trial,
    fingerprint::{Canonical, Section, VERSION},
    traffic::checkpoint::Checkpoint,
};
use compact::History;
pub(crate) use compact::{Folds, SlotTrace};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de};
use std::collections::BTreeMap;

const FORMAT: u32 = 1;
const MAX_EVENTS: usize = 256;
const MAX_BYTES: usize = 256 << 10;
const MAX_STOPS: usize = 256;
const MAX_TICK: u64 = 11_889; // First completion after the working street's fuel shortage.

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub epoch: u64,
    pub tick: u64,
    pub last_applied_seq: usize,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct Event {
    tick: u64,
    seq: usize,
    command: Command,
}

#[derive(Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct Check {
    cursor: Cursor,
    #[serde(deserialize_with = "sections")]
    sections: BTreeMap<String, String>,
    combined: String,
}

// Reject unknown and duplicate keys before decoding even their values.
fn sections<'de, D: de::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    const NAMES: &[&str] = &[
        "plan",
        "initializer",
        "clock",
        "residents",
        "lanes",
        "supply",
        "production",
        "work",
        "custody",
    ];
    struct Sections;
    impl<'de> de::Visitor<'de> for Sections {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("exactly the nine fingerprint sections")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut sections = BTreeMap::new();
            while let Some(name) = map.next_key::<String>()? {
                if !NAMES.contains(&name.as_str()) || sections.contains_key(&name) {
                    return Err(de::Error::custom("unknown or duplicate journal section"));
                }
                sections.insert(name, map.next_value()?);
            }
            if sections.len() != NAMES.len() {
                return Err(de::Error::custom("missing journal section"));
            }
            Ok(sections)
        }
    }
    d.deserialize_map(Sections)
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Trace {
    format: u32,
    fingerprint_version: u32,
    build: String,
    plan: String,
    initializer: Command,
    count: usize,
    command_bytes: usize,
    #[serde(deserialize_with = "bounded::<_, _, MAX_EVENTS>")]
    events: Vec<Event>,
    #[serde(deserialize_with = "bounded::<_, _, { MAX_EVENTS + MAX_STOPS + 1 }>")]
    checks: Vec<Check>,
    pub(crate) target: Cursor,
    pub(crate) head: String,
}

// Don't reserve based on an untrusted count or decode an extra element.
pub(crate) fn bounded<'de, D, T, const N: usize>(d: D) -> Result<Vec<T>, D::Error>
where
    D: de::Deserializer<'de>,
    T: Deserialize<'de>,
{
    bounded_named::<_, _, N>(d, "journal entries")
}

pub(crate) fn bounded_named<'de, D, T, const N: usize>(
    d: D,
    name: &'static str,
) -> Result<Vec<T>, D::Error>
where
    D: de::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct List<T, const N: usize>(&'static str, std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const N: usize> de::Visitor<'de> for List<T, N> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(f, "at most {N} {}", self.0)
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut rows = Vec::new();
            while rows.len() < N {
                let Some(row) = seq.next_element()? else {
                    return Ok(rows);
                };
                rows.push(row);
            }
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_length(N + 1, &self));
            }
            Ok(rows)
        }
    }
    d.deserialize_seq(List::<T, N>(name, std::marker::PhantomData))
}

#[derive(Serialize)]
pub struct Comparison {
    pub target: Cursor,
    pub checked: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<Cursor>,
    pub fingerprint: Fingerprint,
}

pub(crate) struct Recorder {
    build: String,
    trace: Option<Trace>,
    stopped: Option<&'static str>,
    // Standalone --journal still freezes a replayable prefix at its limits.
    slot: Option<History>,
}

pub(crate) enum Effect {
    Start,
    Step(u32),
    Order,
    Replace,
    PassThrough,
}

// Keep recovery admission and recording exhaustive over the same commands.
pub(crate) fn effect(cmd: &Command) -> Effect {
    use Command::*;
    match cmd {
        // Recorded sessions refuse this temporary overlay in execute_recorded.
        RoadClosure { .. } | GateClosure { .. } => Effect::PassThrough,
        Convoy { .. }
        | Restock { .. }
        | Reorder { .. }
        | Reassign { .. }
        | SetTime { .. }
        | SetDayLength { .. }
        | Hold { .. }
        | SetWeather { .. }
        | TrackDistance {} => Effect::Order,
        Traffic { .. } | Supply { .. } => Effect::Start,
        Step { ticks } | StepCensus { ticks } => Effect::Step(*ticks),
        // Replace or clear the trial.
        Generate { .. }
        | Vary { .. }
        | Map { .. }
        | Relief { .. }
        | Hydrology { .. }
        | Paint { .. }
        | Terrain { .. }
        | MoveStairs { .. }
        | Road { .. }
        | NativeRoad { .. }
        | Wall { .. }
        | FitOpening { .. }
        | Break { .. }
        | Site { .. }
        | Remove { .. }
        | Reset {}
        | Travel { .. }
        | ClearMotion {} => Effect::Replace,
        // Observations.
        Inspect {}
        | Route { .. }
        | CandidateRoute { .. }
        | CandidateImpact { .. }
        | Preview {}
        | Surface { .. }
        | Water { .. }
        | CalmReach { .. }
        | Sweep { .. }
        | Shelter { .. }
        | RainSample { .. }
        | Doorway { .. }
        | SupplyPlan {}
        | CustodyTrace { .. }
        | Census {}
        | LaneDistance {}
        | SurfaceDistance {}
        | Resident { .. }
        | Pose { .. }
        | Forecast { .. }
        | Capture { .. }
        | Pick { .. }
        | Fingerprint {} => Effect::PassThrough,
    }
}

fn order(cmd: &Command) -> bool {
    matches!(effect(cmd), Effect::Order)
}

// These are valid trial orders, but their effects aren't in the snapshot.
pub(crate) fn replay_only(cmd: &Command) -> Option<&'static str> {
    match cmd {
        Command::TrackDistance {} => Some("checkpoint does not support track_distance"),
        Command::Reassign { .. } => Some("checkpoint does not support reassign"),
        Command::SetTime { .. } => Some("checkpoint does not support set_time"),
        Command::SetDayLength { .. } => Some("checkpoint does not support set_day_length"),
        Command::Hold { .. } => Some("checkpoint does not support hold"),
        Command::SetWeather { .. } => Some("checkpoint does not support set_weather"),
        _ => None,
    }
}

fn start(cmd: &Command) -> bool {
    matches!(effect(cmd), Effect::Start)
}

// Count compact, typed command bytes without building a potentially oversized buffer.
fn size(cmd: &Command) -> usize {
    #[derive(Default)]
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter::default();
    serde_json::to_writer(&mut counter, cmd).expect("serializable trial command");
    counter.0
}

enum Pending {
    Start(u64),
    Order(usize),
    Clock,
}

impl Recorder {
    fn export(recorder: Option<&mut Self>) -> Result<&Trace, String> {
        let recorder = recorder.ok_or("no recorded delivery")?;
        if recorder.slot.as_ref().is_some_and(|s| s.retired) {
            return Err("full journal unavailable; save with checkpoint:true".into());
        }
        let trace = recorder.trace.as_mut().ok_or("no recorded delivery")?;
        trace.head = trace.digest();
        Ok(trace)
    }

    fn prepare(
        &mut self,
        cmd: &Command,
        trial: Option<&Trial>,
        world: &crate::World,
    ) -> Result<Option<Pending>, String> {
        if start(cmd) {
            let previous = self.trace.as_ref().map_or(0, |r| r.target.epoch);
            let epoch = previous.checked_add(1).ok_or("journal epoch exhausted")?;
            if size(cmd) > MAX_BYTES {
                return Err("journal initializer exceeds 256 KiB".into());
            }
            return Ok(Some(Pending::Start(epoch)));
        }
        let (Some(trace), Some(Trial::Traffic(t))) = (&self.trace, trial) else {
            return Ok(None);
        };
        if self.stopped.is_some() {
            return Ok(None);
        }
        // A replay-only recording must take the same preflight (including
        // the finish-at-the-limit probe) as a standalone journal.
        let compact = self
            .slot
            .as_ref()
            .is_some_and(|s| s.supports_checkpoint(world).is_ok());
        let reason = match cmd {
            _ if order(cmd) => {
                let bytes = size(cmd);
                // The crossing order itself may be the first unsupported one.
                // With no replay left, refuse it before changing the trial.
                let unsupported = replay_only(cmd);
                if let Some(reason) = unsupported
                    && self.slot.as_ref().is_some_and(|s| s.retired)
                {
                    return Err(reason.into());
                }
                if compact && unsupported.is_none() {
                    if bytes > MAX_BYTES {
                        return Err("journal order exceeds 256 KiB".into());
                    }
                    if trace.target.last_applied_seq == usize::MAX {
                        return Err("journal sequence exhausted".into());
                    }
                    return Ok(Some(Pending::Order(bytes)));
                }
                if trace.count >= MAX_EVENTS {
                    "256 orders"
                } else if bytes > MAX_BYTES - trace.command_bytes {
                    "256 KiB of orders"
                } else {
                    return Ok(Some(Pending::Order(bytes)));
                }
            }
            Command::Step { ticks } | Command::StepCensus { ticks }
                if (1..=3600).contains(ticks) && t.moving() =>
            {
                if compact {
                    if t.tick > compact::LAST_TICK - u64::from(*ticks) {
                        return Err("journal clock exhausted".into());
                    }
                    return Ok(Some(Pending::Clock));
                }
                if trace.checks.len() - trace.count > MAX_STOPS {
                    "256 clock stops"
                } else if t.tick + u64::from(*ticks) > MAX_TICK {
                    // A request past the bound may finish *at* it. Probe
                    // only this crossing, without partially advancing live.
                    let mut probe = t.clone();
                    probe.advance((MAX_TICK - t.tick) as u32)?;
                    if !probe.moving() {
                        return Ok(Some(Pending::Clock));
                    }
                    "11889 ticks"
                } else {
                    return Ok(Some(Pending::Clock));
                }
            }
            _ => return Ok(None),
        };
        self.stopped = Some(reason);
        Err(format!("recording stopped: {reason}; command not applied"))
    }

    fn commit(
        &mut self,
        pending: Pending,
        command: Command,
        t: &crate::Traffic,
        world: &crate::World,
    ) {
        if !matches!(pending, Pending::Start(_))
            && let Some(history) = &mut self.slot
            && history.advance(self.trace.as_mut().unwrap(), &pending, &command, t.tick)
        {
            return;
        }
        let fp = t.fingerprint(world);
        if let Pending::Start(epoch) = pending {
            if let Some(history) = &mut self.slot {
                history.start(t, &fp.sections["plan"]);
            }
            self.stopped = None;
            self.trace = Some(Trace {
                format: FORMAT,
                fingerprint_version: VERSION,
                build: self.build.clone(),
                plan: fp.sections["plan"].clone(),
                initializer: command,
                count: 0,
                command_bytes: 0,
                events: Vec::new(),
                checks: Vec::new(),
                target: Cursor {
                    epoch,
                    tick: 0,
                    last_applied_seq: 0,
                },
                head: String::new(),
            });
        } else if let Pending::Order(bytes) = pending {
            let trace = self.trace.as_mut().unwrap();
            trace.count += 1;
            trace.command_bytes += bytes;
            trace.target.last_applied_seq = trace.count;
            trace.events.push(Event {
                tick: fp.tick,
                seq: trace.count,
                command,
            });
        }
        let trace = self.trace.as_mut().unwrap();
        trace.target.tick = fp.tick;
        // The last committed check is also the next order's before check.
        trace.checks.push(Check::new(trace.target, fp));
    }
}

impl Check {
    fn new(cursor: Cursor, fp: Fingerprint) -> Self {
        Self {
            cursor,
            sections: fp
                .sections
                .into_iter()
                .map(|(k, v)| (k.into(), v))
                .collect(),
            combined: fp.combined,
        }
    }
}

impl Session {
    /// Each accepted traffic or supply start begins a new recording epoch.
    pub fn recording() -> std::io::Result<Self> {
        let mut session = Self::default();
        session.record(Section::build()?, None);
        Ok(session)
    }

    pub(crate) fn record(&mut self, build: String, layout: Option<String>) {
        self.recorder = Some(Box::new(Recorder {
            build,
            trace: None,
            stopped: None,
            slot: layout.map(History::new),
        }));
    }

    // Export deliberately allows a frozen prefix. A manual save must name
    // the current trial, including every accepted daylight change.
    pub(crate) fn save_trace(
        &mut self,
        build: &str,
        layout: &str,
        checkpoint: bool,
    ) -> Result<compact::Save, String> {
        if checkpoint && self.motion().is_some() {
            return Err("checkpoint does not support solo travel".into());
        }
        let Some(Trial::Traffic(t)) = &self.trial else {
            return Err("no current delivery".into());
        };
        if let Some(reason) = self.journal_stop() {
            return Err(format!("cannot save stopped recording: {reason}"));
        }
        if checkpoint {
            let recorder = self.recorder.as_ref().ok_or("no recorded delivery")?;
            return recorder.checkpoint(t, &self.world, build, layout);
        }
        let trace = Recorder::export(self.recorder.as_deref_mut())?;
        trace.validate(build, layout)?;
        trace
            .checks
            .last()
            .expect("validated trace")
            .compare(&t.fingerprint(&self.world))?;
        Ok(compact::Save {
            bytes: serde_json::to_vec(trace).map_err(|e| e.to_string())?,
            head: trace.head.clone(),
            target: trace.target,
            checkpoint: None,
        })
    }

    // Called only at the commit point, after validation. A later edit must
    // not obscure the reason a prefix was already frozen.
    pub(super) fn end_trial(&mut self) {
        self.trial = None;
        if let Some(recorder) = &mut self.recorder
            && recorder.trace.is_some()
        {
            recorder.stopped.get_or_insert("recorded trial ended");
        }
    }

    pub(super) fn execute_recorded(&mut self, command: Command) -> Result<Reply<'_>, String> {
        match command {
            Command::RoadClosure { .. } => {
                return Err("road_closure unsupported in recorded sessions".into());
            }
            Command::GateClosure { .. } => {
                return Err("gate_closure unsupported in recorded sessions".into());
            }
            _ => {}
        }
        let recorder = self.recorder.as_mut().unwrap();
        let Some(pending) = recorder.prepare(&command, self.trial.as_ref(), &self.world)? else {
            return self.apply(command);
        };
        // Do not publish even a sequence number until the normal rules accept.
        let reply = self.apply(command.clone())?;
        let owned = match reply {
            Reply::Census(c) => Some(Reply::Census(c)),
            Reply::SurfaceDistance(d) => Some(Reply::SurfaceDistance(d)),
            Reply::Reassigned(r) => Some(Reply::Reassigned(r)),
            Reply::Applied => Some(Reply::Applied),
            Reply::Opening { id } => Some(Reply::Opening { id }),
            Reply::Traffic(_) => None,
            _ => unreachable!(),
        };
        let Some(Trial::Traffic(t)) = &self.trial else {
            unreachable!()
        };
        self.recorder
            .as_mut()
            .unwrap()
            .commit(pending, command, t, &self.world);
        Ok(owned.unwrap_or(Reply::Traffic(t)))
    }

    pub(crate) fn delivery_cursor(&self) -> Option<Cursor> {
        Some(self.recorder.as_ref()?.trace.as_ref()?.target)
    }

    pub(crate) fn require_recovery_plan(&self) -> Result<(), &'static str> {
        self.recorder
            .as_ref()
            .and_then(|r| r.slot.as_ref())
            .expect("recorded slot")
            .supports_checkpoint(&self.world)
    }

    // The recovery writer needs the initializer, first check and folds,
    // never a replay archive. Start in the same mode as a reopened base
    // so even the first single-tick command needs no fingerprint allocation.
    pub(crate) fn start_recovery(&mut self, command: Command) -> Result<Reply<'_>, String> {
        debug_assert!(start(&command));
        self.execute(command)?;
        let history = self.recorder.as_mut().unwrap().slot.as_mut().unwrap();
        history.retired = true;
        Ok(Reply::Traffic(self.traffic().unwrap()))
    }

    /// An exported trace is only a frozen prefix while this is set.
    pub fn journal_stop(&self) -> Option<&'static str> {
        self.recorder.as_ref()?.stopped
    }

    pub fn export_journal(&mut self) -> Result<&Trace, String> {
        Recorder::export(self.recorder.as_deref_mut())
    }
}

impl Trace {
    fn checkpoint_order(&self, command: &Command) -> Result<(), &'static str> {
        match command {
            Command::Reorder { .. } | Command::Restock { .. }
                if matches!(self.initializer, Command::Supply { .. }) =>
            {
                Ok(())
            }
            Command::Convoy { .. } => Ok(()),
            _ => Err(replay_only(command).unwrap_or("unsupported walking checkpoint order")),
        }
    }

    // Check eligibility before capturing or decoding any walker state.
    pub(crate) fn require_checkpoint(&self) -> Result<(), &'static str> {
        for event in &self.events {
            self.checkpoint_order(&event.command)?;
        }
        if !start(&self.initializer) {
            return Err("unsupported checkpoint initializer");
        }
        if let Command::Supply { plan } = &self.initializer
            && !plan.needs.is_empty()
        {
            return Err(compact::NEEDS);
        }
        Ok(())
    }

    fn digest(&self) -> String {
        let mut h = Section::new("journal");
        self.format.feed(&mut h);
        self.fingerprint_version.feed(&mut h);
        self.build.feed(&mut h);
        self.plan.feed(&mut h);
        h.blob(&serde_json::to_vec(&self.initializer).unwrap());
        self.count.feed(&mut h);
        self.command_bytes.feed(&mut h);
        for event in &self.events {
            h.blob(&serde_json::to_vec(event).unwrap());
        }
        // Each combined digest binds all section names and full digests.
        // Compare the individual sections too, for a precise first difference.
        self.checks.len().feed(&mut h);
        for check in &self.checks {
            check.cursor.feed(&mut h);
            check.combined.feed(&mut h);
        }
        self.target.feed(&mut h);
        h.finish()
    }

    fn validate(&self, build: &str, plan: &str) -> Result<(), String> {
        if self.format != FORMAT || self.fingerprint_version != VERSION {
            return Err("unsupported journal or fingerprint version".into());
        }
        if self.build != build {
            return Err("journal build mismatch".into());
        }
        if self.plan != plan {
            return Err(format!(
                "journal plan mismatch: expected {}, actual {plan}",
                self.plan
            ));
        }
        if !start(&self.initializer) || size(&self.initializer) > MAX_BYTES {
            return Err("expected a traffic or supply initializer up to 256 KiB".into());
        }
        let mut bytes = 0;
        for (i, event) in self.events.iter().enumerate() {
            if event.seq != i + 1 {
                return Err(format!(
                    "journal sequence: expected {}, actual {}",
                    i + 1,
                    event.seq
                ));
            }
            if !order(&event.command) {
                return Err(format!("unsupported journal order at seq {}", event.seq));
            }
            bytes += size(&event.command);
        }
        if self.count != self.events.len()
            || self.count > MAX_EVENTS
            || self.command_bytes != bytes
            || bytes > MAX_BYTES
        {
            return Err("journal event count or command length mismatch".into());
        }
        let mut cursor = Cursor {
            epoch: self.target.epoch,
            tick: 0,
            last_applied_seq: 0,
        };
        if cursor.epoch == 0 || self.checks.first().is_none_or(|c| c.cursor != cursor) {
            return Err("invalid journal start cursor".into());
        }
        let mut stops = 0;
        for check in &self.checks[1..] {
            let next = check.cursor;
            if next.tick == cursor.tick {
                let seq = cursor.last_applied_seq + 1;
                if self
                    .events
                    .get(seq - 1)
                    .is_none_or(|e| e.tick != cursor.tick)
                {
                    return Err(format!(
                        "missing or mistimed order at tick {} seq {seq}",
                        cursor.tick
                    ));
                }
                cursor.last_applied_seq = seq;
            } else {
                stops += 1;
                if next.tick < cursor.tick
                    || next.tick > cursor.tick + 3600
                    || next.tick > MAX_TICK
                    || stops > MAX_STOPS
                {
                    return Err(format!(
                        "invalid journal clock {} -> {}",
                        cursor.tick, next.tick
                    ));
                }
                cursor.tick = next.tick;
            }
            if cursor != next {
                return Err(format!(
                    "invalid journal check cursor {next:?}, expected {cursor:?}"
                ));
            }
        }
        if cursor.last_applied_seq != self.events.len() {
            return Err(format!("unconsumed journal events after {cursor:?}"));
        }
        if cursor != self.target {
            return Err(format!(
                "journal target mismatch: expected {:?}, actual {cursor:?}",
                self.target
            ));
        }
        let actual = self.digest();
        if self.head != actual {
            return Err(format!(
                "journal head mismatch: expected {}, actual {actual}",
                self.head
            ));
        }
        Ok(())
    }
}

crate::fingerprint::record!(Cursor: epoch, tick, last_applied_seq);

impl Check {
    fn compare(&self, actual: &Fingerprint) -> Result<(), String> {
        let cursor = self.cursor;
        let mismatch = |name: &str, expected: &str, got: &str| {
            format!(
                "tick {} seq {} {name}: expected {expected}, actual {got}",
                cursor.tick, cursor.last_applied_seq
            )
        };
        if actual.tick != cursor.tick {
            return Err(mismatch(
                "early terminal",
                &cursor.tick.to_string(),
                &actual.tick.to_string(),
            ));
        }
        for (&name, digest) in &actual.sections {
            let expected = self.sections.get(name).map_or("missing", String::as_str);
            if expected != digest {
                return Err(mismatch(name, expected, digest));
            }
        }
        if self.sections.len() != actual.sections.len() {
            return Err(format!("extra journal sections at {cursor:?}"));
        }
        if self.combined != actual.combined {
            return Err(mismatch("combined", &self.combined, &actual.combined));
        }
        Ok(())
    }
}

/// Dropping this without publishing cancels the switch. No live state has
/// changed; the exclusive borrow covers both replay and publication.
#[must_use]
pub struct Restore<'a> {
    live: &'a mut Session,
    candidate: Session,
    report: Comparison,
}

impl Restore<'_> {
    /// Headless time is manual. Stay paused until an explicit step.
    pub fn publish(self) -> Comparison {
        *self.live = self.candidate;
        self.report
    }
}

impl Session {
    /// Verify a trace against this layout, not against the live trial's clock.
    /// No candidate state escapes the comparison.
    pub fn replay_journal(&self, trace: Trace) -> Result<Comparison, String> {
        let build = &self.recorder.as_ref().ok_or("journal mode required")?.build;
        trace.validate(build, &Section::plan(&self.world).finish())?;
        let mut candidate = Self {
            world: self.world.clone(),
            ..Self::default()
        };
        trace.verify(&mut candidate)
    }

    /// Verify the separately saved, resolved plan before assembling geometry.
    /// A prepared switch cannot land over an intervening edit or step:
    ///
    /// ```compile_fail,E0499
    /// use strategy_engine::{Command, Plan, Session, journal::Trace};
    /// fn race(live: &mut Session, plan: Plan, trace: Trace) {
    ///     let ready = live.prepare_restore(plan, trace).unwrap();
    ///     live.execute(Command::Reset {}).unwrap();
    ///     ready.publish();
    /// }
    /// ```
    pub fn prepare_restore(&mut self, plan: Plan, trace: Trace) -> Result<Restore<'_>, String> {
        self.prepare_delivery(plan, trace, None)
    }

    pub(crate) fn prepare_delivery(
        &mut self,
        plan: Plan,
        trace: impl Into<SlotTrace>,
        checkpoint: Option<Checkpoint>,
    ) -> Result<Restore<'_>, String> {
        let recorder = self.recorder.as_ref().ok_or("journal mode required")?;
        let build = &recorder.build;
        if plan.sites.len() + plan.roads.len() + plan.spans.len() > 1024
            || plan.roads.values().map(|r| r.len()).sum::<usize>() > 4096
        {
            return Err("restore plan exceeds collection limits".into());
        }
        let (trace, folded) = trace
            .into()
            .validated(build, &Section::resolved_plan(&plan).finish())?;
        let mut candidate = Session::default();
        candidate.execute(Command::Map { plan })?;
        let recording_slot = recorder.slot.is_some();
        let (report, slot) = match checkpoint {
            Some(checkpoint) => {
                let (report, history) =
                    trace.resume_checkpoint(&mut candidate, checkpoint, folded)?;
                (report, recording_slot.then_some(history))
            }
            None if folded.is_some() => return Err("missing compact checkpoint".into()),
            None => {
                let report = trace.verify(&mut candidate)?;
                let slot = recording_slot
                    .then(|| History::restore(candidate.traffic().unwrap(), &trace, None))
                    .transpose()?;
                (report, slot)
            }
        };
        candidate.recorder = Some(Box::new(Recorder {
            build: build.clone(),
            trace: Some(trace),
            stopped: None,
            slot,
        }));
        Ok(Restore {
            live: self,
            candidate,
            report,
        })
    }
}

impl Trace {
    fn resume_checkpoint(
        &self,
        candidate: &mut Session,
        mut checkpoint: Checkpoint,
        folded: Option<Folds>,
    ) -> Result<(Comparison, History), String> {
        self.require_checkpoint()?;
        candidate.execute(self.initializer.clone())?;
        let Some(Trial::Traffic(t)) = &mut candidate.trial else {
            unreachable!()
        };
        self.checks[0].compare(&t.fingerprint(&candidate.world))?;
        if folded.is_none() {
            checkpoint.validate_legacy(
                &self.initializer,
                self.events
                    .iter()
                    .any(|e| matches!(e.command, Command::Convoy { .. })),
            )?;
        }
        let history = History::restore(t, self, folded)?;
        history.supports_checkpoint(&candidate.world)?;
        checkpoint.apply(t, &candidate.world, self.target, &history.folds)?;
        let fingerprint = t.fingerprint(&candidate.world);
        self.checks
            .last()
            .expect("validated target")
            .compare(&fingerprint)?;
        Ok((
            Comparison {
                target: self.target,
                checked: 2,
                checkpoint: Some(self.target),
                fingerprint,
            },
            history,
        ))
    }

    fn verify(&self, candidate: &mut Session) -> Result<Comparison, String> {
        let mut events = self.events.iter().map(|event| event.command.clone());
        let mut command = self.initializer.clone();
        let (mut check, rest) = self.checks.split_first().expect("validated start cursor");
        let mut checks = rest.iter();
        loop {
            candidate
                .execute(command)
                .map_err(|e| format!("replay at {:?}: {e}", check.cursor))?;
            let fingerprint = candidate.traffic().unwrap().fingerprint(&candidate.world);
            check.compare(&fingerprint)?;
            let Some(next) = checks.next() else {
                return Ok(Comparison {
                    target: check.cursor,
                    checked: self.checks.len(),
                    checkpoint: None,
                    fingerprint,
                });
            };
            let delta = next.cursor.tick - check.cursor.tick;
            check = next;
            command = if delta == 0 {
                events.next().ok_or("missing journal event")?
            } else {
                Command::Step {
                    ticks: delta as u32,
                }
            };
        }
    }
}

#[cfg(test)]
#[test]
fn journal_rejects_an_early_terminal_even_with_a_matching_head() {
    let mut live = Session::recording().unwrap();
    for line in include_str!("../scenes/production.jsonl").lines() {
        live.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    for _ in 0..4 {
        live.execute(Command::Step { ticks: 3600 }).unwrap();
    }
    let bytes = serde_json::to_vec(live.export_journal().unwrap()).unwrap();
    let mut trace: Trace = serde_json::from_slice(&bytes).unwrap();
    let tick = trace.target.tick;
    assert!(!live.traffic().unwrap().moving());
    let last = trace.checks.last_mut().unwrap();
    last.cursor.tick += 1;
    trace.target = last.cursor;
    trace.head = trace.digest();
    let Err(reason) = live.replay_journal(trace) else {
        panic!("accepted early terminal")
    };
    assert!(
        reason.contains(&format!(
            "early terminal: expected {}, actual {tick}",
            tick + 1
        )),
        "{reason}"
    );
    assert_eq!(live.traffic().unwrap().tick, tick);
}

#[cfg(test)]
#[test]
fn restore_validates_the_last_command_and_target_even_with_a_matching_head() {
    let start = || {
        let mut s = Session::recording().unwrap();
        for line in include_str!("../scenes/production.jsonl").lines() {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        let hold = r#"{"op":"convoy","lane":0,"action":"hold"}"#;
        s.execute(Command::Step { ticks: 29 }).unwrap();
        s.execute(serde_json::from_str(hold).unwrap()).unwrap();
        s
    };
    let (mut live, mut control) = (start(), start());
    let plan: Plan = serde_json::from_value(serde_json::json!(live.world)).unwrap();
    let saved = |s: &mut Session| serde_json::to_vec(s.export_journal().unwrap()).unwrap();
    let bytes = saved(&mut live);
    let send = |s: &mut Session, c| serde_json::to_vec(&s.execute(c).unwrap()).unwrap();
    for reason in ["unknown lane 9", "target mismatch"] {
        let mut bad: Trace = serde_json::from_slice(&bytes).unwrap();
        if reason == "target mismatch" {
            bad.target.last_applied_seq = 0;
        } else if let Command::Convoy { lane, .. } = &mut bad.events[0].command {
            *lane = 9;
        }
        bad.head = bad.digest();
        let Err(error) = live.prepare_restore(plan.clone(), bad) else {
            panic!("accepted {reason}")
        };
        assert!(error.contains(reason), "{error}");
        assert_eq!(saved(&mut live), saved(&mut control));
        for cmd in [
            Command::Reorder {
                request: 0,
                units: 1,
            },
            Command::Step { ticks: 1 },
            Command::Fingerprint {},
        ] {
            assert_eq!(send(&mut live, cmd.clone()), send(&mut control, cmd));
        }
        assert_eq!(saved(&mut live), saved(&mut control));
    }
    // The following start must not wrap or overwrite a restored epoch.
    let mut last: Trace = serde_json::from_slice(&bytes).unwrap();
    last.target.epoch = u64::MAX;
    for check in &mut last.checks {
        check.cursor.epoch = u64::MAX;
    }
    last.head = last.digest();
    let restart = last.initializer.clone();
    live.prepare_restore(plan, last).unwrap().publish();
    assert_eq!(
        live.execute(restart).unwrap_err(),
        "journal epoch exhausted"
    );
    assert_eq!(live.traffic().unwrap().tick, 29);
}
