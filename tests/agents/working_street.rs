#[path = "working_street/journal.rs"]
mod journal;
#[path = "working_street/scenario.rs"]
mod scenario;

use super::{engine, run, transcript};
use serde_json::{Value, json};
use std::fmt::Write;
use strategy_engine::{
    Camera, Command, Motion, MotionStatus, Plan, Reply, Route, Session, traffic::TrafficStatus::*,
};

fn scene(source: &str) -> Session {
    let mut s = Session::default();
    for line in source.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

const STREET: &str = include_str!("../../scenes/street-verge.jsonl");

fn orders() -> Value {
    include_str!("../../scenes/production.jsonl")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|cmd| cmd["op"] == "supply")
        .unwrap()
}

fn check_store_crew(s: &mut Session, tick: u64) {
    use strategy_engine::traffic::State::*;
    let states = match tick {
        0 | 29 | 1120 => [Walking, Queued],
        30 | 360 => [Walking, Walking],
        1067 | 1118 => [Arrived, Walking],
        1119 | 2227 => [Arrived, Arrived],
        2228 => [Queued, Queued],
        // The follower's attempted step leaves X/Z gaps of 0.8563/0.5104 m
        // at equal height, inside crate clearance (0.8 + 2 × 2/60 = 0.8667 m).
        // Leg::turn_space stops it first; Grid::occupied would also stop it.
        3960 => [Walking, Waiting],
        7560 | 9840 | 11889 => [Idle, Idle],
        _ => unreachable!(),
    };
    let returning = matches!(tick, 1120 | 2227);
    for (id, state) in states.into_iter().enumerate() {
        let Reply::Resident(r) = s.execute(Command::Resident { id }).unwrap() else {
            unreachable!()
        };
        let route = if returning {
            ("mill", "store")
        } else if state == Idle {
            ("store", "store")
        } else {
            ("store", "mill")
        };
        let loaded = !returning && matches!(state, Walking | Waiting);
        assert_eq!(
            (r.tick, r.id, r.agent.state, r.carrying),
            (tick, id, state, loaded),
            "resident {id} at {tick}"
        );
        assert_eq!(
            (r.from.unwrap(), r.to.unwrap()),
            route,
            "resident {id} at {tick}"
        );
        assert_eq!(
            (r.returning, r.request),
            (returning, (state != Idle).then_some(0))
        );
    }
}

