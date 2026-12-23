use super::{Stage::*, *};
use crate::{
    Command, Reply, Session, Trial,
    traffic::{Traffic, allocations::ALLOCATIONS},
};
use serde_json::json;

fn street() -> Session {
    let mut s = Session::default();
    for line in include_str!("../../../tests/dispatch/working-street.jsonl")
        .lines()
        .take(4)
    {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

fn trial(s: &mut Session) -> &mut Traffic {
    let Some(Trial::Traffic(t)) = &mut s.trial else {
        unreachable!()
    };
    t
}

// Independent pre-custody replay: request, unit, resident, dispatch,
// first placement and arrival (lane start and agent replies on 2dbd058).
const TRIPS: [(usize, u32, usize, u64, u64, u64); 10] = [
    (0, 0, 0, 0, 0, 1067),
    (0, 1, 1, 0, 30, 1119),
    (1, 0, 2, 1420, 2228, 3181),
    (0, 2, 0, 2228, 3182, 4249),
    (0, 3, 1, 2228, 3208, 4301),
    (2, 0, 4, 3662, 5256, 5993),
    (2, 1, 5, 3662, 5282, 6045),
    (1, 1, 2, 5256, 7154, 8107),
    (2, 2, 4, 10321, 10321, 11058),
    (2, 3, 5, 10321, 10351, 11110),
];

fn expected_trace(now: u64) -> serde_json::Value {
    let mut events = Vec::new();
    let mut requests =
        [4, 2, 4].map(|units| json!({"units":units,"unclaimed":units,"delivered":0}));
    for (request, unit, resident, dispatch, pickup, arrival) in TRIPS {
        let (source, destination, good) = [
            ("store", "mill", "grain"),
            ("mill", "bakery", "flour"),
            ("bakery", "store", "bread"),
        ][request];
        for (tick, stage, previous, next) in [
            (dispatch, "reserved", "source", "source"),
            (pickup, "carried", "source", "resident"),
            (arrival, "at_destination", "resident", "destination"),
            (arrival, "delivered", "destination", "destination"),
        ] {
            if tick <= now {
                events.push(json!({
                    "tick":tick,"resident":resident,"stage":stage,"previous":previous,"next":next,
                    "ticket":{"request":request,"unit":unit,"attempt":1},
                    "source":source,"source_bin":2*request,"destination":destination,
                    "destination_bin":2*request+1,"good":good,"quantity":1
                }));
            }
        }
    }
    events.sort_by_key(|e| {
        (
            e["tick"].as_u64(),
            e["stage"] != "reserved",
            e["resident"].as_u64(),
        )
    });
    let mut active = std::collections::BTreeMap::new();
    for (seq, e) in events.iter_mut().enumerate() {
        e["sequence"] = json!(seq);
        let r = &mut requests[e["ticket"]["request"].as_u64().unwrap() as usize];
        let id = e["resident"].as_u64().unwrap();
        if e["stage"] == "reserved" {
            r["unclaimed"] = json!(r["unclaimed"].as_u64().unwrap() - 1);
        }
        if e["stage"] == "delivered" {
            r["delivered"] = json!(r["delivered"].as_u64().unwrap() + 1);
            active.remove(&id);
        } else {
            active.insert(id, e.clone());
        }
    }
    json!({"result":"custody_trace","tick":now,"oldest":0,"truncated":false,
        "requests":requests,"active":active.into_values().collect::<Vec<_>>(),"events":events})
}

#[test]
fn trace_matches_street_and_leaves_every_other_reply_unchanged() {
    let (mut a, mut b) = (street(), street());
    fn send(s: &mut Session, cmd: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&s.execute(serde_json::from_value(cmd).unwrap()).unwrap()).unwrap()
    }
    let mut last = 0;
    for tick in [0, 30, 1067, 1119, 1120, 2228, 3960, 7560, 9840, 11889] {
        let step = json!({"op":"step","ticks":tick-last});
        assert_eq!(send(&mut a, step.clone()), send(&mut b, step));
        last = tick;
        let fp = json!({"op":"fingerprint"});
        let before = send(&mut a, fp.clone());
        let reply: serde_json::Value =
            serde_json::from_slice(&send(&mut a, json!({"op":"custody_trace"}))).unwrap();
        assert_eq!(send(&mut a, fp.clone()), before);
        assert_eq!(send(&mut b, fp), before);
        assert_eq!(reply, expected_trace(tick));
        for (id, r) in reply["requests"].as_array().unwrap().iter().enumerate() {
            let held: u64 = reply["active"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["ticket"]["request"] == id)
                .map(|e| e["quantity"].as_u64().unwrap())
                .sum();
            assert_eq!(
                r["units"],
                held + r["delivered"].as_u64().unwrap() + r["unclaimed"].as_u64().unwrap()
            );
        }
        if tick == 9840 {
            let add = json!({"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}});
            assert_eq!(send(&mut a, add.clone()), send(&mut b, add));
        }
    }
}

#[test]
fn street_tickets_balance_every_tick() {
    let mut expected = Vec::new();
    for (request, unit, resident, dispatch, pickup, arrival) in TRIPS {
        for (tick, stage) in [
            (dispatch, Reserved),
            (pickup, Carried),
            (arrival, AtDestination),
            (arrival, Delivered),
        ] {
            expected.push(Event {
                tick,
                resident,
                ticket: Ticket {
                    request,
                    unit,
                    attempt: 1,
                },
                stage,
            });
        }
    }
    expected.sort_by_key(|e| (e.tick, e.stage != Reserved, e.resident));

    let mut s = street();
    let mut delivered = [0; 3];
    let mut active = [None; 6];
    let mut cursor = 0;
    for tick in 0..=11889 {
        let t = s.traffic().unwrap();
        assert_eq!(t.tick, tick);
        let c = t.custody.as_ref().unwrap();
        let (oldest, wrapped, events) = c.history();
        assert_eq!((oldest, wrapped), (0, false));
        while cursor < expected.len() && expected[cursor].tick == tick {
            let e = expected[cursor];
            assert_eq!(events.get(cursor), Some(&e));
            active[e.resident] = (e.stage != Delivered).then_some(e);
            delivered[e.ticket.request] += u32::from(e.stage == Delivered);
            cursor += 1;
        }
        assert_eq!(events.len(), cursor, "unexpected transfer at {tick}");
        let board = t.supply.as_ref().unwrap();
        let mut reserved = [0; 3];
        let mut carried = [0; 3];
        assert_eq!(&*c.active, &active, "resident slots at {tick}");
        for (id, event) in active.iter().enumerate() {
            if let Some(e) = event {
                assert_eq!(e.resident, id);
                let r = e.ticket.request;
                assert_eq!(t.resident(id).unwrap().request, Some(r));
                match e.stage {
                    Reserved => reserved[r] += 1,
                    Carried => carried[r] += 1,
                    _ => panic!("settled load still active"),
                }
            }
        }
        let mut outbound = [0; 3];
        for (i, units) in [4, 2, 4].into_iter().enumerate() {
            let r = &board.requests[i];
            let m = t.lanes[i].manifest.as_ref();
            assert_eq!(
                (reserved[i], carried[i]),
                m.map_or((0, 0), |m| (m.at_source, m.carried))
            );
            outbound[i] = reserved[i] + carried[i] + delivered[i];
            assert_eq!(r.unclaimed + outbound[i], units);
            assert_eq!(r.delivered, delivered[i]);
        }
        // Initial + restock + outputs - inputs + inbound - committed outbound.
        let [grain, flour, bread] = delivered;
        let [mill, bakery] = &board.production[..] else {
            unreachable!()
        };
        let milling = mill.finished + u32::from(mill.batch.is_some());
        let baking = bakery.finished + u32::from(bakery.batch.is_some());
        let bins = [
            4 - outbound[0],
            grain - 2 * milling,
            mill.finished - outbound[1],
            flour - baking,
            2 * bakery.finished - outbound[2],
            bread,
            1 + u32::from(tick > 9840) - baking,
        ];
        assert!(
            board.stock.iter().map(|b| b.units).eq(bins),
            "bins at {tick}"
        );
        // Store grain, mill grain, bakery flour, store bread, fuel. All other bins zero.
        let pin = match tick {
            0 | 30 | 360 | 1120 => Some([2, 0, 0, 0, 1]),
            1067 => Some([2, 1, 0, 0, 1]),
            1119 => Some([2, 2, 0, 0, 1]),
            2228 => Some([0, 0, 0, 0, 1]),
            3960 => Some([0; 5]),
            7560 => Some([0, 0, 0, 2, 0]),
            9840 => Some([0, 0, 1, 2, 0]),
            11889 => Some([0, 0, 0, 4, 0]),
            _ => None,
        };
        if let Some([a, b, c, d, e]) = pin {
            assert_eq!(bins, [a, b, 0, c, 0, d, e]);
        }
        if tick == 9840 {
            s.execute(
                serde_json::from_value(
                    json!({"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}),
                )
                .unwrap(),
            )
            .unwrap();
        }
        if tick < 11889 {
            s.execute(Command::Step { ticks: 1 }).unwrap();
        }
    }
    assert_eq!(cursor, 40);
}

#[test]
fn active_tickets_follow_residents_not_request_numbers() {
    let mut s = street();
    // R0 lives at the store (request 1), R1 at the mill (request 0).
    let supply = json!({"op":"supply","plan":{
        "crews":[{"home":"store","count":1},{"home":"mill","count":1}],
        "stock":[{"site":"store","good":"grain","units":1},{"site":"mill","good":"flour","units":1}],
        "requests":[{"from":"mill","to":"bakery","good":"flour","units":1},
                    {"from":"store","to":"mill","good":"grain","units":1}]
    }});
    s.execute(serde_json::from_value(supply).unwrap()).unwrap();
    let trace = s.traffic().unwrap().custody_trace(None, None).unwrap();
    let assignments: Vec<_> = trace
        .active
        .iter()
        .map(|row| (row.event.resident, row.event.ticket.request))
        .collect();
    assert_eq!(assignments, [(0, 1), (1, 0)]);
}

#[test]
fn holes_and_rollover_preserve_active_slots_without_allocation() {
    let mut s = street();
    let crew = &mut trial(&mut s).agents;
    for a in &mut *crew {
        a.state = State::Idle;
    }
    let mut c = Custody::new(crew.len(), 2);
    c.limit = 2;
    c.events = VecDeque::with_capacity(2);
    c.reserve(0, 0, 0, &crew[..2]);
    assert!(c.events.is_empty());
    for id in [2, 4, 5] {
        crew[id].state = State::Queued;
    }
    let before = ALLOCATIONS.get();
    c.reserve(1, 1, 2, &crew[2..]);
    assert_eq!(ALLOCATIONS.get(), before);
    let (oldest, wrapped, events) = c.history();
    assert_eq!((oldest, wrapped, events.len()), (1, true, 2));
    assert_eq!((events[0].resident, events[1].resident), (4, 5));
    assert!(c.active[3].is_none());
    for (unit, id) in [2, 4, 5].into_iter().enumerate() {
        let e = c.active[id].unwrap();
        assert_eq!((e.resident, e.ticket.unit), (id, unit as u32));
    }
    trial(&mut s).custody = Some(Box::new(c));
    let page = |s: &mut Session, since, limit| {
        s.execute(Command::CustodyTrace {
            since,
            limit: Some(limit),
        })
        .map(|r| json!(r))
    };
    for (since, limit, expected) in [
        (Some(0), 1, vec![1]),
        (Some(1), 256, vec![1, 2]),
        (Some(2), 1, vec![2]),
        (Some(3), 1, vec![]), // One past the newest retained event.
        (None, 1, vec![2]),
        (Some(u64::MAX), 1, vec![]),
    ] {
        let reply = page(&mut s, since, limit).unwrap();
        assert_eq!(reply["oldest"], 1);
        assert_eq!(reply["truncated"], true);
        let sequences = |key: &str| {
            reply[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| &e["sequence"])
                .collect::<Vec<_>>()
        };
        assert_eq!(json!(sequences("active")), json!([null, 1, 2]));
        assert_eq!(json!(sequences("events")), json!(expected));
    }
    let before = s.traffic().unwrap().fingerprint(&s.world);
    for limit in [0, 257] {
        assert_eq!(
            page(&mut s, None, limit).unwrap_err(),
            "custody trace limit must be 1 to 256"
        );
        assert_eq!(s.traffic().unwrap().fingerprint(&s.world), before);
    }
}

#[test]
fn trace_is_advertised_but_requires_supply() {
    let schema = json!(Command::schema());
    let reply = &schema["$defs"]["CustodyTrace"]["properties"];
    assert_eq!(reply["result"]["type"], "string");
    assert_eq!(reply["result"]["const"], "custody_trace");
    assert_eq!(reply["events"]["items"], reply["active"]["items"]);
    let read = || serde_json::from_value(json!({"op":"custody_trace"})).unwrap();
    let error = "start a supply trial first";
    assert_eq!(Session::default().execute(read()).unwrap_err(), error);
    for (scene, trips) in [
        (include_str!("../../../scenes/walk.jsonl"), None),
        (include_str!("../../../scenes/shift.jsonl"), Some(1)),
        (include_str!("../../../scenes/shuttle.jsonl"), Some(3)),
    ] {
        let mut s = Session::default();
        for line in scene.lines() {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        assert_eq!(s.traffic().map(|t| t.lanes[0].flow.trips), trips);
        let before = json!(s.trial.as_ref().unwrap().reply());
        let fingerprint = |s: &Session| s.traffic().map(|t| t.fingerprint(&s.world));
        let hidden = fingerprint(&s);
        assert_eq!(s.execute(read()).unwrap_err(), error);
        assert_eq!(json!(s.trial.as_ref().unwrap().reply()), before);
        assert_eq!(fingerprint(&s), hidden);
    }
}

fn queued(count: u16, timber: u32, grain: u32) -> Session {
    let mut s = Session::default();
    let mut scene = include_str!("../../../scenes/supply.jsonl").lines();
    s.execute(serde_json::from_str(scene.next().unwrap()).unwrap())
        .unwrap();
    let Command::Supply { mut plan } = serde_json::from_str(scene.next().unwrap()).unwrap() else {
        unreachable!()
    };
    plan.crews[0].count = count;
    plan.crews.push(crate::traffic::Crew {
        home: "mill".into(),
        count: 1,
    });
    plan.stock[0].units = timber;
    plan.requests[0].units = timber;
    plan.stock[1].units = grain;
    plan.requests[1].units = grain;
    s.execute(Command::Supply { plan }).unwrap();
    s
}

#[test]
fn reassign_before_pickup_keeps_the_carrier_and_delivers_both_orders() {
    let mut s = queued(1, 2, 1);
    let Reply::Reassigned(order) = s
        .execute(Command::Reassign {
            resident: 1,
            request: Some(1),
        })
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(order.released.request, 0);
    let new = order.reserved.unwrap();
    let t = trial(&mut s);
    assert_eq!(t.resident(1).unwrap().to, Some("bakery"));
    let board = t.supply.as_ref().unwrap();
    assert_eq!((board.stock[0].units, board.stock[2].units), (1, 0));
    t.advance(3600).unwrap();
    t.advance(3600).unwrap();
    let trace = t.custody_trace(None, None).unwrap();
    assert!(trace.active.is_empty());
    assert!(
        trace
            .events
            .iter()
            .any(|e| e.event.stage == Delivered && e.event.ticket == new && e.event.resident == 1)
    );
    let plan = t.supply_plan().unwrap();
    assert_eq!((plan.stock[1].units, plan.stock[3].units), (2, 1));
}

#[test]
fn reassign_to_idle_releases_once_and_only_travelers_return() {
    let mut s = queued(3, 3, 0);
    let idle = Command::Reassign {
        resident: 1,
        request: None,
    };
    let Reply::Reassigned(order) = s.execute(idle.clone()).unwrap() else {
        unreachable!()
    };
    assert!(s.execute(idle).is_err());
    let t = trial(&mut s);
    let trace = t.custody_trace(None, None).unwrap();
    let row = trace.events.last().unwrap();
    assert_eq!(row.event.stage, Released);
    assert!(matches!(
        (&row.previous, &row.next),
        (Holder::Source, Holder::Source)
    ));
    assert_eq!(trace.requests[0].unclaimed, 1);
    assert_eq!(t.supply.as_ref().unwrap().stock[0].units, 1);
    t.advance(1).unwrap();
    let trace = t.custody_trace(None, None).unwrap();
    let retry = trace.active.iter().find(|r| r.event.resident == 3).unwrap();
    assert_eq!(
        retry.event.ticket,
        Ticket {
            attempt: 2,
            ..order.released
        }
    );
    t.advance(700).unwrap();
    assert!(t.resident(2).unwrap().returning);
    assert_eq!(t.agents[1].state, State::Idle);
}

#[test]
fn reassign_refuses_cargo_and_busy_crew_splits_before_releasing() {
    let mut s = queued(2, 2, 2);
    let before = s.traffic().unwrap().fingerprint(&s.world);
    assert!(
        s.execute(Command::Reassign {
            resident: 0,
            request: None
        })
        .is_err()
    );
    assert!(
        s.execute(Command::Reassign {
            resident: 1,
            request: Some(1)
        })
        .is_err()
    );
    assert_eq!(s.traffic().unwrap().fingerprint(&s.world), before);
}

#[test]
fn full_roster_retries_use_the_preallocated_ticket_slots() {
    use crate::traffic::MAX_AGENTS;

    let mut c = Custody::new(MAX_AGENTS, 2);
    // Seed returns in issue order.
    let tickets: Vec<_> = (0..MAX_AGENTS).map(|id| c.issue(id % 2)).collect();
    let before = ALLOCATIONS.get();
    c.reusable.extend_from_slice(&tickets);
    assert_eq!(c.reusable.len(), MAX_AGENTS);
    for id in [1, 0, 3, 2] {
        let original = tickets[id];
        assert_eq!(
            c.issue(original.request),
            Ticket {
                attempt: 2,
                ..original
            }
        );
    }
    assert_eq!(ALLOCATIONS.get(), before);
}

#[test]
fn fingerprint_tracks_claims_cursors_and_history() {
    use crate::fingerprint::tests::{Probe, fields};
    let s = street();
    let p = Probe::new(&s);
    fn table(t: &mut Traffic) -> &mut Custody {
        t.custody.as_mut().unwrap()
    }
    p.check(
        table,
        fields!(Custody(v) {
            active ["custody"] => v.swap(0, 1),
            issued ["custody"] => v[0] += 1,
            reusable ["custody"] => v.push(Ticket{request:0,unit:2,attempt:1}),
            limit ["custody"] => *v -= 1,
            oldest ["custody"] => *v += 1,
            events ["custody"] => v.swap(0, 1),
        }),
    );
    p.check(
        |t| &mut table(t).events[0],
        fields!(Event(v) {
            tick ["custody"] => *v += 1,
            resident ["custody"] => *v += 1,
            ticket ["custody"] => v.unit += 1,
            stage ["custody"] => *v = Carried,
        }),
    );
    p.check(
        |t| &mut table(t).active[0].as_mut().unwrap().ticket,
        fields!(Ticket(v) {
            request ["custody"] => *v += 1,
            unit ["custody"] => *v += 1,
            attempt ["custody"] => *v += 1,
        }),
    );
}

#[test]
fn fingerprint_includes_the_previous_holder_after_delivery() {
    let mut a = street();
    let mut b = street();
    for s in [&mut a, &mut b] {
        s.execute(Command::Step { ticks: 1119 }).unwrap();
    }
    // Only the recorded carriers differ. No remaining active grain.
    for e in &mut trial(&mut b).custody.as_mut().unwrap().events {
        if e.stage == Carried {
            e.resident ^= 1;
        }
    }
    let read = |s: &mut Session| {
        let Reply::Fingerprint(f) = s.execute(Command::Fingerprint {}).unwrap() else {
            unreachable!()
        };
        f
    };
    let (mut x, mut y) = (read(&mut a), read(&mut b));
    assert_ne!(x.combined, y.combined);
    assert_ne!(x.sections.remove("custody"), y.sections.remove("custody"));
    assert_eq!(x.sections, y.sections);
}

#[test]
fn simultaneous_pickups_match_on_one_and_four_workers() {
    let mut s = Session::default();
    s.execute(
        serde_json::from_str(
            include_str!("../../../scenes/ridge.jsonl")
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    s.execute(serde_json::from_value(json!({"op":"supply","plan":{
        "crews":[{"home":"west","count":1024},{"home":"north","count":1024}],
        "stock":[{"site":"west","good":"ore","units":32},{"site":"north","good":"ore","units":32}],
        "requests":[{"from":"west","to":"east","good":"ore","units":32},{"from":"north","to":"south","good":"ore","units":32}]
    }})).unwrap()).unwrap();
    let mut one = s.traffic().unwrap().clone();
    assert_eq!(one.districts.len(), 2);
    let mut four = one.clone();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    crate::traffic::space::assert_split(Some(&pool), 2, || {
        for _ in 0..60 {
            one.run_ticks(1, false).unwrap();
            pool.install(|| four.run_ticks(1, true)).unwrap();
            assert_eq!(one.workers_last_tick, 1);
            assert!((1..=4).contains(&four.workers_last_tick));
        }
    });
    let log = one.custody.as_ref().unwrap().history();
    assert!(log.2.len() >= 68);
    assert_eq!(log, four.custody.as_ref().unwrap().history());
    assert_eq!(one.fingerprint(&s.world), four.fingerprint(&s.world));
    let mut reply = |trial| {
        s.trial = Some(Trial::Traffic(trial));
        serde_json::to_vec(
            &s.execute(Command::CustodyTrace {
                since: Some(0),
                limit: Some(256),
            })
            .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(reply(one), reply(four));
}
