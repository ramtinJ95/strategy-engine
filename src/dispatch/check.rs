//! Strict analysis is a separate process, only at explicit Apply.
#![forbid(unsafe_code)]

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(super) fn check(cmd: &mut Command, source: &str, limit: Duration) -> Result<(), &'static str> {
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "checker unavailable")?;
    // Bound the read as well as the wait. Even a wrong executable that
    // leaves a descendant holding stdout open must not block this client.
    let module = source.as_bytes().to_vec();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let reply = std::thread::spawn(move || {
        stdin.write_all(&module)?;
        drop(stdin);
        let mut bytes = Vec::new();
        stdout.take(128).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let error = loop {
        if start.elapsed() >= limit {
            break "checker timed out";
        }
        match child.try_wait() {
            Ok(Some(status)) if status.code() == Some(2) => return Err("strict type check failed"),
            Ok(Some(status)) if !status.success() => return Err("checker failed"),
            Ok(Some(_)) if reply.is_finished() => {
                return match reply.join() {
                    Ok(Ok(bytes)) if bytes == b"dispatch-check/2 Luau 0.748 DispatchV1 ok\n" => {
                        Ok(())
                    }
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