fn check_balance(s: &mut Session, t: &Value, tick: u64, restocked: u32) {
    // Each request: reserved, carried, cumulative deliveries (grain, flour, bread).
    let flows: [[u32; 3]; 3] = match tick {
        0 | 29 => [[1, 1, 0], [0; 3], [0; 3]],
        30 | 360 => [[0, 2, 0], [0; 3], [0; 3]],
        1067 | 1118 => [[0, 1, 1], [0; 3], [0; 3]],
        1119 | 1120 => [[0, 0, 2], [0; 3], [0; 3]],
        2227 => [[0, 0, 2], [1, 0, 0], [0; 3]],
        2228 => [[2, 0, 2], [0, 1, 0], [0; 3]],
        3960 => [[0, 2, 2], [0, 0, 1], [2, 0, 0]],
        7560 => [[0, 0, 4], [0, 1, 1], [0, 0, 2]],
        9840 => [[0, 0, 4], [0, 0, 2], [0, 0, 2]],
        11889 => [[0, 0, 4], [0, 0, 2], [0, 0, 4]],
        _ => unreachable!(),
    };
    let board = &t["supply"];
    let requests = board["requests"].as_array().unwrap();
    let lanes = t["lanes"].as_array().unwrap();
    assert_eq!((requests.len(), lanes.len()), (3, 3));
    let outbound = flows.map(|[r, c, d]| r + c + d);
    for (i, (good, units)) in [("grain", 4), ("flour", 2), ("bread", 4)]
        .into_iter()
        .enumerate()
    {
        let [reserved, carried, delivered] = flows[i];
        let request = &requests[i];
        assert_eq!(request["good"], good);
        assert_eq!(request["units"], units);
        assert_eq!(request["delivered"], delivered, "{good} credited at {tick}");
        assert_eq!(
            request["unclaimed"],
            units - outbound[i],
            "{good} unclaimed at {tick}"
        );
        // A returning manifest still lists its last delivery. It is not another credit.
        let this_trip = match (good, tick) {
            ("grain", 1067 | 1118) | ("flour", 3960) => 1,
            ("grain", 1119 | 1120 | 2227) | ("bread", 7560) => 2,
            _ => 0,
        };
        let lane = &lanes[i];
        if reserved + carried + this_trip == 0 {
            assert!(lane.get("manifest").is_none(), "{good} at {tick}");
        } else {
            assert_eq!(lane["delivery"]["request"], i);
            assert_eq!(
                lane["manifest"],
                json!({"at_source":reserved,"carried":carried,"delivered":this_trip}),
                "{good} at {tick}"
            );
        }
    }

    // Only the first mill batch is in progress at a stop: 1119 + 1 + 300.
    let milling = u32::from(tick == 1120);
    let milled = u32::from(tick >= 1420) + u32::from(tick >= 7560);
    let baked = u32::from(tick >= 3960) + u32::from(tick == 11889);
    let jobs = board["production"].as_array().unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0]["finished"], milled);
    assert_eq!(jobs[0]["due"], json!((tick == 1120).then_some(1120 + 300)));
    assert_eq!(jobs[1]["finished"], baked);
    assert_eq!(jobs[1]["due"], Value::Null);

    // Initial + restock + finished outputs - started inputs + inbound - outbound.
    let [grain, flour, bread] = flows.map(|[_, _, d]| d);
    let bins = [
        ("store", "grain", 4 - outbound[0]),
        ("mill", "grain", grain - 2 * (milled + milling)),
        ("mill", "flour", milled - outbound[1]),
        ("bakery", "flour", flour - baked),
        ("bakery", "fuel", 1 + restocked - baked),
        ("bakery", "bread", 2 * baked - outbound[2]),
        ("store", "bread", bread),
    ];
    let stock = board["stock"].as_array().unwrap();
    assert_eq!(stock.len(), bins.len());
    for (site, good, units) in bins {
        let bin = stock
            .iter()
            .find(|b| b["site"] == site && b["good"] == good)
            .unwrap();
        assert_eq!(bin["units"], units, "stop {tick}: {site} {good}");
    }

    let Reply::Census(census) = s.execute(Command::Census {}).unwrap() else {
        unreachable!()
    };
    assert_eq!(census.tick, tick);
    let totals = census.supply.unwrap();
    let available: u32 = bins.iter().map(|b| b.2).sum();
    let delivered = grain + flour + bread;
    let consumed = 2 * (milled + milling) + 2 * baked;
    let produced = milled + 2 * baked;
    assert_eq!(totals.available, available, "stop {tick}");
    assert_eq!(totals.reserved, flows.iter().map(|f| f[0]).sum::<u32>());
    assert_eq!(totals.carried, flows.iter().map(|f| f[1]).sum::<u32>());
    assert_eq!(totals.delivered, u64::from(delivered));
    assert_eq!(
        totals.unclaimed,
        u64::from(4 + 2 + 4 - outbound.iter().sum::<u32>())
    );
    assert_eq!(totals.processing, milling as usize);
    assert_eq!(totals.consumed, u64::from(consumed));
    assert_eq!(totals.produced, u64::from(produced));
    assert_eq!(
        available + totals.reserved + totals.carried,
        4 + 1 + restocked + produced - consumed
    );
}

