mod common;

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

fn outlet_map() -> Value {
    json!({"op":"map","plan":{
        "sites":{},"relief":{"seed":12,"side":96,"peak":14,"half_pass":10},
        "hydrology":{"spillway":{"id":1,"at":[24,-16],"release_lps":1450},"runoff_mm_day":20}
    }})
}

#[test]
fn calm_reach_reads_only_the_requested_outlet_contacts() {
    let mut s = Session::default();
    let row = json!({"op":"calm_reach","min":[41,0],"max":[45,0]});
    assert!(reject(&mut s, row.clone()).contains("requires resident relief"));
    send(&mut s, outlet_map());
    // Four consecutive water surfaces at x=41..44. At one metre spacing,
    // the drops are 2.44450462 - 1.54235619, 1.54235619 - 0.62672412,
    // and 0.62672412 - (-0.06000000). x=45 is damp but dry.
    assert_eq!(
        send(&mut s, row),
        json!({
            "result":"calm_reach","wet_samples":4,"max_grade":0.915632076561451,
            "first_over_limit":{"rule":"surface_grade","limit":0.15,
                "from":[41,0],"to":[42,0],"grade":0.902148425579071,
                "surface_elevations":[2.4445046186447144,1.5423561930656433]}
        })
    );
    let outside = json!({"op":"calm_reach","min":[41,0],"max":[49,0]});
    assert!(reject(&mut s, outside).contains("outside resident relief"));
}

#[test]
fn bank_bed_is_the_same_ground_on_both_sides_of_the_relief_frame() {
    let mut s = Session::default();
    let mut map = outlet_map();
    send(&mut s, map.clone());
    // Channel, dry hillside and the future tunnel floor.
    let controls = [[44, 0], [-30, -6], [0, 36]].map(|at| json!({"op":"water","at":at}));
    let before = controls.each_ref().map(|q| send(&mut s, q.clone()));
    assert!(before[0]["depth"].as_f64().unwrap() > 0.);
    assert!(before[1]["bed_elevation"].as_f64().unwrap() > 0.);
    assert_eq!(before[1]["depth"], 0.);
    assert_eq!(before[2]["bed_elevation"], 0.);

    // One south bank covers z=36+8 through 36+8+11. The relief ends at 96/2.
    map["plan"]["spans"] = json!({"pass":{
        "center":[0,36],"size":[16,12],"height":5,"clear_height":3.25,
        "opening_width":5,"orientation":"north_south",
        "south_bank":{"length":11,"height":5,"link_x":0}
    }});
    send(&mut s, map);
    // The deck owns the walking rim. The bank includes its edge for
    // water, which samples the bed below the deck, never the deck itself.
    for (z, level, part, bed) in [
        (44_f64.next_down(), "pass", "span", 0.),
        (44., "pass", "span", 5.),
        (44_f64.next_up(), "ground", "terrace", 5.),
        (46., "ground", "terrace", 5.),
        (48., "ground", "terrace", 5.),
        (50., "ground", "terrace", 5.),
    ] {
        let surface = send(&mut s, json!({"op":"surface","at":[0,z]}));
        assert_eq!(surface["level"], level, "z={z}");
        assert_eq!(surface["part"], part, "z={z}");
        assert_eq!(surface["elevation"], 5.);
        let water = send(&mut s, json!({"op":"water","at":[0,z]}));
        assert_eq!(water["bed_elevation"], bed, "z={z}");
        assert_eq!(water["depth"], 0.);
        assert_eq!(water.get("surface_elevation"), Some(&Value::Null));
        assert_eq!(water["wetness"], 0., "z={z}");
        assert_eq!(water["current"], json!([0., 0.]), "z={z}");
        assert_eq!(water["discharge_lps"], 0., "z={z}");
    }
    assert_eq!(controls.map(|q| send(&mut s, q)), before);
}

