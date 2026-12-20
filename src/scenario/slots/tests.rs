#[path = "../../../tests/common/mod.rs"]
mod common;

use super::*;
use std::{env, process};

// Force dirty pages to disk, then exit without any Rust or SQLite cleanup.
pub(super) fn interrupt(point: &str, db: &Connection) {
    if env::var("TEST_SLOT_EXIT").as_deref() == Ok(point) {
        db.cache_flush().unwrap();
        process::exit(77);
    }
}

fn tuple(path: &Path) -> (String, i64, String, String, Vec<u8>) {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    let integrity: String = db
        .query_one("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    db.query_one(
        "SELECT slot, revision, manifest, seal, trace FROM generation CROSS JOIN journal",
        [],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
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
    slot.write(0, Some(&path), "one", "first", b"old").unwrap();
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
    let error = slot.write(1, None, "two", "second", b"new").unwrap_err();
    assert!(error.to_string().contains("FOREIGN KEY"), "{error}");
    drop(slot);
    let (_, revision, manifest, _, trace) = tuple(&path);
    assert_eq!(revision, 1);
    assert_eq!(manifest, "one");
    assert_eq!(trace, b"old");
}

fn update(scenario: &Scenario) {
    let mut play = scenario.play("mill").unwrap();
    assert_eq!(play.open_slot("grain").unwrap().0, 1);
    step(&mut play, r#"{"op":"convoy","lane":0,"action":"release"}"#);
    step(&mut play, r#"{"op":"step","ticks":43}"#);
    assert_eq!(play.save_slot("grain", 1).unwrap().0, 2);
}

fn fixture() -> (common::TempDir, Scenario) {
    let temp = common::TempDir::new("scenario");
    let root = &temp.0;
    let dir = root.join("mill");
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
    (temp, scenario)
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
    let (temp, scenario) = fixture();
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
    if let Some(root) = env::var_os("TEST_SLOT_ROOT") {
        update(&Scenario::new(Path::new(&root)).unwrap());
        panic!("child missed requested exit");
    }
    let (temp, scenario) = fixture();
    let root = &temp.0;
    let path = root.join("mill/saves/grain.sqlite");
    let mut play = starting(&scenario);
    assert_eq!(play.save_slot("grain", 0).unwrap().0, 1);
    drop(play);
    let initial = fs::read(&path).unwrap();
    let old = tuple(&path);
    update(&scenario);
    let new = tuple(&path);
    assert_eq!((old.1, new.1), (1, 2));
    assert_ne!(old.3, new.3);
    assert_ne!(old.4, new.4);

    for point in ["journal", "generation", "before-commit", "after-commit"] {
        fs::write(&path, &initial).unwrap();
        child(root, point, 77);
        let expected = if point == "after-commit" { &new } else { &old };
        let mut next = scenario.play("mill").unwrap();
        let (revision, report) = next.open_slot("grain").unwrap();
        assert_eq!(revision, expected.1 as u64, "{point}");
        assert_eq!(report.target.tick, if revision == 1 { 0 } else { 43 });
        drop(next);
        assert!(tuple(&path) == *expected, "mixed generation after {point}");
        eprintln!("{point}: revision {revision}, exact tuple, integrity ok");
    }
}
