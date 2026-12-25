#![allow(dead_code)]

use serde_json::Value;
use strategy_engine::{Command, Session};

pub fn send(s: &mut Session, input: Value) -> Value {
    serde_json::to_value(s.execute(serde_json::from_value(input).unwrap()).unwrap()).unwrap()
}

pub fn send_lines(s: &mut Session, text: &str) {
    for line in text.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
}

pub fn step(s: &mut Session, ticks: u32) {
    s.execute(Command::Step { ticks }).unwrap();
}

pub fn reject(s: &mut Session, input: Value, reason: &str) {
    let err = s
        .execute(serde_json::from_value(input.clone()).unwrap())
        .unwrap_err();
    assert!(err.contains(reason), "{input}: {err}");
}

pub fn reject_err(s: &mut Session, input: Value) -> String {
    s.execute(serde_json::from_value(input).unwrap())
        .unwrap_err()
}

pub fn scene(text: &str) -> Session {
    let mut s = Session::default();
    send_lines(&mut s, text);
    s
}
