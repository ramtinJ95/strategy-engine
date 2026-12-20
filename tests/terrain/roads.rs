use super::{hillside, reject, ridge, send, stepped_forecast, trip};
use serde_json::{Value, json};
use strategy_engine::Session;

fn round_trip(s: &mut Session) -> Value {
    let save = serde_json::to_string(&s.world).unwrap();
    let before = send(s, json!({"op":"inspect"}));
    let plan: Value = serde_json::from_str(&save).unwrap();
    send(s, json!({"op":"map","plan":plan}));
    assert_eq!(serde_json::to_string(&s.world).unwrap(), save);
    assert_eq!(send(s, json!({"op":"inspect"})), before);
    before
}

#[test]
fn legacy_roads_resolve_once_and_save_their_level() {
    let layered = round_trip(&mut ridge());
    for (id, level) in [("ascent", "ridge"), ("approach", "ground")] {
        assert_eq!(layered["roads"][id]["level"], level);
    }
    for (id, level) in [
        ("west", "ridge"),
        ("east", "ridge"),
        ("north", "ground"),
        ("south", "ground"),
    ] {
        assert_eq!(layered["paths"][id]["level"], level);
    }
    let generated = layered["generated_roads"].as_array().unwrap();
    assert_eq!(generated.len(), 4);
    for r in generated {
        let p = &r["points"][0];
        let outside = p[1].as_f64().unwrap().abs() > 6.;
        assert_eq!(r["level"], if outside { "ground" } else { "ridge" });
    }
    let mut plain = hillside();
    send(
        &mut plain,
        json!({"op":"road","id":"lane","level":"ground","points":[[12,2],[18,2]]}),
    );
    let flat = round_trip(&mut plain);
    assert!(flat["roads"]["lane"].is_array());
    assert!(flat["paths"]["mill"].is_array());
    assert!(
        flat["generated_roads"]
            .as_array()
            .unwrap()
            .iter()
            .all(Value::is_array)
    );
}

#[test]
fn road_and_map_reject_bad_surface_edits_atomically() {
    let mut s = ridge();
    let plan = serde_json::to_value(&s.world).unwrap();
    let before = send(&mut s, json!({"op":"step","ticks":10}));
    let mut missing = plan.clone();
    missing["roads"]["ascent"] = json!([[-5, 0], [5, 0]]);
    reject(
        &mut s,
        json!({"op":"map","plan":missing}),
        "specify a level",
    );
    for (level, points, reason) in [
        ("other", [[-5, 0], [-4, 0]], "unknown road level"),
        ("ground", [[-5, 0], [-4, 0]], "shoulder"),
        ("ground", [[5, -8], [5, 8]], "shoulder"),
        ("ground", [[-7, 9], [-7, 16]], "stairs"),
        ("ridge", [[-6, 0], [-6, 8]], "leave the deck"),
        ("ridge", [[-6, 0], [-6, 6]], "leave the deck"),
    ] {
        reject(
            &mut s,
            json!({"op":"road","id":"ascent","level":level,"points":points}),
            reason,
        );
        let mut bad = plan.clone();
        bad["roads"]["ascent"] = json!({"level":level,"points":points});
        reject(&mut s, json!({"op":"map","plan":bad}), reason);
        assert_eq!(serde_json::to_value(&s.world).unwrap(), plan);
        assert_eq!(send(&mut s, json!({"op":"step","ticks":0})), before);
    }
}

#[test]
fn ground_ribbons_can_touch_but_not_clip_shoulders_or_stairs() {
    let mut s = ridge();
    for (x, inside, z, end, reason) in [
        (1.5, 1.51, -8., 8., "shoulder"),
        (-4.75, -5., 9., 16., "stairs"),
    ] {
        let lane =
            |x: f64| json!({"op":"road","id":"lane","level":"ground","points":[[x,z],[x,end]]});
        send(&mut s, lane(x));
        let map = round_trip(&mut s);
        let clipped = lane(inside);
        reject(&mut s, clipped.clone(), reason);
        let mut bad = serde_json::to_value(&s.world).unwrap();
        bad["roads"]["lane"]["points"] = clipped["points"].clone();
        reject(&mut s, json!({"op":"map","plan":bad}), reason);
        assert_eq!(send(&mut s, json!({"op":"inspect"})), map);
    }
}

fn crossing() -> Session {
    let mut s = ridge();
    for line in include_str!("layered-roads.jsonl").lines() {
        send(&mut s, serde_json::from_str(line).unwrap());
    }
    s
}

