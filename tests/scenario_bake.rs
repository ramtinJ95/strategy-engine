mod common;
#[path = "scenario_bake/digests.rs"]
mod digests;

use common::TempDir;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    time::{Duration, SystemTime},
};
use strategy_engine::{Recipe, Session, regions};

const OPEN: &str = r#"{"op":"open_scenario","revision":"r"}"#;
const DESCRIBE: &str = r#"{"op":"describe_scenario","revision":"r","bake":true}"#;
const OBSERVE: &str = r#"{"op":"inspect"}
{"op":"step","ticks":0}
{"op":"fingerprint"}
{"op":"step","ticks":1}"#;

fn parse(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

#[derive(PartialEq)]
struct Snapshot {
    directory: SystemTime,
    files: BTreeMap<PathBuf, (SystemTime, Vec<u8>)>,
}

struct Trial {
    dir: PathBuf,
    child: Child,
    out: BufReader<ChildStdout>,
    _root: TempDir,
}

impl Trial {
    fn new(scene: &str) -> Self {
        let root = TempDir::new("scenario-bake");
        let dir = root.0.join("r");
        fs::create_dir(&dir).unwrap();
        let recipe: Recipe = serde_json::from_value(parse(scene)["recipe"].take()).unwrap();
        regions::bake(recipe, &dir.join("regions.sqlite")).unwrap();
        let source = if recipe.side <= 384 {
            let mut s = Session::default();
            s.execute(strategy_engine::Command::Generate { recipe })
                .unwrap();
            json!({"op":"map","plan":s.world}).to_string()
        } else {
            scene.into()
        };
        fs::write(dir.join("plan.jsonl"), source).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
            .arg("--scenario")
            .arg(&root.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Self {
            dir,
            child,
            out,
            _root: root,
        }
    }

    fn send(&mut self, command: &str) -> String {
        writeln!(self.child.stdin.as_mut().unwrap(), "{command}").unwrap();
        let mut line = String::new();
        assert_ne!(self.out.read_line(&mut line).unwrap(), 0);
        line
    }

    fn author(&mut self) -> Value {
        let reply = parse(&self.send(DESCRIBE));
        assert_eq!(reply["result"], "described", "{reply}");
        let m = &reply["manifest"];
        digests::check(&self.db(), &m["bake"]).unwrap();
        fs::write(self.dir.join("manifest.json"), m.to_string()).unwrap();
        m.clone()
    }

    fn db(&self) -> Connection {
        Connection::open(self.dir.join("regions.sqlite")).unwrap()
    }

    fn files(&self) -> [Vec<u8>; 3] {
        assert_eq!(fs::read_dir(&self.dir).unwrap().count(), 3);
        ["plan.jsonl", "manifest.json", "regions.sqlite"]
            .map(|name| fs::read(self.dir.join(name)).unwrap())
    }

    // Backdate only the directory. Even a create/unlink pair within one
    // filesystem clock tick must move its timestamp away from the sentinel.
    fn before_open(&self) -> Snapshot {
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_WRITE_ATTRIBUTES and FILE_FLAG_BACKUP_SEMANTICS for a directory.
            options.access_mode(0x100).custom_flags(0x02000000);
        }
        options.open(&self.dir).unwrap().set_modified(old).unwrap();
        let before = self.snapshot();
        assert_eq!(before.directory, old);
        before
    }

    // Include any pre-existing sidecar, even an empty one.
    fn snapshot(&self) -> Snapshot {
        let files = fs::read_dir(&self.dir)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let modified = path.metadata().unwrap().modified().unwrap();
                let bytes = fs::read(&path).unwrap();
                (path, (modified, bytes))
            })
            .collect();
        Snapshot {
            directory: self.dir.metadata().unwrap().modified().unwrap(),
            files,
        }
    }

    fn reject(&mut self, reason: &str) {
        let prefix = format!(
            "{}{{\"op\":\"step\",\"ticks\":360}}\n",
            include_str!("../scenes/production.jsonl")
        );
        let mut control = Session::default();
        for line in prefix.lines() {
            control
                .execute(serde_json::from_str(line).unwrap())
                .unwrap();
            assert_ne!(parse(&self.send(line))["result"], "error");
        }
        let files = self.before_open();
        let error = parse(&self.send(OPEN));
        assert!(
            error["error"].as_str().is_some_and(|e| e.contains(reason)),
            "{reason}: {error}"
        );
        for cmd in OBSERVE.lines() {
            let reply = control.execute(serde_json::from_str(cmd).unwrap()).unwrap();
            assert_eq!(
                self.send(cmd),
                format!("{}\n", serde_json::to_string(&reply).unwrap()),
                "{reason}: {cmd}"
            );
        }
        assert!(files == self.snapshot(), "{reason}: changed scenario files");
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let status = self.child.wait().unwrap();
        if !std::thread::panicking() {
            // Every test exercises a refusal.
            assert_eq!(status.code(), Some(1));
        }
    }
}

