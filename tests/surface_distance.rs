use strategy_engine::{Command, Reply, Session, traffic::SurfaceDistance};

fn send(s: &mut Session, text: &str) {
    for line in text.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
}

fn read(s: &mut Session, ticks: u32) -> SurfaceDistance {
    s.execute(Command::Step { ticks }).unwrap();
    let Reply::SurfaceDistance(d) = s.execute(Command::SurfaceDistance {}).unwrap() else {
        unreachable!()
    };
    let Reply::LaneDistance(l) = s.execute(Command::LaneDistance {}).unwrap() else {
        unreachable!()
    };
    assert_eq!(l.tick, d.tick);
    assert_eq!(u128::from(l.total_um), d.total_um);
    assert_eq!(d.cells.iter().map(|c| c.um).sum::<u128>(), d.total_um);
    assert_eq!(l.lanes_um.len(), d.lanes_um.len());
    for (um, [out, back]) in l.lanes_um.iter().zip(&d.lanes_um) {
        assert_eq!(u128::from(*um), out + back);
    }
    d
}

fn cell(d: &SurfaceDistance, level: &str, xz: [i32; 2]) -> u128 {
    d.cells
        .iter()
        .find(|c| c.level == level && c.xz == xz)
        .map_or(0, |c| c.um)
}

#[test]
fn distance_schema_describes_compact_and_directed_replies() {
    let schema = serde_json::json!(Command::schema());
    let defs = &schema["$defs"];
    for (name, tag, format) in [
        ("LaneDistance", "lane_distance", "uint64"),
        ("SurfaceDistance", "surface_distance", "uint128"),
    ] {
        let reply = &defs[name];
        let discriminator = &reply["allOf"][0];
        assert_eq!(discriminator["required"], serde_json::json!(["result"]));
        assert_eq!(discriminator["properties"]["result"]["type"], "string");
        assert_eq!(discriminator["properties"]["result"]["const"], tag);
        assert_eq!(reply["properties"]["total_um"]["format"], format);
        assert_eq!(reply["properties"]["lanes_um"]["maxItems"], 256);
    }
    let surface = &defs["SurfaceDistance"]["properties"];
    assert_eq!(surface["lanes_um"]["items"]["minItems"], 2);
    assert_eq!(surface["lanes_um"]["items"]["maxItems"], 2);
    assert_eq!(surface["cells"]["items"]["$ref"], "#/$defs/CellDistance");
    let cell = &defs["CellDistance"];
    assert_eq!(cell["required"], serde_json::json!(["level", "xz", "um"]));
    assert_eq!(cell["properties"]["um"]["format"], "uint128");
}

#[test]
fn seam_and_layer_owners_are_exclusive() {
    let mut s = Session::default();
    send(&mut s, include_str!("../scenes/ridge.jsonl"));
    s.execute(Command::TrackDistance {}).unwrap();
    // Two 24 m perpendicular paths start 12 m from the origin. At 2 m/s
    // both cross x=0 or z=0 over ticks 330..390. The other axis lies on a rim.
    let before = read(&mut s, 330);
    let after = read(&mut s, 60);
    assert_eq!(before.total_um, 22_000_000);
    assert_eq!(after.lanes_um, [[13_000_000, 0]; 2]);
    assert_eq!(after.cells.len(), 26);
    for (level, west) in [("ridge", [-1, 0]), ("ground", [0, -1])] {
        for xz in [west, [0, 0]] {
            assert_eq!(
                cell(&after, level, xz) - cell(&before, level, xz),
                1_000_000
            );
        }
        assert_eq!(cell(&after, level, [-1, -1]), 0);
    }
}

#[test]
fn grade_uses_the_declared_rim_not_height_or_landing() {
    let mut s = Session::default();
    send(&mut s, include_str!("../scenes/grade.jsonl"));
    s.execute(Command::TrackDistance {}).unwrap();
    let done = read(&mut s, 720);
    // At y=5 the west and east banks are ground to the rim at ±8.
    // The deck starts there, not at either landing one metre away.
    for (bank, deck) in [(-9, -8), (8, 7)] {
        assert_eq!(cell(&done, "ground", [bank, 0]), 1_000_000);
        assert_eq!(cell(&done, "pass", [deck, 0]), 1_000_000);
    }
    assert_eq!(
        done.cells
            .iter()
            .filter(|c| c.level == "pass")
            .map(|c| c.um)
            .sum::<u128>(),
        16_000_000
    );
}

