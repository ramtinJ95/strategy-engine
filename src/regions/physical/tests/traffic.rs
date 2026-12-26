use super::*;
use crate::traffic::{TrafficStatus, allocations::ALLOCATIONS};
use serde_json::Value;

mod supply;

fn flow(from: u8, to: u8) -> Value {
    json!({"from":format!("plot{from}"),"to":format!("plot{to}"),"count":1,"interval_ticks":24})
}

fn crossing(delay: u32) -> Value {
    let mut opposing = flow(3, 4);
    opposing["orders"] = json!([{"job":"wait","prepare_ticks":delay,"unit_ticks":1,"units":1}]);
    let mut shuttle = flow(1, 4);
    shuttle["trips"] = json!(2);
    json!({"op":"traffic","flows":[flow(1,2),opposing,shuttle]})
}

fn action(cmd: Value) -> Action {
    serde_json::from_value(cmd).unwrap()
}

/// Who is on a crew.
fn crew(t: &crate::traffic::Traffic) -> Vec<crate::PersonId> {
    let on = t.agents.iter().filter(|a| a.lane.is_some());
    on.filter_map(|a| a.person.clone()).collect()
}

/// Leave the meals that a crew missed out of a trace.
fn without_meals(reply: &mut Reply, crews: &[crate::PersonId]) {
    if let Reply::CustodyTrace(trace) = reply {
        let crew_set: std::collections::HashSet<&crate::PersonId> = crews.iter().collect();
        trace
            .unmet
            .retain(|m| !m.person.as_ref().is_some_and(|p| crew_set.contains(p)));
        if trace.unmet.is_empty() {
            trace.unmet_dropped = 0;
        }
    }
}

fn anonymous(reply: String, crews: &[crate::PersonId]) -> String {
    // Strip ,"person":"..." and ,"name":"..." in a single pass.
    let mut out = String::with_capacity(reply.len());
    let mut i = 0;
    while let Some(rel) = reply[i..].find(',') {
        let pos = i + rel;
        let tail = &reply[pos..];
        if let Some(key) = [",\"person\":\"", ",\"name\":\""]
            .into_iter()
            .find(|k| tail.starts_with(k))
        {
            out.push_str(&reply[i..pos]);
            let text = pos + key.len();
            let end = reply[text..].find('"').expect("a closed string");
            i = text + end + 1;
        } else {
            out.push_str(&reply[i..pos + 1]);
            i = pos + 1;
        }
    }
    out.push_str(&reply[i..]);
    let mut reply = out;
    // What the crews eat is in one only.
    let key = ",\"eaters\":[{";
    if let Some(from) = reply.find(key) {
        let to = from + reply[from..].find("}]").expect("a closed list");
        let crew_eaters: std::collections::HashSet<String> = crews
            .iter()
            .map(|p| format!("\"person\":{}", json!(p)))
            .collect();
        let all = reply[from + key.len()..to].split("},{");
        let theirs = |e: &&str| {
            const PREFIX: &str = "\"person\":\"";
            let Some(rest) = e.strip_prefix(PREFIX) else {
                return false;
            };
            let Some(end) = rest.find('"') else {
                return false;
            };
            crew_eaters.contains(&e[..PREFIX.len() + end + 1])
        };
        let own: Vec<_> = all.filter(|e| !theirs(e)).collect();
        let own = match own.is_empty() {
            true => String::new(),
            false => format!("{key}{}}}]", own.join("},{")),
        };
        reply.replace_range(from..to + 2, &own);
    }
    // Whoever is on no crew comes after the crews.
    if reply.contains(",{\"release\":") {
        let mut stripped = String::with_capacity(reply.len());
        let mut i = 0;
        while let Some(rel) = reply[i..].find(",{\"release\":") {
            let from = i + rel;
            stripped.push_str(&reply[i..from]);
            let mut deep = 0;
            let end = reply[from + 1..]
                .find(|c| {
                    deep += i32::from(c == '{') - i32::from(c == '}');
                    deep == 0
                })
                .expect("a closed row");
            i = from + 2 + end;
        }
        stripped.push_str(&reply[i..]);
        reply = stripped;
    }
    reply
}

