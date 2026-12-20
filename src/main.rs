use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use strategy_engine::{
    Command, Session, regions,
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
                if !serde_json::from_str::<Operation>(line).is_ok_and(|tag| {
                    matches!(
                        tag.op.as_str(),
                        "travel"
                            | "step"
                            | "traffic"
                            | "step_census"
                            | "fingerprint"
                            | "custody_trace"
                    )
                }) {
                    return e.to_string();
                }
                match serde_json::from_str(line) {
                    Ok(
                        Command::Travel { .. }
                        | Command::Step { .. }
                        | Command::Traffic { .. }
                        | Command::StepCensus { .. },
                    ) => "streamed sessions cannot start or step a trial; use a resident session"
                        .into(),
                    other => decode_error(other, e),
                }
            })?;
            world
                .execute(action)
                .map(|reply| serde_json::to_writer(out, &reply))
        });
    }
    #[cfg(feature = "viewer")]
    if args.first().is_some_and(|s| s == "--drive") {
        use strategy_engine::viewer::drive::{Action, Driver};
        let (compact, rest) = match &args[1..] {
            [flag, rest @ ..] if flag == "--compact" => (true, rest),
            rest => (false, rest),
        };
        let path = match rest {
            [] => None,
            [flag] if !compact && flag == "--schema" => {
                serde_json::to_writer(io::stdout().lock(), &schemars::schema_for!(Action))?;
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
        return stream(|action, out| {
            let summary = compact && !matches!(action, Action::Inspect {});
            let reply = driver.execute(action)?;
            Ok(if summary {
                serde_json::to_writer(out, &reply.compact())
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
                    "describe_scenario" | "open_scenario" | "region"
                )
            }) {
                let command = serde_json::from_str(line).map_err(|e| e.to_string())?;
                let Candidate::Resident(session) = &mut active else {
                    return Err("bake-only scenario requires a region action".into());
                };
                return Ok(serde_json::to_writer(out, &session.execute(command)?));
            }
            let (result, manifest) = match serde_json::from_str(line).map_err(|e| e.to_string())? {
                DescribeScenario { revision, bake } => {
                    ("described", scenario.describe_with_bake(&revision, bake)?)
                }
                OpenScenario { revision } => {
                    let (candidate, manifest) = scenario.candidate(&revision)?;
                    active = candidate;
                    ("opened", manifest)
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
    let mut session = Session::default();
    if let [flag, file] = args.as_slice()
        && flag == "--support-fixture"
        && !file.starts_with('-')
    {
        session
            .load_support_fixture_file(file.as_ref())
            .map_err(io::Error::other)?;
    } else if !args.is_empty() {
        eprintln!("usage: strategy-engine [--schema]  (reads JSON Lines from stdin)");
        eprintln!("       strategy-engine --support-fixture FILE.json");
        eprintln!("       strategy-engine --scenario DIR or --scenario --schema");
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

    stream(|cmd, out| {
        session
            .execute(cmd)
            .map(|reply| serde_json::to_writer(out, &reply))
    })
}

fn stream<C: serde::de::DeserializeOwned>(
    mut send: impl FnMut(C, &mut dyn Write) -> Result<serde_json::Result<()>, String>,
) -> io::Result<ExitCode> {
    lines(|line, out| {
        serde_json::from_str::<C>(line)
            .map_err(|e| decode_error(serde_json::from_str(line), e))
            .and_then(|cmd| send(cmd, out))
    })
}

fn decode_error(command: serde_json::Result<Command>, e: serde_json::Error) -> String {
    // Survey and viewer protocols do not accept resident queries.
    // Keep their action schemas closed and explain this mismatch.
    match command {
        Ok(Command::Fingerprint {}) => "fingerprint unsupported outside a resident session".into(),
        Ok(Command::CustodyTrace { .. }) => {
            "custody trace unsupported outside a resident session".into()
        }
        _ => e.to_string(),
    }
}

fn lines(
    mut send: impl FnMut(&str, &mut dyn Write) -> Result<serde_json::Result<()>, String>,
) -> io::Result<ExitCode> {
    let mut output = io::stdout().lock();
    let mut status = ExitCode::SUCCESS;
    for line in io::stdin().lock().lines() {
        match send(&line?, &mut output) {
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
