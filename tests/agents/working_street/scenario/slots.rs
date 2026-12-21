use super::super::{check_balance, check_store_crew, delivery};
use super::json as parse;
use super::{STREET, TempDir, orders, replies, scene};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdout, Command, Stdio},
};
use strategy_engine::{Session, regions};

#[path = "recovery.rs"]
mod recovery;
#[cfg(feature = "viewer")]
#[path = "viewer.rs"]
mod viewer;

fn fixture(source: &str, bake: bool) -> TempDir {
    let root = TempDir::new("scenario");
    let dir = root.0.join("street");
    fs::create_dir(&dir).unwrap();
    let plan = json!({"op":"map","plan":scene(source).world});
    fs::write(dir.join("plan.jsonl"), format!("{plan}\n")).unwrap();
    if bake {
        regions::bake_with_navigation(
            serde_json::from_value(parse(source)["recipe"].take()).unwrap(),
            &dir.join("regions.sqlite"),
        )
        .unwrap();
    }
    let describe = json!({"op":"describe_scenario","revision":"street","bake":bake});
    let reply = replies(Some(&root.0), &format!("{describe}\n"), true);
    fs::write(
        dir.join("manifest.json"),
        parse(&reply[0])["manifest"].to_string(),
    )
    .unwrap();
    root
}

fn save(name: &str, expected: u64) -> Value {
    json!({"op":"save_slot","slot":name,"expected_revision":expected})
}

fn open(name: &str) -> Value {
    json!({"op":"open_slot","slot":name})
}

fn convoy(action: &str) -> Value {
    json!({"op":"convoy","lane":0,"action":action})
}

struct Agent(Child, BufReader<ChildStdout>, bool);

impl Agent {
    fn spawn(command: &mut Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Self(child, out, false)
    }

    fn new(root: &TempDir) -> Self {
        let mut agent = Self::spawn(Command::new(crate::ENGINE).arg("--scenario").arg(&root.0));
        assert_eq!(
            agent.ok(json!({"op":"open_scenario","revision":"street","record":true}))["record"],
            true
        );
        agent
    }

    fn send(&mut self, cmd: &Value) -> String {
        writeln!(self.0.stdin.as_mut().unwrap(), "{cmd}").unwrap();
        let mut line = String::new();
        assert_ne!(self.1.read_line(&mut line).unwrap(), 0);
        line
    }

    fn ok(&mut self, cmd: Value) -> Value {
        let reply = parse(&self.send(&cmd));
        assert_ne!(reply["result"], "error", "{reply}");
        reply
    }

    fn same(&mut self, control: &mut Session, cmd: Value) -> Value {
        let reply = self.send(&cmd);
        let expected = control
            .execute(serde_json::from_value(cmd.clone()).unwrap())
            .unwrap();
        assert_eq!(
            reply,
            format!("{}\n", serde_json::to_string(&expected).unwrap()),
            "{cmd}"
        );
        parse(&reply)
    }

    fn refusal(&mut self, cmd: Value, reason: &str) -> String {
        let line = self.send(&cmd);
        let reply = parse(&line);
        assert!(
            reply["error"].as_str().is_some_and(|s| s.contains(reason)),
            "{reason}: {reply}"
        );
        self.2 = true;
        line
    }

    fn reject(&mut self, control: &mut Session, cmd: Value, reason: &str) -> String {
        let line = self.refusal(cmd, reason);
        for query in [
            json!({"op":"inspect"}),
            json!({"op":"step","ticks":0}),
            json!({"op":"fingerprint"}),
            json!({"op":"reorder","request":0,"units":1}),
            json!({"op":"step","ticks":1}),
        ] {
            self.same(control, query);
        }
        line
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let status = self.0.wait().unwrap();
        if !std::thread::panicking() {
            assert_eq!(status.code(), Some(i32::from(self.2)));
        }
    }
}

#[test]
fn remove_support_cannot_change_a_restored_slot() {
    let root = fixture(STREET, false);
    let mut live = Agent::new(&root);
    live.ok(orders());
    let target = live.ok(save("grain", 0))["target"].clone();
    assert_eq!(live.ok(open("grain"))["target"], target);
    let read = |live: &mut Agent| ["inspect", "fingerprint"].map(|op| live.send(&json!({"op":op})));
    let before = read(&mut live);
    assert!(before[0].contains("\"sites\"") && before[1].contains("\"combined\""));
    let why = "remove_support requires an unrecorded support fixture";
    let line = live.refusal(
        json!({"op":"remove_support","site":"rig","slot":"post"}),
        why,
    );
    assert_eq!(parse(&line)["error"], why);
    assert_eq!(read(&mut live), before);
    assert_eq!(live.ok(open("grain"))["target"], target);
    assert_eq!(read(&mut live), before);
}

#[test]
fn road_closure_is_refused_before_and_after_a_slot_restore() {
    let root = fixture(STREET, false);
    let mut live = Agent::new(&root);
    for action in ["close", "open"] {
        let cmd = json!({"op":"road_closure","id":"market","action":action});
        let reply = parse(&live.send(&cmd));
        live.2 = true;
        assert_eq!(
            reply,
            json!({"result":"error","error":"road_closure unsupported in recorded sessions"})
        );
        if action == "close" {
            live.ok(orders());
            live.ok(json!({"op":"step","ticks":160}));
            live.ok(save("grain", 0));
            live.ok(open("grain"));
        }
    }
    let before = live.send(&json!({"op":"fingerprint"}));
    live.ok(save("grain", 1));
    live.ok(open("grain"));
    assert_eq!(live.send(&json!({"op":"fingerprint"})), before);
}

#[test]
fn candidate_route_and_impact_preserve_a_reopened_slot_and_its_journal() {
    let run = |query: Option<Value>| {
        let root = fixture(STREET, false);
        let mut writer = Agent::new(&root);
        writer.ok(orders());
        writer.ok(json!({"op":"step","ticks":160}));
        writer.ok(save("grain", 0));
        drop(writer);
        let mut restored = Agent::new(&root);
        assert_eq!(restored.ok(open("grain"))["target"]["tick"], 160);
        if let Some(cmd) = query {
            let reply = restored.ok(cmd.clone());
            assert_eq!(reply["result"], cmd["op"]);
            assert!(matches!(
                reply["status"].as_str(),
                Some("routed" | "evaluated")
            ));
        }
        let fp = restored.send(&json!({"op":"fingerprint"}));
        let next = restored.send(&json!({"op":"step","ticks":1}));
        assert_eq!(parse(&next)["tick"], 161);
        restored.ok(save("grain", 1));
        drop(restored);
        // --scenario journals are stored as bytes in the slot, not exported
        // by a command. Compare the trace, not SQLite page allocation.
        let db = Connection::open(root.0.join("street/saves/grain.sqlite")).unwrap();
        let trace: Vec<u8> = db
            .query_one("SELECT trace FROM journal", [], |r| r.get(0))
            .unwrap();
        (fp, next, trace)
    };
    let control = run(None);
    let edit = json!({"op":"remove","id":"market"});
    for query in [
        json!({"op":"candidate_route","edit":edit,"from":"store","to":"mill","speed":2,"width":0.8,"height":1.8}),
        json!({"op":"candidate_impact","edit":edit}),
    ] {
        let (fp, next, trace) = run(Some(query));
        assert!(control.0 == fp, "slot fingerprint changed");
        assert!(control.1 == next, "next step changed");
        assert!(control.2 == trace, "slot journal changed");
    }
}

#[test]
fn slot_reopens_in_fresh_processes_between_orders_and_after_fuel() {
    let root = fixture(STREET, false);
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    let mut fuel = 0;
    let mut revision = 0;
    for (tick, cmd) in delivery() {
        fuel += u32::from(cmd["op"] == "restock");
        let state = live.same(&mut control, cmd);
        assert_eq!(state["tick"], tick);
        check_balance(&mut control, &state, tick, fuel);
        check_store_crew(&mut control, tick);
        if tick == 360 {
            live.same(&mut control, convoy("hold"));
        }
        let fp = live.same(&mut control, json!({"op":"fingerprint"}));
        assert_eq!(fp["sections"].as_object().unwrap().len(), 9);
        if tick == 360 || (tick == 9840 && fuel == 1) {
            let saved = live.ok(save("grain", revision));
            revision += 1;
            let target =
                json!({"epoch":1,"tick":tick,"last_applied_seq":if tick==360 {1} else {4}});
            assert_eq!(
                saved,
                json!({"result":"saved","slot":"grain","revision":revision,"target":target})
            );
            drop(live);
            live = Agent::new(&root);
            let restored = live.ok(open("grain"));
            assert_eq!(restored["paused"], true);
            assert_eq!(restored["target"], target);
            assert_eq!(restored["revision"], revision);
            assert_eq!(restored["fingerprint"]["sections"], fp["sections"]);
            for cmd in [
                json!({"op":"inspect"}),
                json!({"op":"step","ticks":0}),
                json!({"op":"fingerprint"}),
            ] {
                live.same(&mut control, cmd);
            }
        }
        if tick == 360 {
            live.same(&mut control, convoy("release"));
            live.same(&mut control, json!({"op":"set_time","minute":600}));
        }
    }
    assert_eq!(revision, 2);
    assert_eq!(live.ok(json!({"op":"census"}))["tick"], 11889);
}

