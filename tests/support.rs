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
