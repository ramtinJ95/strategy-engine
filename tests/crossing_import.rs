//! Same recipe, different readers. Neither oracle reopens an imported plan.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
use strategy_engine::regions::{CrossingStream, Stream, import_crossing};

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
    assert_eq!(REPLAY.lines().next(), RIDGE.lines().nth(1));
    assert_eq!(REPLAY.lines().nth(7), DELIVERY.lines().nth(1));
    // Run the original layered crossing and the stair delivery's extra
    // bypass. Both are immutable; the bypass is authored before import.
    for bypass in [false, true] {
        let mut plan = source();
        if bypass {
            plan.push_str(DELIVERY.lines().next().unwrap());
            plan.push('\n');
        }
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
        for workers in ["1", "4"] {
            let actual = run(
                &["--regions", "--crossing", revision, file],
                REPLAY,
                workers,
            );
            assert_eq!(actual, expected);
        }
        let rows: Vec<_> = expected.lines().map(parse).collect();
        assert_eq!(rows.len(), 20);
        for (i, level, height) in [
            (0, "ridge", 6.120000007152557),
            (1, "ground", 1.1200000071525573),
        ] {
            let a = &rows[1]["agents"][i];
            assert_eq!(a["level"], level);
            assert_eq!(a["position"], json!([0., height, 0.]));
            assert_eq!(rows[3]["agents"][i]["arrived_at"], 720);
            assert_eq!(rows[3]["agents"][i]["wait_ticks"], 0);
        }
        let via = rows[5]["via"].as_array().unwrap();
        assert_eq!(via.len(), 17);
        for (i, x, z, level) in [
            (4, 0., 0., "ground"),
            (8, -7., 21., "ground"),
            (9, -7., 5., "ridge"),
            (12, 0., 0., "ridge"),
        ] {
            assert_eq!(via[i], json!({"at":[x,z],"level":level}));
        }
        assert_eq!(rows[6]["tick"], 2551);
        assert_eq!(rows[6]["status"], "arrived");
        for (i, tick) in [
            (2, 360),
            (4, 720),
            (9, 360),
            (12, 720),
            (15, 2551),
            (18, 3151),
        ] {
            assert_eq!(rows[i]["tick"], tick);
            assert_eq!(rows[i]["sections"].as_object().unwrap().len(), 9);
        }
        assert_eq!(
            rows[15]["combined"],
            if bypass {
                "47fd0e003c52e6462c3783237d346f329caa0847e3c8f2b613ac007c9fdc517c"
            } else {
                "aa79e1113cb52010bd03c1c387d972ad7726c8420a45618432303ec7bd89ef5b"
            }
        );
        assert_eq!(rows[16]["requests"][0]["delivered"], 1);
        assert_eq!(rows[16]["events"][5]["stage"], "delivered");
        assert_eq!(rows[16]["events"][5]["tick"], 2551);
        assert_eq!(rows[19]["requests"][0]["delivered"], 2);
    }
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
        r#"{"op":"inspect"}"#,
    ] {
        assert!(
            stream
                .execute(serde_json::from_str(edit).unwrap())
                .unwrap_err()
                .contains("read-only")
        );
    }
    let route = serde_json::from_str(REPLAY.lines().nth(5).unwrap()).unwrap();
    assert_eq!(
        stream.execute(route).unwrap_err(),
        "no road connection from north to east: no connected stairs between ground and ridge"
    );
}

#[test]
fn fixed_minute_keeps_the_resident_fingerprint_after_a_step() {
    let mut map = parse(RIDGE.lines().next().unwrap());
    map["plan"]["environment"] = json!({"minute":600});
    let plan = format!("{map}\n{ROADS}");
    let dir = Dir::new();
    let revision = dir.import(&plan).unwrap();
    let input = REPLAY.lines().take(3).collect::<Vec<_>>().join("\n");
    let resident = run(&[], &format!("{plan}{input}\n"), "1");
    let package = dir.0.join("package");
    let crossing = run(
        &[
            "--regions",
            "--crossing",
            &revision,
            package.to_str().unwrap(),
        ],
        &input,
        "1",
    );
    let fingerprint = parse(crossing.lines().nth(2).unwrap());
    assert_eq!(fingerprint["tick"], 360);
    assert_eq!(fingerprint["result"], "fingerprint");
    assert_eq!(resident.lines().last(), crossing.lines().last());
}

