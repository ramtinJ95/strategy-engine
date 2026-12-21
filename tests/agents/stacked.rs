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

fn scene_map(scene: &str) -> Session {
    let mut s = Session::default();
    send(
        &mut s,
        serde_json::from_str(scene.lines().next().unwrap()).unwrap(),
    )
    .unwrap();
    s
}

#[test]
fn pick_ground_rock_in_front_of_the_opening_wall() {
    let mut s = scene_map(include_str!("../../scenes/stacked-props.jsonl"));
    // The centre ray falls 1 m per sqrt(3) m east. It passes below
    // low's apex (y=1.433 < 1.498), then hits the x=5 wall at y=0.134
    // before reaching the floor. The wall is pass; the rock is not.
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
fn pick_deck_rock_in_front_of_the_east_bank() {
    let mut s = Session::default();
    send(
        &mut s,
        json!({"op":"map","plan":{"sites":{},"spans":{
            "pass":{"center":[0,0],"size":[24,32],"height":5,"clear_height":3.25,
            "opening_width":5,"east_bank":{"length":11,"height":5,"link_z":0}}
        }}}),
    )
    .unwrap();

    // Leave the required 2 m between the plot and the east rim.
    // Aim through the centre below even the shortest peak (1.32 * 0.32
    // times the width). At 30 degrees the bare ray reaches deck height
    // 4.8 * sqrt(3) m east, just beyond the 8 m to the rim.
    let width = 12.;
    let [x, z] = [4., 7.];
    let rise = 0.4 * width;
    let deck = send(&mut s, json!({"op":"surface","at":[x,z]})).unwrap();
    assert_eq!(deck["level"], "pass");
    let pick = json!({
        "op":"pick","camera":{"target":[x,z],"yaw":270,"tilt":30,
        "target_y":deck["elevation"].as_f64().unwrap() + rise,
        "size":[400,400],"span":32},"pixel":[200,200]
    });
    let bank = send(&mut s, pick.clone()).unwrap();
    assert!(bank["site"].is_null());
    assert_eq!(bank["terrain"], "terrace");
    assert_eq!(bank["level"], "ground");
    assert!((bank["ground"][0].as_f64().unwrap() - (x + rise * 3_f64.sqrt())).abs() < 1e-8);

    let mut high = rock("high", "pass", x, z);
    high["size"] = json!([width, width]);
    for seed in [1, 2, 3, 11474, 11475, 11476] {
        high["asset_seed"] = json!(seed);
        send(&mut s, high.clone()).unwrap();
        let hit = send(&mut s, pick.clone()).unwrap();
        assert_eq!(hit["site"], "high", "seed {seed}");
        assert_eq!(hit["part"], "rock", "seed {seed}");
        assert_eq!(hit["terrain"], bank["terrain"], "seed {seed}");
        assert_eq!(hit["level"], "pass", "seed {seed}");
    }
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
fn road_and_rock_share_a_setback_only_on_the_same_surface_in_either_order() {
    for (level, other, points) in [
        ("ground", "pass", json!([[3, -8], [3, 8]])),
        ("pass", "ground", json!([[-7, 2.5], [7, 2.5]])),
    ] {
        let road = json!({"op":"road","id":"lane","level":level,"points":points});
        let same = rock("rock", level, 3., 2.5);
        let opposite = rock("rock", other, 3., 2.5);
        for road_first in [true, false] {
            let mut s = Session::default();
            send(&mut s, crossing()).unwrap();
            if road_first {
                send(&mut s, road.clone()).unwrap();
                assert_eq!(
                    send(&mut s, same.clone()).unwrap_err(),
                    "site rock: site would overlap a road or its setback"
                );
                send(&mut s, opposite.clone()).unwrap();
            } else {
                send(&mut s, same.clone()).unwrap();
                assert_eq!(
                    send(&mut s, road.clone()).unwrap_err(),
                    "road would intersect a site or its setback"
                );
                send(&mut s, opposite.clone()).unwrap();
                send(&mut s, road.clone()).unwrap();
            }
            let map = send(&mut s, json!({"op":"inspect"})).unwrap();
            assert_eq!(map["site_supports"]["rock"]["level"], other);
            walk(&mut s, json!({"on":map["roads"]["lane"]}));
        }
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
    let paths = send(&mut s, json!({"op":"inspect"})).unwrap();
    assert_eq!(
        paths["paths"]["west"],
        json!({
            "level":"pass","points":[[-8.,8.],[-7.25,8.],[0.,8.]]
        })
    );
    walk(&mut s, json!({"path":"west"}));
}

#[test]
fn a_bank_at_deck_height_still_owns_ground_roads() {
    let mut map = crossing();
    map["plan"]["spans"]["pass"]["west_bank"] = json!({"length":14,"height":5,"link_z":0});
    let mut s = Session::default();
    send(&mut s, map).unwrap();
    send(&mut s, rock("bank", "ground", -25., 0.)).unwrap();
    let view = send(&mut s, json!({"op":"inspect"})).unwrap();
    assert_eq!(
        view["site_supports"]["bank"],
        json!({"level":"ground","elevation":5.})
    );
    let lane = json!({"op":"road","id":"lane","level":"ground","points":[[-30,0],[-20,0]]});
    assert_eq!(
        send(&mut s, lane).unwrap_err(),
        "road would intersect a site or its setback"
    );
}

#[test]
fn unsupported_boulder_centres_fail_before_the_occupied_plot() {
    let mut s = Session::default();
    send(&mut s, crossing()).unwrap();
    // Both centres are occupied by houses, but the west shoulder is solid
    // and the north house is beyond the deck.
    for (level, x, z, reason) in [
        (
            "ground",
            -12.,
            0.,
            "ground is inside solid rock or stairs of pass",
        ),
        ("pass", 0., -14., "point outside span pass or unknown level"),
    ] {
        assert_eq!(
            send(&mut s, rock("rock", level, x, z)).unwrap_err(),
            format!("site rock: {reason}")
        );
    }
}

#[test]
fn unlevelled_rock_vetoes_roads_and_diverts_doors_on_ground_and_deck() {
    // Move the span, not the street: the same plots sit on open ground
    // or on the west shoulder. The door's 0.75 m setback around a 3 m
    // rock at (-13,8) puts the north corners at (-15.25,5.75), (-10.75,5.75).
    for (level, x) in [("ground", -80), ("pass", 0)] {
        let mut map = crossing();
        map["plan"]["auto_roads"] = json!(false);
        map["plan"]["spans"]["pass"]["center"] = json!([x, 0]);
        map["plan"]["spans"]["pass"]["size"] = json!([64, 32]);
        map["plan"]["sites"] = json!({
            "west":{"center":[-20,8],"size":[4,4],"door":"east","door_angle":90}
        });
        map["plan"]["roads"]["dock"] = json!({"level":level,"points":[[-10,7],[-10,9]]});
        let mut s = Session::default();
        send(&mut s, map).unwrap();
        let old = json!({"op":"site","id":"old","center":[-13,8],"size":[3,3],"prop":"boulder"});
        send(&mut s, old.clone()).unwrap();
        // Reflection about z=8 preserves the path length. Bounds::corners
        // visits north first, and an equally short south path cannot replace it.
        let view = send(&mut s, json!({"op":"inspect"})).unwrap();
        assert_eq!(
            view["paths"]["west"],
            json!({
                "level":level,"points":[[-18.,8.],[-16.5,8.],[-15.25,5.75],[-10.75,5.75],[-10.,7.]]
            })
        );

        // Extend the dock south by 0.25 m. Only the last leg shortens:
        // its Z gap from the south corners at 8 + 2.25 m drops to 1 m.
        send(
            &mut s,
            json!({"op":"road","id":"dock","level":level,
            "points":[[-10,7],[-10,9.25]]}),
        )
        .unwrap();
        let view = send(&mut s, json!({"op":"inspect"})).unwrap();
        assert_eq!(
            view["paths"]["west"],
            json!({
                "level":level,"points":[[-18.,8.],[-16.5,8.],[-15.25,10.25],[-10.75,10.25],[-10.,9.25]]
            })
        );

        let lane = json!({"op":"road","id":"lane","level":level,"points":[[-16,8],[-10,8]]});
        assert_eq!(
            send(&mut s, lane.clone()).unwrap_err(),
            "road would intersect a site or its setback"
        );
        send(&mut s, json!({"op":"remove","id":"old"})).unwrap();
        send(&mut s, lane).unwrap();
        assert_eq!(
            send(&mut s, old).unwrap_err(),
            "site would overlap a road or its setback"
        );
    }
}

#[test]
fn generated_deck_bend_keeps_the_rock_setback_on_the_shoulder() {
    let mut map = crossing();
    map["plan"]["spans"]["pass"]["size"] = json!([64, 32]);
    map["plan"]["sites"] = json!({
        "west":{"center":[-24.25,8],"size":[4,4],"door":"east","door_angle":90},
        "pivot":{"center":[-11,11],"size":[3.1,3.1]},
        "rock":{"center":[-17.25,4.75],"size":[4,4],"prop":"boulder","level":"pass"}
    });
    map["plan"]["roads"]["dock"] = json!({"level":"pass","points":[[-14,1],[-14,2]]});
    let mut s = Session::default();
    send(&mut s, map.clone()).unwrap();
    // The doorstep ends at -24.25+2+2.25. The pivot's NW corner is
    // 1.55+1+0.45 = 3 m from its centre on each axis. No opening or rim
    // here: only the rock can veto cutting across the inside of the turn.
    let view = send(&mut s, json!({"op":"inspect"})).unwrap();
    assert_eq!(
        view["generated_roads"],
        json!([{
            "level":"pass","points":[[-20.,8.],[-14.,8.],[-14.,2.]]
        }])
    );

    // A 1.5 m trim cuts 1.5/4 m off each axis at t=1/2. Move the
    // rock's padded corner from (-14.25,7.75) to just touch that sample.
    map["plan"]["sites"]["rock"]["center"] = json!([-17.375, 4.625]);
    send(&mut s, map).unwrap();
    let view = send(&mut s, json!({"op":"inspect"})).unwrap();
    assert_eq!(
        view["generated_roads"][0]["points"][4],
        json!([-14.375, 7.625])
    );
}

#[test]
fn legacy_plot_errors_precede_the_opening_reservation() {
    let mut s = Session::default();
    send(&mut s, crossing()).unwrap();
    send(
        &mut s,
        json!({"op":"road","id":"lane","level":"ground","points":[[0,-8],[0,8]]}),
    )
    .unwrap();
    let mut legacy = json!({"op":"site","id":"old","center":[0,0],"size":[3,3],"prop":"boulder"});
    assert_eq!(
        send(&mut s, legacy.clone()).unwrap_err(),
        "site would overlap a road or its setback"
    );

    // The implicit shoulder plot is 0.6 m from low. The old 1.5 m
    // reservation takes priority even though their heights differ.
    send(&mut s, rock("low", "ground", 3.4, 0.)).unwrap();
    legacy["center"] = json!([7, 0]);
    assert_eq!(
        send(&mut s, legacy).unwrap_err(),
        "sites require 1.5 m of clearance"
    );
}

#[test]
fn rounded_rock_rim_must_clear_the_opening_even_when_the_plot_fits() {
    let mut map = crossing();
    map["plan"]["spans"]["pass"]["center"] = json!([9000, 0]);
    map["plan"]["sites"] = json!({});
    let mut s = Session::default();
    send(&mut s, map).unwrap();
    // Seed 74 has a full-radius east spoke. Both plots end short of
    // x=9005, but 9003.4998 rounds to 9003.5 in the f32 assembly.
    let at = |x| {
        let mut edit = rock("rim", "ground", x, 0.);
        edit["asset_seed"] = json!(74);
        edit
    };
    send(&mut s, at(9003.499)).unwrap();
    assert_eq!(
        send(&mut s, at(9003.4998)).unwrap_err(),
        "site rim: boulder must clear opening walls of pass"
    );
}

#[test]
fn rounded_rock_rim_must_clear_both_through_roads() {
    // At 9002.6 the full-radius spoke rounds inward past 9001.1.
    // Moving the same plot 1 mm farther out clears the whole crossing.
    for (id, level, crossing, seed) in [
        ("low", "ground", "ground", 2527),
        ("high", "pass", "deck", 2341),
    ] {
        let ground = level == "ground";
        let center = if ground { [9000.1, 0.] } else { [0., 9000.1] };
        let points = if ground {
            [[9000.1, -8.], [9000.1, 8.]]
        } else {
            [[-6., 9000.1], [6., 9000.1]]
        };
        let at = |offset| {
            let (x, z) = if ground { (offset, 0.) } else { (0.5, offset) };
            let mut edit = rock(id, level, x, z);
            edit["asset_seed"] = json!(seed);
            edit
        };
        let mut s = Session::default();
        let map = json!({"op":"map","plan":{"sites":{},"spans":{"pass":{
            "center":center,"size":[36,14],"height":5,"clear_height":4.5,"opening_width":10
        }}}});
        send(&mut s, map).unwrap();
        let before = send(&mut s, json!({"op":"inspect"})).unwrap();
        assert_eq!(
            send(&mut s, at(9002.6)).unwrap_err(),
            format!("site {id}: site would block the {crossing} crossing of pass")
        );
        assert_eq!(send(&mut s, json!({"op":"inspect"})).unwrap(), before);
        send(&mut s, at(9002.601)).unwrap();
        for width in [1.9995, 1.999] {
            let walk = json!({"op":"forecast","route":{"on":{"level":level,"points":points}},
                "speed":2,"height":1.8,"width":width});
            let end = send(&mut s, walk).unwrap();
            assert_eq!(end["status"], "arrived", "{end}");
            assert_eq!(end["tick"], if ground { 480 } else { 360 });
        }
    }
}
