use super::*;

const LIVE: &str = include_str!("../../traces/live-closure.jsonl");

fn supply() -> Value {
    serde_json::from_str(LIVE.lines().next().unwrap()).unwrap()
}

fn step(ticks: u32) -> Value {
    json!({"op":"step","ticks":ticks})
}

fn at(tick: u32) -> String {
    format!("{}\n{}\n{}\n", map(), supply(), step(tick))
}

fn group(returning: bool, ids: &[usize]) -> Value {
    if ids.is_empty() {
        json!([])
    } else {
        json!([{"lane":0,"returning":returning,"ids":ids}])
    }
}

fn split(reply: &Value, closed: bool, returning: bool, rerouted: &[usize], past: &[usize]) {
    assert_eq!(
        *reply,
        json!({"result":"road_closure","id":"bridge","closed":closed,
        "rerouted":group(returning,rerouted),"past_fork":group(returning,past),"stranded":[]})
    );
}

#[test]
fn the_turn_includes_225_but_not_226_and_uses_walked_time() {
    // At 2 m/s and 60 Hz each metre costs 30 accepted ticks. The shared
    // approach from -11.5 to -4 is 7.5 m, so tick 225 is still at the fork.
    for (tick, next, old) in [
        (0, &[0, 1, 2, 3][..], &[][..]), // includes three reserved, queued units
        (225, &[0, 1, 2, 3], &[]),
        (226, &[1, 2, 3], &[0]),
    ] {
        let out = run(
            engine(),
            &format!("{}{CLOSE}\n{}\n", at(tick), step(1)),
            true,
        );
        split(&out[3], true, false, next, old);
        assert_eq!(out[4]["tick"], tick + 1);
        let leader = &out[4]["agents"][0]["position"];
        if tick == 225 {
            assert_eq!(leader[0], -4.);
            assert!(leader[2].as_f64().unwrap() < 0.);
        } else {
            assert_eq!(leader[2], 0.);
        }
    }

    let out = run(
        engine(),
        &format!(
            "{}{HOLD}\n{}\n{CLOSE}\n{}\n{RELEASE}\n{}\n",
            at(225),
            step(100),
            step(1),
            step(1)
        ),
        true,
    );
    split(&out[5], true, false, &[0, 1, 2, 3], &[]);
    assert_eq!(out[6]["lanes"][0]["held"], true);
    assert_eq!(
        out[6]["agents"][0]["position"],
        out[2]["agents"][0]["position"]
    );
    assert!(out[8]["agents"][0]["position"][2].as_f64().unwrap() < 0.);
}

#[test]
fn reopening_reindexes_walkers_after_an_extra_approach_waypoint() {
    // The bridge overlaps the approach. Reopening it inserts x = -8
    // behind the leader, without changing the shared path up to x = -4.
    let mut layout = map();
    layout["plan"]["roads"]["bridge"] = json!([[-8, 0], [4, 0]]);
    let fp = r#"{"op":"fingerprint"}"#;
    let walk = format!("{}\n{}\n{fp}\n", supply(), step(160));
    let out = run(
        engine(),
        &format!("{layout}\n{walk}{layout}\n{CLOSE}\n{walk}{OPEN}\n{fp}\n"),
        true,
    );
    split(&out[9], false, false, &[0, 1, 2, 3], &[]);
    // Compare before another step can repair the private waypoint cursor.
    let residents = |i: usize| &out[i]["sections"]["residents"];
    assert_ne!(residents(8), residents(3));
    assert_eq!(residents(10), residents(3));
}