#[test]
fn seventeenth_directed_leg_cannot_replace_the_first_sixteen() {
    let dir = Dir::new();
    let revision = dir.import(&source()).unwrap();
    let mut stream = CrossingStream::open(&dir.0.join("package"), &revision).unwrap();
    // Four buildings give twelve directed pairs. A crate adds a wider leg.
    let sites = ["east", "west", "north", "south"];
    let mut flows = vec![];
    for from in sites {
        for to in sites {
            if from != to {
                flows.push(json!({"from":from,"to":to,"count":1,"interval_ticks":24}));
            }
        }
    }
    for i in 0..5 {
        let mut wide = flows[i].clone();
        wide["cargo"] = json!("crate");
        flows.push(wide);
    }
    let trial =
        |n: usize| serde_json::from_value(json!({"op":"traffic","flows":&flows[..n]})).unwrap();
    stream.execute(trial(16)).unwrap();
    let fingerprint = || serde_json::from_str(r#"{"op":"fingerprint"}"#).unwrap();
    let before = json!(stream.execute(fingerprint()).unwrap());
    assert_eq!(
        stream.execute(trial(17)).unwrap_err(),
        "traffic exceeds shared profile budget"
    );
    assert_eq!(json!(stream.execute(fingerprint()).unwrap()), before);
}

#[cfg(unix)]
#[test]
fn existing_destinations_and_staging_files_are_never_replaced() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let dir = Dir::new();
    let input = dir.0.join("source");
    let path = dir.0.join("package");
    let staging = dir.0.join("package.staging");
    fs::write(&input, source()).unwrap();
    let refuse = || {
        assert_eq!(
            import_crossing(&input, &path).unwrap_err(),
            "File exists (os error 17)"
        );
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    };

    fs::write(&path, b"old").unwrap();
    refuse();
    assert_eq!(fs::read(&path).unwrap(), b"old");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    refuse();
    fs::remove_dir(&path).unwrap();
    symlink("missing", &path).unwrap();
    refuse();
    assert_eq!(fs::read_link(&path).unwrap(), PathBuf::from("missing"));
    fs::remove_file(&path).unwrap();

    fs::write(&staging, b"busy").unwrap();
    refuse();
    assert_eq!(fs::read(&staging).unwrap(), b"busy");
    fs::remove_file(&staging).unwrap();
    import_crossing(&input, &path).unwrap();
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    let mode = |p| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), mode(&input));
}