#[test]
fn shuttle_retires_each_switchback_once() {
    let mut s = Session::default();
    s.execute(Command::Map {
        plan: serde_json::from_str(include_str!("../scenes/highroad.json")).unwrap(),
    })
    .unwrap();
    send(
        &mut s,
        r#"{"op":"traffic","flows":[{"from":"bakery","to":"mill","count":1,"interval_ticks":1,"trips":2}]}
{"op":"track_distance"}"#,
    );
    // 22.5 + 10 + 22 + 10 + 22.5 = 87, not the chord between doors.
    assert_eq!(read(&mut s, 2610).lanes_um, [[87_000_000, 0]]);
    assert_eq!(read(&mut s, 1).lanes_um, [[87_000_000, 0]]);
    assert_eq!(read(&mut s, 2611).lanes_um, [[87_000_000, 87_000_000]]);
    let done = read(&mut s, 3000);
    assert_eq!(done.lanes_um, [[174_000_000, 87_000_000]]);
    assert_eq!(cell(&done, "ground", [0, 0]), 3_000_000);
}

#[test]
fn detour_keeps_prefix_and_retires_before_restoration() {
    let mut s = Session::default();
    send(
        &mut s,
        include_str!("../scenes/ridge.jsonl")
            .lines()
            .next()
            .unwrap(),
    );
    send(&mut s, include_str!("terrain/layered-roads.jsonl"));
    send(&mut s, include_str!("terrain/stair-delivery.jsonl"));
    let mut samples = Vec::new();
    for line in include_str!("terrain/distance-detour.jsonl").lines() {
        if let Reply::SurfaceDistance(d) = s.execute(serde_json::from_str(line).unwrap()).unwrap() {
            samples.push(d);
        }
    }
    let [start, held, diverted, turned, done] = samples.as_slice() else {
        unreachable!()
    };
    assert!(start.cells.is_empty());
    // Departures at 0 and 30: round 160/30 and 130/30 m independently.
    assert_eq!(held.total_um, 9_666_666);
    assert_eq!(
        serde_json::to_value(held).unwrap(),
        serde_json::to_value(diverted).unwrap()
    );
    // North to fork 19, bypass 3.5+18+10.5+4 (normal 3.75+14+3.25),
    // stairs 16 horizontal + 5 vertical and deck 5+19: 100 m vs 85 m.
    assert_eq!(turned.lanes_um[0][0], 200_000_000);
    // Two diverted outward, then one normal; all return on the normal route.
    assert_eq!(done.lanes_um, [[285_000_000, 255_000_000]]);
    // Each crossing credits 15 m from toe to top landing, 5 m of
    // risers and 24 m of deck to ridge: 6 × 44 = 264 of the 540 m.
    let sum = |level: &str| {
        done.cells
            .iter()
            .filter(|c| c.level == level)
            .map(|c| c.um)
            .sum::<u128>()
    };
    assert_eq!(sum("ridge"), 264_000_000);
    assert_eq!(sum("ground"), 276_000_000);
    // At z=20 each pass covers one metre on ground and the lowest
    // 5/28 m riser (178,571 µm from an integral-metre endpoint).
    assert_eq!(cell(done, "ground", [-7, 20]), 6_000_000);
    assert_eq!(cell(done, "ridge", [-7, 20]), 1_071_426);
    assert_eq!(cell(done, "ground", [3, 23]), 2_000_000);
    assert_eq!(cell(done, "ground", [-4, 12]), 4_000_000);
    assert_eq!(cell(done, "ground", [0, -11]), 6_000_000);
    assert_eq!(cell(done, "ridge", [0, 0]), 6_000_000);
    assert_eq!(cell(done, "ground", [0, 0]), 6_000_000);
    assert_eq!(read(&mut s, 0).total_um, 540_000_000);
}

fn fingerprint(s: &mut Session) -> strategy_engine::Fingerprint {
    let Reply::Fingerprint(f) = s.execute(Command::Fingerprint {}).unwrap() else {
        unreachable!()
    };
    f
}

