#[path = "working_street/scenario.rs"]
mod scenario;

use super::{engine, run};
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

#[test]
fn deliveries_stop_for_fuel_and_resume_from_the_same_stock() {
    let mut s = scene(STREET);
    // Save the planted plan before dispatch. A supply trial is not a map edit.
    let mut input = format!("{}\n", json!({"op":"map","plan":s.world}));
    let mut expected = Vec::new();
    let mut send = |s: &mut Session, cmd: Value| {
        writeln!(input, "{cmd}").unwrap();
        let reply = s.execute(serde_json::from_value(cmd).unwrap()).unwrap();
        expected.push(serde_json::to_value(reply).unwrap());
    };
    send(&mut s, orders());
    // Pin delivery ticks and stock, not individual carriers' waits.
    for (tick, status, carried, delivered, [grain, flour, fuel, bread]) in [
        (360, Running, 2, 0, [2, 0, 1, 0]),
        (3960, Running, 2, 3, [0, 0, 0, 0]),
        (7560, Running, 1, 7, [0, 0, 0, 2]),
        (9840, Shortage, 0, 8, [0, 1, 0, 2]),
        (11889, Complete, 0, 10, [0, 0, 0, 4]),
    ] {
        let ticks = if tick == 360 { 360 } else { 3600 };
        send(&mut s, json!({"op":"step","ticks":ticks}));
        let t = s.traffic().unwrap();
        let board = t.supply.as_ref().unwrap();
        let totals = t.census().supply.unwrap();
        let bins = [
            ("store", "grain", grain),
            ("mill", "grain", 0),
            ("mill", "flour", 0),
            ("bakery", "flour", flour),
            ("bakery", "fuel", fuel),
            ("bakery", "bread", 0),
            ("store", "bread", bread),
        ];
        for (site, good, units) in bins {
            let bin = board
                .stock
                .iter()
                .find(|b| b.site == site && b.good == good);
            assert_eq!(
                bin.map(|b| b.units),
                Some(units),
                "stop {tick}: {site} {good}"
            );
        }
        assert_eq!(
            board.stock.len(),
            bins.len(),
            "stop {tick}: {:?}",
            board.stock
        );
        assert_eq!(
            (t.tick, t.status, totals.carried, totals.delivered),
            (tick, status, carried, delivered),
            "stop {tick}: {:?}",
            board.stock
        );
        if tick == 360 {
            for id in [0, 1] {
                let r = t.resident(id).unwrap();
                assert!(r.carrying, "stop {tick}: resident {id}");
                assert_eq!((r.from, r.to), ("store", "mill"));
                assert_eq!(board.requests[r.request.unwrap()].demand.good, "grain");
            }
        }
        if status == Shortage {
            send(
                &mut s,
                json!({"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}),
            );
        }
    }

    // Reloading the saved tick-zero plan in a fresh process must replay identically.
    // This street is below the parallel threshold, so it doesn't test worker-count independence.
    let replies = run(engine(), &input, true);
    for (actual, original) in replies[1..].iter().zip(&expected) {
        assert_eq!(actual, original, "reloaded, tick {}", original["tick"]);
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
        assert_eq!(fp["version"], 1);
        assert_eq!(fp["sections"].as_object().unwrap().len(), 8);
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
    // SHA-256 v1 clock section: 360 (u64 LE), Running (0), 0 arrivals (u64 LE).
    assert_eq!(
        expected[0]["sections"]["clock"],
        "471ab073df7a1e136eb8bb1824dfbabe87d030d78be628801f432d8e0f903f8f"
    );
    assert_eq!(
        expected[0]["combined"],
        "ce00e1528136aaf5ad7e63715332b770ccd7e42ed50dab2c0ffe7ff83581e9a3"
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
                camera: SETTLEMENT,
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
    let mut street = scene(STREET);
    street
        .execute(serde_json::from_value(orders()).unwrap())
        .unwrap();
    street.execute(Command::StepCensus { ticks: 360 }).unwrap();
    let mut forest = scene(include_str!("../../scenes/forest.jsonl"));
    let close = Camera {
        target: centre(&street, "mill"),
        span: 36.,
        ..SETTLEMENT
    };
    let far = Camera {
        span: 204.,
        ..SETTLEMENT
    };
    let ward = Camera {
        target: centre(&forest, "mill-7"),
        target_y: 4.,
        ..SETTLEMENT
    };
    let mut sheet = vec![24; SHEET_WIDTH * SHEET_HEIGHT * 3];
    for (row, yaw) in [0., 90., 180., 270.].into_iter().enumerate() {
        for (col, view) in [close, SETTLEMENT, far, ward].into_iter().enumerate() {
            let (s, name) = if col == 3 {
                (&mut forest, format!("mill7-{yaw}"))
            } else {
                (&mut street, format!("street-{yaw}-{}", view.span))
            };
            let Reply::Capture(frame) = s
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
            thumbnail(&rgba, &mut sheet, row, col);
            fs::write(dir.join(format!("{name}.png")), bytes).unwrap();
        }
    }
    assert_eq!(street.traffic().unwrap().tick, 360);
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