#[cfg(unix)]
#[test]
fn destination_errors_match_exclusive_creation() {
    use std::os::unix::fs::PermissionsExt;

    let dir = Dir::new();
    let input = dir.0.join("source");
    fs::write(&input, source()).unwrap();
    let locked = dir.0.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    for path in [
        PathBuf::new(),
        PathBuf::from("/"),
        dir.0.join("missing/out"),
        locked.join("out"),
    ] {
        match fs::File::create_new(&path) {
            Err(original) => assert_eq!(
                import_crossing(&input, &path).unwrap_err(),
                original.to_string()
            ),
            // A privileged test process can write to a 0555 directory.
            Ok(_) if path.starts_with(&locked) => fs::remove_file(path).unwrap(),
            Ok(_) => panic!("unexpected writable destination"),
        }
    }
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fs::read_dir(&locked).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn symlinked_inputs_and_directory_sources_are_refused() {
    use std::os::unix::fs::symlink;

    let dir = Dir::new();
    let revision = dir.import(&source()).unwrap();
    let alias = dir.0.join("alias");
    symlink("source", &alias).unwrap();
    let output = dir.0.join("new");
    for path in [&dir.0, &alias] {
        assert_eq!(
            import_crossing(path, &output).unwrap_err(),
            "expected regular crossing source"
        );
    }
    assert!(!output.exists());
    fs::remove_file(&alias).unwrap();
    symlink("package", &alias).unwrap();
    assert_eq!(
        CrossingStream::open(&alias, &revision).err().unwrap(),
        PACKAGE_ERROR
    );
}

#[cfg(unix)]
#[test]
fn fifo_without_a_writer_is_rejected_before_open() {
    use std::{sync::mpsc, time::Duration};

    let dir = Dir::new();
    let fifo = dir.0.join("pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    // Bound the open itself, not the time to launch another engine.
    let (tx, rx) = mpsc::channel();
    let output = dir.0.join("new");
    std::thread::spawn(move || {
        tx.send(CrossingStream::open(&fifo, &"0".repeat(64)).err())
            .unwrap();
        tx.send(import_crossing(&fifo, &output).err()).unwrap();
    });
    let error = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("crossing open blocked on a FIFO");
    assert_eq!(error.as_deref(), Some(PACKAGE_ERROR));
    let error = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("import blocked on a FIFO");
    assert_eq!(error.as_deref(), Some("expected regular crossing source"));
}

const PACKAGE_ERROR: &str = "expected regular crossing package up to 1114124 bytes";

#[test]
fn package_must_end_at_the_last_page() {
    let dir = Dir::new();
    let revision = dir.import(&source()).unwrap();
    let path = dir.0.join("package");
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    let refusal = || CrossingStream::open(&path, &revision).err().unwrap();
    file.write_all(&[0]).unwrap();
    assert_eq!(refusal(), "wrong crossing package length");
    file.set_len(1_114_124).unwrap();
    assert_eq!(refusal(), "wrong crossing package length");
    file.set_len(1_114_125).unwrap();
    assert_eq!(refusal(), PACKAGE_ERROR);
    for length in [13, 9, 0] {
        file.set_len(length).unwrap();
        assert_eq!(refusal(), "truncated crossing package");
    }
}

#[test]
fn unsupported_plans_leave_no_file_or_sidecar() {
    let map = parse(RIDGE.lines().next().unwrap());
    let mut running = map.clone();
    running["plan"]["environment"] = json!({"minute":600,"progression":{"rate":60}});
    assert_eq!(
        reject(&format!("{running}\n{ROADS}"), "progression"),
        "environment progression is not supported"
    );
    let water = json!({"spillway":{"id":1,"at":[0,0],"release_lps":60},"runoff_mm_day":2});
    running["plan"]["hydrology"] = water.clone();
    assert_eq!(
        reject(&running.to_string(), "progression"),
        "environment progression is not supported"
    );
    for (pointer, value, reason) in [
        (
            "relief",
            json!({"seed":2,"peak":4,"half_pass":10}),
            "relief",
        ),
        ("hydrology", water, "water"),
        (
            "terrace",
            json!({"edge_z":-3,"stair_x":2,"steps":16}),
            "terrace",
        ),
        (
            "spans/ridge/west_bank",
            json!({"length":10,"height":5}),
            "bank",
        ),
        ("spans/ridge/orientation", json!("north_south"), "turned"),
        ("spans", json!({}), "exactly one"),
        ("sites/stone/level", json!("ridge"), "levelled"),
    ] {
        let mut input = map.clone();
        let (obj, field) = pointer.rsplit_once('/').unwrap_or(("", pointer));
        input["plan"]
            .pointer_mut(format!("/{obj}").trim_end_matches('/'))
            .unwrap()[field] = value;
        reject(&input.to_string(), reason);
    }
    reject(&source().replace("ridge", &"x".repeat(65)), "1..64");
    reject(
        &format!(
            "{}{{\"op\":\"road\",\"id\":\"bad\",\"points\":[]}}",
            source()
        ),
        "two points",
    );
    reject(&format!("{}{}", source(), REPLAY), "only road");
    let points: Vec<_> = (0..27).map(|x| [x, 80]).collect();
    let road = json!({"op":"road","id":"long","points":points});
    reject(&format!("{}{road}", source()), "navigation exceeds");
    reject(&" ".repeat(65537), "64 KiB");
}

fn reject(input: &str, reason: &str) -> String {
    let dir = Dir::new();
    let error = dir.import(input).unwrap_err();
    assert!(error.contains(reason), "{error}");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    // A non-writable destination must not mask a late validation error.
    fs::create_dir(dir.0.join("package")).unwrap();
    assert_eq!(dir.import(input).unwrap_err(), error);
    error
}

#[test]
fn revision_binds_source_bytes_and_cold_pages() {
    let a = Dir::new();
    let b = Dir::new();
    let file = a.0.join("package");
    let revision = a.import(&source()).unwrap();
    let other = b.import(&format!(" {}", source())).unwrap();
    assert_ne!(revision, other);
    assert!(CrossingStream::open(&file, &other).is_err());
    assert!(Stream::open_with_navigation(&file).is_err());
    let original = fs::read(&file).unwrap();
    assert!(a.import(&source()).is_err());
    assert_eq!(fs::read_dir(&a.0).unwrap().count(), 2);
    assert_eq!(fs::read(&file).unwrap(), original);
    let mut stream = CrossingStream::open(&file, &revision).unwrap();
    let mut changed = original;
    // Change the final owner page to a different *valid* prop seed.
    let seed = changed
        .windows(14)
        .rposition(|w| w == br#""asset_seed":3"#)
        .unwrap();
    changed[seed + 13] = b'4';
    fs::write(&file, &changed).unwrap();
    let traffic = serde_json::from_str(REPLAY.lines().next().unwrap()).unwrap();
    assert_eq!(
        stream.execute(traffic).unwrap_err(),
        "crossing page revision mismatch"
    );
    fs::write(&file, b"SQLite format 3\0").unwrap();
    assert!(CrossingStream::open(&file, &revision).is_err());
}
