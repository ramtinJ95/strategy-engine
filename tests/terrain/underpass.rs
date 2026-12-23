use super::{reject, send, stepped_forecast, trip};
use serde_json::{Value, json};
use strategy_engine::Session;

const SCENE: &str = include_str!("../../scenes/underpass-house.jsonl");

fn scene() -> Vec<Value> {
    SCENE
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn house() -> Value {
    let mut site = scene()[0]["plan"]["sites"]["low"].clone();
    site["op"] = json!("site");
    site["id"] = json!("low");
    site
}

#[test]
fn the_loaded_round_trip_and_overhead_walker_use_separate_streets() {
    let mut s = Session::default();
    let replies: Vec<_> = scene().into_iter().map(|cmd| send(&mut s, cmd)).collect();
    let [
        _,
        view,
        door,
        closed,
        cut,
        start,
        outbound,
        store,
        turn,
        empty,
        deck,
        home,
        done,
    ] = replies.as_slice()
    else {
        unreachable!()
    };
    assert_eq!(
        view["site_supports"]["low"],
        json!({"level":"ground","elevation":0.})
    );
    assert_eq!(view["sites"]["low"]["door"], "west");
    // Parcel x=[4.5,9.5], z=[1.5,6.5]. The closer x=4.5 spur and
    // the rock at x=1.5 are on the deck; join x=0 on the ground.
    assert_eq!(
        view["paths"]["low"],
        json!({"level":"ground",
        "points":[[4.5,4.],[3.75,4.],[0.,4.]]})
    );
    let y = 1.1200000071525573; // 18 cm floor, 4 cm gap, half of 1.8 m
    assert_eq!(door["from"], json!([3., y, 4.]));
    assert_eq!(door["to"], json!([5., y, 4.]));
    assert_eq!(door["hit"], Value::Null);
    assert_eq!(door["vertical"]["site"], "low");
    assert_eq!(door["vertical"]["part"], "roof");
    assert!(closed["site"].is_null());
    assert_eq!(closed["terrain"], "span");
    assert_eq!(closed["level"], "pass");
    assert_eq!(closed["elevation"], 7.);
    assert_eq!(cut["site"], "low");
    assert_eq!(cut["level"], "ground");
    assert_eq!(cut["elevation"], 0.);

    // 5 m to the street, then 22 m north. At 2 m/s and 60 Hz
    // that is 810 ticks each way, plus one tick per turnaround.
    let load = &start["lanes"][0]["forecast"];
    assert_eq!(load["size"], json!([0.8, 1.8, 0.8]));
    assert_eq!(load["distance"], 27.);
    assert_eq!(load["tick"], 810);
    assert!(load["points"].as_array().unwrap().iter().all(|p| p[1] == y));
    assert_eq!(outbound["carrying"], true);
    assert_eq!(store["agents"][0]["arrived_at"], 810);
    assert_eq!(store["lanes"][0]["manifest"]["delivered"], 1);
    assert_eq!(turn["tick"], 811);
    assert_eq!(empty["returning"], true);
    assert_eq!(empty["carrying"], false);
    assert_eq!(empty["agent"]["position"], json!([0., y, -18.]));
    assert_eq!(home["agents"][0]["arrived_at"], 1621);
    assert_eq!(home["lanes"][0]["returning"], true);
    assert_eq!(done["status"], "complete");
    assert_eq!(done["tick"], 2432);
    assert_eq!(done["lanes"][0]["manifest"]["delivered"], 2);

    send(&mut s, json!({"op":"remove","id":"low"}));
    let flow = &scene()[5]["flows"][1];
    let alone = send(&mut s, json!({"op":"traffic","flows":[flow]}));
    assert_eq!(alone["lanes"][0]["forecast"], start["lanes"][1]["forecast"]);
    let end = send(&mut s, json!({"op":"step","ticks":960}));
    assert_eq!(end["status"], "complete");
    assert_eq!(deck["agents"][1]["arrived_at"], 960);
    assert_eq!(deck["agents"][1]["wait_ticks"], 0);
}

#[test]
fn a_closer_deck_spur_outside_the_setback_is_not_a_ground_exit() {
    let mut s = Session::default();
    let mut map = scene().remove(0);
    // Make room for the spur by removing the deck rock. From the
    // approach start x=4.5-0.75, the spur is 0.5 m away, the street 3.75.
    map["plan"]["sites"].as_object_mut().unwrap().remove("high");
    map["plan"]["roads"]["spur"]["points"] = json!([[3.25, 0], [3.25, 6]]);
    send(&mut s, map);
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["paths"]["low"],
        json!({"level":"ground","points":[[4.5,4.],[3.75,4.],[0.,4.]]})
    );
}

