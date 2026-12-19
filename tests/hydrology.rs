use serde_json::{Value, json};
use strategy_engine::{Command, Session};

const RIVER: &str = include_str!("../scenes/river.jsonl");
const TRACE: &str = include_str!("traces/river.jsonl");

fn send(s: &mut Session, input: Value) -> Value {
    serde_json::to_value(s.execute(serde_json::from_value(input).unwrap()).unwrap()).unwrap()
}

fn reject(s: &mut Session, input: Value) -> String {
    s.execute(serde_json::from_value(input).unwrap())
        .unwrap_err()
}

fn river() -> Session {
    let mut s = Session::default();
    s.execute(serde_json::from_str(RIVER).unwrap()).unwrap();
    s
}

#[test]
fn release_reaches_the_other_bank_and_leaves_other_catchments_alone() {
    let mut s = river();
    let before = serde_json::to_value(&s.world).unwrap();
    let replies: Vec<_> = TRACE
        .lines()
        .map(|line| send(&mut s, serde_json::from_str(line).unwrap()))
        .collect();
    let (a, b) = replies.split_at(9);
    assert_eq!(b[0]["result"], "applied");
    let b = &b[1..];
    assert_eq!(a[..2], b[..2]);
    for i in [2, 3, 5, 6, 7, 8] {
        assert!(a[i]["depth"].as_f64().unwrap() > 0.);
        let delta =
            b[i]["discharge_lps"].as_f64().unwrap() - a[i]["discharge_lps"].as_f64().unwrap();
        assert!((delta - 1150.).abs() < 0.001);
    }
    for i in [3, 5, 6, 7] {
        assert_ne!(a[i]["current"], b[i]["current"]);
    }
    assert!(a[4]["surface_elevation"].is_null() && b[4]["surface_elevation"].is_null());
    assert!(b[4]["wetness"].as_f64().unwrap() > a[4]["wetness"].as_f64().unwrap());
    assert_eq!(
        serde_json::to_value(&s.world).unwrap()["roads"],
        before["roads"]
    );
    let mut copy = Session::default();
    let plan = serde_json::to_value(&s.world).unwrap();
    assert_eq!(plan["hydrology"]["spillway"]["id"], 1);
    assert!(plan["hydrology"].get("samples").is_none());
    send(&mut copy, json!({"op":"map","plan":plan}));
    assert_eq!(send(&mut copy, json!({"op":"water","at":[96,-76]})), b[6]);
}

#[test]
fn rejected_changes_keep_world_and_trial() {
    let mut s = river();
    let before = send(&mut s, json!({"op":"inspect"}));
    let trial = send(
        &mut s,
        json!({"op":"travel","route":{"points":[[0,0],[0,6]]},"speed":1,"width":0.5,"height":1.8}),
    );
    for (id, at, release, runoff) in [
        (1, [0, 0], 1200, 5),
        (1, [45, 6], 1200, 5),
        (1, [188, -40], 1200, 5),
        (1, [i32::MIN, 10], 1200, 5),
        (1, [48, -40], 8001, 5),
        (1, [48, -40], 0, 5),
        (2, [48, -40], 1500, 5),
        (1, [48, -40], 1500, 101),
    ] {
        reject(
            &mut s,
            json!({"op":"hydrology","plan":{"spillway":{"id":id,"at":at,"release_lps":release},"runoff_mm_day":runoff}}),
        );
    }
    let tree = json!({"op":"site","id":"intruder","center":[96,-76],"size":[1,1],"prop":"oak"});
    assert!(reject(&mut s, tree).contains("river"));
    let reroll = json!({"op":"relief","plan":{"side":384,"seed":74,"half_pass":10,"peak":14}});
    let error = reject(&mut s, reroll);
    let id = error.strip_prefix("river would intersect site ").unwrap();
    assert!(before["sites"].get(id).is_some());
    assert_eq!(send(&mut s, json!({"op":"inspect"})), before);
    assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), trial);
}