// Rebind edited identities independently: they must fail even with a
// consistent generation seal. This fixture is "grain", revision 1.
fn reseal(db: &Connection) {
    let (manifest, head): (String, String) = db.query_one(
        "SELECT manifest,json_extract(CAST(trace AS TEXT),'$.head') FROM generation CROSS JOIN journal",
        [],
        |r| Ok((r.get(0)?,r.get(1)?)),
    ).unwrap();
    let mut hash = Sha256::new_with_prefix(b"strategy-engine/fingerprint\0");
    hash.update(2u32.to_le_bytes());
    for text in ["slot", "grain"] {
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text);
    }
    hash.update(1u64.to_le_bytes());
    for text in [manifest, head] {
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text);
    }
    let (trace, checkpoint): (Vec<u8>, Option<Vec<u8>>) = db
        .query_one("SELECT trace,checkpoint FROM journal", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    if let Some(bytes) = checkpoint {
        for data in [trace, bytes] {
            hash.update((data.len() as u64).to_le_bytes());
            hash.update(data);
        }
    }
    let seal: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    db.execute("UPDATE generation SET seal=?", [seal]).unwrap();
}

#[test]
fn slot_identity_damage_and_unsafe_names_leave_the_next_turn_unchanged() {
    let root = fixture(STREET, false);
    let dir = root.0.join("street");
    let path = dir.join("saves/grain.sqlite");
    let mut source = Agent::new(&root);
    source.ok(orders());
    for name in [
        "",
        "../grain",
        "a/b",
        "a\\b",
        "a.b",
        "grain?",
        "✕",
        &"a".repeat(65),
    ] {
        source.refusal(save(name, 0), "1..64 ASCII");
        source.refusal(open(name), "1..64 ASCII");
    }
    assert!(!dir.join("saves").exists());
    source.ok(json!({"op":"step","ticks":10}));
    source.ok(convoy("hold"));
    source.ok(save("grain", 0));
    drop(source);
    let pristine = fs::read(&path).unwrap();
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    live.same(&mut control, orders());
    live.same(&mut control, json!({"op":"step","ticks":17}));
    live.ok(save("other", 0));
    for (sql, reason) in [
        (
            "UPDATE generation SET manifest=json_set(manifest,'$.build','bad')",
            "slot build mismatch",
        ),
        (
            "UPDATE generation SET manifest=json_set(manifest,'$.revision','next')",
            "slot plan revision mismatch",
        ),
        (
            "UPDATE generation SET manifest=json_set(manifest,'$.fingerprint_version',0)",
            "slot fingerprint version mismatch",
        ),
        (
            "UPDATE generation SET manifest=json_set(manifest,'$.layout','bad')",
            "layout or bake mismatch",
        ),
        (
            "UPDATE generation SET revision=7",
            "slot generation mismatch",
        ),
        ("PRAGMA application_id=0", "slot application id"),
        ("PRAGMA user_version=1", "slot schema version"),
        ("PRAGMA user_version=9", "slot schema version"),
        ("CREATE TABLE extra(value)", "unexpected slot schema"),
        (
            "UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),'$.checks[2].sections.custody','wrong') AS BLOB)",
            "tick 10 seq 1 custody: expected wrong, actual",
        ),
        (
            "UPDATE journal SET trace=CAST(replace(CAST(trace AS TEXT),'\"lane\":0','\"lane\":1') AS BLOB)",
            "journal head mismatch",
        ),
        (
            "UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),'$.count',257) AS BLOB)",
            "event count",
        ),
        (
            "UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),'$.target.tick',11) AS BLOB)",
            "target mismatch",
        ),
        ("", "slot"),
    ] {
        fs::write(&path, &pristine).unwrap();
        if sql.is_empty() {
            fs::write(&path, &pristine[..pristine.len() / 2]).unwrap();
        } else {
            let db = Connection::open(&path).unwrap();
            db.execute_batch(sql).unwrap();
            if sql.starts_with("UPDATE generation SET manifest") {
                reseal(&db);
            }
        }
        let before = fs::read(&path).unwrap();
        live.reject(&mut control, open("grain"), reason);
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    // A failed load never hands off the old slot's exclusive connection.
    assert_eq!(live.ok(save("other", 1))["revision"], 2);
    assert_eq!(live.ok(open("other"))["revision"], 2);
    live.same(&mut control, json!({"op":"fingerprint"}));
}

#[test]
fn closed_slot_cannot_be_replaced_by_either_creator() {
    let root = fixture(STREET, false);
    let mut live = Agent::new(&root);
    live.ok(orders());
    live.ok(json!({"op":"step","ticks":37}));
    let fp = live.ok(json!({"op":"fingerprint"}));
    let saved = live.ok(save("a", 0));
    assert_eq!(saved["revision"], 1);
    live.ok(convoy("hold"));
    live.ok(save("b", 0));
    let path = root.0.join("street/saves/a.sqlite");
    let original = fs::read(&path).unwrap();
    let mut other = Agent::new(&root);
    other.ok(orders());
    for writer in [&mut live, &mut other] {
        writer.refusal(save("a", 0), "cannot create new slot:");
        assert!(fs::read(&path).unwrap() == original);
    }
    let restored = live.ok(open("a"));
    assert_eq!(restored["revision"], 1);
    assert_eq!(restored["target"], saved["target"]);
    assert_eq!(live.ok(json!({"op":"fingerprint"})), fp);
}

fn calm() -> Value {
    json!({"seed":0,"wind_cm_s":[0,0],"rain_permille":0})
}

fn rain() -> Value {
    json!({"op":"set_weather","weather":{"seed":7,"wind_cm_s":[-800,800],"rain_permille":1000}})
}

fn weather_map(plan: &str) -> String {
    let mut map = parse(plan);
    map["plan"]["environment"] = json!({"weather":calm()});
    map.to_string()
}

#[test]
fn weather_replays_at_the_delivery_tick_but_refuses_a_direct_checkpoint_after_an_edit() {
    let root = fixture(&weather_map(super::LIVE.lines().next().unwrap()), false);
    let mut live = Agent::new(&root);
    live.ok(orders());
    live.ok(json!({"op":"step","ticks":43}));
    live.ok(checkpoint(0));
    assert_eq!(live.send(&rain()), "{\"result\":\"applied\"}\n");
    assert_eq!(
        live.refusal(checkpoint(1), "checkpoint does not support set_weather"),
        "{\"result\":\"error\",\"error\":\"cannot save slot: checkpoint does not support set_weather\"}\n"
    );
    let fp = live.send(&json!({"op":"fingerprint"}));
    let saved = live.ok(save("wet", 0));
    assert_eq!(
        saved["target"],
        json!({"epoch":1,"tick":43,"last_applied_seq":1})
    );
    let next = live.send(&json!({"op":"step","ticks":1}));
    drop(live);
    let mut fresh = Agent::new(&root);
    let inspect = json!({"op":"inspect"});
    fresh.ok(open("grain"));
    assert_eq!(fresh.ok(inspect.clone())["environment"]["weather"], calm());
    fresh.ok(open("wet"));
    assert_eq!(
        fresh.ok(inspect)["environment"]["weather"],
        rain()["weather"]
    );
    assert_eq!(fresh.send(&json!({"op":"fingerprint"})), fp);
    assert_eq!(fresh.send(&json!({"op":"step","ticks":1})), next);
}

#[test]
fn weather_slot_rejects_bad_wind_before_replay() {
    let root = fixture(&weather_map(super::LIVE.lines().next().unwrap()), false);
    let mut live = Agent::new(&root);
    live.ok(orders());
    live.ok(rain());
    live.ok(save("grain", 0));
    drop(live);

    let path = root.0.join("street/saves/grain.sqlite");
    let mut fresh = Agent::new(&root);
    for (wind, reason) in [
        // The guard bounds the list and reads signed integers only.
        (
            "[0,1,2]",
            "slot journal wind_cm_s exceeds 2 entries at line 1 column 1004",
        ),
        (
            "[0,0.5]",
            "invalid type: floating point `0.5`, expected i16 at line 1 column 1003",
        ),
        // The typed weather decoder checks the permitted range.
        (
            "[0,801]",
            "wind_cm_s components must be in -800..=800 at line 1 column 1028",
        ),
    ] {
        let db = Connection::open(&path).unwrap();
        db.execute(
            "UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),
             '$.events[0].command.weather.wind_cm_s',json(?)) AS BLOB)",
            [wind],
        )
        .unwrap();
        drop(db);
        assert_eq!(
            parse(&fresh.refusal(open("grain"), reason))["error"],
            format!("cannot open slot: {reason}")
        );
    }
}

#[test]
fn slot_restore_uses_the_scenario_not_the_edited_world() {
    let root = fixture(STREET, false);
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    let inspect = json!({"op":"inspect"});
    let fingerprint = json!({"op":"fingerprint"});
    live.same(&mut control, orders());
    live.same(&mut control, json!({"op":"step","ticks":83}));
    let plan = live.send(&inspect);
    let fp = live.same(&mut control, fingerprint.clone());
    live.ok(save("grain", 0));

    live.ok(json!({"op":"remove","id":"tree1"}));
    live.ok(json!({"op":"set_time","minute":600}));
    let edited = live.send(&inspect);
    assert_ne!(edited, plan);
    live.refusal(open("missing"), "cannot open slot:");
    assert_eq!(live.send(&inspect), edited);
    let loaded = live.ok(open("grain"));
    assert_eq!(loaded["fingerprint"]["sections"], fp["sections"]);
    assert_eq!(live.send(&inspect), plan);
    live.same(&mut control, fingerprint.clone());
    live.same(&mut control, json!({"op":"step","ticks":17}));
    assert_eq!(live.ok(save("grain", 1))["revision"], 2);
    drop(live);
    let mut next = Agent::new(&root);
    assert_eq!(next.ok(open("grain"))["revision"], 2);
    next.same(&mut control, inspect);
    next.same(&mut control, fingerprint);
    next.same(&mut control, json!({"op":"step","ticks":1}));
}

