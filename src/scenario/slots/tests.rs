use super::*;
pub(crate) use crate::test_common as common;
use std::{cell::Cell, env, process};

thread_local! {
    // Unlike the crash probe, return a failure to the same live writer.
    static FAIL_WRITE: Cell<Option<&'static str>> = const { Cell::new(None) };
}

pub(super) fn interrupt(point: &str, db: &Connection) -> Result<()> {
    if FAIL_WRITE.get() == Some(point) {
        FAIL_WRITE.set(None);
        db.cache_flush()?;
        return Err(format!("interrupted at {point}").into());
    }
    // Force dirty pages to disk, then exit without any Rust or SQLite cleanup.
    if env::var("TEST_SLOT_EXIT").as_deref() == Ok(point) {
        db.cache_flush().unwrap();
        process::exit(77);
    }
    Ok(())
}

type Generation = (String, i64, String, String, Vec<u8>, Option<Vec<u8>>);

fn tuple(path: &Path) -> Generation {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    let integrity: String = db
        .query_one("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    db.query_one(
        "SELECT slot, revision, manifest, seal, trace, checkpoint FROM generation CROSS JOIN journal",
        [],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        },
    )
    .unwrap()
}

fn step(play: &mut Play, cmd: &str) {
    play.execute(serde_json::from_str(cmd).unwrap()).unwrap();
}

