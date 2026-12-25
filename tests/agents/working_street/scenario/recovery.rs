use super::*;

fn recover(mode: &str) -> Value {
    json!({"op":"open_scenario","revision":"street","record":true,"recovery":mode})
}

fn replace(expected: u64) -> Value {
    let mut request = recover("create");
    request["expected_revision"] = json!(expected);
    request
}

fn status(agent: &mut Agent) -> Value {
    agent.ok(json!({"op":"recovery_status"}))["recovery"].take()
}

fn flush(agent: &mut Agent) -> Value {
    agent.ok(json!({"op":"flush_recovery"}))["recovery"].take()
}

fn cursor(tick: u64, seq: u64) -> Value {
    json!({"epoch":1,"tick":tick,"last_applied_seq":seq})
}

fn expect_error(agent: &mut Agent, cmd: Value) {
    let reply = parse(&agent.send(&cmd));
    assert_eq!(reply["result"], "error", "{cmd}: {reply}");
    agent.2 = true;
}

#[test]
fn recovery_create_commit_and_resume_round_trip() {
    let root = fixture(STREET, false);
    let mut live = scene(STREET);
    let mut a = Agent::new(&root);
    let opened = a.ok(recover("create"));
    assert_eq!(opened["paused"], true);
    assert_eq!(opened["recovery"]["revision"], 0);
    assert_eq!(opened["recovery"]["dirty"], false);

    a.same(&mut live, orders());
    assert_eq!(flush(&mut a)["revision"], 1);
    a.same(&mut live, json!({"op":"step","ticks":120}));
    let mut manual = checkpoint(0);
    manual["slot"] = json!("recovery");
    assert_eq!(a.ok(manual)["target"], cursor(120, 0));

    a.same(&mut live, convoy("hold"));
    a.same(&mut live, convoy("release"));
    a.same(&mut live, json!({"op":"reorder","request":0,"units":1}));
    a.same(
        &mut live,
        json!({"op":"restock","stock":{"site":"store","good":"grain","units":1}}),
    );
    assert_eq!(status(&mut a)["dirty"], true);
    drop(a); // Dirty work flushes automatically at EOF.

    let mut b = Agent::new(&root);
    let loaded = b.ok(recover("resume"));
    assert_eq!(loaded["paused"], true);
    assert_eq!(loaded["restored"]["checkpoint"], cursor(120, 4));
    let clean = status(&mut b);
    assert_eq!(clean["revision"], 2);
    assert_eq!(clean["dirty"], false);
    assert_eq!(clean["target"], cursor(120, 4));
    let fp = b.same(&mut live, json!({"op":"fingerprint"}));
    assert_eq!(
        loaded["restored"]["fingerprint"]["sections"],
        fp["sections"]
    );

    // Manual checkpoint remains independent and readable while recovery advances.
    let mut reader = Agent::new(&root);
    assert_eq!(reader.ok(open("recovery"))["target"], cursor(120, 0));
    for _ in 0..4 {
        b.same(&mut live, json!({"op":"step","ticks":240}));
        flush(&mut b);
    }
    let turn = b.same(&mut live, json!({"op":"step","ticks":40}));
    assert_eq!(turn["tick"], 1120);
    assert_eq!(turn["lanes"][0]["returning"], true);
}

#[test]
fn recovery_requires_flush_before_switch_and_consent_to_replace() {
    let root = fixture(STREET, false);
    // An uncommitted reservation without a trial cannot be resumed, only reclaimed.
    let mut a = Agent::new(&root);
    a.ok(recover("create"));
    drop(a);
    let mut a = Agent::new(&root);
    expect_error(&mut a, recover("resume"));
    assert_eq!(a.ok(recover("create"))["recovery"]["revision"], 0);
    a.ok(orders());
    assert_eq!(flush(&mut a)["revision"], 1);

    // Dirty progress blocks switching scenarios until explicitly flushed.
    a.ok(json!({"op":"step","ticks":20}));
    assert_eq!(status(&mut a)["dirty"], true);
    expect_error(&mut a, json!({"op":"open_scenario","revision":"street"}));
    expect_error(&mut a, recover("resume"));

    // Exclusive ownership prevents a second writer from creating, resuming, or replacing.
    let mut b = Agent::new(&root);
    expect_error(&mut b, recover("create"));
    expect_error(&mut b, recover("resume"));
    expect_error(&mut b, replace(1));

    assert_eq!(flush(&mut a)["revision"], 2);
    a.ok(json!({"op":"open_scenario","revision":"street","record":true}));
    drop(a);

    // Replacing a committed recovery slot requires the matching revision.
    expect_error(&mut b, recover("create"));
    expect_error(&mut b, replace(99));
    let replaced = b.ok(replace(2));
    assert_eq!(replaced["recovery"]["revision"], 2);
    b.ok(walkers());
    assert_eq!(flush(&mut b)["revision"], 3);
    drop(b);

    let mut c = Agent::new(&root);
    assert_eq!(c.ok(recover("resume"))["recovery"]["target"], cursor(0, 0));
    assert_eq!(c.ok(json!({"op":"census"}))["total"], 8);
}

#[test]
fn invalid_recovery_requests_are_rejected() {
    let root = fixture(STREET, false);
    let mut a = Agent::new(&root);
    let mut live = scene(STREET);
    a.same(&mut live, orders());
    let before = a.same(&mut live, json!({"op":"fingerprint"}));

    let mut no_record = recover("create");
    no_record["record"] = json!(false);
    let mut bad_resume = recover("resume");
    bad_resume["expected_revision"] = json!(1);
    for cmd in [
        no_record,
        bad_resume,
        json!({"op":"recovery_status"}),
        json!({"op":"flush_recovery"}),
        recover("resume"),
    ] {
        expect_error(&mut a, cmd);
    }
    assert_eq!(a.same(&mut live, json!({"op":"fingerprint"})), before);
    drop(a);

    // Progression, weather edits, and road closures are rejected in recovery mode.
    let mut prog = include_str!("../../../progression.jsonl").lines();
    let plan = prog.next().unwrap();
    let prog_root = fixture(plan, false);
    let mut p = Agent::new(&prog_root);
    expect_error(&mut p, recover("create"));
    drop(p);

    let weather_root = fixture(&weather_map(plan), false);
    let mut w = Agent::new(&weather_root);
    w.ok(recover("create"));
    let initial = status(&mut w);
    expect_error(&mut w, rain());
    expect_error(
        &mut w,
        json!({"op":"road_closure","id":"market","action":"close"}),
    );
    assert_eq!(status(&mut w), initial);
    assert_eq!(
        w.ok(json!({"op":"inspect"}))["environment"]["weather"],
        calm()
    );
}