#[test]
fn a_boulder_beyond_the_apron_blocks_the_saved_approach_until_removed() {
    let mut s = Session::default();
    let cmds = scene();
    send(&mut s, cmds[0].clone());
    // The 1 m rock ends at x=2.25, short of the apron cap at x=2.5.
    send(
        &mut s,
        json!({"op":"site","id":"blocker","center":[1.75,3.75],
        "size":[1,1],"prop":"boulder","level":"ground"}),
    );
    // Forecast the original 5 m west + 22 m north line, not a new route.
    let straight = trip(
        json!({"on":{"level":"ground","points":[[5,4],[0,4],[0,-18]]}}),
        0.8,
    );
    let hit = stepped_forecast(&mut s, straight.clone(), 900);
    assert_eq!(hit["status"], "blocked");
    assert_eq!(hit["hit"]["site"], "blocker");
    assert_eq!(hit["hit"]["part"], "rock");
    assert_eq!(hit["hit"]["level"], "ground");

    // Replanning goes around the south edge at z=3.75+0.5+0.75=5:
    // one extra metre out and one back at 30 ticks/m.
    let walk = trip(json!({"between":{"from":"low","to":"store"}}), 0.8);
    let detour = stepped_forecast(&mut s, walk, 900);
    assert_eq!(detour["status"], "arrived");
    assert_eq!(detour["distance"], 29.);
    assert_eq!(detour["tick"], 870);

    send(&mut s, json!({"op":"remove","id":"blocker"}));
    let restored = stepped_forecast(&mut s, straight, 900);
    assert_eq!(restored["status"], "arrived");
    assert_eq!(restored["distance"], 27.);
    let start = send(&mut s, cmds[5].clone());
    assert_eq!(start["lanes"][0]["forecast"]["distance"], 27.);
    let end = send(&mut s, json!({"op":"step","ticks":810}));
    assert_eq!(end["agents"][0]["arrived_at"], 810);
    assert_eq!(end["lanes"][0]["manifest"]["delivered"], 1);
}

#[test]
fn roof_and_body_have_strict_independent_underside_bounds() {
    let mut s = Session::default();
    let mut map = scene().remove(0);
    // A narrow house has no chimney. The ridge beam is centred at
    // 2.75 + 1.25, with the half height of the 16 cm f32 beam.
    let low = &mut map["plan"]["sites"]["low"];
    low["size"] = json!([2.5, 5]);
    low["wall_height"] = json!(2.75);
    low["roof_rise"] = json!(1.25);
    let top = 4.0 + f64::from(0.08_f32);
    let clearance = |map: &Value, height| {
        let mut candidate = map.clone();
        candidate["plan"]["spans"]["pass"]["clear_height"] = json!(height);
        candidate
    };
    send(&mut s, clearance(&map, top.next_up()));
    reject(
        &mut s,
        clearance(&map, top),
        "site low: house must clear underside of pass",
    );

    // Lower the roof below the maximum body. The span, not the house,
    // reserves clearance for 3 m plus the 18 cm floor and 4 cm gap.
    map["plan"]["sites"]["low"]["wall_height"] = json!(2.6);
    map["plan"]["sites"]["low"]["roof_rise"] = json!(0.5);
    let limit = f64::from(0.18_f32) + 0.04 + 3.;
    for height in [limit.next_down(), limit] {
        reject(
            &mut s,
            clearance(&map, height),
            "clearance above a 3 m body",
        );
    }
    send(&mut s, clearance(&map, limit.next_up()));
    let flow = &scene()[5]["flows"][0];
    let trial = send(&mut s, json!({"op":"traffic","flows":[flow]}));
    let forecast = &trial["lanes"][0]["forecast"];
    assert_eq!(forecast["size"], json!([0.8, 1.8, 0.8]));
    assert!(
        forecast["points"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p[1].as_f64().unwrap() + 0.9 < limit)
    );
    assert_eq!(
        send(&mut s, json!({"op":"step","ticks":3600}))["status"],
        "complete"
    );
}

