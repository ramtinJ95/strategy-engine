mod authored;
#[cfg(test)]
mod test_alloc;

use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use strategy_engine::{
    Command, Session,
    journal::{Comparison, Trace},
    regions,
    scenario::{Candidate, Scenario, recovery},
};

#[derive(Deserialize)]
struct Operation {
    op: String,
}

#[derive(schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum RecoveryMode {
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

// Internally tagged enums can buffer an arbitrary array or escaped string
// before visiting the mode. Even a full 64-byte revision, every ASCII key
// and string escaped as \uXXXX, and a u64 revision fit in MAX_REQUEST_BYTES.
fn scenario_request(line: &str, op: &str) -> Result<ScenarioCommand, String> {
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
        enum ScenarioCommand {
            OpenScenario {
                revision: String,
                #[serde(default)]
                record: bool,
            },
        }
        let ScenarioCommand::OpenScenario { revision, record } =
            serde_json::from_str(line).map_err(|e| e.to_string())?;
        return Ok(self::ScenarioCommand::OpenScenario {
            revision,
            record,
            recovery: None,
            expected_revision: None,
        });
    }
    if matches!(op, "open_scenario" | "flush_recovery" | "recovery_status")
        && line.len() > recovery::MAX_REQUEST_BYTES
    {
        const { assert!(recovery::MAX_REQUEST_BYTES == 1024) };
        return Err("recovery request exceeds 1 KiB".into());
    }
    serde_json::from_str(line).map_err(|e| e.to_string())
}

// Keep this fixture-only action out of the resident command enum:
// journals embed Command, and its variant list is also a wire diagnostic.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum SupportEdit {
    RemoveSupport { site: String, slot: String },
}

fn resident_command(line: &str) -> Result<Command, String> {
    serde_json::from_str(line).map_err(|e| {
        if serde_json::from_str::<Operation>(line).is_ok_and(|tag| tag.op == "remove_support") {
            "remove_support requires an unrecorded support fixture".into()
        } else {
            e.to_string()
        }
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum ScenarioCommand {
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

// Keep the envelope untagged at the serde level: decode the trace directly
// into its bounded collections, without buffering a tagged enum's contents.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct JournalQuery {
    op: JournalOp,
    trace: Option<Trace>,
    plan: Option<strategy_engine::Plan>,
}

#[derive(Deserialize, schemars::JsonSchema)]
enum JournalOp {
    #[serde(rename = "export_journal")]
    Export,
    #[serde(rename = "replay_journal")]
    Replay,
    #[serde(rename = "restore_journal")]
    Restore,
}

#[derive(Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
enum JournalReply<'a> {
    Journal {
        #[serde(skip_serializing_if = "Option::is_none")]
        stopped: Option<&'static str>,
        trace: &'a Trace,
    },
    Replayed(Comparison),
    Restored {
        paused: bool,
        #[serde(flatten)]
        report: Comparison,
    },
}

#[derive(Serialize)]
struct ErrorReply<'a> {
    result: &'static str,
    error: &'a str,
}

#[cfg(feature = "viewer")]
const VIEWER_USAGE: &str = "strategy-engine --viewer [MAP.json|SCENE.jsonl|MAP.sqlite|--slot DIR REV SLOT] [--screenshot FILE.png]";
#[cfg(feature = "viewer")]
const DRIVE_USAGE: &str = "strategy-engine --drive [--compact] [--rain-fixture 0|1] [MAP.json|SCENE.jsonl|MAP.sqlite|--slot DIR REV SLOT] (rain excludes .sqlite and --slot) or --drive --schema";
#[cfg(feature = "viewer")]
const SLOT_USAGE: &str = "--slot: DIR, REV and SLOT must not start with '-'";

#[cfg(feature = "viewer")]
fn viewer_input(args: &[String]) -> Option<strategy_engine::viewer::Input<'_>> {
    use strategy_engine::viewer::Input;
    match args {
        [] => Some(Input::Scene(None)),
        [file] if !file.starts_with('-') => Some(Input::Scene(Some(file.as_ref()))),
        [flag, dir, revision, slot]
            if flag == "--slot"
                && !dir.starts_with('-')
                && !revision.starts_with('-')
                && !slot.starts_with('-') =>
        {
            Some(Input::Slot {
                root: dir.as_ref(),
                revision,
                slot,
            })
        }
        _ => None,
    }
}

#[cfg(feature = "viewer")]
fn viewer_error(args: &[String], error: String) -> io::Result<ExitCode> {
    if args.first().is_some_and(|s| s == "--slot") {
        eprintln!("{error}");
        Ok(ExitCode::FAILURE)
    } else {
        scene_error(args.first().map(std::path::Path::new), error)
    }
}

