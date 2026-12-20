//! Check both admission and refusal, independently of the support geometry.
use super::{hillside, reject, ridge, send, trip};
use serde_json::{Value, json};
use strategy_engine::Session;

fn beside_relief(seed: u32, height: f64) -> Value {
    // Keep the second tread beside the same patch of sloping ground.
    let z = if height == 3.5 { -7.24 } else { -11.24 };
    json!({"op":"map","plan":{"sites":{},"relief":{"seed":seed,"peak":16,"half_pass":10},
        "spans":{"bridge":{"center":[0,z],"size":[20,8],"height":height,
            "clear_height":3.25,"opening_width":3,"stair_x":8.75}}}})
}

#[test]
fn the_body_can_clear_a_second_tread_from_the_slope() {
    let mut s = Session::default();
    for rise in [3.5, 5.] {
        send(&mut s, beside_relief(3, rise));
        reject(
            &mut s,
            json!({"op":"surface","at":[9.96,6.01],"level":"ground"}),
            "solid rock or stairs",
        );
        for x in [10.15, 10.2] {
            let points = [[10.26, 6.01], [x, 6.01]];
            for route in [
                json!({"points":points}),
                json!({"on":{"level":"ground","points":points}}),
                json!({"via":points.map(|at|json!({"at":at,"level":"ground"}))}),
            ] {
                for width in [0.4, 0.48, 0.49] {
                    for height in [0.5, 1.8, 3.] {
                        for op in ["travel", "forecast"] {
                            reject(
                                &mut s,
                                json!({"op":op,"route":route,"speed":2,"width":width,"height":height}),
                                "full-width support",
                            );
                        }
                    }
                }
            }
        }
        assert!(s.motion().is_none());
    }
}

#[test]
fn stop_at_the_tall_side_even_when_the_continuation_would_overhang() {
    let mut hill = hillside();
    let mut ridge = ridge();
    let normal = 1.1200000071525573;
    let d = 1.4500000000000002;
    // Main's full forecasts. The span adds the two surface IDs.
    for (points, width, height, y, tick, distance, x, z) in [
        ([[5., 4.3], [3.4, 4.3]], 0.6, 1.8, normal, 44, d, 3.55, 4.3),
        ([[5., 4.3], [3.55, 4.3]], 0.6, 1.8, normal, 44, d, 3.55, 4.3),
        ([[6., 3.8], [4., 3.8]], 2., 1.8, normal, 53, 1.75, 4.25, 3.8),
        (
            [[4.531, 0.473], [3.155, 6.92]],
            1.891,
            2.744,
            1.5920000071525575,
            49,
            1.6073293906952084,
            4.1955,
            2.044924781976743,
        ),
        (
            [[-4., 19.3], [-5.6, 19.3]],
            0.6,
            1.8,
            normal,
            44,
            d,
            -5.45,
            19.3,
        ),
        (
            [[-4., 18.8], [-5.6, 18.8]],
            2.,
            1.8,
            normal,
            23,
            0.75,
            -4.75,
            18.8,
        ),
    ] {
        let mut expected = json!({
            "result":"forecast", "tick":tick, "speed":2., "size":[width,height,width],
            "points":points.map(|[x,z]| [x,y,z]), "position":[x,y,z],
            "distance":distance, "status":"blocked",
            "hit":{"site":"$terrain","part":"stairs","position":[x,y,z],"distance":distance}
        });
        let s = if x < 0. {
            expected["level"] = json!("ground");
            expected["hit"]["level"] = json!("ridge");
            &mut ridge
        } else {
            &mut hill
        };
        let mut cmd = trip(json!({"points":points}), width);
        cmd["height"] = json!(height);
        cmd["op"] = json!("forecast");
        assert_eq!(send(s, cmd.clone()), expected);
        cmd["op"] = json!("travel");
        send(s, cmd);
        let end = send(s, json!({"op":"step","ticks":60}));
        assert_eq!(end["status"], "blocked");
        assert_eq!(end["tick"], tick);
        assert_eq!(end["hit"]["part"], "stairs");
    }
    // A bend beyond the stop is no more reachable than a straight tail.
    for points in [
        json!([[-2, 1], [5, 1]]),
        json!([[5, 0], [3.4, 0], [3.4, 5.1]]),
    ] {
        let mut cmd = trip(json!({"points":points}), 0.6);
        cmd["op"] = json!("forecast");
        assert_eq!(send(&mut hill, cmd)["hit"]["part"], "stairs");
    }
}

#[test]
fn contact_is_not_penetration_even_at_spawn_or_a_toe_corner() {
    let mut s = hillside();
    let mut forecast = |points: [[f64; 2]; 2]| {
        let mut cmd = trip(json!({"points":points}), 0.5);
        cmd["op"] = json!("forecast");
        s.execute(serde_json::from_value(cmd).unwrap())
            .map(|r| serde_json::to_value(r).unwrap())
    };
    let touch = forecast([[3.5, 1.], [4., 1.]]).unwrap();
    assert_eq!(touch["tick"], 0);
    assert_eq!(touch["hit"]["part"], "stairs");
    for path in [[[0., 5.25], [5., 5.25]], [[0., 4.75], [1., 5.75]]] {
        assert_eq!(forecast(path).unwrap()["status"], "arrived");
    }
    // Both overlaps are far thinner than the sampling interval below.
    for path in [
        [[3.499999999, 1.], [4., 1.]],
        [[0., 4.74999999], [1., 5.74999999]],
    ] {
        assert!(forecast(path).unwrap_err().contains("full-width support"));
    }
}

#[test]
fn opening_a_door_makes_an_unsupported_later_leg_reachable() {
    let mut s = hillside();
    let mut plan = serde_json::to_value(&s.world).unwrap();
    plan["sites"]
        .as_object_mut()
        .unwrap()
        .retain(|id, _| id == "bakery");
    let route = json!({"points":[[-9.5,8],[-7.5,8],[4.5,5.15],[2,5.15]]});
    plan["sites"]["bakery"]["door_angle"] = json!(0);
    send(&mut s, json!({"op":"map","plan":plan}));
    send(&mut s, trip(route.clone(), 0.5));
    let stop = send(&mut s, json!({"op":"step","ticks":10}));
    assert_eq!(stop["hit"]["part"], "door");
    plan["sites"]["bakery"]["door_angle"] = json!(90);
    send(&mut s, json!({"op":"map","plan":plan}));
    assert!(s.motion().is_none());
    reject(&mut s, trip(route, 0.5), "full-width support");
}