#[test]
fn door_aprons_and_leaf_clearance_are_not_just_the_parcel() {
    let mut s = Session::default();
    let cmds = scene();
    send(&mut s, cmds[0].clone());
    let mut low = house();
    for (side, x, z) in [
        ("west", 3., 4.),
        ("north", 7., 0.),
        ("south", 7., 8.),
        ("east", 11., 4.),
    ] {
        low["door"] = json!(side);
        send(&mut s, low.clone());
        let door = send(&mut s, cmds[2].clone());
        assert_eq!(door["from"], json!([x, 1.1200000071525573, z]));
        assert!(door["hit"].is_null());
    }
    // East opening wall at x=12. A 5 m parcel ends at 11.5;
    // the outward leaf reaches past 12. At x=8 only the apron fails.
    low["center"] = json!([9, 4]);
    reject(
        &mut s,
        low.clone(),
        "site low: house and door must clear opening walls",
    );
    low["center"] = json!([8, 4]);
    reject(&mut s, low.clone(), "site low: door apron must fit");
    // At 7.5 the 1.5 m apron plus its 0.5 m cap just touches the wall.
    low["center"] = json!([7.5, 4]);
    reject(&mut s, low.clone(), "door apron must fit");
    low["center"] = json!([7.499, 4]);
    send(&mut s, low);
}

#[test]
fn blocked_dispatch_depends_on_either_endpoint_having_an_explicit_level() {
    let mut s = Session::default();
    let mut cmds = scene();
    // A straight doorway fits, but the loaded turn west clips the leaf.
    cmds[0]["plan"]["sites"]["low"]["door"] = json!("south");
    send(&mut s, cmds[0].clone());
    let walk = trip(json!({"between":{"from":"low","to":"store"}}), 0.8);
    let blocked = stepped_forecast(&mut s, walk, 1200);
    assert_eq!(blocked["hit"]["site"], "low");
    assert_eq!(blocked["hit"]["part"], "door");
    assert_eq!(blocked["hit"]["level"], "ground");
    reject(
        &mut s,
        cmds[5].clone(),
        "route from low to store blocked by low / Door",
    );
    let reverse = json!({"op":"traffic","flows":[{"from":"store","to":"low",
        "cargo":"crate","count":1,"interval_ticks":24}]});
    reject(
        &mut s,
        reverse,
        "route from store to low blocked by low / Door",
    );

    // Move the span away but keep it in the map. A ground hit label
    // alone does not mean either house requested an explicit level.
    let plan = &mut cmds[0]["plan"];
    plan["spans"]["pass"]["center"] = json!([80, 0]);
    plan["roads"] = json!({"street": plan["roads"]["street"]});
    plan["sites"] = json!({"low":plan["sites"]["low"],"store":plan["sites"]["store"]});
    plan["sites"]["low"]
        .as_object_mut()
        .unwrap()
        .remove("level");
    send(&mut s, cmds[0].clone());
    let start = send(
        &mut s,
        json!({"op":"traffic","flows":[cmds[5]["flows"][0]]}),
    );
    assert_eq!(start["status"], "running");
    assert_eq!(start["lanes"][0]["forecast"]["hit"], blocked["hit"]);
    let end = send(&mut s, json!({"op":"step","ticks":1200}));
    assert_eq!(end["status"], "stalled");
    assert_eq!(end["agents"][0]["state"], "blocked");
}

