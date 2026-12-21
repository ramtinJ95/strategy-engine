//! Same recipe, different readers. Neither oracle reopens an imported plan.
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
use strategy_engine::regions::{CrossingStream, import_crossing};

const BIN: &str = env!("CARGO_BIN_EXE_strategy-engine");
const RIDGE: &str = include_str!("../scenes/ridge.jsonl");
const ROADS: &str = include_str!("terrain/layered-roads.jsonl");
const DELIVERY: &str = include_str!("terrain/stair-delivery.jsonl");
const REPLAY: &str = include_str!("terrain/crossing-replay.jsonl");

fn source() -> String {
    format!("{}\n{ROADS}", RIDGE.lines().next().unwrap())
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "crossing-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn import(&self, source: &str) -> Result<String, String> {
        let input = self.0.join("source");
        fs::write(&input, source).unwrap();
        import_crossing(&input, &self.0.join("package"))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn run(args: &[&str], input: &str, workers: &str) -> String {
    let mut child = Command::new(BIN)
        .args(args)
        .env("STRATEGY_WORKERS", workers)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn parse(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

#[test]
fn crossing_replay_matches_resident_and_pinned_landings() {
    let plan = source();
    let dir = Dir::new();
    let package = dir.0.join("crossing");
    let file = package.to_str().unwrap();
    let input = dir.0.join("map");
    fs::write(&input, &plan).unwrap();
    let imported = parse(&run(
        &["--import-crossing", input.to_str().unwrap(), file],
        "",
        "1",
    ));
    let revision = imported["revision"].as_str().unwrap();
    fs::remove_file(input).unwrap();

    let resident = run(&[], &format!("{plan}{REPLAY}"), "1");
    let expected = resident
        .strip_prefix(&"{\"result\":\"applied\"}\n".repeat(plan.lines().count()))
        .unwrap();
    let actual = run(&["--regions", "--crossing", revision, file], REPLAY, "1");
    assert_eq!(actual, expected);

    let rows: Vec<_> = expected.lines().map(parse).collect();
    assert_eq!(rows[6]["status"], "arrived");
    assert_eq!(rows[19]["requests"][0]["delivered"], 2);
}

#[test]
fn no_stair_no_transfer_and_no_live_edits() {
    let dir = Dir::new();
    let revision = dir
        .import(&source().replace(",\"stair_x\":-7", ""))
        .unwrap();
    let mut stream = CrossingStream::open(&dir.0.join("package"), &revision).unwrap();
    for edit in [
        RIDGE.lines().next().unwrap(),
        DELIVERY.lines().next().unwrap(),
    ] {
        assert!(stream.execute(serde_json::from_str(edit).unwrap()).is_err());
    }
    let route = serde_json::from_str(REPLAY.lines().nth(5).unwrap()).unwrap();
    assert!(stream.execute(route).is_err());
}

#[test]
fn imported_crossing_routes_around_closed_leaves() {
    use strategy_engine::{Command, Session};
    let mut scene = Session::default();
    for line in r#"{"op":"map","plan":{"sites":{},"spans":{"ridge":{"center":[0,40],"size":[36,12],"height":5,"clear_height":3.25,"opening_width":5,"stair_x":-7}}}}
{"op":"road","id":"pass","points":[[0,-12],[0,12]]}
{"op":"site","id":"plot1","center":[5,-9],"size":[5,5],"door":"west","door_angle":90}
{"op":"site","id":"plot2","center":[5,9],"size":[5,5],"door":"west","door_angle":90}
{"op":"wall","id":"watch","points":[[-14,0],[4,0],[8,0]],"openings":[[0,0]]}
{"op":"gate_closure","id":"watch-gate1","action":"close"}"#
        .lines()
    {
        scene.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let route: Command =
        serde_json::from_str(r#"{"op":"route","from":"plot1","to":"plot2"}"#).unwrap();
    assert!(scene.execute(route.clone()).is_err());
    let plan = serde_json::to_string(&scene.world).unwrap();
    let dir = Dir::new();
    let revision = dir
        .import(&format!("{{\"op\":\"map\",\"plan\":{plan}}}"))
        .unwrap();
    let mut stream = CrossingStream::open(&dir.0.join("package"), &revision).unwrap();
    assert!(stream.execute(route).is_err());
}