#[test]
fn split_preserves_tickets_and_measures_both_routes_through_return() {
    let out = run(engine(), &format!("{}\n{LIVE}", map()), true);
    // Four staggered releases at 0/30/60/90. At 270 the distances are
    // 9/8/7/6 m: only 0 and 1 are beyond 7.5 m. No step on the order.
    assert_eq!(out[4]["total_um"], 30_000_000);
    split(&out[5], true, false, &[2, 3], &[0, 1]);
    assert_eq!(out[4], out[6]);
    for (i, z) in [0., 0., -6., -6.].iter().enumerate() {
        assert_eq!(out[7]["agents"][i]["position"][2], *z);
    }
    // Straight is 23 × 30 = 690 ticks; arrivals 690 and 720 bracket 700.
    assert_eq!(out[8]["tick"], 700);
    assert_eq!(out[8]["supply"]["requests"][0]["delivered"], 1);
    let active = out[9]["active"].as_array().unwrap();
    assert_eq!(active.len(), 3);
    for (unit, row) in (1..=3).zip(active) {
        assert_eq!(row["resident"], unit);
        assert_eq!(row["ticket"], json!({"request":0,"unit":unit,"attempt":1}));
        assert_eq!(row["stage"], "carried");
    }
    assert_eq!(out[10]["agents"][1]["arrived_at"], 720);
    assert_eq!(out[11]["supply"]["requests"][0]["delivered"], 4);
    assert_eq!(out[12]["lanes"][0]["returning"], true);
    forecast(&out[12]["lanes"][0]["forecast"], 35., 1050);
    assert_eq!(out[13]["status"], "complete");
    // 2 × 23 + 2 × 35 out, all four return over the ridge.
    assert_eq!(out[14]["lanes_um"], json!([[116_000_000, 140_000_000]]));
    assert_eq!(out[15]["active"], json!([]));
    assert_eq!(out[15]["requests"][0]["delivered"], 4);
    split(&out[16], false, false, &[], &[]);
}

#[test]
fn partial_credit_and_return_orders_never_reissue_a_unit() {
    // At 700 the first arrival (23 m × 30 ticks/m) is already credited.
    // The remaining direct trips finish on 720, 750 and 780. The return
    // starts at 781, so it straddles the reverse fork at 781 + 270.
    let prefix = format!("{}\n{}\n{{\"op\":\"track_distance\"}}\n", map(), supply());
    for (tick, returning, rerouted, past, expected) in [
        (
            700,
            false,
            &[][..],
            &[1, 2, 3][..],
            json!([[92_000_000, 140_000_000]]),
        ),
        (
            1051,
            true,
            &[2, 3],
            &[0, 1],
            json!([[92_000_000, 116_000_000]]),
        ),
    ] {
        let out = run(
            engine(),
            &format!(
                "{prefix}{}\n{CLOSE}\n{}\n{{\"op\":\"surface_distance\"}}\n",
                step(tick),
                step(2500)
            ),
            true,
        );
        split(&out[4], true, returning, rerouted, past);
        assert_eq!(out[5]["status"], "complete");
        assert_eq!(out[5]["supply"]["stock"][1]["units"], 4);
        assert_eq!(out[6]["lanes_um"], expected);
    }
}

#[test]
fn reopen_during_a_split_keeps_the_two_committed_paths() {
    let out = run(
        engine(),
        &format!(
            "{}\n{}\n{{\"op\":\"track_distance\"}}\n{}\n{CLOSE}\n{}\n{OPEN}\n{}\n{{\"op\":\"surface_distance\"}}\n",
            map(),
            supply(),
            step(270),
            step(20),
            step(2000)
        ),
        true,
    );
    // At 290 resident 2 has turned, 3 is still on the approach.
    split(&out[6], false, false, &[3], &[2]);
    assert_eq!(out[7]["status"], "complete");
    assert_eq!(out[8]["lanes_um"], json!([[104_000_000, 92_000_000]]));
}

#[test]
fn old_corridor_is_released_exactly_at_720() {
    // Cross only the old bridge. The second lane finishes at tick 210;
    // its corridor remains a probe for the old lane's district membership.
    let mut layout = map();
    let sites = layout["plan"]["sites"].as_object_mut().unwrap();
    sites.remove("well");
    sites.remove("store");
    sites.insert(
        "top".into(),
        json!({"center":[0,-3],"size":[2,2],"door":"south","door_angle":90}),
    );
    sites.insert(
        "bottom".into(),
        json!({"center":[0,5],"size":[2,2],"door":"north","door_angle":90}),
    );
    layout["plan"]["roads"]["cross"] = json!([[0, -1], [0, 3]]);
    let traffic = json!({"op":"traffic","flows":[
        {"from":"bakery","to":"mill","count":4,"interval_ticks":30,"cargo":"crate"},
        {"from":"top","to":"bottom","count":1,"interval_ticks":30}]});
    let census = r#"{"op":"census"}"#;
    let out = run(
        engine(),
        &format!(
            "{layout}\n{traffic}\n{}\n{CLOSE}\n{census}\n{}\n{census}\n{}\n{census}\n",
            step(270),
            step(449),
            step(1)
        ),
        true,
    );
    split(&out[3], true, false, &[2, 3], &[0, 1]);
    assert_eq!(out[4]["districts"], 1);
    assert_eq!(out[6]["tick"], 719);
    assert_eq!(out[6]["districts"], 1);
    assert_eq!(out[7]["agents"][1]["arrived_at"], 720);
    assert_eq!(out[8]["districts"], 2);
}