// Compare borrowed replies in wire order, including hidden transitions on
// return legs via resident queries. Refusals must also agree byte for byte.
// Only a streamed valley has people and keeps the orders it took: who they are
// is left out, and so are the orders, whoever has no work and what the crews eat.
fn same(s: &mut Stream, r: &mut Session, cmd: Value) -> std::result::Result<(), String> {
    // A streamed valley answers these about its people, by who they are.
    if cmd["op"] == "resident" || cmd["op"] == "census" {
        let of = |t: Option<&crate::traffic::Traffic>| {
            let t = t.ok_or("start a traffic trial first")?;
            let reply = match cmd["id"].as_u64() {
                Some(id) => serde_json::to_string(&t.resident(id as usize)?),
                None => serde_json::to_string(&t.census()),
            };
            Ok::<_, String>(anonymous(reply.unwrap(), &crew(t)))
        };
        let got = of(s.cache.traffic().ok().map(|t| &*t));
        assert_eq!(got, of(r.traffic()));
        return got.map(drop);
    }
    let want = r
        .execute(serde_json::from_value(cmd.clone()).unwrap())
        .map(|v| serde_json::to_string(&v).unwrap());
    let before = s.cache.traffic().map(|t| crew(t)).unwrap_or_default();
    let got = s.execute(action(cmd)).map(|mut v| {
        if let Reply::CustodyTrace(trace) = &mut v {
            trace.orders.clear();
        }
        without_meals(&mut v, &before);
        serde_json::to_string(&v).unwrap()
    });
    // A start makes the crews.
    let crews = s.cache.traffic().map(|t| crew(t)).unwrap_or_default();
    assert_eq!(got.map(|v| anonymous(v, &crews)), want);
    want.map(drop)
}

#[test]
fn opposing_flows_match_at_every_tick_and_turn() {
    for source in [RANGE, HIGHLANDS] {
        let pkg = Package::new(source);
        let mut s = pkg.stream();
        let mut r = pkg.resident();
        for held in [false, true] {
            same(&mut s, &mut r, crossing(360)).unwrap();
            for tick in 0..=922 {
                if tick != 0 {
                    same(&mut s, &mut r, json!({"op":"step","ticks":1})).unwrap();
                }
                if held && (tick == 50 || tick == 80) {
                    let control = if tick == 50 { "hold" } else { "release" };
                    same(
                        &mut s,
                        &mut r,
                        json!({"op":"convoy","lane":2,"action":control}),
                    )
                    .unwrap();
                }
                same(&mut s, &mut r, json!({"op":"census"})).unwrap();
                for id in 0..3 {
                    same(&mut s, &mut r, json!({"op":"resident","id":id})).unwrap();
                }
                same(&mut s, &mut r, json!({"op":"lane_distance"})).unwrap_err();
                let t = s.cache.traffic().unwrap();
                assert_eq!(t.tick, tick);
                if tick == 270 {
                    assert_eq!(t.agents[0].position.unwrap().z, 0.);
                }
                if tick == 450 {
                    assert_eq!(t.census().waiting, 1);
                    assert_eq!(t.agents[1].wait_ticks, 21);
                }
                if matches!(tick, 0 | 450 | 922) {
                    // Only the test oracle has the complete plan.
                    assert_eq!(
                        t.fingerprint(&r.world),
                        r.traffic().unwrap().fingerprint(&r.world)
                    );
                }
            }
            let t = s.cache.traffic().unwrap();
            assert_eq!(t.status, TrafficStatus::Complete);
            assert_eq!(t.agents[1].arrived_at, Some(921));
            assert_eq!(t.agents[2].arrived_at, Some(if held { 593 } else { 583 }));
        }
        // Plain traffic has no supply grants. A five-tick earlier release
        // puts both walkers on the same single-file stretch head on.
        same(&mut s, &mut r, crossing(355)).unwrap();
        same(&mut s, &mut r, json!({"op":"step_census","ticks":1000})).unwrap();
        let t = s.cache.traffic().unwrap();
        assert_eq!(t.status, TrafficStatus::Stalled);
        assert_eq!(s.cache.worker.requests, 0);
    }
}

