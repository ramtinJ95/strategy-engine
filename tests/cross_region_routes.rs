//! Streamed solo walks must match these resident journeys.
//! A route alone is not a clearance check or permission to travel.
use glam::DVec3;
use rusqlite::{Connection, OpenFlags, types::Value as SqlValue};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf};
use strategy_engine::{
    Command, MotionStatus, Recipe, Reply, Route, Session,
    regions::{self, Action, Stream},
};

// Body centre above the supporting surface for these 1.8 m walkers.
const CENTRE_Y: f64 = 1.1200000071525573;
// Sign of the starting door's x coordinate.
const TRIPS: [(&str, &str, f64); 2] = [("plot1", "plot2", 1.), ("plot2", "plot1", -1.)];
const THRESHOLDS: [[f64; 2]; 6] = [
    [2.5, -6.],
    [1.75, -6.],
    [0., -6.],
    [0., 6.],
    [-1.75, 6.],
    [-2.5, 6.],
];

fn range() -> Recipe {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../scenes/range.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe
}

fn four_homes() -> Recipe {
    Recipe {
        homes: 4,
        ..range()
    }
}

fn resident(recipe: Recipe) -> Session {
    let mut s = Session::default();
    s.execute(Command::Generate { recipe }).unwrap();
    s
}

fn send(s: &mut Session, input: Value) -> Value {
    serde_json::to_value(s.execute(serde_json::from_value(input).unwrap()).unwrap()).unwrap()
}

// Forecast exposes a terminal state and its full polyline, not a tick iterator.
fn along(points: &[DVec3], mut distance: f64) -> DVec3 {
    for pair in points.windows(2) {
        let length = pair[0].distance(pair[1]);
        if distance <= length {
            return pair[0].lerp(pair[1], distance / length);
        }
        distance -= length;
    }
    panic!("past the forecast by {distance} m");
}

#[test]
fn the_pass_connects_both_doors_across_the_four_region_corner() {
    let mut s = resident(four_homes());
    let mut thresholds = THRESHOLDS;
    for (from, to, side) in TRIPS {
        let path = send(&mut s, json!({"op":"route","from":from,"to":to}));
        assert_eq!(
            path["via"],
            json!(thresholds.map(|at| json!({"at":at,"level":"ground"})))
        );
        let route = Route::Between {
            from: from.into(),
            to: to.into(),
        };
        let Reply::Forecast(end) = s
            .execute(Command::Forecast {
                route: route.clone(),
                speed: 2.,
                width: 0.6,
                height: 1.8,
            })
            .unwrap()
        else {
            unreachable!()
        };
        assert!(matches!(end.status, MotionStatus::Arrived));
        assert_eq!((end.tick, end.distance), (540, 18.));
        assert_eq!(end.points.len(), thresholds.len() + 2);
        assert_eq!(end.points[0].to_array(), [3. * side, CENTRE_Y, -6. * side]);
        assert_eq!(
            end.points.last().unwrap().to_array(),
            [-3. * side, CENTRE_Y, 6. * side]
        );
        for (p, at) in end.points[1..].iter().zip(thresholds) {
            assert_eq!([p.x, p.z], at);
        }

        s.execute(Command::Travel {
            route,
            speed: 2.,
            width: 0.6,
            height: 1.8,
        })
        .unwrap();
        for tick in 0..=end.tick {
            if tick > 0 {
                s.execute(Command::Step { ticks: 1 }).unwrap();
            }
            let m = s.motion().unwrap();
            let distance = tick as f64 / 30.;
            assert_eq!(m.moving(), tick < end.tick);
            assert_eq!((m.tick, m.distance), (tick, distance));
            assert_eq!(
                m.position,
                along(&end.points, distance),
                "{from} at tick {tick}"
            );
            if tick == 270 {
                assert_eq!(m.position.to_array(), [0., CENTRE_Y, 0.]);
            }
        }
        assert_eq!(json!(s.motion().unwrap()), json!(end));
        thresholds.reverse();
    }
}

#[test]
fn both_crates_are_in_transit_at_the_corner_then_delivered() {
    let mut s = resident(four_homes());
    for (from, to, side) in TRIPS {
        send(
            &mut s,
            json!({"op":"traffic","flows":[{
                "from":from,"to":to,"count":2,"cargo":"crate","interval_ticks":24
            }]}),
        );
        let mid = send(&mut s, json!({"op":"step","ticks":270}));
        assert_eq!(mid["tick"], 270);
        assert_eq!(mid["agents"][0]["position"], json!([0., CENTRE_Y, 0.]));
        assert_eq!(
            mid["agents"][1]["position"],
            json!([0., CENTRE_Y, -1.7000000000000002 * side])
        );
        assert_eq!(
            mid["lanes"][0]["manifest"],
            json!({"at_source":0,"carried":2,"delivered":0})
        );
        let end = send(&mut s, json!({"op":"step","ticks":600}));
        assert_eq!(end["tick"], 591);
        assert_eq!(end["arrived"], 2);
        for (i, arrival, wait) in [(0, 540, 0), (1, 591, 27)] {
            assert_eq!(end["agents"][i]["arrived_at"], arrival);
            assert_eq!(end["agents"][i]["wait_ticks"], wait);
        }
        assert_eq!(
            end["lanes"][0]["manifest"],
            json!({"at_source":0,"carried":0,"delivered":2})
        );
    }
}

