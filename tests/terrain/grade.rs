use super::{reject, send, stepped_forecast, trip};
use serde_json::{Value, json};
use strategy_engine::{Command, Session};

fn scene() -> [Value; 2] {
    delivery(false)
}

fn delivery(turned: bool) -> [Value; 2] {
    let scene = if turned {
        include_str!("../../scenes/turned-grade.jsonl")
    } else {
        include_str!("../../scenes/grade.jsonl")
    };
    let mut lines = scene
        .lines()
        .map(|line| serde_json::from_str(line).unwrap());
    [lines.next().unwrap(), lines.next().unwrap()]
}

#[test]
fn support_and_mixed_walks_agree_on_equal_height_owners() {
    let mut s = Session::default();
    let surface = |x| json!({"op":"surface","at":[x,0]});
    let via = |a, b| trip(json!({"via":[{"at":[a,0]},{"at":[b,0]}]}), 0.6);
    let [map, _] = scene();
    send(&mut s, map);
    for (x, level) in [(-9., "ground"), (-8., "pass"), (-7., "pass")] {
        let q = send(&mut s, surface(x));
        assert_eq!(q["elevation"], 5.);
        assert_eq!(q["level"], level);
    }
    for (a, b, level) in [(-9., -7., "pass"), (-7., -9., "ground")] {
        let end = stepped_forecast(&mut s, via(a, b), 60);
        assert_eq!(end["level"], level);
        assert_eq!(end["status"], "arrived");
    }
    reject(&mut s, via(-9., -8.), "no connection");
    reject(&mut s, surface(0.), "ambiguous");
}

#[test]
fn the_crate_changes_surface_at_each_rim_without_climbing_or_waiting() {
    for (from, to, turned) in [("west", "east", false), ("north", "south", true)] {
        let [map, mut flows] = delivery(turned);
        flows["flows"][0]["from"] = json!(from);
        flows["flows"][0]["to"] = json!(to);
        let mut traffic = Session::default();
        send(&mut traffic, map.clone());
        send(&mut traffic, flows);
        for tick in 0..720 {
            if tick == 360 {
                let agents = &traffic.traffic().unwrap().agents;
                let a = agents[0].position.unwrap();
                let b = agents[1].position.unwrap();
                assert_eq!([a.x, a.z, b.x, b.z], [0.; 4]);
                assert_eq!(a.y - b.y, 5.);
            }
            traffic.execute(Command::Step { ticks: 1 }).unwrap();
        }
        let end = send(&mut traffic, json!({"op":"step","ticks":0}));
        for agent in end["agents"].as_array().unwrap() {
            assert_eq!(agent["arrived_at"], 720);
            assert_eq!(agent["wait_ticks"], 0);
        }
        assert_eq!(end["lanes"][0]["manifest"]["delivered"], 1);
    }
}

#[test]
fn off_centre_pairs_join_only_their_own_roads() {
    let [mut map, traffic] = delivery(true);
    let p = &mut map["plan"];
    for end in ["north", "south"] {
        p["spans"]["pass"][format!("{end}_bank")]["link_x"] = json!(1);
        p["sites"][end]["center"][0] = json!(1);
    }
    for id in ["north_lane", "south_lane", "deck"] {
        for point in p["roads"][id]["points"].as_array_mut().unwrap() {
            point[0] = json!(1);
        }
    }
    let mut s = Session::default();
    send(&mut s, map);
    reject(
        &mut s,
        json!({"op":"route","from":"north","to":"east"}),
        "no road connection",
    );
    send(&mut s, traffic);
    assert_eq!(send(&mut s, json!({"op":"step","ticks":720}))["arrived"], 2);
}

#[test]
fn a_closed_link_leaves_ground_intact_but_disconnects_the_delivery() {
    let [map, traffic] = delivery(false);
    let mut s = Session::default();
    send(&mut s, map.clone());
    let mut closed = map;
    closed["plan"]["spans"]["pass"]["west_bank"]
        .as_object_mut()
        .unwrap()
        .remove("link_z");
    send(&mut s, closed);
    assert_eq!(
        send(&mut s, json!({"op":"surface","at":[-9,0]}))["elevation"],
        5.
    );
    reject(
        &mut s,
        json!({"op":"route","from":"west","to":"east"}),
        "no road connection",
    );
    reject(&mut s, traffic, "no road connection");
}
