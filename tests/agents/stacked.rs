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

#[test]
fn through_roads_reserve_only_their_own_level() {
    let mut s = Session::default();
    send(&mut s, crossing()).unwrap();
    let inspect = json!({"op":"inspect"});
    let before = send(&mut s, inspect.clone()).unwrap();
    for (edit, reason) in [
        (rock("low", "ground", 0., 0.), "ground"),
        (rock("high", "pass", 0.5, 0.), "deck"),
        (rock("low", "ground", 2.499, 0.), "ground"),
        (rock("high", "pass", 0.5, 2.499), "deck"),
    ] {
        let id = edit["id"].as_str().unwrap();
        let error = format!("site {id}: site would block the {reason} crossing of pass");
        assert_eq!(send(&mut s, edit).unwrap_err(), error);
        assert_eq!(send(&mut s, inspect.clone()).unwrap(), before);
    }

    // 1.5 m half plot + 1 m road radius. Each rock still projects
    // directly onto the OTHER crossing, but both walkers must finish.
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
    assert_eq!(end["agents"][0]["state"], "arrived");
    assert_eq!(end["agents"][1]["state"], "arrived");
}
