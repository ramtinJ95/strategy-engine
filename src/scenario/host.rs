//! The `--scenario` stream: scenario requests beside resident commands, and
//! the rules that hold between them.
use super::{Candidate, Scenario, recovery};
use crate::regions;
use serde::Deserialize;
use std::io::Write;

/// The operations a scenario stream answers itself. Everything else is a
/// resident command for the open scenario.
const OPS: [&str; 7] = [
    "describe_scenario",
    "open_scenario",
    "region",
    "save_slot",
    "open_slot",
    "recovery_status",
    "flush_recovery",
];
/// Requests that touch recovery are held to its request limit.
const RECOVERY_OPS: [&str; 3] = ["open_scenario", "flush_recovery", "recovery_status"];

#[derive(Deserialize)]
struct Operation {
    op: String,
}

#[derive(schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryMode {
    Create,
    Resume,
}

// Missing means no opt-in. A null, object, or misspelled value must not
// silently enable or disable recovery. Never echo user input in the error.
impl<'de> Deserialize<'de> for RecoveryMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Mode;
        impl serde::de::Visitor<'_> for Mode {
            type Value = RecoveryMode;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("recovery create or resume")
            }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<RecoveryMode, E> {
                match s {
                    "create" => Ok(RecoveryMode::Create),
                    "resume" => Ok(RecoveryMode::Resume),
                    _ => Err(E::custom("expected recovery create or resume")),
                }
            }
        }
        d.deserialize_str(Mode)
    }
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScenarioCommand {
    DescribeScenario {
        revision: String,
        #[serde(default)]
        bake: bool,
    },
    Region {
        action: regions::Action,
    },
    OpenScenario {
        revision: String,
        #[serde(default)]
        record: bool,
        #[serde(default, deserialize_with = "present")]
        #[schemars(with = "RecoveryMode")]
        recovery: Option<RecoveryMode>,
        /// Explicit consent to replace an existing recovery on first commit.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        #[schemars(with = "u64")]
        expected_revision: Option<u64>,
    },
    RecoveryStatus {},
    FlushRecovery {},
    SaveSlot {
        slot: String,
        expected_revision: u64,
        #[serde(default)]
        checkpoint: bool,
    },
    OpenSlot {
        slot: String,
    },
}

impl ScenarioCommand {
    pub fn schema() -> schemars::Schema {
        schemars::schema_for!(Self)
    }

    // Internally tagged enums can buffer an arbitrary array or escaped string
    // before visiting the mode. Even a full 64-byte revision, every ASCII key
    // and string escaped as \uXXXX, and a u64 revision fit in MAX_REQUEST_BYTES.
    fn decode(line: &str, op: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Fields {
            #[serde(default, deserialize_with = "present")]
            recovery: Option<serde::de::IgnoredAny>,
            #[serde(default, deserialize_with = "present")]
            expected_revision: Option<serde::de::IgnoredAny>,
        }
        // Operation has already validated the JSON. Derived structs also accept
        // positional arrays; only an object can opt in by name. Ignore values
        // rather than collecting arbitrarily many keys before the size check.
        if op == "open_scenario"
            && (!line.trim_start().starts_with('{')
                || serde_json::from_str::<Fields>(line)
                    .is_ok_and(|f| f.recovery.is_none() && f.expected_revision.is_none()))
        {
            // Serde's positional error includes the Rust enum name and field
            // count, not the serde rename. Keep the two-field decoder's name.
            #[derive(Deserialize)]
            #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
            #[serde(rename = "ScenarioCommand")]
            enum Open {
                OpenScenario {
                    revision: String,
                    #[serde(default)]
                    record: bool,
                },
            }
            let Open::OpenScenario { revision, record } =
                serde_json::from_str(line).map_err(|e| e.to_string())?;
            return Ok(Self::OpenScenario {
                revision,
                record,
                recovery: None,
                expected_revision: None,
            });
        }
        if RECOVERY_OPS.contains(&op) && line.len() > recovery::MAX_REQUEST_BYTES {
            const { assert!(recovery::MAX_REQUEST_BYTES == 1024) };
            return Err("recovery request exceeds 1 KiB".into());
        }
        serde_json::from_str(line).map_err(|e| e.to_string())
    }
}

/// One scenario stream: the scenario and whatever of it is open.
pub struct Host {
    scenario: Scenario,
    active: Candidate,
}

impl Host {
    pub fn new(scenario: Scenario) -> Self {
        Self {
            scenario,
            active: Candidate::Resident(Box::default()),
        }
    }

