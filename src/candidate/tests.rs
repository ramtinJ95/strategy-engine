use super::*;
use crate::{Reply, Session, traffic::allocations::ALLOCATIONS};
use std::cell::Cell;

thread_local! {
    pub(crate) static SNAPSHOTS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static GRAPH_BUILDS: Cell<usize> = const { Cell::new(0) };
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
fn impact_builds_one_graph_per_filter_and_solves_once_per_lane() {
    use crate::traffic::Control::{Avoid, Hold, Release};
    use crate::traffic::impact::CandidateImpact;
    use serde_json::json;

    // Either half of the bridge can be avoided independently.
    let mut scene = include_str!("../../scenes/diversion.jsonl").lines();
    let mut map: serde_json::Value = serde_json::from_str(scene.next().unwrap()).unwrap();
    map["plan"]["roads"]["bridge"] = json!([[-4, 0], [0, 0]]);
    map["plan"]["roads"]["second"] = json!([[0, 0], [4, 0]]);
    let mut session = Session::default();
    session
        .execute(serde_json::from_value(map).unwrap())
        .unwrap();
    let Command::Traffic { mut flows } = serde_json::from_str(scene.next().unwrap()).unwrap()
    else {
        unreachable!()
    };
    flows.resize(6, flows[0].clone());
    flows[0].count = 1;
    session.execute(Command::Traffic { flows }).unwrap();

    let check = |session: &mut Session, rows, builds| {
        SNAPSHOTS.set(0);
        GRAPH_BUILDS.set(0);
        SOLVES.set(0);
        let edit = CandidateEdit::Remove { id: "ridge".into() };
        let Reply::CandidateImpact(CandidateImpact::Evaluated { lanes, .. }) =
            session.execute(Command::CandidateImpact { edit }).unwrap()
        else {
            panic!("expected an evaluated preview");
        };
        assert_eq!(lanes.len(), rows);
        assert_eq!(SNAPSHOTS.get(), 1, "scratch layouts");
        assert_eq!(SOLVES.get(), 6, "shortest paths for {rows} rows");
        assert_eq!(GRAPH_BUILDS.get(), builds, "graph builds for {rows} rows");
    };
    check(&mut session, 6, 1);
    // bridge, unfiltered, second, bridge, unfiltered, second.
    for (lane, road) in [(0, "bridge"), (2, "second"), (3, "bridge"), (5, "second")] {
        for action in [Hold, Avoid(road.into()), Release] {
            session.execute(Command::Convoy { lane, action }).unwrap();
        }
    }
    session.execute(Command::Step { ticks: 300 }).unwrap();
    check(&mut session, 6, 3);
    session
        .execute(Command::RoadClosure {
            id: "bridge".into(),
            action: crate::ClosureAction::Close,
        })
        .unwrap();
    // Lane 1 now has two cohorts, but still only one candidate route.
    check(&mut session, 7, 3);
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