#[test]
fn the_footprint_not_just_the_centre_must_stay_on_dry_land() {
    let mut s = Session::default();
    let Command::Generate { mut recipe } = serde_json::from_str(RIVER).unwrap() else {
        unreachable!()
    };
    recipe.trees = 0;
    recipe.rocks = 0;
    s.execute(Command::Generate { recipe }).unwrap();
    send(
        &mut s,
        json!({"op":"site","id":"bank","center":[82,-78.75],"size":[1,1],"prop":"oak"}),
    );
    let before = serde_json::to_value(&s.world).unwrap();
    let mut plan = before["hydrology"].clone();
    plan["spillway"]["release_lps"] = json!(8000);
    assert!(reject(&mut s, json!({"op":"hydrology","plan":plan})).contains("site bank"));
    assert_eq!(serde_json::to_value(&s.world).unwrap(), before);
    for (points, width) in [
        ([[96., -84.], [96., -70.]], 0.5),
        ([[96., -72.9], [96.2, -72.9]], 1.5),
    ] {
        for p in points {
            assert_eq!(s.world.water(p.into()).depth, 0.);
        }
        for op in ["travel", "forecast"] {
            let error = reject(
                &mut s,
                json!({"op":op,"route":{"points":points},"speed":2,"width":width,"height":1.8}),
            );
            assert!(error.contains("water"), "{error}");
        }
    }
    send(
        &mut s,
        json!({"op":"travel","route":{"points":[[94,-71],[100,-71]]},"speed":2,"width":0.35,"height":1.8}),
    );
    assert_eq!(
        send(&mut s, json!({"op":"step","ticks":400}))["status"],
        "arrived"
    );
}

#[test]
fn signed_bed_matches_surface_pick_and_sweep_and_water_is_not_solid() {
    let mut s = river();
    let at = [96., -76.];
    let wet = s.world.water(at.into());
    let bed = wet.bed_elevation;
    assert!(bed < wet.surface_elevation.unwrap() && wet.surface_elevation.unwrap() < 0.);
    let surface = send(&mut s, json!({"op":"surface","at":at}));
    assert_eq!(surface["elevation"], bed);
    assert_eq!(surface["part"], "relief");
    let picked = send(
        &mut s,
        json!({"op":"pick","camera":{"target":at,"target_y":bed,"tilt":75},"pixel":[480,300]}),
    );
    assert!((picked["elevation"].as_f64().unwrap() - bed).abs() < 0.0002);
    let hit = s
        .world
        .sweep([96., 3., -76.], [96., -5., -76.], [0.01; 3])
        .unwrap()
        .unwrap();
    assert!((hit.position.y - bed).abs() < 0.015);
    assert!(
        s.world
            .sweep([96., 3., -76.], [96., bed + 0.1, -76.], [0.01; 3])
            .unwrap()
            .is_none()
    );
    for x in -10..=10 {
        for z in -192..=192 {
            let p = [f64::from(x), f64::from(z)].into();
            assert_eq!(s.world.surface(p), (0., None));
            assert_eq!(s.world.water(p).wetness, 0.);
        }
    }
}

#[test]
#[ignore = "set STRATEGY_DRY_BASELINE to a pre-hydrology executable on this graphics host"]
fn dry_plans_bytes_and_captures_match_baseline() {
    use std::{
        io::Write,
        process::{Command as Process, Stdio},
    };
    let reference = std::env::var("STRATEGY_DRY_BASELINE").unwrap();
    let compare = |bin: &str, input: &str| {
        let mut process = Process::new(bin)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        process
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let reply = process.wait_with_output().unwrap();
        assert!(reply.status.success());
        String::from_utf8(reply.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    for scene in [
        include_str!("../scenes/highlands.jsonl"),
        include_str!("../scenes/range.jsonl"),
    ] {
        let input = format!(
            "{}\n{}\n",
            scene.trim(),
            json!({"op":"capture","camera":{"target":[28,0],"span":80}})
        );
        let old = compare(&reference, &input);
        let new = compare(env!("CARGO_BIN_EXE_strategy-engine"), &input);
        assert_eq!(old[0]["result"], "generated");
        assert_eq!(new[0], old[0]);
        for key in ["scene_vertex_bytes", "scene_index_bytes"] {
            assert!(old[1]["stats"][key].as_u64().unwrap() > 0);
            assert_eq!(new[1]["stats"][key], old[1]["stats"][key]);
        }
        assert!(old[1]["png_base64"].is_string());
        assert!(
            new[1]["png_base64"] == old[1]["png_base64"],
            "dry capture changed"
        );
    }
}