// Keep the fixture in the host, not in a session that can be saved or restored.
fn rain_fixture(args: &mut Vec<String>) -> Result<Option<bool>, &'static str> {
    let Some(i) = args.iter().position(|s| s == "--rain-fixture") else {
        return Ok(None);
    };
    let raining = match args.get(i + 1).map(String::as_str) {
        Some("0") => false,
        Some("1") => true,
        _ => return Err("--rain-fixture requires 0 or 1"),
    };
    let drive = args[..i] == ["--drive"] || args[..i] == ["--drive", "--compact"];
    let allowed = match &args[i + 2..] {
        [] => i == 0 || drive,
        [scene] => drive && !scene.starts_with('-') && !scene.ends_with(".sqlite"),
        _ => false,
    };
    if !allowed {
        return Err("--rain-fixture is only for a standalone session or resident --drive");
    }
    args.drain(i..i + 2);
    Ok(Some(raining))
}

// Try ordinary commands first: no second parse on the normal path and
// no changes to either schema or to other malformed-command diagnostics.
fn rain_query(
    line: &str,
    fixture: Option<bool>,
    error: String,
) -> Result<([f64; 3], bool), String> {
    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
    enum Probe {
        RainSample { at: [f64; 3] },
    }
    // Operation also accepts a one-element sequence. Reject all tagged
    // arrays before the fixture check or the private Probe decoder.
    if line.trim_start().starts_with('[') {
        return Err(match query_tag(line) {
            Some(Query::RainSample) => "rain_sample requires a JSON object".into(),
            _ => error,
        });
    }
    if !serde_json::from_str::<Operation>(line).is_ok_and(|tag| tag.op == "rain_sample") {
        return Err(error);
    }
    let raining = fixture.ok_or("rain_sample requires --rain-fixture 0 or 1")?;
    let Probe::RainSample { at } = serde_json::from_str(line).map_err(|e| e.to_string())?;
    Ok((at, raining))
}

#[cfg(any(feature = "viewer", feature = "luau-dispatch"))]
fn refused_draft(reason: impl std::fmt::Display) -> ExitCode {
    eprintln!("{reason}");
    ExitCode::FAILURE
}

#[cfg(feature = "viewer")]
fn scene_error(path: Option<&std::path::Path>, reason: String) -> io::Result<ExitCode> {
    if path
        .and_then(std::path::Path::extension)
        .is_some_and(|ext| ext == "luau")
    {
        Ok(refused_draft(reason))
    } else {
        Err(io::Error::other(reason))
    }
}

#[cfg(feature = "viewer")]
fn drive_probe(
    line: &str,
    rain: Option<bool>,
    error: serde_json::Error,
) -> Result<([f64; 3], bool), String> {
    rain_query(
        line,
        rain,
        resident_query_error(line, error, QuerySource::Viewer),
    )
}