#[test]
fn profiles_are_shared_and_rejection_is_atomic() {
    let pkg = Package::new(RANGE);
    let mut plain = Stream::open(&pkg.0, false).unwrap();
    assert_eq!(
        plain.execute(action(crossing(360))).unwrap_err(),
        "traffic requires --regions --navigation"
    );
    drop(plain);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    let trial = |flows: &[Value]| json!({"op":"traffic","flows":flows});
    // The crate goes out at 0.8 m. Its empty return shares the 0.6 m
    // profile of the walker going the other way, not a third profile.
    let mut cargo = flow(1, 2);
    cargo["cargo"] = json!("crate");
    cargo["trips"] = json!(2);
    same(&mut s, &mut r, trial(&[flow(2, 1), cargo])).unwrap();
    assert_eq!(s.cache.worker.stats.forecast.profiles, 2);

    // Twelve directions on four plots plus four wider crate profiles.
    let mut flows = Vec::new();
    for a in 1..=4 {
        for b in 1..=4 {
            if a != b {
                flows.push(flow(a, b));
            }
        }
    }
    for i in 0..4 {
        let mut wide = flows[i].clone();
        wide["cargo"] = json!("crate");
        flows.push(wide);
    }
    same(&mut s, &mut r, trial(&flows)).unwrap();
    let cost = s.cache.worker.stats.forecast;
    assert_eq!(cost.profiles, 16);
    let mut shared = flow(2, 1);
    shared["trips"] = json!(2);
    flows.push(shared);
    same(&mut s, &mut r, trial(&flows)).unwrap();
    let again = s.cache.worker.stats.forecast;
    assert_eq!(
        (again.profiles, again.visits, again.contacts),
        (16, cost.visits, cost.contacts)
    );
    // Replace the accepted trial; an over-budget candidate must not
    // publish even its first (perfectly valid) lane over this one.
    same(&mut s, &mut r, crossing(360)).unwrap();
    same(&mut s, &mut r, json!({"op":"step","ticks":18})).unwrap();
    let mut oversized = flow(1, 2);
    oversized["from"] = json!("x".repeat(1 << 20));
    assert_eq!(
        s.execute(action(trial(&[oversized]))).unwrap_err(),
        "traffic exceeds setup work budget"
    );
    assert_eq!(s.cache.worker.stats.forecast.visits, 0);
    for cmd in [
        json!({"op":"traffic","flows":[]}),
        json!({"op":"traffic","flows":[flow(1,2),flow(2,9)]}),
        json!({"op":"convoy","lane":0,"action":"release"}),
        json!({"op":"convoy","lane":9,"action":"hold"}),
        json!({"op":"resident","id":7}),
        json!({"op":"step_census","ticks":3601}),
    ] {
        same(&mut s, &mut r, cmd).unwrap_err();
    }
    // The missing authored-road snapshot takes precedence over "hold first".
    let refuse_avoid = |s: &mut Stream| {
        assert_eq!(
            s.execute(action(
                json!({"op":"convoy","lane":0,"action":{"avoid":"pass"}})
            ))
            .unwrap_err(),
            "avoid not supported on a streamed session yet"
        );
    };
    refuse_avoid(&mut s);
    same(
        &mut s,
        &mut r,
        json!({"op":"convoy","lane":0,"action":"hold"}),
    )
    .unwrap();
    refuse_avoid(&mut s);
    same(&mut s, &mut r, json!({"op":"step","ticks":1})).unwrap();
    assert_eq!(s.cache.traffic().unwrap().tick, 19);
}

#[test]
fn second_lane_guards_saves_until_replaced_or_cleared() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut r = pkg.resident();
    // Disjoint horizontal lanes: only the second touches plot2's row.
    let both = json!({"op":"traffic","flows":[flow(1,4),flow(2,3)]});
    let door = || Change::Door {
        id: "plot2".into(),
        angle: 90.,
    };
    let remove = || Change::Prop {
        id: "tree108".into(),
        removed: true,
    };
    let edit = || Action::Save {
        changes: vec![door()],
    };
    const REFUSED: &str = "cannot save a region used by the active walk";
    same(&mut s, &mut r, both.clone()).unwrap();
    same(&mut s, &mut r, json!({"op":"step","ticks":90})).unwrap();
    assert_eq!(
        s.execute(Action::Save {
            changes: vec![remove(), door()]
        })
        .unwrap_err(),
        REFUSED
    );
    assert_eq!(s.cache.revision, 0);
    let tree = order(json!({"points":[[-96.5,-102],[-96.5,-99]]}));
    assert!(matches!(
        predict(&mut s, &mut r, tree).unwrap().status,
        crate::MotionStatus::Blocked { .. }
    ));
    s.execute(Action::Save {
        changes: vec![remove()],
    })
    .unwrap();
    assert_eq!(s.cache.revision, 1);
    for _ in 91..=180 {
        same(&mut s, &mut r, json!({"op":"step","ticks":1})).unwrap();
        same(&mut s, &mut r, json!({"op":"lane_distance"})).unwrap();
    }
    assert_eq!(s.cache.traffic().unwrap().status, TrafficStatus::Complete);
    same(&mut s, &mut r, both.clone()).unwrap();
    assert_eq!(s.execute(edit()).unwrap_err(), REFUSED);
    same(&mut s, &mut r, json!({"op":"traffic","flows":[flow(1,4)]})).unwrap();
    s.execute(edit()).unwrap();
    same(&mut s, &mut r, json!({"op":"step","ticks":1})).unwrap();
    same(&mut s, &mut r, both.clone()).unwrap();
    assert_eq!(s.execute(edit()).unwrap_err(), REFUSED);
    same(&mut s, &mut r, json!({"op":"clear_motion"})).unwrap();
    s.execute(edit()).unwrap();
    for cmd in [json!({"op":"census"}), json!({"op":"lane_distance"})] {
        same(&mut s, &mut r, cmd).unwrap_err();
    }
    same(&mut s, &mut r, both).unwrap();
    let solo =
        json!({"op":"travel","route":{"points":[[1,2],[1,20]]},"speed":2,"width":0.6,"height":1.8});
    same(&mut s, &mut r, solo).unwrap();
    same(&mut s, &mut r, json!({"op":"step_census","ticks":1})).unwrap_err();
    same(&mut s, &mut r, json!({"op":"step","ticks":1})).unwrap();
}

