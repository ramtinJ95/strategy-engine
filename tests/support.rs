use serde_json::{Value, json};
use strategy_engine::Session;

const RIG: &str = include_str!("../scenes/support.json");
const ROOF: &str = include_str!("../scenes/support-roof.json");

fn rig(source: &str) -> Session {
    let mut s = Session::default();
    s.load_support_fixture(source).unwrap();
    s
}

fn remove(s: &mut Session, id: &str) -> Value {
    serde_json::to_value(s.remove_support("rig", id).unwrap()).unwrap()
}

fn trip(op: &str, z: f64) -> Value {
    json!({"op":op,"route":{"points":[[0,z],[0,0]]},"width":0.6,"height":1.8,"speed":2})
}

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

fn graph(rows: &[(&str, bool, &[&str])]) -> String {
    let mut blocks = Vec::new();
    for (i, (id, root, parents)) in rows.iter().enumerate() {
        let group = json!({"id":id,"root":root,"parents":parents});
        blocks.push(json!({"group":group,"center":[i,0.5,0],"size":[1,1,1]}));
    }
    Value::Array(blocks).to_string()
}

#[test]
fn roof_loss_opens_the_room_without_replacing_the_plan() {
    let mut s = rig(ROOF);
    let at = |s: &mut Session, cmd: Value| serde_json::from_slice::<Value>(&reply(s, cmd)).unwrap();
    let pick = |cut: Option<&str>| json!({"op":"pick","camera":{"tilt":76,"yaw":0,"span":16,"size":[640,448]},"pixel":[240,224],"cutaway":cut});
    let rain = json!({"op":"shelter","at":[-2,1,0]});
    let drop = json!({"op":"sweep","from":[-2,7,0],"to":[-2,0,0],"size":[0.2,0.2,0.2]});
    assert_eq!(at(&mut s, rain.clone())["cover"]["part"], "roof");
    assert_eq!(at(&mut s, drop.clone())["hit"]["part"], "roof");
    assert_eq!(at(&mut s, pick(None))["part"], "roof");
    let lifted = at(&mut s, pick(Some("rig")));
    assert_eq!(lifted["part"], "floor");

    let edit = remove(&mut s, "roof");
    assert_eq!(
        edit,
        json!({"result":"support_removed","site":"rig","slot":"roof","settled":null})
    );
    assert_eq!(at(&mut s, pick(None)), lifted);
    assert!(at(&mut s, rain)["cover"].is_null());
    assert_eq!(at(&mut s, drop)["hit"]["part"], "floor");
    assert!(s.remove_support("rig", "roof").is_err());
}

#[test]
fn post_loss_moves_one_beam_and_blocks_the_next_trip() {
    let mut s = rig(RIG);
    let at = |s: &mut Session, cmd: Value| serde_json::from_slice::<Value>(&reply(s, cmd)).unwrap();
    let rain = json!({"op":"shelter","at":[0,1,-2]});
    assert_eq!(at(&mut s, rain.clone())["cover"]["site"], "rig");
    assert_eq!(at(&mut s, trip("forecast", -4.))["status"], "arrived");

    let edit = remove(&mut s, "post");
    assert_eq!(edit["slot"], "post");
    assert_eq!(edit["settled"]["id"], "beam");
    assert_eq!(
        edit["settled"]["state"],
        json!({"status":"settled","center":[0.,0.25,-2.],"on":null})
    );
    assert!(at(&mut s, rain)["cover"].is_null());
    assert_eq!(at(&mut s, trip("forecast", -4.))["status"], "blocked");
    reply(&mut s, trip("travel", -4.));
    let end = at(&mut s, json!({"op":"step","ticks":120}));
    assert_eq!(end["status"], "blocked");
    assert_eq!(end["hit"]["site"], "rig");
}

#[test]
fn a_catcher_before_the_removed_slot_still_stops_the_beam() {
    let mut blocks: Vec<Value> = serde_json::from_str(RIG).unwrap();
    blocks.push(json!({
        "group":{"id":"a","root":true,"parents":[]},
        "center":[0.5,0.5,-2],"size":[0.25,1,0.25]
    }));
    let mut s = rig(&Value::Array(blocks).to_string());
    let edit = remove(&mut s, "post");
    assert_eq!(
        edit["settled"]["state"],
        json!({"status":"settled","center":[0.,1.25,-2.],"on":"a"})
    );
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
fn rejected_graph_keeps_the_rig() {
    let mut s = Session::default();
    s.load_support_fixture(RIG).unwrap();
    let before = read(&mut s, "post");
    let a: (&str, bool, &[&str]) = ("A", true, &[]);
    for rows in [
        vec![a, a],
        vec![a, ("B", false, &["Z"])],
        vec![("A", false, &[])],
        vec![a, ("B", false, &["C"]), ("C", false, &["B"])],
        vec![a, ("B", false, &["B"])],
    ] {
        assert!(s.load_support_fixture(&graph(&rows)).is_err());
        assert_eq!(read(&mut s, "post"), before);
    }
}
