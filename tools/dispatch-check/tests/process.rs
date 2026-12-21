//! Only a smoke client. No gameplay or user scripts cross this boundary.
#![forbid(unsafe_code)]

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const HELPER: &str = env!("CARGO_BIN_EXE_dispatch-check");
const LIMIT: Duration = Duration::from_secs(10);

fn probe(cmd: &mut Command, limit: Duration) -> Result<(), &'static str> {
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "checker unavailable")?;
    // Bound the read as well as the wait. Even a wrong executable that
    // leaves a descendant holding stdout open must not block this client.
    let stdout = child.stdout.take().unwrap();
    let reply = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(128).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let error = loop {
        if start.elapsed() >= limit {
            break "checker timed out";
        }
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => return Err("checker failed"),
            Ok(Some(_)) if reply.is_finished() => {
                return match reply.join() {
                    Ok(Ok(bytes)) if bytes == b"dispatch-check/1 Luau 0.748 ok\n" => Ok(()),
                    Ok(Ok(_)) => Err("checker mismatch"),
                    _ => Err("checker read failed"),
                };
            }
            Err(_) => break "checker wait failed",
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    Err(error)
}

#[test]
fn reported_luau_version_requires_the_compared_checker_sources() {
    // Luck doesn't expose the Luau tag. Repeat the source comparison in
    // docs/testing.md before accepting a new release or version string.
    let package = include_str!("../Cargo.lock")
        .split("[[package]]")
        .find(|p| p.contains("name = \"luck_type_checker\""))
        .unwrap();
    assert!(package.contains("version = \"0.7.0\""));
    assert!(package.contains(
        "checksum = \"090c1d94177c8c2f1bfa7fff078f43dd64145317708d76263a7c5ca5fb892caa\""
    ));
}

#[test]
fn only_the_expected_healthy_checker_passes() {
    // On a loaded Mac the first launch spent over 10 s in dyld before
    // main. Require a valid cold reply too, then test the normal deadline.
    assert_eq!(
        probe(&mut Command::new(HELPER), Duration::from_secs(60)),
        Ok(())
    );
    assert_eq!(probe(&mut Command::new(HELPER), LIMIT), Ok(()));
    assert_eq!(
        probe(&mut Command::new(format!("{HELPER}/missing")), LIMIT),
        Err("checker unavailable")
    );
    assert_eq!(
        probe(&mut Command::new(HELPER), Duration::ZERO),
        Err("checker timed out")
    );

    // The test harness is a portable wrong executable: either a successful
    // but unrelated listing, or a failed process with no valid reply.
    let exe = std::env::current_exe().unwrap();
    assert_eq!(
        probe(Command::new(&exe).arg("--list"), LIMIT),
        Err("checker mismatch")
    );
    assert_eq!(
        probe(Command::new(exe).arg("--invalid-option"), LIMIT),
        Err("checker failed")
    );
}
