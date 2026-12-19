use serde::Serialize;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use strategy_engine::{Command, World};

#[derive(Serialize)]
struct ErrorReply<'a> {
    result: &'static str,
    error: &'a str,
}

fn main() -> io::Result<ExitCode> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["--schema"] {
        serde_json::to_writer(io::stdout().lock(), &schemars::schema_for!(Command))?;
        println!();
        return Ok(ExitCode::SUCCESS);
    }
    if !args.is_empty() {
        eprintln!("usage: strategy-engine [--schema]  (reads JSON Lines from stdin)");
        return Ok(ExitCode::from(2));
    }

    let mut world = World::default();
    let mut output = io::stdout().lock();
    let mut status = ExitCode::SUCCESS;
    for line in io::stdin().lock().lines() {
        let line = line?;
        let reply = serde_json::from_str::<Command>(&line)
            .map_err(|e| e.to_string())
            .and_then(|cmd| world.execute(cmd).map_err(str::to_owned));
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
