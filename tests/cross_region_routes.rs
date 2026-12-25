//! Streamed solo walks must match these resident journeys.
use glam::DVec3;
use serde_json::{Value, json};
use std::path::PathBuf;
use strategy_engine::{
    Command, MotionStatus, Recipe, Reply, Route, Session,
    regions::{self, Action, Stream},
};

const CENTRE_Y: f64 = 1.1200000071525573;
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

#[test]
fn the_pass_connects_both_doors_across_the_four_region_corner() {
    let mut s = resident(four_homes());
    let mut thresholds = THRESHOLDS;
    for (from, to, _) in TRIPS {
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
        s.execute(Command::Travel {
            route,
            speed: 2.,
            width: 0.6,
            height: 1.8,
        })
        .unwrap();
        s.execute(Command::Step { ticks: 270 }).unwrap();
        assert_eq!(s.motion().unwrap().position, along(&end.points, 9.));
        s.execute(Command::Step { ticks: 270 }).unwrap();
        assert_eq!(json!(s.motion().unwrap()), json!(end));
        thresholds.reverse();
    }
}

#[test]
fn both_crates_are_in_transit_at_the_corner_then_delivered() {
    let mut s = resident(four_homes());
    send(
        &mut s,
        json!({"op":"traffic","flows":[{
            "from":"plot1","to":"plot2","count":2,"cargo":"crate","interval_ticks":24
        }]}),
    );
    let mid = send(&mut s, json!({"op":"step","ticks":270}));
    assert_eq!(mid["agents"][0]["position"], json!([0., CENTRE_Y, 0.]));
    assert_eq!(mid["lanes"][0]["manifest"]["carried"], 2);
    let end = send(&mut s, json!({"op":"step","ticks":600}));
    assert_eq!(end["arrived"], 2);
    assert_eq!(end["lanes"][0]["manifest"]["delivered"], 2);
}

#[test]
fn a_shared_corner_on_two_levels_is_not_a_transfer() {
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
    assert_eq!(mid["agents"][0]["level"], "ridge");
    assert_eq!(mid["agents"][1]["level"], "ground");
    let end = send(&mut s, json!({"op":"step","ticks":360}));
    assert_eq!(end["arrived"], 2);
    let climb = send(
        &mut s,
        json!({"op":"forecast","route":{"between":{"from":"north","to":"east"}},
            "speed":2,"width":0.8,"height":1.8}),
    );
    assert_eq!(climb["status"], "arrived");
    assert_eq!(climb["tick"], 2551);
}

#[test]
fn cold_route_replies_match_resident_json_with_one_or_four_workers() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut generate: Value = serde_json::from_str(include_str!("../scenes/range.jsonl")).unwrap();
    generate["recipe"]["homes"] = json!(4);
    let pkg = Package::write(
        serde_json::from_value(generate["recipe"].clone()).unwrap(),
        regions::bake_with_navigation,
    );
    let run = |input: &str, workers: &str, streamed: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_strategy-engine"));
        if streamed {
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
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    let walk = r#"{"op":"route","from":"plot1","to":"plot2"}
{"op":"forecast","route":{"between":{"from":"plot1","to":"plot2"}},"speed":2,"width":0.6,"height":1.8}
{"op":"travel","route":{"between":{"from":"plot1","to":"plot2"}},"speed":2,"width":0.6,"height":1.8}
{"op":"step","ticks":270}
{"op":"step","ticks":270}
"#;
    let resident_walk = run(&format!("{generate}\n{walk}"), "1", false);
    let (_, expected) = resident_walk.split_once('\n').unwrap();
    assert_eq!(run(walk, "1", true), expected);

    let supply = concat!(
        include_str!("terrain/pass-supply.jsonl"),
        "{\"op\":\"reorder\",\"request\":0,\"units\":1}\n",
        "{\"op\":\"restock\",\"stock\":{\"site\":\"plot1\",\"good\":\"ore\",\"units\":1}}\n",
        "{\"op\":\"step\",\"ticks\":270}\n",
        "{\"op\":\"custody_trace\"}\n",
    );
    let resident_supply = run(&format!("{generate}\n{supply}"), "1", false);
    let (_, expected) = resident_supply.split_once('\n').unwrap();
    // The trace is last. Only the streamed session has a log to list the
    // two orders from, and people to do the work.
    const PERSON: &str = ",\"person\":\"";
    let split = |replies: &str| {
        let mut anonymous = replies.trim_end().to_owned();
        for key in [PERSON, ",\"name\":\""] {
            let mut parts = anonymous.split(key);
            let mut rest = parts.next().unwrap().to_owned();
            parts.for_each(|p| rest.push_str(p.split_once('"').unwrap().1));
            anonymous = rest;
        }
        // Nor has the resident session anybody on no crew.
        while let Some(from) = anonymous.find(",{\"release\":") {
            let mut deep = 0;
            let end = anonymous[from + 1..].find(|c| {
                deep += i32::from(c == '{') - i32::from(c == '}');
                deep == 0
            });
            anonymous.replace_range(from..from + 2 + end.unwrap(), "");
        }
        let (rest, trace) = anonymous.rsplit_once('\n').unwrap();
        let trace: Value = serde_json::from_str(trace).unwrap();
        (rest.to_owned(), trace)
    };
    let expected = split(expected);
    for workers in ["1", "4"] {
        let got = run(supply, workers, true);
        assert!(got.contains(PERSON));
        let (rest, mut trace) = split(&got);
        let orders = trace.as_object_mut().unwrap().remove("orders").unwrap();
        assert_eq!(orders.as_array().unwrap().len(), 2);
        assert_eq!((rest, trace), expected);
    }
}

#[test]
fn eviction_and_reopen_preserve_the_baked_route_inputs() {
    let recipe = four_homes();
    let mut s = resident(recipe);
    let map = send(&mut s, json!({"op":"inspect"}));
    let pkg = Package::bake(recipe);
    let check = |state: &Value, present: bool| {
        for (id, key) in [("plot1", [4, 3]), ("plot2", [3, 4])] {
            assert_eq!(
                state["resident"].as_array().unwrap().contains(&json!(key)),
                present
            );
            assert_eq!(state["sites"].get(id).is_some(), present);
            if present {
                assert_eq!(state["sites"][id], map["sites"][id]);
            }
        }
    };
    let mut stream = pkg.open();
    check(&inspect(&mut stream, [0., 0.], vec![]), true);
    let far = inspect(&mut stream, [180., 180.], vec![]);
    assert!(far["evicted"].as_u64().unwrap() >= 2);
    check(&far, false);
    check(&inspect(&mut stream, [0., 0.], vec![]), true);
}

#[test]
fn a_prop_can_hit_a_body_in_the_neighbouring_unloaded_cell() {
    let recipe = four_homes();
    let pkg = Package::bake(recipe);
    let mut stream = pkg.open();
    let state = inspect(&mut stream, [180., 180.], vec![[-96., -99.]]);
    assert_eq!(state["sites"]["tree108"]["center"], json!([-96., -99.]));

    let mut s = resident(recipe);
    let hit = send(
        &mut s,
        json!({"op":"sweep","from":[-96.5,32.,-99.],"to":[-96.5,0.,-99.],"size":[0.05,0.05,0.05]}),
    );
    assert_eq!(hit["hit"]["site"], "tree108");
    assert_eq!(hit["hit"]["part"], "foliage");
}
