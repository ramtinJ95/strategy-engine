use serde_json::{Value, json};
use strategy_engine::Session;

const RIG: &str = include_str!("../scenes/support.json");
const ROOF: &str = include_str!("../scenes/support-roof.json");

fn rig(source: &str) -> Session {
    let mut s = Session::default();
    s.load_support_fixture(source).unwrap();
    s
}

fn beside_rig(s: &mut Session) {
    for cmd in [
        json!({"op":"site","id":"store","center":[14,0],"size":[4,4],"door":"east","door_angle":90}),
        json!({"op":"site","id":"mill","center":[30,0],"size":[4,4],"door":"west","door_angle":90}),
        json!({"op":"road","id":"lane","points":[[18,0],[26,0]]}),
        json!({"op":"traffic","flows":[{"from":"store","to":"mill","count":1,"interval_ticks":1}]}),
    ] {
        reply(s, cmd);
    }
}

// Intact idle rigs and solo walkers deliberately have no fingerprint
// command. Give their exact world clone an independent delivery to hash.
fn observe(s: &mut Session) -> [Vec<u8>; 3] {
    let snapshot = reply(s, json!({"op":"inspect"}));
    let movement = if s.motion().is_some() || s.traffic().is_some() {
        reply(s, json!({"op":"step","ticks":0}))
    } else {
        Vec::new()
    };
    let fp = json!({"op":"fingerprint"});
    let hash = if s.traffic().is_some()
        || (s.motion().is_none() && s.world.snapshot().damaged_rig.is_some())
    {
        reply(s, fp)
    } else {
        let mut copy = Session::default();
        copy.world = s.world.clone();
        beside_rig(&mut copy);
        reply(&mut copy, fp)
    };
    [snapshot, movement, hash]
}

fn refused(s: &mut Session, id: &str, reason: &str) {
    let before = observe(s);
    assert_eq!(s.remove_support("rig", id).unwrap_err(), reason);
    assert_eq!(observe(s), before);
}

fn remove(s: &mut Session, id: &str) -> Value {
    serde_json::to_value(s.remove_support("rig", id).unwrap()).unwrap()
}

fn trip(op: &str, z: f64) -> Value {
    json!({"op":op,"route":{"points":[[0,z],[0,0]]},"width":0.6,"height":1.8,"speed":2})
}

#[test]
fn roof_loss_opens_the_room_without_replacing_the_plan() {
    let mut s = rig(ROOF);
    let at = |s: &mut Session, cmd: Value| serde_json::from_slice::<Value>(&reply(s, cmd)).unwrap();
    let inspect = json!({"op":"inspect"});
    let intact = at(&mut s, inspect.clone());
    let slot = json!({"id":"roof","root":true,"parents":[]});
    assert_eq!(read(&mut s, "roof")["unsupported"], json!([]));
    assert_eq!(support(&mut s, None).unwrap()["groups"], json!([slot]));
    assert!(s.world.snapshot().damaged_rig.is_none());
    let pick = |cut: Option<&str>| json!({"op":"pick","camera":{"tilt":76,"yaw":0,"span":16,"size":[640,448]},"pixel":[240,224],"cutaway":cut});
    let rain = json!({"op":"shelter","at":[-2,1,0]});
    let drop = json!({"op":"sweep","from":[-2,7,0],"to":[-2,0,0],"size":[0.2,0.2,0.2]});
    let cover = at(&mut s, rain.clone());
    assert_eq!(cover["cover"]["part"], "roof");
    assert_eq!(at(&mut s, drop.clone())["hit"]["part"], "roof");
    assert_eq!(at(&mut s, pick(None))["part"], "roof");
    let lifted = at(&mut s, pick(Some("rig")));
    assert_eq!(lifted["part"], "floor");
    assert_eq!(at(&mut s, rain.clone()), cover);
    assert_eq!(at(&mut s, pick(None))["part"], "roof");
    assert_eq!(at(&mut s, inspect.clone()), intact);

    let edit = remove(&mut s, "roof");
    assert_eq!(
        edit,
        json!({"result":"support_removed","site":"rig","slot":"roof","settled":null})
    );
    assert_eq!(at(&mut s, pick(None)), lifted);
    // Unlike an authored open hall, the plan still has a roof. Asking
    // to lift it is accepted but changes nothing in the damaged model.
    assert_eq!(at(&mut s, pick(Some("rig"))), lifted);
    assert!(at(&mut s, rain)["cover"].is_null());
    let landed = at(&mut s, drop);
    assert_eq!(landed["hit"]["part"], "floor");
    // 18 cm boards + half the 20 cm falling box.
    assert!((landed["hit"]["position"][1].as_f64().unwrap() - 0.28).abs() < 1e-6);
    let mut expected = intact;
    let mut lost = slot;
    lost["state"] = json!({"status":"removed"});
    expected["damaged_rig"] = json!([lost]);
    assert_eq!(at(&mut s, inspect), expected);
    let digest = support(&mut s, None).unwrap()["digest"].clone();
    assert!(digest.is_string());
    assert_eq!(
        at(&mut s, json!({"op":"fingerprint"}))["sections"]["support"],
        digest
    );
    refused(&mut s, "roof", "support group is no longer attached");
}

