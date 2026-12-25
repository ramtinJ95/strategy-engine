//! Strict analysis is a separate process, only at explicit Apply.
#![forbid(unsafe_code)]

// tests/luau_binding.rs includes this file by path, so it takes the
// agreement with the checker from beside it, not from the engine.
#[path = "abi.rs"]
#[allow(dead_code)]
pub(super) mod abi;

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// `source` is the definitions, a zero byte and the module. A refusal is the
/// checker's first complaint, with its line.
pub(super) fn check(cmd: &mut Command, source: &str, limit: Duration) -> Result<(), String> {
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
    let (send, reply) = mpsc::channel();
    std::thread::spawn(move || {
        let read = (|| {
            stdin.write_all(&module)?;
            drop(stdin);
            let mut bytes = Vec::new();
            stdout.take(512).read_to_end(&mut bytes)?;
            Ok::<_, std::io::Error>(bytes)
        })();
        let _ = send.send(read);
    });
    let Ok(read) = reply.recv_timeout(limit) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("checker timed out".into());
    };
    // Its stdout is closed, so the checker has finished.
    let status = child.wait().map_err(|_| "checker wait failed")?;
    if !matches!(status.code(), Some(0 | 2)) {
        return Err("checker failed".into());
    }
    let bytes = read.map_err(|_| "checker read failed")?;
    match status.code() {
        Some(2) => Err(String::from_utf8_lossy(&bytes).trim_end().into()),
        _ if bytes.strip_suffix(b"\n") == Some(abi::CHECKED.as_bytes()) => Ok(()),
        _ => Err("checker mismatch".into()),
    }
}
