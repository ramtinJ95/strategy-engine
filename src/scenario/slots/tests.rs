use super::*;
pub(crate) use crate::test_common as common;
use std::fs;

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