#[test]
fn roof_fixture_refuses_an_open_hall_without_replacing_the_rig() {
    let mut s = rig(ROOF);
    let before = observe(&mut s);
    let map: Value = serde_json::from_str(include_str!("../scenes/open-hall.jsonl")).unwrap();
    let hall = &map["plan"]["sites"]["hall"];
    assert_eq!(
        s.load_support_fixture(&hall.to_string()).unwrap_err(),
        "support fixture requires a fitted roof"
    );
    assert_eq!(observe(&mut s), before);
}

#[test]
fn roof_refusals_preserve_the_live_rig() {
    let mut s = rig(ROOF);
    let before = observe(&mut s);
    let plan: Value = serde_json::from_str(ROOF).unwrap();
    let plain = "support fixture requires a plain fitted house";
    for (field, value, reason) in [
        ("construction", Value::Null, plain),
        ("landmark", json!("sails"), plain),
        ("door", Value::Null, "building settings require a door"),
        ("size", json!([17, 6]), "house outside support fixture"),
        // Plot fits, east eaves do not.
        ("center", json!([4.5, 0]), "house outside support fixture"),
    ] {
        let mut bad = plan.clone();
        bad[field] = value;
        assert_eq!(
            s.load_support_fixture(&bad.to_string()).unwrap_err(),
            reason
        );
        assert_eq!(observe(&mut s), before);
    }
    refused(&mut s, "beam", "unknown support group");
    let mut ordinary = Session::default();
    reply(
        &mut ordinary,
        json!({"op":"map","plan":{"sites":{"rig":plan}}}),
    );
    refused(&mut ordinary, "roof", "site has no authored support groups");
    let mut recording = Session::recording().unwrap();
    recording.load_support_fixture(ROOF).unwrap();
    refused(
        &mut recording,
        "roof",
        "remove_support requires an unrecorded support fixture",
    );
    beside_rig(&mut s);
    refused(&mut s, "roof", "remove_support requires no active trial");

    // A block with that ID is still a block.
    let mut blocks = rig(&graph(&[("roof", true, &[]), ("wall", true, &[])]));
    remove(&mut blocks, "roof");
    assert!(
        blocks
            .world
            .shelter([1., 0.1, 0.], [0.; 2])
            .unwrap()
            .is_some()
    );
}

#[test]
fn post_loss_moves_one_beam_and_blocks_the_next_trip() {
    let mut s = rig(RIG);
    let at = |s: &mut Session, cmd: Value| serde_json::from_slice::<Value>(&reply(s, cmd)).unwrap();
    let pick = |y| json!({"op":"pick","camera":{"target":[0,-2],"target_y":2.75,"span":10,"yaw":0,"tilt":45},"pixel":[480,y]});
    let rain = json!({"op":"shelter","at":[0,1,-2]});
    let neighbour = json!({"op":"shelter","at":[2.25,1,-2]});
    let before = at(&mut s, neighbour.clone());
    assert_eq!(before["cover"]["site"], "rig");
    assert_eq!(at(&mut s, pick(300))["site"], "rig");
    assert!(at(&mut s, pick(470))["site"].is_null());
    assert_eq!(at(&mut s, rain.clone())["cover"]["site"], "rig");
    assert_eq!(at(&mut s, trip("forecast", -4.))["status"], "arrived");
    assert!(s.world.snapshot().damaged_rig.is_none());
    let edit = remove(&mut s, "post");
    assert_eq!(edit["slot"], "post");
    assert_eq!(edit["settled"]["id"], "beam");
    assert_eq!(
        edit["settled"]["state"],
        json!({"status":"settled","center":[0.,0.25,-2.],"on":null})
    );
    assert_eq!(at(&mut s, neighbour), before);
    assert!(at(&mut s, pick(300))["site"].is_null());
    assert_eq!(at(&mut s, pick(470))["site"], "rig");
    assert!(at(&mut s, rain)["cover"].is_null());
    assert_eq!(
        at(&mut s, json!({"op":"shelter","at":[0,0.01,-2]}))["cover"]["site"],
        "rig"
    );
    let groups = support(&mut s, None).unwrap()["groups"].clone();
    assert_eq!(groups[2]["state"], json!({"status":"removed"}));
    assert_eq!(groups[3], edit["settled"]);
    assert_eq!(groups, at(&mut s, json!({"op":"inspect"}))["damaged_rig"]);
    assert_eq!(at(&mut s, trip("forecast", -4.))["status"], "blocked");
    reply(&mut s, trip("travel", -4.));
    let end = at(&mut s, json!({"op":"step","ticks":120}));
    assert_eq!(end["status"], "blocked");
    assert_eq!(end["hit"]["site"], "rig");
    assert!((end["position"][2].as_f64().unwrap() + 2.55).abs() < 1e-8);
}

