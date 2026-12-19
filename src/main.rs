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
        return Ok(ExitCode::from(2));
    }

    let mut session = Session::default();
    let mut output = io::stdout().lock();
    let mut status = ExitCode::SUCCESS;
    for line in io::stdin().lock().lines() {
        let line = line?;
        let reply = serde_json::from_str::<Command>(&line)
            .map_err(|e| e.to_string())
            .and_then(|cmd| session.execute(cmd));
        match reply {
            Ok(reply) => serde_json::to_writer(&mut output, &reply)?,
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
