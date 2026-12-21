#![forbid(unsafe_code)]
#[path = "../../../src/dispatch/check.rs"]
mod client;

use std::process::Command;
use std::time::Duration;

const HELPER: &str = env!("CARGO_BIN_EXE_dispatch-check");
const LIMIT: Duration = Duration::from_secs(10);

fn probe(cmd: &mut Command, limit: Duration) -> Result<(), &'static str> {
    client::check(
        cmd,
        "--!strict\nlocal x: DispatchV1 = function() return 1 end\nreturn x",
        limit,
    )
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
        client::check(
            &mut Command::new(HELPER),
            "--!strict\nlocal x: DispatchV1 = false",
            LIMIT
        ),
        Err("strict type check failed")
    );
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