#[test]
fn outlet_four_metres_from_the_frame_keeps_its_basin() {
    let mut s = Session::default();
    let mut map = outlet_map();
    send(&mut s, map.clone());
    let probe = json!({"op":"water","at":[44,0]});
    let basin = send(&mut s, probe.clone());
    assert!(basin["depth"].as_f64().unwrap() >= 0.07);
    assert!(basin["surface_elevation"].as_f64().unwrap() <= -0.06 + 0.00001);
    let frame = send(&mut s, json!({"op":"water","at":[48,0]}));
    assert_eq!(frame["bed_elevation"], 0.);
    assert_eq!(frame["depth"], 0.);

    // Both replacements reach the outer flank but cannot fit a basin.
    let before = send(&mut s, json!({"op":"inspect"}));
    let trial = send(
        &mut s,
        json!({"op":"travel","route":{"points":[[0,0],[0,6]]},"speed":1,"width":0.5,"height":1.8}),
    );
    map["plan"]["relief"]["seed"] = json!(2);
    let edit = json!({"op":"hydrology","plan":{
        "spillway":{"id":1,"at":[24,32],"release_lps":1450},"runoff_mm_day":20
    }});
    for candidate in [map, edit] {
        let error = reject(&mut s, candidate);
        assert!(
            error.ends_with("no low terminal basin fits on the outer flank"),
            "{error}"
        );
        assert_eq!(send(&mut s, json!({"op":"inspect"})), before);
        assert_eq!(send(&mut s, probe.clone()), basin);
        assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), trial);
    }
}

#[test]
fn the_inlet_and_outlet_bracket_one_level_lake() {
    let mut s = Session::default();
    s.execute(serde_json::from_str(include_str!("../scenes/river-lake.jsonl")).unwrap())
        .unwrap();
    let trace = include_str!("traces/river-lake.jsonl");
    let mut replies = trace
        .lines()
        .take(4)
        .map(|line| send(&mut s, serde_json::from_str(line).unwrap()));
    let [above, thread, bay, below] = std::array::from_fn(|_| replies.next().unwrap());
    let level = |v: &Value| v["surface_elevation"].as_f64().unwrap();
    assert!(level(&above) > level(&thread) && level(&below) < level(&thread));
    assert!((level(&thread) - level(&bay)).abs() < 0.00001);
    assert_ne!(thread["current"], json!([0., 0.]));
    assert_eq!(bay["current"], json!([0., 0.]));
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
        let speed = |v: &Value| {
            serde_json::from_value::<glam::DVec2>(v["current"].clone())
                .unwrap()
                .length()
        };
        assert!(speed(&b[i]) > speed(&a[i]));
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
fn native_road_rejects_wet_edge_before_grade() {
    let mut s = Session::default();
    let hydro = serde_json::from_str::<Value>(RIVER).unwrap()["recipe"]["hydrology"].clone();
    send(
        &mut s,
        json!({"op":"map","plan":{"sites":{},"hydrology":hydro,
        "relief":{"seed":73,"side":384,"peak":14,"half_pass":10}}}),
    );
    for z in [-82, -81] {
        assert_eq!(send(&mut s, json!({"op":"water","at":[96,z]}))["depth"], 0.);
    }
    for (width, points) in [
        (0.1, [[96, -76], [96, -75]]),
        (2., [[96, -82], [96, -81]]),
        (2., [[96, -82], [96, -70]]),
    ] {
        let road = json!({"op":"native_road","id":"bank","native_width":width,"points":points});
        assert_eq!(
            reject(&mut s, road),
            "road bank: walking footprint crosses water; no bridge or ford"
        );
    }
}

#[test]
fn wet_footprint_precedes_missing_stair_only_on_wet_maps() {
    let mut map = json!({"op":"map","plan":{
        "sites":{},
        "spans":{"ridge":{"center":[0,0],"size":[16,8],"height":5,"clear_height":3.25,"opening_width":4}},
        "relief":{"seed":73,"side":384,"peak":14,"half_pass":10}
    }});
    let route = json!({"op":"forecast","route":{"via":[
        {"level":"ridge","at":[0,0]}, {"level":"ground","at":[96,-76]}
    ]},"speed":2,"width":0.5,"height":1.8});
    let mut s = Session::default();
    send(&mut s, map.clone());
    assert_eq!(
        reject(&mut s, route.clone()),
        "no connection between ridge and ground on this leg; use both stair landings"
    );
    map["plan"]["hydrology"] =
        serde_json::from_str::<Value>(RIVER).unwrap()["recipe"]["hydrology"].clone();
    send(&mut s, map);
    assert_eq!(
        reject(&mut s, route),
        "walking footprint crosses water; no bridge or ford"
    );
}

#[test]
fn rejected_changes_keep_world_and_trial() {
    let mut s = Session::default();
    s.execute(serde_json::from_str(include_str!("fixtures/river-pass.jsonl")).unwrap())
        .unwrap();
    // Varying a generated rock makes it authored; land must now fit it.
    send(&mut s, json!({"op":"vary","id":"rock2","seed":1}));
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
    ] {
        reject(
            &mut s,
            json!({"op":"hydrology","plan":{"spillway":{"id":id,"at":at,"release_lps":release},"runoff_mm_day":runoff}}),
        );
    }
    let tree = json!({"op":"site","id":"intruder","center":[96,-78],"size":[1,1],"prop":"oak"});
    assert!(reject(&mut s, tree).contains("river"));
    let reroll = json!({"op":"relief","plan":{"side":384,"seed":74,"half_pass":10,"peak":14}});
    let error = reject(&mut s, reroll);
    assert_eq!(error, "river would intersect site rock2");
    assert_eq!(send(&mut s, json!({"op":"inspect"})), before);
    assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), trial);
    let edit = TRACE
        .lines()
        .find(|line| line.contains("hydrology"))
        .unwrap();
    assert_eq!(
        send(&mut s, serde_json::from_str(edit).unwrap())["result"],
        "applied"
    );
    assert!(reject(&mut s, json!({"op":"step","ticks":1})).contains("start a travel"));
}