// Stranding is a domain refusal, not malformed input. Only its reply is
// inserted: compare untouched bytes including holds, yields, tickets, the
// next tick, and the nine fingerprint sections on both sides of that tick.
fn stranded(start: &str, cmd: &str, was_closed: bool) -> Value {
    let follow = format!("{{\"op\":\"census\"}}\n{READ}");
    let baseline = transcript(&format!("{start}{follow}"), 0);
    let probe = transcript(&format!("{start}{cmd}\n{follow}"), 0);
    let mut rows: Vec<_> = probe.split_inclusive('\n').collect();
    let reply: Value = serde_json::from_str(rows.remove(start.lines().count())).unwrap();
    assert_eq!(rows.concat(), baseline);
    assert_eq!(reply["result"], "road_closure");
    assert_eq!(reply["closed"], was_closed);
    assert_eq!(reply["rerouted"], json!([]));
    assert_eq!(reply["past_fork"], json!([]));
    reply["stranded"].clone()
}

fn tickets(request: usize, count: usize) -> Value {
    json!(
        (0..count)
            .map(|unit| json!({"request":request,"unit":unit,"attempt":1}))
            .collect::<Vec<_>>()
    )
}

#[test]
fn missing_route_blockage_and_held_avoid_are_atomic() {
    let mut cut = map();
    cut["plan"]["roads"]
        .as_object_mut()
        .unwrap()
        .remove("ridge");
    let mut blocked = map();
    blocked["plan"]["sites"]["mill"]["door_angle"] = json!(0);
    let no_route = "no road connection from bakery to mill";
    for (layout, tick, reason) in [
        (cut, 0, no_route),
        (blocked.clone(), 160, "road closure route is blocked"),
        (blocked, 720, "cannot migrate a physically blocked crew"),
    ] {
        let start = format!("{layout}\n{}\n{}\n", supply(), step(tick));
        let risk = stranded(&start, CLOSE, false);
        assert_eq!(
            risk,
            json!([{"lane":0,"request":0,"returning":false,"error":reason,"tickets":tickets(0,4)}])
        );
    }
    let start = format!("{}{HOLD}\n{AVOID}\n", at(160));
    let risk = stranded(&start, &CLOSE.replace("bridge", "ridge"), false);
    assert_eq!(risk[0]["error"], no_route);
    assert_eq!(risk[0]["tickets"], tickets(0, 4));
}

#[test]
fn refused_open_keeps_the_bridge_closed() {
    let mut blocked = map();
    blocked["plan"]["sites"]["mill"]["door_angle"] = json!(0);
    let start = format!("{blocked}\n{CLOSE}\n{}\n{}\n", supply(), step(1100));
    let risk = stranded(&start, OPEN, true);
    assert_eq!(
        risk,
        json!([{"lane":0,"request":0,"returning":false,
            "error":"cannot migrate a physically blocked crew","tickets":tickets(0,4)}])
    );
}

fn two_crews(from: &str, to: &str) -> Value {
    let mut order = supply();
    order["plan"]["crews"]
        .as_array_mut()
        .unwrap()
        .push(json!({"home":from,"count":1}));
    order["plan"]["stock"]
        .as_array_mut()
        .unwrap()
        .push(json!({"site":from,"good":"grain","units":1}));
    order["plan"]["requests"]
        .as_array_mut()
        .unwrap()
        .push(json!({"from":from,"to":to,"good":"grain","units":1}));
    order
}