#[test]
fn deliveries_stop_for_fuel_and_resume_from_the_same_stock() {
    let mut s = scene(STREET);
    // Save the planted plan before dispatch. A supply trial is not a map edit.
    let mut input = format!("{}\n", json!({"op":"map","plan":s.world}));
    let mut expected = Vec::new();
    let mut restocked = 0;
    for (tick, cmd) in delivery() {
        if cmd["op"] == "restock" {
            restocked += 1;
        }
        let status = match (tick, restocked) {
            (9840, 0) => Shortage,
            (11889, 1) => Complete,
            _ => Running,
        };
        let reply = s
            .execute(serde_json::from_value(cmd.clone()).unwrap())
            .unwrap();
        let t = serde_json::to_value(reply).unwrap();
        assert_eq!(t["tick"], tick);
        assert_eq!(t["status"], json!(status), "stop {tick}");
        check_store_crew(&mut s, tick);
        check_balance(&mut s, &t, tick, restocked);

        // Replay the original long steps on reload, without the extra stops.
        let coarse = match tick {
            360 => json!({"op":"step","ticks":360}),
            3960 => json!({"op":"step","ticks":3600}),
            0 | 7560 | 9840 | 11889 => cmd,
            _ => continue,
        };
        writeln!(input, "{coarse}").unwrap();
        expected.push(t);
    }

    // This street is below the parallel threshold, so it doesn't test worker-count independence.
    let replies = run(engine(), &input, true);
    for (actual, original) in replies[1..].iter().zip(&expected) {
        assert_eq!(actual, original, "reloaded, tick {}", original["tick"]);
    }
}