    /// Answer one line, writing the reply.
    pub fn execute(
        &mut self,
        line: &str,
        out: &mut dyn Write,
    ) -> Result<serde_json::Result<()>, String> {
        // Decode from the original line so resident diagnostics retain
        // the same field names, expected operations and column numbers.
        let Some(tag) = serde_json::from_str::<Operation>(line)
            .ok()
            .filter(|tag| OPS.contains(&tag.op.as_str()))
        else {
            let command = serde_json::from_str(line).map_err(|e| e.to_string())?;
            let reply = match &mut self.active {
                Candidate::Resident(s) => s.execute(command)?,
                Candidate::Playing(play) => play.execute(command)?,
                Candidate::Survey(_) => {
                    return Err("bake-only scenario requires a region action".into());
                }
            };
            return Ok(serde_json::to_writer(out, &reply));
        };
        let request = ScenarioCommand::decode(line, &tag.op)?;
        self.answer(request, out)
    }

    fn answer(
        &mut self,
        request: ScenarioCommand,
        out: &mut dyn Write,
    ) -> Result<serde_json::Result<()>, String> {
        use ScenarioCommand::*;
        use serde_json::json;
        if matches!(request, OpenScenario { .. }) && self.dirty() {
            return Err("flush recovery before switching scenarios".into());
        }
        let scenario = &self.scenario;
        let reply = match request {
            DescribeScenario { revision, bake } => {
                let manifest = scenario.describe_with_bake(&revision, bake)?;
                json!({ "result": "described", "manifest": manifest })
            }
            OpenScenario {
                revision,
                record: false,
                recovery: None,
                expected_revision: None,
            } => {
                let (candidate, manifest) = scenario.candidate(&revision)?;
                self.active = candidate;
                json!({ "result": "opened", "manifest": manifest })
            }
            OpenScenario {
                revision,
                record: true,
                recovery: None,
                expected_revision: None,
            } => {
                let play = scenario.play(&revision)?;
                let reply = json!({"result":"opened", "manifest":play.manifest(), "record":true});
                self.active = Candidate::Playing(Box::new(play));
                reply
            }
            OpenScenario {
                revision,
                record,
                recovery,
                expected_revision,
            } => {
                let mode = match recovery {
                    Some(RecoveryMode::Create) => recovery::Open::Create {
                        expected_revision: expected_revision.unwrap_or(0),
                    },
                    Some(RecoveryMode::Resume) if expected_revision.is_none() => {
                        recovery::Open::Resume
                    }
                    _ => return Err("expected_revision requires recovery:create".into()),
                };
                if !record {
                    return Err("recovery requires record:true".into());
                }
                let (play, report) = scenario.play_recovery(&revision, mode)?;
                let mut reply = json!({
                    "result":"opened","manifest":play.manifest(),"record":true,
                    "paused":true,"recovery":play.recovery_status()
                });
                if let Some(report) = report {
                    reply["restored"] = json!(report);
                }
                self.active = Candidate::Playing(Box::new(play));
                reply
            }
            RecoveryStatus {} | FlushRecovery {} => {
                let Candidate::Playing(play) = &mut self.active else {
                    return Err("recovery is not enabled".into());
                };
                let recovery = if matches!(request, FlushRecovery {}) {
                    play.flush_recovery()?
                } else {
                    play.recovery_status().ok_or("recovery is not enabled")?
                };
                json!({"result":"recovery","recovery":recovery})
            }
            SaveSlot {
                slot,
                expected_revision,
                checkpoint,
            } => {
                let Candidate::Playing(play) = &mut self.active else {
                    return Err("open a resident scenario with record:true first".into());
                };
                let (revision, target) = if checkpoint {
                    play.save_checkpoint(&slot, expected_revision)?
                } else {
                    play.save_slot(&slot, expected_revision)?
                };
                json!({"result":"saved","slot":slot,"revision":revision,"target":target})
            }
            OpenSlot { slot } => {
                let Candidate::Playing(play) = &mut self.active else {
                    return Err("open a resident scenario with record:true first".into());
                };
                let (revision, report) = play.open_slot(&slot)?;
                let mut reply = json!({
                    "result":"loaded","slot":slot,"revision":revision,"paused":true,
                    "target":report.target,"checked":report.checked,"fingerprint":report.fingerprint
                });
                if let Some(cursor) = report.checkpoint {
                    reply["checkpoint"] = json!(cursor);
                }
                reply
            }
            Region { action } => {
                let Candidate::Survey(stream) = &mut self.active else {
                    return Err("region actions require a bake-only scenario".into());
                };
                if matches!(action, regions::Action::Save { .. }) {
                    return Err("scenario bake is read-only".into());
                }
                return Ok(serde_json::to_writer(out, &stream.execute(action)?));
            }
        };
        Ok(serde_json::to_writer(out, &reply))
    }

    fn dirty(&self) -> bool {
        matches!(&self.active, Candidate::Playing(play)
            if play.recovery_status().is_some_and(|s| s.dirty))
    }

    /// A clean end of input is a barrier, not a command: flush what recovery
    /// has not committed, with no reply.
    pub fn finish(&mut self) -> Result<(), String> {
        if !self.dirty() {
            return Ok(());
        }
        let Candidate::Playing(play) = &mut self.active else {
            return Ok(());
        };
        play.flush_recovery().map(drop)
    }
}