#[test]
fn final_throats_preserve_the_live_map_and_walk_on_refusal() {
    let map = |side, seed| {
        json!({"op":"map","plan":{
            "sites":{},"relief":{"seed":seed,"side":side,"peak":14,"half_pass":10}
        }})
    };
    let plan = |at, q| {
        json!({
            "spillway":{"id":1,"at":at,"release_lps":q},"runoff_mm_day":20
        })
    };
    let mut s = Session::default();
    for (seed, at) in [(38, [72, 40]), (102, [-72, 20])] {
        let mut wet = map(192, seed);
        wet["plan"]["hydrology"] = plan(at, 1450);
        send(&mut s, wet);
        let probe = json!({"op":"water","at":at});
        let reference = send(&mut s, probe.clone());
        send(&mut s, map(192, seed));
        for q in [1450, 50, 8000] {
            let edit = json!({"op":"hydrology","plan":plan(at,q)});
            if seed == 102 && q == 8000 {
                let before = send(&mut s, json!({"op":"inspect"}));
                let low = send(&mut s, probe.clone());
                let trial = send(
                    &mut s,
                    json!({"op":"travel","route":{"points":[[0,0],[0,6]]},"speed":1,"width":0.5,"height":1.8}),
                );
                assert_eq!(
                    reject(&mut s, edit),
                    "spillway cannot sustain a descending channel: unconnected channel sections near [-77,29]"
                );
                assert_eq!(send(&mut s, json!({"op":"inspect"})), before);
                assert_eq!(send(&mut s, probe.clone()), low);
                assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), trial);
                continue;
            }
            send(&mut s, edit);
            let water = send(&mut s, probe.clone());
            assert!(water["depth"].as_f64().unwrap() > 0.);
            assert!((water["discharge_lps"].as_f64().unwrap() - f64::from(q)).abs() < 0.01);
            if q == 1450 {
                assert_eq!(water, reference);
            }
        }
    }

    let mut blocked = map(384, 37);
    send(&mut s, blocked.clone());
    let spring = plan([-52, 0], 1450);
    blocked["plan"]["hydrology"] = spring.clone();
    for candidate in [blocked, json!({"op":"hydrology","plan":spring})] {
        assert_eq!(
            reject(&mut s, candidate),
            "spillway cannot sustain a descending channel: section at [-46.00,-2.00] cannot carry release at 5 m/s"
        );
        assert_eq!(
            send(&mut s, json!({"op":"water","at":[-52,0]}))["depth"],
            0.
        );
    }
}

