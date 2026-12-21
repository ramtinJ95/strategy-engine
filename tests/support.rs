use serde_json::{Value, json};
use strategy_engine::Session;

const RIG: &str = include_str!("../scenes/support.json");

fn reply(s: &mut Session, input: Value) -> Vec<u8> {
    serde_json::to_vec(&s.execute(serde_json::from_value(input).unwrap()).unwrap()).unwrap()
}

fn support(s: &mut Session, without: Option<&str>) -> Result<Value, String> {
    let input = json!({"op":"support","site":"rig","without":without});
    let reply = s.execute(serde_json::from_value(input).unwrap())?;
    Ok(serde_json::to_value(reply).unwrap())
}

fn read(s: &mut Session, without: &str) -> Value {
    support(s, Some(without)).unwrap()
}

// Place unit cubes side by side, unrelated to connectivity.
fn graph(rows: &[(&str, bool, &[&str])]) -> String {
    let mut blocks = Vec::new();
    for (i, (id, root, parents)) in rows.iter().enumerate() {
        let group = json!({"id":id,"root":root,"parents":parents});
        blocks.push(json!({"group":group,"center":[i,0.5,0],"size":[1,1,1]}));
    }
    Value::Array(blocks).to_string()
}

#[test]
fn diamond_loses_only_dependants_in_id_order() {
    let mut s = Session::default();
    s.load_support_fixture(&graph(&[
        ("E", true, &[]),
        ("D", false, &["C", "B"]),
        ("C", false, &["A"]),
        ("B", false, &["A"]),
        ("A", true, &[]),
    ]))
    .unwrap();
    assert_eq!(read(&mut s, "A")["unsupported"], json!(["B", "C", "D"]));
    for id in ["B", "C", "D", "E"] {
        assert_eq!(read(&mut s, id)["unsupported"], json!([]));
    }
}

#[test]
fn only_authored_support_counts() {
    let mut s = Session::default();
    reply(
        &mut s,
        json!({"op":"site","id":"rig","center":[0,0],"size":[16,16]}),
    );
    assert_eq!(
        support(&mut s, None).unwrap_err(),
        "site has no authored support groups"
    );
    s.load_support_fixture(RIG).unwrap();
    assert_eq!(
        support(&mut s, Some("missing")).unwrap_err(),
        "unknown support group"
    );
    let report = support(&mut s, None).unwrap();
    assert_eq!(report["unsupported"], json!([]));
    assert_eq!(
        report["groups"],
        json!([
            {"id":"left","root":true,"parents":[]},{"id":"neighbour","root":true,"parents":[]},
            {"id":"post","root":true,"parents":[]},{"id":"beam","root":false,"parents":["post"]},
            {"id":"right","root":true,"parents":[]},{"id":"control","root":false,"parents":["left","right"]}
        ])
    );
    // The rooted neighbour meets the beam at x=2 but does not carry it.
    assert_eq!(read(&mut s, "post")["unsupported"], json!(["beam"]));
    for id in ["left", "right", "neighbour", "beam", "control"] {
        assert_eq!(read(&mut s, id)["unsupported"], json!([]));
    }
    // A group may have both a parent and its own anchor.
    s.load_support_fixture(&graph(&[("A", true, &[]), ("B", true, &["A"])]))
        .unwrap();
    assert_eq!(read(&mut s, "A")["unsupported"], json!([]));
}

