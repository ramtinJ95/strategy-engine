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

#[test]
fn recovery_refuses_progression_before_reserving_or_switching() {
    let mut scene = include_str!("../../../progression.jsonl").lines();
    let root = fixture(scene.next().unwrap(), false);
    let mut a = Agent::new(&root);
    a.ok(parse(scene.next().unwrap()));
    a.ok(json!({"op":"step","ticks":1}));
    let before = a.ok(json!({"op":"fingerprint"}));
    for cmd in [recover("create"), recover("resume"), replace(1)] {
        let reason = "cannot open recovery: checkpoint does not support progression";
        assert_eq!(parse(&a.refusal(cmd, reason))["error"], reason);
        assert_eq!(a.ok(json!({"op":"fingerprint"})), before);
        assert!(!root.0.join("street/saves").exists());
    }
    // The original, replay-only session can still save.
    assert_eq!(a.ok(save("plain", 0))["target"], cursor(1, 0));
}

#[test]
fn recovery_refuses_weather_and_closures_before_start_and_at_the_limit() {
    let mut scene = include_str!("../../../progression.jsonl").lines();
    let plan = weather_map(scene.next().unwrap());
    let root = fixture(&plan, false);
    let mut a = Agent::new(&root);
    a.ok(recover("create"));
    for started in [false, true] {
        if started {
            a.ok(parse(scene.next().unwrap()));
            a.ok(json!({"op":"step","ticks":240}));
        }
        let before = status(&mut a);
        for (request, reason) in [
            (rain(), "checkpoint does not support set_weather"),
            (
                json!({"op":"road_closure","id":"market","action":"close"}),
                "road_closure unsupported in recorded sessions",
            ),
        ] {
            assert_eq!(parse(&a.refusal(request, reason))["error"], reason);
            assert_eq!(status(&mut a), before);
            assert_eq!(
                a.ok(json!({"op":"inspect"}))["environment"]["weather"],
                calm()
            );
        }
    }
    assert_eq!(flush(&mut a)["target"], cursor(240, 0));
}