#[test]
fn three_thousand_ticks_need_no_reads_or_allocations() {
    use crate::traffic::Control;

    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut shuttle = flow(1, 2);
    shuttle["trips"] = json!(4);
    s.execute(action(json!({"op":"traffic","flows":[shuttle]})))
        .unwrap();
    let before = s.cache.worker.stats.reads;
    assert!(before > 0);
    assert_eq!(s.cache.traffic().unwrap().census().worker_limit, 1);
    ALLOCATIONS.set(0);
    for tick in 1..=3000 {
        if tick == 51 || tick == 81 {
            // Hold after 50 ticks, release after 80. The clock never pauses.
            let hold = tick == 51;
            let action = if hold {
                Control::Hold
            } else {
                Control::Release
            };
            // The session keeps each order for a save. Only ticks are counted.
            let counted = ALLOCATIONS.get();
            s.execute(Action::Convoy { lane: 0, action }).unwrap();
            ALLOCATIONS.set(counted);
            let Reply::Census { trial: Some(c), .. } =
                s.execute(Action::StepCensus { ticks: 1 }).unwrap()
            else {
                unreachable!()
            };
            assert_eq!(c.tick, tick);
            assert_eq!(c.held_lanes, usize::from(hold));
            assert_eq!(c.waiting, usize::from(hold));
            continue;
        }
        let Reply::Traffic(t) = s.execute(Action::Step { ticks: 1 }).unwrap() else {
            unreachable!()
        };
        assert_eq!(t.tick, tick);
    }
    assert_eq!(s.cache.worker.stats.reads, before);
    assert_eq!(ALLOCATIONS.get(), 0);
    assert_eq!(s.cache.worker.requests, 0);
}

#[test]
fn independent_streamed_lanes_match_parallel_fingerprints() {
    let pkg = Package::new(RANGE);
    let mut s = pkg.stream();
    let mut lanes = [flow(1, 4), flow(2, 3)];
    for lane in &mut lanes {
        lane["count"] = json!(1024);
    }
    let Reply::Traffic(t) = s
        .execute(action(json!({"op":"traffic","flows":lanes})))
        .unwrap()
    else {
        unreachable!()
    };
    t.compare_schedules(&pkg.resident().world);
}

fn compare_view(s: &mut Stream, control: &mut Stream, at: Option<[f64; 2]>) {
    let mut compare = |cmd: &dyn Fn() -> Action| {
        let snapshot = |stream: &mut Stream| {
            let reply = serde_json::to_vec(&stream.execute(cmd()).unwrap()).unwrap();
            (
                reply,
                stream.cache.worker.requests,
                stream.cache.worker.pending,
                serde_json::to_vec(&stream.cache.window.upload).unwrap(),
            )
        };
        assert_eq!(snapshot(s), snapshot(control), "focus {at:?}");
    };
    if let Some(at) = at {
        compare(&|| Action::Focus { at, pins: vec![] });
        compare(&|| Action::Settle {});
    }
    compare(&|| Action::Inspect {});
}

#[test]
fn traffic_and_presentation_are_independent() {
    // The storage worker owns its file exclusively, including in the control.
    let baseline = Package::new(RANGE);
    let pkg = Package::new(RANGE);
    for mode in ["never", "parked", "following", "oscillating", "jump"] {
        let mut r = pkg.resident();
        let mut s = pkg.stream();
        let mut control = baseline.stream();
        same(&mut s, &mut r, crossing(360)).unwrap();
        let mut tick = 0;
        while tick <= 922 {
            let at = match mode {
                "parked" => Some([180., 180.]),
                "following" => r
                    .traffic()
                    .unwrap()
                    .agents
                    .iter()
                    .find_map(|a| a.position.map(|p| [p.x, p.z])),
                "oscillating" => Some([if tick % 100 == 0 { -0.001 } else { 0.001 }, 0.]),
                "jump" => Some(if tick % 100 == 0 {
                    [0., 0.]
                } else {
                    [-180., -180.]
                }),
                _ => None,
            };
            compare_view(&mut s, &mut control, at);
            if tick == 922 {
                break;
            }
            let ticks = (922 - tick).min(50);
            same(&mut s, &mut r, json!({"op":"step","ticks":ticks})).unwrap();
            tick += ticks;
        }
        if mode == "jump" {
            assert!(s.cache.evicted > 0);
        }
    }
}