#[test]
fn the_same_road_vertex_is_not_a_junction_between_floors() {
    let mut s = crossing();
    let map = round_trip(&mut s);
    let preview = send(&mut s, json!({"op":"preview"}));
    let svg = preview["svg"].as_str().unwrap();
    let tunnel = svg.find("0,-9.25 0,0 0,9.25").unwrap();
    let dashed = svg.find("stroke-dasharray").unwrap();
    let deck = svg.find("-9.25,0 0,0 9.25,0").unwrap();
    assert!(tunnel < dashed && dashed < deck);
    for (from, to, id, level) in [
        ("west", "east", "deck", "ridge"),
        ("north", "south", "tunnel", "ground"),
    ] {
        assert_eq!(map["roads"][id]["level"], level);
        assert_eq!(map["roads"][id]["points"][1], json!([0., 0.]));
        let path = send(&mut s, json!({"op":"route","from":from,"to":to}));
        let via = path["via"].as_array().unwrap();
        assert!(via.iter().all(|p| p["level"] == level));
        assert!(via.iter().any(|p| p["at"] == json!([0., 0.])));
        let doors = stepped_forecast(&mut s, trip(json!({"via":via}), 0.6), 720);
        assert_eq!(doors["status"], "arrived");
        let cmd = trip(json!({"between":{"from":from,"to":to}}), 0.6);
        let full = stepped_forecast(&mut s, cmd.clone(), 720);
        assert_eq!(full["tick"], 720);
        let points = full["points"].as_array().unwrap();
        assert_eq!(
            doors["points"].as_array().unwrap(),
            &points[1..points.len() - 1]
        );
        send(&mut s, cmd);
        let mid = send(&mut s, json!({"op":"step","ticks":360}));
        assert_eq!(mid["level"], level);
        assert_eq!(mid["position"][0], 0.);
        assert_eq!(mid["position"][2], 0.);
    }
    let mut plan = serde_json::to_value(&s.world).unwrap();
    plan["spans"]["ridge"]
        .as_object_mut()
        .unwrap()
        .remove("stair_x");
    send(&mut s, json!({"op":"map","plan":plan}));
    reject(
        &mut s,
        json!({"op":"route","from":"north","to":"east"}),
        "no connected stairs",
    );
}

#[test]
fn a_door_path_can_join_a_road_inside_the_overlap() {
    // The off-centre stub ends just inside the mouth. It is closer to
    // this door than the built-in landing at [0,7].
    let mut s = ridge();
    let mut plan = serde_json::to_value(&s.world).unwrap();
    plan["auto_roads"] = json!(false);
    plan["sites"] = json!({"hut":{"center":[1.49,10],"size":[4,4],"door":"north","door_angle":90}});
    plan["roads"] = json!({"stub":{"level":"ground","points":[[1.49,0],[1.49,5.99]]}});
    send(&mut s, json!({"op":"map","plan":plan}));
    let map = send(&mut s, json!({"op":"inspect"}));
    assert_eq!(
        map["paths"]["hut"],
        json!({
            "level":"ground","points":[[1.49,8.],[1.49,7.25],[1.49,5.99]]
        })
    );
    reject(
        &mut s,
        json!({"op":"surface","at":[1.49,5.99]}),
        "ambiguous",
    );
    let end = stepped_forecast(&mut s, trip(json!({"path":"hut"}), 0.6), 100);
    assert_eq!(end["level"], "ground");
    assert_eq!(end["status"], "arrived");
    assert_eq!(end["tick"], 76);
}

#[test]
fn tagged_routes_keep_the_point_limit_including_door_approaches() {
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"map","plan":{
            "sites":{
                "a":{"center":[-50,2],"size":[4,4],"door":"east","door_angle":90},
                "b":{"center":[50,2],"size":[4,4],"door":"west","door_angle":90}
            },
            "spans":{"high":{"center":[0,0],"size":[120,16],"height":4,"clear_height":3.25,"opening_width":5}}
        }}),
    );
    // Offset from the built-in upper link: every cut in the road is used.
    let route = json!({"op":"route","from":"a","to":"b"});
    let cmd = trip(json!({"between":{"from":"a","to":"b"}}), 0.6);
    for n in [4090, 4091, 4092, 4093] {
        let points: Vec<_> = (0..n)
            .map(|i| [-46. + 92. * f64::from(i) / f64::from(n - 1), 2.])
            .collect();
        send(
            &mut s,
            json!({"op":"road","id":"lane","level":"high","points":points}),
        );
        // Threshold and setback at each end. Between adds two inside points.
        if n == 4093 {
            reject(&mut s, route.clone(), "4096");
        } else {
            let path = send(&mut s, route.clone());
            assert_eq!(path["via"].as_array().unwrap().len(), n as usize + 4);
        }
        if n == 4090 {
            let start = send(&mut s, cmd.clone());
            assert_eq!(start["points"].as_array().unwrap().len(), 4096);
        } else {
            reject(&mut s, cmd.clone(), "4096");
        }
    }
}

#[test]
fn ore_passes_the_same_vertex_below_and_above_via_the_stairs() {
    let mut s = crossing();
    let path = send(&mut s, json!({"op":"route","from":"north","to":"east"}));
    let via = path["via"].as_array().unwrap();
    let visits: Vec<_> = via
        .iter()
        .filter(|p| p["at"] == json!([0., 0.]))
        .map(|p| p["level"].as_str().unwrap())
        .collect();
    assert_eq!(visits, ["ground", "ridge"]);
    let switches: Vec<_> = via
        .windows(2)
        .filter(|p| p[0]["level"] != p[1]["level"])
        .collect();
    assert_eq!(
        json!(switches),
        json!([[{"at":[-7.,21.],"level":"ground"},{"at":[-7.,5.],"level":"ridge"}]])
    );
    let end = stepped_forecast(
        &mut s,
        trip(json!({"between":{"from":"north","to":"east"}}), 0.8),
        3000,
    );
    assert_eq!(end["tick"], 2551);
    assert_eq!(end["status"], "arrived");
    let supply = send(
        &mut s,
        json!({"op":"supply","plan":{"crews":[{"home":"north","count":1}],"stock":[{"site":"north","good":"ore","units":1}],"requests":[{"from":"north","to":"east","good":"ore","units":1}]}}),
    );
    let lane = &supply["lanes"][0]["forecast"];
    assert_eq!(lane["points"], end["points"]);
    assert_eq!(lane["tick"], end["tick"]);
    let mut delivered = |ticks| {
        send(&mut s, json!({"op":"step_census","ticks":ticks}))["supply"]["delivered"].clone()
    };
    assert_eq!(delivered(2550), 0);
    assert_eq!(delivered(1), 1);
}