#[test]
fn failed_commit_is_not_acknowledged() {
    let temp = common::TempDir::new("scenario");
    let path = temp.0.canonicalize().unwrap().join("grain.sqlite");
    fs::File::create_new(&path).unwrap();
    let mut slot = Slot::connect(&path, "grain").unwrap();
    let sync: i32 = slot
        .db
        .query_one("PRAGMA synchronous", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sync, 3); // EXTRA
    slot.write(0, Some(&path), "one", "first", b"old", None)
        .unwrap();
    // Let both writes succeed; only COMMIT can fail the deferred check.
    slot.db
        .execute_batch(
            "PRAGMA foreign_keys=ON;
         CREATE TEMP TABLE parent(id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE fault(id INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TEMP TRIGGER fail AFTER INSERT ON main.generation BEGIN
             INSERT INTO fault VALUES(1);
         END;",
        )
        .unwrap();
    let error = slot
        .write(1, None, "two", "second", b"new", Some(b"checkpoint"))
        .unwrap_err();
    assert!(error.to_string().contains("FOREIGN KEY"), "{error}");
    drop(slot);
    let (_, revision, manifest, _, trace, checkpoint) = tuple(&path);
    assert_eq!(revision, 1);
    assert_eq!(manifest, "one");
    assert_eq!(trace, b"old");
    assert!(checkpoint.is_none());
}

fn update(scenario: &Scenario, walking: bool) {
    let mut play = scenario.play("mill").unwrap();
    assert_eq!(play.open_slot("grain").unwrap().0, 1);
    if !walking {
        step(&mut play, r#"{"op":"convoy","lane":0,"action":"release"}"#);
    }
    step(&mut play, r#"{"op":"step","ticks":43}"#);
    assert_eq!(play.save("grain", 1, walking).unwrap().0, 2);
}

fn starting(scenario: &Scenario) -> Play {
    let mut play = scenario.play("mill").unwrap();
    step(
        &mut play,
        include_str!("../../../scenes/production.jsonl")
            .lines()
            .nth(1)
            .unwrap(),
    );
    step(&mut play, r#"{"op":"convoy","lane":0,"action":"hold"}"#);
    play
}

fn child(root: &Path, point: &str, code: i32) {
    let status = process::Command::new(env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env("TEST_SLOT_ROOT", root)
        .env("TEST_SLOT_EXIT", point)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(code), "{point}");
}

#[test]
fn interrupted_first_save_reclaims_only_an_uncommitted_name() {
    if let Some(root) = env::var_os("TEST_SLOT_ROOT") {
        let scenario = Scenario::new(Path::new(&root)).unwrap();
        let mut play = starting(&scenario);
        let saved = play.save_slot("grain", 0);
        match env::var("TEST_SLOT_EXIT").unwrap().as_str() {
            "retry" => assert_eq!(saved.unwrap().0, 1),
            "committed" | "empty" => assert!(saved.is_err()),
            _ => panic!("child missed requested exit"),
        }
        return;
    }
    let mut lines = include_str!("../../../scenes/production.jsonl").lines();
    let (temp, scenario) = fixture(lines.next().unwrap());
    let path = temp.0.join("mill/saves/grain.sqlite");
    fs::create_dir(path.parent().unwrap()).unwrap();
    for point in [
        "reserved",
        "journal",
        "generation",
        "before-commit",
        "after-commit",
    ] {
        if point == "reserved" {
            // A RESERVED lock allows readers, but not a second creator.
            let db = Connection::open(&path).unwrap();
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
            child(&temp.0, "empty", 0);
            drop(db);
            assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        } else {
            child(&temp.0, point, 77);
        }
        let retry = if point == "after-commit" {
            "committed"
        } else {
            "retry"
        };
        child(&temp.0, retry, 0);
        let (revision, report) = scenario.play("mill").unwrap().open_slot("grain").unwrap();
        assert_eq!(revision, 1);
        assert_eq!(
            report.target,
            Cursor {
                epoch: 1,
                tick: 0,
                last_applied_seq: 1
            }
        );
        fs::remove_file(&path).unwrap();
    }
}

#[test]
fn interrupted_save_recovers_one_whole_generation() {
    interrupted_update(false);
}

#[test]
fn interrupted_checkpoint_stays_with_its_journal_and_revision() {
    interrupted_update(true);
}

fn interrupted_update(walking: bool) {
    if let Some(root) = env::var_os("TEST_SLOT_ROOT") {
        update(&Scenario::new(Path::new(&root)).unwrap(), walking);
        panic!("child missed requested exit");
    }
    let mut lines = include_str!("../../../scenes/production.jsonl").lines();
    let (temp, scenario) = fixture(lines.next().unwrap());
    let root = &temp.0;
    let path = root.join("mill/saves/grain.sqlite");
    let mut play = scenario.play("mill").unwrap();
    if walking {
        step(
            &mut play,
            r#"{"op":"traffic","flows":[{"from":"store","to":"mill","count":8,"interval_ticks":24}]}"#,
        );
        step(&mut play, r#"{"op":"step","ticks":10}"#);
    } else {
        step(&mut play, lines.next().unwrap());
        step(&mut play, r#"{"op":"convoy","lane":0,"action":"hold"}"#);
    }
    assert_eq!(play.save("grain", 0, walking).unwrap().0, 1);
    drop(play);
    let initial = fs::read(&path).unwrap();
    let old = tuple(&path);
    update(&scenario, walking);
    let new = tuple(&path);
    assert_eq!((old.1, new.1), (1, 2));
    assert_ne!(old.3, new.3);
    assert_ne!(old.4, new.4);
    assert_eq!(old.5.is_some(), walking);
    assert_eq!(new.5.is_some(), walking);
    if walking {
        assert_ne!(old.5, new.5);
    }

    for point in ["journal", "generation", "before-commit", "after-commit"] {
        fs::write(&path, &initial).unwrap();
        child(root, point, 77);
        let expected = if point == "after-commit" { &new } else { &old };
        let mut next = scenario.play("mill").unwrap();
        let (revision, report) = next.open_slot("grain").unwrap();
        assert_eq!(revision, expected.1 as u64, "{point}");
        let start = if walking { 10 } else { 0 };
        assert_eq!(
            report.target.tick,
            start + if revision == 1 { 0 } else { 43 }
        );
        assert_eq!(report.checkpoint.is_some(), walking);
        drop(next);
        assert!(tuple(&path) == *expected, "mixed generation after {point}");
        eprintln!("{point}: revision {revision}, exact tuple, integrity ok");
    }
}

pub(crate) fn fixture(plan: &str) -> (common::TempDir, Scenario) {
    let temp = common::TempDir::new("scenario");
    let dir = temp.0.join("mill");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("plan.jsonl"), plan).unwrap();
    let scenario = Scenario::new(&temp.0).unwrap();
    let manifest = scenario.describe("mill").unwrap();
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    (temp, scenario)
}

#[test]
fn recovery_policy_pins_the_loss_window_and_writer_budget() {
    use recovery::*;
    assert_eq!(SLOT, "@recovery");
    assert_eq!(MAX_REQUEST_BYTES, 1024);
    assert!(validate_id(SLOT).is_err());
    assert_eq!((COMMIT_TICKS, COMMIT_ORDERS), (120, 128));
    assert_eq!((MAX_PENDING_TICKS, MAX_PENDING_ORDERS), (240, 256));
    assert_eq!(SLOW_WRITE, Duration::from_secs(1));
    assert_eq!((WRITERS, GENERATIONS), (1, 1));
}

#[test]
fn interrupted_recovery_flush_keeps_the_acknowledged_target_and_exhausted_budget() {
    for point in ["journal", "generation", "before-commit", "after-commit"] {
        let mut scene = include_str!("../../../scenes/production.jsonl").lines();
        let (temp, scenario) = fixture(scene.next().unwrap());
        let path = temp.0.join("mill/saves/@recovery.sqlite");
        let (mut play, _) = scenario
            .play_recovery(
                "mill",
                recovery::Open::Create {
                    expected_revision: 0,
                },
            )
            .unwrap();
        step(&mut play, scene.next().unwrap());
        assert_eq!(play.flush_recovery().unwrap().revision, 1);
        let before = fs::read(&path).unwrap();
        play.execute(Command::Step { ticks: 240 }).unwrap();
        let old = Cursor {
            epoch: 1,
            tick: 0,
            last_applied_seq: 0,
        };
        let current = Cursor { tick: 240, ..old };

        FAIL_WRITE.set(Some(point));
        assert_eq!(
            play.flush_recovery().err().unwrap(),
            format!("cannot flush recovery: interrupted at {point}")
        );
        let assert_pending = |play: &Play| {
            let status = play.recovery_status().unwrap();
            assert_eq!(status.target, Some(old), "{point}");
            assert_eq!(status.revision, 1, "{point}");
            assert_eq!(status.current, Some(current), "{point}");
            assert!(status.dirty && status.due, "{point}");
        };
        assert_pending(&play);
        assert_eq!(
            play.execute(Command::Step { ticks: 1 }).err().as_deref(),
            Some("recovery limit reached: flush recovery or request a smaller step"),
            "{point}: failed flush renewed the budget"
        );

        if point == "after-commit" {
            // SQLite committed revision 2, but the writer never saw the acknowledgement.
            for _ in 0..2 {
                assert_eq!(
                    play.flush_recovery().err().as_deref(),
                    Some("cannot flush recovery: slot revision mismatch: expected 1, actual 2")
                );
                assert_pending(&play);
            }
        } else {
            assert!(
                fs::read(&path).unwrap() == before,
                "{point}: changed durable bytes"
            );
            let committed = play.flush_recovery().unwrap();
            assert_eq!(committed.revision, 2, "{point}");
            assert_eq!(committed.target, Some(current), "{point}");
            assert!(!committed.dirty && !committed.due, "{point}");
            play.execute(Command::Step { ticks: 1 }).unwrap();
        }
        drop(play); // No implicit flush by the in-process API.
        let (resumed, report) = scenario
            .play_recovery("mill", recovery::Open::Resume)
            .unwrap();
        let status = resumed.recovery_status().unwrap();
        assert_eq!(status.revision, 2, "{point}");
        assert_eq!(status.target, Some(current), "{point}");
        assert!(!status.dirty && !status.due, "{point}");
        assert_eq!(report.unwrap().target, current, "{point}");
    }
}

#[test]
fn recovery_rejects_a_sealed_replay_only_generation() {
    let (_temp, scenario) = fixture(
        include_str!("../../../scenes/production.jsonl")
            .lines()
            .next()
            .unwrap(),
    );
    // Write a valid full replay with the internal identity and seal, not a
    // renamed manual slot that would fail the identity check first.
    let mut play = starting(&scenario);
    let file = path(&play.directory, recovery::SLOT, true).unwrap();
    fs::File::create_new(&file).unwrap();
    let mut slot = Slot::connect(&file, recovery::SLOT).unwrap();
    let replay = play.snapshot(false).unwrap();
    assert!(replay.checkpoint.is_none());
    assert_eq!(replay.write(&mut slot, 0, Some(&file)).unwrap(), 1);
    drop(slot);
    let before = fs::read(&file).unwrap();
    for mode in [
        recovery::Open::Resume,
        recovery::Open::Create {
            expected_revision: 1,
        },
    ] {
        assert_eq!(
            scenario.play_recovery("mill", mode).err().as_deref(),
            Some("cannot open recovery: recovery requires a compact checkpoint")
        );
        assert!(fs::read(&file).unwrap() == before);
    }
}

#[test]
fn recovery_limits_preserve_live_trial_journal_and_durable_bytes() {
    use crate::traffic::allocations::ALLOCATIONS;

    let mut scene = include_str!("../../../scenes/production.jsonl").lines();
    let (temp, scenario) = fixture(scene.next().unwrap());
    let path = temp.0.join("mill/saves/@recovery.sqlite");
    let (mut play, _) = scenario
        .play_recovery(
            "mill",
            recovery::Open::Create {
                expected_revision: 0,
            },
        )
        .unwrap();
    step(&mut play, scene.next().unwrap());
    assert!(play.recovery_status().unwrap().due);
    assert_eq!(play.flush_recovery().unwrap().revision, 1);
    let unchanged = |play: &mut Play, commands: &[&str]| {
        let saved = fs::read(&path).unwrap();
        let before = play.snapshot(true).unwrap();
        let observe = |play: &mut Play| {
            [
                Command::Inspect {},
                Command::Step { ticks: 0 },
                Command::Fingerprint {},
            ]
            .map(|cmd| serde_json::to_vec(&play.execute(cmd).unwrap()).unwrap())
        };
        let live = observe(play);
        for command in commands {
            let error = play.execute(serde_json::from_str(command).unwrap()).err();
            assert_eq!(
                error.as_deref(),
                Some("recovery limit reached: flush recovery or request a smaller step"),
                "{command}"
            );
            assert!(observe(play) == live);
            let after = play.snapshot(true).unwrap();
            assert_eq!(before.target, after.target);
            assert!(before.bytes == after.bytes);
            assert!(before.checkpoint == after.checkpoint);
            assert!(fs::read(&path).unwrap() == saved);
        }
    };
    // Even a fresh budget cannot admit a larger step. Backpressure takes
    // precedence over the normal maximum step diagnostic.
    unchanged(
        &mut play,
        &[
            r#"{"op":"step","ticks":241}"#,
            r#"{"op":"step","ticks":4000}"#,
        ],
    );
    // A crossing command must not apply even the first, legal tick.
    for n in 1..=240 {
        if n == 240 {
            unchanged(
                &mut play,
                &[
                    r#"{"op":"step","ticks":2}"#,
                    r#"{"op":"step_census","ticks":2}"#,
                ],
            );
        }
        ALLOCATIONS.set(0);
        play.execute(Command::Step { ticks: 1 }).unwrap();
        assert_eq!(ALLOCATIONS.get(), 0, "tick {n}");
        assert_eq!(play.recovery_status().unwrap().due, n >= 120);
    }
    let blocked = [
        r#"{"op":"step","ticks":1}"#,
        r#"{"op":"step_census","ticks":1}"#,
        r#"{"op":"convoy","lane":0,"action":"hold"}"#,
        r#"{"op":"reorder","request":0,"units":1}"#,
        r#"{"op":"restock","stock":{"site":"store","good":"grain","units":1}}"#,
    ];
    unchanged(&mut play, &blocked);
    assert_eq!(play.save_checkpoint("manual", 0).unwrap().1.tick, 240);
    // Saving a manual fork cannot buy another tick or order.
    unchanged(&mut play, &blocked);
    assert_eq!(play.flush_recovery().unwrap().revision, 2);
    // A nonzero baseline: the allowance is relative to the committed sequence.
    for _ in 0..3 {
        step(&mut play, blocked[2]);
    }
    assert_eq!(play.flush_recovery().unwrap().revision, 3);
    for n in 1..=256 {
        step(&mut play, blocked[2]);
        let status = play.recovery_status().unwrap();
        assert_eq!(status.current.unwrap().last_applied_seq, 3 + n);
        assert_eq!(status.due, n >= 128);
    }
    unchanged(&mut play, &blocked);
    assert_eq!(play.flush_recovery().unwrap().revision, 4);
    step(&mut play, r#"{"op":"convoy","lane":0,"action":"release"}"#);
    step(&mut play, blocked[0]);
    let status = play.recovery_status().unwrap();
    assert_eq!(
        status.current.unwrap(),
        Cursor {
            epoch: 1,
            tick: 241,
            last_applied_seq: 260
        }
    );
    assert!(status.dirty && !status.due);
}

#[cfg(feature = "viewer")]
#[test]
fn detached_view_steps_through_the_turn_without_recording_or_allocating() {
    use crate::traffic::allocations::ALLOCATIONS;

    let mut scene = include_str!("../../../scenes/production.jsonl").lines();
    let (_temp, scenario) = fixture(scene.next().unwrap());
    let mut play = scenario.play("mill").unwrap();
    step(&mut play, scene.next().unwrap());
    step(&mut play, r#"{"op":"step","ticks":540}"#);
    play.save_checkpoint("grain", 0).unwrap();
    play.open_slot("grain").unwrap();
    let mut session = play.into_view();
    assert!(session.recorder.is_none());
    assert_eq!(session.traffic().unwrap().census().returning, 0);
    for tick in 541..=1420 {
        ALLOCATIONS.set(0);
        session.execute(Command::Step { ticks: 1 }).unwrap();
        assert_eq!(ALLOCATIONS.get(), 0, "tick {tick}");
        if tick == 600 {
            assert_eq!(session.traffic().unwrap().census().returning, 2);
        }
    }
    assert_eq!(session.traffic().unwrap().tick, 1420);
}

#[test]
fn legacy_journal_from_main_opens_without_rewriting_either_slot() {
    // Both SQLite files and the expected replies came from 7096116's CLI.
    // Supply the recorded identity only here, never in the production reader.
    let temp = common::TempDir::new("legacy");
    let dir = temp.0.join("mill");
    fs::create_dir_all(dir.join("saves")).unwrap();
    let plan = include_str!("../../../scenes/production.jsonl")
        .lines()
        .next()
        .unwrap();
    fs::write(dir.join("plan.jsonl"), format!("{plan}\n")).unwrap();
    let manifest = include_str!("../../../tests/fixtures/slots/manifest.json");
    fs::write(dir.join("manifest.json"), manifest).unwrap();
    let slots = [
        (
            "plain",
            include_bytes!("../../../tests/fixtures/slots/plain.sqlite").as_slice(),
        ),
        (
            "grain",
            include_bytes!("../../../tests/fixtures/slots/grain.sqlite").as_slice(),
        ),
    ];
    let path = |name| dir.join(format!("saves/{name}.sqlite"));
    for (name, bytes) in slots {
        fs::write(path(name), bytes).unwrap();
    }
    let mut scenario = Scenario::new(&temp.0).unwrap();
    assert_eq!(
        scenario.play("mill").err().unwrap(),
        "scenario build mismatch"
    );
    scenario.build = serde_json::from_str::<Manifest>(manifest).unwrap().build;
    let mut play = scenario.play("mill").unwrap();
    let mut replies = include_str!("../../../tests/fixtures/slots/replies.jsonl").lines();
    for (slot, _) in slots {
        let (revision, report) = play.open_slot(slot).unwrap();
        let mut reply = serde_json::json!({
            "result":"loaded","slot":slot,"revision":revision,"paused":true,
            "target":report.target,"checked":report.checked,"fingerprint":report.fingerprint
        });
        if let Some(cursor) = report.checkpoint {
            reply["checkpoint"] = serde_json::json!(cursor);
        }
        assert_eq!(reply.to_string(), replies.next().unwrap());
    }
    for cmd in [Command::Step { ticks: 53 }, Command::Fingerprint {}] {
        let reply = play.execute(cmd).unwrap();
        assert_eq!(
            serde_json::to_string(&reply).unwrap(),
            replies.next().unwrap()
        );
    }
    assert_eq!(replies.next(), None);
    drop(play);
    for (name, bytes) in slots {
        assert!(fs::read(path(name)).unwrap() == bytes, "rewrote {name}");
    }
}

#[test]
fn v1_slot_keeps_its_journal_until_an_explicit_save() {
    let mut lines = include_str!("../../../scenes/production.jsonl").lines();
    let (temp, scenario) = fixture(lines.next().unwrap());
    let mut play = scenario.play("mill").unwrap();
    step(&mut play, lines.next().unwrap());
    play.save_slot("grain", 0).unwrap();
    drop(play);
    let path = temp.0.join("mill/saves/grain.sqlite");
    let (name, revision, manifest, seal, bytes, _) = tuple(&path);
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE journal; DROP TABLE generation; PRAGMA user_version=1;")
        .unwrap();
    db.execute_batch(OLD_GENERATION).unwrap();
    db.execute_batch(OLD_JOURNAL).unwrap();
    db.execute(
        "INSERT INTO generation VALUES(1,?,?,?,?)",
        params![name, revision, manifest, seal],
    )
    .unwrap();
    db.execute("INSERT INTO journal VALUES(1,?)", [bytes])
        .unwrap();
    drop(db);

    let before = fs::read(&path).unwrap();
    let mut play = scenario.play("mill").unwrap();
    assert_eq!(play.open_slot("grain").unwrap().0, 1);
    assert!(play.save_checkpoint("grain", 0).is_err());
    assert!(fs::read(&path).unwrap() == before);
    step(&mut play, r#"{"op":"step","ticks":43}"#);
    let (revision, cursor) = play.save_checkpoint("grain", 1).unwrap();
    drop(play);
    assert_eq!(revision, 2);
    let (loaded, report) = scenario.play("mill").unwrap().open_slot("grain").unwrap();
    assert_eq!((loaded, report.checkpoint), (2, Some(cursor)));
}

#[test]
fn checkpoint_full_crowd_and_both_blob_limits_round_trip() {
    let level = "r".repeat(64);
    let plan = include_str!("../../../scenes/ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    let (temp, scenario) = fixture(&plan.replace("ridge", &level));
    let path = temp
        .0
        .canonicalize()
        .unwrap()
        .join("mill/saves/grain.sqlite");
    let mut play = scenario.play("mill").unwrap();
    let flow = serde_json::json!({"from":"west","to":"east","count":2048,"interval_ticks":1});
    step(
        &mut play,
        &serde_json::json!({"op":"traffic","flows":vec![flow;8]}).to_string(),
    );

    // Synthetic density, real route and clocks: put every released walker
    // at the same entrance, then let one normal step record the waiting line.
    let Some(crate::Trial::Traffic(t)) = &mut play.session.trial else {
        unreachable!()
    };
    let first = t.agents[0].clone();
    assert_eq!(first.level.as_ref(), Some(&level));
    t.tick = 2047;
    for a in &mut t.agents {
        let (lane, release) = (a.lane, a.release);
        a.clone_from(&first);
        (a.lane, a.release) = (lane, release);
    }
    step(&mut play, r#"{"op":"step","ticks":1}"#);
    let (_, target) = play.save_checkpoint("grain", 0).unwrap();
    drop(play);
    let mut next = scenario.play("mill").unwrap();
    assert_eq!(next.open_slot("grain").unwrap().1.checkpoint, Some(target));
    let t = next.session.traffic().unwrap();
    assert_eq!(t.census().on_road, 16_384);
    assert!(t.agents.iter().all(|a| a.level.as_ref() == Some(&level)));
    drop(next);

    // JSON trailing whitespace exercises both exact caps simultaneously.
    let (_, _, manifest, _, mut trace, checkpoint) = tuple(&path);
    let mut bytes = checkpoint.unwrap();
    assert!(bytes.len() > 3 << 20);
    eprintln!("16,384 walkers: {} checkpoint bytes", bytes.len());
    let head = SlotTrace::decode(&trace).unwrap().head().to_owned();
    trace.resize(MAX_TRACE, b' ');
    bytes.resize(MAX_CHECKPOINT, b' ');
    let mut slot = Slot::connect(&path, "grain").unwrap();
    for revision in 1..=2 {
        slot.write(revision, None, &manifest, &head, &trace, Some(&bytes))
            .unwrap();
        eprintln!(
            "after replacing revision {revision}: {} database bytes",
            fs::metadata(&path).unwrap().len()
        );
    }
    drop(slot);
    let mut next = scenario.play("mill").unwrap();
    let (revision, report) = next.open_slot("grain").unwrap();
    assert_eq!(revision, 3);
    assert_eq!(report.checkpoint, Some(target));
    drop(next);

    // Invalid JSON and seal: the byte guard must fire before either.
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE journal SET checkpoint=zeroblob(?)",
            [10_485_761_i64],
        )
        .unwrap();
    let Err(error) = scenario.play("mill").unwrap().open_slot("grain") else {
        panic!("opened oversized checkpoint")
    };
    assert_eq!(error, "cannot open slot: checkpoint exceeds 10485760 bytes");
}
