mod authored;
#[cfg(test)]
mod test_alloc;

use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use strategy_engine::{
    Command, Session, regions,
    scenario::{self, Scenario},
};

#[derive(Serialize)]
struct ErrorReply<'a> {
    result: &'static str,
    error: &'a str,
}

#[cfg(feature = "viewer")]
const VIEWER_USAGE: &str = "strategy-engine --viewer [MAP.json|SCENE.jsonl|MAP.sqlite|--slot DIR REV SLOT] [--screenshot FILE.png]";
#[cfg(feature = "viewer")]
const DRIVE_USAGE: &str = "strategy-engine --drive [--compact] [MAP.json|SCENE.jsonl|MAP.sqlite|--slot DIR REV SLOT] or --drive --schema";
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

fn main() -> io::Result<ExitCode> {
    let args: Vec<_> = std::env::args().skip(1).collect();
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
        let count = regions::bake_scene(&input, file.as_ref(), !options.is_empty())
            .map_err(io::Error::other)?;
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
                resident_query_error(line, e, source)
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
                Err(error) => return Err(resident_query_error(line, error, QuerySource::Viewer)),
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
        serde_json::to_writer(
            io::stdout().lock(),
            &strategy_engine::journal::JournalQuery::schema(),
        )?;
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
        serde_json::to_writer(io::stdout().lock(), &scenario::ScenarioCommand::schema())?;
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
        let mut host = scenario::Host::new(scenario);
        let status = lines(|line, out| host.execute(line, out))?;
        host.finish().map_err(io::Error::other)?;
        return Ok(status);
    }
    #[cfg(feature = "luau-dispatch")]
    if let [flag, file] = args.as_slice()
        && flag == "--apply-dispatch"
    {
        return Ok(dispatch_draft(file.as_ref()).unwrap_or_else(refused_draft));
    }
    let mut session = Session::default();
    if !args.is_empty() {
        eprintln!("usage: strategy-engine [--schema]  (reads JSON Lines from stdin)");
        #[cfg(feature = "luau-dispatch")]
        eprintln!(
            "       strategy-engine --apply-dispatch FILE.luau (runs adjacent FILE.jsonl, then stdin)"
        );
        eprintln!("       strategy-engine --scenario DIR or --scenario --schema");
        eprintln!("       strategy-engine --journal [--schema]");
        eprintln!(
            "       strategy-engine --bake-regions [--navigation] SCENE.jsonl NEW.sqlite (generate, then road lines)"
        );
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
        let cmd = serde_json::from_str(line).map_err(|e| e.to_string())?;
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
    let query = match query_tag(line) {
        Some(Query::Fingerprint) => "fingerprint",
        Some(Query::CustodyTrace) if !navigation => "custody trace",
        Some(Query::CandidateRoute) if streamed => "candidate route",
        Some(Query::CandidateImpact) if streamed => "candidate impact",
        _ => return e.to_string(),
    };
    strategy_engine::resident_only(query)
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum Query {
    Fingerprint,
    CustodyTrace,
    CandidateRoute,
    CandidateImpact,
    #[serde(other)]
    Other,
}

impl Query {
    fn named(op: &str) -> Self {
        use serde::de::IntoDeserializer;
        let op: serde::de::value::StrDeserializer<serde::de::value::Error> = op.into_deserializer();
        Self::deserialize(op).unwrap_or(Self::Other)
    }
}

fn query_tag(line: &str) -> Option<Query> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let op = match &value {
        serde_json::Value::Object(map) => map.get("op")?.as_str()?,
        serde_json::Value::Array(items) => items.first()?.as_str()?,
        _ => return None,
    };
    Some(Query::named(op))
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
        session.execute_journal(line, out)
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

    #[test]
    fn navigation_refuses_resident_candidate_routes() {
        let line = r#"{"op":"candidate_route"}"#;
        let error = serde_json::from_str::<regions::Action>(line).unwrap_err();
        assert_eq!(
            resident_query_error(line, error, QuerySource::Navigation),
            "candidate route unsupported outside a resident session"
        );
    }
}
