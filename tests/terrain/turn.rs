use super::{reject, send, trip};
use serde_json::{Value, json};
use strategy_engine::{Command, Session};

const TURNED: &str = include_str!("../../scenes/turned-ridge.jsonl");
const SHELF: &str = include_str!("../../scenes/terrace-rim.jsonl");

fn plain() -> Value {
    json!({"op":"map","plan":{"sites":{},"spans":{"ridge":{
        "center":[0,0],"size":[16,12],"height":5,"clear_height":3.25,
        "opening_width":5,"orientation":"north_south"}}}})
}

fn crossing(turned: bool) -> Session {
    let mut s = Session::default();
    let mut scene = if turned { TURNED } else { super::RIDGE }.lines();
    let mut map: Value = serde_json::from_str(scene.next().unwrap()).unwrap();
    if !turned {
        map["plan"]["spans"]["ridge"]
            .as_object_mut()
            .unwrap()
            .remove("stair_x");
        map["plan"]["roads"] = json!({});
        map["plan"]["auto_roads"] = json!(false);
    }
    send(&mut s, map);
    if !turned {
        for line in include_str!("layered-roads.jsonl").lines() {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
    }
    for line in scene {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

#[test]
fn turning_the_graph_preserves_both_trips_without_adding_a_junction() {
    let mut s = crossing(true);
    let mut twin = crossing(false);
    reject(
        &mut s,
        json!({"op":"route","from":"north","to":"west"}),
        "no road connection",
    );
    for tick in 0..720 {
        let agents = &s.traffic().unwrap().agents;
        let [a, b] = [0, 1].map(|i| agents[i].position.unwrap());
        assert_eq!(a.y - b.y, 5.);
        if tick == 360 {
            assert_eq!([a.x, a.z, b.x, b.z], [0.; 4]);
        }
        s.execute(Command::Step { ticks: 1 }).unwrap();
        twin.execute(Command::Step { ticks: 1 }).unwrap();
    }
    for session in [s, twin] {
        for a in &session.traffic().unwrap().agents {
            assert_eq!((a.arrived_at, a.wait_ticks), (Some(720), 0));
        }
    }
}

#[test]
fn blocked_off_centre_exit_stays_on_deck() {
    let mut s = Session::default();
    let mut map = plain();
    let span = &mut map["plan"]["spans"]["ridge"];
    span["size"] = json!([32, 16]);
    span["south_bank"] = json!({"length":16,"height":5,"link_x":2});
    map["plan"]["sites"]["hut"] =
        json!({"center":[2,21],"size":[6,6],"door":"north","door_angle":90});
    send(&mut s, map);
    let cmd = trip(json!({"points":[[2,15],[2,17]]}), 2.);
    let stop = super::stepped_forecast(&mut s, cmd, 30);
    assert_eq!(stop["status"], "blocked");
    assert_eq!(stop["level"], "ridge");
    assert_eq!(stop["hit"]["part"], "door");
}

fn automatic_shelf() -> Value {
    let mut map: Value = serde_json::from_str(SHELF.lines().next().unwrap()).unwrap();
    let plan = &mut map["plan"];
    plan["auto_roads"] = json!(true);
    plan["roads"] = json!({});
    plan["spans"]["pass"]["north_terrace_x"] = json!(-5);
    plan["sites"] = json!({
        "shelf":{"center":[-8,-13.25],"size":[5,4],"door":"south","door_angle":90},
        "south":{"center":[-12,9],"size":[5,4],"door":"north","door_angle":90}
    });
    map
}

#[test]
fn terrace_rim_auto_roads_try_the_stairs_after_a_forbidden_shortcut() {
    let mut s = Session::default();
    send(&mut s, automatic_shelf());
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"],
        json!([
            {"level":"ground","points":[[-12.,4.75],[-12.,3.]]},
            {"level":"ground","points":[[-8.,-9.],[-12.,-9.]]}
        ])
    );
    let walk = trip(json!({"between":{"from":"shelf","to":"south"}}), 0.8);
    let end = super::stepped_forecast(&mut s, walk, 900);
    assert_eq!(end["status"], "arrived");
}

#[test]
fn terrace_rim_retry_joins_the_authored_spur() {
    let mut s = Session::default();
    let mut map = automatic_shelf();
    let plan = &mut map["plan"];
    plan["sites"].as_object_mut().unwrap().remove("south");
    plan["terrace"]["stair_x"] = json!(-18);
    plan["roads"]["spur"] = json!({"level":"ground","points":[[-18,-9],[-13,-9]]});
    send(&mut s, map);
    let view = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        view["generated_roads"],
        json!([{"level":"ground","points":[[-8.,-9.],[-13.,-9.]]}])
    );
    let short = json!({"op":"road","id":"short","level":"ground","points":[[-8,-9],[-13,-9]]});
    assert_eq!(send(&mut s, short), json!({"result":"applied"}));
    assert!(s.world.snapshot().generated_roads.is_empty());
}