fn main() -> io::Result<ExitCode> {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let rain = match rain_fixture(&mut args) {
        Ok(rain) => rain,
        Err(e) => {
            eprintln!("{e}");
            return Ok(ExitCode::from(2));
        }
    };
    if let [flag, source, file] = args.as_slice()
        && flag == "--import-crossing"
    {
        let receipt =
            regions::import_crossing(source.as_ref(), file.as_ref()).map_err(io::Error::other)?;
        println!(
            "{}",
            serde_json::json!({"result":"imported","revision":receipt})
        );
        return Ok(ExitCode::SUCCESS);
    }
    if let [flag, mode, revision, file] = args.as_slice()
        && flag == "--regions"
        && mode == "--crossing"
    {
        let mut world =
            regions::CrossingStream::open(file.as_ref(), revision).map_err(io::Error::other)?;
        return lines(|line, out| {
            let command = regions::CrossingStream::decode(line)?;
            world
                .execute(command)
                .map(|reply| serde_json::to_writer(out, &reply))
        });
    }
    if let [flag, options @ .., scene, file] = args.as_slice()
        && flag == "--bake-regions"
        && (options.is_empty() || options == ["--navigation"])
    {
        let input = std::fs::read_to_string(scene)?;
        let Command::Generate { recipe } = serde_json::from_str(&input)? else {
            return Err(io::Error::other("expected one highlands generate command"));
        };
        let bake = if options.is_empty() {
            regions::bake
        } else {
            regions::bake_with_navigation
        };
        let count = bake(recipe, file.as_ref()).map_err(io::Error::other)?;
        println!("{}", serde_json::json!({"result":"baked","regions":count}));
        return Ok(ExitCode::SUCCESS);
    }
    if args == ["--regions", "--schema"] {
        serde_json::to_writer(io::stdout().lock(), &regions::Action::schema())?;
        println!();
        return Ok(ExitCode::SUCCESS);
    }
    let package = match args.as_slice() {
        [flag, file] if flag == "--regions" && !file.starts_with('-') => Some((file, false)),
        [flag, mode, file]
            if flag == "--regions" && mode == "--navigation" && !file.starts_with('-') =>
        {
            Some((file, false))
        }
        [flag, mode, file]
            if flag == "--regions" && mode == "--render" && !file.starts_with('-') =>
        {
            Some((file, true))
        }
        _ => None,
    };
    if let Some((file, render)) = package {
        let navigation = args[1] == "--navigation";
        let mut world = if navigation {
            regions::Stream::open_with_navigation(file.as_ref())
        } else {
            regions::Stream::open(file.as_ref(), render)
        }
        .map_err(io::Error::other)?;
        return lines(|line, out| {
            let action = serde_json::from_str(line).map_err(|e| {
                // Never retry a refused forecast as an unbounded resident Command.
                if let Some(reason) = regions::Action::forecast_limit(&e) {
                    return reason.into();
                }
                let source = if navigation {
                    QuerySource::Navigation
                } else {
                    QuerySource::Survey
                };
                if line.trim_start().starts_with('[') {
                    return resident_query_error(line, e, source);
                }
                let Ok(tag) = serde_json::from_str::<Operation>(line) else {
                    return e.to_string();
                };
                match tag.op.as_str() {
                    "fingerprint" | "custody_trace" | "candidate_route" | "candidate_impact"
                    | "road_closure" => resident_query_error(line, e, source),
                    _ => e.to_string(),
                }
            })?;
            world
                .execute(action)
                .map(|reply| serde_json::to_writer(out, &reply))
        });
    }
    #[cfg(feature = "viewer")]
    if args.first().is_some_and(|s| s == "--drive") {
        use strategy_engine::viewer::drive::{Action, Driver, Reply};
        let (compact, rest) = match &args[1..] {
            [flag, rest @ ..] if flag == "--compact" => (true, rest),
            rest => (false, rest),
        };
        if !compact && rest == ["--schema"] {
            serde_json::to_writer(io::stdout().lock(), &Action::schema())?;
            println!();
            return Ok(ExitCode::SUCCESS);
        }
        let Some(input) = viewer_input(rest) else {
            eprintln!("usage: {DRIVE_USAGE}\n       {SLOT_USAGE}");
            return Ok(ExitCode::from(2));
        };
        let mut driver = match Driver::from_input(input) {
            Ok(driver) => driver,
            Err(error) => return viewer_error(rest, error),
        };
        return lines(|line, out| {
            let action = match serde_json::from_str(line) {
                Ok(action) => action,
                Err(error) => {
                    let (at, raining) = drive_probe(line, rain, error)?;
                    return Ok(serde_json::to_writer(
                        out,
                        &driver.rain_sample(at, raining)?,
                    ));
                }
            };
            let summary = compact && !matches!(action, Action::Inspect {});
            let reply = driver.execute(action)?;
            Ok(if summary && let Reply::Frame(frame) = &reply {
                serde_json::to_writer(out, &frame.compact())
            } else {
                serde_json::to_writer(out, &reply)
            })
        });
    }
    #[cfg(feature = "viewer")]
    if args.first().is_some_and(|s| s == "--viewer") {
        let (rest, shot) = match &args[1..] {
            [rest @ .., flag, out] if flag == "--screenshot" => (rest, Some(out.as_ref())),
            rest => (rest, None),
        };
        let Some(input) = viewer_input(rest) else {
            eprintln!("usage: {VIEWER_USAGE}\n       {SLOT_USAGE}");
            return Ok(ExitCode::from(2));
        };
        return match input.run(shot) {
            Ok(()) => Ok(ExitCode::SUCCESS),
            Err(error) => viewer_error(rest, error),
        };
    }
    if args == ["--schema"] {
        serde_json::to_writer(io::stdout().lock(), &Command::schema())?;
        println!();
        return Ok(ExitCode::SUCCESS);
    }
    if args == ["--journal", "--schema"] {
        serde_json::to_writer(io::stdout().lock(), &schemars::schema_for!(JournalQuery))?;
        println!();
        return Ok(ExitCode::SUCCESS);
    }
    if args == ["--journal"] {
        return journal();
    }
    if let [flag, rest @ ..] = args.as_slice()
        && flag == "--authored"
    {
        return authored::run(rest);
    }
    if args == ["--scenario", "--schema"] {
        serde_json::to_writer(io::stdout().lock(), &schemars::schema_for!(ScenarioCommand))?;
        println!();
        return Ok(ExitCode::SUCCESS);
    }
    if let [flag, dir] = args.as_slice()
        && flag == "--scenario"
        && !dir.starts_with('-')
    {
        let scenario = match Scenario::new(dir.as_ref()) {
            Ok(scenario) => scenario,
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
                eprintln!("{e}\nusage: strategy-engine --scenario DIR");
                return Ok(ExitCode::from(2));
            }
            Err(e) => return Err(e),
        };
        let mut active = Candidate::Resident(Box::default());
        let status = lines(|line, out| {
            use ScenarioCommand::*;
            // Decode from the original line so resident diagnostics retain
            // the same field names, expected operations and column numbers.
            let Some(tag) = serde_json::from_str::<Operation>(line).ok().filter(|tag| {
                matches!(
                    tag.op.as_str(),
                    "describe_scenario"
                        | "open_scenario"
                        | "region"
                        | "save_slot"
                        | "open_slot"
                        | "recovery_status"
                        | "flush_recovery"
                )
            }) else {
                let command = resident_command(line)?;
                let reply = match &mut active {
                    Candidate::Resident(s) => s.execute(command)?,
                    Candidate::Playing(play) => play.execute(command)?,
                    Candidate::Survey(_) => {
                        return Err("bake-only scenario requires a region action".into());
                    }
                };
                return Ok(serde_json::to_writer(out, &reply));
            };
            let request = scenario_request(line, &tag.op)?;
            if matches!(request, OpenScenario { .. })
                && let Candidate::Playing(play) = &active
                && play.recovery_status().is_some_and(|s| s.dirty)
            {
                return Err("flush recovery before switching scenarios".into());
            }
            let (result, manifest) = match request {
                DescribeScenario { revision, bake } => {
                    ("described", scenario.describe_with_bake(&revision, bake)?)
                }
                OpenScenario {
                    revision,
                    record: false,
                    recovery: None,
                    expected_revision: None,
                } => {
                    let (candidate, manifest) = scenario.candidate(&revision)?;
                    active = candidate;
                    ("opened", manifest)
                }
                OpenScenario {
                    revision,
                    record: true,
                    recovery: None,
                    expected_revision: None,
                } => {
                    let play = scenario.play(&revision)?;
                    let reply = serde_json::json!({"result":"opened", "manifest":play.manifest(), "record":true});
                    active = Candidate::Playing(Box::new(play));
                    return Ok(serde_json::to_writer(out, &reply));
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
                    let mut reply = serde_json::json!({
                        "result":"opened","manifest":play.manifest(),"record":true,
                        "paused":true,"recovery":play.recovery_status()
                    });
                    if let Some(report) = report {
                        reply["restored"] = serde_json::json!(report);
                    }
                    active = Candidate::Playing(Box::new(play));
                    return Ok(serde_json::to_writer(out, &reply));
                }
                RecoveryStatus {} | FlushRecovery {} => {
                    let Candidate::Playing(play) = &mut active else {
                        return Err("recovery is not enabled".into());
                    };
                    let recovery = if matches!(request, FlushRecovery {}) {
                        play.flush_recovery()?
                    } else {
                        play.recovery_status().ok_or("recovery is not enabled")?
                    };
                    return Ok(serde_json::to_writer(
                        out,
                        &serde_json::json!({"result":"recovery","recovery":recovery}),
                    ));
                }
                SaveSlot {
                    slot,
                    expected_revision,
                    checkpoint,
                } => {
                    let Candidate::Playing(play) = &mut active else {
                        return Err("open a resident scenario with record:true first".into());
                    };
                    let (revision, target) = if checkpoint {
                        play.save_checkpoint(&slot, expected_revision)?
                    } else {
                        play.save_slot(&slot, expected_revision)?
                    };
                    return Ok(serde_json::to_writer(
                        out,
                        &serde_json::json!({"result":"saved","slot":slot,"revision":revision,"target":target}),
                    ));
                }
                OpenSlot { slot } => {
                    let Candidate::Playing(play) = &mut active else {
                        return Err("open a resident scenario with record:true first".into());
                    };
                    let (revision, report) = play.open_slot(&slot)?;
                    let mut reply = serde_json::json!({
                        "result":"loaded","slot":slot,"revision":revision,"paused":true,
                        "target":report.target,"checked":report.checked,"fingerprint":report.fingerprint
                    });
                    if let Some(cursor) = report.checkpoint {
                        reply["checkpoint"] = serde_json::json!(cursor);
                    }
                    return Ok(serde_json::to_writer(out, &reply));
                }
                Region { action } => {
                    let Candidate::Survey(stream) = &mut active else {
                        return Err("region actions require a bake-only scenario".into());
                    };
                    if matches!(action, regions::Action::Save { .. }) {
                        return Err("scenario bake is read-only".into());
                    }
                    return Ok(serde_json::to_writer(out, &stream.execute(action)?));
                }
            };
            Ok(serde_json::to_writer(
                out,
                &serde_json::json!({ "result":result, "manifest":manifest }),
            ))
        })?;
        // Clean EOF is a barrier, not a command. No extra stdout reply.
        if let Candidate::Playing(play) = &mut active
            && play.recovery_status().is_some_and(|s| s.dirty)
        {
            play.flush_recovery().map_err(io::Error::other)?;
        }
        return Ok(status);
    }
    #[cfg(feature = "luau-dispatch")]
    if let [flag, file] = args.as_slice()
        && flag == "--apply-dispatch"
    {
        return Ok(dispatch_draft(file.as_ref()).unwrap_or_else(refused_draft));
    }
    let mut session = Session::default();
    if let [flag, file] = args.as_slice()
        && flag == "--support-fixture"
        && !file.starts_with('-')
    {
        session
            .load_support_fixture_file(file.as_ref())
            .map_err(io::Error::other)?;
        return lines(|line, out| {
            let reply = if serde_json::from_str::<Operation>(line)
                .is_ok_and(|tag| tag.op == "remove_support")
            {
                let SupportEdit::RemoveSupport { site, slot } =
                    serde_json::from_str(line).map_err(|e| e.to_string())?;
                session.remove_support(&site, &slot)?
            } else {
                match resident_command(line) {
                    Ok(cmd) => session.execute(cmd)?,
                    Err(error) => {
                        let (at, raining) = rain_query(line, rain, error)?;
                        return Ok(serde_json::to_writer(
                            out,
                            &session.rain_sample(at, raining)?,
                        ));
                    }
                }
            };
            Ok(serde_json::to_writer(out, &reply))
        });
    } else if let [flag, file] = args.as_slice()
        && flag == "--emission-fixture"
        && !file.starts_with('-')
    {
        session
            .load_emission_fixture_file(file.as_ref())
            .map_err(io::Error::other)?;
    } else if let [flag, file] = args.as_slice()
        && flag == "--wear-fixture"
        && !file.starts_with('-')
    {
        // Resolve names against the first map before acknowledging it.
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        let map @ Command::Map { .. } = serde_json::from_str(&line)? else {
            return Err(io::Error::other(
                "wear fixture requires an initial map command",
            ));
        };
        let reply = serde_json::to_string(&session.execute(map).map_err(io::Error::other)?)?;
        session
            .load_wear_fixture_file(file.as_ref())
            .map_err(io::Error::other)?;
        println!("{reply}");
    } else if !args.is_empty() {
        eprintln!("usage: strategy-engine [--schema]  (reads JSON Lines from stdin)");
        #[cfg(feature = "luau-dispatch")]
        eprintln!(
            "       strategy-engine --apply-dispatch FILE.luau (runs adjacent FILE.jsonl, then stdin)"
        );
        eprintln!("       strategy-engine --support-fixture FILE.json");
        eprintln!("       strategy-engine --rain-fixture 0|1");
        eprintln!("       strategy-engine --emission-fixture FILE.json");
        eprintln!("       strategy-engine --wear-fixture FILE.json (start with map)");
        eprintln!("       strategy-engine --scenario DIR or --scenario --schema");
        eprintln!("       strategy-engine --journal [--schema]");
        eprintln!("       strategy-engine --bake-regions [--navigation] SCENE.jsonl NEW.sqlite");
        eprintln!("       strategy-engine --import-crossing SOURCE.jsonl NEW.pkg");
        eprintln!("       strategy-engine --regions --crossing REVISION FILE.pkg");
        eprintln!(
            "       strategy-engine --regions [--render|--navigation] REGION.sqlite or --regions --schema"
        );
        #[cfg(feature = "viewer")]
        eprintln!("       {VIEWER_USAGE}\n       {DRIVE_USAGE}\n       {SLOT_USAGE}");
        return Ok(ExitCode::from(2));
    }

    lines(|line, out| {
        let cmd = match resident_command(line) {
            Ok(cmd) => cmd,
            Err(error) => {
                let (at, raining) = rain_query(line, rain, error)?;
                return Ok(serde_json::to_writer(
                    out,
                    &session.rain_sample(at, raining)?,
                ));
            }
        };
        session
            .execute(cmd)
            .map(|reply| serde_json::to_writer(out, &reply))
    })
}

