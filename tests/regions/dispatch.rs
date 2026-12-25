use serde_json::json;
use std::{fs::File, process::Command};
use strategy_engine::Session;

#[test]
fn crews_claim_in_order_from_the_remaining_grain() {
    let mut s = Session::default();
    let map = include_str!("../../scenes/supply.jsonl")
        .lines()
        .next()
        .unwrap();
    s.execute(serde_json::from_str(map).unwrap()).unwrap();
    let orders = include_str!("../dispatch/competing.jsonl");
    let start = s.execute(serde_json::from_str(orders).unwrap()).unwrap();
    let start = serde_json::to_value(start).unwrap();
    // Crew 0 (three people) fills the store's two-unit request. Crew 1
    // has two people but just 3 - 2 = 1 grain left for the bakery's five.
    for (crew, units, remaining) in [(0, 2, 0), (1, 1, 4)] {
        let lane = &start["lanes"][crew];
        assert_eq!(lane["delivery"]["request"], crew);
        assert_eq!(lane["active"], units);
        assert_eq!(start["supply"]["requests"][crew]["unclaimed"], remaining);
    }
    let bins = |mill, store, bakery| {
        json!([
            {"site":"mill","good":"grain","units":mill},
            {"site":"store","good":"grain","units":store},
            {"site":"bakery","good":"grain","units":bakery}
        ])
    };
    assert_eq!(start["supply"]["stock"], bins(0, 0, 0));
    let end = s
        .execute(strategy_engine::Command::Step { ticks: 3600 })
        .unwrap();
    let end = serde_json::to_value(end).unwrap();
    assert_eq!(end["status"], "shortage");
    assert_eq!(end["supply"]["stock"], bins(0, 2, 1));
}

#[test]
fn working_street_matches_native_stdout() {
    // Captured from f81ff309, release. Compare the entire stream, including LF.
    let expected = std::fs::read("tests/dispatch/working-street.stdout.jsonl").unwrap();
    for workers in ["1", "4"] {
        let out = Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
            .env("STRATEGY_WORKERS", workers)
            .stdin(File::open("tests/dispatch/working-street.jsonl").unwrap())
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), expected.len());
        let mismatch = out.stdout.iter().zip(&expected).position(|(a, b)| a != b);
        assert_eq!(
            mismatch, None,
            "first differing byte, worker setting {workers}"
        );
    }
}
