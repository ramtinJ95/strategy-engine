use super::{Action, Driver, Frame, Source};
use crate::{Command, Reply, Session, viewer::Editor};

fn check(frame: Frame<'_>, session: &mut Session, open: bool) {
    let Reply::Fingerprint(expected) = session.execute(Command::Fingerprint {}).unwrap() else {
        unreachable!()
    };
    let t = frame.traffic.unwrap();
    assert_eq!(t.tick, expected.tick);
    assert_eq!(t.fingerprint(frame.world.unwrap()), expected);
    assert!(!frame.view.playing);
    let labels: Vec<_> = frame.view.labels.iter().map(|(s, _)| s.as_str()).collect();
    let shown: Vec<_> = labels
        .iter()
        .copied()
        .filter(|s| {
            s.starts_with('#')
                || s.starts_with("Active tickets ·")
                || s.starts_with("Recent events ·")
        })
        .collect();
    if !open {
        assert!(shown.is_empty());
        return;
    }
    let trace = serde_json::to_value(
        session
            .execute(Command::CustodyTrace {
                since: None,
                limit: None,
            })
            .unwrap(),
    )
    .unwrap();
    assert!(labels.contains(&format!("Delivery custody · tick {}", trace["tick"]).as_str()));
    let mut wanted = Vec::new();
    for (name, key) in [("Active tickets", "active"), ("Recent events", "events")] {
        let rows = trace[key].as_array().unwrap();
        wanted.push(format!("{name} · {}", rows.len()));
        for row in rows {
            let ticket = &row["ticket"];
            let text = |name: &str| row[name].as_str().unwrap();
            let holder = |name| {
                let mut role = text(name).to_owned();
                role[..1].make_ascii_uppercase();
                role
            };
            wanted.push(format!(
                "#{} · t{} · R{} · {}/{}/{} · {} {} · {}[{}] → {}[{}] · {} · {} → {}",
                row["sequence"],
                row["tick"],
                row["resident"],
                ticket["request"],
                ticket["unit"],
                ticket["attempt"],
                row["quantity"],
                text("good"),
                text("source"),
                row["source_bin"],
                text("destination"),
                row["destination_bin"],
                text("stage").replace('_', " "),
                holder("previous"),
                holder("next")
            ));
        }
    }
    assert_eq!(shown, wanted);
}

#[test]
#[ignore = "offscreen delivery panel; requires a wgpu adapter"]
fn delivery_panel_matches_session_across_pickup_and_credit() {
    let street = include_str!("../../../tests/dispatch/working-street.jsonl")
        .lines()
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");
    let key = |k: &str| Action::Key {
        key: k.into(),
        hold: 0,
    };
    for tick in [30, 1119] {
        let source = format!("{street}\n{{\"op\":\"step\",\"ticks\":{}}}", tick - 1);
        let mut session = Session::default();
        for line in source.lines() {
            session
                .execute(serde_json::from_str(line).unwrap())
                .unwrap();
        }
        let editor = Editor::load(&source).unwrap();
        let mut driver =
            Driver::from_source(Source::Editor(Box::new(editor)), crate::TICK_HZ, false).unwrap();
        check(
            driver.execute(Action::Observe {}).unwrap(),
            &mut session,
            false,
        );
        check(
            driver
                .execute(Action::Click {
                    label: "Delivery requests".into(),
                })
                .unwrap(),
            &mut session,
            true,
        );
        session.execute(Command::Step { ticks: 1 }).unwrap();
        check(driver.execute(key("N")).unwrap(), &mut session, true);
        check(driver.execute(key("F7")).unwrap(), &mut session, false);
        check(driver.execute(key("F7")).unwrap(), &mut session, true);
    }
}