enum QuerySource {
    #[cfg(feature = "viewer")]
    Viewer,
    Survey,
    Navigation,
}

// Classify unsupported queries even when their arguments are wrong.
// Navigation accepts custody queries. Keep their original decode errors.
fn resident_query_error(line: &str, e: serde_json::Error, source: QuerySource) -> String {
    let streamed = matches!(source, QuerySource::Survey | QuerySource::Navigation);
    let navigation = matches!(source, QuerySource::Navigation);
    match query_tag(line) {
        Some(Query::Fingerprint) => "fingerprint unsupported outside a resident session".into(),
        Some(Query::CustodyTrace) if !navigation => {
            "custody trace unsupported outside a resident session".into()
        }
        Some(Query::CandidateRoute) if streamed => {
            "candidate route unsupported outside a resident session".into()
        }
        Some(Query::CandidateImpact) if streamed => {
            "candidate impact unsupported outside a resident session".into()
        }
        Some(Query::RoadClosure) if streamed => {
            "road_closure unsupported outside a resident session".into()
        }
        _ => e.to_string(),
    }
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum Query {
    Fingerprint,
    CustodyTrace,
    CandidateRoute,
    CandidateImpact,
    RainSample,
    RoadClosure,
    #[serde(other)]
    Other,
}

fn query_tag(line: &str) -> Option<Query> {
    use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};

    // IgnoredAny skips JSON number, surrogate and depth checks. Walk the
    // arguments through the normal decoder without retaining their values.
    struct Drain;
    impl<'de> DeserializeSeed<'de> for Drain {
        type Value = ();

        fn deserialize<D: serde::Deserializer<'de>>(self, input: D) -> Result<(), D::Error> {
            input.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for Drain {
        type Value = ();

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a JSON value")
        }

        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }

        fn visit_bool<E>(self, _: bool) -> Result<(), E> {
            Ok(())
        }

        fn visit_i64<E>(self, _: i64) -> Result<(), E> {
            Ok(())
        }

        fn visit_u64<E>(self, _: u64) -> Result<(), E> {
            Ok(())
        }

        fn visit_f64<E>(self, _: f64) -> Result<(), E> {
            Ok(())
        }

        fn visit_str<E>(self, _: &str) -> Result<(), E> {
            Ok(())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while seq.next_element_seed(Drain)?.is_some() {}
            Ok(())
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while map.next_entry_seed(Drain, Drain)?.is_some() {}
            Ok(())
        }
    }

    #[derive(Deserialize)]
    #[serde(field_identifier, rename_all = "snake_case")]
    enum Field {
        Op,
        #[serde(other)]
        Other,
    }

    struct Tag;
    impl<'de> Visitor<'de> for Tag {
        type Value = Option<Query>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a query object or array")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let op = seq.next_element()?;
            Drain.visit_seq(seq)?;
            Ok(op)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut op = None;
            while let Some(key) = map.next_key()? {
                match key {
                    Field::Op if op.is_some() => {
                        return Err(serde::de::Error::duplicate_field("op"));
                    }
                    Field::Op => op = Some(map.next_value()?),
                    Field::Other => map.next_value_seed(Drain)?,
                }
            }
            Ok(op)
        }
    }

    let mut input = serde_json::Deserializer::from_str(line);
    let query = serde::Deserializer::deserialize_any(&mut input, Tag).ok()?;
    input.end().ok()?;
    query
}

