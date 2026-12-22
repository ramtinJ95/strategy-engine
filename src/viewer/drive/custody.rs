use super::{Action, Driver, Frame, Source};
use crate::{Command, Reply, Session, viewer::Editor};

#[track_caller]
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
                text("previous"),
                text("next")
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
    let click = |label: &str| Action::Click {
        label: label.into(),
    };
    // Clicking read-only text inside the popup keeps it open; outside closes it.
    let tap = |driver: &Driver, text: &str| {
        let (_, at) = driver.labels.iter().find(|(s, _)| s == text).unwrap();
        Action::Drag { from: *at, to: *at }
    };
    let requests = "Delivery requests  F7";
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
            driver.frame(Action::Observe {}).unwrap(),
            &mut session,
            false,
        );
        check(driver.frame(click(requests)).unwrap(), &mut session, true);
        session.execute(Command::Step { ticks: 1 }).unwrap();
        check(driver.frame(key("N")).unwrap(), &mut session, true);
        check(driver.frame(key("F7")).unwrap(), &mut session, false);
        check(driver.frame(key("F7")).unwrap(), &mut session, true);
        let heading = format!("Delivery custody · tick {tick}");
        let at = tap(&driver, &heading);
        check(driver.frame(at).unwrap(), &mut session, true);
        // The two store workers reserve in roster order at tick 0. After
        // R1 picks up at 30, the second reservation is unique to history.
        let row =
            "#1 · t0 · R1 · 0/1/1 · 1 grain · store[0] → mill[1] · reserved · source → source";
        let at = tap(&driver, row);
        check(driver.frame(at).unwrap(), &mut session, true);
        check(driver.frame(click(requests)).unwrap(), &mut session, false);
        check(driver.frame(click(requests)).unwrap(), &mut session, true);
        let at = tap(&driver, "STRATEGY ENGINE");
        check(driver.frame(at).unwrap(), &mut session, false);
    }
}

#[test]
#[ignore = "offscreen delivery panel; requires a wgpu adapter"]
fn delivery_panel_distinguishes_evicted_active_tickets() {
    let map = include_str!("../../../scenes/supply.jsonl")
        .lines()
        .next()
        .unwrap();
    // At tick 0 every carrier reserves, then R0 picks up. Fill the 4096
    // events exactly, then evict the first two reservations in the next run.
    for (count, wrapped, sequence) in [(4095, false, "1"), (4097, true, "—")] {
        let order = serde_json::json!({"op":"supply","plan":{
            "crews":[{"home":"mill","count":count}],
            "stock":[{"site":"mill","good":"grain","units":count}],
            "requests":[{"from":"mill","to":"store","good":"grain","units":count}]
        }});
        let editor = Editor::load(&format!("{map}\n{order}")).unwrap();
        let trace = editor
            .session
            .traffic()
            .unwrap()
            .custody_trace(None, None)
            .unwrap();
        assert_eq!(trace.truncated, wrapped);
        assert_eq!(trace.active[1].event.resident, 1);
        assert_eq!(trace.active[1].sequence, (!wrapped).then_some(1));
        let mut driver =
            Driver::from_source(Source::Editor(Box::new(editor)), crate::TICK_HZ, false).unwrap();
        let frame = driver
            .frame(Action::Click {
                label: "Delivery requests  F7".into(),
            })
            .unwrap();
        let labels = &frame.view.labels;
        let banner = labels
            .iter()
            .find(|(s, _)| s.starts_with("History truncated"))
            .map(|(s, _)| s.as_str());
        assert_eq!(
            banner,
            wrapped.then_some("History truncated · oldest retained #2")
        );
        let row = format!(
            "#{sequence} · t0 · R1 · 0/1/1 · 1 grain · mill[0] → store[1] · reserved · source → source"
        );
        assert!(labels.iter().any(|(s, _)| s == &row), "{row}");
    }
}
