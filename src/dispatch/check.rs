//! Strict analysis is a separate process, only at explicit Apply.
#![forbid(unsafe_code)]

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `source` is the definitions, a zero byte and the module. A refusal is the
/// checker's first complaint, with its line.
pub(super) fn check(cmd: &mut Command, source: &str, limit: Duration) -> Result<(), String> {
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
        stdout.take(512).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let error = loop {
        if start.elapsed() >= limit {
            break "checker timed out";
        }
        match child.try_wait() {
            Ok(Some(status)) if !matches!(status.code(), Some(0 | 2)) => {
                return Err("checker failed".into());
            }
            Ok(Some(status)) if reply.is_finished() => {
                let Ok(Ok(bytes)) = reply.join() else {
                    return Err("checker read failed".into());
                };
                return match status.code() {
                    Some(2) => Err(String::from_utf8_lossy(&bytes).trim_end().into()),
                    _ if bytes == b"dispatch-check/3 Luau 0.748 ok\n" => Ok(()),
                    _ => Err("checker mismatch".into()),
                };
            }
            Err(_) => break "checker wait failed",
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    Err(error.into())
}
