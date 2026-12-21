use super::*;
use crate::{Reply, Session, traffic::allocations::ALLOCATIONS};
use std::cell::Cell;

thread_local! {
    pub(crate) static SNAPSHOTS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static SOLVES: Cell<usize> = const { Cell::new(0) };
}

fn diversion() -> Session {
    let mut session = Session::default();
    for line in include_str!("../../scenes/diversion.jsonl").lines() {
        session
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    session
}

#[test]
fn candidate_route_shares_one_snapshot_and_one_solve() {
    let mut session = diversion();
    let line = include_str!("../../tests/traces/candidate-route.jsonl")
        .lines()
        .next()
        .unwrap();
    let command = serde_json::from_str(line).unwrap();
    SNAPSHOTS.set(0);
    SOLVES.set(0);
    let Reply::CandidateRoute(CandidateRoute::Routed { forecast, .. }) =
        session.execute(command).unwrap()
    else {
        panic!("expected a trip via the ridge");
    };
    assert_eq!(forecast.distance, 35.);
    assert_eq!(SNAPSHOTS.get(), 1, "snapshots");
    assert_eq!(SOLVES.get(), 1, "shortest paths");
}

#[test]
fn candidate_refusals_allocate_only_the_error_not_a_world() {
    let mut session = diversion();
    for (edit, reason) in [
        (
            r#"{"op":"site","id":"new","center":[90,90],"size":[3,3]}"#,
            "candidate edit requires an existing site to replace",
        ),
        (
            r#"{"op":"remove","id":"mill"}"#,
            "candidate edit can only remove a road",
        ),
    ] {
        let edit: CandidateEdit = serde_json::from_str(edit).unwrap();
        for cmd in [
            Command::CandidateRoute {
                edit: edit.clone(),
                from: "bakery".into(),
                to: "mill".into(),
                speed: 2.,
                width: 0.8,
                height: 1.8,
            },
            Command::CandidateImpact { edit },
        ] {
            // Parsing and command construction are outside this count. Cloning
            // even one nonempty road or site map would exceed the one String.
            ALLOCATIONS.set(0);
            let error = session.execute(cmd).unwrap_err();
            let allocations = ALLOCATIONS.get();
            assert_eq!(error, reason);
            assert_eq!(allocations, 1, "{reason}");
        }
    }
}