#[test]
fn an_open_leaf_must_clear_the_reserved_ground_crossing() {
    let mut s = Session::default();
    let mut map = scene().remove(0);
    map["plan"]["sites"] = json!({});
    map["plan"]["roads"] = json!({});
    send(&mut s, map);
    let mut low = house();
    // The west plot edge at x=1 is legal, but the open leaf blocks the lane.
    low["center"] = json!([3.5, 4]);
    reject(
        &mut s,
        low.clone(),
        "site low: site would block the ground crossing of pass",
    );
    low["center"] = json!([5.5, 4]);
    send(&mut s, low);
    let walk = trip(
        json!({"on":{"level":"ground","points":[[0,-11],[0,11]]}}),
        0.8,
    );
    let end = stepped_forecast(&mut s, walk, 900);
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["tick"], 660);
}

#[test]
fn only_dry_openings_accept_ground_doors() {
    let mut s = Session::default();
    let mut map = scene().remove(0);
    map["plan"]["sites"] = json!({});
    map["plan"]["roads"] = json!({});
    send(&mut s, map.clone());
    // No road or existing site would independently veto this deck plot.
    let mut deck = house();
    deck["level"] = json!("pass");
    reject(
        &mut s,
        deck,
        "site low: doors on explicit site levels are not supported yet",
    );
    let mut implicit = house();
    implicit.as_object_mut().unwrap().remove("level");
    reject(
        &mut s,
        implicit.clone(),
        "site too close to a span edge, crossing or stairs",
    );
    implicit["center"] = json!([0, 18]);
    implicit["id"] = json!("beside");
    send(&mut s, implicit);
    send(&mut s, house());
    reject(
        &mut s,
        json!({"op":"relief","plan":{"seed":73,"side":96,"peak":14,"half_pass":10}}),
        "site low: explicit site levels do not support relief",
    );
    map["plan"]["terrace"] = json!({"edge_z":-50,"stair_x":0,"steps":6});
    send(&mut s, map);
    reject(
        &mut s,
        house(),
        "site low: explicit site levels require dry spans",
    );
}

#[test]
fn invalid_edits_preserve_the_world_and_loaded_trial() {
    let mut s = Session::default();
    let mut control = Session::default();
    let cmds = scene();
    for session in [&mut s, &mut control] {
        send(session, cmds[0].clone());
        send(session, cmds[5].clone());
        send(session, json!({"op":"step","ticks":42}));
    }
    let mut edit = house();
    edit["level"] = json!("pass");
    reject(
        &mut s,
        edit.clone(),
        "site low: doors on explicit site levels are not supported yet",
    );
    edit.as_object_mut().unwrap().remove("level");
    reject(&mut s, edit, "site would overlap a road or its setback");
    let mut tall = house();
    tall["wall_height"] = json!(5.);
    reject(&mut s, tall, "site low: house must clear underside");
    let rock = json!({"op":"site","id":"blocker","center":[2.75,4],"size":[1,1],
        "prop":"boulder","level":"ground"});
    reject(
        &mut s,
        rock.clone(),
        "site blocker: would obstruct door apron of low",
    );
    for cmd in [cmds[1].clone(), json!({"op":"step","ticks":768})] {
        assert_eq!(send(&mut s, cmd.clone()), send(&mut control, cmd));
    }

    send(&mut s, json!({"op":"remove","id":"low"}));
    send(&mut s, rock);
    reject(
        &mut s,
        house(),
        "site low: door apron obstructed by blocker",
    );
    send(&mut s, json!({"op":"remove","id":"blocker"}));
    send(&mut s, house());
    let restored = send(&mut s, cmds[1].clone());
    assert_eq!(restored, send(&mut control, cmds[1].clone()));
    send(&mut s, cmds[5].clone());
    assert_eq!(
        send(&mut s, cmds[7].clone())["lanes"][0]["manifest"]["delivered"],
        1
    );

    let plan = serde_json::to_value(&s.world).unwrap();
    send(&mut s, json!({"op":"map","plan":plan}));
    assert_eq!(send(&mut s, cmds[1].clone()), restored);
    send(
        &mut s,
        json!({"op":"road","id":"street","level":"ground","points":[[1,-16],[1,16]]}),
    );
    let edited = send(&mut s, cmds[1].clone());
    assert_eq!(
        edited["paths"]["low"],
        json!({"level":"ground",
        "points":[[4.5,4.],[3.75,4.],[1.,4.]]})
    );
}