#[test]
fn removed_post_cannot_obstruct_its_own_beam() {
    let mut blocks: Vec<Value> = serde_json::from_str(RIG).unwrap();
    let post = blocks
        .iter_mut()
        .find(|b| b["group"]["id"] == "post")
        .unwrap();
    // The top 30 cm of the post overlap the beam at y = 2.5..3 m.
    post["center"] = json!([-1.75, 1.4, -2]);
    post["size"] = json!([0.5, 2.8, 0.5]);
    let mut s = rig(&Value::Array(blocks).to_string());
    let edit = remove(&mut s, "post");
    assert_eq!(edit["settled"]["id"], "beam");
    assert_eq!(
        edit["settled"]["state"],
        json!({"status":"settled","center":[0.,0.25,-2.],"on":null})
    );
}

#[test]
fn unsupported_edits_are_atomic() {
    let absent = "site has no authored support groups";
    refused(&mut Session::default(), "post", absent);
    let mut s = rig(RIG);
    refused(&mut s, "missing", "unknown support group");
    let mut recorded = Session::recording().unwrap();
    recorded.load_support_fixture(RIG).unwrap();
    refused(
        &mut recorded,
        "post",
        "remove_support requires an unrecorded support fixture",
    );
    let mut traffic = rig(RIG);
    beside_rig(&mut recorded);
    let trace = serde_json::to_vec(recorded.export_journal().unwrap()).unwrap();
    refused(
        &mut recorded,
        "post",
        "remove_support requires an unrecorded support fixture",
    );
    assert_eq!(
        trace,
        serde_json::to_vec(recorded.export_journal().unwrap()).unwrap()
    );
    beside_rig(&mut traffic);
    refused(
        &mut traffic,
        "post",
        "remove_support requires no active trial",
    );
    reply(&mut s, trip("travel", -4.));
    refused(&mut s, "post", "remove_support requires no active trial");
    reply(&mut s, json!({"op":"step","ticks":60}));
    refused(&mut s, "post", "support fall is occupied");
    reply(&mut s, json!({"op":"clear_motion"}));
    let edit = remove(&mut s, "left");
    assert_eq!(edit["settled"], Value::Null);
    assert_eq!(read(&mut s, "right")["unsupported"], json!(["control"]));
    assert_eq!(remove(&mut s, "right")["settled"]["id"], "control");
    for id in ["left", "control"] {
        refused(&mut s, id, "support group is no longer attached");
    }
    let multi = graph(&[("a", true, &[]), ("b", false, &["a"]), ("c", false, &["b"])]);
    refused(
        &mut rig(&multi),
        "a",
        "cannot settle multiple support groups",
    );
}

fn perch(top: f32) -> String {
    let mut blocks: Vec<Value> = serde_json::from_str(RIG).unwrap();
    for (id, x, h) in [("low", 0., 0.25), ("z", -0.5, top), ("a", 0.5, top)] {
        blocks.push(json!({"group":{"id":id,"root":true,"parents":[]},"center":[x,h/2.,-2],"size":[0.25,h,0.25]}));
    }
    serde_json::to_string(&blocks).unwrap()
}