const LINE_LIMIT: usize = 2 << 20;

fn records(input: impl BufRead) -> impl Iterator<Item = io::Result<Vec<u8>>> {
    bounded_records(input, LINE_LIMIT)
}

// Allow room for CRLF. On overflow retain only the bounded prefix and
// drain the rest, so one physical line still produces exactly one reply.
fn bounded_records(
    mut input: impl BufRead,
    limit: usize,
) -> impl Iterator<Item = io::Result<Vec<u8>>> {
    use std::io::Read;
    std::iter::from_fn(move || {
        let mut line = Vec::new();
        match input
            .by_ref()
            .take(limit as u64 + 2)
            .read_until(b'\n', &mut line)
        {
            Ok(0) => None,
            Ok(n) if n > limit && !line.ends_with(b"\n") => {
                Some(input.skip_until(b'\n').map(|_| line))
            }
            Ok(_) => Some(Ok(line)),
            Err(error) => Some(Err(error)),
        }
    })
}

fn journal() -> io::Result<ExitCode> {
    let mut session = Session::recording()?;
    responses(records(io::stdin().lock()), |line, out| {
        let line = line.strip_suffix(b"\n").unwrap_or(&line);
        if line.len() > LINE_LIMIT {
            return Err("journal input exceeds 2 MiB".into());
        }
        let line = std::str::from_utf8(line).map_err(|e| e.to_string())?;
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !serde_json::from_str::<Operation>(line).is_ok_and(|tag| {
            matches!(
                tag.op.as_str(),
                "export_journal" | "replay_journal" | "restore_journal"
            )
        }) {
            let command = resident_command(line)?;
            return Ok(serde_json::to_writer(out, &session.execute(command)?));
        }
        let query: JournalQuery = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let reply = match (query.op, query.trace, query.plan) {
            (JournalOp::Export, None, None) => JournalReply::Journal {
                stopped: session.journal_stop(),
                trace: session.export_journal()?,
            },
            (JournalOp::Replay, Some(trace), None) => {
                JournalReply::Replayed(session.replay_journal(trace)?)
            }
            (JournalOp::Restore, Some(trace), Some(plan)) => JournalReply::Restored {
                paused: true,
                report: session.prepare_restore(plan, trace)?.publish(),
            },
            (JournalOp::Restore, ..) => {
                return Err("restore_journal requires a plan and trace".into());
            }
            (_, _, Some(_)) => return Err("only restore_journal takes a plan".into()),
            _ => return Err("only replay_journal requires a trace".into()),
        };
        Ok(serde_json::to_writer(out, &reply))
    })
}