#[test]
fn first_save_requires_an_empty_unclaimed_database() {
    let root = fixture(STREET, false);
    let mut live = Agent::new(&root);
    live.ok(orders());
    let dir = root.0.join("street/saves");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("a.sqlite");
    let refused = |agent: &mut Agent| {
        let before = fs::read(&path).unwrap();
        agent.refusal(save("a", 0), "cannot create new slot:");
        assert!(fs::read(&path).unwrap() == before);
    };
    for sql in [
        "CREATE TABLE foreign_data(value)",
        "PRAGMA application_id=42",
        "PRAGMA user_version=1",
    ] {
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        refused(&mut live);
        fs::remove_file(&path).unwrap();
    }
    fs::write(&path, b"not a database").unwrap();
    refused(&mut live);
    fs::write(&path, []).unwrap();
    #[cfg(unix)]
    {
        let alias = dir.join("alias.sqlite");
        fs::hard_link(&path, &alias).unwrap();
        refused(&mut live);
        fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        live.refusal(save("alias", 0), "cannot create new slot:");
        fs::remove_file(alias).unwrap();
    }
    let owner = Connection::open(&path).unwrap();
    owner.execute_batch("BEGIN EXCLUSIVE").unwrap();
    assert!(dir.join("a.sqlite-journal").is_file());
    live.refusal(save("a", 0), "unexpected slot sidecar");
    drop(owner);
    assert_eq!(live.ok(save("a", 0))["revision"], 1);
    drop(live);
    assert_eq!(Agent::new(&root).ok(open("a"))["revision"], 1);
}

#[test]
fn first_checkpoint_save_requires_an_empty_unclaimed_database() {
    let root = fixture(STREET, false);
    let walking = || {
        let mut agent = Agent::new(&root);
        agent.ok(walkers());
        agent.ok(json!({"op":"step","ticks":1}));
        agent
    };
    let mut live = walking();
    let dir = root.0.join("street/saves");
    let path = dir.join("grain.sqlite");
    let mut refused = |case: &str| {
        let before = fs::read(&path).unwrap();
        let reply = parse(&live.send(&checkpoint(0)));
        assert_eq!(
            reply["error"], "cannot save slot: cannot create new slot: File exists (os error 17)",
            "{case}: {reply}"
        );
        live.2 = true;
        assert!(fs::read(&path).unwrap() == before, "{case}: file changed");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "{case}: sidecar");
        fs::remove_file(&path).unwrap();
    };

    // Close the creator first: a writer lock would mask the emptiness check.
    for (case, cmd) in [("plain", save("grain", 0)), ("checkpoint", checkpoint(0))] {
        walking().ok(cmd);
        refused(case);
    }
    fs::write(&path, b"not a database").unwrap();
    refused("non-database");
    for sql in [
        "CREATE TABLE foreign_data(value)",
        "PRAGMA application_id=42",
        "PRAGMA user_version=1",
    ] {
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        refused(sql);
    }

    fs::write(&path, []).unwrap();
    let saved = live.ok(checkpoint(0));
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["target"]["tick"], 1);
    drop(live);
    let loaded = Agent::new(&root).ok(open("grain"));
    assert_eq!(loaded["checkpoint"], saved["target"]);
}

#[test]
fn slot_writers_are_exclusive_and_keep_conflicting_orders_isolated() {
    let root = fixture(STREET, false);
    let (mut a, mut b) = (Agent::new(&root), Agent::new(&root));
    let mut control = scene(STREET);
    a.ok(orders());
    b.same(&mut control, orders());
    a.ok(convoy("hold"));
    a.ok(save("first", 0));
    b.reject(&mut control, open("first"), "slot busy");
    drop(a);
    let mut a = Agent::new(&root);
    a.ok(open("first"));
    b.reject(&mut control, open("first"), "slot busy");
    b.same(&mut control, convoy("hold"));
    b.same(&mut control, convoy("release"));
    let right = b.same(&mut control, json!({"op":"fingerprint"}));
    b.ok(save("second", 0));
    b.reject(
        &mut control,
        save("second", 0),
        "slot revision mismatch: expected 0, actual 1",
    );
    let left = a.ok(json!({"op":"fingerprint"}));
    assert_eq!(
        b.ok(open("second"))["fingerprint"]["sections"],
        right["sections"]
    );
    assert_ne!(left["combined"], right["combined"]);
    drop((a, b));
    for (slot, fp) in [("first", left), ("second", right)] {
        let mut player = Agent::new(&root);
        let reply = player.ok(open(slot));
        assert_eq!(reply["revision"], 1);
        assert_eq!(reply["fingerprint"]["combined"], fp["combined"]);
        assert_eq!(
            player.ok(json!({"op":"fingerprint"}))["sections"],
            fp["sections"]
        );
    }
}

#[test]
fn slot_rejects_a_resealed_progression_checkpoint_on_restore() {
    let mut scene = include_str!("../../../progression.jsonl").lines();
    let plan = scene.next().unwrap();
    let traffic = parse(scene.next().unwrap());
    // At tick zero the walker state is identical. Pair the fixed-clock
    // snapshot with a real progression trace in the older full-trace format.
    let mut fixed = parse(plan);
    fixed["plan"]["environment"]
        .as_object_mut()
        .unwrap()
        .remove("progression");
    let donor = fixture(&fixed.to_string(), false);
    let mut source = Agent::new(&donor);
    source.ok(traffic.clone());
    source.ok(checkpoint(0));
    drop(source);
    let snapshot: Vec<u8> = Connection::open(donor.0.join("street/saves/grain.sqlite"))
        .unwrap()
        .query_one("SELECT checkpoint FROM journal", [], |r| r.get(0))
        .unwrap();

    let root = fixture(plan, false);
    let mut live = Agent::new(&root);
    live.ok(traffic);
    live.ok(save("grain", 0));
    drop(live);
    let path = root.0.join("street/saves/grain.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE journal SET checkpoint=?", [snapshot])
        .unwrap();
    db.execute("UPDATE generation SET direct=1", []).unwrap();
    reseal(&db);
    drop(db);
    let before = fs::read(&path).unwrap();
    let mut fresh = Agent::new(&root);
    fresh.refusal(open("grain"), "checkpoint does not support progression");
    assert_eq!(fs::read(path).unwrap(), before);
}

fn assert_recording_stop(s: &mut Agent, crossing: Value, limit: &str, revision: u64) {
    let fp = s.ok(json!({"op":"fingerprint"}));
    assert_eq!(
        s.refusal(crossing, "recording stopped"),
        format!(
            "{{\"result\":\"error\",\"error\":\"recording stopped: {limit}; command not applied\"}}\n"
        )
    );
    assert_eq!(s.ok(json!({"op":"fingerprint"})), fp);
    for cmd in [save("grain", revision), checkpoint(revision)] {
        assert_eq!(
            s.refusal(cmd, "cannot save stopped recording"),
            format!(
                "{{\"result\":\"error\",\"error\":\"cannot save slot: cannot save stopped recording: {limit}\"}}\n"
            )
        );
    }
}

#[test]
fn slot_stops_instead_of_retiring_a_replay_only_trial() {
    let mut scene = include_str!("../../../progression.jsonl").lines();
    let plan = scene.next().unwrap();
    let traffic = parse(scene.next().unwrap());
    let fixed = weather_map(plan);
    for (reason, order) in [
        ("progression", None),
        ("set_time", Some(json!({"op":"set_time","minute":600}))),
        ("track_distance", Some(json!({"op":"track_distance"}))),
        ("set_weather", Some(rain())),
    ] {
        let root = fixture(if order.is_some() { &fixed } else { plan }, false);
        let mut s = Agent::new(&root);
        s.ok(traffic.clone());
        if let Some(cmd) = order {
            s.ok(cmd);
        }
        let error = format!("cannot save slot: checkpoint does not support {reason}");
        assert_eq!(parse(&s.refusal(checkpoint(0), &error))["error"], error);
        s.ok(json!({"op":"step","ticks":60}));
        assert_eq!(parse(&s.refusal(checkpoint(0), &error))["error"], error);
        let step = json!({"op":"step_census","ticks":1});
        for _ in 1..256 {
            s.ok(step.clone());
        }
        let fp = s.ok(json!({"op":"fingerprint"}));
        assert_eq!(fp["tick"], 315);
        assert_eq!(s.ok(save("grain", 0))["revision"], 1);
        // Both live recording and replay restoration must keep the same limit.
        for _ in 0..2 {
            assert_recording_stop(&mut s, step.clone(), "256 clock stops", 1);
            let loaded = s.ok(open("grain"));
            assert_eq!(loaded["revision"], 1);
            assert_eq!(loaded["fingerprint"]["sections"], fp["sections"]);
        }
    }
}