#[test]
fn a_catcher_before_the_removed_slot_still_stops_the_beam() {
    let mut blocks: Vec<Value> = serde_json::from_str(RIG).unwrap();
    // Last in the file, first among the roots. Its top is at 1 m.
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
fn highest_contact_then_stable_id_and_no_wake() {
    refused(
        &mut rig(&perch(2.75)),
        "post",
        "fall starts inside another block",
    );
    // Visit z first even though a wins the tie.
    let mut tied: Vec<Value> = serde_json::from_str(&perch(1.)).unwrap();
    tied.last_mut().unwrap()["group"]["parents"] = json!(["z"]);
    let mut s = rig(&Value::Array(tied).to_string());
    let edit = remove(&mut s, "post");
    assert_eq!(
        edit["settled"]["state"],
        json!({"status":"settled","center":[0.,1.25,-2.],"on":"a"})
    );
    refused(&mut s, "a", "cannot wake a settled support group");

    // Removing a parent would drop the sole bearing out from under the beam.
    let mut blocks: Vec<Value> = serde_json::from_str(&perch(1.)).unwrap();
    blocks.pop();
    let bearing = blocks.last_mut().unwrap();
    bearing["group"] = json!({"id":"z","root":false,"parents":["left"]});
    let mut perched = rig(&Value::Array(blocks).to_string());
    assert_eq!(remove(&mut perched, "post")["settled"]["state"]["on"], "z");
    refused(&mut perched, "left", "cannot wake a settled support group");

    // The nearest f32 to 0.1_f32 + 0.25 would penetrate the bearing.
    let mut blocks: Vec<Value> = serde_json::from_str(&perch(0.1)).unwrap();
    blocks.remove(6); // omit the 0.25 m perch
    let mut rounded = rig(&Value::Array(blocks).to_string());
    let contact = remove(&mut rounded, "post");
    let y = contact["settled"]["state"]["center"][1].as_f64().unwrap() as f32;
    assert!(f64::from(y) - 0.25 >= f64::from(0.1_f32));
    assert!(f64::from(y.next_down()) - 0.25 < f64::from(0.1_f32));
}

#[test]
fn only_damage_appends_the_canonical_support_section() {
    let mut reversed: Vec<Value> = serde_json::from_str(RIG).unwrap();
    reversed.reverse();
    let mut control = rig(RIG);
    beside_rig(&mut control);
    let fp = |s: &mut Session| {
        serde_json::from_slice::<Value>(&reply(s, json!({"op":"fingerprint"}))).unwrap()
    };
    let intact = fp(&mut control);
    assert_eq!(intact["sections"].as_object().unwrap().len(), 9);
    let mut s = rig(RIG);
    remove(&mut s, "post");
    let damage = fp(&mut s);
    assert_eq!(
        damage["combined"],
        "779d2e19d2acb1b9666f97b24819578e099b85b7423fa00501b8264ba84f2f8b"
    );
    let digest = &damage["sections"]["support"];
    assert_eq!(
        digest,
        "8aba56c9128a893c4eb9da77cb8ac596170db55cbc0a3389ab0802112a5b5e9d"
    );
    assert_eq!(&read(&mut s, "left")["digest"], digest);
    let mut different = rig(RIG);
    remove(&mut different, "left");
    assert_ne!(&fp(&mut different)["sections"]["support"], digest);
    assert_eq!(damage["sections"].as_object().unwrap().len(), 2);
    let mut other = rig(&serde_json::to_string(&reversed).unwrap());
    remove(&mut other, "post");
    assert_eq!(observe(&mut s), observe(&mut other));
    let mut changed = rig(&perch(1.));
    remove(&mut changed, "post");
    assert_ne!(
        damage["sections"]["support"],
        fp(&mut changed)["sections"]["support"]
    );
    beside_rig(&mut s);
    let mut after = fp(&mut s);
    // The sorted section map cannot tell whether support came last, after custody.
    assert_eq!(
        after["combined"],
        "e4b4d742c7e64c6a75ff738f121ed0b54900c87ba000f04827ef387381490e73"
    );
    assert_ne!(after["combined"], intact["combined"]);
    assert_eq!(
        after["sections"]
            .as_object_mut()
            .unwrap()
            .remove("support")
            .unwrap(),
        damage["sections"]["support"]
    );
    assert_eq!(after["sections"], intact["sections"]);
    reply(&mut s, json!({"op":"remove","id":"rig"}));
    assert!(s.world.snapshot().damaged_rig.is_none());
}

#[cfg(feature = "luau-dispatch")]
#[test]
fn scripted_supply_keeps_support_last_in_the_combined_fingerprint() {
    let draft = std::path::Path::new("tests/dispatch/working-street.luau");
    let run = |mut s: Session| {
        s.load_support_fixture(RIG).unwrap();
        remove(&mut s, "post");
        beside_rig(&mut s);
        reply(
            &mut s,
            json!({"op":"supply","plan":{
                "crews":[{"home":"store","count":1}],
                "stock":[{"site":"store","good":"grain","units":1}],
                "requests":[{"from":"store","to":"mill","good":"grain","units":1}]
            }}),
        );
        serde_json::from_slice::<Value>(&reply(&mut s, json!({"op":"fingerprint"}))).unwrap()
    };
    let mut native = run(Session::default());
    let mut scripted = run(Session::dispatch_draft(draft).unwrap());
    // The reference rule changes only the initializer. The combined vector
    // also pins support after custody, which the sorted section map cannot.
    assert_eq!(
        scripted["combined"],
        "42f4fdf8d853e27855de93b9730d886b8ccad1fe8ca76e9046f2a62f545b93b8"
    );
    let native = native["sections"].as_object_mut().unwrap();
    let scripted = scripted["sections"].as_object_mut().unwrap();
    assert_ne!(native.remove("initializer"), scripted.remove("initializer"));
    assert_eq!(native, scripted);
}

#[test]
fn full_mask_keeps_three_anchors_then_settles_the_last_slot_once() {
    // All four final slots have four parents. Three are also roots.
    let mut blocks = Vec::new();
    for i in 0..32 {
        let parents = if i < 28 {
            json!([])
        } else {
            json!(["p24", "p25", "p26", "p27"])
        };
        blocks.push(json!({
            "group":{"id":format!("p{i:02}"),"root":i!=31,"parents":parents},
            "center":[i%8,2,i/8],"size":[1,1,1]
        }));
    }
    let mut s = rig(&Value::Array(blocks).to_string());
    for id in ["p24", "p26", "p25"] {
        assert_eq!(remove(&mut s, id)["settled"], Value::Null);
    }
    let before = observe(&mut s);
    assert_eq!(read(&mut s, "p27")["unsupported"], json!(["p31"]));
    assert_eq!(observe(&mut s), before);
    assert_eq!(
        remove(&mut s, "p27")["settled"]["state"],
        json!({"status":"settled","center":[7.,0.5,3.],"on":null})
    );
    let report = support(&mut s, None).unwrap();
    let groups = report["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 32);
    assert_eq!(
        groups.iter().filter(|g| g.get("state").is_some()).count(),
        5
    );
    assert_eq!(groups[31]["id"], "p31");
    refused(&mut s, "p31", "support group is no longer attached");

    let mut empty = rig(&graph(&[("a", true, &[])]));
    assert_eq!(remove(&mut empty, "a")["settled"], Value::Null);
    let rain = json!({"op":"shelter","at":[0,0.2,0]});
    let result: Value = serde_json::from_slice(&reply(&mut empty, rain)).unwrap();
    assert!(result["cover"].is_null());
    refused(&mut empty, "a", "support group is no longer attached");
}

#[test]
fn remove_support_wire_is_strict_and_replayable() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let run = |args: &[&str], commands: &[Value]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for cmd in commands {
            writeln!(input, "{cmd}").unwrap();
        }
        drop(input);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let edit = json!({"op":"remove_support","site":"rig","slot":"post"});
    // The scenario host starts in an ordinary resident session.
    for args in [&[][..], &["--scenario", "scenes"]] {
        let raw = run(args, std::slice::from_ref(&edit));
        assert_eq!(
            serde_json::from_str::<Value>(&raw).unwrap(),
            json!({"result":"error","error":"remove_support requires an unrecorded support fixture"}),
            "{args:?}"
        );
    }
    let raw = run(
        &["--support-fixture", "scenes/support.json"],
        &[
            json!({"op":"remove_support","site":"rig","slot":"post","extra":true}),
            edit.clone(),
            json!({"op":"inspect"}),
            json!({"op":"fingerprint"}),
            edit,
            json!({"op":"inspect"}),
            json!({"op":"fingerprint"}),
        ],
    );
    let lines: Vec<_> = raw.lines().collect();
    let at = |i: usize| serde_json::from_str::<Value>(lines[i]).unwrap();
    assert!(at(0)["error"].as_str().unwrap().contains("unknown field"));
    assert_eq!(at(1)["result"], "support_removed");
    assert_eq!(
        at(2)["damaged_rig"][3]["state"]["center"],
        json!([0., 0.25, -2.])
    );
    assert!(at(3)["sections"]["support"].is_string());
    assert_eq!(at(4)["error"], "support group is no longer attached");
    assert_eq!(lines[2..4], lines[5..]);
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
    refused(&mut s, "post", "site has no authored support groups");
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
