mod common;

use common::TempDir;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
};
use strategy_engine::{Recipe, Session, regions};

const OPEN: &str = r#"{"op":"open_scenario","revision":"r"}"#;
const DESCRIBE: &str = r#"{"op":"describe_scenario","revision":"r","bake":true}"#;

fn parse(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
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
        fs::write(self.dir.join("manifest.json"), m.to_string()).unwrap();
        m.clone()
    }

    fn db(&self) -> Connection {
        Connection::open(self.dir.join("regions.sqlite")).unwrap()
    }

    fn reject(&mut self, reason: &str) {
        let error = parse(&self.send(OPEN));
        assert!(
            error["error"].as_str().is_some_and(|e| e.contains(reason)),
            "{reason}: {error}"
        );
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let status = self.child.wait().unwrap();
        if !std::thread::panicking() {
            assert_eq!(status.code(), Some(1));
        }
    }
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
    assert_eq!(parse(&t.send(OPEN))["manifest"], keyed);

    t.db()
        .execute(
            "UPDATE nav_cover SET x0=0,z0=0,x1=1,z1=1
             WHERE id='tree1' AND (x0,z0,x1,z1)!=(0,0,1,1)",
            [],
        )
        .unwrap();
    t.reject("bake navigation mismatch");
}

#[test]
fn water_checksum_distinguishes_dry_from_dropped() {
    let mut t = Trial::new(include_str!("../scenes/river.jsonl"));
    t.author();
    assert_eq!(parse(&t.send(OPEN))["result"], "opened");
    t.db()
        .execute("UPDATE terrain SET water=NULL WHERE x=0 AND z=0", [])
        .unwrap();
    t.reject("bake water mismatch");
}

#[test]
fn bake_only_survey_checks_overview_and_rejects_writes() {
    let source = r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":768,"homes":0,"trees":1,"rocks":0}}"#;
    let mut t = Trial::new(source);
    let manifest = t.author();
    assert_eq!(manifest["format"], 2);
    assert_eq!(parse(&t.send(OPEN))["manifest"], manifest);
    let inspect = r#"{"op":"region","action":{"op":"inspect"}}"#;
    assert_eq!(parse(&t.send(inspect))["side"], 768);
    let save = r#"{"op":"region","action":{"op":"save","changes":[{"kind":"prop","id":"tree1_1","removed":true}]}}"#;
    assert!(parse(&t.send(save))["error"].is_string());
    // A hand-edited recipe the baker would refuse never takes over the bake.
    let mut edited = parse(source);
    edited["recipe"]["walls"] = json!([{"points":[[-8, 0], [4, 0], [8, 0]]}]);
    fs::write(t.dir.join("plan.jsonl"), edited.to_string()).unwrap();
    let refused = parse(&t.send(DESCRIBE));
    assert!(
        refused["error"]
            .as_str()
            .is_some_and(|e| e.contains("wall must fit")),
        "{refused}"
    );
}
