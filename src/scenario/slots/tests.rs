#[path = "../../../tests/support/scenario_dir.rs"]
mod scenario_dir;

use super::*;
use std::{env, process};

// Force dirty pages to disk, then exit without any Rust or SQLite cleanup.
pub(super) fn interrupt(point: &str, db: &Connection) {
    if env::var("TEST_SLOT_EXIT").as_deref() == Ok(point) {
        db.cache_flush().unwrap();
        process::exit(77);
    }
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
    let temp = scenario_dir::ScenarioDir::new();
    let path = temp.0.canonicalize().unwrap().join("grain.sqlite");
    fs::File::create_new(&path).unwrap();
    let mut slot = Slot::connect(&path, "grain").unwrap();
    let sync: i32 = slot
        .db
        .query_one("PRAGMA synchronous", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sync, 3); // EXTRA
    slot.write(0, true, "one", "first", b"old", None).unwrap();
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
        .write(1, false, "two", "second", b"new", Some(b"checkpoint"))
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
    assert_eq!(play.save_slot("grain", 1).unwrap().0, 2);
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
    let temp = scenario_dir::ScenarioDir::new();
    let root = &temp.0;
    let dir = root.join("mill");
    let path = dir.join("saves/grain.sqlite");
    fs::create_dir(&dir).unwrap();
    let mut lines = include_str!("../../../scenes/production.jsonl").lines();
    fs::write(dir.join("plan.jsonl"), lines.next().unwrap()).unwrap();
    let scenario = Scenario::new(root).unwrap();
    let manifest = scenario.describe("mill").unwrap();
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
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
    assert_eq!(play.save_slot("grain", 0).unwrap().0, 1);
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
        let status = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env("TEST_SLOT_ROOT", root)
            .env("TEST_SLOT_EXIT", point)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(77), "{point}");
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