#[test]
fn retained_fill_cannot_reuse_the_native_bake() {
    let mut t = Trial::new(
        r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":384,"homes":0,"trees":0,"rocks":0}}"#,
    );
    assert_eq!(parse(&t.send(DESCRIBE))["result"], "described");
    let path = t.dir.join("plan.jsonl");
    let mut map = parse(&fs::read_to_string(&path).unwrap());
    // Change only the ground, not the road network or the recipe.
    let landing = include_str!("../scenes/dry-landing.jsonl")
        .lines()
        .next()
        .unwrap();
    map["plan"]["fills"] = parse(landing)["plan"]["fills"].take();
    fs::write(path, map.to_string()).unwrap();
    let resident = t.send(r#"{"op":"describe_scenario","revision":"r"}"#);
    assert_eq!(parse(&resident)["result"], "described");
    assert_eq!(
        parse(&t.send(DESCRIBE))["error"],
        "invalid scenario bake: bake incompatible with authored plan"
    );
}

#[test]
fn authored_reader_leaves_a_format_two_revision_intact() {
    let mut t = Trial::new(
        r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":96,"homes":4,"trees":4,"rocks":3}}"#,
    );
    let manifest = t.author();
    assert_eq!(manifest["format"], 2);
    let before = t.before_open();
    let reader = strategy_engine::scenario::Scenario::new(t.dir.parent().unwrap()).unwrap();
    let error = reader.describe_authored("r").unwrap_err();
    assert!(error.starts_with("extent.json:"));
    let command = r#"{"op":"describe_authored","revision":"r"}"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
        .arg("--authored")
        .arg(t.dir.parent().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{command}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let refused: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(refused, json!({"result":"error","error":error}));
    assert!(t.snapshot() == before);
    // The existing scenario stream must not opt in or publish anything.
    let refused = parse(&t.send(command));
    assert_eq!(refused["result"], "error");
    assert_eq!(parse(&t.send(OPEN))["manifest"], manifest);
    assert!(t.snapshot() == before);
}

#[test]
fn forest_bake_binds_the_wider_halo_and_high_crowns() {
    let mut t = Trial::new(
        r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":96,"homes":0,"trees":1,"forest":true,"rocks":0}}"#,
    );
    t.author();
    assert_eq!(
        t.db()
            .execute(
                "UPDATE sites SET plan=json_remove(plan,'$.high_crown')
                 WHERE json_extract(plan,'$.high_crown')=1",
                [],
            )
            .unwrap(),
        1
    );
    t.reject("bake sites mismatch");
}

#[test]
fn synthetic_sites_bind_north_and_south_doors_and_construction() {
    let mut t = Trial::new(
        r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":96,"homes":0,"trees":0,"rocks":0}}"#,
    );
    let mut manifest = t.author();
    for (door, x) in [("north", -20), ("south", -10)] {
        let plan = json!({
            "center":[x,-10],"size":[6,5],"door":door,"disconnected":true,
            "wall_height":3.5,"roof_rise":1.5,"door_angle":30,"landmark":"twin_stacks",
            "construction":{
                "archetype":"store","roof":"hip","eave_lip":0.25,"crown_clearance":"model",
                "front_bay":"slit","side_bay":"solid","plaster":"ochre","tile":"slate"
            },
            "asset_seed":null
        });
        t.db()
            .execute(
                "INSERT INTO sites VALUES(?,0,0,?)",
                (door, plan.to_string()),
            )
            .unwrap();
    }
    t.reject("bake sites mismatch");
    // Describe regenerates the recipe, which never produces these rows.
    // Pin sites independently and require open to reach the next section
    // without activating a synthetic bake.
    manifest["bake"]["sites"] = digests::sites(&t.db()).unwrap().into();
    manifest["bake"]["terrain"] = "0".repeat(64).into();
    fs::write(t.dir.join("manifest.json"), manifest.to_string()).unwrap();
    t.reject("bake terrain mismatch");
}

#[test]
fn scenario_verifies_keyed_navigation_before_activating_a_resident_map() {
    let source = r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":96,"homes":4,"trees":4,"rocks":3}}"#;
    let mut t = Trial::new(source);
    let plain = t.author();
    assert!(plain["bake"].get("navigation").is_none());
    let path = t.dir.join("regions.sqlite");
    fs::remove_file(&path).unwrap();
    let recipe = serde_json::from_value(parse(source)["recipe"].take()).unwrap();
    regions::bake_with_navigation(recipe, &path).unwrap();
    t.reject("bake navigation mismatch");
    let keyed = t.author();
    // INTEGER PRIMARY KEY aliases rowid: reinserting in reverse would
    // still scan lines in rank order. Give each copy independent rowids.
    let db = t.db();
    for (table, key) in [("nav_lines", "rank"), ("nav_cover", "id")] {
        let physical_order = || {
            db.query_one(
                &format!("SELECT group_concat({key} ORDER BY rowid) FROM {table}"),
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
        };
        let before = physical_order();
        db.execute_batch(&format!(
            "CREATE TABLE repacked AS SELECT * FROM {table} ORDER BY {key} DESC;
             DROP TABLE {table};
             ALTER TABLE repacked RENAME TO {table};"
        ))
        .unwrap();
        assert_ne!(before, physical_order(), "{table} still in original order");
    }
    digests::check(&db, &keyed["bake"]).unwrap();
    drop(db);
    assert_eq!(parse(&t.send(OPEN))["manifest"], keyed);

    // Enlarging this cover still passes the navigation reader: it is in
    // bounds and contains the owner. Only a fresh bake pins the exact box.
    assert_eq!(
        t.db()
            .execute(
                "UPDATE nav_cover SET x0=0,z0=0,x1=1,z1=1
        WHERE id='tree1' AND (x0,z0,x1,z1)!=(0,0,1,1)",
                []
            )
            .unwrap(),
        1
    );
    t.reject("bake navigation mismatch");
    assert!(t.send(DESCRIBE).contains("bake navigation mismatch"));
    t.db()
        .execute_batch("DROP TABLE nav_cover; DROP TABLE nav_lines; DROP TABLE navigation;")
        .unwrap();
    t.reject("bake navigation mismatch");
}

#[test]
fn logical_bake_matches_plan_after_repacking_and_rejects_bad_rows() {
    let source = r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":96,"homes":4,"trees":4,"rocks":3}}"#;
    let mut t = Trial::new(source);
    let manifest = t.author();
    let path = t.dir.join("regions.sqlite");
    let pristine = fs::read(&path).unwrap();
    assert_eq!(&pristine[18..20], &[1, 1]);
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = t.dir.join(format!("regions.sqlite{suffix}"));
        fs::write(&sidecar, []).unwrap();
        t.reject("region package has a sidecar");
        fs::remove_file(sidecar).unwrap();
    }
    assert_eq!(
        t.db()
            .execute(
                "UPDATE terrain SET water=x'' WHERE x=0 AND z=0 AND water IS NULL",
                [],
            )
            .unwrap(),
        1
    );
    t.reject("bake water mismatch");
    fs::write(&path, &pristine).unwrap();
    // Independently compare every ordered site and route with resident inspect.
    let generated = parse(&t.send(source));
    let inspect = t.send(r#"{"op":"inspect"}"#);
    let db = t.db();
    let sites: Vec<_> = db
        .prepare("SELECT id,plan FROM sites ORDER BY id")
        .unwrap()
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, parse(&r.get::<_, String>(1)?)))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let plan = &generated["plan"];
    assert_eq!(sites.len(), 11);
    assert_eq!(
        sites,
        plan["sites"]
            .as_object()
            .unwrap()
            .clone()
            .into_iter()
            .collect::<Vec<_>>()
    );
    let (roads, paths): (String, String) = db
        .query_one("SELECT roads,paths FROM routes", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(parse(&roads), json!([plan["roads"]["pass"]]));
    assert_eq!(
        parse(&paths),
        json!(
            parse(&inspect)["paths"]
                .as_object()
                .unwrap()
                .values()
                .filter(|v| !v.is_null())
                .collect::<Vec<_>>()
        )
    );
    let pages = |db: &Connection| {
        db.query_one("PRAGMA page_count", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let old = pages(&db);
    db.execute_batch(
        "UPDATE source SET recipe='  '||recipe;
         UPDATE routes SET roads=' '||roads;
         CREATE TEMP TABLE copied AS SELECT * FROM sites;
         DELETE FROM sites;
         INSERT INTO sites SELECT id,x,z,plan||' ' FROM copied ORDER BY id DESC;
         CREATE TABLE overview(heights BLOB);
         INSERT INTO overview VALUES(x'0102');
         PRAGMA page_size=8192; VACUUM;",
    )
    .unwrap();
    assert_ne!(old, pages(&db));
    // A resident side has no overview payload even with a decoy table.
    digests::check(&db, &manifest["bake"]).unwrap();
    drop(db);
    let before = t.files();
    assert!(before[2] != pristine);
    assert_eq!(parse(&t.send(OPEN))["manifest"], manifest);
    assert_eq!(t.send(r#"{"op":"inspect"}"#), inspect);
    assert!(before == t.files());

    let mut stripped = manifest.clone();
    stripped.as_object_mut().unwrap().remove("bake");
    fs::write(t.dir.join("manifest.json"), stripped.to_string()).unwrap();
    t.reject("unsupported scenario");
    fs::write(t.dir.join("manifest.json"), manifest.to_string()).unwrap();
    for (sql, reason) in [
        ("PRAGMA application_id=0", "region header"),
        (
            "ALTER TABLE saves DROP COLUMN change",
            "no such column: change",
        ),
        ("PRAGMA user_version=1", "region schema"),
        ("PRAGMA user_version=9", "region schema"),
        ("PRAGMA journal_mode=WAL", "without WAL"),
        (
            "UPDATE routes SET roads=json_set(roads,'$[0][0][0]',1.25)",
            "routes mismatch",
        ),
        (
            "UPDATE source SET recipe=json_set(recipe,'$.seed',74)",
            "recipe mismatch",
        ),
        (
            "UPDATE routes SET ceiling=ceiling+0.000000001",
            "routes mismatch",
        ),
        (
            "UPDATE sites SET plan=json_set(plan,'$.asset_seed',42) WHERE id='tree1'",
            "sites mismatch",
        ),
        (
            "UPDATE sites SET id='other' WHERE id='tree1'",
            "sites mismatch",
        ),
        ("UPDATE sites SET x=1-x WHERE id='tree1'", "sites mismatch"),
        (
            "UPDATE sites SET z=1-z WHERE id='tree1'",
            "bake sites mismatch",
        ),
        (
            "PRAGMA foreign_keys=OFF; UPDATE terrain SET x=2 WHERE x=1 AND z=1",
            "unexpected region key",
        ),
        (
            "UPDATE terrain SET samples=CAST(x'0000803f'||substr(samples,5) AS BLOB) WHERE x=0 AND z=0",
            "terrain mismatch",
        ),
        ("INSERT INTO terrain VALUES(9,9,x'',NULL)", "region count"),
        (
            "UPDATE terrain SET samples=zeroblob(100000) WHERE x=0 AND z=0",
            "too big",
        ),
        ("UPDATE clock SET revision=1", "dirty region"),
        (
            r#"INSERT INTO saves VALUES('tree1','{"kind":"prop","id":"tree1","removed":true}')"#,
            "dirty region",
        ),
    ] {
        fs::write(&path, &pristine).unwrap();
        t.db().execute_batch(sql).unwrap();
        t.reject(reason);
    }
    fs::remove_file(&path).unwrap();
    let mut other: Recipe = serde_json::from_value(parse(source)["recipe"].take()).unwrap();
    other.seed += 1;
    regions::bake(other, &path).unwrap();
    t.reject("recipe mismatch");
    assert!(t.send(DESCRIBE).contains("incompatible with authored plan"));

    // Swapping the entire clean bake AND its valid identity must not
    // detach either from its own plan.
    let other = parse(&t.send(&json!({"op":"generate","recipe":other}).to_string()));
    let plan_path = t.dir.join("plan.jsonl");
    let saved = fs::read(&plan_path).unwrap();
    fs::write(
        &plan_path,
        json!({"op":"map","plan":other["plan"]}).to_string(),
    )
    .unwrap();
    let mut mixed = manifest;
    mixed["bake"] = t.author()["bake"].take();
    fs::write(&plan_path, saved).unwrap();
    fs::write(t.dir.join("manifest.json"), mixed.to_string()).unwrap();
    t.reject("incompatible with authored plan");
}

fn standing_without_negative_bed(db: &Connection) -> (usize, usize, usize, [i32; 2]) {
    let mut query = db
        .prepare("SELECT x,z,samples,water FROM terrain ORDER BY x,z")
        .unwrap();
    let mut rows = query.query([]).unwrap();
    let (mut dry, mut wet, mut vulnerable, mut first) = (0, 0, 0, None);
    while let Some(row) = rows.next().unwrap() {
        let water = row.get_ref(3).unwrap().as_blob().unwrap();
        let bed = row.get_ref(2).unwrap().as_blob().unwrap();
        let value = |b: &[u8]| f32::from_le_bytes(b[..4].try_into().unwrap());
        if water.is_empty() {
            dry += 1;
        } else if water.as_chunks::<20>().0.iter().any(|s| value(s) > 0.) {
            wet += 1;
            if bed.as_chunks::<4>().0.iter().all(|s| value(s) >= 0.) {
                vulnerable += 1;
                first.get_or_insert([row.get(0).unwrap(), row.get(1).unwrap()]);
            }
        }
    }
    (dry, wet, vulnerable, first.unwrap())
}

#[test]
fn water_checksum_distinguishes_dry_from_dropped() {
    let mut t = Trial::new(include_str!("../scenes/river.jsonl"));
    let (dry, wet, vulnerable, key) = standing_without_negative_bed(&t.db());
    assert_eq!((dry, wet, vulnerable), (55, 8, 3));
    t.author();
    assert_eq!(parse(&t.send(OPEN))["result"], "opened");
    let dry: Vec<u8> = t
        .db()
        .query_one("SELECT water FROM terrain WHERE x=0 AND z=0", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(dry.is_empty());
    t.db()
        .execute("UPDATE terrain SET water=NULL WHERE x=0 AND z=0", [])
        .unwrap();
    t.reject("bake water mismatch");
    t.db()
        .execute("UPDATE terrain SET water=x'' WHERE x=0 AND z=0", [])
        .unwrap();
    t.db()
        .execute(
            "UPDATE terrain SET water=zeroblob(length(water)) WHERE x=? AND z=?",
            key,
        )
        .unwrap();
    t.reject("water mismatch");
    t.db()
        .execute("UPDATE terrain SET water=x'' WHERE x=? AND z=?", key)
        .unwrap();
    t.reject("water mismatch");
    assert!(t.send(DESCRIBE).contains("water mismatch"));
}

#[test]
fn bake_only_survey_checks_overview_and_rejects_writes_and_resident_commands() {
    let source = r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":768,"homes":0,"trees":1,"rocks":0}}"#;
    let mut t = Trial::new(source);
    let manifest = t.author();
    assert_eq!(manifest["format"], 2);
    let path = t.dir.join("regions.sqlite");
    let clean = fs::read(&path).unwrap();
    // Corrupt before opening: an active survey pins its read transaction.
    t.db()
        .execute("UPDATE overview SET heights=zeroblob(length(heights))", [])
        .unwrap();
    t.reject("bake overview mismatch");
    fs::write(&path, clean).unwrap();
    let before = t.before_open();
    assert_eq!(parse(&t.send(OPEN))["manifest"], manifest);
    let inspect = r#"{"op":"region","action":{"op":"inspect"}}"#;
    let survey = t.send(inspect);
    assert_eq!(parse(&survey)["side"], 768);
    let save = r#"{"op":"region","action":{"op":"save","changes":[{"kind":"prop","id":"tree1_1","removed":true}]}}"#;
    assert_eq!(parse(&t.send(save))["error"], "scenario bake is read-only");
    assert_eq!(
        parse(&t.send(r#"{"op":"inspect"}"#))["error"],
        "bake-only scenario requires a region action"
    );
    assert_eq!(t.send(inspect), survey);
    assert!(before == t.snapshot());
}

#[test]
#[ignore = "release: preflight the complete 4096-region long river"]
fn long_river_checks_standing_water_and_overview_before_survey() {
    let mut t = Trial::new(include_str!("../scenes/long-river.jsonl"));
    let (dry, wet, vulnerable, key) = standing_without_negative_bed(&t.db());
    assert_eq!((dry, wet, vulnerable), (3958, 123, 76));
    t.author();
    let [plan, manifest, clean] = t.files();
    let path = t.dir.join("regions.sqlite");
    t.db()
        .execute("UPDATE terrain SET water=x'' WHERE x=? AND z=?", key)
        .unwrap();
    t.reject("water mismatch");
    fs::write(&path, &clean).unwrap();
    t.db()
        .execute("UPDATE overview SET heights=zeroblob(length(heights))", [])
        .unwrap();
    t.reject("overview mismatch");
    fs::write(&path, &clean).unwrap();
    assert_eq!(parse(&t.send(OPEN))["result"], "opened");
    t.send(r#"{"op":"region","action":{"op":"focus","at":[88,40]}}"#);
    assert_eq!(
        parse(&t.send(r#"{"op":"region","action":{"op":"settle"}}"#))["ready"],
        true
    );
    let water = r#"{"op":"region","action":{"op":"water","at":[88,40]}}"#;
    let sample = t.send(water);
    assert!(parse(&sample)["depth"].as_f64().unwrap() > 0.);
    let missing = t.send(r#"{"op":"open_scenario","revision":"absent"}"#);
    assert!(missing.contains("expected revision directory"));
    assert_eq!(t.send(water), sample);
    assert!(t.send(r#"{"op":"region","action":{"op":"save","changes":[{"kind":"prop","id":"tree1_1","removed":true}]}}"#).contains("read-only"));
    assert!([plan, manifest, clean] == t.files());
}