#[test]
fn slot_stops_at_256_orders_for_early_and_crossing_replay_only_orders() {
    let root = fixture(&weather_map(super::LIVE.lines().next().unwrap()), false);
    let time = json!({"op":"set_time","minute":600});
    for (first, crossing) in [
        (time.clone(), convoy("release")),
        (json!({"op":"track_distance"}), convoy("release")),
        (rain(), convoy("release")),
        (convoy("hold"), time),
        (convoy("hold"), rain()),
    ] {
        let mut s = Agent::new(&root);
        s.ok(orders());
        s.ok(first);
        for _ in 1..256 {
            s.ok(convoy("hold"));
        }
        assert_recording_stop(&mut s, crossing, "256 orders", 0);
    }
}

#[test]
fn slot_stops_at_byte_and_tick_limits_after_weather_but_refuses_weather_after_retirement() {
    let root = fixture(&weather_map(super::LIVE.lines().next().unwrap()), false);
    let mut traffic = walkers();
    traffic["flows"][0]["interval_ticks"] = json!(3600);
    let mut s = Agent::new(&root);
    s.ok(traffic.clone());
    s.ok(rain());
    // The convoy alone fits; only its sum with the weather edit crosses.
    let crossing = json!({"op":"convoy","lane":0,"action":{"avoid":"a".repeat((256<<10)-64)}});
    assert!(crossing.to_string().len() <= 256 << 10);
    assert_recording_stop(&mut s, crossing, "256 KiB of orders", 0);
    drop(s);
    for early in [true, false] {
        let mut s = Agent::new(&root);
        s.ok(traffic.clone());
        if early {
            s.ok(rain());
        }
        for ticks in [3600, 3600, 3600, 1089] {
            s.ok(json!({"op":"step_census","ticks":ticks}));
        }
        let step = json!({"op":"step_census","ticks":1});
        if early {
            assert_recording_stop(&mut s, step, "11889 ticks", 0);
        } else {
            assert_eq!(s.ok(step)["tick"], 11890);
            let fp = s.ok(json!({"op":"fingerprint"}));
            assert_eq!(
                s.refusal(rain(), "checkpoint does not support set_weather"),
                "{\"result\":\"error\",\"error\":\"checkpoint does not support set_weather\"}\n"
            );
            assert_eq!(s.ok(json!({"op":"fingerprint"})), fp);
            let saved = s.ok(checkpoint(0));
            assert_eq!(saved["target"]["last_applied_seq"], 0);
            assert_eq!(
                s.ok(open("grain"))["fingerprint"]["sections"],
                fp["sections"]
            );
        }
    }
}

#[test]
fn slot_retires_full_journals_only_after_an_accepted_overflow() {
    let root = fixture(STREET, false);
    let mut s = Agent::new(&root);
    s.ok(orders());
    assert_eq!(
        s.refusal(rain(), "set_weather requires a map"),
        "{\"result\":\"error\",\"error\":\"set_weather requires a map with environment.weather\"}\n"
    );
    let saved = s.ok(save("grain", 0));
    let step = json!({"op":"step_census","ticks":1});
    for slot in ["orders", "stops", "ticks", "oversized"] {
        let overflow = if slot == "orders" {
            s.ok(orders());
            for _ in 0..256 {
                s.ok(convoy("hold"));
            }
            s.ok(save(slot, 0));
            s.refusal(
                json!({"op":"reorder","request":99,"units":1}),
                "unknown request",
            );
            s.refusal(
                json!({"op":"restock","stock":{"site":"unknown","good":"grain","units":1}}),
                "no request or process uses grain at unknown",
            );
            s.refusal(
                json!({"op":"convoy","lane":99,"action":"hold"}),
                "unknown lane 99",
            );
            let second = s.ok(save(slot, 1));
            assert_eq!(second["revision"], 2);
            assert_eq!(second["target"]["last_applied_seq"], 256);
            convoy("release")
        } else {
            s.ok(json!({"op":"traffic","flows":[{"from":"store","to":"mill","count":8,"interval_ticks":3600}]}));
            match slot {
                "stops" => {
                    for _ in 0..256 {
                        s.ok(step.clone());
                    }
                    step.clone()
                }
                "ticks" => {
                    for ticks in [3600, 3600, 3600, 1089] {
                        s.ok(json!({"op":"step_census","ticks":ticks}));
                    }
                    step.clone()
                }
                _ => json!({"op":"convoy","lane":0,"action":{"avoid":"a".repeat(256<<10)}}),
            }
        };
        if slot == "oversized" {
            s.refusal(overflow, "journal order exceeds 256 KiB");
            s.ok(save("still_full", 0));
        } else {
            s.ok(overflow);
            s.refusal(
                save("grain", 1),
                "full journal unavailable; save with checkpoint:true",
            );
            let mut cp = checkpoint(if slot == "orders" { 2 } else { 0 });
            cp["slot"] = json!(slot);
            s.refusal(
                json!({"op":"set_time","minute":600}),
                "checkpoint does not support set_time",
            );
            let saved = s.ok(cp.clone());
            assert_eq!(s.ok(open(slot))["target"], saved["target"]);
            s.refusal(
                json!({"op":"track_distance"}),
                "checkpoint does not support track_distance",
            );
            cp["expected_revision"] = saved["revision"].clone();
            assert_eq!(s.ok(cp)["target"], saved["target"]);
        }
        let restored = s.ok(open("grain"));
        assert_eq!(restored["target"], saved["target"]);
        assert_eq!(restored["revision"], 1);
    }
    s.ok(json!({"op":"clear_motion"}));
    s.refusal(json!({"op":"traffic","flows":[{"from":"a".repeat(256<<10),"to":"mill","count":1,"interval_ticks":1}]}),"initializer exceeds");
    s.refusal(save("grain", 1), "no current delivery");
    s.ok(json!({"op":"set_time","minute":600}));
    s.ok(orders());
    s.refusal(save("grain", 1), "journal plan mismatch");
    assert_eq!(
        s.refusal(checkpoint(1), "journal plan mismatch"),
        "{\"result\":\"error\",\"error\":\"cannot save slot: journal plan mismatch\"}\n"
    );
    // The daylight edit predates the initializer, so neither save mode
    // can bind this new trial to the original scenario.
    for _ in 0..256 {
        s.ok(convoy("hold"));
    }
    s.refusal(
        convoy("release"),
        "recording stopped: 256 orders; command not applied",
    );
    drop(s);
    assert_eq!(Agent::new(&root).ok(open("grain"))["revision"], 1);
}

#[test]
fn slot_never_writes_the_verified_revision_files() {
    let source = r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":96,"homes":4,"trees":4,"rocks":3}}"#;
    let root = fixture(source, true);
    let dir = root.0.join("street");
    let snapshot = || {
        ["manifest.json", "plan.jsonl", "regions.sqlite"]
            .map(|file| fs::read(dir.join(file)).unwrap())
    };
    let before = snapshot();
    let mut player = Agent::new(&root);
    player.ok(json!({"op":"traffic","flows":[{"from":"plot1","to":"plot2","count":1,"interval_ticks":1}]}));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&dir, dir.join("saves")).unwrap();
        player.refusal(save("regions", 0), "expected saves directory");
        fs::remove_file(dir.join("saves")).unwrap();
    }
    player.ok(save("regions", 0));
    drop(player);
    assert!(dir.join("saves/regions.sqlite").is_file());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 4);
    let loaded = Agent::new(&root).ok(open("regions"));
    assert_eq!(loaded["checked"], 1);
    assert!(loaded.get("checkpoint").is_none());
    assert!(snapshot() == before);
}

fn walkers() -> Value {
    json!({"op":"traffic","flows":[{"from":"store","to":"mill","count":8,"interval_ticks":24}]})
}

fn checkpoint(revision: u64) -> Value {
    let mut cmd = save("grain", revision);
    cmd["checkpoint"] = json!(true);
    cmd
}

