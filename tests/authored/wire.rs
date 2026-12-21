use super::{DOOR_MAP, EXTENT, LAYOUT, MAP, READY, SMALL, fixture, snapshot};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use strategy_engine::Session;

const BIN: &str = env!("CARGO_BIN_EXE_strategy-engine");
const DESCRIBE: &str = r#"{"op":"describe_authored","revision":"v1"}"#;

fn run(root: &Path, input: &[u8], exit: i32) -> Vec<Value> {
    let dir = root.join("v1");
    let before = snapshot(&dir);
    let mut child = Command::new(BIN)
        .arg("--authored")
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let output = std::thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(input).unwrap());
        child.wait_with_output().unwrap()
    });
    assert_eq!(
        output.status.code(),
        Some(exit),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(snapshot(&dir), before);
    let lines = String::from_utf8(output.stdout).unwrap();
    lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn verify(expected: &Value) -> Value {
    json!({"op":"verify_authored","revision":"v1","expected":expected})
}

#[test]
fn authored_schema_exposes_only_read_only_operations() {
    let output = Command::new(BIN)
        .args(["--authored", "--schema"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let schema: Value = serde_json::from_slice(&output.stdout).unwrap();
    let ops = schema["oneOf"].as_array().unwrap();
    assert_eq!(ops.len(), 2);
    for (op, required) in [
        ("describe_authored", json!(["op", "revision"])),
        ("verify_authored", json!(["op", "revision", "expected"])),
    ] {
        let query = ops
            .iter()
            .find(|q| q["properties"]["op"]["const"] == op)
            .unwrap();
        assert_eq!(query["required"], required);
        assert_eq!(query["additionalProperties"], false);
    }
    let pins = &schema["$defs"]["AuthoredDescription"];
    assert_eq!(pins["additionalProperties"], false);
    assert_eq!(
        pins["required"],
        json!([
            "revision",
            "build",
            "fingerprint_version",
            "source",
            "layout",
            "authored"
        ])
    );
}

#[test]
fn authored_stream_describes_then_verifies_only_its_own_pins() {
    let (dir, _) = fixture(READY);
    super::add_notes(&dir.0.join("v1"));
    let replies = run(&dir.0, DESCRIBE.as_bytes(), 0);
    assert_eq!(replies.len(), 1);
    let description = &replies[0]["description"];
    assert_eq!(replies[0]["result"], "described");
    // The executable, not the integration test harness, is the build pin.
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = fs::File::open(BIN).unwrap();
    let mut hash = Sha256::new_with_prefix(b"strategy-engine/fingerprint\0")
        .chain_update(2u32.to_le_bytes())
        .chain_update(5u64.to_le_bytes())
        .chain_update(b"build")
        .chain_update(file.metadata().unwrap().len().to_le_bytes());
    let mut buf = [0; 8192];
    loop {
        let n = file.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let build: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        description,
        &json!({
            "revision":"v1","fingerprint_version":2,"build":build,
            "source":"dd373eb378439da509e80d5c638dee2287786781068f041e773853f96d1407fe",
            "layout":LAYOUT,"authored":"3cade7cc7ff43363f29aadee8206fe22a3d00854f416c5a107babe14ae504599"
        })
    );

    let mut stale = description.clone();
    let mut checks = vec![];
    for (field, value, reason) in [
        (
            "authored",
            json!("0".repeat(64)),
            "authored source mismatch",
        ),
        ("layout", json!("0".repeat(64)), "plan layout mismatch"),
        ("source", json!("0".repeat(64)), "plan source mismatch"),
        ("build", json!("0".repeat(64)), "scenario build mismatch"),
        ("revision", json!("other"), "scenario revision mismatch"),
        (
            "fingerprint_version",
            json!(3),
            "unsupported scenario or fingerprint version",
        ),
    ] {
        stale[field] = value;
        checks.push((verify(&stale), json!({"result":"error","error":reason})));
    }
    checks.push((
        verify(description),
        json!({"result":"verified","description":description}),
    ));
    let input: String = checks
        .iter()
        .map(|(query, _)| format!("{query}\n"))
        .collect();
    let expected: Vec<_> = checks.into_iter().map(|(_, reply)| reply).collect();
    assert_eq!(run(&dir.0, input.as_bytes(), 1), expected);
}

#[test]
fn authored_verification_checks_raw_bytes_before_parsing_and_rederives_the_rest() {
    let (dir, scenario) = fixture(DOOR_MAP);
    let revision = dir.0.join("v1");
    let plan = revision.join("plan.jsonl");
    let extent = revision.join("extent.json");
    fs::write(&extent, SMALL).unwrap();
    let expected = scenario.describe_authored("v1").unwrap();
    let reject = |expected, reason: &str| {
        let before = snapshot(&revision);
        assert_eq!(
            scenario.verify_authored("v1", expected).unwrap_err(),
            reason
        );
        assert_eq!(snapshot(&revision), before);
    };
    fs::write(&plan, format!("{DOOR_MAP}\n")).unwrap();
    reject(&expected, "plan source mismatch");
    fs::write(&plan, "not json").unwrap();
    fs::write(&extent, "not json").unwrap();
    reject(&expected, "plan source mismatch");
    fs::write(&plan, DOOR_MAP.replace("east", "west")).unwrap();
    fs::write(&extent, SMALL).unwrap();
    let mut rebound = serde_json::to_value(&expected).unwrap();
    // Independent west-door source from the bind vectors.
    rebound["source"] = json!("a0f3b756312e7530234112607ba044ae27e67fe4813e1358496ab0469cc403d9");
    let rebound = serde_json::from_value(rebound).unwrap();
    reject(&rebound, "plan layout mismatch");
    fs::write(&plan, DOOR_MAP).unwrap();
    fs::write(&extent, SMALL.replace("-48", "-96")).unwrap();
    reject(&expected, "authored source mismatch");
    fs::write(&extent, SMALL.replace("-48", "48")).unwrap();
    reject(&expected, "authored geometry outside extent");
    fs::write(&extent, SMALL.replace("flat-dry-v1", "other")).unwrap();
    reject(&expected, "unsupported exterior generator");
}

#[test]
fn authored_checks_do_not_replace_the_active_delivery() {
    let mut commands = include_str!("../../scenes/production.jsonl").lines();
    // Keep the delivery on a plan accepted by both resident and authored readers.
    let mut map: Value = serde_json::from_str(commands.next().unwrap()).unwrap();
    map["plan"].as_object_mut().unwrap().remove("terrace");
    let (dir, scenario) = fixture(&map.to_string());
    let revision = dir.0.join("v1");
    fs::write(
        revision.join("manifest.json"),
        serde_json::to_vec(&scenario.describe("v1").unwrap()).unwrap(),
    )
    .unwrap();
    let mut live = Session::default();
    scenario.open("v1", &mut live).unwrap();
    for line in commands.chain([r#"{"op":"step","ticks":60}"#]) {
        live.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let fingerprint = |s: &mut Session| {
        serde_json::to_vec(&s.execute(strategy_engine::Command::Fingerprint {}).unwrap()).unwrap()
    };
    let before = fingerprint(&mut live);
    let expected = scenario.describe_authored("v1").unwrap();
    scenario.verify_authored("v1", &expected).unwrap();
    fs::write(
        revision.join("extent.json"),
        EXTENT.replace("-2304", "-2256"),
    )
    .unwrap();
    let changed = snapshot(&revision);
    assert_eq!(
        scenario.verify_authored("v1", &expected).unwrap_err(),
        "authored source mismatch"
    );
    assert_eq!(snapshot(&revision), changed);
    assert_eq!(fingerprint(&mut live), before);
}

#[test]
fn authored_stream_is_bounded_strict_and_recovers_after_each_bad_line() {
    let (dir, _) = fixture(MAP);
    let valid = format!("{DESCRIBE:4096}");
    let mut input = format!(
        "{valid}\r\n{valid} \r\n{valid} \n{}\n{DESCRIBE}\n",
        "x".repeat(65536)
    )
    .into_bytes();
    input.extend([0xff, b'\n']);
    for bad in [
        "",
        " \t",
        r#"{"op":"map","plan":{"sites":{}}}"#,
        r#"{"op":"describe_authored","revision":"v1","extra":0}"#,
        r#"{"op":"describe_authored","revision":"v1","revision":"v1"}"#,
        r#"{"op":"verify_authored","revision":"v1"}"#,
        r#"{"op":"verify_authored","revision":"v1","expected":["v1","x",2,"s","l","a"]}"#,
        r#"{"op":"verify_authored","revision":"v1","expected":{"revision":"v1","build":"x","fingerprint_version":2,"source":"s","layout":"l","authored":"a","bake":false}}"#,
        r#"{"op":"verify_authored","revision":"v1","expected":{"revision":"v1","build":"x","fingerprint_version":2,"source":"s","layout":"l","authored":"a","authored":"a"}}"#,
        &"{".repeat(4096),
    ] {
        input.extend_from_slice(bad.as_bytes());
        input.push(b'\n');
    }
    input.extend_from_slice(valid.as_bytes());
    let replies = run(&dir.0, &input, 1);
    assert_eq!(replies.len(), input.split(|&v| v == b'\n').count());
    assert_eq!(replies[0]["result"], "described");
    assert_eq!(replies.last(), Some(&replies[0]));
    for reply in &replies[1..4] {
        assert_eq!(
            reply,
            &json!({"result":"error","error":"authored input exceeds 4096 bytes"})
        );
    }
    assert_eq!(replies[4], replies[0]);
    for reply in &replies[5..replies.len() - 1] {
        assert_eq!(
            reply,
            &json!({"result":"error","error":"invalid authored command"})
        );
    }
}