// Only this authoring stream can re-read the explicitly selected draft.
// It cannot record, publish a revision or open saved slots.
#[cfg(feature = "luau-dispatch")]
fn dispatch_draft(path: &std::path::Path) -> io::Result<ExitCode> {
    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
    enum Apply {
        ApplyDispatch {},
    }
    let mut session = Session::dispatch_draft(path).map_err(io::Error::other)?;
    let scene = io::BufReader::new(std::fs::File::open(path.with_extension("jsonl"))?);
    responses(
        scene.lines().map(|line| line.map(|s| (s, false))).chain(
            io::stdin()
                .lock()
                .lines()
                .map(|line| line.map(|s| (s, true))),
        ),
        |(line, interactive), out| {
            if interactive && serde_json::from_str::<Apply>(&line).is_ok() {
                session.reapply_dispatch()?;
                return Ok(serde_json::to_writer(out, &strategy_engine::Reply::Applied));
            }
            let cmd = serde_json::from_str(&line).map_err(|e| e.to_string())?;
            session
                .execute(cmd)
                .map(|reply| serde_json::to_writer(out, &reply))
        },
    )
}

fn lines(
    mut send: impl FnMut(&str, &mut dyn Write) -> Result<serde_json::Result<()>, String>,
) -> io::Result<ExitCode> {
    let lines = records(io::stdin().lock()).map(|record| {
        let mut line = record?;
        if line.ends_with(b"\n") {
            line.pop();
            if line.ends_with(b"\r") {
                line.pop();
            }
        }
        if line.len() > LINE_LIMIT {
            return Ok(None);
        }
        String::from_utf8(line).map(Some).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "stream did not contain valid UTF-8",
            )
        })
    });
    responses(lines, |line, out| match line {
        Some(line) => send(&line, out),
        None => Err("input line exceeds 2 MiB".into()),
    })
}