#[test]
fn compact_checkpoint_folds_orders_and_matches_an_unrecorded_process() {
    let root = fixture(STREET, false);
    let mut control = Agent::new(&root);
    control.ok(json!({"op":"open_scenario","revision":"street","record":false}));
    let mut live = Agent::new(&root);
    let mut same = |live: &mut Agent, cmd: Value| {
        let line = live.send(&cmd);
        assert_eq!(line, control.send(&cmd), "{cmd}");
        let state = parse(&line);
        assert_ne!(state["result"], "error", "{state}");
        state
    };
    same(&mut live, orders());
    let grain = json!({"op":"restock","stock":{"site":"store","good":"grain","units":2}});
    let reorder = json!({"op":"reorder","request":0,"units":2});
    same(&mut live, grain.clone());
    same(&mut live, reorder.clone());
    for _ in 0..253 {
        same(&mut live, convoy("hold"));
    }
    same(&mut live, convoy("release"));
    live.ok(save("last_full", 0));
    // Both sides of the retirement boundary contribute to the same counters.
    same(&mut live, json!({"op":"reorder","request":1,"units":3}));
    same(&mut live, grain);
    same(&mut live, reorder);
    let reason = "full journal unavailable; save with checkpoint:true";
    live.refusal(save("last_full", 1), reason);
    assert_eq!(
        same(&mut live, json!({"op":"step","ticks":1067}))["tick"],
        1067
    );
    let target = json!({"epoch":1,"tick":1067,"last_applied_seq":259});
    assert_eq!(live.ok(checkpoint(0))["target"], target);
    drop(live);

    let path = root.0.join("street/saves/grain.sqlite");
    let trace = || {
        let db = Connection::open(&path).unwrap();
        let bytes: Vec<u8> = db
            .query_one("SELECT trace FROM journal", [], |r| r.get(0))
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let good = trace();
    assert_eq!(good["format"], 2);
    assert_eq!(good["base"]["cursor"], target);
    assert_eq!(good["target"], target);
    assert_eq!(good["folds"]["reordered"], json!([4, 3, 0]));
    assert_eq!(good["folds"]["restocked"], json!([4, 0, 0, 0, 0, 0, 0]));
    for key in ["events", "checks", "tail"] {
        assert!(good.get(key).is_none());
    }
    let before = fs::read(&path).unwrap();
    let mut fork = Agent::new(&root);
    assert_eq!(fork.ok(open("grain"))["checkpoint"], target);
    fork.refusal(save("grain", 1), reason);
    assert!(fs::read(&path).unwrap() == before);
    for (tick, delta) in [(1067, 0), (1119, 52), (1120, 1), (3960, 2840)] {
        assert_eq!(
            same(&mut fork, json!({"op":"step","ticks":delta}))["tick"],
            tick
        );
        same(&mut fork, json!({"op":"fingerprint"}));
        if tick == 1120 {
            same(
                &mut fork,
                json!({"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}),
            );
            let saved = fork.ok(checkpoint(1));
            assert_eq!(saved["target"]["last_applied_seq"], 260);
            drop(fork);
            assert_eq!(trace()["folds"]["restocked"], json!([4, 0, 0, 0, 0, 0, 1]));
            fork = Agent::new(&root);
            assert_eq!(fork.ok(open("grain"))["checkpoint"], saved["target"]);
        }
    }
}

#[test]
fn stops_only_compact_base_cannot_be_replayed_without_its_checkpoint() {
    let root = fixture(STREET, false);
    let path = root.0.join("street/saves/grain.sqlite");
    let mut source = Agent::new(&root);
    source.ok(walkers());
    source.ok(json!({"op":"step","ticks":1}));
    source.ok(checkpoint(0));
    drop(source);
    // With no orders, the two checks alone would pass ordinary replay.
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE journal SET checkpoint=NULL", [])
        .unwrap();
    db.execute("UPDATE generation SET direct=0", []).unwrap();
    reseal(&db);
    drop(db);
    let before = fs::read(&path).unwrap();
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    live.same(&mut control, orders());
    live.reject(&mut control, open("grain"), "missing compact checkpoint");
    assert!(fs::read(&path).unwrap() == before);
}

// json_set preserves the writer's field order and compact spelling. Hash
// those bytes with an empty head, independently of open_slot diagnostics.
fn rehead_compact(db: &Connection) {
    let trace: String = db
        .query_one(
            "SELECT json_set(CAST(trace AS TEXT),'$.head','') FROM journal",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut hash = Sha256::new_with_prefix(b"strategy-engine/fingerprint\0");
    hash.update(2u32.to_le_bytes());
    for text in ["journal-base", &trace] {
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text);
    }
    let head: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    db.execute(
        "UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),'$.head',?) AS BLOB)",
        [head],
    )
    .unwrap();
}

#[test]
fn compact_checkpoint_rejects_reserved_tail_and_bad_folds_atomically() {
    let root = fixture(STREET, false);
    let path = root.0.join("street/saves/grain.sqlite");
    let mut source = Agent::new(&root);
    source.ok(orders());
    for request in [0, 1] {
        source.ok(json!({"op":"reorder","request":request,"units":1}));
    }
    source.ok(checkpoint(0));
    drop(source);
    let pristine = fs::read(&path).unwrap();
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    live.same(&mut control, orders());
    for (key, value, reason) in [
        (
            "$.base.combined",
            json!("0".repeat(64)),
            "journal head mismatch",
        ),
        ("$.tail", json!(null), "unsupported compact journal tail"),
        ("$.tail", json!([]), "unsupported compact journal tail"),
        (
            "$.tail",
            json!([{"tick":1}]),
            "unsupported compact journal tail",
        ),
        (
            "$.base.cursor.last_applied_seq",
            json!(1),
            "invalid compact journal cursor",
        ),
        (
            "$.folds.reordered",
            json!([0, 1, 0]),
            "checkpoint demand balance mismatch",
        ),
        (
            "$.folds.restocked",
            json!([]),
            "checkpoint fold count mismatch",
        ),
        (
            "$.target.last_applied_seq",
            json!(1),
            "checkpoint folds exceed order count",
        ),
    ] {
        fs::write(&path, &pristine).unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute(
            "UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),?,json(?)) AS BLOB)",
            [key, &value.to_string()],
        )
        .unwrap();
        if key == "$.target.last_applied_seq" {
            // Keep both cursors and all balances consistent. Only the two
            // distinct reorders in a one-order history are impossible.
            db.execute(
                "UPDATE journal SET
                 trace=CAST(json_set(CAST(trace AS TEXT),'$.base.cursor.last_applied_seq',1) AS BLOB),
                 checkpoint=CAST(json_set(CAST(checkpoint AS TEXT),'$.cursor.last_applied_seq',1) AS BLOB)",
                [],
            )
            .unwrap();
        }
        // Leave the original head on the edited digest; all other cases
        // have a valid head so they must reach their own validation.
        if key != "$.base.combined" {
            rehead_compact(&db);
        }
        reseal(&db);
        drop(db);
        let before = fs::read(&path).unwrap();
        live.reject(&mut control, open("grain"), reason);
        assert!(fs::read(&path).unwrap() == before);
    }
}

#[test]
fn supply_checkpoint_forks_match_uninterrupted_delivery() {
    let states = forks(STREET, delivery().map(|(_, cmd)| cmd));
    let mut control = scene(STREET);
    let mut fuel = 0;
    for ((tick, cmd), state) in delivery().into_iter().zip(states) {
        fuel += u32::from(cmd["op"] == "restock");
        control
            .execute(serde_json::from_value(cmd).unwrap())
            .unwrap();
        check_balance(&mut control, &state, tick, fuel);
        check_store_crew(&mut control, tick);
    }
}

fn forks(layout: &str, commands: impl IntoIterator<Item = Value>) -> Vec<Value> {
    let root = fixture(layout, false);
    let mut source = Agent::new(&root);
    let mut stops = Vec::new();
    let mut replies = Vec::new();
    let fingerprint = json!({"op":"fingerprint"});
    let zero = json!({"op":"step","ticks":0});
    for (i, cmd) in commands.into_iter().enumerate() {
        let state = source.send(&cmd);
        replies.push((cmd, state, source.send(&fingerprint)));
        let name = format!("cut{i}");
        let mut save = checkpoint(0);
        save["slot"] = json!(name);
        stops.push((i, name, source.ok(save)));
    }
    drop(source);
    for (i, name, saved) in stops {
        let mut fork = Agent::new(&root);
        let restored = fork.ok(open(&name));
        assert_eq!(restored["paused"], true);
        assert_eq!(restored["checkpoint"], saved["target"]);
        assert_eq!(
            restored["fingerprint"]["sections"],
            parse(&replies[i].2)["sections"]
        );
        for (j, (cmd, state, fp)) in replies[i..].iter().enumerate() {
            assert_eq!(fork.send(if j == 0 { &zero } else { cmd }), *state);
            assert_eq!(fork.send(&fingerprint), *fp);
        }
    }
    replies.iter().map(|(_, state, _)| parse(state)).collect()
}

#[test]
fn avenues_checkpoint_forks_match_uninterrupted_play_on_one_and_four_workers() {
    let source = include_str!("../../../../scenes/avenues.jsonl").trim_end();
    let (layout, traffic) = source.rsplit_once('\n').unwrap();
    let root = fixture(layout, false);
    let mut writer = Agent::new(&root);
    writer.ok(parse(traffic));
    writer.ok(json!({"op":"step_census","ticks":128}));
    let cursor = json!({"epoch":1,"tick":128,"last_applied_seq":0});
    assert_eq!(writer.ok(checkpoint(0))["target"], cursor);
    drop(writer);

    // Independent, never recorded or restored. Compare full traffic and all
    // fingerprint sections; the last-tick worker mask is not deterministic.
    let mut live = scene(source);
    let mut expected = Vec::new();
    for _ in 0..2 {
        for cmd in [
            strategy_engine::Command::Step { ticks: 128 },
            strategy_engine::Command::Fingerprint {},
        ] {
            expected.push(serde_json::to_string(&live.execute(cmd).unwrap()).unwrap());
        }
    }
    let script = r#"{"op":"open_scenario","revision":"street","record":true}
{"op":"open_slot","slot":"grain"}
{"op":"step","ticks":0}
{"op":"fingerprint"}
{"op":"step","ticks":128}
{"op":"fingerprint"}
{"op":"census"}
"#;
    for workers in [1, 4] {
        let child = Command::new(crate::ENGINE)
            .arg("--scenario")
            .arg(&root.0)
            .env("STRATEGY_WORKERS", workers.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = crate::transcript_from(child, script, 0);
        let mut lines = output.lines().skip(1);
        let loaded = parse(lines.next().unwrap());
        assert_eq!(loaded["checkpoint"], cursor);
        assert_eq!(loaded["checked"], 2);
        for (i, reply) in expected.iter().enumerate() {
            assert!(
                lines.next().unwrap() == reply,
                "{workers} workers: reply {i}"
            );
        }
        let census = parse(lines.next().unwrap());
        assert_eq!(census["tick"], 256);
        assert_eq!(census["total"], 8192);
        assert_eq!(census["districts"], 64);
        assert_eq!(census["worker_limit"], workers);
    }
}

#[test]
fn checkpoint_forks_resume_a_held_supply_detour_and_a_diverted_return() {
    let mut lines = include_str!("../../../../scenes/diversion.jsonl").lines();
    let layout = lines.next().unwrap();
    let mut shuttle = parse(lines.next().unwrap());
    shuttle["flows"][0]["trips"] = json!(2);
    let supply = json!({"op":"supply","plan":{
        "crews":[{"home":"bakery","count":2}],
        "stock":[{"site":"bakery","good":"grain","units":4}],
        "requests":[{"from":"bakery","to":"mill","good":"grain","units":4}]
    }});
    let step = |ticks| json!({"op":"step","ticks":ticks});
    let fp = json!({"op":"fingerprint"});
    for (start, before, returning) in [(supply, 160, false), (shuttle, 980, true)] {
        let root = fixture(layout, false);
        let mut live = scene(layout);
        let mut writer = Agent::new(&root);
        for cmd in [
            start,
            step(before),
            convoy("hold"),
            json!({"op":"convoy","lane":0,"action":{"avoid":"bridge"}}),
            step(120),
        ] {
            writer.same(&mut live, cmd);
        }
        // Keep the loaded crew held. On the empty return, advance past
        // the fork before saving so the original road cannot be chosen.
        if returning {
            writer.same(&mut live, convoy("release"));
            writer.same(&mut live, step(360));
        }
        let (tick, seq) = if returning { (1460, 3) } else { (280, 2) };
        let cursor = json!({"epoch":1,"tick":tick,"last_applied_seq":seq});
        assert_eq!(writer.ok(checkpoint(0))["target"], cursor);
        drop(writer);

        let mut fork = Agent::new(&root);
        assert_eq!(fork.ok(open("grain"))["checkpoint"], cursor);
        let state = fork.same(&mut live, step(0));
        fork.same(&mut live, fp.clone());
        let lane = &state["lanes"][0];
        assert_eq!(lane["returning"], returning);
        assert_eq!(lane["held"], !returning);
        assert_eq!(lane["detour"]["avoid"], "bridge");
        if returning {
            assert_eq!(state["agents"][0]["position"][2], -6.0);
        } else {
            assert_eq!(lane["manifest"]["carried"], 2);
            fork.same(&mut live, convoy("release"));
            let ridge = fork.same(&mut live, step(360));
            assert_eq!(ridge["agents"][0]["position"][2], -6.0);
        }
        let turn = fork.same(&mut live, step(900));
        assert_eq!(turn["lanes"][0]["returning"], !returning);
        assert_eq!(turn["lanes"][0]["forecast"]["distance"], 23.0);
        fork.same(&mut live, fp.clone());
        let finish = fork.same(&mut live, step(3200));
        fork.same(&mut live, fp.clone());
        if returning {
            assert_eq!(finish["lanes"][0]["manifest"]["delivered"], 8);
        } else {
            assert_eq!(finish["supply"]["requests"][0]["delivered"], 4);
        }
    }
}

#[test]
fn checkpoint_forks_preserve_detours_levels_and_work() {
    let step = |ticks| json!({"op":"step","ticks":ticks});
    let play = |scene: &str, suffix: Vec<Value>| {
        let mut lines = scene.lines();
        forks(lines.next().unwrap(), lines.map(parse).chain(suffix))
    };
    let diversion = include_str!("../../../../scenes/diversion.jsonl");
    let route = vec![
        convoy("hold"),
        json!({"op":"convoy","lane":0,"action":{"avoid":"bridge"}}),
        step(120),
        convoy("release"),
        step(360),
        step(746),
    ];
    let d = play(diversion, route.clone());
    assert_eq!(d[4]["agents"][0]["position"], d[1]["agents"][0]["position"]);
    assert_eq!(d[4]["agents"][0]["wait_ticks"], 120);
    assert_eq!(d[6]["agents"][0]["position"][2], -6.0);
    assert_eq!(d[7]["tick"], 1386);
    assert_eq!(d[7]["work"]["units_done"], 8);
    let twice = diversion.replace("\"count\":4", "\"count\":4,\"trips\":2");
    let d = play(
        &twice,
        [route, vec![step(274), step(950), step(1500)]].concat(),
    );
    assert_eq!(d[8]["lanes"][0]["forecast"]["distance"], 23.0);
    assert_eq!(d[10]["lanes"][0]["manifest"]["delivered"], 8);
    let r = play(
        include_str!("../../../../scenes/ridge.jsonl"),
        vec![step(360), step(360)],
    );
    assert_eq!(r[1]["agents"][0]["level"], "ridge");
    assert_eq!(r[1]["agents"][1]["level"], "ground");
    assert_eq!(r[2]["arrived"], 2);
    let s = play(
        include_str!("../../../../scenes/shift.jsonl"),
        vec![step(60), step(1157), step(583), step(3000)],
    );
    assert_eq!(s[1]["work"]["preparing"], 6);
    assert_eq!(s[2]["agents"][0]["arrived_at"], 1217);
    assert_eq!(s[3]["work"]["units_done"], 53);
    assert_eq!(s[4]["tick"], 2337);
    let h = play(
        include_str!("../../../../scenes/shuttle.jsonl"),
        vec![step(640), step(1380), step(920), step(3600), step(300)],
    );
    assert_eq!(h[2]["lanes"][0]["returning"], true);
    assert_eq!(h[5]["tick"], 6737);
    assert_eq!(h[5]["work"]["units_done"], 36);
}

#[test]
fn supply_checkpoint_resumes_a_reorder_after_the_last_credit() {
    let root = fixture(STREET, false);
    let mut source = Agent::new(&root);
    let mut control = scene(STREET);
    let step = |ticks| json!({"op":"step","ticks":ticks});
    let fp = json!({"op":"fingerprint"});
    for (_, cmd) in delivery().into_iter().take(12) {
        source.same(&mut control, cmd);
    }
    let before = source.same(&mut control, step(0));
    let grain = &before["supply"]["requests"][0];
    assert_eq!(before["tick"], 7560);
    assert_eq!(grain["units"], 4);
    assert_eq!(grain["delivered"], 4);
    source.same(&mut control, json!({"op":"reorder","request":0,"units":1}));
    source.same(
        &mut control,
        json!({"op":"restock","stock":{"site":"store","good":"grain","units":1}}),
    );
    let expected = source.same(&mut control, fp.clone());
    source.ok(checkpoint(0));
    drop(source);

    let mut resumed = Agent::new(&root);
    let loaded = resumed.ok(open("grain"));
    assert_eq!(
        loaded["checkpoint"],
        json!({"epoch":1,"tick":7560,"last_applied_seq":2})
    );
    assert_eq!(loaded["fingerprint"]["sections"], expected["sections"]);
    for (delta, unclaimed, delivered) in [(0, 1, 4), (1, 0, 4), (3599, 0, 5)] {
        let reply = resumed.same(&mut control, step(delta));
        let grain = &reply["supply"]["requests"][0];
        assert_eq!(grain["units"], 5);
        assert_eq!(grain["unclaimed"], unclaimed);
        assert_eq!(grain["delivered"], delivered);
        resumed.same(&mut control, fp.clone());
    }
}

#[test]
fn supply_checkpoint_rejects_bad_claims_and_wrong_trials() {
    let walking = saved_queue();
    let supply = fixture(STREET, false);
    let mut source = Agent::new(&supply);
    for (_, cmd) in delivery().into_iter().take(11) {
        source.ok(cmd);
    }
    source.ok(checkpoint(0));
    drop(source);
    let read = |r: &TempDir| -> Value {
        let db = Connection::open(r.0.join("street/saves/grain.sqlite")).unwrap();
        let sql = "SELECT CAST(checkpoint AS TEXT) FROM journal";
        parse(
            &db.query_one(sql, [], |row| row.get::<_, String>(0))
                .unwrap(),
        )
    };
    let (cargo, walk) = (read(&supply), read(&walking));
    for (root, cp, mut wrong) in [
        (&supply, &cargo, walk.clone()),
        (&walking, &walk, cargo.clone()),
    ] {
        let mut control = scene(STREET);
        let path = root.0.join("street/saves/grain.sqlite");
        wrong["cursor"] = cp["cursor"].clone();
        let mut live = Agent::new(root);
        live.same(&mut control, orders());
        let mut reject = |blob: &[u8], reason| {
            let db = Connection::open(&path).unwrap();
            db.execute("UPDATE journal SET checkpoint=?", [blob])
                .unwrap();
            reseal(&db);
            drop(db);
            let before = fs::read(&path).unwrap();
            live.reject(&mut control, open("grain"), reason);
            assert!(fs::read(&path).unwrap() == before);
        };
        if cp["freight"].is_object() {
            reject(&cp.to_string().as_bytes()[..32], "EOF");
            let mut active = cp["freight"]["custody"]["active"]
                .as_array()
                .unwrap()
                .clone();
            // At 3960 two grain units have arrived and two are carried:
            // all four tickets have been issued, numbered 0 through 3.
            assert_eq!(active[0]["ticket"]["request"], 0);
            active.push(active[0].clone());
            for (field, value, reason) in [
                (
                    "/custody/active",
                    json!(active),
                    "duplicate checkpoint carrier",
                ),
                (
                    "/custody/active/0/ticket/unit",
                    json!(4),
                    "invalid checkpoint custody ticket",
                ),
                ("/free", json!([]), "supply checkpoint count mismatch"),
                ("/crews/0/credited", json!(1), "demand balance"),
                ("/wake", json!(true), "tick 3960 seq 0 supply"),
                ("/crews/0/route", json!(99), "crew claim"),
                ("/custody/active/0/resident", json!(99), "custody ticket"),
                ("/total", json!(0), "stock total"),
                ("/jobs/0/1", json!(4261), "station timer"),
                // Same inputs spent, but both loaves claimed before the oven finishes.
                ("/jobs/1", json!([0, 3961]), "bin balance"),
            ] {
                let mut bad = cp.clone();
                *bad["freight"].pointer_mut(field).unwrap() = value;
                reject(bad.to_string().as_bytes(), reason);
            }
        }
        reject(wrong.to_string().as_bytes(), "trial kind mismatch");
    }

    // A restock names its bin in the trace rather than the checkpoint.
    // Keep the command length fixed. Use the reported journal digest for
    // the edited order, then reseal so the bin check is actually reached.
    let root = fixture(STREET, false);
    let path = root.0.join("street/saves/grain.sqlite");
    let mut source = Agent::new(&root);
    source.ok(orders());
    source.ok(json!({"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}));
    legacy_checkpoint(&root, source);
    let edit = |field: &str, value: &str| {
        let db = Connection::open(&path).unwrap();
        db.execute(
            "UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),?1,?2) AS BLOB)",
            [field, value],
        )
        .unwrap();
        reseal(&db);
    };
    edit("$.events[0].command.stock.good", "sand");
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    live.same(&mut control, orders());
    let mismatch = parse(&live.send(&open("grain")));
    let error = mismatch["error"].as_str().unwrap();
    assert!(error.contains("journal head mismatch"), "{error}");
    edit("$.head", error.split_once(", actual ").unwrap().1);
    let before = fs::read(&path).unwrap();
    live.reject(&mut control, open("grain"), "unknown checkpoint bin");
    assert!(fs::read(&path).unwrap() == before);
}

#[test]
fn supply_checkpoint_rejects_clock_and_distance_orders() {
    for cmd in [
        json!({"op":"set_time","minute":600}),
        json!({"op":"track_distance"}),
    ] {
        let root = fixture(STREET, false);
        let mut live = scene(STREET);
        let mut writer = Agent::new(&root);
        writer.same(&mut live, orders());
        writer.same(&mut live, cmd.clone());
        let op = cmd["op"].as_str().unwrap();
        let expected = format!("cannot save slot: checkpoint does not support {op}");
        assert_eq!(
            parse(&writer.refusal(checkpoint(0), &expected))["error"],
            expected
        );
        assert!(!root.0.join("street/saves").exists());
        writer.same(&mut live, json!({"op":"step","ticks":1}));
        writer.same(&mut live, json!({"op":"fingerprint"}));
    }
}

#[test]
fn slot_checkpoint_refuses_unsupported_trials_before_creating_a_slot() {
    let root = fixture(STREET, false);
    let mut live = Agent::new(&root);
    live.ok(json!({"op":"travel","route":{"between":{"from":"store","to":"mill"}},"speed":2,"width":0.6,"height":1.8}));
    live.refusal(
        checkpoint(0),
        "cannot save slot: checkpoint does not support solo travel",
    );
    live.ok(walkers());
    live.ok(json!({"op":"track_distance"}));
    live.refusal(checkpoint(0), "does not support track_distance");
    live.ok(walkers());
    live.ok(json!({"op":"set_time","minute":600}));
    live.refusal(checkpoint(0), "does not support set_time");
    assert!(!root.0.join("street/saves").exists());
    let mut live = Agent::new(&root);
    live.ok(orders());
    live.ok(convoy("hold"));
    live.ok(checkpoint(0));
    live.ok(open("grain"));
    live.ok(convoy("release"));
}

#[test]
fn slot_checkpoint_restarts_a_queue_then_switches_back_to_order_replay() {
    let root = fixture(STREET, false);
    let mut control = scene(STREET);
    let mut live = Agent::new(&root);
    live.same(&mut control, walkers());
    live.same(&mut control, json!({"op":"step","ticks":1}));
    live.ok(save("ordinary", 0));
    assert!(live.ok(open("ordinary")).get("checkpoint").is_none());
    live.same(&mut control, walkers());
    for (revision, ticks) in [(1, 10), (2, 120), (3, 1800)] {
        for _ in 0..2 {
            live.same(&mut control, json!({"op":"step","ticks":ticks}));
        }
        let fp = live.same(&mut control, json!({"op":"fingerprint"}));
        let saved = live.ok(checkpoint(revision - 1));
        assert_eq!(saved["target"]["tick"], fp["tick"]);
        drop(live);
        live = Agent::new(&root);
        let loaded = live.ok(open("grain"));
        assert_eq!(loaded["paused"], true);
        assert_eq!(loaded["checkpoint"], saved["target"]);
        assert_eq!(loaded["checked"], 2);
        assert_eq!(loaded["fingerprint"]["sections"], fp["sections"]);
        live.same(&mut control, json!({"op":"step","ticks":0}));
    }
    live.same(&mut control, walkers());
    live.same(&mut control, json!({"op":"step","ticks":1}));
    live.same(&mut control, convoy("hold"));
    live.same(&mut control, convoy("release"));
    live.ok(save("grain", 3));
    drop(live);
    let mut live = Agent::new(&root);
    let loaded = live.ok(open("grain"));
    assert!(loaded.get("checkpoint").is_none());
    assert_eq!(loaded["checked"], 4);
    live.same(&mut control, json!({"op":"step","ticks":1}));
    for (field, value, kind) in [
        ("trips", json!(2), "shuttle"),
        ("cargo", json!("crate"), "cargo"),
        (
            "orders",
            json!([{"job":"pack","units":2,"unit_ticks":10}]),
            "shift",
        ),
    ] {
        let mut start = walkers();
        start["flows"][0][field] = value;
        live.same(&mut control, start);
        live.same(&mut control, json!({"op":"step","ticks":120}));
        let name = format!("{kind}_cp");
        let mut cp = checkpoint(0);
        cp["slot"] = json!(name);
        live.ok(cp);
        live.ok(open(&name));
        live.same(&mut control, json!({"op":"step","ticks":0}));
        live.refusal(
            save(field, 0),
            "full journal unavailable; save with checkpoint:true",
        );
        live.same(&mut control, walkers());
        live.ok(save(field, 0));
        assert!(live.ok(open(field)).get("checkpoint").is_none());
        live.same(&mut control, json!({"op":"step","ticks":1}));
    }
}

// Slice 8 stored both the full journal and a v3 snapshot. Keep exercising
// its validation (including eligibility before checkpoint decode).
fn legacy_checkpoint(root: &TempDir, mut source: Agent) {
    source.ok(save("full", 0));
    source.ok(checkpoint(0));
    drop(source);
    let full = Connection::open(root.0.join("street/saves/full.sqlite")).unwrap();
    let bytes: Vec<u8> = full
        .query_one("SELECT trace FROM journal", [], |r| r.get(0))
        .unwrap();
    let db = Connection::open(root.0.join("street/saves/grain.sqlite")).unwrap();
    db.execute("UPDATE journal SET trace=?", [bytes]).unwrap();
    reseal(&db);
}

fn saved_queue() -> TempDir {
    let root = fixture(STREET, false);
    let mut source = Agent::new(&root);
    source.ok(walkers());
    for _ in 0..2 {
        source.ok(json!({"op":"step","ticks":10}));
    }
    legacy_checkpoint(&root, source);
    root
}

fn reject_leg(trips: u16, path_in_checkpoint: &str, value: Value, reason: &str) {
    let root = fixture(STREET, false);
    let mut source = Agent::new(&root);
    let mut start = walkers();
    start["flows"][0]["trips"] = json!(trips);
    source.ok(start);
    source.ok(checkpoint(0));
    drop(source);

    let path = root.0.join("street/saves/grain.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute(
        "UPDATE journal SET checkpoint=CAST(json_set(CAST(checkpoint AS TEXT),?,json(?)) AS BLOB)",
        [path_in_checkpoint, &value.to_string()],
    )
    .unwrap();
    reseal(&db);
    drop(db);
    let before = fs::read(&path).unwrap();
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    live.same(&mut control, orders());
    let reply = live.reject(&mut control, open("grain"), reason);
    assert!(reply.len() < 150, "{reply}");
    assert!(fs::read(&path).unwrap() == before);
}

#[test]
fn checkpoint_rejects_hostile_leg_counts_and_shuttle_clocks() {
    reject_leg(1, "$.legs", json!([]), "checkpoint lane count mismatch");
    let leg = json!({"held":false,"detour":null,"shuttle":null,"ready_at":0});
    let mut legs = vec![leg; 256];
    // The excess element must be rejected before attempting to decode it.
    legs.push(json!("not a leg"));
    reject_leg(
        1,
        "$.legs",
        Value::Array(legs),
        "invalid length 257, expected at most 256 legs",
    );
    for shuttle in [
        json!([0, false, 0]), // trips start at one
        json!([3, false, 0]), // only two outbound trips
        json!([2, true, 0]),  // no return after the last trip
        json!([1, false, 1]), // later than the saved tick (zero)
    ] {
        reject_leg(2, "$.legs[0].shuttle", shuttle, "invalid checkpoint trip");
    }
}

#[test]
fn checkpoint_rejects_oversized_detour_ids_at_decode() {
    let long = "r".repeat(65);
    for detour in [
        json!([long, ["store", "mill"]]),
        json!(["bridge", [long, "mill"]]),
        json!(["bridge", ["store", long]]),
    ] {
        reject_leg(1, "$.legs[0].detour", detour, "id must be 1..64 ASCII");
    }
}

#[test]
fn checkpoint_rejects_shuttle_state_on_the_wrong_lane_kind() {
    reject_leg(
        1,
        "$.legs[0].shuttle",
        json!([1, false, 0]),
        "checkpoint shuttle mismatch",
    );
    reject_leg(
        2,
        "$.legs[0].shuttle",
        Value::Null,
        "checkpoint shuttle mismatch",
    );
}

#[test]
fn legacy_walking_checkpoints_have_implicit_unheld_legs() {
    let root = saved_queue();
    let path = root.0.join("street/saves/grain.sqlite");
    let pristine = fs::read(&path).unwrap();
    for version in [1, 2] {
        fs::write(&path, &pristine).unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute(
            "UPDATE journal SET checkpoint=CAST(json_remove(json_set(CAST(checkpoint AS TEXT),
                '$.format', ?), '$.legs', ?) AS BLOB)",
            rusqlite::params![
                version,
                if version == 1 {
                    "$.freight"
                } else {
                    "$.unused"
                }
            ],
        )
        .unwrap();
        reseal(&db);
        drop(db);
        let before = fs::read(&path).unwrap();
        let mut live = Agent::new(&root);
        assert_eq!(live.ok(open("grain"))["checkpoint"]["tick"], 20);
        let mut control = scene(STREET);
        control
            .execute(serde_json::from_value(walkers()).unwrap())
            .unwrap();
        control
            .execute(strategy_engine::Command::Step { ticks: 20 })
            .unwrap();
        live.same(&mut control, json!({"op":"step","ticks":1}));
        drop(live);
        assert!(fs::read(&path).unwrap() == before);
    }
}

#[test]
fn slot_checkpoint_refuses_corruption_without_replay_or_publication() {
    let root = saved_queue();
    let path = root.0.join("street/saves/grain.sqlite");
    let pristine = fs::read(&path).unwrap();
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    live.same(&mut control, orders());
    let cp = "CAST(checkpoint AS TEXT)";
    let mut reference = scene(STREET);
    reference
        .execute(serde_json::from_value(walkers()).unwrap())
        .unwrap();
    let earlier = serde_json::to_value(
        reference
            .execute(strategy_engine::Command::Step { ticks: 19 })
            .unwrap(),
    )
    .unwrap();
    let point = &earlier["agents"][0]["position"];
    for (expr, reason) in [
        ("NULL".into(), "missing or unexpected checkpoint"),
        ("substr(checkpoint,1,32)".into(), "EOF"),
        (
            format!("json_set({cp},'$.status','shortage')"),
            "invalid walking checkpoint status",
        ),
        (
            format!("json_set({cp},'$.walkers[0].position[0]',42.5)"),
            "resident 0",
        ),
        (
            format!("json_set({cp},'$.cursor.tick',11890)"),
            "checkpoint cursor",
        ),
        (
            format!("json_set({cp},'$.walkers[0].lane',256)"),
            "resident 0",
        ),
        (
            format!("json_set({cp},'$.walkers[0].release',1)"),
            "resident 0",
        ),
        (
            format!("json_set({cp},'$.walkers[0].next',999)"),
            "resident 0",
        ),
        (
            format!(
                r#"replace(json_set({cp},'$.walkers[0].position[0]','overflow'),'"overflow"','1e999')"#
            ),
            "number out of range",
        ),
        (
            format!("json_set({cp},'$.format',1)"),
            "invalid legacy checkpoint legs",
        ),
        (
            format!("json_set({cp},'$.format',4)"),
            "unsupported checkpoint version 4",
        ),
        (
            format!("json_set({cp},'$.legs[0].held',json('true'))"),
            "tick 20 seq 0 lanes",
        ),
        (
            format!("json_set({cp},'$.legs[0].ready_at',1)"),
            "ready_at mismatch",
        ),
        (
            format!(r#"json_set({cp},'$.legs[0].detour',json('[["store","mill"]]'))"#),
            "expected a string",
        ),
        (
            format!(r#"json_set({cp},'$.legs[0].detour',json('["missing",["store","mill"]]'))"#),
            "unknown authored road",
        ),
        (
            format!(r#"json_set({cp},'$.legs[0].detour',json('["bridge",["mill","store"]]'))"#),
            "original leg mismatch",
        ),
        (
            format!("json_set({cp},'$.cursor.tick',19)"),
            "checkpoint cursor",
        ),
        (
            format!("json_set({cp},'$.cursor.epoch',2)"),
            "checkpoint cursor",
        ),
        (
            format!("json_set({cp},'$.cursor.last_applied_seq',1)"),
            "checkpoint cursor",
        ),
        (
            format!("json_remove({cp},'$.walkers[7]')"),
            "resident count",
        ),
        (
            format!("json_set({cp},'$.walkers[0].level','upper')"),
            "resident 0",
        ),
        (
            format!("json_set({cp},'$.walkers[0].level','{}')", "x".repeat(65)),
            "id must be 1..64 ASCII",
        ),
        (
            format!("json_set({cp},'$.walkers[0].elapsed',21)"),
            "resident 0",
        ),
        // Legal motion arithmetic, wrong walked prefix. Only the original
        // fingerprint can reject this particular alternative history.
        (
            format!(
                "json_set({cp},'$.walkers[0].elapsed',19,'$.walkers[0].wait',1,'$.walkers[0].position',json('{point}'))"
            ),
            "tick 20 seq 0 residents",
        ),
        (
            format!("json_set({cp},'$.walkers[0].state','waiting')"),
            "tick 20 seq 0 residents",
        ),
    ] {
        fs::write(&path, &pristine).unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute_batch(&format!(
            "UPDATE journal SET checkpoint=CAST({expr} AS BLOB)"
        ))
        .unwrap();
        reseal(&db);
        drop(db);
        let before = fs::read(&path).unwrap();
        live.reject(&mut control, open("grain"), reason);
        assert!(fs::read(&path).unwrap() == before);
    }
    // The head includes the combined digest. A changed individual section
    // with an otherwise valid seal must still fail at the initializer.
    fs::write(&path, &pristine).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch("UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),'$.checks[0].sections.clock','wrong') AS BLOB)").unwrap();
    reseal(&db);
    drop(db);
    live.reject(&mut control, open("grain"), "tick 0 seq 0 clock");

    // Eligibility is checked before decoding even a malformed checkpoint.
    fs::write(&path, &pristine).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute(
        "UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),'$.events',json(?)) AS BLOB), checkpoint=x'ff'",
        [json!([{"tick":0,"seq":1,"command":{"op":"track_distance"}}]).to_string()],
    ).unwrap();
    reseal(&db);
    drop(db);
    live.reject(
        &mut control,
        open("grain"),
        "does not support track_distance",
    );

    fs::write(&path, &pristine).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute(
        "UPDATE journal SET trace=CAST(json_set(CAST(trace AS TEXT),'$.events',json(?)) AS BLOB), checkpoint=x'ff'",
        [json!([{"tick":0,"seq":1,"command":{"op":"reorder","request":0,"units":1}}]).to_string()],
    ).unwrap();
    reseal(&db);
    drop(db);
    live.reject(
        &mut control,
        open("grain"),
        "unsupported walking checkpoint order",
    );

    // Load the genuine checkpoint under a different, valid plan revision.
    let other_source = STREET.replace("\"asset_seed\":7", "\"asset_seed\":9");
    let other = fixture(&other_source, false);
    let mut player = Agent::new(&other);
    fs::create_dir(other.0.join("street/saves")).unwrap();
    fs::write(other.0.join("street/saves/grain.sqlite"), &pristine).unwrap();
    let mut comparison = scene(&other_source);
    player.same(&mut comparison, orders());
    player.reject(
        &mut comparison,
        open("grain"),
        "slot scenario source, layout or bake mismatch",
    );
}

#[test]
fn slot_checkpoint_binds_skipped_checks_and_snapshot() {
    let root = saved_queue();
    let path = root.0.join("street/saves/grain.sqlite");
    let pristine = fs::read(&path).unwrap();
    let mut live = Agent::new(&root);
    let mut control = scene(STREET);
    live.same(&mut control, orders());
    for field in ["trace", "checkpoint"] {
        fs::write(&path, &pristine).unwrap();
        let db = Connection::open(&path).unwrap();
        let edit = if field == "trace" {
            "'$.checks[1].sections.residents','wrong'"
        } else {
            "'$.status','complete'"
        };
        db.execute_batch(&format!(
            "UPDATE journal SET {field}=CAST(json_set(CAST({field} AS TEXT),{edit}) AS BLOB)"
        ))
        .unwrap();
        drop(db);
        live.reject(&mut control, open("grain"), "slot generation mismatch");
    }
}