#[test]
fn rejected_crest_cuts_keep_the_old_relief_and_live_walk() {
    for (seed, peak, at, release, runoff, reason) in [
        (8, 14, [24, 24], 1450, 20, "escape over the bank"),
        (1, 16, [-24, 12], 8000, 100, "cut exceeds 4.5 m"),
    ] {
        let mut s = Session::default();
        send(
            &mut s,
            json!({"op":"relief","plan":{"side":96,"seed":seed,"half_pass":10,"peak":peak}}),
        );
        let before = send(&mut s, json!({"op":"inspect"}));
        let trial = send(
            &mut s,
            json!({"op":"travel","route":{"points":[[0,0],[0,6]]},"speed":1,"width":0.5,"height":1.8}),
        );
        let error = reject(
            &mut s,
            json!({"op":"hydrology","plan":{"spillway":{"id":1,"at":at,"release_lps":release},"runoff_mm_day":runoff}}),
        );
        assert!(error.contains(reason), "{error}");
        assert_eq!(send(&mut s, json!({"op":"inspect"})), before);
        assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), trial);
    }
}

#[test]
fn the_footprint_not_just_the_centre_must_stay_on_dry_land() {
    let mut s = Session::default();
    let Command::Generate { mut recipe } =
        serde_json::from_str(include_str!("fixtures/river-pass.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe.trees = 0;
    recipe.rocks = 0;
    s.execute(Command::Generate { recipe }).unwrap();
    send(
        &mut s,
        json!({"op":"site","id":"bank","center":[82,-69.75],"size":[1,1],"prop":"oak"}),
    );
    let before = serde_json::to_value(&s.world).unwrap();
    let mut plan = before["hydrology"].clone();
    plan["spillway"]["release_lps"] = json!(8000);
    assert!(reject(&mut s, json!({"op":"hydrology","plan":plan})).contains("site bank"));
    assert_eq!(serde_json::to_value(&s.world).unwrap(), before);
    for (points, width) in [
        ([[96., -84.], [96., -70.]], 0.5),
        ([[96., -75.1], [96.2, -75.1]], 1.5),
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
fn wet_and_dry_pass_and_flat_border_have_no_obstacle_or_cover() {
    for scene in [RIVER, include_str!("../scenes/range.jsonl")] {
        let mut s = Session::default();
        s.execute(serde_json::from_str(scene).unwrap()).unwrap();
        for [x, z] in [[0, 0], [192, -89]] {
            let surface = send(&mut s, json!({"op":"surface","at":[x,z]}));
            assert_eq!(surface["elevation"], 0.);
            assert!(surface["part"].is_null());
            let picked = send(
                &mut s,
                json!({"op":"pick","camera":{"target":[x,z]},"pixel":[480,300]}),
            );
            assert_eq!(picked["elevation"], 0.);
            assert!(picked["terrain"].is_null());
            let sweep = send(
                &mut s,
                json!({"op":"sweep","from":[x,0.5,z-2],"to":[x,0.5,z+2],"size":[1,1,1]}),
            );
            assert!(sweep["hit"].is_null());
            assert!(send(&mut s, json!({"op":"shelter","at":[x,0,z]}))["cover"].is_null());
        }
    }
}

#[test]
fn walker_follows_dry_bank_below_zero() {
    let mut s = river();
    let trial = send(
        &mut s,
        json!({"op":"travel","route":{"points":[[150,-46],[152,-46]]},"speed":2,"width":0.35,"height":1.8}),
    );
    for p in trial["points"].as_array().unwrap() {
        let sample = s.world.water(glam::DVec2::new(
            p[0].as_f64().unwrap(),
            p[2].as_f64().unwrap(),
        ));
        assert!(sample.bed_elevation < 0. && sample.depth == 0.);
        assert!((sample.bed_elevation + 1.12 - p[1].as_f64().unwrap()).abs() < 1e-6);
    }
    assert_eq!(
        send(&mut s, json!({"op":"step","ticks":150}))["status"],
        "arrived"
    );
}

#[test]
fn baker_rejects_invalid_spillways_before_creating_a_file_and_writes_valid_water_in_v2() {
    let temp = common::TempDir::new("cli-river");
    let dest = temp.0.join("river.sqlite");
    assert_eq!(dest.parent(), Some(temp.0.as_path()));
    let bake = |scene: &std::path::Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
            .arg("--bake-regions")
            .arg(scene)
            .arg(&dest)
            .output()
            .unwrap()
    };
    let invalid = dest.with_extension("jsonl");
    let mut scene: Value = serde_json::from_str(RIVER).unwrap();
    scene["recipe"]["hydrology"]["spillway"]["at"] = json!([0, 0]);
    std::fs::write(&invalid, scene.to_string()).unwrap();
    let output = bake(&invalid);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("spillway"));
    assert!(!dest.exists());
    let output = bake("scenes/river.jsonl".as_ref());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let db = rusqlite::Connection::open(&dest).unwrap();
    let version: i32 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 2);
    let wet: i32 = db
        .query_row(
            "SELECT count(*) FROM terrain WHERE length(water)>0",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(wet > 1);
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

fn replay(bin: &str, input: &str) -> String {
    use std::{
        io::Write,
        process::{Command as Process, Stdio},
    };
    let mut child = Process::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // A whole lattice of replies exceeds pipe capacity. Drain while writing.
    let mut stdin = child.stdin.take().unwrap();
    let output = std::thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(input.as_bytes()).unwrap());
        child.wait_with_output().unwrap()
    });
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

#[test]
#[ignore = "set STRATEGY_WET_BASELINE to the release executable from 3d728fa"]
fn long_flank_water_replies_match_before_total_limits() {
    use std::fmt::Write;
    let reference = std::env::var("STRATEGY_WET_BASELINE").unwrap();
    let mut probes = String::new();
    for z in -192..=192 {
        for x in -192..=192 {
            writeln!(probes, r#"{{"op":"water","at":[{x},{z}]}}"#).unwrap();
        }
    }
    for q in [50, 1450, 8000] {
        for runoff in [20, 100] {
            let map = json!({"op":"map","plan":{"sites":{},
                "relief":{"seed":1083,"side":384,"peak":12,"half_pass":4},
                "hydrology":{"spillway":{"id":1,"at":[148,-128],"release_lps":q},"runoff_mm_day":runoff}
            }});
            let input = format!("{map}\n{probes}");
            let old = replay(&reference, &input);
            let new = replay(env!("CARGO_BIN_EXE_strategy-engine"), &input);
            assert_eq!(old.matches(r#""result":"applied""#).count(), 1);
            assert_eq!(old.matches(r#""result":"water""#).count(), 385 * 385);
            assert!(new == old, "reply changed for {q} L/s, runoff {runoff}");
        }
    }
}

#[test]
#[ignore = "set STRATEGY_DRY_BASELINE to a pre-hydrology executable on this graphics host"]
fn dry_plans_bytes_and_captures_match_baseline() {
    let reference = std::env::var("STRATEGY_DRY_BASELINE").unwrap();
    let compare = |bin: &str, input: &str| {
        replay(bin, input)
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    for scene in [
        include_str!("../scenes/highlands.jsonl"),
        include_str!("../scenes/range.jsonl"),
        r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":384,"homes":4,"trees":240,"rocks":64,"forest":true}}"#,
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
        assert_eq!(new[1]["stats"], old[1]["stats"]);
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

// The riverside valley's generated layer: the mill street on a graded bank
// above calm water that runs east just south of it.
fn riverside() -> Session {
    let mut s = Session::default();
    let generate = include_str!("../scenes/riverside-cart-road.jsonl")
        .lines()
        .next();
    s.execute(serde_json::from_str(generate.unwrap()).unwrap())
        .unwrap();
    s
}

fn decked(id: &str, points: Value) -> Value {
    json!({"op":"road","id":id,"level":"native","points":points,"deck":{"kit":"timber"}})
}

fn walk(points: Value) -> Value {
    json!({"op":"travel","route":{"points":points},"speed":2,"width":0.6,"height":1.8})
}

#[test]
fn a_deck_carries_what_rides_it_over_the_river_and_nothing_under_or_beside_it() {
    let mut s = riverside();
    let line = json!([[135, -42], [135, -64]]);
    let mut bare = decked("crossing", line.clone());
    bare.as_object_mut().unwrap().remove("deck");
    assert!(reject(&mut s, bare).contains("crosses water"));
    send(&mut s, decked("crossing", line.clone()));

    // A walker on the road rides the deck: over the channel it stays at
    // least the kit's freeboard and deck thickness (0.6 + 0.35 m) above
    // the water, which still flows beneath. Its legs split where junctions
    // would (on the dry approach and over the channel) chain across.
    let trip = send(
        &mut s,
        walk(json!([[135, -42], [135, -49], [135, -55], [135, -64]])),
    );
    let start = send(&mut s, json!({"op":"water","at":[135,-42]}));
    let water = send(&mut s, json!({"op":"water","at":[135,-54]}));
    assert!(water["discharge_lps"].as_f64().unwrap() > 1000.);
    let surface = water["surface_elevation"].as_f64().unwrap();
    let points = trip["points"].as_array().unwrap();
    let lift = points[0][1].as_f64().unwrap() - start["bed_elevation"].as_f64().unwrap();
    let over: Vec<f64> = points
        .iter()
        .filter(|p| (p[2].as_f64().unwrap() + 54.).abs() < 0.5)
        .map(|p| p[1].as_f64().unwrap() - lift)
        .collect();
    assert!(
        !over.is_empty() && over.iter().all(|y| *y >= surface + 0.95 - 1e-9),
        "{over:?}"
    );
    // Its feet stand on the deck it rides, not on the river bed.
    send(&mut s, json!({"op":"step","ticks":360}));
    let pose = send(&mut s, json!({"op":"pose","id":0}));
    for foot in ["left", "right"] {
        let y = pose[foot]["position"][1].as_f64().unwrap();
        assert!(y >= surface + 0.95 - 1e-9, "{pose}");
    }
    let done = send(&mut s, json!({"op":"step","ticks":540}));
    assert_eq!(done["status"], "arrived", "{done}");

    // The same water refuses a walker under the deck or beside it, and a
    // building at its abutment or over the channel.
    for path in [
        json!([[128, -53], [142, -53]]),
        json!([[136.5, -42], [136.5, -64]]),
    ] {
        assert!(reject(&mut s, walk(path)).contains("crosses water"));
    }
    // Over the dry approach the deck stands half a metre off the ground: a leg
    // from beside cannot step onto it.
    let side = walk(json!([[133, -50], [135, -50], [135, -64]]));
    assert!(reject(&mut s, side).contains("off its top"));
    for center in [[135., -47.5], [135., -53.]] {
        let store = json!({"op":"site","id":"store","center":center,"size":[2,2],"door":"south"});
        assert!(reject(&mut s, store).contains("road"));
    }

    // Geometry, not the road's ID or kit, decides what a deck carries: a
    // second road on the same line rides it without a deck of its own,
    // so removing the decked road would strand it in the water. The plan
    // reopens with both, whatever order the IDs sort in.
    let rider =
        json!({"op":"road","id":"approach","level":"native","points":[[135,-43],[135,-63]]});
    send(&mut s, rider);
    let error = reject(&mut s, json!({"op":"remove","id":"crossing"}));
    assert!(
        error.starts_with("road approach:") && error.contains("crosses water"),
        "{error}"
    );
    let plan = serde_json::to_value(&s.world).unwrap();
    send(&mut Session::default(), json!({"op":"map","plan":plan}));

    // Admission splits roads where the network will: a deck is refused
    // where a working road would meet it off its top, so the delivery
    // that road carries keeps its forecast. Two decks that cross must
    // meet within a landing step.
    let mut s = Session::default();
    let door = |x: i32| json!({"center":[x,-34],"size":[2,3],"door":"north","door_angle":90});
    send(
        &mut s,
        json!({"op":"map","plan":{
            "relief":{"seed":73,"peak":14,"half_pass":10,"side":384},
            "bench":{"min":[126,-46],"max":[146,-24]},
            "hydrology":{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"runoff_mm_day":20},
            "roads":{},"sites":{"a":door(130),"b":door(136),"c":door(142)}
        }}),
    );
    let old = json!([[130, -40], [130, -49], [136, -49], [136, -40]]);
    send(
        &mut s,
        json!({"op":"road","id":"old","level":"native","points":old}),
    );
    let forecast = json!({"op":"forecast","route":{"between":{"from":"a","to":"b"}},
        "speed":2,"width":0.8,"height":1.8});
    let before = send(&mut s, forecast.clone());
    assert_eq!(before["status"], "arrived");
    let error = reject(&mut s, decked("bridge", json!([[133, -42], [133, -66]])));
    assert!(error.contains("off its top"), "{error}");
    assert_eq!(send(&mut s, forecast.clone())["tick"], before["tick"]);
    send(&mut s, json!({"op":"remove","id":"old"}));
    send(&mut s, decked("bridge", json!([[134, -42], [134, -66]])));
    let error = reject(
        &mut s,
        decked("skew", json!([[142, -40], [150.5, -42], [128.5, -66]])),
    );
    assert!(error.contains("meets the deck of road bridge"), "{error}");

    // Every leg routing hands to motion passes at admission, in either
    // order and from a saved plan: a graded road's junction 0.12 m below
    // a deck is refused. A door approach keeps off the deck instead.
    let map = |sites: Value| {
        json!({"op":"map","plan":{
            "relief":{"seed":73,"peak":14,"half_pass":10,"side":384},
            "bench":{"min":[120,-50],"max":[135,-24]},
            "hydrology":{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"runoff_mm_day":20},
            "roads":{},"sites":sites}})
    };
    let at = |x: f64, z: f64| json!({"center":[x,z],"size":[2,3],"door":"north","door_angle":90});
    let graded = json!({"op":"road","id":"old",
        "points":[[125,-34],[125,-48.9],[133.9,-48.9],[133.9,-34]]});
    let bridge = decked("bridge", json!([[133.5, -42], [133.5, -66]]));
    let mut s = Session::default();
    send(&mut s, map(json!({"a":at(125., -29.),"b":at(131.5, -29.)})));
    send(&mut s, graded.clone());
    let before = send(&mut s, forecast.clone());
    assert!(reject(&mut s, bridge.clone()).contains("off its top"));
    assert_eq!(send(&mut s, forecast.clone())["tick"], before["tick"]);
    let mut plan = serde_json::to_value(&s.world).unwrap();
    send(&mut s, json!({"op":"remove","id":"old"}));
    send(&mut s, bridge);
    assert!(reject(&mut s, graded).contains("off its top"));
    plan["roads"]["bridge"] = serde_json::to_value(&s.world).unwrap()["roads"]["bridge"].clone();
    assert!(reject(&mut s, json!({"op":"map","plan":plan})).contains("off its top"));

    let mut s = Session::default();
    send(&mut s, map(json!({"a":at(130., -46.4),"b":at(130., -29.)})));
    let road = json!([[125, -49], [125, -34], [134, -34]]);
    send(
        &mut s,
        json!({"op":"road","id":"old","level":"native","points":road}),
    );
    let before = send(&mut s, forecast.clone());
    send(&mut s, decked("bridge", json!([[134, -34], [134, -66]])));
    assert_eq!(send(&mut s, forecast.clone())["tick"], before["tick"]);
    // A diagonal deck blocks only the ground it covers: a's approach keeps
    // its road. Every native road keeps its own rules beside a deck.
    send(
        &mut s,
        decked("bridge", json!([[134, -34], [135, -42], [130, -66]])),
    );
    assert_eq!(send(&mut s, forecast)["tick"], before["tick"]);
    for (points, error) in [
        (json!([[40, 10], [60, 10]]), "too steep"),
        (json!([[120, 15], [160, 15]]), "10% grade"),
    ] {
        let road = json!({"op":"road","id":"ramp","level":"native","points":points});
        assert!(reject(&mut s, road).contains(error));
    }
    // A foot road's deck carries the bodies a foot road admits.
    let mut plan = map(json!({}));
    plan["plan"]["roads"]["foot"] = json!({"native_width":0.6,
        "points":[[128,-42],[132,-66]],"deck":{"kit":"timber"}});
    send(&mut Session::default(), plan);

    // Traffic sends a loaded carrier wider than a 0.6 m foot road along it:
    // a deck whose side that carrier would meet off its top is refused.
    let foot = |points: Value| json!({"native_width":0.6,"points":points});
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"map","plan":{
            "relief":{"seed":73,"peak":14,"half_pass":10,"side":384},
            "bench":{"min":[126,-46],"max":[146,-24]},
            "hydrology":{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"runoff_mm_day":20},
            "roads":{"left":foot(json!([[130,-40],[130,-49]])),
                "cross":foot(json!([[130,-49],[134.75,-49]])),
                "right":foot(json!([[134.75,-49],[134.75,-40]]))},
            "sites":{"a":at(130., -34.),"b":at(134.75, -34.)}}}),
    );
    let supply = json!({"op":"supply","plan":{"crews":[{"home":"a","count":1}],
        "stock":[{"site":"a","good":"grain","units":1}],
        "requests":[{"from":"a","to":"b","good":"grain","units":1}]}});
    send(&mut s, supply.clone());
    let error = reject(&mut s, decked("bridge", json!([[136, -42], [136, -66]])));
    assert!(error.contains("off its top"), "{error}");

    // Whether a deck carries a footprint is not monotone in its width: a
    // bridge whose return leg passes the first deck's far end is refused
    // for the narrow bodies traffic sends, though a 1.2 m body would pass.
    for id in ["left", "cross", "right"] {
        send(&mut s, json!({"op":"remove","id":id}));
    }
    let bridge = decked("bridge", json!([[130, -42], [130, -66], [136, -42]]));
    let error = reject(&mut s, bridge);
    assert!(
        error.contains("0.60 m body") && error.contains("off its top"),
        "{error}"
    );
}

#[test]
fn a_crossing_kit_refuses_what_it_cannot_carry() {
    let mut s = riverside();
    for (points, refusal) in [
        // From assets/crossings.json: max_span 24 m, bank_grade 0.5.
        (json!([[111, -61], [153, -45]]), "longer than its kit's"),
        (json!([[170, -42], [170, -64]]), "steeper than its kit's"),
        // A deck must land on the bank within the road's straight run.
        (json!([[135, -50], [135, -64]]), "meet the bank"),
        (json!([[120, -20], [120, -30]]), "no water to cross"),
    ] {
        let error = reject(&mut s, decked("crossing", points));
        assert!(error.contains(refusal), "{error}");
    }
}