#[test]
fn waiting_crew_gets_right_of_way_on_the_drain_tick() {
    // The second trip shares x = 1..4 only with the old bridge route.
    // The ridge rejoins at x = 4, touching but not using that segment.
    let mut layout = map();
    let sites = layout["plan"]["sites"].as_object_mut().unwrap();
    sites.remove("store");
    for (id, x) in [("a", 1), ("b", 6)] {
        sites.insert(
            id.into(),
            json!({"center":[x,5],"size":[2,2],"door":"north","door_angle":90}),
        );
    }
    layout["plan"]["roads"]["bridge"] = json!([[-4, 0], [1, 0]]);
    layout["plan"]["roads"]["link"] = json!([[1, 3], [1, 0], [4, 0], [4, 3], [6, 3]]);
    let out = run(
        engine(),
        &format!(
            "{layout}\n{}\n{}\n{CLOSE}\n{}\n{}\n{}\n",
            two_crews("a", "b"),
            step(270),
            step(449),
            step(1),
            step(1)
        ),
        true,
    );
    split(&out[3], true, false, &[2, 3], &[0, 1]);
    assert_eq!(out[4]["tick"], 719);
    assert_eq!(out[4]["lanes"][1]["yield_to"], 0);
    assert_eq!(out[5]["agents"][1]["arrived_at"], 720);
    assert_eq!(out[5]["lanes"][1]["yield_to"], Value::Null);
    assert_eq!(out[6]["agents"][4]["state"], "walking");
}

#[test]
fn conflicting_grants_preserve_both_reservations() {
    let mut layout = map();
    let sites = layout["plan"]["sites"].as_object_mut().unwrap();
    sites.remove("oak");
    sites.remove("fir");
    sites.insert(
        "north".into(),
        json!({"center":[-9,-6],"size":[2,2],"door":"east","door_angle":90}),
    );
    sites.insert(
        "south".into(),
        json!({"center":[9,-6],"size":[2,2],"door":"west","door_angle":90}),
    );
    layout["plan"]["roads"]["nw"] = json!([[-7, -6], [-4, -6]]);
    layout["plan"]["roads"]["ne"] = json!([[4, -6], [7, -6]]);
    let order = two_crews("north", "south");
    let start = format!("{layout}\n{order}\n{}\n", step(160));
    let risk = stranded(&start, CLOSE, false);
    assert_eq!(
        risk,
        json!([
            {"lane":0,"request":0,"returning":false,"error":"road closure conflicts with lane 1 right of way","tickets":tickets(0,4)},
            {"lane":1,"request":1,"returning":false,"error":"road closure conflicts with lane 0 right of way","tickets":tickets(1,1)}
        ])
    );

    // At 400 all four have passed the fork. The first crew can finish
    // without borrowing the second crew's route; its return must wait.
    let out = run(
        engine(),
        &format!("{layout}\n{order}\n{}\n{CLOSE}\n{}\n", step(400), step(381)),
        true,
    );
    split(&out[3], true, false, &[], &[0, 1, 2, 3]);
    assert_eq!(out[4]["lanes"][0]["returning"], true);
    assert_eq!(out[4]["lanes"][0]["yield_to"], 1);
}

#[test]
fn returning_or_future_disconnection_cannot_strand_a_request() {
    let mut layout = map();
    layout["plan"]["roads"]
        .as_object_mut()
        .unwrap()
        .remove("ridge");
    let risk = stranded(
        &format!("{layout}\n{}\n{}\n", supply(), step(1000)),
        CLOSE,
        false,
    );
    assert_eq!(
        risk,
        json!([{"lane":0,"request":0,"returning":true,"error":"no road connection from mill to bakery","tickets":[]}])
    );

    layout["plan"]["sites"]
        .as_object_mut()
        .unwrap()
        .remove("oak");
    layout["plan"]["roads"]["side"] = json!([[-7, 0], [-7, 2], [1, 2]]);
    let mut order = supply();
    order["plan"]["crews"][0]["count"] = json!(1);
    let request = |to| json!({"from":"bakery","to":to,"good":"grain","units":1});
    order["plan"]["requests"] = json!([request("store"), request("mill")]);
    let risk = stranded(&format!("{layout}\n{order}\n{}\n", step(160)), CLOSE, false);
    assert_eq!(
        risk,
        json!([{"lane":null,"request":1,"returning":false,"error":"no road connection from bakery to mill","tickets":[]}])
    );

    // On the connected layout, turn at home, switch jobs, then reuse the
    // new mill template twice. Neither a stale template nor a stale pair
    // for the same destination may send the next load through the bridge.
    layout["plan"]["roads"]["ridge"] = map()["plan"]["roads"]["ridge"].clone();
    order["plan"]["requests"] = json!([
        request("mill"),
        request("store"),
        request("mill"),
        request("mill")
    ]);
    let out = run(
        engine(),
        &format!(
            "{layout}\n{order}\n{{\"op\":\"track_distance\"}}\n{}\n{CLOSE}\n{}\n{}\n{{\"op\":\"surface_distance\"}}\n",
            step(270),
            step(3400),
            step(3500)
        ),
        true,
    );
    assert_eq!(out[6]["status"], "complete");
    // Mill first: 23 m + 35 m. Store both ways 17.5 m, then 2 × 35 m
    // each way to and from the mill again.
    assert_eq!(out[7]["lanes_um"], json!([[110_500_000, 122_500_000]]));
}

