use serde_json::{Value, json};
use strategy_engine::Session;

fn send(s: &mut Session, cmd: Value) -> Result<Value, String> {
    s.execute(serde_json::from_value(cmd).unwrap())
        .map(|r| serde_json::to_value(r).unwrap())
}

fn crossing() -> Value {
    json!({"op":"map","plan":{"auto_roads":true,
        "spans":{"pass":{"center":[0,0],"size":[36,12],"height":5,"clear_height":4.5,"opening_width":10}},
        "sites":{
            "north":{"center":[0,-14],"size":[4,4],"door":"south","door_angle":90},
            "south":{"center":[0,14],"size":[4,4],"door":"north","door_angle":90},
            "west":{"center":[-12,0],"size":[4,4],"door":"east","door_angle":90},
            "east":{"center":[12,0],"size":[4,4],"door":"west","door_angle":90}
        }
    }})
}

fn rock(id: &str, level: &str, x: f64, z: f64) -> Value {
    json!({"op":"site","id":id,"center":[x,z],"size":[3,3],"prop":"boulder","level":level})
}

fn walk(s: &mut Session, route: Value) {
    send(
        s,
        json!({"op":"travel","route":route,"width":0.6,"height":1.8,"speed":2}),
    )
    .unwrap();
    let end = send(s, json!({"op":"step","ticks":600})).unwrap();
    assert_eq!(end["status"], "arrived", "{end}");
}

#[test]
fn pick_ground_rock_in_front_of_the_opening_wall() {
    let mut s = Session::default();
    send(
        &mut s,
        serde_json::from_str(
            include_str!("../../scenes/stacked-props.jsonl")
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let hit = send(
        &mut s,
        json!({
            "op":"pick","camera":{"target":[3.5,2.75],"yaw":270,"tilt":30,
            "target_y":1,"size":[400,400],"span":14},"pixel":[200,200],"cutaway":"pass"
        }),
    )
    .unwrap();
    assert_eq!(hit["site"], "low");
    assert_eq!(hit["terrain"], "span");
    assert_eq!(hit["level"], "ground");
}

#[test]
fn through_roads_reserve_only_their_own_level() {
    let mut s = Session::default();
    send(&mut s, crossing()).unwrap();
    assert!(send(&mut s, rock("low", "ground", 0., 0.)).is_err());
    assert!(send(&mut s, rock("high", "pass", 0.5, 0.)).is_err());

    send(&mut s, rock("low", "ground", 2.5, 0.)).unwrap();
    send(&mut s, rock("high", "pass", 0.5, 2.5)).unwrap();
    send(
        &mut s,
        json!({"op":"traffic","flows":[
            {"from":"north","to":"south","count":1,"interval_ticks":24},
            {"from":"west","to":"east","count":1,"interval_ticks":24}
        ]}),
    )
    .unwrap();
    let end = send(&mut s, json!({"op":"step","ticks":1200})).unwrap();
    assert_eq!(end["status"], "complete");
}

#[test]
fn road_and_rock_share_a_setback_only_on_the_same_surface() {
    for (level, other, points) in [
        ("ground", "pass", json!([[3, -8], [3, 8]])),
        ("pass", "ground", json!([[-7, 2.5], [7, 2.5]])),
    ] {
        let mut s = Session::default();
        send(&mut s, crossing()).unwrap();
        send(
            &mut s,
            json!({"op":"road","id":"lane","level":level,"points":points}),
        )
        .unwrap();
        assert!(send(&mut s, rock("rock", level, 3., 2.5)).is_err());
        send(&mut s, rock("rock", other, 3., 2.5)).unwrap();
        let map = send(&mut s, json!({"op":"inspect"})).unwrap();
        walk(&mut s, json!({"on":map["roads"]["lane"]}));
    }
}

#[test]
fn deck_door_approach_passes_directly_above_a_ground_rock() {
    let mut map = crossing();
    map["plan"]["auto_roads"] = json!(false);
    map["plan"]["spans"]["pass"]["size"] = json!([36, 24]);
    map["plan"]["sites"] =
        json!({"west":{"center":[-10,8],"size":[4,4],"door":"east","door_angle":90}});
    map["plan"]["roads"]["dock"] = json!({"level":"pass","points":[[0,7],[0,9]]});
    let mut s = Session::default();
    send(&mut s, map).unwrap();
    send(&mut s, rock("low", "ground", -3., 8.)).unwrap();
    walk(&mut s, json!({"path":"west"}));
}