#[test]
fn tracking_is_explicit_bounded_and_atomic() {
    let mut s = Session::default();
    send(&mut s, include_str!("../scenes/ridge.jsonl"));
    let off = fingerprint(&mut s);
    assert!(s.execute(Command::SurfaceDistance {}).is_err());
    s.execute(Command::TrackDistance {}).unwrap();
    let on = fingerprint(&mut s);
    assert_ne!(off.sections["lanes"], on.sections["lanes"]);
    assert!(s.execute(Command::TrackDistance {}).is_err());
    read(&mut s, 0);
    assert_eq!(on, fingerprint(&mut s));
    for line in include_str!("../scenes/diversion.jsonl").lines().take(2) {
        send(&mut s, line);
    }
    send(
        &mut s,
        r#"{"op":"convoy","lane":0,"action":"hold"}
{"op":"convoy","lane":0,"action":{"avoid":"bridge"}}"#,
    );
    let before = fingerprint(&mut s);
    assert_eq!(
        s.execute(Command::TrackDistance {}).unwrap_err(),
        "track_distance requires tick zero, before any diversion or tracking"
    );
    assert_eq!(fingerprint(&mut s), before);

    // 256 crews × 8 destinations × both directions fill the route
    // budget, not the interval budget. Diverting crew 0 adds exactly
    // one directed route; a ninth destination must refuse the whole board.
    use serde_json::json;
    let mut sites = json!({});
    for i in 0..10 {
        let (z, door) = if i < 5 { (-4, "south") } else { (4, "north") };
        sites[format!("s{i}")] =
            json!({"center":[4*(i%5-2), z],"size":[2,2],"door":door,"door_angle":90});
    }
    let roads = json!({
        "west":[[-9,0],[-7,0]], "shortcut":[[-7,0],[-1,0]], "east":[[-1,0],[9,0]],
        "bypass":[[-7,0],[-7,1],[-1,1],[-1,0]]
    });
    send(
        &mut s,
        &json!({"op":"map","plan":{"sites":sites,"roads":roads}}).to_string(),
    );
    let stock = json!([{"site":"s2","good":"ore","units":1}]);
    for n in [8, 9] {
        let requests: Vec<_> = (0..10)
            .filter(|&i| i != 2)
            .take(n)
            .map(|i| json!({"from":"s2","to":format!("s{i}"),"good":"ore","units":1}))
            .collect();
        let crews = vec![json!({"home":"s2","count":1}); 256];
        send(
            &mut s,
            &json!({"op":"supply","plan":{"crews":crews,"requests":requests,"stock":stock}})
                .to_string(),
        );
        let before = fingerprint(&mut s);
        let result = s.execute(Command::TrackDistance {});
        if n == 8 {
            result.unwrap();
            send(&mut s, r#"{"op":"convoy","lane":0,"action":"hold"}"#);
            let before = fingerprint(&mut s);
            assert_eq!(
                s.execute(Command::Convoy {
                    lane: 0,
                    action: strategy_engine::traffic::Control::Avoid("shortcut".into()),
                })
                .err()
                .as_deref(),
                Some("distance tracking exceeds 4096 directed routes")
            );
            assert_eq!(fingerprint(&mut s), before);

            let held = read(&mut s, 30);
            assert_eq!((held.tick, held.total_um), (30, 0));
            assert!(s.traffic().unwrap().resident(0).unwrap().held);
            send(&mut s, r#"{"op":"convoy","lane":0,"action":"release"}"#);
            // 225 ticks at 2 m/s: 3.5 m from s2 to the road, then 4 m
            // west along z=0. The bypass turns south at x=-1 instead.
            let resumed = read(&mut s, 225);
            let carrier = s.traffic().unwrap().resident(0).unwrap();
            assert!(!carrier.held);
            let p = carrier.agent.position.unwrap();
            assert_eq!([p.x, p.z], [-4., 0.]);
            assert_eq!(resumed.lanes_um[0], [7_500_000, 0]);
            assert_eq!(cell(&resumed, "ground", [-3, 0]), 1_000_000);
            assert_eq!(cell(&resumed, "ground", [-3, 1]), 0);
        } else {
            assert_eq!(
                result.unwrap_err(),
                "distance tracking exceeds 4096 directed routes"
            );
            assert_eq!(fingerprint(&mut s), before);
        }
    }
    let mut s = Session::default();
    send(&mut s, include_str!("../scenes/avenues.jsonl"));
    let Command::Traffic { mut flows } = serde_json::from_str(
        include_str!("../scenes/avenues.jsonl")
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap() else {
        unreachable!()
    };
    for f in &mut flows {
        f.count = 1;
        f.trips = 2;
    }
    // 256 lanes × two directions × at least 150 intervals.
    s.execute(Command::Traffic {
        flows: flows.into_iter().cycle().take(256).collect(),
    })
    .unwrap();
    let before = fingerprint(&mut s);
    assert!(
        s.execute(Command::TrackDistance {})
            .unwrap_err()
            .contains("65536")
    );
    assert_eq!(fingerprint(&mut s), before);
    s.execute(Command::Step { ticks: 1 }).unwrap();
    assert!(
        s.execute(Command::TrackDistance {})
            .unwrap_err()
            .contains("tick zero")
    );
}