#[test]
fn a_shared_corner_on_two_levels_is_not_a_transfer() {
    // Same plan, road edits and flows as the layered crossing replay.
    let mut s = Session::default();
    let mut scene = include_str!("../scenes/ridge.jsonl").lines();
    s.execute(serde_json::from_str(scene.next().unwrap()).unwrap())
        .unwrap();
    for line in include_str!("terrain/layered-roads.jsonl")
        .lines()
        .chain(scene)
    {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    let mid = send(&mut s, json!({"op":"step","ticks":360}));
    assert_eq!(mid["tick"], 360);
    for (i, level, height) in [(0, "ridge", 5.), (1, "ground", 0.)] {
        let a = &mid["agents"][i];
        assert_eq!(a["level"], level);
        assert_eq!(a["position"], json!([0., CENTRE_Y + height, 0.]));
    }
    let end = send(&mut s, json!({"op":"step","ticks":360}));
    assert_eq!(end["arrived"], 2);
    for a in end["agents"].as_array().unwrap() {
        assert_eq!(a["arrived_at"], 720);
        assert_eq!(a["wait_ticks"], 0);
    }
    let [top, bottom] = s.world.snapshot().crossings["ridge"].stairs.unwrap();
    let path = send(&mut s, json!({"op":"route","from":"north","to":"east"}));
    let via = path["via"].as_array().unwrap();
    let visits: Vec<_> = via
        .iter()
        .filter(|p| p["at"] == json!([0., 0.]))
        .map(|p| p["level"].as_str().unwrap())
        .collect();
    assert_eq!(visits, ["ground", "ridge"]);
    let switches: Vec<_> = via
        .windows(2)
        .filter(|p| p[0]["level"] != p[1]["level"])
        .map(|p| [&p[0]["at"], &p[1]["at"]])
        .collect();
    assert_eq!(json!(switches), json!([[bottom, top]]));
    let climb = send(
        &mut s,
        json!({"op":"forecast","route":{"between":{"from":"north","to":"east"}},
            "speed":2,"width":0.8,"height":1.8}),
    );
    assert_eq!(climb["status"], "arrived");
    // Sequential accumulation puts this climb just over 85 m. Pairwise
    // addition can round to 85 m exactly and arrive one tick earlier.
    assert_eq!(climb["tick"], 2551, "{REPLAY_CLOCK}");
}

const REPLAY_CLOCK: &str = "Check leg-length accumulation: a different sum can change \
    arrival ticks without adding waypoints. Treat this as a determinism change; \
    update replay pins deliberately.";

#[test]
fn seam_waypoints_would_change_the_arrival_tick() {
    // One leg needs no sum. Sequentially adding eight equal lengths loses
    // one ULP on leg seven. This speed deliberately puts tick 500 on that edge.
    let mut s = resident(range());
    let pkg = Package::write(range(), regions::bake_with_navigation);
    let mut stream = Stream::open_with_navigation(&pkg.0).unwrap();
    let rows = (0..=8)
        .map(|i| [1. - i as f64 / 4., -192. + 48. * i as f64])
        .collect();
    for (points, count, distance, tick) in [
        (vec![[1., -192.], [-1., 192.]], 2, 384.0052082980125, 501),
        (rows, 9, 384.00520829801246, 500),
    ] {
        let mut cmd = json!({"op":"forecast","route":{"points":points},
            "speed":46.08062499576149,"width":0.6,"height":1.8});
        let forecast = send(&mut s, cmd.clone());
        let reply = stream
            .execute(serde_json::from_value(cmd.clone()).unwrap())
            .unwrap();
        assert_eq!(json!(reply), forecast);
        cmd["op"] = json!("travel");
        let start = stream
            .execute(serde_json::from_value(cmd.clone()).unwrap())
            .unwrap();
        assert_eq!(json!(start), send(&mut s, cmd));
        let stepped = send(&mut s, json!({"op":"step","ticks":600}));
        assert_eq!(
            json!(stream.execute(Action::Step { ticks: 600 }).unwrap()),
            stepped
        );
        for m in [forecast, stepped] {
            assert_eq!(m["status"], "arrived");
            assert_eq!(
                m["points"].as_array().unwrap().len(),
                count,
                "the flat pass must preserve the supplied points; a region seam is not a waypoint"
            );
            assert_eq!(m["tick"], tick, "{REPLAY_CLOCK}");
            assert_eq!(m["distance"], distance, "{REPLAY_CLOCK}");
        }
    }
}

struct Package(PathBuf);

impl Package {
    fn bake(recipe: Recipe) -> Self {
        Self::write(recipe, regions::bake)
    }

    fn write(recipe: Recipe, bake: fn(Recipe, &std::path::Path) -> Result<usize, String>) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "route-contract-{}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        bake(recipe, &path).unwrap();
        Self(path)
    }

    fn open(&self) -> Stream {
        Stream::open(&self.0, false).unwrap()
    }

    fn read(&self) -> Connection {
        Connection::open_with_flags(&self.0, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        let removed = std::fs::remove_file(&self.0);
        if !std::thread::panicking() {
            removed.unwrap();
        }
    }
}

fn inspect(stream: &mut Stream, at: [f64; 2], pins: Vec<[f64; 2]>) -> Value {
    stream.execute(Action::Focus { at, pins }).unwrap();
    stream.execute(Action::Settle {}).unwrap();
    serde_json::to_value(stream.execute(Action::Inspect {}).unwrap()).unwrap()
}

// Compare all columns within a bake, including optional water data, without
// freezing the SQLite file layout or requiring a particular writer version.
fn rows(db: &Connection, table: &str) -> Vec<Vec<SqlValue>> {
    let mut q = db
        .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
        .unwrap();
    let columns = q.column_count();
    q.query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn route(from: &str, to: &str) -> Action {
    Action::Route {
        from: from.into(),
        to: to.into(),
    }
}

#[test]
fn streamed_route_rejects_malformed_ids_at_decode_before_lookup() {
    let mut resident = resident(four_homes());
    let pkg = Package::write(four_homes(), regions::bake_with_navigation);
    let mut stream = Stream::open_with_navigation(&pkg.0).unwrap();
    // Distinguish a decode refusal from the separate guard in Stream::execute.
    let mut streamed = |line: &str| {
        let action = serde_json::from_str(line).map_err(|e| ("decode", e.to_string()))?;
        let reply = stream.execute(action).map_err(|e| ("execute", e))?;
        Ok::<_, (&str, String)>(serde_json::to_vec(&reply).unwrap())
    };
    let valid = r#"{"op":"route","from":"plot1","to":"plot2"}"#;
    let before = streamed(valid).unwrap();
    let long = "x".repeat(65);
    for (from, to, reason) in [
        ("", "plot2", "no connected path for "),
        (
            long.as_str(),
            "plot2",
            "no connected path for xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
        ),
        ("a/b", "plot2", "no connected path for a/b"),
        ("a\u{7}b", "plot2", "no connected path for a\u{7}b"),
        ("a\nb", "plot2", "no connected path for a\nb"),
        ("", "", "choose two different buildings"),
    ] {
        let line = json!({"op":"route","from":from,"to":to}).to_string();
        let cmd = serde_json::from_str(&line).unwrap();
        assert_eq!(resident.execute(cmd).unwrap_err(), reason);
        assert_eq!(
            streamed(&line).unwrap_err(),
            (
                "decode",
                "id must be 1..64 ASCII letters, digits, underscores or hyphens".into()
            )
        );
        assert_eq!(streamed(valid).unwrap(), before);
    }
}

#[test]
fn streamed_route_accepts_a_64_byte_site_and_refusals_leave_it_usable() {
    let pkg = Package::write(four_homes(), regions::bake_with_navigation);
    // Rename a real endpoint without changing the order of the four paths.
    let id = format!("plot1{}", "_".repeat(59));
    let mut db = Connection::open(&pkg.0).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute_batch("PRAGMA defer_foreign_keys=ON").unwrap();
    for table in ["sites", "nav_cover", "nav_lines"] {
        tx.execute(&format!("UPDATE {table} SET id=? WHERE id='plot1'"), [&id])
            .unwrap();
    }
    tx.commit().unwrap();
    drop(db);

    let mut stream = Stream::open_with_navigation(&pkg.0).unwrap();
    let before = inspect(&mut stream, [0., 0.], vec![]);
    assert!(before["sites"].get(&id).is_some());
    let check = |s: &mut Stream| {
        let mut points = THRESHOLDS;
        for (from, to) in [(id.as_str(), "plot2"), ("plot2", id.as_str())] {
            let cmd = json!({"op":"route","from":from,"to":to});
            let reply = s.execute(serde_json::from_value(cmd).unwrap()).unwrap();
            assert_eq!(
                serde_json::to_value(reply).unwrap()["via"],
                json!(points.map(|at| json!({"at":at,"level":"ground"})))
            );
            points.reverse();
        }
    };
    check(&mut stream);
    for (from, to, reason) in [
        (id.as_str(), id.as_str(), "choose two different buildings"),
        ("gone", id.as_str(), "no connected path for gone"),
        (id.as_str(), "gone", "no connected path for gone"),
    ] {
        assert_eq!(stream.execute(route(from, to)).unwrap_err(), reason);
        assert_eq!(
            serde_json::to_value(stream.execute(Action::Inspect {}).unwrap()).unwrap(),
            before
        );
        check(&mut stream);
    }
}

#[test]
fn streamed_route_requires_both_opt_ins() {
    let legacy = Package::bake(four_homes());
    let ask = |mut s: Stream| s.execute(route("plot1", "plot2")).unwrap_err();
    assert_eq!(ask(legacy.open()), "package has no navigation section");
    assert_eq!(
        Stream::open_with_navigation(&legacy.0).err().unwrap(),
        "package has no navigation section"
    );
    let pkg = Package::write(four_homes(), regions::bake_with_navigation);
    assert_eq!(ask(pkg.open()), "route requires --regions --navigation");
    let mut stream = Stream::open_with_navigation(&pkg.0).unwrap();
    for (from, to, reason) in [
        ("plot1", "plot1", "choose two different buildings"),
        ("gone", "plot1", "no connected path for gone"),
        ("plot01", "plot2", "no connected path for plot01"),
        ("plot1", "pass", "no connected path for pass"),
    ] {
        assert_eq!(stream.execute(route(from, to)).unwrap_err(), reason);
    }
    let long = "x".repeat(65);
    assert!(
        serde_json::from_value::<Action>(json!({"op":"route","from":long,"to":"plot2"})).is_err()
    );
    assert!(
        stream
            .execute(route("plot1", &long))
            .unwrap_err()
            .contains("1..64")
    );
}

fn transcript(input: &str, workers: &str, package: Option<&Package>, exit: i32) -> String {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_strategy-engine"));
    if let Some(pkg) = package {
        cmd.args(["--regions", "--navigation"]).arg(&pkg.0);
    }
    let mut child = cmd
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
    assert_eq!(out.status.code(), Some(exit));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn cold_route_replies_match_resident_json_with_one_or_four_workers() {
    for source in [
        include_str!("../scenes/highlands.jsonl"),
        include_str!("../scenes/range.jsonl"),
    ] {
        let mut generate: Value = serde_json::from_str(source).unwrap();
        generate["recipe"]["homes"] = json!(4);
        let pkg = Package::write(
            serde_json::from_value(generate["recipe"].clone()).unwrap(),
            regions::bake_with_navigation,
        );
        let mut orders = String::new();
        let mut forecasts = String::new();
        let keys = ["plot1", "plot2", "plot3", "plot4", "pass", "missing"];
        for from in keys {
            for to in keys {
                orders.push_str(&format!("{}\n", json!({"op":"route","from":from,"to":to})));
                let cmd = json!({"op":"forecast","route":{"between":{"from":from,"to":to}},
                    "speed":3.0,"width":0.3,"height":1.8});
                forecasts.push_str(&format!("{cmd}\n"));
            }
        }
        // Each batch contains a deliberate refusal (e.g. self or missing pairs).
        let run = |input: &str, workers: &str, streamed: bool| {
            transcript(input, workers, streamed.then_some(&pkg), 1)
        };
        let resident = run(&format!("{generate}\n{orders}"), "1", false);
        let (_, expected) = resident.split_once('\n').unwrap();
        assert_eq!(expected.lines().count(), 36);
        assert_eq!(expected.matches(r#""result":"route""#).count(), 12);
        for workers in ["1", "4"] {
            assert_eq!(run(&orders, workers, true), expected);
        }
        let resident = run(&format!("{generate}\n{forecasts}"), "1", false);
        let (_, expected) = resident.split_once('\n').unwrap();
        assert_eq!(expected.lines().count(), 36);
        assert_eq!(expected.matches(r#""result":"forecast""#).count(), 12);
        for workers in ["1", "4"] {
            assert_eq!(run(&forecasts, workers, true), expected);
        }
        // First step has no trial, so both processes must report failure
        // but continue all the way through the seam and the terminal step.
        let walk = r#"{"op":"step","ticks":1}
{"op":"travel","route":{"between":{"from":"plot1","to":"plot2"}},"speed":2,"width":0.6,"height":1.8}
{"op":"step","ticks":270}
{"op":"step","ticks":270}
{"op":"step","ticks":1}
{"op":"travel","route":{"doorway":"plot1"},"speed":3,"width":0.3,"height":1.8}
{"op":"step","ticks":1}
"#;
        let resident = run(&format!("{generate}\n{walk}"), "1", false);
        let (_, expected) = resident.split_once('\n').unwrap();
        assert_eq!(expected.matches(r#""result":"motion""#).count(), 6);
        for workers in ["1", "4"] {
            assert_eq!(run(walk, workers, true), expected);
        }
        // Decode refusals must not retry the route as a resident command,
        // leak JSON cursor positions, or poison the next line.
        let mut batch = String::new();
        for route in [
            json!({"points":vec![[1,1];4097]}),
            json!({"via":vec![json!({"at":[1,1]});4097]}),
            json!({"doorway":"x".repeat(65)}),
            json!({"doorway":"plot1"}),
        ] {
            let cmd = json!({"op":"forecast","route":route,"speed":3.0,"width":0.3,"height":1.8});
            batch.push_str(&format!("{cmd}\n"));
        }
        let output = run(&batch, "1", true);
        let mut replies = output.lines();
        for _ in 0..2 {
            assert_eq!(
                replies.next(),
                Some(
                    r#"{"result":"error","error":"travel requires 2..4096 points within +/-10000 m"}"#
                )
            );
        }
        assert_eq!(
            replies.next(),
            Some(r#"{"result":"error","error":"forecast id exceeds 64 bytes"}"#)
        );
        assert!(
            replies
                .next()
                .unwrap()
                .starts_with(r#"{"result":"forecast","#)
        );
        assert!(replies.next().is_none());
        // The small trial is serial, including census telemetry. The last
        // two independent streets actually dispatch at four workers, so
        // compare full replies there, not scheduler telemetry.
        let traffic = r#"{"op":"traffic","flows":[]}
{"op":"step_census","ticks":1}
{"op":"traffic","flows":[{"from":"plot1","to":"plot2","count":1,"interval_ticks":24},{"from":"plot3","to":"plot4","count":1,"interval_ticks":24,"orders":[{"job":"wait","prepare_ticks":360,"unit_ticks":1,"units":1}]},{"from":"plot1","to":"plot4","count":1,"interval_ticks":24,"trips":2}]}
{"op":"step","ticks":50}
{"op":"convoy","lane":2,"action":"hold"}
{"op":"step","ticks":30}
{"op":"convoy","lane":2,"action":"release"}
{"op":"step_census","ticks":370}
{"op":"census"}
{"op":"resident","id":1}
{"op":"lane_distance"}
{"op":"step","ticks":472}
{"op":"clear_motion"}
{"op":"traffic","flows":[{"from":"plot1","to":"plot4","count":1024,"interval_ticks":24},{"from":"plot2","to":"plot3","count":1024,"interval_ticks":24}]}
{"op":"step","ticks":181}
{"op":"lane_distance"}
"#;
        let resident = run(&format!("{generate}\n{traffic}"), "1", false);
        let (_, expected) = resident.split_once('\n').unwrap();
        assert_eq!(expected.matches(r#""result":"traffic""#).count(), 8);
        assert!(expected.contains(r#""arrived_at":921"#));
        assert!(expected.contains(r#""result":"lane_distance""#));
        for workers in ["1", "4"] {
            assert_eq!(run(traffic, workers, true), expected);
        }

        let supply = concat!(
            "{\"op\":\"custody_trace\"}\n",
            include_str!("terrain/pass-supply.jsonl"),
            "{\"op\":\"reorder\",\"request\":0,\"units\":1}\n",
            "{\"op\":\"restock\",\"stock\":{\"site\":\"plot1\",\"good\":\"ore\",\"units\":1}}\n",
            "{\"op\":\"step\",\"ticks\":270}\n",
            "{\"op\":\"custody_trace\"}\n",
        );
        let resident = run(&format!("{generate}\n{supply}"), "1", false);
        let (_, expected) = resident.split_once('\n').unwrap();
        assert_eq!(expected.matches(r#""result":"custody_trace""#).count(), 3);
        assert!(expected.contains(r#""tick":2164"#));
        assert!(expected.contains(r#""unit":1,"attempt":1"#));
        for workers in ["1", "4"] {
            assert_eq!(run(supply, workers, true), expected);
        }
    }
}

#[test]
fn route_is_invisible_to_focus_eviction_reload_and_save() {
    let replay = |query: bool| {
        let pkg = Package::write(four_homes(), regions::bake_with_navigation);
        let mut stream = Stream::open_with_navigation(&pkg.0).unwrap();
        let mut replies = Vec::new();
        let mut first = None;
        let mut step = |action| {
            if query {
                let reply = stream.execute(route("plot1", "plot2")).unwrap();
                let bytes = serde_json::to_vec(&reply).unwrap();
                assert_eq!(first.get_or_insert_with(|| bytes.clone()), &bytes);
            }
            let reply = stream.execute(action).unwrap();
            replies.push(serde_json::to_vec(&reply).unwrap());
            serde_json::to_value(reply).unwrap()
        };
        step(Action::Inspect {});
        for at in [[0., 0.], [180., 180.], [0., 0.]] {
            step(Action::Focus { at, pins: vec![] });
            step(Action::Settle {});
            let inspect = step(Action::Inspect {});
            assert_eq!(inspect["sites"].get("plot1").is_some(), at[0] == 0.);
        }
        let save = json!({"op":"save","changes":[
            {"kind":"door","id":"plot1","angle":0},
            {"kind":"prop","id":"tree108","removed":true}
        ]});
        step(serde_json::from_value(save).unwrap());
        step(Action::Inspect {});
        replies
    };
    assert_eq!(replay(true), replay(false));
}

#[test]
fn long_forest_freight_keeps_one_credit_through_both_edges() {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../scenes/long-river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    let pkg = Package::write(
        Recipe {
            forest: true,
            ..recipe
        },
        regions::bake_with_navigation,
    );
    // The dry pass alone would also work without the forest or river.
    let (crowns, wet): (i64, bool) = pkg
        .read()
        .query_row(
            "SELECT count(*), EXISTS(SELECT 1 FROM terrain WHERE length(water)>0)
             FROM sites WHERE json_extract(plan,'$.high_crown')=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((crowns, wet), (15_360, true));

    // Only the four-home journey is shared, not the rescaled drainage.
    let mut control = format!(
        "{}\n",
        json!({"op":"generate","recipe":Recipe { side: 384, ..recipe }})
    );
    let mut wide = String::new();
    let mut detour = Some(
        r#"{"op":"focus","at":[-1500,0]}
{"op":"settle"}
{"op":"focus","at":[1500,0]}
{"op":"settle"}
"#,
    );
    for line in include_str!("terrain/wet-freight.jsonl").split_inclusive('\n') {
        wide.push_str(line);
        match serde_json::from_str::<Action>(line).unwrap() {
            Action::Focus { .. } => {}
            // Visit both edges at the first corner stop, before the next
            // custody query or any further simulation tick.
            Action::Settle {} => wide.push_str(detour.take().unwrap_or_default()),
            _ => control.push_str(line),
        }
    }
    let resident = transcript(&control, "1", None, 0);
    let (_, expected) = resident.split_once('\n').unwrap();
    assert_eq!(expected.lines().count(), 24);

    for workers in ["1", "4"] {
        let output = transcript(&wide, workers, Some(&pkg), 0);
        check_forest_freight(&output, expected, workers);
    }
}

fn check_forest_freight(output: &str, expected: &str, workers: &str) {
    let mut shared = expected.split_inclusive('\n');
    let mut tick = 0;
    let mut views = Vec::new();
    let mut credits = Vec::new();
    let mut evicted = 0;
    for line in output.split_inclusive('\n') {
        let row: Value = serde_json::from_str(line).unwrap();
        if row["result"] == "regions" {
            if row["ready"] != true {
                continue;
            }
            let at: [f64; 2] = serde_json::from_value(row["focus"].clone()).unwrap();
            let pages = row["resident"].as_array().unwrap();
            for key in [[31, 31], [31, 32], [32, 31], [32, 32]] {
                assert_eq!(pages.contains(&json!(key)), at == [0., 0.], "{line}");
            }
            let count = row["evicted"].as_u64().unwrap();
            if at[0].abs() == 1500. {
                assert!(count >= evicted + 4, "{line}");
                let edge = if at[0] < 0. { 0 } else { 63 };
                assert!(pages.contains(&json!([edge, 32])), "{line}");
                assert!(!pages.contains(&json!([63 - edge, 32])), "{line}");
            }
            evicted = count;
            views.push((tick, at));
            continue;
        }
        tick = row["tick"].as_u64().unwrap();
        if row["result"] == "custody_trace" && tick < 540 {
            let carried = &row["active"][0];
            assert_eq!(carried["resident"], 0);
            assert_eq!(carried["ticket"], json!({"request":0,"unit":0,"attempt":1}));
        }
        if row["result"] == "traffic" && tick >= 539 {
            let stock = &row["supply"]["stock"][1];
            assert_eq!(stock["site"], "plot2");
            assert_eq!(stock["good"], "grain");
            assert_eq!(stock["units"], row["supply"]["requests"][0]["delivered"]);
            credits.push((tick, stock["units"].as_u64().unwrap()));
        }
        assert_eq!(
            Some(line),
            shared.next(),
            "{workers} workers at tick {tick}"
        );
    }
    assert!(shared.next().is_none());
    let home = [0., 0.];
    let away = [180., 180.];
    assert_eq!(
        views,
        [
            (270, home),
            (270, [-1500., 0.]),
            (270, [1500., 0.]),
            (270, away),
            (270, home),
            (539, away),
            (540, home)
        ]
    );
    // 18 m at 2 m/s and 60 ticks/s. Only the tick-540 step earns grain.
    assert_eq!(credits, [(539, 0), (540, 1), (541, 1)]);
}

#[test]
fn long_range_route_keeps_the_six_threshold_waypoints() {
    let strategy_engine::Command::Generate { recipe } =
        serde_json::from_str(include_str!("../scenes/long-range.jsonl")).unwrap()
    else {
        unreachable!()
    };
    let pkg = Package::write(recipe, regions::bake_with_navigation);
    let mut s = Stream::open_with_navigation(&pkg.0).unwrap();
    let answer = s.execute(route("plot1", "plot2")).unwrap();
    assert_eq!(
        serde_json::to_string(&answer).unwrap(),
        r#"{"result":"route","via":[{"at":[2.5,-6.0],"level":"ground"},{"at":[1.75,-6.0],"level":"ground"},{"at":[0.0,-6.0],"level":"ground"},{"at":[0.0,6.0],"level":"ground"},{"at":[-1.75,6.0],"level":"ground"},{"at":[-2.5,6.0],"level":"ground"}]}"#
    );
}

#[test]
fn navigation_rejects_flags_as_package_names() {
    for flag in ["--schema", "--bogus"] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
            .args(["--regions", "--navigation", flag])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert!(out.stderr.starts_with(b"usage: strategy-engine"));
    }
}

#[test]
fn navigation_cli_requires_the_section_before_reading_commands() {
    let legacy = Package::bake(four_homes());
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_strategy-engine"))
        .args(["--regions", "--navigation"])
        .arg(&legacy.0)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("package has no navigation section")
    );
}

#[test]
fn legacy_arrays_are_not_navigation_keys() {
    let pkg = Package::bake(four_homes());
    assert!(!pkg.read().table_exists(None, "navigation").unwrap());
    assert_eq!(
        pkg.open().navigation().err().unwrap(),
        "package has no navigation section"
    );
}

#[test]
fn navigation_rows_are_reproducible_and_independent_of_saves() {
    use regions::{Change, bake_with_navigation};
    let pkg = Package::write(four_homes(), bake_with_navigation);
    let section = |p: &Package| {
        let db = p.read();
        ["navigation", "nav_lines", "nav_cover"].map(|t| rows(&db, t))
    };
    let before = section(&pkg);
    assert_eq!(
        before,
        section(&Package::write(four_homes(), bake_with_navigation))
    );
    let totals: (i32, i32, i32) = pkg
        .read()
        .query_one(
            "SELECT count(*),sum(vertices),sum(length(points)) FROM nav_lines",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(totals, (5, 18, 288));
    assert_eq!(before[2].len(), 308);
    // tree108's foliage reaches west of the boundary, into (1,1).
    assert!(
        pkg.read()
            .prepare(
                "SELECT 1 FROM nav_cover WHERE id='tree108' AND x0=1 AND x1=2 AND z0=1 AND z1=1"
            )
            .unwrap()
            .exists([])
            .unwrap()
    );
    {
        let mut stream = pkg.open();
        let nav = stream.navigation().unwrap();
        assert_eq!(nav.roads().next().unwrap().0, "pass");
        assert_eq!(
            nav.paths()
                .map(|(id, side, _, _)| (id, side))
                .collect::<Vec<_>>(),
            [
                ("plot1", strategy_engine::Side::West),
                ("plot2", strategy_engine::Side::East),
                ("plot3", strategy_engine::Side::West),
                ("plot4", strategy_engine::Side::East)
            ]
        );
        stream
            .execute(Action::Save {
                changes: vec![
                    Change::Door {
                        id: "plot1".into(),
                        angle: 0.,
                    },
                    Change::Prop {
                        id: "tree108".into(),
                        removed: true,
                    },
                ],
            })
            .unwrap();
    }
    assert_eq!(section(&pkg), before);
    assert_eq!(pkg.open().navigation().unwrap().paths().count(), 4);
}

#[test]
fn navigation_opt_out_is_not_an_unreachable_or_missing_path() {
    let pkg = Package::write(four_homes(), regions::bake_with_navigation);
    Connection::open(&pkg.0).unwrap().execute_batch("
        UPDATE navigation SET points=12;
        UPDATE routes SET paths=json_remove(paths,'$[1]','$[0]');
        UPDATE nav_lines SET vertices=0,points=x'',opted_out=(id='plot1') WHERE id IN ('plot1','plot2');
        UPDATE sites SET plan=json_set(plan,'$.disconnected',json('true')) WHERE id='plot1';").unwrap();
    let mut stream = Stream::open_with_navigation(&pkg.0).unwrap();
    let find = |key| {
        stream
            .navigation()
            .unwrap()
            .paths()
            .find(|(id, ..)| *id == key)
            .map(|(_, _, out, path)| (out, path))
    };
    assert_eq!(find("plot1"), Some((true, None)));
    assert_eq!(find("plot2"), Some((false, None)));
    assert_eq!(find("missing"), None);
    assert_eq!(
        stream.execute(route("plot2", "plot1")).unwrap_err(),
        "plot1 disconnected from roads"
    );
    assert_eq!(
        stream.execute(route("plot2", "plot3")).unwrap_err(),
        "no connected path for plot2"
    );
}

macro_rules! corrupt_navigation {
    ($($name:ident: $edit:literal => $message:literal;)+) => {$(
        #[test]
        fn $name() {
            let pkg = Package::write(four_homes(), regions::bake_with_navigation);
            Connection::open(&pkg.0).unwrap().execute_batch($edit).unwrap();
            assert_eq!(Stream::open(&pkg.0, false).err().unwrap(), $message);
        }
    )+};
}

corrupt_navigation! {
    navigation_empty_header: "DELETE FROM navigation" => "empty navigation header";
    navigation_missing_lines: "DROP TABLE nav_lines" => "missing navigation lines";
    navigation_missing_cover: "DROP TABLE nav_cover" => "missing navigation owner cover";
    navigation_id_size: "UPDATE nav_lines SET id=printf('%063d',1)||'é'" => "invalid navigation id type or size";
    navigation_level_size: "UPDATE nav_lines SET level='grounéd'" => "invalid navigation level type or size";
    navigation_entrance_size: "UPDATE nav_lines SET entrance=printf('%08d',1) WHERE id='plot1'" => "invalid navigation entrance type or size";
    navigation_id_type: "UPDATE nav_lines SET id=CAST(id AS BLOB)" => "invalid navigation id type or size";
    navigation_level_type: "UPDATE nav_lines SET level=CAST(level AS BLOB)" => "invalid navigation level type or size";
    navigation_entrance_type: "UPDATE nav_lines SET entrance=CAST(entrance AS BLOB) WHERE id='plot1'" => "invalid navigation entrance type or size";
    navigation_short_point: "UPDATE nav_lines SET points=substr(points,1,length(points)-16) WHERE id='plot1'" => "wrong navigation blob length";
    navigation_version: "UPDATE navigation SET version=2" => "unknown navigation version";
    navigation_duplicate: "UPDATE nav_lines SET id='plot1',points=(SELECT points FROM nav_lines WHERE id='plot1')
                           WHERE id='plot3'" => "duplicate navigation key";
    navigation_missing: "DELETE FROM nav_lines WHERE id='plot4'" => "missing navigation key or points";
    navigation_pinned: "UPDATE nav_lines SET id='lost' WHERE id='pass'" => "missing navigation key or points";
    navigation_site: "UPDATE nav_lines SET id='gone' WHERE id='plot1'" => "missing navigation site";
    navigation_site_outside_map: "UPDATE sites SET plan=json_set(plan,'$.center[0]',1e30) WHERE id='plot1'" => "point outside baked terrain";
    navigation_level: "UPDATE nav_lines SET level='ridge'" => "missing navigation level";
    navigation_truncated: "UPDATE nav_lines SET points=substr(points,2)" => "wrong navigation blob length";
    navigation_budget: "UPDATE navigation SET points=9223372036854775807" => "navigation counts exceed 4 MiB budget";
    navigation_recipe: "UPDATE source SET recipe=replace(recipe,'73','74')" => "navigation recipe mismatch";
    navigation_revision: "UPDATE nav_lines SET revision=1 WHERE id='pass'" => "mixed navigation revision";
    navigation_cover: "DELETE FROM nav_cover WHERE id='tree108'" => "invalid navigation owner cover";
}

corrupt_navigation! {
    navigation_outside_map: "UPDATE nav_lines SET points=CAST(substr(points,1,16)||x'00000000000069400000000000000000'||substr(points,33) AS BLOB) WHERE id='plot1'" => "point outside baked terrain";
    navigation_nan: "UPDATE nav_lines SET points=CAST(x'000000000000F87F'||substr(points,9) AS BLOB) WHERE id='pass'" => "point outside baked terrain";
    navigation_infinity: "UPDATE nav_lines SET points=CAST(x'000000000000F07F'||substr(points,9) AS BLOB) WHERE id='pass'" => "point outside baked terrain";
    navigation_negative_infinity: "UPDATE nav_lines SET points=CAST(x'000000000000F0FF'||substr(points,9) AS BLOB) WHERE id='pass'" => "point outside baked terrain";
    navigation_cover_dangling: "PRAGMA foreign_keys=OFF; UPDATE nav_cover SET id='lost' WHERE id='tree108'" => "invalid navigation owner cover";
    navigation_cover_revision: "UPDATE nav_cover SET revision=1 WHERE id='tree108'" => "invalid navigation owner cover";
    navigation_cover_bounds: "UPDATE nav_cover SET x1=8 WHERE id='tree108'" => "invalid navigation owner cover";
    navigation_cover_duplicate: "ALTER TABLE nav_cover RENAME TO originals;
        CREATE TABLE nav_cover AS SELECT * FROM originals;
        UPDATE nav_cover SET id='tree109' WHERE id='tree108';
        UPDATE nav_cover SET (x0,z0,x1,z1)=(0,0,7,7)" => "invalid navigation owner cover";
    navigation_rank_gap: "UPDATE nav_lines SET rank=7 WHERE id='plot4'" => "invalid navigation rank";
    navigation_negative_rank: "UPDATE nav_lines SET rank=-1 WHERE id='pass'" => "invalid navigation rank";
    navigation_swapped_paths: "UPDATE nav_lines SET rank=9 WHERE id='plot1';
        UPDATE nav_lines SET rank=1 WHERE id='plot2'; UPDATE nav_lines SET rank=2 WHERE id='plot1'" => "invalid navigation path order";
    navigation_descending_roads: "UPDATE navigation SET roads=2,points=24;
        UPDATE nav_lines SET rank=rank+10; UPDATE nav_lines SET rank=rank-9;
        INSERT INTO nav_lines SELECT 0,0,'west',level,NULL,0,vertices,points FROM nav_lines WHERE id='pass'" => "invalid pinned navigation order";
}

corrupt_navigation! {
    navigation_missing_baked_path: "UPDATE routes SET paths=json_remove(paths,'$[3]')" => "navigation paths differ from baked routes";
    navigation_extra_road: "UPDATE navigation SET roads=2,points=24;
        UPDATE nav_lines SET rank=rank+10 WHERE rank>0; UPDATE nav_lines SET rank=rank-9 WHERE rank>0;
        INSERT INTO nav_lines SELECT 1,0,'west',level,NULL,0,vertices,points FROM nav_lines WHERE id='pass'" => "navigation roads differ from baked routes";
    navigation_replaced_road: "UPDATE navigation SET points=14; UPDATE nav_lines SET vertices=2,
        points=x'0000000000002440000000000000244000000000000034400000000000003440' WHERE id='pass'" => "navigation roads differ from baked routes";
    navigation_signed_zero: "UPDATE nav_lines SET points=CAST(substr(points,1,32)||x'0000000000000080'||substr(points,41) AS BLOB) WHERE id='pass'" => "navigation roads differ from baked routes";
    navigation_other_door: "UPDATE nav_lines SET points=(SELECT points FROM nav_lines WHERE id='plot3') WHERE id='plot1'" => "invalid navigation entrance";
    navigation_spliced_path: "UPDATE nav_lines SET points=CAST(substr(points,1,16)||(SELECT substr(points,17) FROM nav_lines WHERE id='plot3') AS BLOB) WHERE id='plot1'" => "navigation paths differ from baked routes";
}

corrupt_navigation! {
    navigation_version_type: "UPDATE navigation SET version='bad'" => "unknown navigation version";
    navigation_roads_type: "UPDATE navigation SET roads=x'01'" => "navigation counts exceed 4 MiB budget";
    navigation_paths_type: "UPDATE navigation SET paths=4.5" => "navigation counts exceed 4 MiB budget";
    navigation_points_type: "UPDATE navigation SET points='bad'" => "navigation counts exceed 4 MiB budget";
    navigation_recipe_size: "ALTER TABLE navigation RENAME TO old;
        CREATE TABLE navigation(version,recipe TEXT COLLATE RTRIM,roads,paths,points);
        INSERT INTO navigation SELECT version,recipe||' ',roads,paths,points FROM old" => "navigation recipe mismatch";
    navigation_recipe_type: "UPDATE navigation SET recipe=CAST(recipe AS BLOB)" => "navigation recipe mismatch";
    navigation_site_plan_size: "UPDATE sites SET plan=printf('%-4097s',plan) WHERE id='plot1'" => "missing navigation site";
    navigation_site_plan_type: "UPDATE sites SET plan=CAST(plan AS BLOB) WHERE id='plot1'" => "missing navigation site";
    navigation_rank_type: "ALTER TABLE nav_lines RENAME TO old;
        CREATE TABLE nav_lines AS SELECT * FROM old;
        UPDATE nav_lines SET rank='bad' WHERE id='plot4'" => "invalid navigation rank";
    navigation_revision_type: "UPDATE nav_lines SET revision=x'00' WHERE id='pass'" => "mixed navigation revision";
    navigation_opted_out_type: "UPDATE nav_lines SET opted_out='bad' WHERE id='plot1'" => "invalid navigation entrance";
    navigation_vertices_type: "UPDATE nav_lines SET vertices=1.5 WHERE id='pass'" => "invalid navigation point count";
    navigation_pinned_entrance_blob: "UPDATE nav_lines SET entrance=x'01' WHERE id='pass'" => "invalid pinned navigation order";
    navigation_pinned_entrance_size: "UPDATE nav_lines SET entrance='12345678' WHERE id='pass'" => "invalid pinned navigation order";
    navigation_cover_id_size: "PRAGMA foreign_keys=OFF;
        UPDATE nav_cover SET id=printf('%065d',1) WHERE id='tree108';
        UPDATE sites SET id=printf('%065d',1) WHERE id='tree108'" => "invalid navigation owner cover";
    navigation_cover_id_type: "PRAGMA foreign_keys=OFF;
        UPDATE nav_cover SET id=CAST(id AS BLOB) WHERE id='tree108';
        UPDATE sites SET id=CAST(id AS BLOB) WHERE id='tree108'" => "invalid navigation owner cover";
    navigation_cover_revision_type: "ALTER TABLE nav_cover RENAME TO old;
        CREATE TABLE nav_cover(id,revision,x0,z0,x1,z1);
        INSERT INTO nav_cover SELECT id,0.0,x0,z0,x1,z1 FROM old" => "invalid navigation owner cover";
    navigation_cover_x0_type: "UPDATE nav_cover SET x0=0.5 WHERE id='plot1'" => "invalid navigation owner cover";
    navigation_cover_z0_type: "UPDATE nav_cover SET z0=0.5 WHERE id='plot1'" => "invalid navigation owner cover";
    navigation_cover_x1_type: "UPDATE nav_cover SET x1=7.5 WHERE id='plot1'" => "invalid navigation owner cover";
    navigation_cover_z1_type: "UPDATE nav_cover SET z1=7.5 WHERE id='plot1'" => "invalid navigation owner cover";
}

corrupt_navigation! {
    navigation_cover_nocase: "ALTER TABLE nav_cover RENAME TO old;
        CREATE TABLE nav_cover(id TEXT COLLATE NOCASE,revision,x0,z0,x1,z1);
        INSERT INTO nav_cover SELECT * FROM old;
        UPDATE nav_cover SET id='PLOT1' WHERE id='plot1'" => "invalid navigation owner cover";
    navigation_cover_rtrim: "ALTER TABLE nav_cover RENAME TO old;
        CREATE TABLE nav_cover(id TEXT COLLATE RTRIM,revision,x0,z0,x1,z1);
        INSERT INTO nav_cover SELECT * FROM old;
        UPDATE nav_cover SET id='plot1   ' WHERE id='plot1'" => "invalid navigation owner cover";
}

#[test]
fn navigation_cover_counts_case_distinct_owners() {
    // The binary join finds both. DISTINCT must not fold them together.
    let pkg = Package::write(four_homes(), regions::bake_with_navigation);
    Connection::open(&pkg.0)
        .unwrap()
        .execute_batch(
            "
        PRAGMA foreign_keys=OFF;
        ALTER TABLE nav_cover RENAME TO old;
        CREATE TABLE nav_cover(id TEXT COLLATE NOCASE,revision,x0,z0,x1,z1);
        INSERT INTO nav_cover SELECT * FROM old;
        UPDATE nav_cover SET id='TREE108' WHERE id='tree109';
        UPDATE sites SET id='TREE108' WHERE id='tree109';",
        )
        .unwrap();
    pkg.open().navigation().unwrap();
}

#[test]
fn eviction_and_reopen_preserve_the_baked_route_inputs() {
    let recipe = four_homes();
    let mut s = resident(recipe);
    let source = serde_json::to_vec(&s.world).unwrap();
    let map = send(&mut s, json!({"op":"inspect"}));
    let pkg = Package::bake(recipe);
    let tables = ["terrain", "source", "routes", "sites"];
    let before = {
        let db = pkg.read();
        let stored: String = db
            .query_one("SELECT recipe FROM source", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stored, serde_json::to_string(&recipe).unwrap());
        // One road pins its vertex order, not the order of multiple roads.
        // Pin road array order at the first multi-road bake, as we do for paths here.
        for column in ["roads", "paths"] {
            let baked: String = db
                .query_one(&format!("SELECT {column} FROM routes"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            let ordered: Vec<_> = map[column].as_object().unwrap().values().collect();
            assert_eq!(ordered.len(), if column == "roads" { 1 } else { 4 });
            assert!(
                ordered
                    .iter()
                    .all(|line| line.as_array().unwrap().len() >= 2)
            );
            assert_eq!(baked, serde_json::to_string(&ordered).unwrap());
        }
        tables.map(|table| rows(&db, table))
    };
    assert_eq!(before[0].len(), 64);
    let check = |state: &Value, present: bool| {
        for (id, key) in [("plot1", [4, 3]), ("plot2", [3, 4])] {
            assert_eq!(
                state["resident"].as_array().unwrap().contains(&json!(key)),
                present
            );
            let plan = state["sites"].get(id);
            if present {
                assert_eq!(plan.unwrap(), &map["sites"][id]);
            } else {
                assert!(plan.is_none());
            }
        }
    };
    {
        let mut stream = pkg.open();
        check(&inspect(&mut stream, [0., 0.], vec![]), true);
        let far = inspect(&mut stream, [180., 180.], vec![]);
        assert!(far["evicted"].as_u64().unwrap() >= 2);
        check(&far, false);
        check(&inspect(&mut stream, [0., 0.], vec![]), true);
    }
    check(&inspect(&mut pkg.open(), [0., 0.], vec![]), true);
    let db = pkg.read();
    for (table, original) in tables.into_iter().zip(before) {
        assert!(rows(&db, table) == original, "{table} changed");
    }
    assert_eq!(serde_json::to_vec(&s.world).unwrap(), source);
}

#[test]
fn survey_height_is_not_a_bit_exact_simulation_sample() {
    // Keep the survey's arithmetic. Simulation must use the resident global
    // origin for interpolation, even when fetching vertices from a local grid.
    let mut s = resident(range());
    let pkg = Package::bake(range());
    let mut stream = pkg.open();
    inspect(&mut stream, [96., 30.], vec![]);
    for x in [96.01, 96.02, 96.03] {
        let at = [x, 30.77];
        let global = send(&mut s, json!({"op":"surface","at":at}))["elevation"]
            .as_f64()
            .unwrap();
        let regions::Reply::Surface { elevation, .. } =
            stream.execute(Action::Surface { at }).unwrap()
        else {
            unreachable!()
        };
        let delta = (global - elevation).abs();
        assert!(
            delta > 0.,
            "{at:?}: survey and resident now agree exactly. Keep the survey's local \
             interpolation; use the resident global origin for simulation only."
        );
        assert!(
            delta < 1e-10,
            "{at:?}: elevation difference {delta} exceeds the survey tolerance; \
             check shared samples and interpolation before trusting simulation heights."
        );
    }
}

#[test]
fn a_prop_can_hit_a_body_in_the_neighbouring_unloaded_cell() {
    let recipe = four_homes();
    let pkg = Package::bake(recipe);
    let mut stream = pkg.open();
    let state = inspect(&mut stream, [180., 180.], vec![[-96., -99.]]);
    let cells = state["resident"].as_array().unwrap();
    assert!(cells.contains(&json!([2, 1])));
    assert!(!cells.contains(&json!([1, 1])));
    // tree108 is specific to this seed and scatter order, not a portable ID.
    assert_eq!(state["sites"]["tree108"]["center"], json!([-96., -99.]));

    // The entire 5 cm cast lies west of the boundary, in [1,1].
    let mut s = resident(recipe);
    let hit = send(
        &mut s,
        json!({"op":"sweep","from":[-96.5,32.,-99.],"to":[-96.5,0.,-99.],"size":[0.05,0.05,0.05]}),
    );
    assert_eq!(hit["hit"]["site"], "tree108");
    assert_eq!(hit["hit"]["part"], "foliage");
    let x = hit["hit"]["position"][0].as_f64().unwrap();
    assert!(x + 0.025 < -96.);
    // Load only the hit cell instead. Its local site list misses that tree.
    let other = inspect(&mut stream, [180., 180.], vec![[x, -99.]]);
    let cells = other["resident"].as_array().unwrap();
    assert!(cells.contains(&json!([1, 1])));
    assert!(!cells.contains(&json!([2, 1])));
    assert!(other["sites"].get("tree108").is_none());
}

#[test]
fn the_survey_accepts_prepared_trials_but_not_resident_only_orders() {
    fn ops<T: serde::de::DeserializeOwned + std::fmt::Debug>(schema: &Value) -> BTreeSet<&str> {
        let declared: BTreeSet<_> = schema["oneOf"]
            .as_array()
            .expect("tagged command schema should have a oneOf array")
            .iter()
            .map(|case| {
                case["properties"]["op"]["const"]
                    .as_str()
                    .expect("each oneOf case should declare a string properties.op.const")
            })
            .collect();
        // Serde also lists aliases and variants omitted by schemars.
        let error = serde_json::from_value::<T>(json!({"op":"__unknown__"}))
            .unwrap_err()
            .to_string();
        let list = error
            .strip_prefix("unknown variant `__unknown__`, expected one of ")
            .unwrap_or_else(|| panic!("expected decoder's variant list, got {error}"));
        let decoded: BTreeSet<_> = list.split('`').skip(1).step_by(2).collect();
        assert_eq!(decoded, declared, "decoder and schema disagree: {error}");
        declared
    }

    let mut allowed = BTreeSet::from([
        "focus",
        "pump",
        "settle",
        "inspect",
        "surface",
        "save",
        "capture",
        "route",
        "probe",
        "forecast",
        "travel",
        "step",
        "traffic",
        "supply",
        "restock",
        "reorder",
        "supply_plan",
        "custody_trace",
        "convoy",
        "census",
        "resident",
        "lane_distance",
        "step_census",
        "clear_motion",
    ]);
    // The v2 writer adds the water probe even when the map itself is dry.
    let pkg = Package::bake(range());
    let version: u32 = pkg
        .read()
        .query_one("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    if version == 2 {
        allowed.insert("water");
    }
    let survey = json!(Action::schema());
    assert_eq!(
        survey["$defs"]["CustodyTrace"]["properties"]["result"]["const"],
        "custody_trace"
    );
    let reply = &survey["$defs"]["NavigationReply"]["oneOf"][0]["properties"];
    assert_eq!(reply["result"]["const"], "route");
    assert_eq!(reply["via"]["items"]["$ref"], "#/$defs/RoutePoint");
    assert_eq!(
        survey["$defs"]["RoutePoint"]["required"],
        json!(["at", "level"])
    );
    assert_eq!(
        ops::<Action>(&survey),
        allowed,
        "streamed operations changed: update this contract deliberately and test each new operation"
    );

    // Check the decoder too: missing arguments are not an unknown operation.
    let resident = json!(Command::schema());
    for op in ops::<Command>(&resident).difference(&allowed) {
        let error = serde_json::from_value::<Action>(json!({"op":op})).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with(&format!("unknown variant `{op}`")),
            "{error}"
        );
    }
}

// A lone BLOB and a missing row have the same diagnostic. With one valid
// TEXT plan and a BLOB twin, only the TEXT row may reach query_one. Then
// the independent owner-cover check must still reject the duplicate site.
corrupt_navigation! {
    navigation_site_plan_filters_blob_before_lookup: "
        ALTER TABLE sites RENAME TO original;
        CREATE TABLE sites AS SELECT * FROM original;
        INSERT INTO sites SELECT id,x,z,CAST(plan AS BLOB) FROM original WHERE id='plot1';"
        => "invalid navigation owner cover";
}