// Up to the shortage, and from the fuel to completion.
fn delivery() -> [(u64, Value); 15] {
    let step = |ticks| json!({"op":"step","ticks":ticks});
    [
        (0, orders()),
        (29, step(29)),
        (30, step(1)),
        (360, step(330)),
        (1067, step(707)),
        (1118, step(51)),
        (1119, step(1)),
        (1120, step(1)),
        (2227, step(1107)),
        (2228, step(1)),
        (3960, step(1732)),
        (7560, step(3600)),
        (9840, step(2280)),
        (
            9840,
            json!({"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}),
        ),
        (11889, step(2049)),
    ]
}

#[test]
fn rejected_commands_leave_the_delivery_unchanged() {
    let mut input: Vec<_> = STREET.lines().map(str::to_owned).collect();
    let mut probes = Vec::new();
    for (tick, cmd) in delivery() {
        input.push(cmd.to_string());
        if matches!(tick, 0 | 360 | 1119) {
            probes.push((tick, input.len()));
            input.extend(
                [
                    json!({"op":"fingerprint"}),
                    json!({"op":"step","ticks":0}),
                    json!({"op":"resident","id":0}),
                    json!({"op":"resident","id":1}),
                    json!({"op":"census"}),
                ]
                .map(|cmd| cmd.to_string()),
            );
        }
    }
    let clean = transcript(&input.join("\n"), 0);
    for (tick, line) in probes {
        let mut reject = |cmd: Value, reason: Option<&str>| {
            input.insert(line, cmd.to_string());
            let reply = transcript(&input.join("\n"), 1);
            input.remove(line);
            let mut lines: Vec<_> = reply.split_inclusive('\n').collect();
            let refused: Value = serde_json::from_str(lines.remove(line)).unwrap();
            assert_eq!(refused["result"], "error", "tick {tick}: {cmd}");
            if let Some(reason) = reason {
                assert_eq!(refused["error"], reason, "tick {tick}: {cmd}");
            }
            // Compare wire bytes from the immediate fingerprint and next step
            // through the final stock bins at tick 11889.
            for (i, expected) in clean.split_inclusive('\n').enumerate() {
                assert!(
                    lines[i] == expected,
                    "tick {tick}: {cmd} changed reply to {}",
                    input[i]
                );
            }
        };
        // The mill crew is idle; the grain crew reaches its destination at 1119.
        let lane = if tick == 1119 { 0 } else { 1 };
        for cmd in [
            json!({"op":"reassign","residents":[1,1]}),
            json!({"op":"reorder","request":0,"units":0}),
            json!({"op":"convoy","lane":lane,"action":"hold"}),
            json!({"op":"road","id":"market","points":[[0,0],[0,0]]}),
            json!({"op":"remove","id":"missing"}),
        ] {
            reject(cmd, None);
        }
        if tick == 360 {
            // Both grain carriers are walking. A repeated hold is legal.
            reject(
                json!({"op":"convoy","lane":0,"action":{"avoid":"market"}}),
                Some("hold the convoy before diverting it"),
            );
            reject(
                json!({"op":"convoy","lane":0,"action":"release"}),
                Some("convoy is not held"),
            );
            reject(
                json!({"op":"convoy","lane":3,"action":"hold"}),
                Some("unknown lane 3"),
            );
        }
    }
}

#[test]
fn fingerprint_matches_fresh_replay_and_leaves_future_steps_unchanged() {
    let mut live = scene(STREET);
    let mut control = scene(STREET);
    let mut script = format!("{}\n{}\n", json!({"op":"map","plan":live.world}), orders());
    let mut split = script.clone();
    for s in [&mut live, &mut control] {
        s.execute(serde_json::from_value(orders()).unwrap())
            .unwrap();
    }
    let mut expected = Vec::new();
    for (tick, ticks) in [
        (360, 360),
        (1067, 707),
        (1120, 53),
        (3960, 2840),
        (7560, 3600),
        (9840, 2280),
        (9840, 0),
        (11889, 2049),
    ] {
        let cmd = if ticks == 0 {
            json!({"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}})
        } else {
            json!({"op":"step","ticks":ticks})
        };
        let send = |s: &mut Session| {
            serde_json::to_vec(
                &s.execute(serde_json::from_value(cmd.clone()).unwrap())
                    .unwrap(),
            )
            .unwrap()
        };
        assert!(
            send(&mut live) == send(&mut control),
            "step bytes at {tick}"
        );
        let fp = serde_json::to_value(live.execute(Command::Fingerprint {}).unwrap()).unwrap();
        assert_eq!(fp["tick"], tick);
        assert_eq!(fp["result"], "fingerprint");
        assert_eq!(fp["version"], 2);
        assert_eq!(fp["sections"].as_object().unwrap().len(), 9);
        expected.push(fp);

        // One replay uses the same commands, the other splits every step.
        writeln!(script, "{cmd}").unwrap();
        if ticks == 0 {
            writeln!(split, "{cmd}").unwrap();
        } else {
            for n in [ticks / 2, ticks - ticks / 2] {
                writeln!(split, "{}", json!({"op":"step","ticks":n})).unwrap();
            }
        }
        for input in [&mut script, &mut split] {
            writeln!(input, "{}", json!({"op":"fingerprint"})).unwrap();
        }
    }
    for input in [script, split] {
        let actual: Vec<_> = run(engine(), &input, true)
            .into_iter()
            .filter(|r| r["result"] == "fingerprint")
            .collect();
        assert_eq!(actual, expected);
    }
    // SHA-256 v2 clock section: 360 (u64 LE), Running (0), 0 arrivals (u64 LE).
    assert_eq!(
        expected[0]["sections"]["clock"],
        "06a9b05e904ace4ebd4d20ed4a803854a867477ac7d5f14d14d8cf644a7669d2"
    );
    // Reconstruct the combined domain without the engine's section encoder.
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"strategy-engine/fingerprint\0");
    hash.update(2u32.to_le_bytes());
    let mut frame = |value: &str| {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    };
    frame("combined");
    for name in [
        "plan",
        "initializer",
        "clock",
        "residents",
        "lanes",
        "supply",
        "production",
        "work",
        "custody",
    ] {
        frame(name);
        frame(expected[0]["sections"][name].as_str().unwrap());
    }
    let mut combined = String::new();
    for byte in hash.finalize() {
        write!(combined, "{byte:02x}").unwrap();
    }
    assert_eq!(expected[0]["combined"], combined);
    assert_eq!(
        expected[0]["combined"],
        "2ce7f327c0ffff12aff5e6bbde6e81f380d28180a2b032688b985982a04f1d6f"
    );
    let (before, after) = (&expected[5], &expected[6]);
    assert_eq!(
        before["sections"]["initializer"],
        after["sections"]["initializer"]
    );
    assert_ne!(before["sections"]["supply"], after["sections"]["supply"]);
    assert_ne!(before["combined"], after["combined"]);
}

#[test]
fn fingerprint_includes_a_verge_edit_invisible_to_traffic() {
    let sample = |input: &str| {
        let mut s = scene(input);
        s.execute(serde_json::from_value(orders()).unwrap())
            .unwrap();
        let reply = serde_json::to_vec(&s.execute(Command::Step { ticks: 360 }).unwrap()).unwrap();
        let Reply::Fingerprint(f) = s.execute(Command::Fingerprint {}).unwrap() else {
            unreachable!()
        };
        (reply, f)
    };
    let (a, mut original) = sample(STREET);
    let (b, mut edited) = sample(&STREET.replace(r#""asset_seed":7"#, r#""asset_seed":9"#));
    assert!(a == b);
    assert_ne!(original.combined, edited.combined);
    assert_ne!(
        original.sections.remove("plan"),
        edited.sections.remove("plan")
    );
    assert_eq!(original.sections, edited.sections);
}

#[test]
fn forecasts_match_unopposed_travel() {
    let mut s = scene(STREET);
    let Command::Supply { plan } = serde_json::from_value(orders()).unwrap() else {
        unreachable!()
    };
    for demand in plan.requests {
        // Loaded outbound, empty on the return. The supply clock also includes
        // production, staggered departures and waits for other carriers.
        for (from, to, width) in [
            (&demand.from, &demand.to, 0.8),
            (&demand.to, &demand.from, 0.6),
        ] {
            let route = Route::Between {
                from: from.clone(),
                to: to.clone(),
            };
            let forecast = Motion::forecast(&s.world, route.clone(), 2., width, 1.8).unwrap();
            s.execute(Command::Travel {
                route,
                speed: 2.,
                width,
                height: 1.8,
            })
            .unwrap();
            let Reply::Motion(actual) = s.execute(Command::Step { ticks: 3600 }).unwrap() else {
                unreachable!()
            };
            assert!(
                matches!(forecast.status, MotionStatus::Arrived),
                "{from} -> {to}"
            );
            assert!(
                matches!(actual.status, MotionStatus::Arrived),
                "{from} -> {to}"
            );
            assert_eq!(actual.tick, forecast.tick);
            assert_eq!(actual.size, forecast.size);
            assert_eq!(actual.points, forecast.points);
            assert_eq!(actual.position, forecast.position);
        }
    }
}

const SETTLEMENT: Camera = Camera {
    target: [0., 0.],
    target_y: 3.,
    yaw: 0.,
    span: 84.,
    tilt: Some(49.),
    size: [1440, 900],
};

#[test]
fn settlement_view_picks_the_three_workplaces() {
    let mut street = scene(STREET);
    for (site, pixel) in [
        ("mill", [947., 335.]),
        ("bakery", [574., 537.]),
        ("store", [489., 335.]),
    ] {
        let Reply::Pick { site: hit, .. } = street
            .execute(Command::Pick {
                camera: SETTLEMENT.into(),
                pixel,
                cutaway: None,
            })
            .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(hit.as_deref(), Some(site), "pixel {pixel:?}");
    }
}

fn centre(s: &Session, id: &str) -> [f32; 2] {
    let plan: Plan = serde_json::from_value(serde_json::to_value(&s.world).unwrap()).unwrap();
    plan.sites[id].center.as_vec2().to_array()
}

const W: usize = SETTLEMENT.size[0] as usize / 3;
const H: usize = SETTLEMENT.size[1] as usize / 3;
const GAP: usize = 4;
const SHEET_WIDTH: usize = W * 4 + GAP * 3;
const SHEET_HEIGHT: usize = H * 4 + GAP * 3;

// Average each 3 x 3 square for the contact sheet. Keep the originals for inspection.
fn thumbnail(rgba: &[u8], sheet: &mut [u8], row: usize, col: usize) {
    let stride = W * 3 * 4;
    for (y, strip) in rgba.chunks_exact(3 * stride).enumerate() {
        for x in 0..W {
            let dst = ((row * (H + GAP) + y) * SHEET_WIDTH + col * (W + GAP) + x) * 3;
            for c in 0..3 {
                let mut sum = 0u16;
                for line in strip.chunks_exact(stride) {
                    for pixel in 3 * x..3 * x + 3 {
                        sum += u16::from(line[pixel * 4 + c]);
                    }
                }
                sheet[dst + c] = (sum / 9) as u8;
            }
        }
    }
}

/// cargo test --locked --release --test agents working_street::contact_sheet -- --ignored --nocapture
#[test]
#[ignore = "manual recognition check; requires a wgpu adapter"]
fn contact_sheet() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{fs, path::Path};

    let dir = Path::new("target/working-street");
    fs::create_dir_all(dir).unwrap();
    let (street_tiles, forest_tiles) = std::thread::scope(|s| {
        let forest_job = s.spawn(|| {
            let mut forest = scene(include_str!("../../scenes/forest.jsonl"));
            let ward = Camera {
                target: centre(&forest, "mill-7"),
                target_y: 4.,
                ..SETTLEMENT
            };
            let mut tiles = Vec::with_capacity(4);
            for (row, yaw) in [0., 90., 180., 270.].into_iter().enumerate() {
                let Reply::Capture(frame) = forest
                    .execute(Command::Capture {
                        camera: Camera { yaw, ..ward },
                        cutaway: None,
                    })
                    .unwrap()
                else {
                    unreachable!()
                };
                let bytes = STANDARD.decode(frame.png_base64).unwrap();
                let rgba = super::decode_rgba(&bytes, ward.size);
                fs::write(dir.join(format!("mill7-{yaw}.png")), bytes).unwrap();
                tiles.push((row, 3usize, rgba));
            }
            tiles
        });
        let mut street = scene(STREET);
        street
            .execute(serde_json::from_value(orders()).unwrap())
            .unwrap();
        street.execute(Command::StepCensus { ticks: 360 }).unwrap();
        let close = Camera {
            target: centre(&street, "mill"),
            span: 36.,
            ..SETTLEMENT
        };
        let far = Camera {
            span: 204.,
            ..SETTLEMENT
        };
        let mut tiles = Vec::with_capacity(12);
        for (row, yaw) in [0., 90., 180., 270.].into_iter().enumerate() {
            for (col, view) in [close, SETTLEMENT, far].into_iter().enumerate() {
                let Reply::Capture(frame) = street
                    .execute(Command::Capture {
                        camera: Camera { yaw, ..view },
                        cutaway: None,
                    })
                    .unwrap()
                else {
                    unreachable!()
                };
                let bytes = STANDARD.decode(frame.png_base64).unwrap();
                let rgba = super::decode_rgba(&bytes, view.size);
                fs::write(dir.join(format!("street-{yaw}-{}.png", view.span)), bytes).unwrap();
                tiles.push((row, col, rgba));
            }
        }
        assert_eq!(street.traffic().unwrap().tick, 360);
        (tiles, forest_job.join().unwrap())
    });
    let mut sheet = vec![24; SHEET_WIDTH * SHEET_HEIGHT * 3];
    for (row, col, rgba) in street_tiles.into_iter().chain(forest_tiles) {
        thumbnail(&rgba, &mut sheet, row, col);
    }
    let path = dir.join("contact.png");
    let mut png = png::Encoder::new(
        fs::File::create(&path).unwrap(),
        SHEET_WIDTH as u32,
        SHEET_HEIGHT as u32,
    );
    png.set_color(png::ColorType::Rgb);
    png.write_header()
        .unwrap()
        .write_image_data(&sheet)
        .unwrap();
    eprintln!(
        "{}: rows 0/90/180/270°, columns street 36/84/204 m and mill-7 84 m",
        path.display()
    );
}