#[test]
fn probes_and_trial_are_byte_identical_between_reads() {
    let (mut control, mut probe) = (Session::default(), Session::default());
    for s in [&mut control, &mut probe] {
        s.load_support_fixture(RIG).unwrap();
        reply(
            s,
            json!({"op":"travel","route":{"points":[[-4,0],[4,0]]},"width":0.6,"height":1.8,"speed":2}),
        );
    }
    for cmd in [
        json!({"op":"pick","camera":{"target":[0,-2],"target_y":2.75,"span":10},"pixel":[480,300]}),
        json!({"op":"shelter","at":[0,1,-2]}),
        json!({"op":"sweep","from":[0,2.75,-4],"to":[0,2.75,0],"size":[0.5,0.5,0.5]}),
        json!({"op":"inspect"}),
        json!({"op":"step","ticks":30}),
    ] {
        let expected = reply(&mut control, cmd.clone());
        if matches!(cmd["op"].as_str(), Some("pick" | "shelter" | "sweep")) {
            assert!(
                std::str::from_utf8(&expected)
                    .unwrap()
                    .contains(r#""site":"rig""#)
            );
        }
        assert_eq!(read(&mut probe, "post")["unsupported"], json!(["beam"]));
        assert_eq!(reply(&mut probe, cmd), expected);
    }
}

#[test]
fn rejected_graph_keeps_the_rig() {
    let mut s = Session::default();
    s.load_support_fixture(RIG).unwrap();
    let before = read(&mut s, "post");
    let a: (&str, bool, &[&str]) = ("A", true, &[]);
    let on = |id| (id, false, &["A"][..]);
    for (rows, why) in [
        (vec![a; 33], "at most 32 support groups"),
        (
            vec![("", true, &[])],
            "id must be 1..64 ASCII letters, digits, underscores or hyphens",
        ),
        (vec![a, a], "duplicate support id"),
        (
            vec![a, on("B"), on("C"), on("D"), on("E"), on("B")],
            "duplicate support id",
        ),
        (vec![a, ("B", false, &["Z"])], "dangling support edge"),
        (vec![("A", false, &[])], "support graph needs a root"),
        (
            vec![a, ("B", false, &["C"]), ("C", false, &["B"])],
            "support cycle",
        ),
        (vec![a, ("B", false, &["B"])], "support self-edge"),
        (
            vec![a, on("B"), on("C"), on("D"), on("E"), on("F")],
            "support fan-out exceeds 4",
        ),
        (vec![a, ("B", false, &["A", "A"])], "duplicate support edge"),
        (vec![a, ("B", false, &[])], "unrooted group without parents"),
        (
            vec![a, ("B", false, &["A", "C", "D", "E", "F"])],
            "support fan-in exceeds 4",
        ),
    ] {
        assert_eq!(s.load_support_fixture(&graph(&rows)).unwrap_err(), why);
        assert_eq!(read(&mut s, "post"), before);
    }
}

#[test]
fn support_fixture_is_bounded_before_parsing() {
    use std::{fs, path::Path, process::Command};

    let run = |path: &Path| {
        Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
            .arg("--support-fixture")
            .arg(path)
            .output()
            .unwrap()
    };
    let dir = std::env::temp_dir().join(format!("support-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("rig.json");
    let refusal = "support fixture: expected regular file up to 32768 bytes";
    let check_file = |path: &Path| {
        let out = run(path);
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8(out.stderr).unwrap().contains(refusal));
    };
    check_file(&dir);

    let mut s = Session::default();
    let mut text = format!("{RIG:<32768}");
    fs::write(&path, &text).unwrap();
    assert!(run(&path).status.success());
    s.load_support_fixture(&text).unwrap();

    // Invalid at exactly the limit: still a JSON error, not a size error.
    text.replace_range(..1, "!");
    fs::write(&path, &text).unwrap();
    let parse = s.load_support_fixture(&text).unwrap_err();
    assert!(parse.contains("line 1 column 1"), "{parse}");
    let out = run(&path);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stderr).unwrap().contains(&parse));

    text.push(' ');
    fs::write(&path, &text).unwrap();
    check_file(&path);
    assert_eq!(
        s.load_support_fixture(&text).unwrap_err(),
        "support fixture exceeds 32768 bytes"
    );
    assert_eq!(read(&mut s, "post")["unsupported"], json!(["beam"]));
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn support_fixture_requires_a_filename_not_a_flag() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
        .args(["--support-fixture", "--schema"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr).unwrap().contains("usage:"));
}

#[test]
fn block_limits_include_the_boundary_not_the_next_sliver() {
    let mut s = Session::default();
    let block = |center, size| {
        json!([{
            "group":{"id":"a","root":true,"parents":[]}, "center":center, "size":size
        }])
        .to_string()
    };
    for center in [[7.5, 0.5, -7.5], [-7.5, 7.5, 7.5]] {
        s.load_support_fixture(&block(center, [1.; 3])).unwrap();
    }
    s.load_support_fixture(&block([0., 0.05, 0.], [0.1; 3]))
        .unwrap();
    // The accepted cube spans y=0..0.1. A one-metre cube straddling
    // the floor would also cover 0.01, but would newly cover 0.2.
    let probes =
        |s: &mut Session| [0.01, 0.2].map(|y| reply(s, json!({"op":"shelter","at":[0,y,0]})));
    let before = probes(&mut s);
    // The fixture decodes both sizes and centres as f32.
    for (center, size) in [
        ([0., 1., 0.], [1., 0.1_f32.next_down(), 1.]),
        ([0., 1., 0.], [-1., 1., 1.]),
        ([7.500001, 1., 0.], [1.; 3]),
        ([-7.500001, 1., 0.], [1.; 3]),
        ([0., 1., 7.500001], [1.; 3]),
        ([0., 1., -7.500001], [1.; 3]),
        ([0., 7.500001, 0.], [1.; 3]),
        ([0., 0.5_f32.next_down(), 0.], [1.; 3]),
    ] {
        assert_eq!(
            s.load_support_fixture(&block(center, size)).unwrap_err(),
            "support fixture block outside test rig or too small",
            "{center:?} {size:?}"
        );
        assert_eq!(probes(&mut s), before, "{center:?} {size:?}");
    }
}

#[test]
fn only_an_accepted_fixture_replaces_the_map_and_clears_the_trial() {
    let (mut control, mut s) = (Session::default(), Session::default());
    for session in [&mut control, &mut s] {
        reply(
            session,
            json!({"op":"road","id":"lane","points":[[-4,0],[4,0]]}),
        );
        reply(
            session,
            json!({"op":"travel","route":{"points":[[-4,0],[4,0]]},"width":0.6,"height":1.8,"speed":2}),
        );
        reply(session, json!({"op":"step","ticks":30}));
    }
    assert_eq!(
        s.load_support_fixture("[]").unwrap_err(),
        "support graph needs a root"
    );
    for cmd in [json!({"op":"inspect"}), json!({"op":"step","ticks":1})] {
        assert_eq!(reply(&mut s, cmd.clone()), reply(&mut control, cmd));
    }
    s.load_support_fixture(RIG).unwrap();
    assert_eq!(
        s.execute(strategy_engine::Command::Step { ticks: 1 })
            .unwrap_err(),
        "start a travel or traffic trial first"
    );
}