#[test]
fn a_split_has_two_impact_rows_and_cannot_be_overwritten_by_avoid() {
    let prefix = format!("{}{CLOSE}\n{HOLD}\n", at(270));
    let query = r#"{"op":"candidate_impact","edit":{"op":"remove","id":"ridge"}}"#;
    let out = run(engine(), &format!("{prefix}{query}\n"), true);
    let lanes = out[5]["lanes"].as_array().unwrap();
    assert_eq!(lanes.len(), 2);
    for (row, ids) in lanes.iter().zip([[2, 3], [0, 1]]) {
        assert_eq!(row["lane"], 0);
        assert_eq!(row["carried"], 2);
        assert_eq!(row["on_road"]["ids"], json!(ids));
    }
    refused(&prefix, AVOID, "cannot divert a split leg", READ);
}

#[test]
fn destination_is_protected_only_while_crews_are_away() {
    // All residents are preparing until 120; this edit still ends the trial.
    let mut flow: Value = serde_json::from_str(
        include_str!("../../../scenes/diversion.jsonl")
            .lines()
            .nth(1)
            .unwrap(),
    )
    .unwrap();
    flow["flows"][0]["orders"][0]["prepare_ticks"] = json!(120);
    let edit = mill(16);
    let out = run(
        engine(),
        &format!("{}\n{flow}\n{}\n{edit}\n", map(), step(119)),
        true,
    );
    assert_eq!(out[2]["agents"][0]["state"], "queued");
    assert_eq!(out[3], json!({"result":"applied"}));
    // With both cohorts present the same move is refused, even on the last
    // tick before home. A replacement at the same centre still applies.
    let start = format!("{}{CLOSE}\n", at(270));
    let reason = "cannot move destination mill until crews are home";
    refused(&start, &edit, reason, READ);
    let last = format!("{start}{}\n", step(2065));
    refused(&last, &edit, reason, READ);
    let out = run(engine(), &format!("{last}{}\n{edit}\n", step(1)), true);
    assert_eq!(out[5]["tick"], 2336);
    assert_eq!(out[5]["lanes"][0]["arrived"], 4);
    assert_eq!(out[6], json!({"result":"applied"}));
    let out = run(engine(), &format!("{start}{}\n", mill(14)), true);
    assert_eq!(out[4], json!({"result":"applied"}));
}

#[test]
fn a_held_avoid_survives_the_same_exclusion_and_retires_at_turn() {
    let out = run(
        engine(),
        &format!(
            "{}\n{}\n{{\"op\":\"track_distance\"}}\n{}\n{HOLD}\n{AVOID}\n{CLOSE}\n{}\n{RELEASE}\n{}\n{{\"op\":\"surface_distance\"}}\n",
            map(),
            supply(),
            step(160),
            step(100),
            step(3000)
        ),
        true,
    );
    split(&out[6], true, false, &[], &[]);
    assert_eq!(out[7]["lanes"][0]["held"], true);
    assert_eq!(
        out[7]["agents"][0]["position"],
        out[3]["agents"][0]["position"]
    );
    assert_eq!(out[9]["status"], "complete");
    assert_eq!(out[10]["lanes_um"], json!([[140_000_000, 140_000_000]]));
}