fn responses<T>(
    records: impl Iterator<Item = io::Result<T>>,
    mut send: impl FnMut(T, &mut dyn Write) -> Result<serde_json::Result<()>, String>,
) -> io::Result<ExitCode> {
    let mut output = io::stdout().lock();
    let mut status = ExitCode::SUCCESS;
    for line in records {
        match send(line?, &mut output) {
            Ok(written) => written?,
            Err(error) => {
                status = ExitCode::FAILURE;
                serde_json::to_writer(
                    &mut output,
                    &ErrorReply {
                        result: "error",
                        error: &error,
                    },
                )?;
            }
        }
        writeln!(output)?;
        output.flush()?;
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_alloc::{LIVE, PEAK};

    #[cfg(feature = "viewer")]
    #[test]
    fn drive_rain_fixture_preserves_resident_query_errors() {
        use strategy_engine::viewer::drive::Action;
        for flag in ["0", "1"] {
            let mut args = vec!["--drive".into(), "--rain-fixture".into(), flag.into()];
            let rain = rain_fixture(&mut args).unwrap();
            assert_eq!(rain, Some(flag == "1"));
            let line = r#"{"op":"fingerprint","unexpected":true}"#;
            let error = serde_json::from_str::<Action>(line).unwrap_err();
            assert_eq!(
                drive_probe(line, rain, error).unwrap_err(),
                "fingerprint unsupported outside a resident session"
            );
        }
    }

    #[test]
    fn navigation_refuses_resident_candidate_routes() {
        let line = r#"{"op":"candidate_route"}"#;
        let error = serde_json::from_str::<regions::Action>(line).unwrap_err();
        assert_eq!(
            resident_query_error(line, error, QuerySource::Navigation),
            "candidate route unsupported outside a resident session"
        );
    }

    #[test]
    fn oversized_record_does_not_buffer_the_tail() {
        let input = format!("{}\nnext", " ".repeat(8 * LINE_LIMIT));
        let mut lines = records(input.as_bytes());
        LIVE.set(0);
        PEAK.set(0);
        let first = lines.next().unwrap().unwrap();
        assert!(first.len() > LINE_LIMIT);
        assert!(PEAK.get() < 2 * LINE_LIMIT);
        assert_eq!(lines.next().unwrap().unwrap(), b"next");
        assert!(lines.next().is_none());
    }

    fn check_peak(line: &str, expected: &str) {
        // Measure the fallback alone, not input storage or the original decoder.
        let error = serde_json::from_str::<regions::Action>(line).unwrap_err();
        LIVE.set(0);
        PEAK.set(0);
        let reply = resident_query_error(line, error, QuerySource::Survey);
        let bytes = PEAK.get();
        eprintln!("{} input bytes, {bytes} peak additional bytes", line.len());
        assert_eq!(reply, expected);
        assert!(bytes < 4096, "query classification used {bytes} bytes");
    }

    const QUERIES: [(&str, &str); 4] = [
        (
            "custody_trace",
            "custody trace unsupported outside a resident session",
        ),
        (
            "candidate_route",
            "candidate route unsupported outside a resident session",
        ),
        (
            "candidate_impact",
            "candidate impact unsupported outside a resident session",
        ),
        (
            "road_closure",
            "road_closure unsupported outside a resident session",
        ),
    ];

    #[test]
    fn resident_query_peak_array() {
        let items = "1,".repeat(1_000_000);
        for (op, expected) in QUERIES {
            check_peak(&format!(r#"["{op}",{items}1]"#), expected);
        }
    }

    #[test]
    fn resident_query_peak_object_tag_last() {
        let items = "1,".repeat(1_000_000);
        for (op, expected) in QUERIES {
            check_peak(&format!(r#"{{"extra":[{items}1],"op":"{op}"}}"#), expected);
        }
    }

    #[test]
    fn resident_query_peak_deep_nesting() {
        let nested = format!("{}0{}", "[".repeat(1_000_000), "]".repeat(1_000_000));
        for (op, _) in QUERIES {
            check_peak(
                &format!(r#"["{op}",{nested}]"#),
                "invalid type: sequence, expected a streamed action at line 1 column 0",
            );
        }
    }

    #[test]
    fn invalid_query_arguments_keep_the_decode_error() {
        // Literal --regions diagnostics from ce48ab3, extended for #167, #177 and supply.
        const OBJECT: &str = "unknown variant `fingerprint`, expected one of `focus`, `pump`, `settle`, `inspect`, `surface`, `water`, `save`, `capture`, `forecast`, `travel`, `step`, `traffic`, `convoy`, `census`, `resident`, `lane_distance`, `step_census`, `clear_motion`, `supply`, `restock`, `reorder`, `supply_plan`, `custody_trace`, `probe`, `route` at line 1 column 19";
        const ARRAY: &str = "invalid type: sequence, expected a streamed action at line 1 column 0";
        const TAG_LAST: &str = "recursion limit exceeded at line 1 column 132";
        for (line, expected) in [
            (r#"{"op":"fingerprint","x":1e999}"#, OBJECT),
            (r#"{"op":"fingerprint","x":-1e400}"#, OBJECT),
            (r#"["custody_trace",1e999]"#, ARRAY),
            (r#"["candidate_route",1e999]"#, ARRAY),
            (r#"["candidate_impact","\ud800"]"#, ARRAY),
            (r#"{"op":"fingerprint","x":"\ud800"}"#, OBJECT),
            (r#"["fingerprint","\udc00x"]"#, ARRAY),
            (
                r#"{"op":"fingerprint","x":9999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999}"#,
                OBJECT,
            ),
            (
                r#"["custody_trace",9999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999]"#,
                ARRAY,
            ),
            // 127 nested arrays
            (
                r#"["fingerprint",[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]"#,
                ARRAY,
            ),
            (
                r#"{"op":"fingerprint","x":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#,
                OBJECT,
            ),
            (
                r#"{"x":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]],"op":"custody_trace"}"#,
                TAG_LAST,
            ),
            // 128 nested arrays
            (
                r#"["fingerprint",[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]"#,
                ARRAY,
            ),
            (
                r#"{"op":"fingerprint","x":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#,
                OBJECT,
            ),
            (
                r#"{"x":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]],"op":"custody_trace"}"#,
                TAG_LAST,
            ),
            // 129 nested arrays
            (
                r#"["fingerprint",[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]"#,
                ARRAY,
            ),
            (
                r#"{"op":"fingerprint","x":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#,
                OBJECT,
            ),
            (
                r#"{"x":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]],"op":"custody_trace"}"#,
                TAG_LAST,
            ),
            // 200 nested arrays
            (
                r#"["fingerprint",[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]"#,
                ARRAY,
            ),
            (
                r#"{"op":"fingerprint","x":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}"#,
                OBJECT,
            ),
            (
                r#"{"x":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[0]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]],"op":"custody_trace"}"#,
                TAG_LAST,
            ),
        ] {
            let error = serde_json::from_str::<regions::Action>(line).unwrap_err();
            assert_eq!(
                resident_query_error(line, error, QuerySource::Survey),
                expected,
                "{line}"
            );
        }
    }

    #[test]
    fn ambiguous_or_incomplete_queries_keep_the_decode_error() {
        for line in [
            r#"{"op":"fingerprint","op":"custody_trace"}"#,
            r#"{"op":"candidate_route","op":"candidate_impact"}"#,
            r#"["candidate_impact",1,]"#,
            r#"["custody_trace",1,]"#,
            r#"{"op":"fingerprint","extra":[}"#,
            r#"["custody_trace"] false"#,
            r#"[1]"#,
        ] {
            let error = serde_json::from_str::<regions::Action>(line).unwrap_err();
            let expected = error.to_string();
            assert_eq!(
                resident_query_error(line, error, QuerySource::Survey),
                expected,
                "{line}"
            );
        }
    }
}
