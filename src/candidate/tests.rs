use super::*;
use crate::{Reply, Session};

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
fn candidate_route_evaluates_diversion_without_mutating_world() {
    let mut session = diversion();
    let before = serde_json::to_vec(&session.world).unwrap();
    let line = include_str!("../../tests/traces/candidate-route.jsonl")
        .lines()
        .next()
        .unwrap();
    let command = serde_json::from_str(line).unwrap();
    let Reply::CandidateRoute(CandidateRoute::Routed { forecast, .. }) =
        session.execute(command).unwrap()
    else {
        panic!("expected a trip via the ridge");
    };
    assert_eq!(forecast.distance, 35.);
    assert_eq!(serde_json::to_vec(&session.world).unwrap(), before);
}

#[test]
fn impact_evaluates_lanes_across_avoid_filters_and_closures() {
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

    let check = |session: &mut Session, rows| {
        let edit = CandidateEdit::Remove { id: "ridge".into() };
        let Reply::CandidateImpact(CandidateImpact::Evaluated { lanes, .. }) =
            session.execute(Command::CandidateImpact { edit }).unwrap()
        else {
            panic!("expected an evaluated preview");
        };
        assert_eq!(lanes.len(), rows);
    };
    check(&mut session, 6);
    for (lane, road) in [(0, "bridge"), (2, "second"), (3, "bridge"), (5, "second")] {
        for action in [Hold, Avoid(road.into()), Release] {
            session.execute(Command::Convoy { lane, action }).unwrap();
        }
    }
    session.execute(Command::Step { ticks: 300 }).unwrap();
    check(&mut session, 6);
    session
        .execute(Command::RoadClosure {
            id: "bridge".into(),
            action: crate::ClosureAction::Close,
        })
        .unwrap();
    // Lane 1 now has two cohorts, producing an additional impact row.
    check(&mut session, 7);
}

#[test]
fn candidate_refusals_reject_invalid_targets() {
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
            assert_eq!(session.execute(cmd).unwrap_err(), reason);
        }
    }
}
