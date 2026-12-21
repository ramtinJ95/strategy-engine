//! Opt-in authoring commands. This stream owns no live candidate or save slot.
use serde::Deserialize;
use std::{io, process::ExitCode};
use strategy_engine::scenario::{AuthoredDescription, Scenario};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Query {
    DescribeAuthored {
        revision: String,
    },
    VerifyAuthored {
        revision: String,
        expected: AuthoredDescription,
    },
}

const LIMIT: usize = 4096;

fn authored_records(input: impl io::BufRead) -> impl Iterator<Item = io::Result<Vec<u8>>> {
    super::bounded_records(input, LIMIT)
}

pub(super) fn run(args: &[String]) -> io::Result<ExitCode> {
    if args == ["--schema"] {
        serde_json::to_writer(io::stdout().lock(), &schemars::schema_for!(Query))?;
        println!();
        return Ok(ExitCode::SUCCESS);
    }
    let [dir] = args else { return usage() };
    if dir.starts_with('-') {
        return usage();
    }
    let scenario = match Scenario::new(dir.as_ref()) {
        Ok(scenario) => scenario,
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
            eprintln!("{e}");
            return usage();
        }
        Err(e) => return Err(e),
    };

    // Allow room for CRLF without charging either byte to the JSON payload.
    let records = authored_records(io::stdin().lock());
    super::responses(records, |line, out| {
        let line = line
            .strip_suffix(b"\r\n")
            .or_else(|| line.strip_suffix(b"\n"))
            .unwrap_or(&line);
        if line.len() > LIMIT {
            return Err("authored input exceeds 4096 bytes".into());
        }
        // Only the envelope and expected pins can be objects. No valid key,
        // revision or digest contains these delimiters. Bound nesting before
        // buffering a tagged enum and reject serde's positional struct form.
        if line.contains(&b'[') || line.iter().filter(|&&b| b == b'{').count() > 2 {
            return Err("invalid authored command".into());
        }
        let query = serde_json::from_slice(line).map_err(|_| "invalid authored command")?;
        let (result, description) = match query {
            Query::DescribeAuthored { revision } => {
                ("described", scenario.describe_authored(&revision)?)
            }
            Query::VerifyAuthored { revision, expected } => {
                ("verified", scenario.verify_authored(&revision, &expected)?)
            }
        };
        Ok(serde_json::to_writer(
            out,
            &serde_json::json!({ "result": result, "description": description }),
        ))
    })
}

fn usage() -> io::Result<ExitCode> {
    eprintln!("usage: strategy-engine --authored DIR or --authored --schema");
    Ok(ExitCode::from(2))
}

#[test]
fn oversized_authored_record_does_not_buffer_the_tail() {
    use super::test_alloc::{LIVE, PEAK};

    let next = br#"{"op":"describe_authored","revision":"v1"}"#;
    let mut input = vec![b' '; 65536];
    input.extend_from_slice(b"\r\n");
    input.extend_from_slice(next);
    let mut lines = authored_records(input.as_slice());
    LIVE.set(0);
    PEAK.set(0);
    let first = lines.next().unwrap().unwrap();
    assert_eq!(first.len(), 4096 + 2);
    assert!(PEAK.get() < 8192);
    assert_eq!(lines.next().unwrap().unwrap().as_slice(), next);
    assert!(lines.next().is_none());
}
