use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use strategy_engine::{
    Command, Session,
    journal::{Comparison, Trace},
    regions,
    scenario::{Candidate, Scenario},
};

#[derive(Deserialize)]
struct Operation {
    op: String,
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
    },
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

fn main() -> io::Result<ExitCode> {
    let args: Vec<_> = std::env::args().skip(1).collect();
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
        let mut world = if args[1] == "--navigation" {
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
                if line.trim_start().starts_with('[') {
                    return resident_query_error(line, e);
                }
                let Ok(tag) = serde_json::from_str::<Operation>(line) else {
                    return e.to_string();
                };
                match tag.op.as_str() {
                    "traffic" | "step_census" => {}
                    "fingerprint" | "custody_trace" => return resident_query_error(line, e),
                    _ => return e.to_string(),
                }
                match serde_json::from_str(line) {
                    Ok(Command::Traffic { .. } | Command::StepCensus { .. }) => {
                        "streamed sessions cannot start or step traffic; use a resident session"
                            .into()
                    }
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
        let path = match rest {
            [] => None,
            [flag] if !compact && flag == "--schema" => {
                serde_json::to_writer(io::stdout().lock(), &Action::schema())?;
                println!();
                return Ok(ExitCode::SUCCESS);
            }
            [file] if !file.starts_with('-') => Some(std::path::Path::new(file)),
            _ => {
                eprintln!(
                    "usage: strategy-engine --drive [--compact] [MAP.json|SCENE.jsonl|MAP.sqlite] or --drive --schema"
                );
                return Ok(ExitCode::from(2));
            }
        };
        let mut driver = Driver::new(path).map_err(io::Error::other)?;
        return action_stream(|action, out| {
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
        let (scene, shot) = match &args[1..] {
            [] => (None, None),
            [file] if !file.starts_with('-') => (Some(file), None),
            [flag, out] if flag == "--screenshot" => (None, Some(out)),
            [file, flag, out] if !file.starts_with('-') && flag == "--screenshot" => {
                (Some(file), Some(out))
            }
            _ => {
                eprintln!(
                    "usage: strategy-engine --viewer [MAP.json|SCENE.jsonl|MAP.sqlite] [--screenshot FILE.png]"
                );
                return Ok(ExitCode::from(2));
            }
        };
        strategy_engine::viewer::run(
            scene.map(std::path::Path::new),
            shot.map(std::path::Path::new),
        )
        .map_err(io::Error::other)?;
        return Ok(ExitCode::SUCCESS);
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
        return lines(|line, out| {
            use ScenarioCommand::*;
            // Decode from the original line so resident diagnostics retain
            // the same field names, expected operations and column numbers.
            if !serde_json::from_str::<Operation>(line).is_ok_and(|tag| {
                matches!(
                    tag.op.as_str(),
                    "describe_scenario" | "open_scenario" | "region" | "save_slot" | "open_slot"
                )
            }) {
                let command = serde_json::from_str(line).map_err(|e| e.to_string())?;
                let reply = match &mut active {
                    Candidate::Resident(s) => s.execute(command)?,
                    Candidate::Playing(play) => play.execute(command)?,
                    Candidate::Survey(_) => {
                        return Err("bake-only scenario requires a region action".into());
                    }
                };
                return Ok(serde_json::to_writer(out, &reply));
            }
            let (result, manifest) = match serde_json::from_str(line).map_err(|e| e.to_string())? {
                DescribeScenario { revision, bake } => {
                    ("described", scenario.describe_with_bake(&revision, bake)?)
                }
                OpenScenario {
                    revision,
                    record: false,
                } => {
                    let (candidate, manifest) = scenario.candidate(&revision)?;
                    active = candidate;
                    ("opened", manifest)
                }
                OpenScenario {
                    revision,
                    record: true,
                } => {
                    let play = scenario.play(&revision)?;
                    let reply = serde_json::json!({"result":"opened", "manifest":play.manifest(), "record":true});
                    active = Candidate::Playing(Box::new(play));
                    return Ok(serde_json::to_writer(out, &reply));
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
        });
    }
    #[cfg(feature = "luau-dispatch")]
    if let [flag, file] = args.as_slice()
        && flag == "--apply-dispatch"
    {
        return dispatch_draft(file.as_ref());
    }
    let mut session = Session::default();
    if let [flag, file] = args.as_slice()
        && flag == "--support-fixture"
        && !file.starts_with('-')
    {
        session
            .load_support_fixture_file(file.as_ref())
            .map_err(io::Error::other)?;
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
        eprintln!("       strategy-engine --emission-fixture FILE.json");
        eprintln!("       strategy-engine --wear-fixture FILE.json (start with map)");
        eprintln!("       strategy-engine --scenario DIR or --scenario --schema");
        eprintln!("       strategy-engine --journal [--schema]");
        eprintln!("       strategy-engine --bake-regions [--navigation] SCENE.jsonl NEW.sqlite");
        eprintln!(
            "       strategy-engine --regions [--render|--navigation] REGION.sqlite or --regions --schema"
        );
        #[cfg(feature = "viewer")]
        eprintln!(
            "       strategy-engine --viewer [MAP.json|SCENE.jsonl|MAP.sqlite] [--screenshot FILE.png]"
        );
        #[cfg(feature = "viewer")]
        eprintln!(
            "       strategy-engine --drive [--compact] [MAP.json|SCENE.jsonl|MAP.sqlite] or --drive --schema"
        );
        return Ok(ExitCode::from(2));
    }

    lines(|line, out| {
        let cmd = serde_json::from_str(line).map_err(|e| e.to_string())?;
        session
            .execute(cmd)
            .map(|reply| serde_json::to_writer(out, &reply))
    })
}

// Only the survey and viewer lack resident queries. Identify the operation
// even when its arguments are wrong, without changing resident diagnostics.
fn resident_query_error(line: &str, e: serde_json::Error) -> String {
    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case")]
    enum ResidentQuery {
        Fingerprint(serde::de::IgnoredAny),
        CustodyTrace(serde::de::IgnoredAny),
    }

    match serde_json::from_str(line) {
        Ok(ResidentQuery::Fingerprint(_)) => {
            "fingerprint unsupported outside a resident session".into()
        }
        Ok(ResidentQuery::CustodyTrace(_)) => {
            "custody trace unsupported outside a resident session".into()
        }
        Err(_) => e.to_string(),
    }
}

#[cfg(feature = "viewer")]
fn action_stream<C: serde::de::DeserializeOwned>(
    mut send: impl FnMut(C, &mut dyn Write) -> Result<serde_json::Result<()>, String>,
) -> io::Result<ExitCode> {
    lines(|line, out| {
        let action = serde_json::from_str(line).map_err(|e| resident_query_error(line, e))?;
        send(action, out)
    })
}

fn journal() -> io::Result<ExitCode> {
    use std::io::Read;
    const LIMIT: usize = 2 << 20;
    let mut session = Session::recording()?;
    let mut input = io::stdin().lock();
    let records = std::iter::from_fn(|| {
        let mut line = Vec::new();
        match input
            .by_ref()
            .take(LIMIT as u64 + 1)
            .read_until(b'\n', &mut line)
        {
            Ok(0) => None,
            Ok(n) if n > LIMIT && !line.ends_with(b"\n") => {
                Some(input.skip_until(b'\n').map(|_| line))
            }
            Ok(_) => Some(Ok(line)),
            Err(error) => Some(Err(error)),
        }
    });
    responses(records, |line, out| {
        let line = line.strip_suffix(b"\n").unwrap_or(&line);
        if line.len() > LIMIT {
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
            let command = serde_json::from_str(line).map_err(|e| e.to_string())?;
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
    responses(io::stdin().lock().lines(), |line, out| send(&line, out))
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