#[test]
fn recovery_preserves_the_manual_fork_and_flushes_only_dirty_work_at_eof() {
    let root = fixture(STREET, false);
    let saves = root.0.join("street/saves");
    let file = saves.join("@recovery.sqlite");
    let manual = saves.join("recovery.sqlite");
    let mut live = scene(STREET);
    let mut a = Agent::new(&root);
    let opened = a.ok(recover("create"));
    assert_eq!(opened["paused"], true);
    assert_eq!(
        opened["recovery"],
        json!({
            "slot":"@recovery","revision":0,"target":null,"current":null,"dirty":false,"due":false
        })
    );
    assert_eq!(flush(&mut a), opened["recovery"]);
    a.same(&mut live, orders());
    a.refusal(super::save("recovery", 0), "save with checkpoint:true");
    assert!(!manual.exists());
    assert_eq!(flush(&mut a)["revision"], 1);
    let durable = fs::read(&file).unwrap();
    let mut save = checkpoint(0);
    save["slot"] = json!("recovery");
    a.same(&mut live, json!({"op":"step","ticks":120}));
    assert_eq!(a.ok(save.clone())["target"], cursor(120, 0));
    a.same(&mut live, convoy("hold"));
    save["expected_revision"] = json!(1);
    assert_eq!(a.ok(save)["revision"], 2);
    let frozen = fs::read(&manual).unwrap();
    assert!(fs::read(&file).unwrap() == durable);
    let dirty = status(&mut a);
    assert_eq!(
        dirty,
        json!({"slot":"@recovery","revision":1,"target":cursor(0,0),
                            "current":cursor(120,1),"due":true,"dirty":true})
    );
    for (cmd, reason) in [
        (
            json!({"op":"open_scenario","revision":"street"}),
            "flush recovery before switching",
        ),
        (recover("resume"), "flush recovery before switching"),
        (open("recovery"), "manual load requires"),
        (open("@recovery"), "1..64 ASCII"),
        (super::save("@recovery", 0), "1..64 ASCII"),
        (
            json!({"op":"set_time","minute":600}),
            "checkpoint does not support set_time",
        ),
        (
            json!({"op":"track_distance"}),
            "checkpoint does not support track_distance",
        ),
        (json!({"op":"clear_motion"}), "one delivery"),
        (json!({"op":"reset"}), "one delivery"),
        (orders(), "one delivery"),
    ] {
        a.refusal(cmd, reason);
        assert_eq!(status(&mut a), dirty);
        a.same(&mut live, json!({"op":"fingerprint"}));
        assert!(fs::read(&file).unwrap() == durable);
        assert!(fs::read(&manual).unwrap() == frozen);
    }
    a.same(&mut live, convoy("release"));
    a.same(&mut live, json!({"op":"reorder","request":0,"units":1}));
    a.same(
        &mut live,
        json!({"op":"restock","stock":{"site":"store","good":"grain","units":1}}),
    );
    drop(a); // No explicit flush after tick zero.
    let after = fs::read(&file).unwrap();
    assert!(after != durable);
    {
        let db = Connection::open(&file).unwrap();
        let (name, rev, direct, trace, cp): (String, i64, i64, Vec<u8>, Vec<u8>) = db
            .query_one(
                "SELECT slot,revision,direct,trace,checkpoint FROM generation CROSS JOIN journal",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!((name.as_str(), rev, direct), ("@recovery", 2, 1));
        let base: Value = serde_json::from_slice(&trace).unwrap();
        assert_eq!(base["format"], 2);
        assert_eq!(base["target"], cursor(120, 4));
        assert_eq!(base["folds"]["reordered"][0], 1);
        assert_eq!(base["folds"]["restocked"][0], 1);
        assert!(base.get("events").is_none());
        assert_eq!(
            serde_json::from_slice::<Value>(&cp).unwrap()["cursor"],
            base["target"]
        );
    }
    let mut b = Agent::new(&root);
    let loaded = b.ok(recover("resume"));
    assert_eq!(loaded["paused"], true);
    assert_eq!(loaded["restored"]["checked"], 2);
    assert_eq!(loaded["restored"]["checkpoint"], cursor(120, 4));
    let clean = status(&mut b);
    assert_eq!(clean["revision"], 2);
    assert_eq!(clean["target"], cursor(120, 4));
    assert_eq!(clean["current"], clean["target"]);
    assert_eq!(flush(&mut b), clean);
    let fp = b.same(&mut live, json!({"op":"fingerprint"}));
    assert_eq!(
        loaded["restored"]["fingerprint"]["sections"],
        fp["sections"]
    );
    drop(b);
    assert!(fs::read(&file).unwrap() == after);
    let mut b = Agent::new(&root);
    b.ok(recover("resume"));
    let mut manual_reader = Agent::new(&root);
    assert_eq!(manual_reader.ok(open("recovery"))["target"], cursor(120, 1));
    for _ in 0..4 {
        b.same(&mut live, json!({"op":"step","ticks":240}));
        b.same(&mut live, json!({"op":"fingerprint"}));
        flush(&mut b);
    }
    let turn = b.same(&mut live, json!({"op":"step","ticks":40}));
    assert_eq!(turn["tick"], 1120);
    assert_eq!(turn["lanes"][0]["returning"], true);
    drop(b);
    assert!(fs::read(&manual).unwrap() == frozen);
}

#[test]
fn recovery_reservation_without_a_trial_can_be_reclaimed_but_not_resumed() {
    let root = fixture(STREET, false);
    let mut a = Agent::new(&root);
    a.ok(recover("create"));
    drop(a);
    let mut b = Agent::new(&root);
    b.refusal(recover("resume"), "no committed recovery");
    assert_eq!(b.ok(recover("create"))["recovery"]["revision"], 0);
    b.ok(orders());
    assert_eq!(flush(&mut b)["revision"], 1);
}

#[test]
fn recovery_replacement_needs_consent_the_exact_revision_and_exclusive_ownership() {
    let root = fixture(STREET, false);
    let file = root.0.join("street/saves/@recovery.sqlite");
    let mut a = Agent::new(&root);
    let mut b = Agent::new(&root);
    let mut live = scene(STREET);
    b.same(&mut live, orders());
    b.same(&mut live, json!({"op":"step","ticks":30}));
    b.ok(checkpoint(0));
    let manual = root.0.join("street/saves/grain.sqlite");
    let frozen = fs::read(&manual).unwrap();
    a.ok(recover("create"));
    b.reject(&mut live, recover("create"), "slot busy");
    a.ok(orders());
    a.ok(json!({"op":"step","ticks":20}));
    flush(&mut a);
    let first = fs::read(&file).unwrap();
    b.reject(&mut live, recover("resume"), "slot busy");
    b.reject(&mut live, replace(1), "slot busy");
    drop(a);
    b.reject(&mut live, recover("create"), "recovery exists");
    b.reject(&mut live, replace(2), "expected 2, actual 1");
    assert!(fs::read(&file).unwrap() == first);
    assert!(fs::read(&manual).unwrap() == frozen);
    // Previous session still owns its writer, not just its traffic.
    assert_eq!(b.ok(checkpoint(1))["revision"], 2);
    let replacement = b.ok(replace(1));
    assert_eq!(replacement["recovery"]["current"], Value::Null);
    assert_eq!(replacement["recovery"]["revision"], 1);
    assert!(replacement.get("restored").is_none());
    drop(b);
    assert!(fs::read(&file).unwrap() == first);
    let mut c = Agent::new(&root);
    c.ok(replace(1));
    c.ok(walkers());
    assert!(fs::read(&file).unwrap() == first);
    assert_eq!(flush(&mut c)["revision"], 2);
    c.ok(json!({"op":"open_scenario","revision":"street","record":true}));
    c.refusal(json!({"op":"flush_recovery"}), "recovery is not enabled");
    let loaded = c.ok(recover("resume"));
    assert_eq!(loaded["recovery"]["target"], cursor(0, 0));
    assert_eq!(c.ok(json!({"op":"census"}))["total"], 8);
}

#[test]
fn invalid_recovery_requests_and_foreign_databases_never_switch_the_live_trial() {
    let root = fixture(STREET, false);
    let dir = root.0.join("street/saves");
    let mut a = Agent::new(&root);
    let mut live = scene(STREET);
    a.same(&mut live, orders());
    let mut disabled = recover("create");
    disabled["record"] = json!(false);
    let mut wrong = recover("resume");
    wrong["expected_revision"] = json!(1);
    for (request, reason) in [
        (disabled, "recovery requires record:true"),
        (wrong, "expected_revision requires recovery:create"),
        (json!({"op":"recovery_status"}), "recovery is not enabled"),
        (recover("replay"), "expected recovery create or resume"),
        (recover("resume"), "cannot open recovery"),
    ] {
        a.reject(&mut live, request, reason);
        assert!(!dir.exists());
    }
    for bad in [Value::Null, json!({"create":null}), json!(true)] {
        let mut req = recover("create");
        req["recovery"] = bad;
        a.refusal(req, "recovery create or resume");
        assert!(!dir.exists());
    }
    a.ok(checkpoint(0));
    drop(a);
    let file = dir.join("@recovery.sqlite");
    let other = dir.join("grain.sqlite");
    let bytes = fs::read(&other).unwrap();
    fs::write(&file, &bytes).unwrap();
    let mut agent = Agent::new(&root);
    for request in [recover("resume"), replace(1)] {
        agent.refusal(request, "wrong slot identity");
        assert!(fs::read(&file).unwrap() == bytes);
    }
    fs::remove_file(&file).unwrap();
    fs::hard_link(&other, &file).unwrap();
    agent.refusal(recover("create"), "linked slot file");
    assert!(fs::read(&other).unwrap() == bytes);
}

#[test]
fn recovery_preserves_the_legacy_array_open_diagnostic() {
    let root = fixture(STREET, false);
    // Only one-element arrays pass the initial Operation decode.
    let array = r#"["open_scenario"]"#;
    let input = format!("{array}\n{array:<1025}\n  {array}\n");
    let expected = concat!(
        r#"{"result":"error","error":"invalid length 0, expected struct variant ScenarioCommand::OpenScenario with 2 elements"}"#,
        "\n"
    );
    assert_eq!(replies(Some(&root.0), &input, false), [expected; 3]);
}

#[test]
fn recovery_input_is_bounded_before_tagged_decode_without_limiting_legacy_opens() {
    let root = fixture(STREET, false);
    let mut huge = recover("create");
    huge["recovery"] = json!(vec![0; 4096]);
    let padded = |request: Value, len: usize| format!("{:<len$}\n", request.to_string());
    let legacy = json!({"op":"open_scenario","revision":"street"});
    let input = [
        padded(legacy, 4096),
        padded(recover("create"), 1025),
        padded(huge, 0),
        format!("  {}", padded(recover("create"), 1022)),
        padded(json!({"op":"flush_recovery"}), 1025),
        padded(json!({"op":"recovery_status"}), 1025),
    ]
    .concat();
    let lines = replies(Some(&root.0), &input, false);
    assert_eq!(parse(&lines[0])["result"], "opened");
    for i in [1, 2, 4, 5] {
        assert_eq!(parse(&lines[i])["error"], "recovery request exceeds 1 KiB");
    }
    assert_eq!(parse(&lines[3])["recovery"]["revision"], 0);

    for (field, expected) in [
        ("recovery", "recovery create or resume"),
        ("expected_revision", "u64"),
    ] {
        let request = json!({"op":"open_scenario","revision":"street",field:null});
        let input = format!("{request}\n{}", padded(request.clone(), 1025));
        let lines = replies(Some(&root.0), &input, false);
        assert_eq!(
            parse(&lines[0])["error"],
            format!("invalid type: null, expected {expected}")
        );
        assert_eq!(parse(&lines[1])["error"], "recovery request exceeds 1 KiB");
    }
}

#[test]
fn recovery_flush_failure_preserves_the_watermark_and_eof_reports_it() {
    use std::io::Read;
    let root = fixture(STREET, false);
    let file = root.0.join("street/saves/@recovery.sqlite");
    let side = file.with_extension("sqlite-shm");
    let mut a = Agent::new(&root);
    a.ok(recover("create"));
    a.ok(orders());
    flush(&mut a);
    let original = fs::read(&file).unwrap();
    a.ok(json!({"op":"step","ticks":10}));
    let before = status(&mut a);
    fs::write(&side, b"foreign").unwrap();
    a.refusal(
        json!({"op":"flush_recovery"}),
        "cannot flush recovery: unexpected slot sidecar",
    );
    assert_eq!(status(&mut a), before);
    assert!(fs::read(&file).unwrap() == original);
    fs::remove_file(&side).unwrap();
    let next = flush(&mut a);
    assert_eq!(next["revision"], 2);
    assert_eq!(next["target"], cursor(10, 0));
    drop(a);
    let saved = fs::read(&file).unwrap();
    let mut b = Agent::spawn(
        Command::new(crate::ENGINE)
            .arg("--scenario")
            .arg(&root.0)
            .stderr(Stdio::piped()),
    );
    b.ok(recover("resume"));
    b.ok(convoy("hold"));
    fs::write(&side, b"foreign").unwrap();
    let mut errors = b.0.stderr.take().unwrap();
    b.2 = true; // No command failed: only the clean-exit barrier can report this.
    drop(b);
    let mut error = String::new();
    errors.read_to_string(&mut error).unwrap();
    assert!(
        error.contains("cannot flush recovery: unexpected slot sidecar"),
        "{error}"
    );
    assert!(fs::read(&file).unwrap() == saved);
    assert_eq!(fs::read(&side).unwrap(), b"foreign");
    fs::remove_file(&side).unwrap();
    assert_eq!(Agent::new(&root).ok(recover("resume"))["recovery"], next);
}
