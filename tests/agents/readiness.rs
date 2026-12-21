//! A resident reference for the readiness gate, not a streamed map or a play save.
#[cfg(feature = "viewer")]
#[path = "readiness/profile.rs"]
mod profile;

use super::{ENGINE, common::TempDir, run, transcript_from};
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Stdio},
};
use strategy_engine::Session;

const PLAN: &str = include_str!("../../scenes/readiness.jsonl");
const TRACE: &str = include_str!("../dispatch/readiness.jsonl");

// Recorded observations from the readiness survey, not predictions from the router.
// Tick, on road, queued, delivered.
const STOPS: [(u64, u64, u64, u64); 6] = [
    (360, 12, 16368, 0),
    (1360, 31, 16349, 2),
    (3360, 70, 16311, 3),
    (5860, 119, 16264, 7),
    (9210, 185, 16195, 8),
    (12610, 250, 16128, 10),
];

fn parse(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

fn process(workers: u32) -> Command {
    let mut cmd = Command::new(ENGINE);
    cmd.env("STRATEGY_WORKERS", workers.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    cmd
}

#[test]
fn calm_reach_distinguishes_the_bridge_footprint_from_the_spring() {
    let input = format!(
        r#"{PLAN}{{"op":"calm_reach","min":[174,32],"max":[186,48]}}
{{"op":"calm_reach","min":[88,39],"max":[89,40]}}
{{"op":"calm_reach","min":[-192,-192],"max":[-190,-190]}}
{{"op":"calm_reach","min":[88,40],"max":[88,40]}}
{{"op":"calm_reach","min":[-192,-192],"max":[192,192]}}
"#
    );
    let replay = |n| transcript_from(process(n).spawn().unwrap(), &input, 0);
    let bytes = replay(1);
    assert_eq!(bytes, replay(4));
    let replies: Vec<_> = bytes.lines().map(parse).collect();
    let calm = |wet, max| {
        json!({"result":"calm_reach","wet_samples":wet,
        "max_grade":max,"first_over_limit":null})
    };
    // Seed 26: independent water queries at [174,32] and [175,33]
    // differ by 2.682209014892578e-7 m across a one-cell diagonal.
    assert_eq!(replies[1], calm(92, 1.8966081829902314e-7));
    // The spring square's four sides each differ by < 0.13 m.
    // SW: (1.416216641664505 - 1.1822834312915802) / sqrt(1² + 1²)
    // = 0.16541575939943431 m/m. The other diagonal differs by < 1 mm.
    let mut spring = json!({"result":"calm_reach","wet_samples":4,
        "max_grade":0.16541575939943431,"first_over_limit":{
            "rule":"surface_grade","limit":0.15,"from":[89,39],"to":[88,40],
            "surface_elevations":[1.1822834312915802,1.416216641664505],
            "grade":0.16541575939943431}});
    assert_eq!(replies[2], spring);
    assert_eq!(replies[3], calm(0, 0.));
    assert_eq!(replies[4], calm(1, 0.));
    spring["wet_samples"] = json!(502);
    assert_eq!(replies[5], spring);
}

#[test]
fn calm_reach_preserves_plan_journal_and_fingerprint_even_on_refusal() {
    let mut s = Session::recording().unwrap();
    s.execute(serde_json::from_str(PLAN).unwrap()).unwrap();
    let traffic = json!({"op":"traffic","flows":[{
        "from":"bakery","to":"mill","count":1,"interval_ticks":24}]});
    s.execute(serde_json::from_value(traffic).unwrap()).unwrap();
    let state = |s: &mut Session| {
        (
            serde_json::to_vec(&s.world).unwrap(),
            serde_json::to_vec(s.export_journal().unwrap()).unwrap(),
            serde_json::to_vec(&s.execute(strategy_engine::Command::Fingerprint {}).unwrap())
                .unwrap(),
        )
    };
    let before = state(&mut s);
    let query = |min, max| strategy_engine::Command::CalmReach { min, max };
    s.execute(query([88, 39], [89, 40])).unwrap();
    assert!(state(&mut s) == before);
    for cmd in [
        query([0, 1], [0, 0]),
        query([1, 0], [0, 0]),
        query([-193, 0], [0, 0]),
        query([0, -193], [0, 0]),
        query([0, 0], [193, 0]),
        query([0, 0], [0, 193]),
        query([i32::MIN; 2], [i32::MAX; 2]),
    ] {
        s.execute(cmd).unwrap_err();
        assert!(state(&mut s) == before);
    }
}

fn generated(workers: u32) -> [Value; 3] {
    let west = include_str!("../../scenes/forest.jsonl").trim();
    let east = json!({"op":"generate","recipe":{"landscape":"town","seed":18,
        "homes":4,"trees":0,"rocks":0}});
    let mut river = parse(include_str!("../../scenes/long-river.jsonl"));
    river["recipe"]["side"] = json!(384);
    river["recipe"]["forest"] = json!(true);
    let child = process(workers).spawn().unwrap();
    let replies = run(child, &format!("{west}\n{east}\n{river}\n"), true);
    replies.try_into().unwrap()
}

fn compose([west, east, river]: &[Value; 3]) -> Value {
    let mut map = json!({"op":"map","plan":{
        "environment":{"minute":1020},
        "relief":river["plan"]["relief"],"hydrology":river["plan"]["hydrology"],
        "sites":{"lodge":{"center":[364,-2150],"size":[5,5],"door":"east","door_angle":90}},
        "roads":{"approach":[[370,-2150],[370,40],[359,40]],
                 "cross":{"level":"ground","points":[[370,40],[401,40]]}},
        "spans":{"ridge":{"center":[380,40],"size":[16,12],"height":5,
                 "clear_height":3.25,"opening_width":5,"orientation":"north_south"}}
    }});
    let plan = &mut map["plan"];
    // Both first markets meet z=40. Keep the buildings outside the relief bands.
    for (town, prefix, dx, dz) in [(west, "", 280., 90.25), (east, "e-", 480., 91.25)] {
        let shift = |p: &Value| json!([p[0].as_f64().unwrap() + dx, p[1].as_f64().unwrap() + dz]);
        for (id, site) in town["plan"]["sites"].as_object().unwrap() {
            let verge = id
                .strip_prefix("tree")
                .is_some_and(|n| n.parse::<u32>().unwrap() <= 60);
            if site.get("prop").is_none() || verge {
                let mut moved = site.clone();
                moved["center"] = shift(&site["center"]);
                plan["sites"][format!("{prefix}{id}")] = moved;
            }
        }
        for (id, road) in town["plan"]["roads"].as_object().unwrap() {
            plan["roads"][format!("{prefix}{id}")] =
                Value::Array(road.as_array().unwrap().iter().map(shift).collect());
        }
    }
    let trees = west["plan"]["sites"].as_object().unwrap();
    for i in 1..=80 {
        plan["sites"][format!("r-tree{i}")] = river["plan"]["sites"][format!("tree{i}")].clone();
    }
    // Cycle the entire west stand in ID order, not numeric tree order.
    let crowns = trees.values().filter(|s| s["high_crown"] == true);
    for (i, tree) in (0..388).zip(crowns.cycle()) {
        let mut tree = tree.clone();
        let side = if i % 2 == 0 { 1 } else { -1 };
        tree["center"] = json!([370 + side * (5 + i % 3), -2140 + i / 2 * 11 + i % 2 * 4]);
        plan["sites"][format!("avenue{i}")] = tree;
    }
    map
}

fn check_plan(rebuilt: &str) {
    let matched = rebuilt
        .bytes()
        .zip(PLAN.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    assert!(
        rebuilt == PLAN,
        "readiness plan differs from the three seeds at byte {matched}"
    );
}

#[test]
fn three_seeds_reproduce_the_saved_plan_and_pin_siting_limits() {
    let towns = generated(1);
    let mut map = compose(&towns);
    check_plan(&format!("{map}\n"));

    let mut s = Session::default();
    let mut refuse = |input| {
        s.execute(serde_json::from_value(input).unwrap())
            .unwrap_err()
    };
    // Phase 3: generate drainage before fitting settlement plots.
    let mut wet = parse(include_str!("../../scenes/forest.jsonl"));
    wet["recipe"]["hydrology"] = map["plan"]["hydrology"].clone();
    assert_eq!(refuse(wet), "hydrology requires highlands");

    // Phase 3: fit roads to relief instead of translating the whole town.
    let mut original = towns[0]["plan"].clone();
    original["relief"] = map["plan"]["relief"].clone();
    original["hydrology"] = map["plan"]["hydrology"].clone();
    assert_eq!(
        refuse(json!({"op":"map","plan":original})),
        "road link-1: road would enter an ungraded relief band"
    );

    // Bridge slices 6 and 9: move the dry ridge to the flowing channel.
    map["plan"]["spans"]["ridge"]["center"] = json!([180, 40]);
    map["plan"]["roads"]
        .as_object_mut()
        .unwrap()
        .remove("cross");
    assert_eq!(
        refuse(map),
        "span ridge overlaps raised relief or its ungraded relief band"
    );
}

#[test]
fn the_baker_does_not_yet_import_the_authored_riverside() {
    // Phase 6: bind the authored plan and rebuildable regions in one scenario.
    let dir = TempDir::new("readiness-bake");
    let output = Command::new(ENGINE)
        .args(["--bake-regions", "scenes/readiness.jsonl"])
        .arg(dir.0.join("gate.sqlite"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(
        err.contains("expected one highlands generate command"),
        "{err}"
    );
}

fn scenario(dir: &TempDir, workers: u32) -> std::process::Child {
    process(workers)
        .arg("--scenario")
        .arg(&dir.0)
        .spawn()
        .unwrap()
}

fn revision(plan: &str) -> TempDir {
    let dir = TempDir::new("readiness");
    let gate = dir.0.join("gate");
    fs::create_dir(&gate).unwrap();
    fs::write(gate.join("plan.jsonl"), plan).unwrap();
    let describe = r#"{"op":"describe_scenario","revision":"gate"}"#;
    let reply = run(scenario(&dir, 1), describe, true);
    fs::write(gate.join("manifest.json"), reply[0]["manifest"].to_string()).unwrap();
    dir
}

#[test]
fn a_refused_start_cannot_restore_a_trial_after_reopen_or_edit() {
    let dir = revision(PLAN);
    let mut trace = TRACE.lines();
    let open = trace.next().unwrap();
    let mut too_many = parse(trace.next().unwrap());
    too_many["plan"]["crews"][3]["count"] = json!(16379);
    let food = include_str!("../../scenes/production.jsonl")
        .lines()
        .nth(1)
        .unwrap();
    let census = r#"{"op":"census"}"#;
    let edit = r#"{"op":"remove","id":"avenue0"}"#;
    let input = format!(
        "{open}\n{food}\n{census}\n{too_many}\n{census}\n{open}\n{census}\n{food}\n{edit}\n{census}\n{too_many}\n{census}"
    );
    let out = run(scenario(&dir, 1), &input, false);
    // Phase 5 population ceiling: six food workers plus 16,379 at the lodge.
    let limit = "supply requires 1..256 crews and requests, 1..16384 residents and up to 2816 stock entries";
    assert_eq!(out[2]["total"], 6);
    assert_eq!(out[3]["error"], limit);
    assert_eq!(out[4], out[2], "refusal must preserve a live trial");
    let absent = "start a traffic trial first";
    // Phase 6: opening a revision is not restoring a delivery slot.
    assert_eq!(out[5]["result"], "opened");
    assert_eq!(out[6]["error"], absent, "reopened revision");
    // Gate move/closure: successful edits still clear the trial.
    assert_eq!(out[7]["result"], "traffic");
    assert_eq!(out[8]["result"], "applied");
    assert_eq!(out[9]["error"], absent, "edited plan");
    assert_eq!(out[10]["error"], limit);
    assert_eq!(out[11]["error"], absent, "stale census after refused start");
}

fn number(v: &Value) -> u64 {
    v.as_u64().unwrap()
}

fn check_balance(traffic: &Value, tick: u64) {
    let board = &traffic["supply"];
    let jobs = &board["production"];
    let finished = |i: usize| number(&jobs[i]["finished"]);
    // Inputs leave the bin on start. Outputs enter only on completion.
    let started = |i: usize| finished(i) + u64::from(!jobs[i]["due"].is_null());
    let free = |good| {
        board["stock"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|bin| bin["good"] == good)
            .map(|bin| number(&bin["units"]))
            .sum::<u64>()
    };
    // One crew per good. A returning manifest's delivered count is already in stock.
    for (i, (good, initial, made, spent)) in [
        ("grain", 4, 0, 2 * started(0)),
        ("flour", 0, finished(0), started(1)),
        ("bread", 0, 2 * finished(1), 0),
        ("timber", 16378, 0, 0),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(board["requests"][i]["good"], good);
        let lane = &traffic["lanes"][i];
        let in_transit = lane.get("manifest").map_or(0, |m| {
            assert_eq!(lane["delivery"]["request"], i);
            number(&m["at_source"]) + number(&m["carried"])
        });
        assert_eq!(
            initial + made,
            free(good) + in_transit + spent,
            "{good} at {tick}"
        );
    }
    assert_eq!(2, free("fuel") + started(1), "fuel at {tick}");
}

fn check_grain(traffic: &Value, trace: &Value) {
    // At 2 m/s the leader travels 12 m: 4.75 south then 7.25 east from x=207.
    // The follower's x includes corner waits and is a recorded observation.
    // Both centres are half a body above the floor plus 4 cm of clearance.
    let y = f64::from(0.18f32) + 0.04 + 0.9;
    assert_eq!(trace["tick"], 360);
    for (id, x) in [214.25, 212.51666666666668].into_iter().enumerate() {
        let agent = &traffic["agents"][id];
        assert_eq!(agent["state"], "walking");
        assert_eq!(agent["position"], json!([x, y, 40.0]));
        let row = &trace["active"][id];
        assert_eq!(row["resident"], id);
        assert_eq!(row["stage"], "carried");
        assert_eq!(row["good"], "grain");
        assert_eq!(row["ticket"], json!({"request":0,"unit":id,"attempt":1}));
    }
}

fn check_delivery(traffic: &Value) {
    let board = &traffic["supply"];
    for (i, delivered) in [4, 2, 4, 0].into_iter().enumerate() {
        assert_eq!(board["requests"][i]["delivered"], delivered, "request {i}");
    }
    for i in [0, 1] {
        assert_eq!(board["production"][i]["finished"], 2);
    }
    let bread = board["stock"]
        .as_array()
        .unwrap()
        .iter()
        .find(|bin| bin["site"] == "store" && bin["good"] == "bread")
        .unwrap();
    assert_eq!(bread["units"], 4);
    assert_eq!(traffic["status"], "running");
    assert_eq!(
        traffic["lanes"][3]["manifest"],
        json!({"at_source":16128,"carried":250,"delivered":0})
    );
}

fn census(mut value: Value, workers: u32) -> Value {
    let fields = value.as_object_mut().unwrap();
    assert_eq!(fields.remove("worker_limit"), Some(json!(workers)));
    fields.remove("workers_last_tick").unwrap();
    fields.remove("task_workers_last_tick").unwrap();
    value
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "two full 16,384-resident replays; run in release"
)]
fn food_arrives_while_the_timber_convoy_is_still_on_the_road() {
    let replay = |workers, plan: &str| {
        let dir = revision(plan);
        transcript_from(scenario(&dir, workers), TRACE, 0)
    };
    // Replay the rebuilt bytes, not a second copy of PLAN. The opened
    // manifest then compares their source identity with the saved control.
    let (serial, fresh) = std::thread::scope(|scope| {
        let fresh = scope.spawn(|| {
            let plan = format!("{}\n", compose(&generated(4)));
            check_plan(&plan);
            replay(4, &plan)
        });
        (replay(1, PLAN), fresh.join().unwrap())
    });
    let mut lines = serial
        .split_inclusive('\n')
        .zip(fresh.split_inclusive('\n'));
    // At tick 360 the parsed 4.1 MB custody_trace sits beside one traffic reply.
    let mut read = |result: &str| {
        let (a, b) = lines.next().unwrap();
        let reply = parse(a);
        assert_eq!(reply["result"], result);
        if result == "census" {
            let counts = census(reply, 1);
            assert_eq!(counts, census(parse(b), 4));
            return counts;
        }
        if a != b {
            match reply.get("tick") {
                Some(tick) => panic!("{result} wire bytes differ at tick {tick}"),
                None => panic!("{result} reply wire bytes differ"),
            }
        }
        reply
    };
    read("opened");
    assert_eq!(read("traffic")["agents"].as_array().unwrap().len(), 16384);
    for (tick, on_road, queued, delivered) in STOPS {
        let counts = read("census");
        assert_eq!(counts["tick"], tick);
        assert_eq!(counts["total"], 16384);
        assert_eq!(counts["on_road"], on_road, "on road at {tick}");
        assert_eq!(counts["queued"], queued, "queued at {tick}");
        assert_eq!(
            counts["supply"]["delivered"], delivered,
            "delivered at {tick}"
        );
        if tick == 360 {
            read("applied");
        }
        let traffic = read("traffic");
        assert_eq!(traffic["tick"], tick);
        check_balance(&traffic, tick);
        if tick == 360 {
            check_grain(&traffic, &read("custody_trace"));
        }
        if tick == 12610 {
            check_delivery(&traffic);
        }
        if tick == 360 || tick == 12610 {
            // read compares the entire reply, including all nine sections, across processes.
            let fp = read("fingerprint");
            assert_eq!(fp["tick"], tick);
            assert_eq!(fp["sections"].as_object().unwrap().len(), 9);
        }
    }
    assert_eq!(read("snapshot")["environment"]["minute"], 1320);
    assert!(lines.next().is_none());
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "two 16,384-resident trials; run in release"
)]
fn fresh_journal_replay_keeps_active_tickets_after_the_ring_wraps() {
    fn check(session: &mut Session) {
        assert_eq!(session.world.environment.minute(), 1320);
        let query = strategy_engine::Command::CustodyTrace {
            since: None,
            limit: Some(16),
        };
        let strategy_engine::Reply::CustodyTrace(trace) = session.execute(query).unwrap() else {
            panic!("expected custody_trace");
        };
        assert_eq!(trace.tick, 360);
        assert!(trace.truncated);
        // Two grain + 16,378 timber reservations, then 12 pickups in a 4,096-row ring.
        assert_eq!(trace.oldest, 12_296);
        assert_eq!(trace.active.len(), 16_380);

        // Pickup (tick, sequence) in active roster order: grain R0/R1, then
        // timber R6..R15. The last pickup is on the survey stop itself.
        let pickups = [
            (0, 16380),
            (30, 16382),
            (0, 16381),
            (30, 16383),
            (60, 16384),
            (90, 16385),
            (120, 16386),
            (156, 16387),
            (207, 16388),
            (258, 16389),
            (309, 16390),
            (360, 16391),
        ];
        let expected = |i: usize| {
            let (resident, request, unit, good, from, source_bin, to, destination_bin) = if i < 2 {
                (i, 0, i, "grain", "store", 0, "mill", 1)
            } else {
                (i + 4, 3, i - 2, "timber", "lodge", 6, "e-store", 7)
            };
            let (tick, sequence, stage, next) = match pickups.get(i) {
                Some(&(tick, seq)) => (tick, Some(seq), "carried", "resident"),
                // Untouched reservations were issued in active roster order.
                None => (0, (i >= 12_296).then_some(i), "reserved", "source"),
            };
            json!({
                "resident":resident,"ticket":{"request":request,"unit":unit,"attempt":1},
                "good":good,"quantity":1,"source":from,"source_bin":source_bin,
                "destination":to,"destination_bin":destination_bin,
                "tick":tick,"sequence":sequence,"stage":stage,"previous":"source","next":next
            })
        };
        for (i, row) in trace.active.iter().enumerate() {
            assert_eq!(json!(row), expected(i), "active ticket {i}");
        }
        // Sequences 16,376..=16,391: four untouched reservations, then
        // grain and timber alternate at ticks 0 and 30 before timber alone.
        let page = [
            16_376, 16_377, 16_378, 16_379, 0, 2, 1, 3, 4, 5, 6, 7, 8, 9, 10, 11,
        ]
        .map(expected);
        assert_eq!(json!(trace.events), json!(page));
        // Two of four grain units and all timber are claimed. Nothing has
        // arrived, so the mill and bakery have not produced any loads.
        assert_eq!(
            json!(trace.requests),
            json!([
                {"units":4,"unclaimed":2,"delivered":0},
                {"units":2,"unclaimed":2,"delivered":0},
                {"units":4,"unclaimed":4,"delivered":0},
                {"units":16378,"unclaimed":0,"delivered":0}
            ])
        );
    }

    let mut live = Session::recording().unwrap();
    live.execute(serde_json::from_str(PLAN).unwrap()).unwrap();
    // Save the resolved map before the 22:00 order, not the world at the stop.
    let plan = serde_json::from_value(json!(live.world)).unwrap();
    for line in TRACE.lines().skip(1).take(3) {
        // supply, step_census, set_time
        live.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    check(&mut live);
    let bytes = serde_json::to_vec(live.export_journal().unwrap()).unwrap();
    drop(live);

    let mut fresh = Session::recording().unwrap();
    let journal = serde_json::from_slice(&bytes).unwrap();
    let report = fresh.prepare_restore(plan, journal).unwrap().publish();
    // First trial: initializer, step to 360, then the only order (22:00).
    assert_eq!(
        report.target,
        strategy_engine::journal::Cursor {
            epoch: 1,
            tick: 360,
            last_applied_seq: 1
        }
    );
    assert_eq!(report.checked, 3);
    check(&mut fresh);
}
