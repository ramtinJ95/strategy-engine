use serde::Serialize;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use strategy_engine::{Command, Session};

#[derive(Serialize)]
struct ErrorReply<'a> {
    result: &'static str,
    error: &'a str,
}

fn main() -> io::Result<ExitCode> {
    let args: Vec<_> = std::env::args().skip(1).collect();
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
                    "usage: strategy-engine --drive [--compact] [MAP.json|SCENE.jsonl] or --drive --schema"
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
                    "usage: strategy-engine --viewer [MAP.json|SCENE.jsonl] [--screenshot FILE.png]"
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
        serde_json::to_writer(io::stdout().lock(), &schemars::schema_for!(Command))?;
        println!();
        return Ok(ExitCode::SUCCESS);
    }
    if !args.is_empty() {
        eprintln!("usage: strategy-engine [--schema]  (reads JSON Lines from stdin)");
        #[cfg(feature = "viewer")]
        eprintln!("       strategy-engine --viewer [MAP.json|SCENE.jsonl] [--screenshot FILE.png]");
        #[cfg(feature = "viewer")]
        eprintln!(
            "       strategy-engine --drive [--compact] [MAP.json|SCENE.jsonl] or --drive --schema"
        );
        return Ok(ExitCode::from(2));
    }

    let mut session = Session::default();
    stream(|cmd, out| {
        session
            .execute(cmd)
            .map(|reply| serde_json::to_writer(out, &reply))
    })
}

fn stream<C: serde::de::DeserializeOwned>(
    mut send: impl FnMut(C, &mut dyn Write) -> Result<serde_json::Result<()>, String>,
) -> io::Result<ExitCode> {
    let mut output = io::stdout().lock();
    let mut status = ExitCode::SUCCESS;
    for line in io::stdin().lock().lines() {
        let line = line?;
        let reply = serde_json::from_str::<C>(&line)
            .map_err(|e| e.to_string())
            .and_then(|cmd| send(cmd, &mut output));
        match reply {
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
